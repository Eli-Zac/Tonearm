//! Works out a song's tempo, beats, bars and key from its audio, so songs
//! can be mixed on the beat.
//!
//! It runs on the computer, on a thread of its own, once per song. The
//! result goes in the library database (`library.rs`), so a song is only
//! ever analyzed again when the analyzer changes.
//!
//! The steps:
//! 1. Decode to mono and drop to about 11 kHz. Beats and keys need no more.
//! 2. A short time Fourier transform. Spectral flux, how much louder each
//!    frequency got since the last frame, rises at every note and drum hit.
//! 3. The tempo is the lag at which that onset curve best repeats.
//! 4. Beats are tracked with dynamic programming (Ellis, 2007): the path of
//!    onsets that best keeps to the tempo.
//! 5. A straight line through the beats gives the beat grid and an exact
//!    BPM. How many beats sit on it says how steady the tempo is.
//! 6. Bars: the beat in four where the bass hits and the chords change.
//! 7. Key: the song's pitch classes against the Krumhansl key profiles.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// What the analyzer tells the app. Sent from its thread.
pub enum Event {
    /// It started on a song.
    Started(String),
    /// It got a little further with a song: see `fraction`.
    Step(String),
    /// It finished a song, or gave up on it.
    Ready(String),
}

static EVENTS: crate::hook::Hook<Event> = crate::hook::Hook::new();

/// Goes up with every event, for a page that looks again when it moves
/// rather than listening (the phone's playlists).
static VERSION: AtomicU64 = AtomicU64::new(0);

/// Where analyzer events go. Set once at start.
pub fn listen(listener: impl Fn(Event) + Send + Sync + 'static) {
    EVENTS.set(listener);
}

/// How many analyzer events there have been: a song started, got further,
/// finished or came from the shared analyses.
pub fn version() -> u64 {
    VERSION.load(Ordering::SeqCst)
}

fn emit(event: Event) {
    VERSION.fetch_add(1, Ordering::SeqCst);
    EVENTS.emit(event);
}

/// Bump when the analysis changes, so every song is worked out again. 4 is
/// the analysis with its bar starts from the neural network, so only a build
/// that has the network makes it. One without (the phone's) makes 3, and
/// counts a 4 from elsewhere as done.
pub const ANALYZER_VERSION: u32 = if cfg!(feature = "beat-model") { 4 } else { 3 };
/// The oldest analysis still used for mixing, until the song is analyzed
/// again. Version 4 added bar starts from a neural network, where before
/// they were guessed from the rhythm, and wrong now and then.
pub const OLDEST_USABLE: u32 = 3;

/// The rate analysis runs at, about. The real one depends on the song.
const TARGET_RATE: f32 = 11_025.0;
/// Onset frames: about 93 ms long, every 11.6 ms.
const FRAME: usize = 1024;
const HOP: usize = 128;
/// Pitch frames: longer, to tell semitones apart in the bass.
const CHROMA_FRAME: usize = 4096;
const CHROMA_HOP: usize = 1024;
/// Tempos looked for, in BPM.
const SLOWEST: f32 = 60.0;
const FASTEST: f32 = 200.0;
/// A stretch of a steady song whose fitted tempo is within this share of
/// the song's is taken to have the song's tempo.
const STEADY_TEMPO: f64 = 0.04;
/// A beat more than this far off the grid, in seconds, is off it.
pub(crate) const ON_GRID: f32 = 0.035;
/// Spectral flux peaks this many seconds before the hit that causes it,
/// as the compressed spectrum jumps while the hit is still at the window's
/// edge. Measured on drum loops from 92 to 174 BPM.
const ONSET_LEAD: f32 = 0.0245;

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// Seconds of audio analyzed.
    pub length: f32,
    pub bpm: f32,
    /// The share of tracked beats on the grid, 0 to 1. Low for songs that
    /// speed up and slow down, or have no clear beat.
    pub bpm_confidence: f32,
    /// The first downbeat, in seconds. The grid runs from here every
    /// 60 / `bpm` seconds, both ways.
    pub grid_start: f32,
    /// Each beat as tracked, in seconds. Follows the song where the grid
    /// cannot, as through a tempo change.
    pub beats: Vec<f32>,
    /// Each bar's first beat, in seconds, found bar by bar, so a bar of two
    /// or six beats, or a beat the tracker missed, does not throw the rest.
    /// Empty from an analysis that did not find them.
    pub downbeats: Vec<f32>,
    /// 0 to 11 is C major to B major, 12 to 23 C minor to B minor.
    pub key: Option<u8>,
    /// How well the key profile fits, -1 to 1.
    pub key_confidence: f32,
    /// Low, mid and high loudness, a byte each, about 43 times a second.
    /// For drawing the song when you edit a mix.
    pub waveform: Vec<u8>,
}

impl Analysis {
    /// Seconds between beats.
    pub fn beat(&self) -> f64 {
        60.0 / self.bpm as f64
    }

    /// How strongly the bass pulses on the beat from `from` to `to`
    /// seconds: the bass's rises summed into eighths of each tracked beat
    /// there, the fullest eighth against the average. About 1 where nothing
    /// in the bass keeps the beat (an intro of voice and piano, a build),
    /// 3 or more under a kick. On whichever eighth the kick falls, as a
    /// beat tracked on the off-beat keeps a clear pulse too. None without
    /// a waveform or with too few beats there.
    pub fn pulse(&self, from: f64, to: f64) -> Option<f64> {
        let eighths = self.eighths(from, to)?;
        let mean = eighths.iter().sum::<f64>() / 8.0;
        (mean > 0.0).then(|| eighths.iter().cloned().fold(0.0, f64::max) / mean)
    }

    /// The eighth of the tracked beat, 0 to 7, the kick falls on from
    /// `from` to `to` seconds, where the bass pulses at all (`pulse` of 2
    /// or more). A kick a quarter beat or more from the beat means the
    /// grid there sits between the hits, as on a syncopated trap beat.
    pub fn kick_eighth(&self, from: f64, to: f64) -> Option<usize> {
        let eighths = self.eighths(from, to)?;
        let mean = eighths.iter().sum::<f64>() / 8.0;
        let (k, top) = eighths.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
        (mean > 0.0 && top / mean >= 2.0).then_some(k)
    }

    /// The song's bass hits, as (seconds, strength 0 to 1), in time order:
    /// each sharp rise of the bass that peaks above its neighbours, at least
    /// 0.15 s after the last. Strength is against the song's loudest rises,
    /// so a soft verse pulses less than the drop. Empty without a waveform.
    pub fn bass_hits(&self) -> Vec<(f32, f32)> {
        let points = self.waveform.len() / 3;
        if points < 8 {
            return Vec::new();
        }
        let rises: Vec<f32> =
            (0..points).map(|f| if f == 0 { 0.0 } else { (self.waveform[f * 3] as f32 - self.waveform[(f - 1) * 3] as f32).max(0.0) }).collect();
        // The rise only the loudest few per cent of hits reach is full strength.
        let mut sorted: Vec<f32> = rises.iter().copied().filter(|&r| r > 0.0).collect();
        if sorted.len() < 8 {
            return Vec::new();
        }
        sorted.sort_by(f32::total_cmp);
        let full = sorted[sorted.len() * 97 / 100].max(1.0);
        let at = |f: usize| ((f * 2 * HOP) as f32 + FRAME as f32 / 2.0) / TARGET_RATE + ONSET_LEAD;
        let mut hits: Vec<(f32, f32)> = Vec::new();
        for f in 1..points {
            let strength = (rises[f] / full).min(1.0);
            let near = f.saturating_sub(3)..(f + 4).min(points);
            if strength < 0.3 || near.clone().any(|g| rises[g] > rises[f] || (g < f && rises[g] == rises[f])) {
                continue;
            }
            let t = at(f);
            if hits.last().is_some_and(|&(last, _)| t - last < 0.15) {
                continue;
            }
            hits.push((t, strength));
        }
        hits
    }

    /// The bass's rises from `from` to `to` seconds summed into eighths of
    /// each tracked beat there.
    fn eighths(&self, from: f64, to: f64) -> Option<[f64; 8]> {
        let frames = self.waveform.len() / 3;
        let beats: Vec<f64> = self.beats.iter().map(|&t| t as f64).filter(|t| (from..to).contains(t)).collect();
        if frames < 64 || beats.len() < 8 {
            return None;
        }
        // A point of the waveform is two analysis frames, timed by their
        // centres as beats are.
        let frame = |t: f64| ((t - ONSET_LEAD as f64) * TARGET_RATE as f64 - FRAME as f64 / 2.0) / HOP as f64 / 2.0;
        let rise = |f: usize| (self.waveform[f * 3] as f64 - self.waveform[(f - 1) * 3] as f64).max(0.0);
        let beat = self.beat();
        let mut eighths = [0.0f64; 8];
        for &t in &beats {
            for (k, sum) in eighths.iter_mut().enumerate() {
                let f = frame(t + beat * k as f64 / 8.0).round();
                if f >= 1.0 && (f as usize) < frames {
                    *sum += rise(f as usize);
                }
            }
        }
        Some(eighths)
    }

    /// Whether the beat grid can be trusted for mixing.
    pub fn steady(&self) -> bool {
        self.bpm > 0.0 && self.bpm_confidence >= 0.6 && self.beats.len() >= 32
    }

    /// The key as DJs write it on the Camelot wheel, like 8A for A minor.
    /// Neighbours on the wheel mix in key.
    pub fn camelot(&self) -> Option<String> {
        self.key.map(camelot)
    }

    /// The key by name, like A minor.
    pub fn key_name(&self) -> Option<String> {
        self.key.map(key_name)
    }

    /// Each tracked beat's number, counting from the first. A gap of two
    /// beats counts two, as the tracker can skip one, and the count follows
    /// the tempo as it changes, so bars stay bars through a tempo change.
    pub(crate) fn beat_numbers(&self) -> Vec<i64> {
        let gaps: Vec<f32> = self.beats.windows(2).map(|w| w[1] - w[0]).collect();
        let mut numbers = Vec::with_capacity(self.beats.len());
        let mut n = 0i64;
        numbers.push(n);
        for i in 0..gaps.len() {
            // The usual gap here, from the beats either side.
            let mut near: Vec<f32> = gaps[i.saturating_sub(4)..(i + 5).min(gaps.len())].to_vec();
            near.sort_by(f32::total_cmp);
            let usual = near[near.len() / 2].max(1e-3);
            n += (gaps[i] / usual).round() as i64;
            numbers.push(n);
        }
        numbers
    }

    /// The song with its beats back on the kick, when the tracker slipped
    /// half a beat for part of it: loud off-beat hats, as in house, pull it
    /// over for half a minute at a time while the song's own beat never
    /// moves. None when it didn't, or the kicks don't say which beats are
    /// the real ones.
    ///
    /// Such a song's beats all sit on one grid of half beats, some on its
    /// even places and some on its odd ones. The places where the bass
    /// jumps are the beats.
    ///
    /// A live band's bass jumps between beats too, so moving more than half
    /// of a song's beats takes a kick that is clear nearly all the way
    /// through, and more than three quarters are never moved.
    ///
    /// A song tracked off for only a few beats at a time, as an intro of hats
    /// before its kick can be, is put back too, which `straightened_by`
    /// leaves: a slip is only its own when it covers 6% of the beats. Its
    /// kicks must say so just the same.
    pub fn straightened(&self) -> Option<Analysis> {
        self.straighten(true, true)
    }

    /// `straightened`, reading the bass at each place by the analysis's
    /// own frame timing when `exact`. Without it a place is read by the
    /// waveform's points per second, which sits some 70 ms late, more by
    /// the song's end. `exact` also takes a kick 1.5 times the bass
    /// between, not 2, to move over half of a song's beats: the waveform's
    /// bass blurs a kick with the bass line, and a song slipped for most of
    /// it was left on its off-beats. Mix timing ways before 10 keep the old.
    pub fn straightened_by(&self, exact: bool) -> Option<Analysis> {
        self.straighten(exact, false)
    }

