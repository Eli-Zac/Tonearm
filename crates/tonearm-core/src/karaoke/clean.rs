//! The Vocals card's presets. Clean takes the singing out just while a swear
//! word is sung, by the times the song's lyrics give each word, and leaves
//! the music. Lyrics timed by the line alone lose the whole line.

use crate::explicit::swears;
use crate::lyrics::{self, Line, Lyrics, Syllable};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Both apps' presets, in the order they show.
pub const PRESETS: [&str; 4] = ["Original", "Clean", "Instrumental", "Vocals only"];

static CLEAN: AtomicBool = AtomicBool::new(false);
static ONLY: AtomicBool = AtomicBool::new(false);

/// Whether swear words are taken out, on every song until Tonearm closes.
pub fn on() -> bool {
    CLEAN.load(Ordering::Relaxed) && !super::too_slow()
}

/// Whether the music is taken out, and the singing left.
pub(super) fn only_vocals() -> bool {
    ONLY.load(Ordering::Relaxed) && !super::too_slow()
}

/// The slider was moved, which is for a song with its music.
pub(super) fn slider_moved() {
    ONLY.store(false, Ordering::Relaxed);
}

/// The preset that is on, or None for the slider somewhere of its own.
pub fn preset() -> Option<usize> {
    let level = super::level();
    if only_vocals() {
        Some(3)
    } else if level <= 0.0 {
        Some(2)
    } else if on() {
        Some(1)
    } else {
        (level >= 1.0).then_some(0)
    }
}

pub fn pick(preset: usize) {
    if super::too_slow() {
        return;
    }
    super::set_level(if preset == 2 { 0.0 } else { 1.0 });
    CLEAN.store(preset == 1, Ordering::Relaxed);
    ONLY.store(preset == 3, Ordering::Relaxed);
}

/// Swearing and sex a clean version leaves out, beyond what makes a song explicit.
const MORE: &[&str] = &[
    "ass", "asses", "badass", "dumbass", "jackass", "dick", "dicks", "cock", "cocks", "hoe", "hoes", "tits", "titties", "bastard", "bastards",
    "goddamn", "wanker", "wankers", "twat", "twats", "prick", "pricks", "faggot", "faggots", "fag", "puta", "puto", "merde", "scheiße",
    "cum", "cums", "cummin", "cumming", "cumshot", "jizz", "blowjob", "blowjobs", "handjob", "clit", "dildo", "coochie", "titty", "boner",
    "niggaz", "biatch", "bitching", "bitchass", "shitting", "horseshit", "dipshit", "cocksucker", "cocksuckers", "thot", "thots", "goddam",
];

/// Whether a clean version leaves `word` out. Lyrics may have starred it, or
/// all of it.
fn foul(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '*');
    let starred = word.contains("**") || word.contains('*') && word.chars().any(char::is_alphabetic);
    starred || swears(word) || word.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|part| MORE.contains(&part))
}

/// How long before a word's time its singing starts to go, in seconds, and how
/// long after its end it comes back. Going takes about 0.1 s, as the sound is
/// worked on in frames (`FRAME`), but a word is heard about 0.06 s after its
/// time, and any earlier would take the end of the word before it in a fast
/// song.
const BEFORE: f64 = 0.04;
const AFTER: f64 = 0.03;

/// What a song's lyrics say to take out.
#[derive(Debug, Default, PartialEq)]
struct Found {
    /// In seconds, in order and apart.
    spans: Vec<(f64, f64)>,
    words: usize,
    /// Those only timed as part of their line, which goes whole.
    lines: usize,
    synced: bool,
}

fn find(lyrics: &Lyrics) -> Found {
    let mut found = Found { synced: lyrics.synced, ..Found::default() };
    if !lyrics.synced {
        return found;
    }
    let mut take = |from: u32, to: u32| found.spans.push((from as f64 / 1000.0 - BEFORE, to as f64 / 1000.0 + AFTER));
    for line in &lyrics.lines {
        if cuts_line(line) {
            take(line.start, line.end);
            found.lines += 1;
        }
        for (from, to) in foul_words(&line.syllables).chain(foul_words(&line.background)) {
            take(from, to);
            found.words += 1;
        }
    }
    found.spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.spans.dedup_by(|next, last| {
        let joined = next.0 <= last.1;
        if joined {
            last.1 = last.1.max(next.1);
        }
        joined
    });
    found
}

