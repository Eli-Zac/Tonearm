//! When a song sings, read from its better map, for a mix that takes the
//! singing out and the picture of it.

use super::{kept_better, map, shared, Map, BINS, HOP, PIECE};
use crate::voice_share;
use crate::vocals::Sung;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The bins a voice is mostly in, about 200 to 4,000 Hz, and how much of the
/// sound there is the voice's while it sings, of 255.
const VOICE: std::ops::Range<usize> = 19..372;
const SINGS: usize = 51;
/// Breaths this short, in seconds, don't part two lines, and anything
/// shorter than `SHORTEST` isn't one.
const BREATH: f64 = 0.35;
const SHORTEST: f64 = 0.2;

static FOUND: Mutex<BTreeMap<String, Sung>> = Mutex::new(BTreeMap::new());

fn found() -> std::sync::MutexGuard<'static, BTreeMap<String, Sung>> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner())
}

/// When `song` sings. None until `find` has found its better map.
pub fn sung(song: &str) -> Option<Sung> {
    found().get(song).cloned()
}

/// Gets `song`'s better map, from the server if it isn't kept here, for
/// `sung` and for a mix to play by. Whether it has one. Blocks.
pub fn find(song: &str) -> bool {
    if sung(song).is_some() {
        return true;
    }
    let Some(spans) = better(song).and_then(|map| spans(&map)) else { return false };
    found().insert(song.to_string(), Arc::new(spans));
    true
}

/// `find` in the background, for a mix that is on its way.
pub(crate) fn find_ahead(song: &str) {
    if sung(song).is_some() {
        return;
    }
    let song = song.to_string();
    let _ = std::thread::Builder::new().name("singing".into()).spawn(move || find(&song));
}

/// `song`'s better map, kept here or the server's.
pub(super) fn better(song: &str) -> Option<Map> {
    kept_better(song)
        .and_then(|bytes| Map::read(&bytes))
        .or_else(|| voice_share::reachable().then(|| shared(song, map::QUICK)).flatten())
}

fn spans(map: &Map) -> Option<Vec<(f64, f64)>> {
    let step = 2.0 * HOP as f64 / map.rate as f64;
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for (i, piece) in map.pieces.iter().enumerate() {
        let piece = map::unpack(piece).ok()?;
        for (j, frame) in piece.chunks(2 * BINS).enumerate() {
            let sum: usize = frame[VOICE].iter().map(|&share| share as usize).sum();
            if sum < SINGS * VOICE.len() {
                continue;
            }
            let at = (i * PIECE / 2 + j) as f64 * step;
            match spans.last_mut().filter(|(_, end)| at - *end < BREATH) {
                Some((_, end)) => *end = at + step,
                None => spans.push((at, at + step)),
            }
        }
    }
    spans.retain(|(from, to)| to - from >= SHORTEST);
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_tells_when_its_song_sings() {
        let rate = 44_100;
        let second = |frame: usize| (frame * HOP) as f64 / rate as f64;
        // Singing from 2 to 4 seconds with a breath in it, and one stray sound.
        let sings = |at: f64| (2.0..3.0).contains(&at) || (3.2..4.0).contains(&at) || (6.0..6.1).contains(&at);
        let pieces = (0..2)
            .map(|i| {
                let piece: Vec<u8> = (0..PIECE * BINS).map(|n| if sings(second(i * PIECE + n / BINS)) { 200 } else { 5 }).collect();
                map::pack(&piece).unwrap()
            })
            .collect();
        let spans = spans(&Map { version: map::BEST, rate, pieces }).unwrap();
        assert_eq!(spans.len(), 1, "{spans:?}");
        assert!((spans[0].0 - 2.0).abs() < 0.1 && (spans[0].1 - 4.0).abs() < 0.1, "{spans:?}");
    }
}
