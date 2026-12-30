//! The line under Now playing's seek bar: what the player is doing, in a
//! word or two. Buffering while the song opens, Mixing through a mix into
//! it, Analysing while its beats (or the next song's) are being found for
//! a mix, and otherwise the quality it streams at.

use crate::{PlayState, Tonearm};
use tonearm_core::play_status::{self, Now, Viewer};
use tonearm_core::settings;

/// A song's stream link was resolved for the player.
pub(crate) fn note_stream(video_id: &str, url: &str) {
    tonearm_core::library_share::streamed(video_id);
    play_status::streams_from(video_id, url);
}

/// Whether a status line is about something under way.
#[uniffi::export]
pub fn play_status_busy(line: String) -> bool {
    play_status::is_busy(&line)
}

/// Words of a status line, then the percentage after them, if any.
#[derive(uniffi::Record)]
pub struct StatusPart {
    pub text: String,
    pub percent: Option<u32>,
}

#[uniffi::export]
pub fn play_status_parts(line: String) -> Vec<StatusPart> {
    play_status::parts(&line).into_iter().map(|p| StatusPart { text: p.text, percent: p.percent }).collect()
}

/// Whether two status lines differ in their numbers alone.
#[uniffi::export]
pub fn play_status_same(a: String, b: String) -> bool {
    play_status::same_but_numbers(&a, &b)
}

/// One of the Status line page's switches.
#[derive(uniffi::Record)]
pub struct DevSwitch {
    pub title: String,
    pub about: String,
    pub on: bool,
}

/// What the Status line page can add under the seek bar.
#[uniffi::export]
pub fn dev_status_switches() -> Vec<DevSwitch> {
    let on = settings::dev_status_all();
    let switches = settings::DEV_STATUS.iter().zip(on);
    switches.map(|((_, title, about), on)| DevSwitch { title: title.to_string(), about: about.to_string(), on }).collect()
}

#[uniffi::export]
pub fn set_dev_status(index: u32, on: bool) {
    settings::set_dev_status(index as usize, on);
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
        self.status_line(Viewer::Here)
    }
}

impl Tonearm {
    /// The line as `play_status` has it, for `viewer`'s screen.
    pub(crate) fn status_line(&self, viewer: Viewer) -> String {
        if self.party_remote_view().is_some() {
            return self.party_remote_status();
        }
        if self.connect_remote_view().is_some() {
            return self.connect_remote_status();
        }
        let Some(song) = self.current_song() else { return String::new() };
        let playback = self.playback();
        if matches!(playback.state, PlayState::Failed) {
            return tonearm_core::plain::short(&playback.error).into();
        }
        let (next, videos) = {
            let queue = self.queue.lock().unwrap();
            let next = queue.follows().and_then(|i| queue.items().get(i).map(|s| s.video_id.clone()));
            let videos: Vec<String> = queue.items().iter().filter(|s| s.is_video).map(|s| s.video_id.clone()).collect();
            (next, videos)
        };
        let is_song = |id: &&str| !videos.iter().any(|v| v.as_str() == *id);
        let waits = next
            .as_deref()
            .filter(|_| self.mixing().is_mix())
            .map(|next| (Some(song.video_id.as_str()).filter(is_song), Some(next).filter(is_song)));
        play_status::line(&Now {
            video_id: &song.video_id,
            loading: matches!(playback.state, PlayState::Loading),
            mixing: self.mix_under_way(false).length_ms > 0 || self.audio.status.mix_settling(),
            waits,
            duration_ms: playback.duration_ms,
            viewer,
        })
    }
}

#[uniffi::export]
impl Tonearm {
    /// The second line, from what the Status line page has on; empty for
    /// nothing to say, None with them all off. A Tonearm Connect remote's is
    /// the active device's; a Party guest has none.
    pub fn play_status_details(&self) -> Option<String> {
        if !settings::dev_status_all().contains(&true) {
            return None;
        }
        if self.party_remote_view().is_some() {
            return Some(String::new());
        }
        if self.connect_remote_view().is_some() {
            return Some(self.connect_remote_details());
        }
        let song = self.current_song();
        let loading = matches!(self.playback().state, PlayState::Loading);
        Some(song.map(|s| play_status::details(&s.video_id, loading)).unwrap_or_default())
    }
}
