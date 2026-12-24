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
/// The most Last.fm gives at once, whatever its docs say (200): a page takes
/// it a few seconds.
const PAGE: &str = "1000";
/// Pages asked for at once, well under the five requests a second it allows.
const AT_ONCE: u64 = 5;
/// At a page, as Last.fm now and then fails one.
const TRIES: usize = 3;
const PAUSE: Duration = Duration::from_secs(2);

/// How much of the history is in, in percent, while more than a page of it is
/// being fetched.
static GETTING: Mutex<Option<u64>> = Mutex::new(None);

pub(super) fn getting() -> Option<u64> {
    *GETTING.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_getting(percent: Option<u64>) -> Option<u64> {
    std::mem::replace(&mut *GETTING.lock().unwrap_or_else(|e| e.into_inner()), percent)
}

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
    let Some((newest, oldest, cleared, have)) = with(|db| {
        if note(db, USER)?.as_deref() != Some(&user) {
            db.execute("DELETE FROM plays WHERE log = ?1", [LASTFM])?;
            super::drop_unplayed(db)?;
            db.execute("DELETE FROM notes WHERE name IN (?1, ?2)", [NEWEST, OLDEST])?;
            set_note(db, USER, &user)?;
        }
        let time = |name: &str| -> rusqlite::Result<Option<u64>> { Ok(note(db, name)?.and_then(|v| v.parse().ok())) };
        let have = db.query_row("SELECT COUNT(*) FROM plays WHERE log = ?1", [LASTFM], |row| row.get::<_, i64>(0))?;
        Ok((time(NEWEST)?, time(OLDEST)?, time(account::CLEARED)?.unwrap_or(0), have.max(0) as u64))
    }) else {
        return;
    };
    if user.is_empty() {
        return;
    }
    let http = crate::innertube::agent(Duration::from_secs(30));
    let mut fetching = Fetching { http: &http, user: &user, have, lengths: None, more };
    if let Err(e) = fetching.all(newest, oldest, cleared) {
        eprintln!("listening: scrobbles: {e}");
    }
    if set_getting(None).is_some() {
        more();
    }
}

struct Fetching<'a, M: Fn()> {
    http: &'a ureq::Agent,
    user: &'a str,
    /// How many scrobbles are kept.
    have: u64,
    lengths: Option<Lengths>,
    more: &'a M,
}

impl<M: Fn()> Fetching<'_, M> {
    fn all(&mut self, newest: Option<u64>, oldest: Option<u64>, cleared: u64) -> Result<(), String> {
        let now = super::now();
        if let Some(newest) = newest {
            // Only once all the new ones are in is there no gap below.
            self.span(now, newest.max(cleared), |db, _, last| if last { set_note(db, NEWEST, &now.to_string()) } else { Ok(()) })?;
        }
        let from = newest.and(oldest);
        if from != Some(0) {
            self.span(from.unwrap_or(now), cleared, |db, reached, last| {
                if newest.is_none() {
                    set_note(db, NEWEST, &now.to_string())?;
                }
                set_note(db, OLDEST, &if last { 0 } else { reached }.to_string())
            })?;
        }
        Ok(())
    }

    /// Keeps the scrobbles from before `to` and after `floor`, the latest
    /// first. `mark` notes how far down it is, and whether that was the last.
    fn span(&mut self, to: u64, floor: u64, mark: impl Fn(&Connection, u64, bool) -> rusqlite::Result<()>) -> Result<(), String> {
        let first = recent(self.http, self.user, to, floor, 1)?;
        let (pages, whole) = (first.pages, self.have + first.total);
        let (mut got, mut next, mut reached) = (vec![first], 2, to);
        loop {
            let rows: Vec<Scrobble> = got.into_iter().flat_map(|page| page.rows).collect();
            let (some, last) = (rows.len() as u64, next > pages);
            if some > 0 && self.lengths.is_none() {
                self.lengths = Some(song_lengths(self.http, self.user).unwrap_or_default());
            }
            reached = rows.iter().map(|s| s.at).min().unwrap_or(reached);
            with(|db| {
                keep(db, rows, self.lengths.as_ref())?;
                mark(db, reached, last)
            })
            .ok_or("couldn't be kept")?;
            self.have += some;
            if !last {
                set_getting(Some((self.have * 100 / whole.max(1)).min(99)));
            }
            if some > 0 {
                (self.more)();
            }
            if last {
                return Ok(());
            }
            let some = next..=pages.min(next + AT_ONCE - 1);
            next += AT_ONCE;
            let (http, user) = (self.http, self.user);
            got = std::thread::scope(|scope| {
                let asked: Vec<_> = some.map(|page| scope.spawn(move || recent(http, user, to, floor, page))).collect();
                asked.into_iter().map(|page| page.join().unwrap_or_else(|_| Err("a page failed".into()))).collect::<Result<Vec<_>, _>>()
            })?;
        }
    }
}

