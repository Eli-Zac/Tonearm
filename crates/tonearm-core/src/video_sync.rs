//! Lines a song up with its music video by their sound, so the song's synced
//! lyrics can follow the video: an intro, a skit or a cut in the video puts
//! them out of step otherwise.
//!
//! YouTube Music once sent this as a segment map with each song in a queue
//! (BetterLyrics retimes lyrics by it), but no longer sends it, and its own
//! Song | Video switch is greyed out. So it is worked out here instead:
//!
//! 1. Both are fetched whole and turned into onset curves (`analysis`),
//!    about 86 frames a second. (Pooled to fewer, the right place fell out
//!    of the best few too often; at full rate a song takes well under a
//!    second.)
//! 2. Every 4 s of the song, an 8 s stretch of it is looked for all along the
//!    video, by normalized correlation. The best few places are kept.
//! 3. A chorus sounds the same each time, so the best place is now and then
//!    the wrong one. Dynamic programming picks one place a stretch, keeping
//!    the shift between song and video steady unless the video really cuts,
//!    or no place where nothing matches well.
//! 4. Too few matches and the two are not the same recording: no map.
//!
//! Maps are kept on disk, a file a video, so each pair is only worked out
//! once. Not finding one is kept too.

use crate::lyrics::Line;
use std::path::PathBuf;
use std::time::Duration;

/// Seconds of song looked for at a time, and how far apart.
const WINDOW: f32 = 8.0;
const STEP: f32 = 4.0;
/// Places kept for each stretch of the song.
const CANDIDATES: usize = 6;
/// What matching nothing scores, against a correlation: below it a stretch
/// is better left unmatched.
const NONE: f32 = 0.55;
/// The cost of the shift changing between stretches (a cut in the video),
/// and of starting or stopping matching.
const JUMP: f32 = 0.6;
const EDGE: f32 = 0.15;
/// The cost of the video's time going backwards: never worth it.
const BACKWARDS: f32 = 5.0;
/// Shifts closer than this, in seconds, are the same shift.
const SAME: f32 = 0.5;

/// Where the song's moments are in the video: the shift, in seconds, at
/// points through the song.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    /// Song seconds and the video's lead over the song there, in order.
    points: Vec<(f32, f32)>,
}

impl Map {
    /// The video's time, in ms, of the song's moment `song_ms`.
    pub fn video_ms(&self, song_ms: u32) -> u32 {
        let t = song_ms as f32 / 1000.0;
        (song_ms as f32 + self.shift(t) * 1000.0).max(0.0).round() as u32
    }

    fn shift(&self, t: f32) -> f32 {
        let p = &self.points;
        let after = p.partition_point(|(s, _)| *s <= t);
        if after == 0 {
            return p[0].1;
        }
        if after == p.len() {
            return p[p.len() - 1].1;
        }
        let ((s0, d0), (s1, d1)) = (p[after - 1], p[after]);
        if (d1 - d0).abs() < SAME {
            // A slow drift, as a video a touch faster than the song.
            d0 + (d1 - d0) * (t - s0) / (s1 - s0)
        } else if t < (s0 + s1) / 2.0 {
            // A cut: the shift steps, halfway between the two.
            d0
        } else {
            d1
        }
    }

    /// The song's lyrics, timed to the video.
    pub fn retime(&self, lines: Vec<Line>) -> Vec<Line> {
        lines
            .into_iter()
            .map(|mut line| {
                line.start = self.video_ms(line.start);
                line.end = self.video_ms(line.end).max(line.start);
                for s in line.syllables.iter_mut().chain(line.background.iter_mut()) {
                    s.start = self.video_ms(s.start);
                    s.end = self.video_ms(s.end).max(s.start);
                }
                line
            })
            .collect()
    }

    fn to_text(&self) -> String {
        self.points.iter().map(|(s, d)| format!("{s:.2} {d:.3}\n")).collect()
    }

    fn from_text(text: &str) -> Option<Map> {
        let points: Vec<(f32, f32)> = text
            .lines()
            .filter_map(|l| {
                let (s, d) = l.split_once(' ')?;
                Some((s.parse().ok()?, d.parse().ok()?))
            })
            .collect();
        (!points.is_empty()).then_some(Map { points })
    }
}

/// How `song_id` lines up with its music video `video_id`. None when they
/// are not the same recording, or either cannot be fetched. Blocks: the
/// first time for a video, while both are fetched and compared.
pub fn map(song_id: &str, video_id: &str) -> Option<Map> {
    let file = cache_file(video_id);
    if let Some(text) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
        let (song, rest) = text.split_once('\n').unwrap_or((&text, ""));
        if song == song_id {
            return Map::from_text(rest);
        }
    }
    let (song, video) = std::thread::scope(|s| {
        let song = s.spawn(|| onsets(song_id));
        let video = onsets(video_id);
        (song.join().ok().flatten(), video)
    });
    // A failed fetch is not kept: it may work next time.
    let ((song, fps), (video, _)) = (song?, video?);
    let found = align(&song, &video, fps);
    if let Some(file) = file {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let body = found.as_ref().map(Map::to_text).unwrap_or_default();
        let _ = std::fs::write(file, format!("{song_id}\n{body}"));
    }
    found
}

