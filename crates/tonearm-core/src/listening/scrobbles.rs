//! Last.fm's side of the stats: scrobbles from before Tonearm kept plays, or
//! from other players. They stay on this device. New ones are read first,
//! then older ones back to the first, carrying on where it last stopped.

use super::{account, note, put_song, set_note, with, Connection, LASTFM};
use crate::innertube::model::Item;
use crate::lastfm_stats::{call, image, number};
use rusqlite::params;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Whose scrobbles are kept, and the span of time read whole so far.
const USER: &str = "lastfm-user";
const NEWEST: &str = "lastfm-newest";
const OLDEST: &str = "lastfm-oldest";
/// The most Last.fm gives at once.
const PAGE: &str = "200";
/// Between requests: Last.fm asks for no more than five a second.
const PAUSE: Duration = Duration::from_millis(400);
/// Shown again after this many pages, not after each.
const SHOW_EVERY: usize = 10;

struct Scrobble {
    at: u64,
    item: Item,
}

/// Whether a Last.fm account is linked.
pub(super) fn linked() -> bool {
    !crate::services::Settings::load().lastfm_user.is_empty()
}

/// Fetches the scrobbles not kept yet, telling `more` as they come. Blocks.
/// One at a time: a second asking meanwhile leaves it to the first.
pub(super) fn fetch(more: &impl Fn()) {
    static ONE: Mutex<()> = Mutex::new(());
    let Ok(_one) = ONE.try_lock() else { return };
    let user = crate::services::Settings::load().lastfm_user;
    let Some((newest, oldest, cleared)) = with(|db| {
        if note(db, USER)?.as_deref() != Some(&user) {
            db.execute("DELETE FROM plays WHERE log = ?1", [LASTFM])?;
            super::drop_unplayed(db)?;
            db.execute("DELETE FROM notes WHERE name IN (?1, ?2)", [NEWEST, OLDEST])?;
            set_note(db, USER, &user)?;
        }
        let time = |name: &str| -> rusqlite::Result<Option<u64>> { Ok(note(db, name)?.and_then(|v| v.parse().ok())) };
        Ok((time(NEWEST)?, time(OLDEST)?, time(account::CLEARED)?.unwrap_or(0)))
    }) else {
        return;
    };
    if user.is_empty() {
        return;
    }
    let http = crate::innertube::agent(Duration::from_secs(20));
    if let Err(e) = fetch_all(&http, &user, newest, oldest, cleared, more) {
        eprintln!("listening: scrobbles: {e}");
    }
}

fn fetch_all(http: &ureq::Agent, user: &str, newest: Option<u64>, oldest: Option<u64>, cleared: u64, more: &impl Fn()) -> Result<(), String> {
    let mut lengths = None;
    let mut pages = 0;
    let mut waiting = false;
    // From now down to what is kept already, then from there on down.
    let mut newer = newest.map(|newest| (super::now(), newest.max(cleared)));
    let mut older = Some((oldest.unwrap_or_else(super::now), cleared));
    if oldest == Some(0) {
        older = None;
    }
    while let Some((to, floor)) = newer.or(older) {
        let page = recent(http, user, to, floor)?;
        // Down to the last of the page; an empty one is the end.
        let reached = page.iter().map(|s| s.at).min();
        if !page.is_empty() && lengths.is_none() {
            lengths = Some(song_lengths(http, user).unwrap_or_default());
        }
        let top = page.iter().map(|s| s.at).max();
        with(|db| {
            keep(db, page, lengths.as_ref())?;
            if newer.is_some() {
                // Only once all the new ones are in is there no gap below.
                if reached.is_none() {
                    set_note(db, NEWEST, &super::now().to_string())?;
                }
            } else {
                set_note(db, OLDEST, &reached.unwrap_or(0).to_string())?;
                if let (None, None, Some(top)) = (newest, note(db, NEWEST)?, top) {
                    set_note(db, NEWEST, &top.to_string())?;
                }
            }
            Ok(())
        })
        .ok_or("couldn't be kept")?;
        waiting |= reached.is_some();
        match (newer.is_some(), reached) {
            (true, Some(at)) => newer = Some((at, floor)),
            (true, None) => newer = None,
            (false, Some(at)) => older = Some((at, floor)),
            (false, None) => older = None,
        }
        pages += 1;
        if waiting && pages % SHOW_EVERY == 1 {
            waiting = false;
            more();
        }
        std::thread::sleep(PAUSE);
    }
    if waiting {
        more();
    }
    Ok(())
}

