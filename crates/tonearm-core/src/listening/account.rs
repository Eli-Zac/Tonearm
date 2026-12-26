//! The account's side of the stats: plays from every device signed in to it.
//!
//! Each device keeps a log of its own on the server, a part for each week.
//! It sends a week whole when plays were added to it, a few times a day at
//! most, and fetches only the parts of other logs that changed: a play is
//! never a write of its own (server/src/listening.ts).

use super::{note, put_song, set_note, with, Connection, BEFORE, HERE, LASTFM};
use crate::account::{call, token};
use crate::innertube::model::Item;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// The history was cleared at this time, here or on the account: nothing
/// older comes back.
pub(super) const CLEARED: &str = "cleared";
/// Set when another device cleared it, until this one's taste has too.
pub(super) const CLEARED_ELSEWHERE: &str = "cleared-elsewhere";
/// Set until the account has been told of a clearing here.
pub(super) const TELL_CLEARED: &str = "tell-cleared";
/// This device's log on the server, how far the others' are read, and when
/// it last tried.
const LOG: &str = "log";
const SINCE: &str = "since";
const TRIED: &str = "synced";
const WEEK: u64 = 7 * 24 * 3600;
/// Between syncs nothing asked for, in seconds.
const EVERY: u64 = 2 * 3600;

/// Whether the last sync was a while ago.
pub(super) fn is_due() -> bool {
    let tried = with(|db| note(db, TRIED)).flatten().and_then(|at| at.parse::<u64>().ok()).unwrap_or(0);
    super::now().saturating_sub(tried) >= EVERY
}

/// `sync`, on a thread of its own, when it is due.
pub(super) fn sync_when_due() {
    if is_due() {
        std::thread::spawn(sync);
    }
}

/// Makes this device's plays and the account's the same. Whether any came
/// or went here. Blocks; nothing without an account.
pub(super) fn sync() -> bool {
    static ONE: Mutex<()> = Mutex::new(());
    let Some(token) = token() else { return false };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    with(|db| set_note(db, TRIED, &super::now().to_string()));
    let mut changed = false;
    if let Err(e) = tell_cleared(&token).and_then(|()| pull(&token, &mut changed)).and_then(|()| push(&token)) {
        eprintln!("listening: account: {e}");
    }
    changed
}

/// Leaving the account: its other devices' plays go, this one's stay and are
/// never sent to another account.
pub(crate) fn forget() {
    with(|db| {
        db.execute("DELETE FROM plays WHERE log NOT IN (?1, ?2, ?3)", [HERE, BEFORE, LASTFM])?;
        db.execute("UPDATE plays SET log = ?2 WHERE log = ?1 AND sent = 1", [HERE, BEFORE])?;
        super::drop_unplayed(db)?;
        db.execute("DELETE FROM notes WHERE name IN (?1, ?2, ?3, ?4)", [LOG, SINCE, TRIED, TELL_CLEARED])
    });
}

fn tell_cleared(token: &str) -> Result<(), String> {
    if with(|db| note(db, TELL_CLEARED)).flatten().is_none() {
        return Ok(());
    }
    call("DELETE", "/v1/listening", Some(token), None)?;
    with(|db| db.execute("DELETE FROM notes WHERE name = ?1", [TELL_CLEARED]));
    Ok(())
}

/// This device's log, named the first time.
fn log() -> Option<String> {
    with(|db| {
        if let Some(log) = note(db, LOG)? {
            return Ok(log);
        }
        let log: String = db.query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
        set_note(db, LOG, &log)?;
        Ok(log)
    })
}

fn pull(token: &str, changed: &mut bool) -> Result<(), String> {
    let log = log().ok_or("no database")?;
    let mut since: i64 = with(|db| note(db, SINCE)).flatten().and_then(|v| v.parse().ok()).unwrap_or(0);
    loop {
        let answer = call("GET", &format!("/v1/listening?since={since}&log={log}"), Some(token), None)?;
        let cleared = answer["cleared"].as_u64().unwrap_or(0) / 1000;
        let parts = answer["parts"].as_array().map(Vec::as_slice).unwrap_or_default();
        let reached = parts.iter().filter_map(|p| p["updated"].as_i64()).max().unwrap_or(since);
        *changed |= with(|db| {
            let known = note(db, CLEARED)?.and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let mut changes = 0;
            if cleared > known {
                changes += db.execute("DELETE FROM plays WHERE at <= ?1", [cleared as i64])?;
                super::drop_unplayed(db)?;
                set_note(db, CLEARED, &cleared.to_string())?;
                // Not a clearing from before this device joined the account.
                if since > 0 {
                    set_note(db, CLEARED_ELSEWHERE, &cleared.to_string())?;
                }
            }
            for part in parts {
                changes += part["log"].as_str().map_or(Ok(0), |log| take(db, log, &part["data"], cleared.max(known)))?;
            }
            set_note(db, SINCE, &reached.to_string())?;
            Ok(changes > 0)
        })
        .ok_or("couldn't be kept")?;
        if answer["more"].as_bool() != Some(true) || reached <= since {
            return Ok(());
        }
        since = reached;
    }
}

