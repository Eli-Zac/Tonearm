//! The songs people in a Party sing, whose own singing goes off whatever the
//! slider says (docs/party.md, Karaoke). Each has a level of its own, so the
//! slider's is never touched and needs no putting back.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

/// How loud the singing of a song somebody sings is, until the slider is
/// moved while it plays.
const SUNG_OVER: f32 = 0.0;

struct Sung {
    playing: Option<String>,
    /// The song before it, which can still be mixing out.
    before: Option<String>,
    levels: BTreeMap<String, f32>,
}

static SUNG: Mutex<Sung> = Mutex::new(Sung { playing: None, before: None, levels: BTreeMap::new() });
/// Whether there are any, so that other songs play without the lock.
static ANY: AtomicBool = AtomicBool::new(false);

fn sung() -> MutexGuard<'static, Sung> {
    SUNG.lock().unwrap_or_else(|e| e.into_inner())
}

impl Sung {
    fn sing(&mut self, playing: Option<&str>, songs: impl IntoIterator<Item = String>) {
        if self.playing.as_deref() != playing {
            self.before = std::mem::replace(&mut self.playing, playing.map(str::to_string));
        }
        let mut old = std::mem::take(&mut self.levels);
        if let Some((song, level)) = self.before.as_ref().and_then(|song| old.remove_entry(song)) {
            self.levels.insert(song, level);
        }
        for song in songs {
            let level = old.remove(&song).unwrap_or(SUNG_OVER);
            self.levels.entry(song).or_insert(level);
        }
    }

    /// Whether the song playing is sung, and so has a level to set.
    fn set_now(&mut self, level: f32) -> bool {
        let own = self.playing.as_ref().and_then(|song| self.levels.get_mut(song));
        own.map(|own| *own = level).is_some()
    }
}

/// `songs` are sung by people in the Party, among them maybe the one
/// `playing`: their own singing goes, as soon as each starts.
pub(crate) fn sing(playing: Option<&str>, songs: impl IntoIterator<Item = String>) {
    let mut sung = sung();
    sung.sing(playing, songs);
    ANY.store(!sung.levels.is_empty(), Ordering::Relaxed);
}

/// Every song plays as the slider says again.
pub(crate) fn stop_singing() {
    if ANY.swap(false, Ordering::Relaxed) {
        *sung() = Sung { playing: None, before: None, levels: BTreeMap::new() };
    }
}

pub(super) fn level_of(song: &str) -> Option<f32> {
    ANY.load(Ordering::Relaxed).then(|| sung().levels.get(song).copied())?
}

pub(super) fn level_now() -> Option<f32> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let sung = sung();
    sung.levels.get(sung.playing.as_ref()?).copied()
}

pub(super) fn set_now(level: f32) -> bool {
    ANY.load(Ordering::Relaxed) && sung().set_now(level)
}

/// Held by the tests that have songs sung, which every one of them shares.
#[cfg(test)]
pub(crate) static SINGING_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn nobody() -> Sung {
        Sung { playing: None, before: None, levels: BTreeMap::new() }
    }

    #[test]
    fn a_level_set_by_hand_lasts_for_its_song() {
        let mut sung = nobody();
        sung.sing(Some("a"), songs(&["a", "b", "c"]));
        assert!(sung.set_now(0.6));
        sung.sing(Some("a"), songs(&["a", "b", "c"]));
        assert_eq!((sung.levels["a"], sung.levels["b"]), (0.6, SUNG_OVER));
        // Mixing out, it stays as it was; the next one is down.
        sung.sing(Some("b"), songs(&["b", "c"]));
        assert_eq!((sung.levels["a"], sung.levels["b"]), (0.6, SUNG_OVER));
        sung.sing(Some("c"), songs(&["c"]));
        assert!(!sung.levels.contains_key("a"));
    }

    #[test]
    fn a_song_nobody_sings_goes_by_the_slider() {
        let mut sung = nobody();
        sung.sing(Some("radio"), songs(&["a"]));
        assert!(!sung.set_now(0.5), "the slider's own level is set instead");
        assert_eq!(sung.levels.get("radio"), None);
        assert_eq!(sung.levels["a"], SUNG_OVER);
        // Mixing into it, a song that was sung stays down.
        sung.sing(Some("a"), songs(&["a"]));
        sung.sing(Some("more radio"), songs(&[]));
        assert_eq!(sung.levels["a"], SUNG_OVER);
    }

    #[test]
    fn the_sliders_own_level_is_left_alone() {
        let _alone = SINGING_TEST.lock().unwrap();
        let id = "party-sings-this";
        let own = super::super::own_level();
        sing(Some(id), songs(&[id]));
        assert_eq!(super::super::level_of(Some(id)), SUNG_OVER);
        assert_eq!(super::super::level_of(Some("another")), own);
        assert_eq!((super::super::level(), super::super::level_of(None)), (SUNG_OVER, SUNG_OVER));
        super::super::set_level(0.4);
        assert_eq!((super::super::level(), super::super::own_level()), (0.4, own));
        stop_singing();
        assert_eq!(super::super::level_of(Some(id)), own);
        assert_eq!(super::super::level(), own);
    }
}