    /// `straightened_by`, and with `few` a slip of a few beats at a time,
    /// however few of the song's they are, counting too.
    fn straighten(&self, exact: bool, few: bool) -> Option<Analysis> {
        /// How far off its place a beat may be, as a share of a beat.
        const NEAR: f64 = 0.15;
        /// The most beats in a row a slip may be, to count when few.
        const RUN: i32 = 16;
        /// The share of beats that must be on the half beat grid.
        const ON: f64 = 0.9;
        /// The fewest beats on the other places that make a slip.
        const SLIPPED: f64 = 0.06;
        /// Seconds either side a beat's place is evened out over.
        const AROUND: f64 = 4.0;
        let frames = self.waveform.len() / 3;
        if self.beats.len() < 32 || self.bpm <= 0.0 || self.length <= 0.0 || frames < 8 {
            return None;
        }
        let beat = self.beat();
        let half = beat / 2.0;
        // Where the grid of half beats sits: the average place of the beats
        // around a half beat.
        let (sin, cos) = self.beats.iter().fold((0.0, 0.0), |(s, c), &t| {
            let turn = std::f64::consts::TAU * t as f64 / half;
            (s + turn.sin(), c + turn.cos())
        });
        let start = f64::atan2(sin, cos) / std::f64::consts::TAU * half;
        // Each beat on the grid: its time, its place, and how far off it.
        let placed: Vec<(f64, i64, f64)> = self
            .beats
            .iter()
            .map(|&t| {
                let t = t as f64;
                let place = ((t - start) / half).round();
                (t, place as i64, t - start - place * half)
            })
            .filter(|(_, _, off)| off.abs() < NEAR * beat)
            .collect();
        let all = self.beats.len() as f64;
        let odd = placed.iter().filter(|p| p.1.rem_euclid(2) == 1).count() as f64;
        let even = placed.len() as f64 - odd;
        // The beats on the places most of the song's are not, when they come
        // in short stretches only: the tracker off for a few beats, as in an
        // intro of hats before the kick, or a change of section.
        let main = (usize::from(odd > even)) as i64;
        let mut run = 0;
        let longest = placed
            .iter()
            .map(|p| {
                run = if p.1.rem_euclid(2) == main { 0 } else { run + 1 };
                run
            })
            .max()
            .unwrap_or(0);
        let short_slips = few && odd.min(even) > 0.0 && longest <= RUN;
        if placed.len() as f64 / all < ON || (odd.min(even) / all < SLIPPED && !short_slips) {
            return None;
        }
        // How much the bass jumps about a place.
        let fps = frames as f64 / self.length as f64;
        let jump = |place: i64| -> f64 {
            let t = start + place as f64 * half;
            let at = if exact {
                (((t - ONSET_LEAD as f64) * TARGET_RATE as f64 - FRAME as f64 / 2.0) / HOP as f64 / 2.0).round() as i64
            } else {
                (t * fps) as i64
            };
            (at - 2..=at + 2)
                .filter(|&f| f >= 1 && f < frames as i64)
                .map(|f| (self.waveform[f as usize * 3] as f64 - self.waveform[(f as usize - 1) * 3] as f64).max(0.0))
                .sum()
        };
        // For the stretches tracked on even places, then those on odd ones:
        // the jumps on even places and on odd ones.
        let mut jumps = [[0.0f64; 2]; 2];
        for &(_, place, _) in &placed {
            let first = place.div_euclid(2) * 2;
            let part = &mut jumps[place.rem_euclid(2) as usize];
            part[0] += jump(first);
            part[1] += jump(first + 1);
        }
        let total = [jumps[0][0] + jumps[1][0], jumps[0][1] + jumps[1][1]];
        let real = usize::from(total[1] > total[0]);
        let other = 1 - real;
        let staying = if real == 0 { even } else { odd } / placed.len() as f64;
        let (clear, most) = match staying {
            s if s >= 0.5 => (1.4, 0.6),
            s if s >= 0.25 => (if exact { 1.5 } else { 2.0 }, if few { 0.7 } else { 0.8 }),
            _ => return None,
        };
        if total[real] < total[other] * clear {
            return None;
        }
        // Every 4 bars say the same, but for those with hardly any bass.
        let parts: Vec<[f64; 2]> = placed
            .chunks_exact(16)
            .map(|part| {
                part.iter().fold([0.0; 2], |[a, b], p| {
                    let first = p.1.div_euclid(2) * 2;
                    [a + jump(first), b + jump(first + 1)]
                })
            })
            .collect();
        let usual = (total[0] + total[1]) / placed.len() as f64 * 16.0;
        let heard = parts.iter().filter(|p| p[0] + p[1] > usual * 0.25);
        let agree = heard.clone().filter(|p| p[real] > p[other] * 1.1).count();
        if (agree as f64) < heard.count() as f64 * most {
            return None;
        }
        // The slipped stretches' own kicks must say so too, or have next to
        // none (an intro): a song that really moves half a beat keeps it.
        let (kept, moved) = if real == 0 { (even, odd) } else { (odd, even) };
        let (there, against) = (jumps[other][real] / moved, jumps[other][other] / moved);
        if there < against * 1.3 && against > 0.25 * jumps[real][real] / kept {
            return None;
        }
        // Every beat from the first tracked to the last, following the
        // tracked ones where the song wanders a little off its tempo.
        let (first, last) = (placed[0].1, placed[placed.len() - 1].1);
        let first = first + (first - real as i64).rem_euclid(2);
        let time = |place: i64| -> f64 {
            let t = start + place as f64 * half;
            let from = placed.partition_point(|p| p.0 < t - AROUND);
            let to = placed.partition_point(|p| p.0 <= t + AROUND);
            let mut off: Vec<f64> = placed[from..to].iter().map(|p| p.2).collect();
            off.sort_by(f64::total_cmp);
            (t + off.get(off.len() / 2).copied().unwrap_or(0.0)).max(0.0)
        };
        let beats: Vec<f32> = (first..=last).step_by(2).map(|p| time(p) as f32).collect();
        // Which of every four starts a bar: what most found downbeats say. A
        // slipped one is half a beat off, and speaks for the beat either side.
        let mut votes = [0u32; 4];
        let starts = if self.downbeats.is_empty() { std::slice::from_ref(&self.grid_start) } else { &self.downbeats };
        for &d in starts {
            let place = ((d as f64 - start) / half).round() as i64 - first;
            votes[(place.div_euclid(2)).rem_euclid(4) as usize] += 1;
            votes[((place + 1).div_euclid(2)).rem_euclid(4) as usize] += 1;
        }
        let bar = (0..4).rev().max_by_key(|&n| votes[n]).unwrap_or(0);
        let downbeats: Vec<f32> = beats.iter().copied().skip(bar).step_by(4).collect();
        Some(Analysis {
            bpm_confidence: self.bpm_confidence.max((placed.len() as f64 / all) as f32),
            grid_start: *downbeats.first()?,
            downbeats: if self.downbeats.is_empty() { Vec::new() } else { downbeats },
            beats,
            ..self.clone()
        })
    }

    /// The song with its bars kept four beats long through stretches where
    /// the downbeats found come every beat or two, as a half bar's snare or
    /// a busy outro can make them: the count from the last full bar before
    /// such a stretch carries on through it, to where full bars start again
    /// (a bar there may come short, as the song's count really moved). A
    /// stretch is bars of three beats or fewer with two of one or two beats
    /// in a row among them, so a song in three, or one odd bar, is left alone,
    /// as is a song with under half its beats in bars of four. None when
    /// there is no such stretch.
    pub fn steady_bars(&self) -> Option<Analysis> {
        if self.downbeats.len() < 4 || self.beats.len() < 16 {
            return None;
        }
        // Each downbeat as the tracked beat it falls on.
        let beat = self.beat() as f32;
        let mut at: Vec<usize> = self
            .downbeats
            .iter()
            .filter_map(|&d| {
                let i = self.beats.partition_point(|&b| b < d);
                [i.checked_sub(1), Some(i)]
                    .into_iter()
                    .flatten()
                    .filter(|&i| i < self.beats.len())
                    .min_by(|&a, &b| (self.beats[a] - d).abs().total_cmp(&(self.beats[b] - d).abs()))
                    .filter(|&i| (self.beats[i] - d).abs() < 0.25 * beat)
            })
            .collect();
        at.dedup();
        // Only a song mostly in bars of four: one whose beats were tracked
        // at half its speed has bars of two all through, and those are its
        // real bars.
        let in_fours: usize = at.windows(2).map(|w| w[1] - w[0]).filter(|&n| n == 4).sum();
        if in_fours * 2 < at.last()? - at.first()? {
            return None;
        }
        let mut kept: Vec<usize> = Vec::with_capacity(at.len());
        let mut changed = false;
        let mut i = 0;
        while i < at.len() {
            // The stretch of short bars starting at this downbeat, if any.
            let (mut j, mut row, mut split) = (i, 0, false);
            while j + 1 < at.len() && at[j + 1] - at[j] <= 3 {
                row = if at[j + 1] - at[j] <= 2 { row + 1 } else { 0 };
                split |= row >= 2;
                j += 1;
            }
            if !split {
                kept.push(at[i]);
                i += 1;
                continue;
            }
            // From this downbeat every four beats, up to the full bar that
            // ends the stretch (`at[j]`, kept), or the song's last beat when
            // the stretch runs to the end.
            let to_end = j + 1 == at.len();
            let until = if to_end { self.beats.len() } else { at[j] };
            kept.extend((at[i]..until).step_by(4));
            changed = true;
            i = if to_end { j + 1 } else { j };
        }
        changed.then(|| Analysis { downbeats: kept.iter().map(|&i| self.beats[i]).collect(), ..self.clone() })
    }

    /// The found downbeat nearest `t`, if one is within `reach` seconds.
    fn downbeat_near(&self, t: f64, reach: f64) -> Option<f64> {
        self.downbeats
            .iter()
            .map(|&d| d as f64)
            .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
            .filter(|d| (d - t).abs() <= reach)
    }

    /// The beat grid of the part of the song from `from` to `to` seconds,
    /// fitted to the beats tracked there and a little either side. Follows
    /// a song whose tempo changes, where the one grid of the whole song
    /// (`bpm`, `grid_start`) cannot. None with too few beats there.
    pub fn local(&self, from: f64, to: f64) -> Option<LocalGrid> {
        const MARGIN: f64 = 2.0;
        if self.beats.len() < 8 {
            return None;
        }
        let numbers = self.beat_numbers();
        let picked: Vec<(f64, f64)> = self
            .beats
            .iter()
            .zip(&numbers)
            .filter(|(&t, _)| (from - MARGIN..=to + MARGIN).contains(&(t as f64)))
            .map(|(&t, &n)| (n as f64, t as f64))
            .collect();
        if picked.len() < 8 {
            return None;
        }
        let (mut a, mut beat) = line_through(&picked)?;
        let on_grid = |a: f64, beat: f64| {
            picked.iter().filter(|(k, t)| (t - (a + beat * k)).abs() < ON_GRID as f64).count()
        };
        let mut on = on_grid(a, beat);
        // A song with a steady tempo overall keeps it here, when that fits
        // the beats about as well: beats tracked a little ragged over a
        // short stretch would otherwise give a tempo a few percent off.
        // Only where the beats sit is fitted then. A song whose tempo really
        // drifts fits much worse at the song's tempo, and keeps its own.
        let global = self.beat();
        if self.steady() && (beat / global - 1.0).abs() <= STEADY_TEMPO {
            let mut offsets: Vec<f64> = picked.iter().map(|(k, t)| t - global * k).collect();
            offsets.sort_by(f64::total_cmp);
            let offset = offsets[offsets.len() / 2];
            let at_global = on_grid(offset, global);
            if at_global + picked.len() / 20 >= on {
                (a, beat, on) = (offset, global, at_global);
            }
        }
        if !(60.0 / FASTEST as f64..=60.0 / SLOWEST as f64).contains(&beat) {
            return None;
        }
        let downbeat = match self.downbeat_near((from + to) / 2.0, (to - from) / 2.0 + MARGIN) {
            // The bar found there, on the grid of the part.
            Some(t) => a + beat * ((t - a) / beat).round(),
            // Without them, the tracked beat nearest the song's first
            // downbeat is one, and so is every fourth beat counted from it.
            None => {
                let first_down = self
                    .beats
                    .iter()
                    .position(|&t| t >= self.grid_start - 0.1)
                    .unwrap_or(0);
                a + beat * numbers[first_down] as f64
            }
        };
        Some(LocalGrid {
            beat,
            downbeat,
            confidence: on as f32 / picked.len() as f32,
            beats: picked.len(),
        })
    }
}