fn cache_file(video_id: &str) -> Option<PathBuf> {
    let safe: String = video_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    Some(crate::store::data_dir()?.join("video-sync").join(format!("{safe}.txt")))
}

/// The onset curve of a song or video, and its frames a second.
fn onsets(id: &str) -> Option<(Vec<f32>, f32)> {
    let saved = crate::local_library::file_for(id).or_else(|| crate::offline::saved_file(id));
    let bytes = match saved.and_then(|p| std::fs::read(p).ok()) {
        Some(bytes) => bytes,
        None => {
            let http = crate::innertube::agent(Duration::from_secs(20));
            let stream = crate::innertube::player::resolve_for(&http, None, id, crate::innertube::player::Want::Audio).ok()?;
            crate::audio::fetch_all(&stream.url, &stream.headers).ok()?
        }
    };
    crate::analysis::onsets_of(bytes).ok()
}

/// The map from the song's and video's onset curves, both at `fps`.
fn align(song: &[f32], video: &[f32], fps: f32) -> Option<Map> {
    let window = (WINDOW * fps) as usize;
    let step = (STEP * fps) as usize;
    if window < 8 || song.len() < window || video.len() < window {
        return None;
    }
    // Running sums over the video, for each place's mean and spread.
    let mut sum = vec![0.0f64; video.len() + 1];
    let mut squares = vec![0.0f64; video.len() + 1];
    for (i, v) in video.iter().enumerate() {
        sum[i + 1] = sum[i] + *v as f64;
        squares[i + 1] = squares[i] + (*v as f64) * (*v as f64);
    }
    let n = window as f64;
    let apart = fps as usize + 1;
    // For each stretch of the song: its start, and its best places as
    // (lag, correlation).
    let mut stretches: Vec<(usize, Vec<(usize, f32)>)> = Vec::new();
    let mut at = 0;
    while at + window <= song.len() {
        let a = &song[at..at + window];
        let mean = a.iter().map(|x| *x as f64).sum::<f64>() / n;
        let centred: Vec<f64> = a.iter().map(|x| *x as f64 - mean).collect();
        let spread = centred.iter().map(|x| x * x).sum::<f64>().sqrt();
        let mut scores = Vec::with_capacity(video.len() - window + 1);
        for lag in 0..=video.len() - window {
            let b_sum = sum[lag + window] - sum[lag];
            let b_spread = (squares[lag + window] - squares[lag] - b_sum * b_sum / n).max(0.0).sqrt();
            // The mean of a is taken out already, so b's mean drops out.
            let dot: f64 = centred.iter().zip(&video[lag..lag + window]).map(|(x, y)| x * *y as f64).sum();
            let denominator = spread * b_spread;
            scores.push(if denominator > 1e-9 { (dot / denominator) as f32 } else { 0.0 });
        }
        stretches.push((at, best_places(&scores, apart)));
        at += step;
    }
    let path = steadiest(&stretches, fps);
    // Points at the middle of each matched stretch.
    let half = WINDOW / 2.0;
    let points: Vec<(f32, f32)> = path
        .iter()
        .zip(&stretches)
        .filter_map(|(chosen, (at, places))| {
            let (lag, _) = places[(*chosen)?];
            let song_t = *at as f32 / fps;
            Some((song_t + half, (lag as f32 - *at as f32) / fps))
        })
        .collect();
    let points = forwards(points);
    // Half the song at least must be found in the video.
    (points.len() * 2 >= stretches.len()).then_some(Map { points })
}

/// The most points that keep the video's time going forwards. The path
/// keeps it so from one stretch to the next, but not across a stretch
/// matched to nothing, where a repeated part can still slip in.
fn forwards(points: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let video = |p: &(f32, f32)| p.0 + p.1;
    let mut longest = vec![1usize; points.len()];
    let mut before = vec![usize::MAX; points.len()];
    for j in 0..points.len() {
        for i in 0..j {
            if video(&points[i]) <= video(&points[j]) + SAME && longest[i] + 1 > longest[j] {
                longest[j] = longest[i] + 1;
                before[j] = i;
            }
        }
    }
    let Some(mut at) = (0..points.len()).max_by_key(|j| longest[*j]) else { return points };
    let mut kept = Vec::new();
    loop {
        kept.push(points[at]);
        if before[at] == usize::MAX {
            break;
        }
        at = before[at];
    }
    kept.reverse();
    kept
}