/// A page of scrobbles from before `to` and after `floor`, the latest first.
fn recent(http: &ureq::Agent, user: &str, to: u64, floor: u64) -> Result<Vec<Scrobble>, String> {
    if to <= floor + 1 {
        return Ok(Vec::new());
    }
    let (from, to) = ((floor + 1).to_string(), to.to_string());
    let answer = call(http, "user.getRecentTracks", user, &[("limit", PAGE), ("from", &from), ("to", &to), ("extended", "0")])?;
    let list = &answer["recenttracks"]["track"];
    let rows = list.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(list));
    let bound: u64 = to.parse().unwrap_or(u64::MAX);
    // The song playing now comes too, without a time.
    Ok(rows.iter().filter_map(scrobble).filter(|s| s.at < bound).collect())
}

fn scrobble(row: &Value) -> Option<Scrobble> {
    let at = number(&row["date"]["uts"]);
    let name = |v: &Value| v["#text"].as_str().or(v["name"].as_str()).unwrap_or_default().to_string();
    let (title, artist, album) = (row["name"].as_str()?.to_string(), name(&row["artist"]), name(&row["album"]));
    (at > 0 && !title.is_empty() && !artist.is_empty()).then(|| Scrobble {
        at,
        item: Item {
            title,
            subtitle: artist.clone(),
            artists: vec![(artist, None)],
            album: (!album.is_empty()).then(|| (album, String::new())),
            thumb: image(&row["image"]),
            ..Item::default()
        },
    })
}

type Lengths = HashMap<String, u64>;

/// How long the songs scrobbled most are, by the name of their row: a
/// scrobble doesn't say.
fn song_lengths(http: &ureq::Agent, user: &str) -> Result<Lengths, String> {
    let answer = call(http, "user.getTopTracks", user, &[("limit", "1000"), ("period", "overall")])?;
    let rows = answer["toptracks"]["track"].as_array().cloned().unwrap_or_default();
    Ok(rows
        .iter()
        .filter_map(|row| {
            let item = Item { title: row["name"].as_str()?.into(), subtitle: row["artist"]["name"].as_str()?.into(), ..Item::default() };
            Some((super::song_id(&item), number(&row["duration"]))).filter(|(_, seconds)| *seconds > 0)
        })
        .collect())
}

fn keep(db: &Connection, page: Vec<Scrobble>, lengths: Option<&Lengths>) -> rusqlite::Result<()> {
    for Scrobble { at, mut item } in page {
        if let Some(seconds) = lengths.and_then(|l| l.get(&super::song_id(&item))) {
            item.duration = crate::words::clock(*seconds as i64 * 1000);
        }
        let song = put_song(db, &item)?;
        db.execute(
            "INSERT OR IGNORE INTO plays (id, at, song, heard, log, sent) VALUES (?1, ?2, ?3, NULL, ?4, 1)",
            params![format!("{LASTFM}:{at}:{song}"), at as i64, song, LASTFM],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scrobble_is_read_and_the_song_playing_now_is_not() {
        let row = json!({ "name": "Tibet", "artist": { "#text": "Wisp" }, "album": { "#text": "Pandora" }, "date": { "uts": "1700000000" } });
        let read = scrobble(&row).unwrap();
        assert_eq!((read.at, read.item.title.as_str(), read.item.subtitle.as_str()), (1_700_000_000, "Tibet", "Wisp"));
        assert_eq!(read.item.album.unwrap().0, "Pandora");
        assert!(scrobble(&json!({ "name": "Tibet", "artist": { "#text": "Wisp" }, "@attr": { "nowplaying": "true" } })).is_none());
    }
}