/// The straight line `y = start + slope * x` through points given as (x, y),
/// fitted again without the ones more than twice `ON_GRID` off the first fit.
/// Returns (start, slope): for beats given as (number, time), the first beat's
/// time and the seconds between beats.
pub(crate) fn line_through(picked: &[(f64, f64)]) -> Option<(f64, f64)> {
    let fit = |points: &[(f64, f64)]| -> Option<(f64, f64)> {
        let count = points.len() as f64;
        let (mk, mt) = points.iter().fold((0.0, 0.0), |(a, b), (k, t)| (a + k / count, b + t / count));
        let (mut kk, mut kt) = (0.0, 0.0);
        for (k, t) in points {
            kk += (k - mk) * (k - mk);
            kt += (k - mk) * (t - mt);
        }
        (kk > 0.0).then(|| (mt - kt / kk * mk, kt / kk))
    };
    let (mut a, mut beat) = fit(picked)?;
    let near: Vec<(f64, f64)> =
        picked.iter().copied().filter(|(k, t)| (t - (a + beat * k)).abs() < ON_GRID as f64 * 2.0).collect();
    if near.len() >= 8 {
        (a, beat) = fit(&near)?;
    }
    Some((a, beat))
}

/// A key's name on the Camelot wheel (see [`Analysis::camelot`]).
pub fn camelot(key: u8) -> String {
    let (tonic, minor) = (key as usize % 12, key >= 12);
    // Its relative major gives the number: C major and A minor are 8.
    let major = if minor { (tonic + 3) % 12 } else { tonic };
    format!("{}{}", (major * 7 + 7) % 12 + 1, if minor { 'A' } else { 'B' })
}

/// A key number's name (`Analysis::key`), like A minor.
pub fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = ["C", "D♭", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B"];
    format!("{} {}", NAMES[key as usize % 12], if key >= 12 { "minor" } else { "major" })
}

/// The beat grid of one part of a song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalGrid {
    /// Seconds between beats.
    pub beat: f64,
    /// A downbeat on the grid, in seconds. It may lie outside the part.
    pub downbeat: f64,
    /// The share of the part's beats on the grid, 0 to 1.
    pub confidence: f32,
    /// How many tracked beats the part has.
    pub beats: usize,
}

impl LocalGrid {
    /// Whether the part keeps a steady enough beat to mix on.
    pub fn steady(&self) -> bool {
        self.confidence >= 0.6 && self.beats >= 8
    }

    /// The beat on the grid nearest `t`.
    pub fn nearest_beat(&self, t: f64) -> f64 {
        self.downbeat + ((t - self.downbeat) / self.beat).round() * self.beat
    }

    /// The downbeat on the grid nearest `t`.
    pub fn nearest_downbeat(&self, t: f64) -> f64 {
        let bar = 4.0 * self.beat;
        self.downbeat + ((t - self.downbeat) / bar).round() * bar
    }

    /// The last downbeat at or before `t`.
    pub fn downbeat_before(&self, t: f64) -> f64 {
        let bar = 4.0 * self.beat;
        self.downbeat + ((t - self.downbeat) / bar + 1e-9).floor() * bar
    }
}

// ------------------------------------------------------------------ worker

enum Audio {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// How soon a song is analyzed. The analyzer takes the most urgent first,
/// and those as urgent in the order asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Asked for by hand.
    Now,
    /// The song playing.
    Playing,
    /// The song to play next.
    Next,
    /// Anything else: a playlist's songs, suggestions.
    Later,
}

struct Job {
    video_id: String,
    audio: Audio,
    priority: Priority,
}

struct Worker {
    /// Songs waiting, most urgent first.
    pending: VecDeque<Job>,
    /// The song under way.
    current: Option<String>,
    /// Songs whose audio would not analyze, so they are not tried again
    /// until the next start, or until one is asked for by hand.
    failed: HashSet<String>,
}

impl Worker {
    /// Puts a job in line, or moves a waiting one up if this is more urgent.
    fn enqueue(&mut self, job: Job) {
        if let Some(at) = self.pending.iter().position(|j| j.video_id == job.video_id) {
            if self.pending[at].priority <= job.priority {
                return;
            }
            self.pending.remove(at);
        }
        let at = self.pending.partition_point(|j| j.priority <= job.priority);
        self.pending.insert(at, job);
    }

    /// Whether a song is in line already, moved up in it if this is more
    /// urgent, with the audio it holds.
    fn move_up(&mut self, video_id: &str, priority: Priority) -> bool {
        let Some(at) = self.pending.iter().position(|j| j.video_id == video_id) else { return false };
        if self.pending[at].priority > priority {
            let mut job = self.pending.remove(at).expect("found above");
            job.priority = priority;
            self.enqueue(job);
        }
        true
    }
}

/// Tells the app a song's progress changed without the analyzer working on
/// it: asking the community for it started or ended.
pub(crate) fn changed(video_id: &str) {
    emit(Event::Step(video_id.to_string()));
}

/// Wakes the analysis thread when a job arrives.
static WAKE: std::sync::Condvar = std::sync::Condvar::new();

/// Where a song is in the analyzer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Not waiting: done, or not asked for.
    Idle,
    Waiting,
    /// Being asked of the community's analyses (`analysis_share`), before
    /// it's worked out here.
    Fetching,
    /// Being worked out here.
    Working,
}

/// Where a song is in the analyzer.
pub fn progress(video_id: &str) -> Progress {
    if crate::analysis_share::is_asking(video_id) {
        return Progress::Fetching;
    }
    let worker = worker();
    if worker.current.as_deref() == Some(video_id) {
        Progress::Working
    } else if worker.pending.iter().any(|j| j.video_id == video_id) {
        Progress::Waiting
    } else {
        Progress::Idle
    }
}

/// How far the analyzer is with a song, 0 to 1. 0 when it is not working
/// on it.
pub fn fraction(video_id: &str) -> f32 {
    if worker().current.as_deref() == Some(video_id) {
        STEP.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0
    } else {
        0.0
    }
}

/// The analyzer's progress with the song under way, in thousandths.
static STEP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

thread_local! {
    /// The part of the whole job (from, to) the step being worked on fills.
    static STAGE: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 1.0)) };
}

/// Says how far the song under way has got, 0 to 1 of the whole job. Only
/// says so to the app every couple of percent.
fn report(fraction: f32) {
    let now = (fraction.clamp(0.0, 1.0) * 1000.0) as u32;
    let before = STEP.swap(now, std::sync::atomic::Ordering::Relaxed);
    if now.abs_diff(before) >= 20 {
        let current = worker().current.clone();
        if let Some(id) = current {
            emit(Event::Step(id));
        }
    }
}

/// How far through the step being worked on, 0 to 1.
fn report_stage(x: f32) {
    let (from, to) = STAGE.with(|s| s.get());
    report(from + (to - from) * x.clamp(0.0, 1.0));
}

