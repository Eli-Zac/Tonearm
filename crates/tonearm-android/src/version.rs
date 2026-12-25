//! Song | Video on Now playing, as YouTube Music's app has it: the playing
//! song swapped for its music video, or a video for its song, from the same
//! moment. The pair is found by search and taken only when surely the same
//! recording (`tonearm_core::song_version::counterpart`).
use crate::{Song, Tonearm, TonearmError};
use std::sync::atomic::Ordering;
use tonearm_core::innertube::{self, model::Item};

/// A queued song as the core's item, marked a video when it is one.
fn version_item(song: &Song) -> Item {
    let mut item = crate::song_item(song);
    if song.is_video && !innertube::is_video(&item) {
        item.subtitle = format!("Video • {}", item.subtitle);
    }
    item
}

#[uniffi::export]
impl Tonearm {
    /// Whether the playing song has its other version (a song's music
    /// video, or a video's song), for the switch over the cover. Blocks on
    /// the network the first time a song is asked about.
    pub fn has_other_version(&self) -> bool {
        let Some(song) = self.queue.lock().unwrap().current().cloned() else { return false };
        tonearm_core::song_version::counterpart(&self.client, &version_item(&song)).is_some()
    }

    /// Whether the playing song is a music video, without reading the whole
    /// queue over.
    pub fn playing_is_video(&self) -> bool {
        self.now_playing().is_some_and(|s| s.is_video) || self.connect_remote_video()
    }

    /// Plays the playing song's other version in its place in the queue,
    /// from where it is now. Nothing when none was found.
    pub fn switch_version(&self) -> Result<(), TonearmError> {
        // A remote asks the device playing, which knows where it is.
        if self.connect_remote("switch_version", serde_json::json!({})) {
            return Ok(());
        }
        let (index, song) = {
            let queue = self.queue.lock().unwrap();
            (queue.index(), queue.current().cloned())
        };
        let Some(song) = song else { return Ok(()) };
        let Some(Some(other)) = tonearm_core::song_version::known_counterpart(&version_item(&song)) else {
            return Ok(());
        };
        let Some(other) = crate::song(&other) else { return Ok(()) };
        let ms = self.audio.status.position_ms.load(Ordering::SeqCst);
        let swapped = self.queue.lock().unwrap().swap_at(index, |s| s.video_id == song.video_id, other.clone());
        if !swapped {
            return Ok(());
        }
        self.party_swapped(&song.video_id, &other.video_id);
        *self.resume_at.lock().unwrap() = Some((other.video_id.clone(), ms));
        self.changed();
        self.play_current()
    }
}
