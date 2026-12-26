//! Plays owed to Last.fm and to YouTube Music: kept across restarts until
//! they go, so one that counted offline, or with the service unreachable,
//! is told later, as a scrobbler that works offline keeps them. Scrobbles
//! keep the time they were played.

use crate::listen::Play;
use serde_json::{json, Value};
use std::sync::Mutex;

/// A play not yet told.
#[derive(Clone, Debug, PartialEq)]
pub enum Owed {
    /// A Last.fm scrobble: `at` is when it started, in Unix seconds.
    Scrobble { artist: String, track: String, album: String, duration: u32, at: u64 },
    /// A play for YouTube Music's history and listening time, kept from
    /// when it counts so a play cut off by the app closing still goes;
    /// `tries` counts the times YouTube Music refused it.
    Play { play: Play, title: String, artist: String, tries: u32 },
}

/// A play waiting to be told, as a list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub title: String,
    pub artist: String,
    /// When it was played, in Unix seconds.
    pub at: u64,
    /// For Last.fm, else for YouTube Music.
    pub lastfm: bool,
}

impl Waiting {
    /// "Wisp • 5 minutes ago", under its title.
    pub fn line(&self) -> String {
        let ago = crate::words::ago(self.at as i64 * 1000);
        if self.artist.is_empty() { ago } else { format!("{} • {ago}", self.artist) }
    }
}

/// How many plays wait for each service: "2 for Last.fm, 1 for YouTube
/// Music", or "Nothing waiting".
pub fn waiting_line(waiting: &[Waiting]) -> String {
    let lastfm = waiting.iter().filter(|w| w.lastfm).count();
    let counts = [(lastfm, "Last.fm"), (waiting.len() - lastfm, "YouTube Music")];
    let parts: Vec<String> = counts.iter().filter(|(n, _)| *n > 0).map(|(n, service)| format!("{n} for {service}")).collect();
    if parts.is_empty() { "Nothing waiting".into() } else { parts.join(", ") }
}

impl Owed {
    fn to_json(&self) -> Value {
        match self {
            Owed::Scrobble { artist, track, album, duration, at } => json!({
                "kind": "scrobble", "artist": artist, "track": track, "album": album, "duration": duration, "at": at,
            }),
            Owed::Play { play, title, artist, tries } => json!({
                "kind": "play", "video_id": play.video_id, "nonce": play.nonce, "at": play.at, "heard": play.heard,
                "title": title, "artist": artist, "tries": tries,
            }),
        }
    }

    fn from_json(v: &Value) -> Option<Owed> {
        let text = |name: &str| v[name].as_str().map(str::to_string);
        let number = |name: &str| v[name].as_u64();
        match v["kind"].as_str()? {
            "scrobble" => Some(Owed::Scrobble {
                artist: text("artist")?,
                track: text("track")?,
                album: text("album").unwrap_or_default(),
                duration: number("duration").unwrap_or(0) as u32,
                at: number("at")?,
            }),
            "play" => Some(Owed::Play {
                play: Play {
                    video_id: text("video_id")?,
                    nonce: text("nonce")?,
                    at: number("at")?,
                    heard: v["heard"]
                        .as_array()?
                        .iter()
                        .filter_map(|s| Some((s[0].as_f64()? as f32, s[1].as_f64()? as f32)))
                        .collect(),
                },
                title: text("title").unwrap_or_default(),
                artist: text("artist").unwrap_or_default(),
                tries: number("tries").unwrap_or(0) as u32,
            }),
            _ => None,
        }
    }

    fn waiting(&self) -> Waiting {
        match self {
            Owed::Scrobble { artist, track, at, .. } => {
                Waiting { title: track.clone(), artist: artist.clone(), at: *at, lastfm: true }
            }
            Owed::Play { play, title, artist, .. } => {
                Waiting { title: title.clone(), artist: artist.clone(), at: play.at, lastfm: false }
            }
        }
    }
}

/// Saved encrypted, with the sign ins (`store`).
const NAME: &str = "outbox";
/// The most kept: the oldest go past it.
const KEEP: usize = 3000;
/// Last.fm takes scrobbles up to 14 days old, and no older.
const SCROBBLE_AGE_LIMIT: u64 = 14 * 24 * 3600;
/// A play YouTube Music refused this many times is let go.
const PLAY_TRIES: u32 = 8;

/// Held over each read and write, so two threads never lose each other's.
static LOCK: Mutex<()> = Mutex::new(());

/// Runs `change` on the saved list, saving it after.
fn with<T>(change: impl FnOnce(&mut Vec<Owed>) -> T) -> T {
    let _held = LOCK.lock().unwrap();
    let saved = crate::store::load(NAME).and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok());
    let mut all: Vec<Owed> = saved.iter().flatten().filter_map(Owed::from_json).collect();
    let before = all.clone();
    let out = change(&mut all);
    if all != before {
        if all.is_empty() {
            crate::store::clear(NAME);
        } else {
            let text = Value::Array(all.iter().map(Owed::to_json).collect()).to_string();
            let _ = crate::store::save(NAME, &text);
        }
    }
    out
}

/// Keeps a play to tell later.
pub fn add(owed: Owed) {
    with(|all| push(all, owed));
}

/// The scrobbles owed, oldest first, at most `max`, after letting go of
/// those Last.fm would no longer take at `now`.
pub fn scrobbles(max: usize, now: u64) -> Vec<Owed> {
    with(|all| {
        drop_stale(all, now);
        all.iter().filter(|o| matches!(o, Owed::Scrobble { .. })).take(max).cloned().collect()
    })
}