fn worker() -> std::sync::MutexGuard<'static, Worker> {
    static WORKER: OnceLock<Mutex<Worker>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("analysis".into())
                .spawn(move || {
                    crate::karaoke::step_back();
                    loop {
                        let job = {
                            let mut waiting = worker();
                            loop {
                                if let Some(job) = waiting.pending.pop_front() {
                                    waiting.current = Some(job.video_id.clone());
                                    break job;
                                }
                                waiting = WAKE.wait(waiting).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let video_id = job.video_id;
                        // Someone may have done it already: asked ahead of
                        // its turn (`queue`), or asked now.
                        if crate::library::has_analysis(&video_id) || crate::analysis_share::fetch_now(&video_id) {
                            worker().current = None;
                            emit(Event::Ready(video_id));
                            continue;
                        }
                        STEP.store(0, std::sync::atomic::Ordering::Relaxed);
                        emit(Event::Started(video_id.clone()));
                        let result = match job.audio {
                            Audio::Bytes(bytes) => analyze_source(Box::new(std::io::Cursor::new(bytes))),
                            Audio::File(path) => std::fs::File::open(&path)
                                .map_err(|e| e.to_string())
                                .and_then(|file| analyze_source(Box::new(file))),
                        };
                        let failed = result.is_err();
                        match result {
                            Ok(analysis) => {
                                crate::library::save_analysis(&video_id, &analysis);
                                crate::analysis_share::upload(&video_id, &analysis);
                            }
                            Err(message) => eprintln!("analysis of {video_id}: {message}"),
                        }
                        // Not current any more before the app hears of it, so
                        // it finds the song done.
                        let idle = {
                            let mut done = worker();
                            done.current = None;
                            if failed {
                                done.failed.insert(video_id.clone());
                            }
                            done.pending.is_empty()
                        };
                        // Nothing more to do for now: give back the model's memory.
                        #[cfg(feature = "beat-model")]
                        if idle {
                            crate::beat_model::release();
                        }
                        #[cfg(not(feature = "beat-model"))]
                        let _ = idle;
                        emit(Event::Ready(video_id));
                    }
                })
                .expect("cannot start the analysis thread");
            Mutex::new(Worker {
                pending: VecDeque::new(),
                current: None,
                failed: HashSet::new(),
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Whether songs are analyzed at all. An app that never beat matches (the
/// phone's) turns it off, to spare the battery.
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A song's analysis came from another device of the account: told as done.
pub(crate) fn announce(video_id: &str) {
    emit(Event::Ready(video_id.to_string()));
}

/// Songs wanted sooner than whenever their audio turns up: the song
/// playing and the next one in a mix, which are streamed, so only analyzed
/// once their whole file has come in. They then go ahead of the rest.
static SOON: Mutex<Option<std::collections::HashMap<String, Priority>>> = Mutex::new(None);

/// The song `video_id` is wanted at `priority`: moved up if it is waiting,
/// analyzed now from a file it has, and otherwise taken at that priority
/// when its audio comes (`submit`), not behind the songs asked for later.
pub fn want_soon(video_id: &str, priority: Priority) {
    if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) || crate::library::has_analysis(video_id) {
        return;
    }
    {
        let mut soon = SOON.lock().unwrap_or_else(|e| e.into_inner());
        let soon = soon.get_or_insert_with(Default::default);
        if soon.len() > 50 {
            soon.clear();
        }
        let wanted = soon.entry(video_id.to_string()).or_insert(priority);
        *wanted = (*wanted).min(priority);
    }
    let mut worker = worker();
    if worker.current.as_deref() == Some(video_id) || worker.failed.contains(video_id) {
        return;
    }
    if worker.move_up(video_id, priority) {
        return;
    }
    drop(worker);
    let file = crate::local_library::file_for(video_id).or_else(|| crate::offline::saved_file(video_id));
    if let Some(file) = file {
        queue(video_id, priority, || Some(Audio::File(file)));
    }
}

/// Only `keep` (the song playing and the next one) are still wanted soon:
/// a song taken out of the queue, or moved back, goes behind the rest
/// rather than ahead of the song that is next now.
pub fn keep_soon(keep: &[&str]) {
    {
        let mut soon = SOON.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(soon) = soon.as_mut() {
            soon.retain(|id, _| keep.contains(&id.as_str()));
        }
    }
    worker().demote_except(keep);
}

impl Worker {
    /// Songs waiting as the one playing or the next that are neither any
    /// more go behind the rest. Asked for by hand stays first.
    fn demote_except(&mut self, keep: &[&str]) {
        let stale: Vec<usize> = (0..self.pending.len())
            .filter(|&n| {
                let job = &self.pending[n];
                matches!(job.priority, Priority::Playing | Priority::Next) && !keep.contains(&job.video_id.as_str())
            })
            .collect();
        for n in stale.into_iter().rev() {
            let mut job = self.pending.remove(n).expect("found above");
            job.priority = Priority::Later;
            self.enqueue(job);
        }
    }
}

/// The status line while a mix waits on a song's analysis, the playing
/// song's first: "Analysing this song" once it is in the analyzer (asked of
/// the community, in line or worked on), "Downloading next song" while its
/// audio is coming in. None when neither song holds the mix up, or nothing
/// is under way for it yet (the next song while paused, say), so a busy
/// line never stays up for a wait nothing is working on.
/// `playing` and `next` are songs only, never videos.
pub fn mix_wait(playing: Option<&str>, next: Option<&str>) -> Option<String> {
    [(playing, "this song"), (next, "next song")].into_iter().find_map(|(id, which)| {
        let id = id.filter(|id| outstanding(id))?;
        match progress(id) {
            Progress::Idle if crate::offline::coming_in(id) => Some(format!("Downloading {which}")),
            Progress::Idle => None,
            _ => Some(format!("Analysing {which}")),
        }
    })
}

/// Whether `video_id` is still to be analyzed here: not done, not failed,
/// and analysis on. For the status line while a mix waits on it.
pub fn outstanding(video_id: &str) -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
        && !crate::library::has_analysis(video_id)
        && !worker().failed.contains(video_id)
}

fn queue(video_id: &str, priority: Priority, audio: impl FnOnce() -> Option<Audio>) {
    if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let soon = SOON.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.get(video_id).copied());
    let priority = soon.map_or(priority, |s| s.min(priority));
    if crate::library::has_analysis(video_id) {
        // Done here, but maybe better on another device of the account.
        crate::analysis_share::want(video_id);
        return;
    }
    let mut worker = worker();
    if worker.current.as_deref() == Some(video_id) {
        return;
    }
    // Asked for by hand, a song that failed is tried again.
    if priority == Priority::Now {
        worker.failed.remove(video_id);
    }
    if worker.failed.contains(video_id) {
        return;
    }
    if !worker.move_up(video_id, priority) {
        // With nothing to work it out from here, another device of the
        // account may have it.
        let Some(audio) = audio() else {
            drop(worker);
            crate::analysis_share::want(video_id);
            return;
        };
        worker.enqueue(Job { video_id: video_id.to_string(), audio, priority });
    }
    drop(worker);
    // Asked of the community now, with the other songs coming up, so the
    // worker finds it done when its turn comes.
    crate::analysis_share::want(video_id);
    WAKE.notify_one();
}

/// Analyzes a song from its saved file, if it has one and no analysis yet.
pub fn request(video_id: &str) {
    request_at(video_id, Priority::Later);
}

/// As `request`, and moves a song already waiting up to `priority`.
pub fn request_at(video_id: &str, priority: Priority) {
    queue(video_id, priority, || crate::local_library::file_for(video_id).or_else(|| crate::offline::saved_file(video_id)).map(Audio::File));
}

/// Analyzes a song on the calling thread, from a whole copy of its file,
/// and keeps and shares it as the worker does, unless it has one. For what
/// waits on it (Tonearm Mixes, Tonearm Lab), so it runs even where analysis
/// is off.
pub fn analyze_now(video_id: &str, bytes: Vec<u8>) -> Result<(), String> {
    if crate::library::has_analysis(video_id) || crate::analysis_share::fetch_now(video_id) {
        return Ok(());
    }
    let analysis = analyze_source(Box::new(std::io::Cursor::new(bytes))).inspect_err(|e| eprintln!("analysis of {video_id}: {e}"))?;
    crate::library::save_analysis(video_id, &analysis);
    crate::analysis_share::upload(video_id, &analysis);
    emit(Event::Ready(video_id.to_string()));
    Ok(())
}

/// Gives back the beat model's memory after `analyze_now`, unless the
/// worker is using it.
pub fn rest() {
    #[cfg(feature = "beat-model")]
    {
        let worker = worker();
        if worker.current.is_none() && worker.pending.is_empty() {
            drop(worker);
            crate::beat_model::release();
        }
    }
}

/// Analyzes a song from a whole copy of its file just fetched, if it has
/// no analysis yet.
pub fn submit(video_id: &str, bytes: &[u8]) {
    submit_at(video_id, bytes, Priority::Later);
}

pub fn submit_at(video_id: &str, bytes: &[u8], priority: Priority) {
    queue(video_id, priority, || Some(Audio::Bytes(bytes.to_vec())));
}

// ---------------------------------------------------------------- decoding

/// The onset curve of a whole audio file, and its frames a second: what
/// `video_sync` lines a song and its music video up by.
pub(crate) fn onsets_of(bytes: Vec<u8>) -> Result<(Vec<f32>, f32), String> {
    let (native, native_rate) = decode_mono(Box::new(std::io::Cursor::new(bytes)))?;
    let (samples, rate) = decimate(&native, native_rate);
    Ok(onset_curve(&samples, rate))
}

/// The onset curve of mono samples, and its frames a second.
pub fn onset_curve(samples: &[f32], rate: f32) -> (Vec<f32>, f32) {
    let mut flux = Vec::new();
    let mut previous = vec![0.0f32; FRAME / 2];
    spectra(samples, FRAME, HOP, |_, magnitude| {
        let mut all = 0.0;
        for k in 1..FRAME / 2 {
            let now = (1.0 + 100.0 * magnitude[k]).ln();
            all += (now - previous[k]).max(0.0);
            previous[k] = now;
        }
        flux.push(all);
    });
    (normalized(&flux), rate / HOP as f32)
}

/// Analyzes a song file, on the calling thread.
#[cfg(test)]
pub fn analyze_file(path: &std::path::Path) -> Result<Analysis, String> {
    analyze_source(Box::new(std::fs::File::open(path).map_err(|e| e.to_string())?))
}

fn analyze_source(source: Box<dyn symphonia::core::io::MediaSource>) -> Result<Analysis, String> {
    // How much of the whole job each step is: decoding, the rhythm and key,
    // then the network for the bars where there is one.
    let model = cfg!(feature = "beat-model");
    let (decoded, rhythm_done) = (0.10, if model { 0.40 } else { 1.0 });
    report(0.01);
    let (native, native_rate) = decode_mono(source)?;
    let (samples, rate) = decimate(&native, native_rate);
    if samples.len() < (rate * 10.0) as usize {
        return Err("too short to analyze".into());
    }
    report(decoded);
    STAGE.with(|s| s.set((decoded, rhythm_done)));
    #[allow(unused_mut)]
    let mut analysis = analyze(&samples, rate);
    report(rhythm_done);
    // Which beat starts each bar, which the rhythm alone cannot tell: from
    // a neural network where there is one. The bars found from the rhythm
    // stay when it finds nothing.
    #[cfg(feature = "beat-model")]
    if let Some(bars) = crate::beat_model::bars(&native, native_rate, &analysis.beats, &|x| {
        report(rhythm_done + (1.0 - rhythm_done) * x)
    }) {
        analysis.grid_start = bars[0];
        analysis.downbeats = bars;
    }
    Ok(analysis)
}

/// The song in mono at its own rate, and that rate.
fn decode_mono(source: Box<dyn symphonia::core::io::MediaSource>) -> Result<(Vec<f32>, f32), String> {
    use rodio::Source;
    // Rate zero keeps the song's own rate, with no resampling.
    let track = crate::decode::Track::open(source, 0)?;
    let channels = track.channels().max(1) as usize;
    let rate = track.source_rate().max(1) as f32;
    let mut out = Vec::with_capacity(track.total_duration().map_or(0, |d| (d.as_secs_f32() * rate) as usize + 1));
    let (mut sum, mut count) = (0.0f32, 0usize);
    let scale = 1.0 / channels as f32;
    for sample in track {
        sum += sample;
        count += 1;
        if count == channels {
            out.push(sum * scale);
            sum = 0.0;
            count = 0;
        }
    }
    Ok((out, rate))
}

/// The song at about `TARGET_RATE`, and the rate it came out at. Averaging
/// is a rough low pass, but enough for onsets and pitch.
fn decimate(mono: &[f32], rate: f32) -> (Vec<f32>, f32) {
    let factor = (rate / TARGET_RATE).round().max(1.0) as usize;
    let out = mono.chunks_exact(factor).map(|c| c.iter().sum::<f32>() / factor as f32).collect();
    (out, rate / factor as f32)
}

// ------------------------------------------------------------------- FFT

/// A radix 2 complex FFT of one fixed size.
pub(crate) struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    reverse: Vec<usize>,
}

impl Fft {
    pub(crate) fn new(n: usize) -> Fft {
        assert!(n.is_power_of_two());
        let bits = n.trailing_zeros();
        let reverse = (0..n)
            .map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (usize::BITS - bits) })
            .collect();
        let angle = |k: usize| -2.0 * std::f64::consts::PI * k as f64 / n as f64;
        Fft {
            n,
            cos: (0..n / 2).map(|k| angle(k).cos() as f32).collect(),
            sin: (0..n / 2).map(|k| angle(k).sin() as f32).collect(),
            reverse,
        }
    }

    pub(crate) fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        for i in 0..n {
            let j = self.reverse[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= n {
            let half = size / 2;
            let stride = n / size;
            for start in (0..n).step_by(size) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * stride], self.sin[k * stride]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size *= 2;
        }
    }
}

pub(crate) fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
        .collect()
}

/// The magnitude spectrum of each frame, `hop` apart, handed to `each`
/// with its index.
fn spectra(samples: &[f32], frame: usize, hop: usize, mut each: impl FnMut(usize, &[f32])) {
    if samples.len() < frame {
        return;
    }
    let fft = Fft::new(frame);
    let window = hann(frame);
    let (mut re, mut im) = (vec![0.0; frame], vec![0.0; frame]);
    let mut magnitude = vec![0.0; frame / 2];
    for (index, start) in (0..=samples.len() - frame).step_by(hop).enumerate() {
        for i in 0..frame {
            re[i] = samples[start + i] * window[i];
            im[i] = 0.0;
        }
        fft.run(&mut re, &mut im);
        for k in 0..frame / 2 {
            magnitude[k] = (re[k] * re[k] + im[k] * im[k]).sqrt();
        }
        each(index, &magnitude);
    }
}

// ---------------------------------------------------------------- analysis

/// Everything at once, from mono samples at `rate`.
fn analyze(samples: &[f32], rate: f32) -> Analysis {
    let length = samples.len() as f32 / rate;
    let frame_rate = rate / HOP as f32;
    // A frame's time is its centre, moved to where its onsets really are.
    let frame_time = |f: f32| (f * HOP as f32 + FRAME as f32 / 2.0) / rate + ONSET_LEAD;
    let bin_hz = rate / FRAME as f32;
    let low_top = (150.0 / bin_hz).ceil() as usize;
    let (mid_from, high_from) = ((250.0 / bin_hz) as usize, (2500.0 / bin_hz) as usize);

    let mut flux = Vec::new();
    let mut low_flux = Vec::new();
    let mut bands: Vec<[f32; 3]> = Vec::new();
    let mut previous = vec![0.0f32; FRAME / 2];
    let mut current = vec![0.0f32; FRAME / 2];
    spectra(samples, FRAME, HOP, |_, magnitude| {
        let (mut all, mut low) = (0.0, 0.0);
        let mut energy = [0.0f32; 3];
        for k in 1..FRAME / 2 {
            // Compressed, so quiet notes count as well as loud ones.
            current[k] = (1.0 + 100.0 * magnitude[k]).ln();
            let rise = (current[k] - previous[k]).max(0.0);
            all += rise;
            if k <= low_top {
                low += rise;
            }
            let band = if k < mid_from { 0 } else if k < high_from { 1 } else { 2 };
            energy[band] += magnitude[k] * magnitude[k];
        }
        std::mem::swap(&mut previous, &mut current);
        flux.push(all);
        low_flux.push(low);
        bands.push(energy.map(f32::sqrt));
    });

    report_stage(0.4);
    let onsets = normalized(&flux);
    let lows = normalized(&low_flux);
    // Each likely tempo, tracked. The one whose beats keep best to a grid
    // wins, the first guess on a near tie.
    let mut best: Option<(Vec<f32>, (f32, f32, f32))> = None;
    for (i, period) in tempo_periods(&onsets, frame_rate).into_iter().enumerate() {
        let beats: Vec<f32> = track_beats(&onsets, period).iter().map(|&f| frame_time(f as f32)).collect();
        let grid = fit_grid(&onsets, period, frame_time, frame_rate, &beats);
        let margin = if i == 0 { 0.0 } else { 0.05 };
        if best.as_ref().is_none_or(|(_, b)| grid.2 > b.2 + margin) {
            best = Some((beats, grid));
        }
    }
    let (beats, (bpm, offset, bpm_confidence)) = best.unwrap_or_default();

    report_stage(0.7);
    let chroma = chroma_frames(samples, rate);
    report_stage(0.85);
    let chroma_time = |i: usize| (i * CHROMA_HOP + CHROMA_FRAME / 2) as f32 / rate;
    let beat = 60.0 / bpm;
    let first = beats.first().copied().unwrap_or(0.0);
    let onset_frame = |t: f32| ((t - frame_time(0.0)) * frame_rate).round();
    let downbeats = find_downbeats(&beats, &lows, &bands, &chroma, onset_frame, chroma_time);
    let grid_start = if bpm > 0.0 {
        let phase = downbeat_phase(&lows, &chroma, onset_frame, chroma_time, offset, beat, length);
        // The first downbeat at or after the first tracked beat.
        let mut start = offset + phase as f32 * beat;
        let bar = 4.0 * beat;
        start -= ((start - first + beat / 2.0) / bar).floor() * bar;
        // The bars found one by one know better where the song starts.
        if let Some(&down) = downbeats.first() {
            start += ((down - start) / beat).round() * beat;
            start -= ((start - first + beat / 2.0) / bar).floor() * bar;
        }
        start
    } else {
        0.0
    };
    let (key, key_confidence) = find_key(&chroma);

    Analysis {
        length,
        bpm,
        bpm_confidence,
        grid_start,
        beats,
        downbeats,
        key,
        key_confidence,
        waveform: waveform(&bands),
    }
}