/// The best few places in `scores`, at least `apart` from each other.
fn best_places(scores: &[f32], apart: usize) -> Vec<(usize, f32)> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_unstable_by(|a, b| scores[*b].total_cmp(&scores[*a]));
    let mut kept: Vec<(usize, f32)> = Vec::new();
    for i in order {
        if kept.len() == CANDIDATES {
            break;
        }
        if kept.iter().all(|(k, _)| k.abs_diff(i) >= apart) {
            kept.push((i, scores[i]));
        }
    }
    kept
}

/// For each stretch, which of its places to take, or none: the path that
/// scores best with the shift kept steady.
fn steadiest(stretches: &[(usize, Vec<(usize, f32)>)], fps: f32) -> Vec<Option<usize>> {
    // State 0 is none; state k + 1 is place k.
    let shift = |s: usize, k: usize| {
        let (at, places) = &stretches[s];
        (places[k].0 as f32 - *at as f32) / fps
    };
    let gain = |s: usize, state: usize| if state == 0 { NONE } else { stretches[s].1[state - 1].1 };
    let mut best: Vec<f32> = (0..=stretches[0].1.len()).map(|state| gain(0, state)).collect();
    let mut from: Vec<Vec<usize>> = vec![vec![0; best.len()]];
    for s in 1..stretches.len() {
        let states = stretches[s].1.len() + 1;
        let mut next = vec![f32::MIN; states];
        let mut back = vec![0; states];
        for state in 0..states {
            for (before, total) in best.iter().enumerate() {
                let cost = match (before, state) {
                    (0, 0) => 0.0,
                    (0, _) | (_, 0) => EDGE,
                    (b, k) => {
                        let change = shift(s, k - 1) - shift(s - 1, b - 1);
                        if change.abs() < SAME {
                            0.0
                        } else if change < -(STEP + SAME) {
                            // The video going back in time: a part of the
                            // song heard again later (an intro at the end),
                            // never the song's own order.
                            BACKWARDS
                        } else {
                            JUMP
                        }
                    }
                };
                let value = total - cost;
                if value > next[state] {
                    next[state] = value;
                    back[state] = before;
                }
            }
            next[state] += gain(s, state);
        }
        best = next;
        from.push(back);
    }
    let mut state = (0..best.len()).max_by(|a, b| best[*a].total_cmp(&best[*b])).unwrap_or(0);
    let mut path = vec![None; stretches.len()];
    for s in (0..stretches.len()).rev() {
        path[s] = state.checked_sub(1);
        state = from[s][state];
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made up onset curve: a few hits a second, never quite repeating.
    fn curve(len: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        (0..len)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                ((x >> 16) % 100) as f32 / 100.0
            })
            .collect()
    }

    #[test]
    fn finds_an_intro_and_a_cut() {
        let fps = 20.0;
        let song = curve(2400, 7);
        // A 10 s intro, the song's first minute, 3 s of something else,
        // then the rest of the song.
        let mut video = curve(200, 99);
        video.extend_from_slice(&song[..1200]);
        video.extend(curve(60, 5));
        video.extend_from_slice(&song[1200..]);
        let map = align(&song, &video, fps).unwrap();
        assert_eq!(map.video_ms(20_000), 30_000);
        assert_eq!(map.video_ms(100_000), 113_000);
    }

    #[test]
    fn an_intro_heard_again_at_the_end_stays_at_the_start() {
        let fps = 20.0;
        let song = curve(2400, 7);
        let mut video = curve(100, 99);
        video.extend_from_slice(&song);
        video.extend_from_slice(&song[..400]);
        let map = align(&song, &video, fps).unwrap();
        assert_eq!(map.video_ms(4_000), 9_000);
        assert_eq!(map.video_ms(60_000), 65_000);
    }

    #[test]
    fn another_recording_has_no_map() {
        assert_eq!(align(&curve(2400, 7), &curve(2600, 8), 20.0), None);
    }

    #[test]
    fn a_repeat_across_a_gap_goes() {
        let kept = forwards(vec![(8.0, -1.0), (12.0, -1.0), (16.0, 176.0), (20.0, 176.0), (28.0, -1.1), (32.0, -1.1), (36.0, -1.1)]);
        assert_eq!(kept, [(8.0, -1.0), (12.0, -1.0), (28.0, -1.1), (32.0, -1.1), (36.0, -1.1)]);
    }

    #[test]
    fn keeps_to_disk_and_back() {
        let map = Map { points: vec![(4.0, 1.5), (8.0, -2.25)] };
        assert_eq!(Map::from_text(&map.to_text()), Some(map));
    }
}