/// These went: no longer owed.
pub fn settled(sent: &[Owed]) {
    with(|all| all.retain(|o| !sent.contains(o)));
}

/// Every play waiting, the latest first, after letting go of scrobbles
/// Last.fm would no longer take at `now`.
pub fn waiting(now: u64) -> Vec<Waiting> {
    with(|all| {
        drop_stale(all, now);
        all.iter().rev().map(Owed::waiting).collect()
    })
}

/// Keeps a play of the song `title` by `artist` that counted, to send once
/// it ends.
pub fn keep_play(play: Play, title: String, artist: String) {
    with(|all| push(all, Owed::Play { play, title, artist, tries: 0 }));
}

/// A play kept is over: it keeps all that was heard. One not kept (it
/// isn't told to YouTube Music) stays so.
pub fn play_ended(play: Play) {
    with(|all| {
        if let Some(Owed::Play { play: kept, .. }) = all.iter_mut().find(|o| owed_nonce(o) == Some(&play.nonce)) {
            *kept = play;
        }
    });
}

/// Lets go of the plays owed to YouTube Music: another account signed in.
pub(crate) fn forget_plays() {
    with(|all| all.retain(|o| matches!(o, Owed::Scrobble { .. })));
}

/// Sends the plays owed to YouTube Music, oldest first, until it can't be
/// reached. None go before it is known whose history they would go in.
/// Blocks, so call it from a worker. The songs that went.
pub fn send_plays(client: &crate::innertube::Client) -> Vec<String> {
    if !crate::youtube_account::settle(client) {
        return Vec::new();
    }
    let owed = with(|all| all.iter().filter(|o| matches!(o, Owed::Play { .. })).cloned().collect::<Vec<_>>());
    let mut sent = Vec::new();
    for owed in owed {
        let Owed::Play { play, .. } = &owed else { continue };
        match client.record_play(play) {
            Ok(()) => {
                settled(std::slice::from_ref(&owed));
                sent.push(play.video_id.clone());
            }
            Err(message) if crate::innertube::unreachable(&message) => break,
            Err(message) => {
                crate::audio::note(&format!("YouTube Music refused the play of {}: {message}", play.video_id));
                with(|all| tried(all, &owed));
            }
        }
    }
    sent
}

fn owed_nonce(owed: &Owed) -> Option<&String> {
    match owed {
        Owed::Play { play, .. } => Some(&play.nonce),
        Owed::Scrobble { .. } => None,
    }
}

/// Adds `owed`, letting the oldest go past [`KEEP`].
fn push(all: &mut Vec<Owed>, owed: Owed) {
    all.push(owed);
    let over = all.len().saturating_sub(KEEP);
    all.drain(..over);
}

/// Lets go of scrobbles Last.fm would no longer take at `now`.
fn drop_stale(all: &mut Vec<Owed>, now: u64) {
    all.retain(|o| !matches!(o, Owed::Scrobble { at, .. } if now.saturating_sub(*at) > SCROBBLE_AGE_LIMIT));
}

/// A play YouTube Music refused: one more try, let go after
/// [`PLAY_TRIES`].
fn tried(all: &mut Vec<Owed>, owed: &Owed) {
    let Some(at) = all.iter().position(|o| o == owed) else { return };
    if let Owed::Play { tries, .. } = &mut all[at] {
        *tries += 1;
        if *tries >= PLAY_TRIES {
            all.remove(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrobble(track: &str, at: u64) -> Owed {
        Owed::Scrobble { artist: "A".into(), track: track.into(), album: String::new(), duration: 200, at }
    }

    fn play(tries: u32) -> Owed {
        let play = Play { video_id: "v".into(), nonce: "n".into(), at: 1, heard: vec![(0.0, 30.5), (60.0, 90.0)] };
        Owed::Play { play, title: "T".into(), artist: "A".into(), tries }
    }

    #[test]
    fn an_owed_play_reads_back_as_it_was_kept() {
        for owed in [scrobble("t", 5), play(2)] {
            assert_eq!(Owed::from_json(&owed.to_json()), Some(owed));
        }
    }

    #[test]
    fn scrobbles_too_old_for_last_fm_are_let_go() {
        let now = 2_000_000_000;
        let mut all = vec![scrobble("old", now - SCROBBLE_AGE_LIMIT - 1), scrobble("new", now - 60)];
        drop_stale(&mut all, now);
        assert_eq!(all, [scrobble("new", now - 60)]);
    }

    #[test]
    fn the_line_counts_each_service_and_leaves_out_one_with_none() {
        let waiting = |lastfm| Waiting { title: "T".into(), artist: "A".into(), at: 1, lastfm };
        assert_eq!(waiting_line(&[]), "Nothing waiting");
        assert_eq!(waiting_line(&[waiting(false)]), "1 for YouTube Music");
        assert_eq!(waiting_line(&[waiting(true), waiting(false), waiting(true)]), "2 for Last.fm, 1 for YouTube Music");
    }

    #[test]
    fn a_play_refused_again_and_again_is_let_go() {
        let mut all = vec![play(0)];
        for _ in 1..PLAY_TRIES {
            let owed = all[0].clone();
            tried(&mut all, &owed);
        }
        assert_eq!(all, [play(PLAY_TRIES - 1)]);
        let owed = all[0].clone();
        tried(&mut all, &owed);
        assert!(all.is_empty());
    }

    #[test]
    fn the_oldest_go_past_the_most_kept() {
        let mut all: Vec<Owed> = (0..KEEP as u64).map(|at| scrobble("t", at)).collect();
        push(&mut all, scrobble("t", KEEP as u64));
        assert_eq!(all.len(), KEEP);
        assert_eq!(all[0], scrobble("t", 1));
    }
}