/// Divided by its standard deviation, as the beat tracker's weights expect.
fn normalized(values: &[f32]) -> Vec<f32> {
    let n = values.len().max(1) as f32;
    let mean = values.iter().sum::<f32>() / n;
    let deviation = (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n).sqrt();
    let scale = if deviation > 0.0 { 1.0 / deviation } else { 0.0 };
    values.iter().map(|v| v * scale).collect()
}

/// Frames between beats, from the onset curve's autocorrelation. Weighted
/// towards 120 BPM, as half and double the tempo repeat nearly as well.
///
/// The first is the best guess. Any after it are a third faster or slower
/// and nearly as likely: triplet hi-hats and 3+3+2 rhythms, as in drill,
/// repeat at those lags too. Tracking the beats at each tells them apart.
fn tempo_periods(onsets: &[f32], frame_rate: f32) -> Vec<f32> {
    let n = onsets.len();
    let mean = onsets.iter().sum::<f32>() / n.max(1) as f32;
    let centred: Vec<f32> = onsets.iter().map(|v| v - mean).collect();
    let shortest = (frame_rate * 60.0 / FASTEST).floor() as usize;
    let longest = (frame_rate * 60.0 / SLOWEST).ceil() as usize;
    // Out to four of the slowest beats, to see bars.
    let most = (longest * 4 + 4).min(n.saturating_sub(1));
    let ac: Vec<f32> = (0..=most)
        .map(|lag| {
            centred[..n - lag]
                .iter()
                .zip(&centred[lag..])
                .map(|(a, b)| a * b)
                .sum::<f32>()
                / (n - lag) as f32
        })
        .collect();
    let at = |lag: usize| ac.get(lag).copied().unwrap_or(0.0).max(0.0);
    let mut best = (shortest.max(1), f32::MIN);
    for lag in shortest.max(1)..=longest.min(most) {
        let bpm = frame_rate * 60.0 / lag as f32;
        let prior = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp();
        // A beat repeats at twice its lag too. Half the tempo would not.
        let score = prior * (at(lag) + 0.5 * at(lag * 2));
        if score > best.1 {
            best = (lag, score);
        }
    }
    // The highest repeat within 2% of a lag.
    let peak = |lag: f32| -> (usize, f32) {
        let (from, to) = ((lag * 0.98).floor() as usize, (lag * 1.02).ceil() as usize);
        (from.max(1)..=to.max(1))
            .map(|l| (l, at(l)))
            .fold((lag.round() as usize, f32::MIN), |b, c| if c.1 > b.1 { c } else { b })
    };
    // A real beat repeats at the half bar and, above all, the bar.
    let metre = |lag: f32| peak(lag).1 + peak(2.0 * lag).1 + 2.0 * peak(4.0 * lag).1;
    let found = metre(best.0 as f32);
    let mut lags = vec![best.0];
    for ratio in [4.0 / 3.0, 3.0 / 4.0, 3.0 / 2.0, 2.0 / 3.0] {
        let lag = peak(best.0 as f32 * ratio).0;
        if (shortest.max(1)..=longest).contains(&lag) && metre(lag as f32) > 0.9 * found && !lags.contains(&lag) {
            lags.push(lag);
        }
    }
    // Between frames, from each peak's neighbours.
    lags.into_iter()
        .map(|lag| {
            if lag == 0 || lag + 1 > most {
                return lag.max(1) as f32;
            }
            let (a, b, c) = (ac[lag - 1], ac[lag], ac[lag + 1]);
            let bend = a - 2.0 * b + c;
            let shift = if bend < 0.0 { (0.5 * (a - c) / bend).clamp(-0.5, 0.5) } else { 0.0 };
            lag as f32 + shift
        })
        .collect()
}

/// Beat frames by dynamic programming: each frame's best score is its own
/// onset plus the best earlier beat, less a penalty for straying from the
/// tempo. The best path back from the end is the beats.
fn track_beats(onsets: &[f32], period: f32) -> Vec<usize> {
    let n = onsets.len();
    if n == 0 || period < 2.0 {
        return Vec::new();
    }
    // Onsets near each frame count, the nearest the most.
    let reach = period.round() as isize;
    let kernel: Vec<f32> = (-reach..=reach)
        .map(|i| (-0.5 * (i as f32 * 32.0 / period).powi(2)).exp())
        .collect();
    let local: Vec<f32> = (0..n as isize)
        .map(|t| {
            kernel
                .iter()
                .enumerate()
                .map(|(k, w)| {
                    let at = t + k as isize - reach;
                    if (0..n as isize).contains(&at) {
                        w * onsets[at as usize]
                    } else {
                        0.0
                    }
                })
                .sum()
        })
        .collect();
    const TIGHTNESS: f32 = 100.0;
    let (near, far) = ((period / 2.0).round() as usize, (period * 2.0).round() as usize);
    let mut score = vec![0.0f32; n];
    let mut back = vec![usize::MAX; n];
    for t in 0..n {
        let mut best = (usize::MAX, f32::MIN);
        if t >= near {
            for from in t.saturating_sub(far)..=t - near {
                let gap = (t - from) as f32 / period;
                let s = score[from] - TIGHTNESS * gap.ln().powi(2);
                if s > best.1 {
                    best = (from, s);
                }
            }
        }
        if best.0 != usize::MAX && best.1 > 0.0 {
            score[t] = local[t] + best.1;
            back[t] = best.0;
        } else {
            score[t] = local[t];
        }
    }
    // The last beat: the best scoring frame in the last beat or so.
    let tail = n.saturating_sub(period.ceil() as usize + 1);
    let mut t = (tail..n).max_by(|&a, &b| score[a].total_cmp(&score[b])).unwrap_or(n - 1);
    let mut beats = vec![t];
    while back[t] != usize::MAX {
        t = back[t];
        beats.push(t);
    }
    beats.reverse();
    // Quiet ends have no beat to follow. Trim beats there.
    let mut strengths: Vec<f32> = beats.iter().map(|&b| local[b]).collect();
    strengths.sort_by(f32::total_cmp);
    let floor = 0.25 * strengths.get(strengths.len() / 2).copied().unwrap_or(0.0);
    let first = beats.iter().position(|&b| local[b] >= floor).unwrap_or(0);
    let last = beats.iter().rposition(|&b| local[b] >= floor).unwrap_or(0);
    beats.truncate(last + 1);
    beats.drain(..first);
    beats
}

/// The beat grid: the BPM, a beat on the grid in seconds, and the share of
/// tracked beats that sit on it.
///
/// The grid is the period and phase whose beats land on the most onset
/// strength across the whole song, searched near the tempo estimate. Over
/// hundreds of beats that pins the tempo to a few hundredths of a BPM, and
/// a skipped or doubled beat in the tracking cannot throw it.
fn fit_grid(
    onsets: &[f32],
    rough: f32,
    frame_time: impl Fn(f32) -> f32,
    frame_rate: f32,
    beats: &[f32],
) -> (f32, f32, f32) {
    let n = onsets.len();
    if beats.len() < 8 || rough < 2.0 || n < (rough * 16.0) as usize {
        return (0.0, 0.0, 0.0);
    }
    // For the coarse search, each frame's strongest onset nearby, so a hit
    // a frame early or late still counts. The fine search uses the onsets
    // as they are, so the grid lands on the hits and not a frame early.
    let peaks: Vec<f32> = (0..n)
        .map(|t| onsets[t.saturating_sub(1)..(t + 2).min(n)].iter().copied().fold(0.0, f32::max))
        .collect();
    let comb = |curve: &[f32], period: f64, phase: f64| {
        let mut sum = 0.0f32;
        let mut t = phase;
        while t < (n - 1) as f64 {
            let i = t as usize;
            let f = (t - i as f64) as f32;
            sum += curve[i] + (curve[i + 1] - curve[i]) * f;
            t += period;
        }
        sum
    };
    let search = |curve: &[f32], periods: Vec<f64>, phases: &dyn Fn(f64) -> Vec<f64>| {
        let mut best = (rough as f64, 0.0f64, f32::MIN);
        for period in periods {
            for phase in phases(period) {
                let score = comb(curve, period, phase);
                if score > best.2 {
                    best = (period, phase, score);
                }
            }
        }
        (best.0, best.1)
    };
    // The period within 4% of the estimate, then closer.
    let coarse: Vec<f64> = (-80..=80).map(|k| rough as f64 * (1.0 + k as f64 * 0.0005)).collect();
    let whole = |period: f64| -> Vec<f64> { (0..(period * 2.0).ceil() as usize).map(|i| i as f64 * 0.5).collect() };
    let (period, phase) = search(&peaks, coarse, &whole);
    let fine: Vec<f64> = (-25..=25).map(|k| period * (1.0 + k as f64 * 0.00002)).collect();
    let near = move |_: f64| -> Vec<f64> { (-20..=20).map(|i| (phase + i as f64 * 0.05).max(0.0)).collect() };
    let (period, phase) = search(onsets, fine, &near);

    let beat = period / frame_rate as f64;
    let offset = frame_time(phase as f32) as f64;
    let on = beats
        .iter()
        .filter(|&&t| {
            let along = (t as f64 - offset) / beat;
            ((along - along.round()) * beat).abs() < ON_GRID as f64
        })
        .count();
    ((60.0 / beat) as f32, offset as f32, on as f32 / beats.len() as f32)
}

