//! Your listening stats: every play that counted, with how much of it was
//! heard, and what they add up to over a week, a month, a year or all time.
//!
//! Plays are kept in `listening.db` on this device. Signed in to a Tonearm
//! account they are also the account's, so every device shows the same
//! (`listening/account.rs`), and with Last.fm linked its scrobbles fill in
//! what was played before or elsewhere (`listening/scrobbles.rs`).
//!
//! It is a database of its own, not a table of `library.db`: adding up years
//! of plays must never make the window wait for that one.

mod account;
mod scrobbles;
mod shown;

pub(crate) use account::{forget, slim};
pub use shown::{found, show, Row, Shown, ShownBar, Tile};

use crate::history::fold;
use crate::innertube::model::{Item, Kind};
use crate::innertube::Client;
use crate::lastfm_stats::Period;
use crate::listen::{lead_artist, Play};
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Rows in each top list.
const ROWS: usize = 10;
/// A scrobble this close to a play kept here, in seconds, is that play.
const SAME_PLAY: u64 = 30;
/// How long a song is taken to be when nothing says, in seconds.
const USUAL_LENGTH: f64 = 210.0;

/// Whose a play is, in the `log` column: this device's, ...
const HERE: &str = "";
/// ... this device's under an account it has since left, ...
const BEFORE: &str = "before";
/// ... or one only Last.fm knows of. Any other is another device's.
const LASTFM: &str = "lastfm";

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS songs (id TEXT PRIMARY KEY, item TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS plays (
        id TEXT PRIMARY KEY,
        at INTEGER NOT NULL,
        song TEXT NOT NULL,
        heard REAL,
        log TEXT NOT NULL,
        sent INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS plays_by_time ON plays (at);
    CREATE TABLE IF NOT EXISTS pictures (artist TEXT PRIMARY KEY, url TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS notes (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;";

/// What both apps ask before [`clear`].
pub const CLEAR_TITLE: &str = "Clear listening history?";

pub fn clear_about() -> String {
    let everywhere = if crate::account::current().is_some() { ", on every device signed in to your Tonearm account" } else { "" };
    format!("What you played, your listening stats and your recent searches are erased{everywhere}. This can't be undone.")
}

fn db() -> MutexGuard<'static, Option<Connection>> {
    static DB: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();
    DB.get_or_init(|| Mutex::new(open().map_err(|e| eprintln!("listening: {e}")).ok())).lock().unwrap_or_else(|e| e.into_inner())
}

fn open() -> Result<Connection, String> {
    let db = crate::store::database("listening.db")?;
    db.pragma_update(None, "journal_mode", "WAL").map_err(|e| e.to_string())?;
    db.pragma_update(None, "synchronous", "NORMAL").map_err(|e| e.to_string())?;
    db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    Ok(db)
}

/// Runs `work` on the database in one transaction. None when there is none
/// or it failed, which is logged.
fn with<T>(work: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
    let mut guard = db();
    let transaction = guard.as_mut()?.transaction().ok()?;
    let done = work(&transaction).and_then(|out| transaction.commit().map(|()| out));
    done.map_err(|e| eprintln!("listening: {e}")).ok()
}

fn note(db: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT value FROM notes WHERE name = ?1", [name], |row| row.get(0)).optional()
}

fn set_note(db: &Connection, name: &str, value: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO notes (name, value) VALUES (?1, ?2)", [name, value]).map(|_| ())
}

fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

/// The name a song's row goes by.
fn song_id(item: &Item) -> String {
    match &item.video_id {
        Some(id) => id.clone(),
        None => format!("{}\n{}", fold(&item.title), fold(&artist(item))),
    }
}

fn artist(item: &Item) -> String {
    lead_artist(&item.artists, &crate::history::artist_of(item))
}

fn put_song(db: &Connection, item: &Item) -> rusqlite::Result<String> {
    let id = song_id(item);
    db.execute("INSERT OR REPLACE INTO songs (id, item) VALUES (?1, ?2)", params![id, item.to_json().to_string()])?;
    Ok(id)
}

fn seconds_heard(play: &Play) -> f64 {
    play.heard.iter().map(|(from, to)| f64::from(to - from)).sum()
}

/// A play of `item` that counted. Writes to disk, so not on the window's
/// thread; nor is `heard`.
pub fn counted(play: &Play, item: &Item) {
    with(|db| {
        let song = put_song(db, item)?;
        db.execute(
            "INSERT OR REPLACE INTO plays (id, at, song, heard, log) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![play.nonce, play.at as i64, song, seconds_heard(play), HERE],
        )
    });
}

/// More was heard of a play that counted. Now and then the account is told
/// of the plays since, too.
pub fn heard(play: &Play) {
    with(|db| {
        db.execute("UPDATE plays SET heard = ?2, sent = 0 WHERE id = ?1 AND log = ?3", params![play.nonce, seconds_heard(play), HERE])
    });
    account::sync_when_due();
}

/// Forgets every play, on the account too. Plays Last.fm has from before now
/// stay out.
pub fn clear() {
    with(|db| {
        db.execute_batch("DELETE FROM plays; DELETE FROM songs; DELETE FROM pictures;")?;
        set_note(db, account::CLEARED, &now().to_string())?;
        if crate::account::token().is_some() {
            set_note(db, account::TELL_CLEARED, "1")?;
        }
        Ok(())
    });
    std::thread::spawn(account::sync);
}

/// Brings in what other devices and Last.fm have, telling `more` each time
/// there is more to show. Blocks: a minute or so the first time, for a
/// long Last.fm history.
pub fn catch_up(more: impl Fn()) {
    if account::sync() {
        more();
    }
    scrobbles::fetch(&more);
}

/// What other devices played that this one's taste hasn't taken in, oldest
/// first, and when the history was cleared on one of them, if it was since.
/// Each comes once. Blocks, on the network now and then.
pub(crate) fn news() -> (Option<u64>, Vec<(Item, u64)>) {
    if account::is_due() {
        account::sync();
    }
    with(news_in).unwrap_or_default()
}

fn news_in(db: &Connection) -> rusqlite::Result<(Option<u64>, Vec<(Item, u64)>)> {
    /// Older plays hardly count towards what you like now.
    const DAYS: u64 = 90;
    let cleared = note(db, account::CLEARED_ELSEWHERE)?.and_then(|at| at.parse().ok());
    db.execute("DELETE FROM notes WHERE name = ?1", [account::CLEARED_ELSEWHERE])?;
    let logs: Vec<(String, i64)> = db
        .prepare("SELECT log, MAX(at) FROM plays WHERE log NOT IN (?1, ?2, ?3) GROUP BY log")?
        .query_map([HERE, BEFORE, LASTFM], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut plays: Vec<(Item, u64)> = Vec::new();
    for (log, last) in logs {
        let taken = format!("taste/{log}");
        let from = note(db, &taken)?.and_then(|at| at.parse().ok()).unwrap_or(now().saturating_sub(DAYS * 24 * 3600) as i64);
        if last <= from {
            continue;
        }
        let mut rows = db.prepare("SELECT s.item, p.at FROM plays p JOIN songs s ON s.id = p.song WHERE p.log = ?1 AND p.at > ?2")?;
        let found = rows.query_map(params![log, from], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        for row in found {
            let (item, at) = row?;
            if let Ok(item) = serde_json::from_str(&item) {
                plays.push((Item::from_json(&item), at.max(0) as u64));
            }
        }
        set_note(db, &taken, &last.to_string())?;
    }
    plays.sort_by_key(|(_, at)| *at);
    Ok((cleared, plays))
}

/// One bar of the chart: a day, a month or a year.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// Under the bar: "Mon", "14", "Jan". Empty where there is no room.
    pub label: String,
    /// Pointed at: "Monday 14 December".
    pub name: String,
    pub minutes: u64,
}

/// A row of a top list.
#[derive(Clone, Debug)]
pub struct Top {
    /// The song; for an artist or an album, its page where it is known.
    pub item: Item,
    pub plays: u64,
    pub minutes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub minutes: u64,
    /// How many days those are over: the period's, or since the first play.
    pub days: u64,
    pub plays: u64,
    /// How many different ones.
    pub songs: u64,
    pub artists: u64,
    pub bars: Vec<Bar>,
    pub top_songs: Vec<Top>,
    pub top_artists: Vec<Top>,
    pub top_albums: Vec<Top>,
    /// When the first play known of was, whatever the period, unix seconds.
    pub since: Option<u64>,
}

/// A play as it is added up.
struct Heard {
    at: u64,
    song: String,
    /// None when only Last.fm knows of it.
    seconds: Option<f64>,
}

/// The name a song's plays add up under, whatever its edition.
pub fn song_name(item: &Item) -> String {
    let by = artist(item);
    format!("{}\n{}", crate::song_version::edition_free(&item.title, &by), fold(&by))
}

/// How many times each song was ever played, by `song_name`: on every
/// device, and as Last.fm has it.
pub fn times_played() -> HashMap<String, u64> {
    let Some((plays, songs)) = with(|db| Ok((all_plays(db)?, all_songs(db)?))) else { return HashMap::new() };
    let names: HashMap<&str, String> = songs.iter().map(|(id, item)| (id.as_str(), song_name(item))).collect();
    let mut times = HashMap::new();
    for name in distinct(plays).iter().filter_map(|play| names.get(play.song.as_str())) {
        *times.entry(name.clone()).or_default() += 1;
    }
    times
}

/// Every song played that YouTube Music has, with how many times, the most
/// played first. Reads a database, so not on the window's thread.
pub fn most_played() -> Vec<(Item, u64)> {
    let Some((plays, songs)) = with(|db| Ok((all_plays(db)?, all_songs(db)?))) else { return Vec::new() };
    let mut times: HashMap<String, (&Item, u64)> = HashMap::new();
    for item in distinct(plays).iter().filter_map(|play| songs.get(&play.song)) {
        let (shown, plays) = times.entry(song_name(item)).or_insert((item, 0));
        *plays += 1;
        // Last.fm knows a song only by its name.
        if item.video_id.is_some() {
            *shown = item;
        }
    }
    let mut times: Vec<(Item, u64)> = times.into_values().filter(|(item, _)| item.video_id.is_some()).map(|(item, plays)| (item.clone(), plays)).collect();
    times.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.title.cmp(&b.0.title)));
    times
}

/// Oldest first.
fn all_plays(db: &Connection) -> rusqlite::Result<Vec<Heard>> {
    let mut rows = db.prepare("SELECT at, song, CASE log WHEN ?1 THEN NULL ELSE heard END FROM plays ORDER BY at")?;
    let plays = rows.query_map([LASTFM], |row| Ok(Heard { at: row.get::<_, i64>(0)?.max(0) as u64, song: row.get(1)?, seconds: row.get(2)? }))?;
    plays.collect()
}

fn all_songs(db: &Connection) -> rusqlite::Result<HashMap<String, Item>> {
    let mut rows = db.prepare("SELECT id, item FROM songs")?;
    let songs = rows.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(songs.into_iter().filter_map(|(id, item)| Some((id, Item::from_json(&serde_json::from_str(&item).ok()?)))).collect())
}

/// What was played over `period`. Reads a database, so not on the window's
/// thread.
pub fn stats(period: Period) -> Stats {
    let today = Local::now().date_naive();
    let Some((plays, songs, pictures)) = with(|db| {
        let (plays, songs) = (all_plays(db)?, all_songs(db)?);
        let mut rows = db.prepare("SELECT artist, url FROM pictures")?;
        let pictures = rows
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok((plays, songs, pictures))
    }) else {
        return Stats::default();
    };
    let mut stats = add_up(distinct(plays), &songs, period, today);
    for top in &mut stats.top_artists {
        top.item.thumb = pictures.get(&fold(&top.item.title)).cloned().unwrap_or_default();
    }
    stats
}

/// The plays, oldest first, without the scrobbles that are a play kept here.
fn distinct(plays: Vec<Heard>) -> Vec<Heard> {
    let ours: Vec<u64> = plays.iter().filter(|p| p.seconds.is_some()).map(|p| p.at).collect();
    plays
        .into_iter()
        .filter(|play| {
            let next = ours.partition_point(|at| *at + SAME_PLAY < play.at);
            play.seconds.is_some() || ours.get(next).is_none_or(|at| *at > play.at + SAME_PLAY)
        })
        .collect()
}

fn day_of(at: u64) -> NaiveDate {
    DateTime::from_timestamp(at as i64, 0).unwrap_or_default().with_timezone(&Local).date_naive()
}

/// When a day starts here, in unix seconds.
fn start_of(day: NaiveDate) -> u64 {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    // Clocks that go forward at midnight have none: an hour on, they do.
    let at = Local.from_local_datetime(&midnight).earliest().or_else(|| Local.from_local_datetime(&(midnight + chrono::Duration::hours(1))).earliest());
    at.map_or(0, |at| at.timestamp().max(0) as u64)
}

/// How wide a bar is.
#[derive(Clone, Copy, PartialEq)]
enum Span {
    Day,
    Month,
    Year,
}

impl Span {
    fn start(self, day: NaiveDate) -> NaiveDate {
        match self {
            Span::Day => day,
            Span::Month => day.with_day(1).unwrap_or(day),
            Span::Year => day.with_ordinal(1).unwrap_or(day),
        }
    }

    fn next(self, day: NaiveDate) -> NaiveDate {
        match self {
            Span::Day => day + Days::new(1),
            Span::Month => day + Months::new(1),
            Span::Year => day + Months::new(12),
        }
    }
}

/// The first day of the chart, and how wide its bars are.
fn chart(period: Period, first: NaiveDate, today: NaiveDate) -> (NaiveDate, Span) {
    match period {
        Period::Week => (today - Days::new(6), Span::Day),
        Period::Month => (today - Days::new(29), Span::Day),
        Period::Year => (Span::Month.start(today) - Months::new(11), Span::Month),
        Period::AllTime => {
            let year_ago = Span::Month.start(today) - Months::new(11);
            let span = if first < year_ago - Months::new(12) { Span::Year } else { Span::Month };
            // A year of bars at least, so a new listener's isn't one wide one.
            (if span == Span::Month { Span::Month.start(first).min(year_ago) } else { Span::Year.start(first) }, span)
        }
    }
}

fn bars(from: NaiveDate, span: Span, today: NaiveDate) -> Vec<(NaiveDate, Bar)> {
    let days = (today - from).num_days();
    let mut bars = Vec::new();
    let mut day = from;
    while day <= today {
        let label = match span {
            Span::Day if days < 7 => day.format("%a").to_string(),
            // A month of days: one named each week, today's the last.
            Span::Day if (today - day).num_days() % 7 == 0 => day.format("%-d %b").to_string(),
            Span::Day => String::new(),
            Span::Month => day.format("%b").to_string(),
            Span::Year => day.format("%Y").to_string(),
        };
        let name = match span {
            Span::Day => day.format("%A %-d %B").to_string(),
            Span::Month => day.format("%B %Y").to_string(),
            Span::Year => label.clone(),
        };
        bars.push((day, Bar { label, name, minutes: 0 }));
        day = span.next(day);
    }
    bars
}

#[derive(Default)]
struct Sum {
    plays: u64,
    seconds: f64,
}

impl Sum {
    fn add(&mut self, seconds: f64) {
        self.plays += 1;
        self.seconds += seconds;
    }
}

fn minutes(seconds: f64) -> u64 {
    (seconds / 60.0).round() as u64
}

/// The most played of `sums` first, each with the item to show for it.
fn top(sums: HashMap<String, Sum>, mut item: impl FnMut(&str) -> Option<Item>) -> Vec<Top> {
    let mut sums: Vec<(String, Sum)> = sums.into_iter().collect();
    sums.sort_by(|a, b| b.1.plays.cmp(&a.1.plays).then(b.1.seconds.total_cmp(&a.1.seconds)).then_with(|| a.0.cmp(&b.0)));
    sums.into_iter()
        .filter_map(|(key, sum)| Some(Top { item: item(&key)?, plays: sum.plays, minutes: minutes(sum.seconds) }))
        .take(ROWS)
        .collect()
}

/// What a song's row stands for: the song whatever its edition, its artist
/// and its album.
struct Names {
    song: String,
    artist: String,
    album: Option<String>,
}

fn add_up(plays: Vec<Heard>, songs: &HashMap<String, Item>, period: Period, today: NaiveDate) -> Stats {
    let Some(since) = plays.first().map(|p| p.at) else {
        let (from, span) = chart(period, today, today);
        return Stats { bars: bars(from, span, today).into_iter().map(|(_, bar)| bar).collect(), ..Stats::default() };
    };
    let (from, span) = chart(period, day_of(since), today);
    let start = start_of(from);

    let names: HashMap<&str, Names> = songs
        .iter()
        .map(|(id, item)| {
            let by = artist(item);
            let album = item.album.as_ref().map(|(name, _)| name).filter(|name| !name.is_empty());
            let artist = fold(&by);
            let names = Names { song: song_name(item), album: album.map(|name| format!("{}\n{artist}", fold(name))), artist };
            (id.as_str(), names)
        })
        .collect();
    // One known to play and with a page of its own stands for the others.
    let mut shown: HashMap<&str, &Item> = HashMap::new();
    let mut lengths: HashMap<&str, f64> = HashMap::new();
    let worth = |item: &Item| (item.video_id.is_some(), !crate::innertube::is_video(item), item.album.as_ref().is_some_and(|(_, id)| !id.is_empty()));
    for (id, item) in songs {
        let name = names[id.as_str()].song.as_str();
        shown.entry(name).and_modify(|kept| if worth(item) > worth(kept) { *kept = item }).or_insert(item);
        let length = f64::from(item.duration_secs());
        if length > 0.0 {
            lengths.entry(name).or_insert(length);
        }
    }

    let mut chart = bars(from, span, today);
    let mut in_bars = vec![0.0; chart.len()];
    let mut total = Sum::default();
    let (mut by_song, mut by_artist, mut by_album) = (HashMap::new(), HashMap::new(), HashMap::new());
    for play in plays.iter().filter(|p| p.at >= start) {
        let Some(names) = names.get(play.song.as_str()) else { continue };
        let seconds = play.seconds.unwrap_or_else(|| lengths.get(names.song.as_str()).copied().unwrap_or(USUAL_LENGTH));
        total.add(seconds);
        by_song.entry(names.song.clone()).or_insert_with(Sum::default).add(seconds);
        by_artist.entry(names.artist.clone()).or_insert_with(Sum::default).add(seconds);
        if let Some(album) = &names.album {
            by_album.entry(album.clone()).or_insert_with(Sum::default).add(seconds);
        }
        let day = day_of(play.at);
        if let Some(bar) = chart.partition_point(|(start, _)| *start <= day).checked_sub(1) {
            in_bars[bar] += seconds;
        }
    }
    for ((_, bar), seconds) in chart.iter_mut().zip(in_bars) {
        bar.minutes = minutes(seconds);
    }

    // An artist and an album are shown as their songs name them, best one first.
    let mut artists: HashMap<&str, Item> = HashMap::new();
    let mut albums: HashMap<&str, Item> = HashMap::new();
    let mut ids: Vec<&String> = songs.keys().collect();
    ids.sort_by(|a, b| worth(&songs[*b]).cmp(&worth(&songs[*a])).then_with(|| a.cmp(b)));
    for id in ids {
        let (item, names) = (&songs[id], &names[id.as_str()]);
        let page = item.artists.first().and_then(|(_, id)| id.clone());
        let kept = artists.entry(&names.artist).or_insert_with(|| Item { kind: Kind::Artist, title: artist(item), ..Item::default() });
        if kept.browse_id.is_none() {
            kept.browse_id = page;
        }
        if let (Some(key), Some((name, page))) = (&names.album, &item.album) {
            let kept = albums.entry(key).or_insert_with(|| Item { kind: Kind::Album, title: name.clone(), subtitle: artist(item), thumb: item.thumb.clone(), ..Item::default() });
            if kept.browse_id.is_none() && !page.is_empty() {
                kept.browse_id = Some(page.clone());
            }
        }
    }
    Stats {
        minutes: minutes(total.seconds),
        days: (today - from.max(day_of(since))).num_days().max(0) as u64 + 1,
        plays: total.plays,
        songs: by_song.len() as u64,
        artists: by_artist.len() as u64,
        bars: chart.into_iter().map(|(_, bar)| bar).collect(),
        top_songs: top(by_song, |key| shown.get(key).map(|item| (*item).clone())),
        top_artists: top(by_artist, |key| artists.get(key).cloned()),
        top_albums: top(by_album, |key| albums.get(key).cloned()),
        since: Some(since),
    }
}

/// Drops songs no play is of any more.
fn drop_unplayed(db: &Connection) -> rusqlite::Result<()> {
    let played: HashSet<String> = db.prepare("SELECT DISTINCT song FROM plays")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    let kept: Vec<String> = db.prepare("SELECT id FROM songs")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    for id in kept.iter().filter(|id| !played.contains(*id)) {
        db.execute("DELETE FROM songs WHERE id = ?1", [id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: Option<&str>, title: &str, artist: &str, length: &str) -> (String, Item) {
        let item = Item {
            title: title.into(),
            subtitle: artist.into(),
            artists: vec![(artist.into(), Some(format!("UC{artist}")))],
            album: Some(("Pandora".into(), "MPRE1".into())),
            duration: length.into(),
            video_id: id.map(str::to_string),
            ..Item::default()
        };
        (song_id(&item), item)
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn plays_add_up_over_a_period() {
        let today = day(2026, 12, 23);
        let songs: HashMap<String, Item> = [
            song(Some("a"), "Tibet", "Wisp", "3:00"),
            // The same song as Last.fm has it.
            song(None, "Tibet (Remastered)", "Wisp", ""),
            song(Some("b"), "Other", "Clairo", "4:00"),
        ]
        .into();
        let noon = |d: NaiveDate| start_of(d) + 12 * 3600;
        let play = |d: NaiveDate, song: &str, seconds: Option<f64>| Heard { at: noon(d), song: song.into(), seconds };
        let old = "tibet (remastered)\nwisp";
        let plays = || {
            vec![
                play(day(2025, 2, 1), "b", Some(240.0)),
                play(day(2026, 12, 1), old, None),
                play(day(2026, 12, 20), "b", Some(60.0)),
                play(today, "a", Some(120.0)),
            ]
        };
        let week = add_up(plays(), &songs, Period::Week, today);
        assert_eq!((week.minutes, week.plays, week.songs, week.artists), (3, 2, 2, 2));
        assert_eq!(week.bars.iter().map(|b| b.minutes).collect::<Vec<_>>(), [0, 0, 0, 1, 0, 0, 2]);
        assert_eq!(week.bars[6].name, "Wednesday 23 December");
        assert_eq!(week.since, Some(noon(day(2025, 2, 1))));

        // A scrobble counts for the length the song is known to have.
        let month = add_up(plays(), &songs, Period::Month, today);
        assert_eq!((month.plays, month.songs, month.minutes), (3, 2, 6));
        assert_eq!(month.bars.len(), 30);
        assert_eq!(month.top_songs[0].item.video_id.as_deref(), Some("a"));
        assert_eq!(month.top_songs[0].plays, 2);
        assert_eq!(month.top_artists[0].item.browse_id.as_deref(), Some("UCWisp"));
        assert_eq!(month.top_albums[0].item.title, "Pandora");

        let year = add_up(plays(), &songs, Period::Year, today);
        assert_eq!((year.bars.len(), year.bars[0].name.as_str(), year.plays), (12, "January 2026", 3));
        let all = add_up(plays(), &songs, Period::AllTime, today);
        assert_eq!((all.bars.len(), all.bars[0].label.as_str(), all.plays), (23, "Feb", 4));
    }

    #[test]
    fn each_play_elsewhere_is_news_once() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let (_, item) = song(Some("a"), "Tibet", "Wisp", "3:00");
        let id = put_song(&db, &item).unwrap();
        let today = now() as i64;
        let played = |play: &str, at: i64, log: &str| {
            db.execute("INSERT INTO plays (id, at, song, heard, log) VALUES (?1, ?2, ?3, 60, ?4)", params![play, at, id, log]).unwrap();
        };
        played("here", today - 5, HERE);
        played("last.fm", today - 5, LASTFM);
        played("phone", today - 100, "phone");
        played("pc", today - 200, "pc");
        played("last year", today - 365 * 86_400, "pc");
        let at = |(_, plays): (Option<u64>, Vec<(Item, u64)>)| plays.iter().map(|(_, at)| *at as i64).collect::<Vec<_>>();
        assert_eq!(at(news_in(&db).unwrap()), [today - 200, today - 100]);
        assert!(at(news_in(&db).unwrap()).is_empty());
        played("phone again", today - 10, "phone");
        assert_eq!(at(news_in(&db).unwrap()), [today - 10]);
        set_note(&db, account::CLEARED_ELSEWHERE, "7").unwrap();
        assert_eq!(news_in(&db).unwrap().0, Some(7));
        assert_eq!(news_in(&db).unwrap().0, None);
    }

    #[test]
    fn a_scrobble_of_a_play_kept_here_counts_once() {
        let play = |at: u64, seconds: Option<f64>| Heard { at, song: String::new(), seconds };
        let left = distinct(vec![play(100, None), play(995, None), play(1000, Some(60.0)), play(1040, None)]);
        assert_eq!(left.iter().map(|p| p.at).collect::<Vec<_>>(), [100, 1000, 1040]);
    }

    #[test]
    fn a_long_history_is_charted_by_year() {
        let today = day(2026, 12, 23);
        assert!(chart(Period::AllTime, day(2021, 5, 4), today) == (day(2021, 1, 1), Span::Year));
        assert!(chart(Period::AllTime, today, today) == (day(2026, 1, 1), Span::Month));
    }
}
