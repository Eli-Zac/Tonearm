//! When someone sings in a song, from its synced lyrics, so automix can keep
//! two voices from singing over each other: a mix point is scored lower the
//! more of its overlap has the old song singing, or the new one.
//!
//! Learned from every lyrics fetch (`lyrics::fetch`), and asked for ahead
//! for the songs of the next mix (`prefetch`), which plans it again once
//! they come. Kept on disk too, so a pair mixes the same on the next run
//! before its lyrics are fetched again; a song without synced lyrics is
//! just not known, and mixes as before.

use crate::innertube::Client;
use crate::lyrics::{self, Lyrics};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Stretches of singing, start and end in seconds of the song, in order.
pub type Sung = Arc<Vec<(f64, f64)>>;

static SUNG: Mutex<Option<HashMap<String, Sung>>> = Mutex::new(None);
/// Songs whose lyrics were asked for ahead, so they are asked for once.
static ASKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Songs looked for among those kept on disk.
static LOOKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// A line whose end the source doesn't give is taken to last this long, or
/// until the next line, whichever comes first.
const LINE_GUESS: f64 = 4.0;
/// Lines closer than this are one stretch of singing: a breath between
/// lines is not room for a mix.
const BREATH: f64 = 1.5;

/// The stretches of singing in synced lyrics, or None for plain ones.
pub fn spans(lyrics: &Lyrics) -> Option<Vec<(f64, f64)>> {
    if !lyrics.synced || lyrics.lines.is_empty() {
        return None;
    }
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (i, line) in lyrics.lines.iter().enumerate() {
        if line.text.trim().is_empty() && line.syllables.is_empty() {
            continue;
        }
        let start = line.start as f64 / 1000.0;
        let next = lyrics.lines.get(i + 1).map(|n| n.start as f64 / 1000.0);
        let end = if line.end > line.start {
            line.end as f64 / 1000.0
        } else {
            let guess = start + LINE_GUESS;
            next.map_or(guess, |n| n.min(guess))
        };
        match out.last_mut() {
            Some(last) if start - last.1 < BREATH => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Keeps when someone sings in `video_id`, from its lyrics. A song newly
/// known makes kept mix plans stale, so they are planned again with it.
pub fn learn(video_id: &str, lyrics: &Lyrics) {
    let Some(spans) = spans(lyrics) else { return };
    // Kept on disk to the millisecond or so.
    let same = |known: &[(f64, f64)]| {
        known.len() == spans.len() && known.iter().zip(&spans).all(|(a, b)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01)
    };
    let new = sung(video_id).is_none_or(|known| !same(&known));
    if !new {
        return;
    }
    crate::library::save_sung(video_id, &spans);
    SUNG.lock().unwrap().get_or_insert_with(HashMap::new).insert(video_id.to_string(), Arc::new(spans));
    crate::next_song::replan();
}

/// When someone sings in `video_id`, if its synced lyrics are known, now
/// or on an earlier run: so a pair mixes the same however soon its lyrics
/// come.
pub fn sung(video_id: &str) -> Option<Sung> {
    if let Some(known) = SUNG.lock().unwrap().as_ref().and_then(|s| s.get(video_id).cloned()) {
        return Some(known);
    }
    // Looked for on disk once a run.
    if !LOOKED.lock().unwrap().get_or_insert_with(HashSet::new).insert(video_id.to_string()) {
        return None;
    }
    let kept = Arc::new(crate::library::sung(video_id)?);
    SUNG.lock().unwrap().get_or_insert_with(HashMap::new).insert(video_id.to_string(), kept.clone());
    Some(kept)
}

/// Seconds of singing from `from` to `to`.
pub fn singing(spans: &[(f64, f64)], from: f64, to: f64) -> f64 {
    spans.iter().map(|&(a, b)| (b.min(to) - a.max(from)).max(0.0)).sum()
}

/// Asks for a song's lyrics on a thread of its own, once, so its singing
/// is known for the mix into or out of it. Does nothing for a song already
/// known or asked for.
pub fn prefetch(client: &Client, video_id: &str, title: &str, artist: &str, seconds: f32) {
    if video_id.is_empty() || sung(video_id).is_some() {
        return;
    }
    if !ASKED.lock().unwrap().get_or_insert_with(HashSet::new).insert(video_id.to_string()) {
        return;
    }
    let (client, id, title, artist) = (client.clone(), video_id.to_string(), title.to_string(), artist.to_string());
    std::thread::Builder::new()
        .name("vocals".into())
        .spawn(move || {
            // Learned inside, as every fetch is.
            let _ = lyrics::fetch_ahead(&client, &lyrics::Query { video_id: &id, title: &title, artist: &artist, seconds, video: false });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::Line;

    fn line(start: u32, end: u32, text: &str) -> Line {
        Line { start, end, text: text.into(), ..Default::default() }
    }

    #[test]
    fn lines_close_together_are_one_stretch() {
        let lyrics = Lyrics {
            lines: vec![line(10_000, 13_000, "a"), line(13_500, 16_000, "b"), line(40_000, 0, "c"), line(42_000, 0, "d")],
            synced: true,
            source: "test",
        };
        let spans = spans(&lyrics).unwrap();
        // The last two have no ends: up to the next line, then a guess.
        assert_eq!(spans, vec![(10.0, 16.0), (40.0, 46.0)]);
        assert_eq!(singing(&spans, 0.0, 12.0), 2.0);
        assert_eq!(singing(&spans, 16.0, 40.0), 0.0);
        assert!(super::spans(&Lyrics { synced: false, ..lyrics }).is_none());
    }
}