/// The downbeats among the tracked `beats`, in seconds.
///
/// Each beat gets a score for how much it sounds like a bar's first: the
/// bass hits hard and the chords change there. Then the best way through,
/// counting one to four along the beats, with the strongest beats counted
/// one. A beat the tracker skipped is counted too. The count only starts
/// over where the music says so for bars on end, as where a song drops a
/// beat or adds two, so one stray accent cannot shift it.
fn find_downbeats(
    beats: &[f32],
    lows: &[f32],
    bands: &[[f32; 3]],
    chroma: &[[f32; 12]],
    onset_frame: impl Fn(f32) -> f32,
    chroma_time: impl Fn(usize) -> f32,
) -> Vec<f32> {
    // What starting the count over costs, in accents: some ten bars of
    // clear evidence. Any less and the count wanders in steady songs.
    const RESTART: f32 = 40.0;
    let n = beats.len();
    if n < 16 {
        return Vec::new();
    }
    // How many beats each step along the tracked beats is.
    let gaps: Vec<f32> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let steps: Vec<usize> = (0..gaps.len())
        .map(|i| {
            let mut near: Vec<f32> = gaps[i.saturating_sub(4)..(i + 5).min(gaps.len())].to_vec();
            near.sort_by(f32::total_cmp);
            let usual = near[near.len() / 2].max(1e-3);
            ((gaps[i] / usual).round() as usize).clamp(1, 4)
        })
        .collect();
    // Each beat's pitch classes, up to the next beat.
    let mut per_beat: Vec<[f32; 12]> = Vec::with_capacity(n);
    let mut c = 0;
    for i in 0..n {
        let from = beats[i];
        let to = beats.get(i + 1).copied().unwrap_or(from + gaps[gaps.len() - 1]);
        while c < chroma.len() && chroma_time(c) < from {
            c += 1;
        }
        let mut sum = [0.0f32; 12];
        let mut k = c;
        while k < chroma.len() && chroma_time(k) < to {
            for p in 0..12 {
                sum[p] += chroma[k][p];
            }
            k += 1;
        }
        per_beat.push(sum);
    }
    let distance = |a: &[f32; 12], b: &[f32; 12]| {
        let dot: f32 = (0..12).map(|p| a[p] * b[p]).sum();
        let size = |v: &[f32; 12]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        let both = size(a) * size(b);
        if both > 0.0 { 1.0 - dot / both } else { 0.0 }
    };
    let add = |a: &[f32; 12], b: &[f32; 12]| -> [f32; 12] { std::array::from_fn(|p| a[p] + b[p]) };
    let bass: Vec<f32> = beats
        .iter()
        .map(|&t| {
            let at = onset_frame(t) as i64;
            (at - 2..=at + 2)
                .filter_map(|f| usize::try_from(f).ok().and_then(|f| lows.get(f).copied()))
                .fold(0.0f32, f32::max)
        })
        .collect();
    // The two beats before against the two from here.
    let change: Vec<f32> = (0..n)
        .map(|i| {
            if i >= 2 && i + 2 <= n {
                distance(&add(&per_beat[i - 2], &per_beat[i - 1]), &add(&per_beat[i], &per_beat[i + 1]))
            } else {
                0.0
            }
        })
        .collect();
    // On one scale each, so neither drowns out the other.
    let standard = |v: &[f32]| -> Vec<f32> {
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let spread = (v.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / v.len() as f32).sqrt();
        v.iter()
            .map(|x| if spread > 0.0 { ((x - mean) / spread).clamp(-3.0, 3.0) } else { 0.0 })
            .collect()
    };
    // How much louder the two beats from here are than the two before:
    // sections, drops and the beat coming in all start on a downbeat.
    let loudness: Vec<f32> = beats
        .iter()
        .map(|&t| {
            let from = onset_frame(t).max(0.0) as usize;
            let to = onset_frame(t + gaps[0].max(0.1)).max(0.0) as usize;
            let frames = &bands[from.min(bands.len())..to.min(bands.len())];
            let sum: f32 = frames.iter().map(|b| b[0] + b[1] + b[2]).sum();
            (1e-6 + sum / frames.len().max(1) as f32).ln()
        })
        .collect();
    let jump: Vec<f32> = (0..n)
        .map(|i| {
            if i >= 2 && i + 2 <= n {
                ((loudness[i] + loudness[i + 1]) - (loudness[i - 2] + loudness[i - 1])).max(0.0)
            } else {
                0.0
            }
        })
        .collect();
    let (bass, change, jump) = (standard(&bass), standard(&change), standard(&jump));
    let accent: Vec<f32> = (0..n).map(|i| bass[i] + 1.5 * change[i] + jump[i]).collect();

    // Viterbi over where in the bar each beat falls, 0 being the downbeat.
    let mut score: [f32; 4] = std::array::from_fn(|p| if p == 0 { accent[0] } else { 0.0 });
    let mut back = vec![[0u8; 4]; n];
    for i in 1..n {
        let step = steps[i - 1];
        let top = (0..4).max_by(|&a, &b| score[a].total_cmp(&score[b])).unwrap_or(0);
        let restart = score[top] - RESTART;
        let mut next = [0.0f32; 4];
        for q in 0..4 {
            // Counted on from the beat before, or the count started over.
            let from = (q + 4 * 4 - step) % 4;
            let (best, came) = if score[from] >= restart { (score[from], from) } else { (restart, top) };
            next[q] = best + if q == 0 { accent[i] } else { 0.0 };
            back[i][q] = came as u8;
        }
        score = next;
    }
    let mut p = (0..4).max_by(|&a, &b| score[a].total_cmp(&score[b])).unwrap_or(0);
    let mut place = vec![0usize; n];
    for i in (0..n).rev() {
        place[i] = p;
        p = back[i][p] as usize;
    }
    // A downbeat on each beat counted one, and between beats where the
    // tracker skipped one that would have been.
    let mut out = Vec::new();
    for i in 0..n {
        if place[i] == 0 {
            out.push(beats[i]);
        }
        if i + 1 < n && steps[i] > 1 {
            for k in 1..steps[i] {
                if (place[i] + k) % 4 == 0 {
                    out.push(beats[i] + gaps[i] * k as f32 / steps[i] as f32);
                }
            }
        }
    }
    out
}

/// Which beat of four is the downbeat, counting from `offset`. Bars start
/// where the bass hits hardest and where the chords change.
fn downbeat_phase(
    lows: &[f32],
    chroma: &[[f32; 12]],
    onset_frame: impl Fn(f32) -> f32,
    chroma_time: impl Fn(usize) -> f32,
    offset: f32,
    beat: f32,
    length: f32,
) -> usize {
    // Every grid beat in the song.
    let first = (-offset / beat).ceil() as i64;
    let last = ((length - offset) / beat).floor() as i64;
    if last - first < 16 {
        return 0;
    }
    // Each beat's pitch classes, for the chord changes.
    let mut per_beat: Vec<[f32; 12]> = Vec::new();
    let mut c = 0;
    for n in first..=last {
        let (from, to) = (offset + n as f32 * beat, offset + (n + 1) as f32 * beat);
        let mut sum = [0.0f32; 12];
        while c < chroma.len() && chroma_time(c) < from {
            c += 1;
        }
        let mut k = c;
        while k < chroma.len() && chroma_time(k) < to {
            for p in 0..12 {
                sum[p] += chroma[k][p];
            }
            k += 1;
        }
        per_beat.push(sum);
    }
    let distance = |a: &[f32; 12], b: &[f32; 12]| {
        let dot: f32 = (0..12).map(|p| a[p] * b[p]).sum();
        let size = |v: &[f32; 12]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        let both = size(a) * size(b);
        if both > 0.0 { 1.0 - dot / both } else { 0.0 }
    };
    let mut scores = [0.0f32; 4];
    let mut counts = [0usize; 4];
    for (i, n) in (first..=last).enumerate() {
        let phase = n.rem_euclid(4) as usize;
        let at = onset_frame(offset + n as f32 * beat);
        let bass = (-2..=2)
            .filter_map(|d| {
                let f = at as i64 + d;
                (f >= 0).then(|| lows.get(f as usize).copied()).flatten()
            })
            .fold(0.0f32, f32::max);
        // The two beats before against the two from here.
        let change = if i >= 2 && i + 2 <= per_beat.len() {
            let add = |a: &[f32; 12], b: &[f32; 12]| std::array::from_fn(|p| a[p] + b[p]);
            distance(&add(&per_beat[i - 2], &per_beat[i - 1]), &add(&per_beat[i], &per_beat[i + 1]))
        } else {
            0.0
        };
        scores[phase] += bass + 4.0 * change;
        counts[phase] += 1;
    }
    (0..4)
        .max_by(|&a, &b| {
            let mean = |p: usize| scores[p] / counts[p].max(1) as f32;
            mean(a).total_cmp(&mean(b))
        })
        .unwrap_or(0)
}

/// How strong each pitch class is in each pitch frame.
fn chroma_frames(samples: &[f32], rate: f32) -> Vec<[f32; 12]> {
    let bin_hz = rate / CHROMA_FRAME as f32;
    // Each bin's pitch class and weight, over the five whole octaves from
    // C2, so no pitch class gets an octave more than the rest. Bins between
    // two semitones count less.
    let bins: Vec<(usize, usize, f32)> = (1..CHROMA_FRAME / 2)
        .filter_map(|k| {
            let hz = k as f32 * bin_hz;
            let midi = 69.0 + 12.0 * (hz / 440.0).log2();
            if !(35.5..95.5).contains(&midi) {
                return None;
            }
            let nearest = midi.round();
            let weight = 1.0 - 2.0 * (midi - nearest).abs();
            (weight > 0.0).then_some((k, nearest as usize % 12, weight))
        })
        .collect();
    // Bins are spaced evenly in hertz, so higher notes in each octave get
    // more of them. Each class is the mean over its bins, not the sum.
    let mut share = [0.0f32; 12];
    for &(_, pitch, weight) in &bins {
        share[pitch] += weight;
    }
    let mut frames = Vec::new();
    spectra(samples, CHROMA_FRAME, CHROMA_HOP, |_, magnitude| {
        let mut chroma = [0.0f32; 12];
        for &(k, pitch, weight) in &bins {
            chroma[pitch] += weight * (1.0 + 100.0 * magnitude[k]).ln();
        }
        for p in 0..12 {
            chroma[p] /= share[p].max(1e-6);
        }
        frames.push(chroma);
    });
    frames
}

/// The key whose Krumhansl-Kessler profile best matches the song's pitch
/// classes, and how well it does.
fn find_key(chroma: &[[f32; 12]]) -> (Option<u8>, f32) {
    const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    let mut total = [0.0f32; 12];
    for frame in chroma {
        for p in 0..12 {
            total[p] += frame[p];
        }
    }
    if total.iter().all(|&v| v <= 0.0) {
        return (None, 0.0);
    }
    let mut best = (None, f32::MIN);
    for tonic in 0..12 {
        for (mode, profile) in [(0u8, &MAJOR), (12u8, &MINOR)] {
            let rotated: [f32; 12] = std::array::from_fn(|p| profile[(p + 12 - tonic) % 12]);
            let r = correlation(&total, &rotated);
            if r > best.1 {
                best = (Some(mode + tonic as u8), r);
            }
        }
    }
    best
}