/// Keeps a part of another device's log. Plays of this device from before it
/// signed out come back too, and are here already.
fn take(db: &Connection, log: &str, data: &Value, cleared: u64) -> rusqlite::Result<usize> {
    if [HERE, BEFORE, LASTFM].contains(&log) {
        return Ok(0);
    }
    let songs = data["songs"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut names = HashMap::new();
    let mut taken = 0;
    for play in data["plays"].as_array().into_iter().flatten() {
        let (Some(id), Some(at), Some(heard), Some(n)) = (play[0].as_str(), play[1].as_u64(), play[2].as_f64(), play[3].as_u64()) else {
            continue;
        };
        let Some(song) = songs.get(n as usize).filter(|_| at > cleared) else { continue };
        let song = match names.get(&n) {
            Some(name) => String::clone(name),
            None => {
                let name = put_song(db, &Item::from_json(song))?;
                names.insert(n, name.clone());
                name
            }
        };
        taken += db.execute(
            "INSERT INTO plays (id, at, song, heard, log, sent) VALUES (?1, ?2, ?3, ?4, ?5, 1)
             ON CONFLICT (id) DO UPDATE SET heard = excluded.heard WHERE log = excluded.log AND heard IS NOT excluded.heard",
            params![id, at as i64, song, heard, log],
        )?;
    }
    Ok(taken)
}

/// Sends the weeks with plays the account hasn't got.
fn push(token: &str) -> Result<(), String> {
    let log = log().ok_or("no database")?;
    let weeks: Vec<i64> = with(|db| {
        db.prepare("SELECT DISTINCT at / ?1 FROM plays WHERE log = ?2 AND sent = 0")?
            .query_map(params![WEEK as i64, HERE], |row| row.get(0))?
            .collect()
    })
    .unwrap_or_default();
    for week in weeks {
        let Some(plays) = with(|db| week_of(db, week)) else { continue };
        call("PUT", &format!("/v1/listening/{log}/{week}"), Some(token), Some(part(&plays)))?;
        with(|db| {
            for play in &plays {
                // Unless more of it was heard meanwhile.
                db.execute("UPDATE plays SET sent = 1 WHERE id = ?1 AND heard = ?2", params![play.id, play.heard])?;
            }
            Ok(())
        });
    }
    Ok(())
}

struct Sent {
    id: String,
    at: i64,
    heard: f64,
    song: String,
    item: String,
}

fn week_of(db: &Connection, week: i64) -> rusqlite::Result<Vec<Sent>> {
    db.prepare("SELECT p.id, p.at, p.heard, p.song, s.item FROM plays p JOIN songs s ON s.id = p.song WHERE p.log = ?1 AND p.at >= ?2 AND p.at < ?3 ORDER BY p.at")?
        .query_map(params![HERE, week * WEEK as i64, (week + 1) * WEEK as i64], |row| {
            Ok(Sent { id: row.get(0)?, at: row.get(1)?, heard: row.get(2)?, song: row.get(3)?, item: row.get(4)? })
        })?
        .collect()
}

/// A week as it is sent: each song once, and each play by its song's place.
fn part(plays: &[Sent]) -> Value {
    let mut places: HashMap<&str, usize> = HashMap::new();
    let mut songs = Vec::new();
    let rows: Vec<Value> = plays
        .iter()
        .map(|play| {
            let place = *places.entry(&play.song).or_insert_with(|| {
                songs.push(slim(&play.item));
                songs.len() - 1
            });
            json!([play.id, play.at, (play.heard * 10.0).round() / 10.0, place])
        })
        .collect();
    json!({ "songs": songs, "plays": rows })
}

/// A song without the fields it has nothing in.
pub(crate) fn slim(item: &str) -> Value {
    let mut item: Value = serde_json::from_str(item).unwrap_or_default();
    if let Some(fields) = item.as_object_mut() {
        fields.retain(|_, v| !v.is_null() && v.as_str() != Some("") && *v != json!(false) && *v != json!([]));
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(super::super::SCHEMA).unwrap();
        db
    }

    #[test]
    fn a_week_sent_is_the_week_another_device_keeps() {
        let here = fresh();
        let item = Item { title: "Tibet".into(), subtitle: "Wisp".into(), video_id: Some("v".into()), duration: "3:00".into(), ..Item::default() };
        let song = put_song(&here, &item).unwrap();
        for (id, at) in [("n1", 10), ("n2", 20), ("next week", WEEK as i64 + 5)] {
            here.execute("INSERT INTO plays (id, at, song, heard, log) VALUES (?1, ?2, ?3, 90.04, '')", params![id, at, song]).unwrap();
        }
        let sent = part(&week_of(&here, 0).unwrap());
        assert_eq!(sent["songs"].as_array().unwrap().len(), 1);
        assert_eq!(sent["plays"], json!([["n1", 10, 90.0, 0], ["n2", 20, 90.0, 0]]));

        let there = fresh();
        assert_eq!(take(&there, "abc", &sent, 0).unwrap(), 2);
        // Again, nothing new; and nothing from before a clearing.
        assert_eq!(take(&there, "abc", &sent, 0).unwrap(), 0);
        let cleared = fresh();
        assert_eq!(take(&cleared, "abc", &sent, 15).unwrap(), 1);
        // Its own from before it signed out are here already.
        assert_eq!(take(&here, "abc", &sent, 0).unwrap(), 0);
        let title: String = there.query_row("SELECT item FROM songs", [], |r| r.get(0)).unwrap();
        assert_eq!(Item::from_json(&serde_json::from_str(&title).unwrap()).title, "Tibet");
    }
}