/// Whether all of `line` is taken out, as its words have no times.
pub fn cuts_line(line: &Line) -> bool {
    line.syllables.is_empty() && line.text.split_whitespace().any(foul)
}

/// Which of `syllables` are taken out, for the lyrics to show dimmed.
pub fn cut(syllables: &[Syllable]) -> Vec<bool> {
    words(syllables).flat_map(|(word, foul)| std::iter::repeat_n(foul, word.len())).collect()
}

/// Each word and whether it is foul. A word is every syllable up to one that
/// ends with a space.
fn words(syllables: &[Syllable]) -> impl Iterator<Item = (&[Syllable], bool)> {
    syllables.split_inclusive(|s| s.text.ends_with(char::is_whitespace)).map(|word| {
        let text: String = word.iter().map(|s| s.text.as_str()).collect();
        (word, foul(&text))
    })
}

/// When each foul word of a line starts and ends.
fn foul_words(syllables: &[Syllable]) -> impl Iterator<Item = (u32, u32)> + '_ {
    words(syllables).filter(|(_, foul)| *foul).map(|(word, _)| (word[0].start, word[word.len() - 1].end))
}

/// What was last worked out for a few songs, and when. Two play in a mix.
static KNOWN: Mutex<Vec<(String, Instant, Option<Arc<Found>>)>> = Mutex::new(Vec::new());
/// How long that is gone by, as the lyrics may come, or better ones.
const AGAIN: Duration = Duration::from_secs(1);

fn found(song: &str) -> Option<Arc<Found>> {
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((.., found)) = known.iter().find(|(id, at, _)| id == song && at.elapsed() < AGAIN) {
        return found.clone();
    }
    known.retain(|(id, at, _)| id != song && at.elapsed() < AGAIN);
    let found = lyrics::cached(song).map(|lyrics| Arc::new(find(&lyrics)));
    known.push((song.to_string(), Instant::now(), found.clone()));
    found
}

/// Where `song`'s singing is taken out for Clean, in seconds.
pub(super) fn spans(song: &str) -> Vec<(f64, f64)> {
    found(song).map_or_else(Vec::new, |found| found.spans.clone())
}