fn correlation(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let mean = |v: &[f32; 12]| v.iter().sum::<f32>() / 12.0;
    let (ma, mb) = (mean(a), mean(b));
    let (mut top, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for p in 0..12 {
        let (x, y) = (a[p] - ma, b[p] - mb);
        top += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa > 0.0 && bb > 0.0 { top / (aa * bb).sqrt() } else { 0.0 }
}

/// Every other onset frame's band loudness as bytes, each band scaled to
/// its loudest moment.
fn waveform(bands: &[[f32; 3]]) -> Vec<u8> {
    let mut top = [0.0f32; 3];
    for frame in bands {
        for b in 0..3 {
            top[b] = top[b].max(frame[b]);
        }
    }
    bands
        .chunks(2)
        .flat_map(|pair| {
            (0..3).map(move |b| {
                let peak = pair.iter().map(|f| f[b]).fold(0.0, f32::max);
                if top[b] > 0.0 { ((peak / top[b]).sqrt() * 255.0) as u8 } else { 0 }
            })
        })
        .collect()
}

/// How hard the bass hits at `t` seconds, 0 to 1, from `bass_hits`: full on
/// a hit, falling away over the next tenth of a second or so.
pub fn bass_pulse(hits: &[(f32, f32)], t: f32) -> f32 {
    let after = hits.partition_point(|&(at, _)| at <= t);
    let Some(&(at, strength)) = after.checked_sub(1).and_then(|i| hits.get(i)) else { return 0.0 };
    strength * (-(t - at) / 0.09).exp()
}

/// How far, in seconds, the length an analysis was made of may differ from
/// the length of the audio that plays and still be the same recording. The
/// same file decoded two ways differs by encoder padding: at most 0.12 s over
/// the 1700 saved songs of one library (half of them within 0.05 s). Another
/// cut, edit or encoding, whose beats then sit at other times, differs by
/// more.
pub const SAME_AUDIO: f32 = 0.2;

/// Whether an analysis made of `analysed` seconds of audio is of the audio
/// that plays, `played` seconds. A mix is planned from an analysis's beats,
/// so one of another recording would put a song off by the same amount for
/// the whole mix.
pub fn fits_audio(analysed: f32, played: f32) -> bool {
    // A length not known yet can't say the analysis is wrong.
    played <= 0.0 || analysed <= 0.0 || (analysed - played).abs() <= SAME_AUDIO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_asked_for_again_keeps_its_audio() {
        let mut worker = Worker { pending: VecDeque::new(), current: None, failed: HashSet::new() };
        for id in ["first", "second"] {
            worker.enqueue(Job { video_id: id.into(), audio: Audio::Bytes(vec![1, 2, 3]), priority: Priority::Next });
        }
        for priority in [Priority::Later, Priority::Next, Priority::Now] {
            assert!(worker.move_up("second", priority));
            assert!(worker.pending.iter().all(|j| matches!(&j.audio, Audio::Bytes(b) if b.len() == 3)));
        }
        assert_eq!(worker.pending[0].video_id, "second");
        assert_eq!(worker.pending.len(), 2);
        assert!(!worker.move_up("third", Priority::Now));
    }

    #[test]
    fn an_analysis_of_another_cut_does_not_fit_the_audio() {
        assert!(fits_audio(211.02, 211.0));
        assert!(fits_audio(211.0, 211.15));
        assert!(!fits_audio(211.0, 211.4));
        assert!(!fits_audio(180.0, 211.0));
        // Nothing known of the played length yet: not doubted.
        assert!(fits_audio(211.0, 0.0));
        assert!(fits_audio(0.0, 211.0));
    }

    /// Prints how far the length an analysis was made of is from the length
    /// the player gets from the same song's saved file, over the library.
    #[test]
    #[ignore]
    fn probe_length_fit() {
        let ids: Vec<String> = crate::library::analyses_after(0, (0, ""), 100_000).into_iter().map(|(id, _)| id).collect();
        let mut gaps: Vec<(f32, String)> = Vec::new();
        for id in &ids {
            let (Some(a), Some(path)) = (crate::library::analysis(id), crate::offline::saved_file(id)) else { continue };
            let Ok(file) = std::fs::File::open(&path) else { continue };
            let Ok(track) = crate::decode::Track::open(Box::new(file), 48_000) else { continue };
            let Some(total) = rodio::Source::total_duration(&track) else { continue };
            gaps.push((a.length - total.as_secs_f32(), id.clone()));
        }
        gaps.sort_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        println!("{} songs with a saved file", gaps.len());
        for q in [0.5, 0.9, 0.99, 1.0] {
            let at = ((gaps.len() as f32 * q) as usize).min(gaps.len().saturating_sub(1));
            if let Some((gap, id)) = gaps.get(at) {
                println!("{:>5.1}% within {:.3} s ({id})", q * 100.0, gap.abs());
            }
        }
        let over: Vec<_> = gaps.iter().filter(|(g, _)| g.abs() > SAME_AUDIO).collect();
        println!("{} beyond {SAME_AUDIO} s: {:?}", over.len(), over.iter().take(10).collect::<Vec<_>>());
    }

    const RATE: f32 = 11_025.0;

    /// Each analysed song's bars in beats, from its downbeats: how many
    /// songs have stretches of bars only one or two beats long (three in a
    /// row or more), and where. `PROBE_ID=<id>` prints one song's bars.
    /// Read only; point `TONEARM_PROFILE` at a copy.
    #[test]
    #[ignore]
    fn probe_bar_runs() {
        let ids: Vec<String> = crate::library::analyses_after(0, (0, ""), 100_000).into_iter().map(|(id, _)| id).collect();
        let one = std::env::var("PROBE_ID").ok();
        let (mut songs, mut broken, mut beats_broken, mut beats_all) = (0, 0, 0usize, 0usize);
        for id in ids.iter().filter(|id| one.as_ref().is_none_or(|o| o == *id)) {
            let Some(a) = crate::library::analysis(id) else { continue };
            if a.downbeats.len() < 8 || a.beats.len() < 32 {
                continue;
            }
            songs += 1;
            let sizes = bar_sizes(&a);
            beats_all += sizes.iter().map(|(_, n)| n).sum::<usize>();
            let runs = short_runs(&sizes);
            if one.is_some() {
                println!("{id} bpm {:.1}: {:?}", a.bpm, sizes.iter().map(|(t, n)| format!("{t:.1}:{n}")).collect::<Vec<_>>());
            }
            if !runs.is_empty() {
                broken += 1;
                let span: usize = runs.iter().map(|r| r.2).sum();
                beats_broken += span;
                println!(
                    "{id} bpm {:.0}: {} runs, {span} beats of {} ({:.0}%), first at {:.0} s",
                    a.bpm,
                    runs.len(),
                    a.beats.len(),
                    100.0 * span as f64 / a.beats.len() as f64,
                    runs[0].0
                );
            }
        }
        println!("{broken} of {songs} songs have runs of 1-2 beat bars; {beats_broken} of {beats_all} beats in them");
        let steadied = ids.iter().filter_map(|id| crate::library::analysis(id)).filter(|a| a.steady_bars().is_some()).count();
        println!("steady_bars changes {steadied} songs");
    }

    /// A song at 120 bpm whose found bars are `sizes` beats long.
    fn barred(sizes: &[usize]) -> Analysis {
        let total: usize = sizes.iter().sum();
        let beats: Vec<f32> = (0..total + 4).map(|i| i as f32 * 0.5).collect();
        let mut downbeats = Vec::new();
        let mut i = 0;
        for &n in sizes {
            downbeats.push(beats[i]);
            i += n;
        }
        downbeats.push(beats[i]);
        Analysis {
            length: beats[beats.len() - 1] + 0.5,
            bpm: 120.0,
            bpm_confidence: 1.0,
            grid_start: 0.0,
            beats,
            downbeats,
            key: None,
            key_confidence: 0.0,
            waveform: Vec::new(),
        }
    }

    /// The bars of `a` in beats.
    fn sizes_of(a: &Analysis) -> Vec<usize> {
        a.downbeats.windows(2).map(|w| ((w[1] - w[0]) / 0.5).round() as usize).collect()
    }

    #[test]
    fn half_bars_found_in_a_stretch_keep_the_count_of_four() {
        let a = barred(&[4, 4, 2, 2, 2, 2, 4, 4]).steady_bars().unwrap();
        assert_eq!(sizes_of(&a), vec![4, 4, 4, 4, 4, 4]);
    }

    #[test]
    fn bars_of_a_beat_to_the_end_keep_the_count_of_four() {
        let a = barred(&[4, 4, 4, 4, 4, 1, 1, 1, 1, 1, 1, 2, 1, 1]).steady_bars().unwrap();
        assert_eq!(sizes_of(&a)[..7], [4, 4, 4, 4, 4, 4, 4]);
    }

    #[test]
    fn the_count_moves_where_full_bars_start_again_off_it() {
        // Half bars, then full bars a beat later than the count would say.
        let a = barred(&[4, 2, 2, 2, 3, 4, 4]).steady_bars().unwrap();
        assert_eq!(sizes_of(&a), vec![4, 4, 4, 1, 4, 4]);
    }

    #[test]
    fn a_song_in_three_and_one_odd_bar_are_left_alone() {
        assert!(barred(&[3, 3, 3, 3, 3, 3]).steady_bars().is_none());
        assert!(barred(&[4, 4, 2, 4, 4, 1, 4]).steady_bars().is_none());
    }

    #[test]
    fn a_song_tracked_at_half_speed_keeps_its_bars_of_two() {
        assert!(barred(&[2, 2, 2, 2, 1, 3, 2, 2, 2, 1, 1, 2, 2, 2]).steady_bars().is_none());
    }

    /// Each bar as (its start, its beats), from the song's downbeats.
    fn bar_sizes(a: &Analysis) -> Vec<(f32, usize)> {
        a.downbeats
            .windows(2)
            .map(|w| (w[0], a.beats.iter().filter(|&&b| b >= w[0] - 0.02 && b < w[1] - 0.02).count()))
            .collect()
    }

    /// Runs of three or more bars in a row of one or two beats, as (start
    /// seconds, bars, beats).
    fn short_runs(sizes: &[(f32, usize)]) -> Vec<(f32, usize, usize)> {
        let mut runs = Vec::new();
        let mut i = 0;
        while i < sizes.len() {
            let mut j = i;
            while j < sizes.len() && sizes[j].1 <= 2 {
                j += 1;
            }
            if j - i >= 3 {
                runs.push((sizes[i].0, j - i, sizes[i..j].iter().map(|s| s.1).sum()));
            }
            i = j.max(i + 1);
        }
        runs
    }

    /// A kick on every beat, louder on the downbeat, with a chord that
    /// changes each bar, a beat late to start.
    fn drum_loop(bpm: f32, seconds: f32, first_beat: f32) -> Vec<f32> {
        let mut out = vec![0.0f32; (seconds * RATE) as usize];
        let beat = 60.0 / bpm;
        let mut n = 0;
        loop {
            let at = first_beat + n as f32 * beat;
            let start = (at * RATE) as usize;
            if start >= out.len() {
                break;
            }
            let loud = if n % 4 == 0 { 1.0 } else { 0.5 };
            for i in 0..(0.12 * RATE) as usize {
                if let Some(s) = out.get_mut(start + i) {
                    let t = i as f32 / RATE;
                    // A falling sine, as a kick drum sounds.
                    let hz = 50.0 + 100.0 * (-t * 30.0).exp();
                    *s += loud * (-t * 25.0).exp() * (2.0 * std::f32::consts::PI * hz * t).sin();
                }
            }
            n += 1;
        }
        // A minor and C major chords, a bar each.
        let chords = [[220.0, 261.63, 329.63], [261.63, 329.63, 392.0]];
        for (i, s) in out.iter_mut().enumerate() {
            let t = i as f32 / RATE;
            if t < first_beat {
                continue;
            }
            let bar = ((t - first_beat) / (beat * 4.0)) as usize;
            for hz in chords[bar % 2] {
                *s += 0.05 * (2.0 * std::f32::consts::PI * hz * t).sin();
            }
        }
        out
    }

    fn job(id: &str, priority: Priority) -> Job {
        Job { video_id: id.into(), audio: Audio::Bytes(Vec::new()), priority }
    }

    fn order(w: &Worker) -> Vec<&str> {
        w.pending.iter().map(|j| j.video_id.as_str()).collect()
    }

    #[test]
    fn a_song_no_longer_next_goes_behind_the_rest() {
        let mut w = worker_with_nothing();
        w.enqueue(job("removed", Priority::Next));
        w.enqueue(job("next", Priority::Next));
        w.enqueue(job("later", Priority::Later));
        w.demote_except(&["next"]);
        assert_eq!(order(&w), ["next", "later", "removed"]);
    }

    fn worker_with_nothing() -> Worker {
        Worker { pending: VecDeque::new(), current: None, failed: HashSet::new() }
    }

    #[test]
    fn the_playing_song_goes_ahead_of_a_whole_playlist() {
        let mut w = worker_with_nothing();
        for id in ["a", "b", "c", "d"] {
            w.enqueue(job(id, Priority::Later));
        }
        w.enqueue(job("next", Priority::Next));
        w.enqueue(job("playing", Priority::Playing));
        assert_eq!(order(&w), ["playing", "next", "a", "b", "c", "d"]);
        // By hand goes first of all, and those as urgent keep the order asked.
        w.enqueue(job("click1", Priority::Now));
        w.enqueue(job("click2", Priority::Now));
        assert_eq!(&order(&w)[..3], ["click1", "click2", "playing"]);
    }

    #[test]
    fn a_waiting_song_moves_up_but_never_down() {
        let mut w = worker_with_nothing();
        for id in ["a", "b", "c"] {
            w.enqueue(job(id, Priority::Later));
        }
        w.enqueue(job("c", Priority::Next));
        assert_eq!(order(&w), ["c", "a", "b"]);
        // Asked for again, less urgently, it stays where it is.
        w.enqueue(job("c", Priority::Later));
        assert_eq!(order(&w), ["c", "a", "b"]);
        assert_eq!(w.pending.len(), 3);
    }

    #[test]
    fn fft_matches_a_plain_dft() {
        let n = 16;
        let input: Vec<f32> = (0..n).map(|i| ((i * 7) % 5) as f32 - 2.0).collect();
        let (mut re, mut im) = (input.clone(), vec![0.0; n]);
        Fft::new(n).run(&mut re, &mut im);
        for k in 0..n {
            let (mut r, mut i) = (0.0f32, 0.0f32);
            for (t, x) in input.iter().enumerate() {
                let a = -2.0 * std::f32::consts::PI * (k * t) as f32 / n as f32;
                r += x * a.cos();
                i += x * a.sin();
            }
            assert!((re[k] - r).abs() < 1e-3 && (im[k] - i).abs() < 1e-3, "bin {k}");
        }
    }

    #[test]
    fn finds_each_kick_as_a_bass_hit_louder_on_the_downbeat() {
        let (bpm, first) = (120.0, 0.5);
        let a = analyze(&drum_loop(bpm, 30.0, first), RATE);
        let hits = a.bass_hits();
        let beat = 60.0 / bpm;
        let kicks = ((30.0 - first) / beat) as usize;
        assert!(hits.len() + 2 >= kicks && hits.len() <= kicks + 1, "{} hits for {kicks} kicks", hits.len());
        for &(t, _) in &hits {
            let off = ((t - first) / beat).round() * beat + first - t;
            assert!(off.abs() < 0.04, "hit at {t} is {off} s off a kick");
        }
        let strength = |downbeat: bool| {
            let picked: Vec<f32> =
                hits.iter().filter(|&&(t, _)| ((((t - first) / beat).round() as i64) % 4 == 0) == downbeat).map(|h| h.1).collect();
            picked.iter().sum::<f32>() / picked.len() as f32
        };
        assert!(strength(true) > strength(false), "downbeats {} others {}", strength(true), strength(false));
        assert!(bass_pulse(&hits, hits[3].0) > 0.9 * hits[3].1);
        assert!(bass_pulse(&hits, hits[3].0 + 0.3) < 0.3 * hits[3].1);
        assert_eq!(bass_pulse(&hits, 0.1), 0.0);
    }

    #[test]
    fn finds_the_tempo_and_the_downbeat_of_a_drum_loop() {
        for (bpm, first) in [(92.0, 0.5), (124.0, 1.37), (128.0, 0.5), (174.0, 2.0)] {
            let a = analyze(&drum_loop(bpm, 60.0, first), RATE);
            assert!((a.bpm - bpm).abs() < 0.1, "found {} for {bpm}", a.bpm);
            assert!(a.steady(), "confidence {} for {bpm}", a.bpm_confidence);
            // On a downbeat, within a few milliseconds.
            let bar = 4.0 * 60.0 / bpm;
            let off = ((a.grid_start - first) / bar).round() * bar + first - a.grid_start;
            assert!(off.abs() < 0.005, "grid starts {} for {bpm}", a.grid_start);
        }
    }

    /// Kicks on `beats`, louder on `downs`, with the chord changing on each.
    fn song_of(beats: &[f32], downs: &[f32], seconds: f32) -> Vec<f32> {
        let mut out = vec![0.0f32; (seconds * RATE) as usize];
        for &at in beats {
            let loud = if downs.iter().any(|d| (d - at).abs() < 1e-3) { 1.0 } else { 0.5 };
            let start = (at * RATE) as usize;
            for i in 0..(0.12 * RATE) as usize {
                if let Some(s) = out.get_mut(start + i) {
                    let t = i as f32 / RATE;
                    let hz = 50.0 + 100.0 * (-t * 30.0).exp();
                    *s += loud * (-t * 25.0).exp() * (2.0 * std::f32::consts::PI * hz * t).sin();
                }
            }
        }
        let chords = [[220.0, 261.63, 329.63], [261.63, 329.63, 392.0]];
        for (i, s) in out.iter_mut().enumerate() {
            let t = i as f32 / RATE;
            let Some(bar) = downs.iter().rposition(|&d| d <= t) else { continue };
            for hz in chords[bar % 2] {
                *s += 0.05 * (2.0 * std::f32::consts::PI * hz * t).sin();
            }
        }
        out
    }

    #[test]
    fn keeps_the_bars_after_a_bar_of_two() {
        // 16 bars of four, one of two, then 16 of four.
        let beat = 0.5f32;
        let beats: Vec<f32> = (0..16 * 4 + 2 + 16 * 4).map(|n| 1.0 + n as f32 * beat).collect();
        let mut downs: Vec<f32> = (0..16).map(|b| beats[b * 4]).collect();
        downs.push(beats[16 * 4]);
        downs.extend((0..16).map(|b| beats[16 * 4 + 2 + b * 4]));
        let a = analyze(&song_of(&beats, &downs, 70.0), RATE);
        assert!((a.bpm - 120.0).abs() < 0.2, "found {}", a.bpm);
        // Each true downbeat after the short bar is found, within 30 ms.
        for &d in downs.iter().filter(|&&d| d > 45.0 && d < 60.0) {
            assert!(a.downbeats.iter().any(|f| (f - d).abs() < 0.03), "missed {d}: {:?}", a.downbeats);
        }
        // And the mix code's grid there agrees.
        let part = a.local(50.0, 58.0).unwrap();
        let d = part.nearest_downbeat(54.0);
        assert!(downs.iter().any(|t| (*t as f64 - d).abs() < 0.03), "local downbeat {d}");
    }

    /// 120 bpm from 0 with a kick on every beat, tracked on the off-beats
    /// from `from` to `to`; `kick(t)` is whether a kick lands at `t`.
    fn slipped(from: f32, to: f32, kick: impl Fn(f32) -> bool) -> Analysis {
        let beats = (0..240).map(|n| n as f32 * 0.5).map(|t| if (from..to).contains(&t) { t + 0.25 } else { t }).collect();
        // Points timed as the analysis times them, two frames each.
        let points = (120.0 * TARGET_RATE / 256.0) as usize;
        let mut waveform = vec![0u8; points * 3];
        for n in 0..480 {
            let t = n as f32 * 0.25;
            if kick(t) {
                let f = (((t - ONSET_LEAD) * TARGET_RATE - FRAME as f32 / 2.0) / 256.0).round().max(0.0) as usize;
                waveform[f.max(1) * 3] = 200;
                waveform[(f.max(1) + 1) * 3] = 100;
            }
        }
        Analysis {
            length: 120.0,
            bpm: 120.0,
            bpm_confidence: 0.5,
            grid_start: 0.0,
            beats,
            downbeats: (0..60).map(|n| n as f32 * 2.0).map(|t| if (from..to).contains(&t) { t + 0.25 } else { t }).collect(),
            key: None,
            key_confidence: 0.0,
            waveform,
        }
    }

    #[test]
    fn a_song_slipped_for_most_of_it_goes_back_to_a_kick_blurred_by_its_bass() {
        // Over half its beats on the off-beat, with a bass line there
        // that the waveform's bass shows at 0.6 of the kick.
        let mut a = slipped(0.0, 70.0, |t: f32| (t / 0.5).fract() == 0.0);
        for n in 0..240 {
            let t = n as f32 * 0.5 + 0.25;
            let f = (((t - ONSET_LEAD) * TARGET_RATE - FRAME as f32 / 2.0) / 256.0).round() as usize;
            a.waveform[f * 3] = 120;
        }
        let b = a.straightened().expect("a slip");
        assert!(b.beats.iter().take(100).all(|t| (t / 0.5).fract().abs() < 0.02), "{:?}", &b.beats[..8]);
        // Older mix timing ways leave it.
        assert!(a.straightened_by(false).is_none());
    }

    #[test]
    fn beats_tracked_on_the_off_beat_go_back_to_the_kick() {
        let on_beat = |t: f32| (t / 0.5).fract() == 0.0;
        // Most of the song slipped, its end with it, as a house track's.
        for (from, to) in [(40.0, 120.0), (20.0, 50.0), (0.0, 40.0)] {
            let a = slipped(from, to, on_beat);
            let b = a.straightened().expect("a slip");
            assert!(b.steady());
            for &t in &b.beats {
                assert!(((t / 0.5).round() * 0.5 - t).abs() < 0.01, "{from}..{to}: beat at {t}");
            }
            for &t in &b.downbeats {
                assert!(((t / 2.0).round() * 2.0 - t).abs() < 0.01, "{from}..{to}: bar at {t}");
            }
            let part = b.local(100.0, 110.0).unwrap();
            assert!((part.nearest_downbeat(104.0) - 104.0).abs() < 0.01);
            // Nothing left to do.
            assert!(b.straightened().is_none());
        }
    }

    #[test]
    fn a_few_slipped_beats_go_back_to_the_kick_but_only_by_the_newest_way() {
        let on_beat = |t: f32| (t / 0.5).fract() == 0.0;
        // 7 beats of 240 tracked off, under the 6% that makes a slip of its
        // own, at the start and in the middle.
        for (from, to) in [(0.0, 3.5), (30.0, 33.5)] {
            let a = slipped(from, to, on_beat);
            assert!(a.straightened_by(true).is_none());
            let b = a.straightened().expect("a few beats slipped");
            for &t in &b.beats {
                assert!(((t / 0.5).round() * 0.5 - t).abs() < 0.01, "{from}: beat at {t}");
            }
            assert!(b.straightened().is_none());
            // Whose kick really is on those beats stays.
            let moved = |t: f32| ((if (from..to).contains(&t) { t - 0.25 } else { t }) / 0.5).fract() == 0.0;
            assert!(slipped(from, to, moved).straightened().is_none(), "{from}");
        }
    }

    #[test]
    fn a_beat_that_really_moves_or_never_slipped_is_left_alone() {
        // The kicks move with the tracked beats.
        let moves = slipped(60.0, 120.0, |t| ((if t >= 60.0 { t - 0.25 } else { t }) / 0.5).fract() == 0.0);
        assert!(moves.straightened().is_none());
        // Nearly all of it tracked off what the bass does: the bass is
        // playing between the beats.
        assert!(slipped(15.0, 120.0, |t| (t / 0.5).fract() == 0.0).straightened().is_none());
        // Most of it, and the bass only says so half the time, as a live
        // band's.
        let wanders = |t: f32| if (t / 8.0) as i32 % 3 == 0 { (t / 0.5).fract() != 0.0 } else { (t / 0.5).fract() == 0.0 };
        assert!(slipped(40.0, 120.0, wanders).straightened().is_none());
        // A kick on every half beat says nothing.
        assert!(slipped(40.0, 120.0, |_| true).straightened().is_none());
        assert!(slipped(0.0, 0.0, |t| (t / 0.5).fract() == 0.0).straightened().is_none());
    }

    #[test]
    fn camelot_names_match_the_wheel() {
        let with_key = |key| Analysis {
            length: 0.0,
            bpm: 0.0,
            bpm_confidence: 0.0,
            grid_start: 0.0,
            beats: Vec::new(),
            downbeats: Vec::new(),
            key: Some(key),
            key_confidence: 1.0,
            waveform: Vec::new(),
        };
        assert_eq!(with_key(0).camelot().as_deref(), Some("8B")); // C major
        assert_eq!(with_key(7).camelot().as_deref(), Some("9B")); // G major
        assert_eq!(with_key(21).camelot().as_deref(), Some("8A")); // A minor
        assert_eq!(with_key(16).camelot().as_deref(), Some("9A")); // E minor
        assert_eq!(with_key(21).key_name().as_deref(), Some("A minor"));
    }

    #[test]
    fn finds_a_minor_in_an_a_minor_drone() {
        let notes = [220.0, 261.63, 329.63, 440.0];
        let samples: Vec<f32> = (0..(20.0 * RATE) as usize)
            .map(|i| {
                let t = i as f32 / RATE;
                notes.iter().map(|hz| 0.1 * (2.0 * std::f32::consts::PI * hz * t).sin()).sum()
            })
            .collect();
        let (key, _) = find_key(&chroma_frames(&samples, RATE));
        // A minor, or C major, its relative, which shares every note.
        assert!(matches!(key, Some(21) | Some(0)), "found {key:?}");
    }
}

/// Analyzes every song in `TONEARM_ANALYZE_DIR` and prints what it finds:
/// `cargo test analyze_folder -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn analyze_folder() {
    let Some(dir) = std::env::var_os("TONEARM_ANALYZE_DIR") else {
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths.iter().filter(|p| p.extension().is_some_and(|e| e == "m4a")).take(40) {
        let started = std::time::Instant::now();
        let file = std::fs::File::open(path).unwrap();
        match analyze_source(Box::new(file)) {
            Ok(a) => eprintln!(
                "{:<14} {:>6.2} BPM  steady {:.2}  grid {:>6.2}s  beats {:>4}  key {:<10} {:<4} ({:.2})  {:.1}s",
                path.file_stem().unwrap().to_string_lossy(),
                a.bpm,
                a.bpm_confidence,
                a.grid_start,
                a.beats.len(),
                a.key_name().unwrap_or_default(),
                a.camelot().unwrap_or_default(),
                a.key_confidence,
                started.elapsed().as_secs_f32(),
            ),
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }
}

/// Analyzes the songs in `TONEARM_REANALYZE` (`id=file` pairs, `|` apart)
/// and saves them in the library, as the analyzer does:
/// `cargo test reanalyze_songs --features beat-model -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn reanalyze_songs() {
    let Ok(list) = std::env::var("TONEARM_REANALYZE") else {
        return;
    };
    for pair in list.split('|') {
        let (id, file) = pair.split_once('=').unwrap();
        let a = analyze_file(std::path::Path::new(file)).unwrap();
        crate::library::save_analysis(id, &a);
        eprintln!("{id}: {:.2} BPM, {} beats, {} bars, saved", a.bpm, a.beats.len(), a.downbeats.len());
    }
}