struct Page {
    rows: Vec<Scrobble>,
    /// Of the whole span: how many pages it is, and scrobbles.
    pages: u64,
    total: u64,
}

/// A page of the scrobbles from before `to` and after `floor`, the latest
/// first.
fn recent(http: &ureq::Agent, user: &str, to: u64, floor: u64, page: u64) -> Result<Page, String> {
    if to <= floor + 1 {
        return Ok(Page { rows: Vec::new(), pages: 0, total: 0 });
    }
    let (from, until, page) = ((floor + 1).to_string(), to.to_string(), page.to_string());
    let ask = || call(http, "user.getRecentTracks", user, &[("limit", PAGE), ("page", &page), ("from", &from), ("to", &until), ("extended", "0")]);
    let mut answer = ask();
    for _ in 1..TRIES {
        if answer.is_ok() {
            break;
        }
        std::thread::sleep(PAUSE);
        answer = ask();
    }
    Ok(read_page(&answer?["recenttracks"], to))
}

fn read_page(answer: &Value, to: u64) -> Page {
    let list = &answer["track"];
    let rows = list.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(list));
    let about = &answer["@attr"];
    Page {
        // The song playing now comes too, without a time.
        rows: rows.iter().filter_map(scrobble).filter(|s| s.at < to).collect(),
        pages: number(&about["totalPages"]),
        total: number(&about["total"]),
    }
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
        let playing = json!({ "name": "Tibet", "artist": { "#text": "Wisp" }, "@attr": { "nowplaying": "true" } });
        assert!(scrobble(&playing).is_none());

        let page = read_page(&json!({ "track": [playing, row], "@attr": { "totalPages": "51", "total": "50426" } }), 1_800_000_000);
        assert_eq!((page.rows.len(), page.pages, page.total), (1, 51, 50_426));
        let one = read_page(&json!({ "track": row, "@attr": { "totalPages": "1", "total": "1" } }), 1_800_000_000);
        assert_eq!((one.rows.len(), one.pages), (1, 1));
        assert_eq!(read_page(&json!({ "track": [], "@attr": { "totalPages": "0", "total": "0" } }), 1_800_000_000).rows.len(), 0);
    }

    /// Times a whole history, of a public account and into the test profile's
    /// database: `PROBE_USER=name`, `PROBE_FLOOR=unix seconds`.
    #[test]
    #[ignore]
    fn probe_history_speed() {
        let http = crate::innertube::agent(Duration::from_secs(30));
        let user = std::env::var("PROBE_USER").unwrap();
        let floor = std::env::var("PROBE_FLOOR").unwrap().parse().unwrap();
        let began = std::time::Instant::now();
        let more = || println!("{:.1} s: {:?} %", began.elapsed().as_secs_f32(), getting());
        let mut fetching = Fetching { http: &http, user: &user, have: 0, lengths: None, more: &more };
        fetching.all(None, None, floor).unwrap();
        println!("{} scrobbles in {:.1} s", fetching.have, began.elapsed().as_secs_f32());
    }
}
