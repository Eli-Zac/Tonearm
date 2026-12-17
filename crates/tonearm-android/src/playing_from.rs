//! Where the queue playing came from, for the line at the top of Now
//! playing, as Spotify's phone app has it: "PLAYING FROM PLAYLIST" over
//! the playlist's name, "PLAYING FROM SEARCH" over "\u{201c}sh\u{201d} in Search".
//!
//! The app knows where a play starts (the page, the search, the card), so
//! it says so just before it plays (`playing_from_next`); the queue taking
//! the songs takes that with it. Anything else that fills the queue (a
//! Tonearm Connect take-over, a session moved here, a song played
//! elsewhere) leaves no line, and Now playing says "Now playing". Kept
//! across restarts with the queue.

use crate::Tonearm;
use tonearm_core::store;

const KEY: &str = "playing-from";

/// The line: a small caps heading and the name under it.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PlayingFrom {
    /// "PLAYING FROM PLAYLIST", say.
    pub label: String,
    /// "Chill mix", say.
    pub name: String,
    /// The card or page it came from (a playlist, album or artist id,
    /// without "VL"), so that one's play button pauses it rather than
    /// starting it over. Empty for a search's or a song's radio.
    #[uniffi(default = "")]
    pub key: String,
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
        let mut from = self.from.lock().unwrap().clone()?;
        // Past the list's end, on the radio added after it (issue #7):
        // "BASED ON PLAYLIST" over the list's name.
        let current = self.queue.lock().unwrap().current().map(|s| s.video_id.clone());
        if current.is_some_and(|id| self.topped.lock().unwrap().contains(&id)) {
            from.label = match from.label.strip_prefix("PLAYING FROM") {
                Some(rest) => format!("BASED ON{rest}"),
                None => format!("BASED ON {}", from.label),
            };
        }
        Some(from)
    }
}

impl Tonearm {
    /// The queue was just replaced by a play from the app: it takes the
    /// line said for it, if any.
    pub(crate) fn take_playing_from(&self) {
        let from = self.from_next.lock().unwrap().take();
        self.keep_playing_from(from);
    }

    /// The queue was replaced some other way, or by a play that went
    /// elsewhere: no line, and nothing left waiting.
    pub(crate) fn drop_playing_from(&self, keep_current: bool) {
        self.from_next.lock().unwrap().take();
        if !keep_current {
            self.keep_playing_from(None);
        }
    }

    fn keep_playing_from(&self, from: Option<PlayingFrom>) {
        // A new list: nothing of it came from a radio yet.
        self.topped.lock().unwrap().clear();
        let saved = from.as_ref().map(|f| serde_json::json!({ "label": f.label, "name": f.name, "key": f.key }).to_string());
        *self.from.lock().unwrap() = from;
        let _ = match saved {
            Some(json) => store::save(KEY, &json),
            None => store::save(KEY, ""),
        };
    }

    /// The line saved with the queue last time.
    pub(crate) fn load_playing_from(&self) {
        let Some(json) = store::load(KEY).filter(|s| !s.is_empty()) else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else { return };
        let (Some(label), Some(name)) = (v["label"].as_str(), v["name"].as_str()) else { return };
        let key = v["key"].as_str().unwrap_or_default().into();
        *self.from.lock().unwrap() = Some(PlayingFrom { label: label.into(), name: name.into(), key });
    }
}
