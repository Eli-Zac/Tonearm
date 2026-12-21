//! The line under Now playing's seek bar: what the player is doing, in a
//! word or two. Buffering while the song opens, Mixing through a mix into
//! it, Analysing while its beats (or the next song's) are being found for
//! a mix, and otherwise the quality it streams at.

use crate::{PlayState, Tonearm};
use std::collections::VecDeque;
use std::sync::Mutex;
use tonearm_core::{analysis, offline};

/// The quality of the songs resolved lately, by video id, newest last.
static QUALITY: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());

/// A song's stream link was resolved: its quality is noted for the line.
pub(crate) fn note_stream(video_id: &str, url: &str) {
    tonearm_core::library_share::streamed(video_id);
    let Some(label) = tonearm_core::resolver::quality(url) else { return };
    let mut known = QUALITY.lock().unwrap();
    known.retain(|(id, _)| id != video_id);
    known.push_back((video_id.to_string(), label));
    while known.len() > 16 {
        known.pop_front();
    }
}

/// The last downloaded song's quality worked out from its file, so the file
/// isn't looked at four times a second.
static DOWNLOADED: Mutex<Option<(String, Option<String>)>> = Mutex::new(None);

/// What the song streams at, or for a song the user downloaded, that it
/// plays from the download and at what quality. A song streamed before
/// plays from the phone's cache, which counts as streamed: its quality is
/// the stream's.
fn quality_of(video_id: &str, duration_ms: u64) -> Option<String> {
    let downloaded = offline::is_downloaded(video_id);
    // From a computer's lossless library at home (a download plays first).
    if !downloaded {
        if let Some(label) = tonearm_core::library_share::label(video_id) {
            return Some(label);
        }
    }
    let streamed = QUALITY.lock().unwrap().iter().rev().find(|(id, _)| id == video_id).map(|(_, label)| label.clone());
    if streamed.is_some() && !downloaded {
        return streamed;
    }
    // Not resolved this time (it plays from the download or the cache):
    // worked out from the file.
    let from_file = {
        let mut known = DOWNLOADED.lock().unwrap();
        match known.as_ref().filter(|(id, _)| id == video_id) {
            Some((_, label)) => label.clone(),
            None => {
                let label = offline::file_quality(video_id, duration_ms);
                // Kept once its length was known to work it out with.
                if duration_ms > 0 {
                    *known = Some((video_id.to_string(), label.clone()));
                }
                label
            }
        }
    };
    let quality = from_file.or(streamed);
    if !downloaded {
        return quality;
    }
    Some(match quality {
        Some(quality) => format!("Downloaded • {quality}"),
        None => "Downloaded".into(),
    })
}

#[uniffi::export]
impl Tonearm {
    /// Where the mix into the next song starts and ends, in milliseconds of
    /// the song playing, for the band of light on the seek bar; empty for
    /// none (not mixing, not planned yet). A Party guest's is the host's and
    /// a Tonearm Connect remote's the active device's, as their states say.
    pub fn mix_span_ms(&self) -> Vec<i64> {
        if self.party_remote_view().is_some() {
            return self.party_remote_mix_ms();
        }
        if self.connect_remote_view().is_some() {
            return self.connect_remote_mix_ms();
        }
        let Some(song) = self.current_song() else { return Vec::new() };
        match self.mix_mark.lock().unwrap().as_ref() {
            Some((id, (from, to))) if *id == song.video_id => vec![(*from * 1000.0) as i64, (*to * 1000.0) as i64],
            _ => Vec::new(),
        }
    }

    /// How many times the signed in Last.fm user has played the song
    /// playing, for Now playing; -1 while unknown, and on a Party guest's
    /// view. A Tonearm Connect remote's is the active device's, as its state
    /// says.
    pub fn lastfm_plays(&self) -> i64 {
        if self.party_remote_view().is_some() {
            return -1;
        }
        if self.connect_remote_view().is_some() {
            return self.connect_remote_plays();
        }
        let Some(song) = self.current_song() else { return -1 };
        tonearm_core::services::lastfm_plays(&song.title).map_or(-1, i64::from)
    }

    /// What the line under the seek bar says now; empty for nothing. A
    /// Tonearm Connect remote's is the active device's, as its state says
    /// (empty from a device too old to send it); a Party guest's is the
    /// host's, the same way.
    pub fn play_status(&self) -> String {
        self.status_line(true)
    }

    /// The line as `play_status` has it, with Mixing left out when
    /// `mixing` is false: for Tonearm Connect's state, whose remotes work
    /// Mixing out from the mix's times.
    pub(crate) fn status_line(&self, mixing: bool) -> String {
        if self.party_remote_view().is_some() {
            return self.party_remote_status();
        }
        if self.connect_remote_view().is_some() {
            return self.connect_remote_status();
        }
        let Some(song) = self.current_song() else { return String::new() };
        let playback = self.playback();
        if matches!(playback.state, PlayState::Loading) {
            return "Buffering".into();
        }
        if mixing && (self.mix_under_way(false).length_ms > 0 || self.audio.status.mix_settling()) {
            return "Mixing".into();
        }
        let next = {
            let queue = self.queue.lock().unwrap();
            queue.follows().and_then(|i| queue.items().get(i).map(|s| s.video_id.clone()))
        };
        // A mix waiting on either song's analysis (the next one downloads
        // and is analysed early in the song): which, and what it waits on.
        if self.mixing().is_mix() && next.is_some() {
            let videos = {
                let queue = self.queue.lock().unwrap();
                queue.items().iter().filter(|s| s.is_video).map(|s| s.video_id.clone()).collect::<Vec<_>>()
            };
            let is_song = |id: &&str| !videos.iter().any(|v| v.as_str() == *id);
            let playing = Some(song.video_id.as_str()).filter(is_song);
            let next = next.as_deref().filter(is_song);
            if let Some(line) = analysis::mix_wait(playing, next) {
                return line;
            }
        }
        match playback.state {
            PlayState::Playing | PlayState::Paused => quality_of(&song.video_id, playback.duration_ms).unwrap_or_default(),
            _ => String::new(),
        }
    }
}
