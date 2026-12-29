//! The line at the top of Now playing: where the queue came from, worded by
//! the core (`tonearm_core::playing_from`).
//!
//! The app knows where a play starts (the page, the search, the card), so
//! it says so just before it plays (`playing_from_next`); the queue taking
//! the songs takes that with it. Anything else that fills the queue (a
//! Tonearm Connect take-over, a session moved here, a song played
//! elsewhere) leaves no line, and Now playing says "Now playing". Kept
//! across restarts with the queue.

use crate::pages::{core_item, Item};
use crate::Tonearm;
use tonearm_core::playing_from::PlayingFrom as Line;

/// The line: a small caps heading and the name under it.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PlayingFrom {
    /// "PLAYING FROM PLAYLIST", say.
    pub label: String,
    /// "Chill mix", say.
    pub name: String,
    /// The card or page it came from, without "VL". Empty for a search's or
    /// a song's radio.
    #[uniffi(default = "")]
    pub key: String,
}

/// None for a line with no name.
pub(crate) fn shown(line: Line) -> Option<PlayingFrom> {
    let key = line.key.strip_prefix("VL").unwrap_or(&line.key).to_string();
    (!line.name.is_empty()).then_some(PlayingFrom { label: line.label, name: line.name, key })
}

fn line(from: PlayingFrom) -> Line {
    Line { label: from.label, name: from.name, key: from.key }
}

#[uniffi::export]
pub fn playing_from_page(id: String, title: String) -> Option<PlayingFrom> {
    shown(Line::page(&id, &title))
}

#[uniffi::export]
pub fn playing_from_item(item: Item) -> Option<PlayingFrom> {
    shown(Line::item(&core_item(&item)))
}

#[uniffi::export]
pub fn playing_from_radio(name: String) -> Option<PlayingFrom> {
    shown(Line::radio(&name))
}

#[uniffi::export]
pub fn playing_from_artist(item: Item, id: String, shuffle: bool) -> Option<PlayingFrom> {
    shown(Line::artist(&core_item(&item), &id, shuffle))
}

#[uniffi::export]
pub fn playing_from_search(words: String) -> Option<PlayingFrom> {
    shown(Line::search(&words))
}

#[uniffi::export]
pub fn playing_from_home() -> Option<PlayingFrom> {
    shown(Line::home())
}

#[uniffi::export]
pub fn playing_from_library() -> Option<PlayingFrom> {
    shown(Line::library())
}

#[uniffi::export]
impl Tonearm {
    /// Where the next play comes from, said just before it starts. A play
    /// that goes to a Party or another device leaves the line as it was.
    pub fn playing_from_next(&self, from: Option<PlayingFrom>) {
        *self.from_next.lock().unwrap() = from;
    }

    /// The line for the queue playing here. None while this phone shows
    /// another device's queue (a Party's, a remote's), and for a queue that
    /// came without one.
    pub fn playing_from(&self) -> Option<PlayingFrom> {
        if self.remote_view().is_some() {
            return None;
        }
        let from = line(self.from.lock().unwrap().clone()?);
        let current = self.queue.lock().unwrap().current().map(|s| s.video_id.clone());
        let past = current.is_some_and(|id| self.topped.lock().unwrap().contains(&id));
        shown(if past { from.based_on() } else { from })
    }
}

impl Tonearm {
    /// The queue was just replaced by a play from the app: it takes the
    /// line said for it, if any.
    pub(crate) fn take_playing_from(&self) {
        let from = self.from_next.lock().unwrap().take();
        self.keep_playing_from(from);
    }

    /// The line said for the next play, left for it to take.
    pub(crate) fn said_next(&self) -> Line {
        self.from_next.lock().unwrap().clone().map(line).unwrap_or_default()
    }

    /// The queue was replaced some other way, or by a play that went
    /// elsewhere: no line, and nothing left waiting.
    pub(crate) fn drop_playing_from(&self, keep_current: bool) {
        self.from_next.lock().unwrap().take();
        if !keep_current {
            self.keep_playing_from(None);
        }
    }

    pub(crate) fn keep_playing_from(&self, from: Option<PlayingFrom>) {
        // A new list: nothing of it came from a radio yet.
        self.topped.lock().unwrap().clear();
        let kept = from.clone().map(line).unwrap_or_default();
        // Party DJ's is not kept: the list it put aside comes back.
        if kept.key != tonearm_core::dj::live::ID || !self.queue.lock().unwrap().lent() {
            kept.save();
        }
        *self.from.lock().unwrap() = from;
    }
}

/// The line saved with the queue last time.
pub(crate) fn saved() -> Option<PlayingFrom> {
    shown(Line::load())
}