/// What both apps say under the title while Clean is on. None while the song's
/// lyrics aren't here.
pub fn says(song: &str) -> Option<String> {
    let found = found(song)?;
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    Some(match (found.words, found.lines) {
        _ if !found.synced => "This song's lyrics aren't timed, so nothing is taken out.".into(),
        (0, 0) => "No swearing in this song's lyrics.".into(),
        (words, 0) => format!("Takes out {}.", count(words, "swear word")),
        (0, lines) => format!("Takes out {}, as these lyrics aren't timed by word.", count(lines, "whole line")),
        (words, lines) => format!("Takes out {} and {}.", count(words, "swear word"), count(lines, "whole line")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syllables(parts: &[(&str, u32, u32)]) -> Vec<Syllable> {
        parts.iter().map(|&(text, start, end)| Syllable { start, end, text: text.into() }).collect()
    }

    #[test]
    fn a_swear_word_goes_and_its_neighbours_stay() {
        let line = Line {
            start: 1000,
            end: 4000,
            text: "What the fuckin' hell, this is".into(),
            syllables: syllables(&[("What ", 1000, 1300), ("the ", 1300, 1500), ("fuck", 1500, 1800), ("in' ", 1800, 2000), ("hell, ", 2000, 2500), ("this ", 2500, 3000), ("is", 3000, 4000)]),
            background: syllables(&[("(shit)", 6000, 6500)]),
            ..Line::default()
        };
        assert_eq!(cut(&line.syllables), [false, false, true, true, false, false, false]);
        let found = find(&Lyrics { lines: vec![line], synced: true, source: "" });
        assert_eq!((found.words, found.lines), (2, 0));
        assert_eq!(found.spans, [(1.5 - BEFORE, 2.0 + AFTER), (6.0 - BEFORE, 6.5 + AFTER)]);
    }

    #[test]
    fn lyrics_timed_by_the_line_lose_the_line_and_untimed_ones_nothing() {
        let line = |start, text: &str| Line { start, end: start + 1000, text: text.into(), ..Line::default() };
        let lines = vec![line(0, "All good here"), line(1000, "Bad bitch"), line(2000, "And another, s**t")];
        let found = find(&Lyrics { lines: lines.clone(), synced: true, source: "" });
        assert_eq!((found.words, found.lines), (0, 2));
        assert_eq!(found.spans, [(1.0 - BEFORE, 3.0 + AFTER)]);
        assert_eq!(find(&Lyrics { lines, synced: false, source: "" }), Found::default());
    }

    #[test]
    fn only_swearing_is_foul() {
        for word in ["Shit,", "bitch-ass", "f***", "(fuckin')", "dick", "****?", "cummin'"] {
            assert!(foul(word), "{word}");
        }
        for word in ["class", "damn", "*", "Dickens", "assume", "cumin", "document", ""] {
            assert!(!foul(word), "{word}");
        }
    }

    /// Makes a clean version of a song and says how much of each word is left:
    /// `PROBE_FILE` the song, `PROBE_SONG` its id, title, artist and seconds
    /// parted by |, and `PROBE_OUT` the WAV file made. The profile needs the
    /// model.
    #[test]
    #[ignore]
    #[cfg(feature = "voice-model")]
    fn probe_clean() {
        use crate::decode::Track;
        use crate::karaoke::{tests::wav, *};
        let var = |name: &str| std::env::var(name).unwrap();
        let song = var("PROBE_SONG");
        let song: Vec<&str> = song.split('|').collect();
        let client = crate::innertube::Client::new();
        let q = lyrics::Query { video_id: song[0], title: song[1], artist: song[2], seconds: song[3].parse().unwrap(), video: false };
        let lyrics = lyrics::fetch(&client, &q).expect("lyrics");
        let found = find(&lyrics);
        println!("{}: {} words, {} lines, {} spans. {}", lyrics.source, found.words, found.lines, found.spans.len(), says(song[0]).unwrap());

        let open = |bytes: Vec<u8>| Track::open(Box::new(std::io::Cursor::new(bytes)), 0);
        let mask_of = |bytes: Vec<u8>| {
            let mask = Arc::new(Mask::default());
            make(&Arc::downgrade(&mask), None, Box::new(move || open(bytes)), 0.0).unwrap();
            mask
        };
        let file = std::fs::read(var("PROBE_FILE")).unwrap();
        // The kept map beside it, or the quick model's.
        let kept = std::path::PathBuf::from(var("PROBE_FILE")).with_extension("voice");
        let mask = match std::fs::read(kept).ok().and_then(|bytes| Map::read(&bytes)) {
            Some(map) => {
                println!("map version {}", map.version);
                let mask = Arc::new(Mask::default());
                mask.replace(&map).unwrap();
                mask
            }
            None => mask_of(file.clone()),
        };
        let mut track = open(file).unwrap();
        let (rate, channels) = (track.source_rate(), track.channels() as usize);
        let before: Vec<f32> = track.by_ref().collect();
        let mut after = before.clone();
        let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
        down.open = None;
        down.mask = mask.clone();
        down.wanted = Box::leak(Box::new(std::sync::atomic::AtomicU32::new(1.0f32.to_bits())));
        down.words = found.spans.clone();
        down.run(&mut after, channels, rate, 0.0, 0, true);
        let made = wav(&after, channels, rate);
        std::fs::write(var("PROBE_OUT"), &made).unwrap();

        // How far the lyrics' times are from the voice: the shift at which the
        // most words start as it gets louder.
        let mut alone = before.clone();
        let mut only = VoiceDown::new(None, Box::new(|| Err(String::new())));
        (only.open, only.mask, only.only) = (None, mask.clone(), true);
        only.wanted = down.wanted;
        only.run(&mut alone, channels, rate, 0.0, 0, true);
        let step = rate as usize / 100 * channels;
        let loud: Vec<f32> = alone.chunks(step).map(|c| 10.0 * (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32 + 1e-6).log10()).collect();
        let rises: Vec<f32> = (0..loud.len()).map(|i| (loud[i..loud.len().min(i + 4)].iter().sum::<f32>() - loud[i.saturating_sub(4)..i].iter().sum::<f32>()).max(0.0) / 4.0).collect();
        let starts: Vec<f64> = lyrics.lines.iter().flat_map(|l| l.syllables.split_inclusive(|s| s.text.ends_with(' ')).map(|w| w[0].start as f64 / 1000.0)).collect();
        let fits = |starts: &[f64], shift: i32| starts.iter().filter_map(|s| rises.get(((s * 100.0) as i32 + shift).max(0) as usize)).sum::<f32>() / starts.len().max(1) as f32;
        for part in std::iter::once(&starts[..]).chain(starts.chunks(60)) {
            let best = (-60..=60).max_by(|&a, &b| fits(part, a).total_cmp(&fits(part, b))).unwrap();
            println!("{} words from {:.0} s: voice {:+} ms from the lyrics ({:.1}, {:.1} as they are)", part.len(), part[0], best * 10, fits(part, best), fits(part, 0));
        }
        for &(from, to) in found.spans.iter().take(4) {
            let (from, to) = (from + BEFORE, to - AFTER);
            let around = |samples: &[f32]| (((from - 0.5) * 100.0) as usize..((to + 0.5) * 100.0) as usize).step_by(4).map(|i| {
                let c = &samples[(i * step).min(samples.len())..((i + 4) * step).min(samples.len())];
                format!("{:.0}", 10.0 * (c.iter().map(|s| s * s).sum::<f32>() / c.len().max(1) as f32 + 1e-6).log10())
            }).collect::<Vec<_>>().join(" ");
            let mut left = after.clone();
            only.restart();
            only.run(&mut left, channels, rate, 0.0, 0, true);
            println!("{from:.2} to {to:.2}, from half a second before, each 40 ms\n  voice {}\n  left  {}", around(&alone), around(&left));
        }

        // The voice's strength over a stretch, by its share of the spectrum.
        let voice = |samples: &[f32], mask: &Mask, from: f64, to: f64| {
            let (mut spectrum, mut share, mut sum) = (Spectrum::new(), [0.0; BINS], 0.0);
            let mut at = from;
            while at < to {
                mask.at(at, rate, &mut share);
                spectrum.read(samples, channels, (at * rate as f64) as isize - FRAME as isize / 2);
                sum += (9..372).map(|bin| { let (l, r) = spectrum.strength(bin); ((l + r) * share[bin]).powi(2) }).sum::<f32>();
                at += HOP as f64 / rate as f64;
            }
            sum
        };
        let left = mask_of(made);
        for &(from, to) in &found.spans {
            // Where it is heard, which is a little after its time.
            let (from, to) = (from + BEFORE + 0.07, to - AFTER + 0.07);
            let db = |a: f32, b: f32| 10.0 * (a.max(1e-9) / b.max(1e-9)).log10();
            let words: String = lyrics.lines.iter().flat_map(|l| l.syllables.iter().chain(&l.background)).filter(|s| s.end as f64 > from * 1000.0 && (s.start as f64) < to * 1000.0).map(|s| s.text.as_str()).collect();
            println!("{from:7.2} to {to:7.2}: {:6.1} dB in it, {:6.1} before, {:6.1} after  {words}",
                db(voice(&after, &left, from, to), voice(&before, &mask, from, to)),
                db(voice(&after, &left, from - 0.15, from - 0.03), voice(&before, &mask, from - 0.15, from - 0.03)),
                db(voice(&after, &left, to + 0.03, to + 0.15), voice(&before, &mask, to + 0.03, to + 0.15)));
        }
    }
}
