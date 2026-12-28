//! The library database: what Tonearm works out about songs, and later the
//! mixes you make between them.
//!
//! It is one SQLite file, `library.db`, in the local data folder. It is not
//! a cache. Trimming or clearing the song cache never touches it, so a
//! song's analysis, and anything you tune by hand, outlives the audio.
//!
//! Two kinds of data live here and are kept apart. What the analyzer works
//! out can always be worked out again, so a newer analyzer replaces it.
//! What you make by hand cannot, so nothing removes it on its own.

use crate::analysis::{Analysis, ANALYZER_VERSION};
use crate::transition::Settings;
use std::collections::{HashMap, HashSet};
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::{Mutex, OnceLock};

/// Schema changes, in order. Each runs once, and `user_version` counts how
/// many have. Only ever add to the end.
const MIGRATIONS: &[&str] = &[
    // 1: what the analyzer works out about a song.
    "CREATE TABLE analysis (
        video_id TEXT PRIMARY KEY,
        analyzer_version INTEGER NOT NULL,
        length REAL NOT NULL,
        bpm REAL NOT NULL,
        bpm_confidence REAL NOT NULL,
        grid_start REAL NOT NULL,
        beats BLOB NOT NULL,
        key INTEGER,
        key_confidence REAL NOT NULL,
        waveform BLOB NOT NULL,
        analyzed_at INTEGER NOT NULL
    );",
    // 2: what you choose by hand. Nothing removes these on its own.
    "CREATE TABLE transitions (
        from_id TEXT NOT NULL,
        to_id TEXT NOT NULL,
        settings TEXT NOT NULL,
        edited_at INTEGER NOT NULL,
        PRIMARY KEY (from_id, to_id)
    );
    CREATE TABLE playlist_mix (
        playlist_id TEXT PRIMARY KEY,
        edited_at INTEGER NOT NULL
    );",
];

/// Every mix saved by hand, kept when the pair goes back to Auto or is saved
/// again: what Auto's timing is measured against (`mix_judgements`). Made
/// outside `MIGRATIONS`, as a version step would make older builds refuse
/// the whole library; they ignore a table they don't know.
const JUDGEMENTS: &str = "CREATE TABLE mix_judgements (
        from_id TEXT NOT NULL,
        to_id TEXT NOT NULL,
        settings TEXT NOT NULL,
        saved_at INTEGER NOT NULL
    );
    INSERT INTO mix_judgements SELECT from_id, to_id, settings, edited_at FROM transitions;";

/// One reader or writer at a time, the window included: a slow query here
/// freezes it, so a long wait says who waited and who held it.
#[track_caller]
fn db() -> std::sync::MutexGuard<'static, Option<Connection>> {
    static HELD_BY: Mutex<Option<&'static std::panic::Location<'static>>> = Mutex::new(None);
    static DB: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();
    let lock = DB.get_or_init(|| {
        Mutex::new(open().map_err(|e| eprintln!("library: {e}")).ok())
    });
    let caller = std::panic::Location::caller();
    let holder = || HELD_BY.lock().unwrap_or_else(|e| e.into_inner());
    let (before, asked) = (*holder(), std::time::Instant::now());
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let waited = asked.elapsed();
    if waited > std::time::Duration::from_millis(100) {
        let line = |at: Option<&std::panic::Location>| at.map_or(0, |at| at.line());
        eprintln!("library: line {} waited {waited:?} for line {}", caller.line(), line(before));
    }
    *holder() = Some(caller);
    guard
}

fn open() -> Result<Connection, String> {
    let mut db = crate::store::database("library.db")?;
    migrate(&mut db)?;
    Ok(db)
}

/// Brings the schema up to date. Each step commits on its own, so a crash
/// midway leaves a database the next start carries on from.
fn migrate(db: &mut Connection) -> Result<(), String> {
    let e = |e: rusqlite::Error| e.to_string();
    // WAL keeps a write from blocking reads, and survives a crash.
    db.pragma_update(None, "journal_mode", "WAL").map_err(e)?;
    db.pragma_update(None, "synchronous", "NORMAL").map_err(e)?;
    let done: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(e)?;
    if done < 0 || done as usize > MIGRATIONS.len() {
        return Err("library.db is from a newer Tonearm".into());
    }
    for (step, sql) in MIGRATIONS.iter().enumerate().skip(done as usize) {
        let tx = db.transaction().map_err(e)?;
        tx.execute_batch(sql).map_err(e)?;
        tx.pragma_update(None, "user_version", step as i64 + 1).map_err(e)?;
        tx.commit().map_err(e)?;
    }
    let have: i64 = db
        .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'mix_judgements'", [], |row| row.get(0))
        .map_err(e)?;
    if have == 0 {
        let tx = db.transaction().map_err(e)?;
        tx.execute_batch(JUDGEMENTS).map_err(e)?;
        tx.commit().map_err(e)?;
    }
    db.execute_batch(SUNG).map_err(e)?;
    db.execute_batch(LIBRARY_MIXES).map_err(e)?;
    db.execute_batch(PAGES_PLAYED).map_err(e)?;
    db.execute_batch(ANALYSIS_BY_TIME).map_err(e)?;
    let id: i32 = db.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(e)?;
    if id == 0 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis());
        db.pragma_update(None, "application_id", (now % i32::MAX as u128) as i32 | 1).map_err(e)?;
    }
    Ok(())
}

/// What the account keeps of the library.
pub(crate) struct Kept {
    /// Names this very file: a new one made in its place has another.
    pub id: i32,
    pub transitions: Vec<(String, String, String)>,
    pub mixed: Vec<String>,
    pub played: Vec<(String, i64)>,
}

/// [`Kept`], whole or not at all: None when any of it couldn't be read.
pub(crate) fn kept() -> Option<Kept> {
    fn all<T>(db: &Connection, sql: &str, row: impl Fn(&rusqlite::Row) -> rusqlite::Result<T>) -> rusqlite::Result<Vec<T>> {
        db.prepare(sql)?.query_map([], |r| row(r))?.collect()
    }
    let read = |db: &Connection| -> rusqlite::Result<Kept> {
        Ok(Kept {
            id: db.pragma_query_value(None, "application_id", |row| row.get(0))?,
            transitions: all(db, "SELECT from_id, to_id, settings FROM transitions", |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?,
            mixed: all(db, "SELECT playlist_id FROM playlist_mix", |r| r.get(0))?,
            played: all(db, "SELECT page_id, played_at FROM pages_played", |r| Ok((r.get(0)?, r.get(1)?)))?,
        })
    };
    read(db().as_ref()?).map_err(|e| eprintln!("library: {e}")).ok()
}

/// Lets `analyses_after` read only what it returns. Without it, it read
/// every analysis, beats and waveforms too, every few minutes, and the
/// window froze waiting. Made outside `MIGRATIONS`, as `JUDGEMENTS` is.
const ANALYSIS_BY_TIME: &str =
    "CREATE INDEX IF NOT EXISTS analysis_by_time ON analysis (analyzed_at, video_id, analyzer_version);";

/// The correction library's mixes (docs/automix-plan.md, step 2): pairs a
/// developer fixed, as last fetched for their old song. Made outside
/// `MIGRATIONS`, as `JUDGEMENTS` is.
const LIBRARY_MIXES: &str = "CREATE TABLE IF NOT EXISTS library_mixes (
        from_id TEXT NOT NULL,
        to_id TEXT NOT NULL,
        settings TEXT NOT NULL,
        PRIMARY KEY (from_id, to_id)
    );";

/// The correction library's mix from one song into another, if it has one.
pub fn library_mix(from: &str, to: &str) -> Option<Settings> {
    let guard = db();
    let text: String = guard
        .as_ref()?
        .query_row(
            "SELECT settings FROM library_mixes WHERE from_id = ?1 AND to_id = ?2",
            params![from, to],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()?;
    Settings::from_json(&text)
}

/// Whether the correction library has a mix from one song into another:
/// the pair is verified.
pub fn has_library_mix(from: &str, to: &str) -> bool {
    let guard = db();
    guard.as_ref().is_some_and(|db| {
        db.query_row("SELECT 1 FROM library_mixes WHERE from_id = ?1 AND to_id = ?2", params![from, to], |_| Ok(()))
            .optional()
            .ok()
            .flatten()
            .is_some()
    })
}

/// Puts one pair's mix in the library as kept here, or takes it out with
/// none: a developer's change to what is verified, shown without waiting
/// for the next fetch.
pub fn set_library_mix(from: &str, to: &str, settings_json: Option<&str>) {
    let guard = db();
    let Some(db) = guard.as_ref() else { return };
    let _ = match settings_json {
        Some(json) => db.execute(
            "INSERT OR REPLACE INTO library_mixes (from_id, to_id, settings) VALUES (?1, ?2, ?3)",
            params![from, to, json],
        ),
        None => db.execute("DELETE FROM library_mixes WHERE from_id = ?1 AND to_id = ?2", params![from, to]),
    };
}

/// The mix that plays from one song into another: the listener's own saved
/// one, else the correction library's. None leaves it to Auto.
pub fn played_mix(from: &str, to: &str) -> Option<Settings> {
    transition(from, to).or_else(|| library_mix(from, to))
}

/// Whether the mix from one song into another was made by hand: the
/// listener's own saved one, or the correction library's.
pub fn has_made_mix(from: &str, to: &str) -> bool {
    has_library_mix(from, to) || transition(from, to).is_some()
}

/// The pairs of `ids` with a mix made by hand, the correction library's
/// first, then the listener's own.
pub fn made_mixes(ids: &[String]) -> Vec<(String, String)> {
    let guard = db();
    let Some(db) = guard.as_ref() else { return Vec::new() };
    let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut pairs = Vec::new();
    for table in ["library_mixes", "transitions"] {
        let Ok(mut query) = db.prepare(&format!("SELECT from_id, to_id FROM {table} ORDER BY from_id, to_id")) else { continue };
        let Ok(rows) = query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))) else { continue };
        pairs.extend(rows.flatten().filter(|(from, to)| ids.contains(from.as_str()) && ids.contains(to.as_str())));
    }
    pairs
}

/// Keeps the library's mixes out of `from_ids` as just fetched, `mixes`
/// being (from, to, settings JSON): those songs' older rows go, so a mix
/// taken out of the library stops playing.
pub fn keep_library_mixes(from_ids: &[String], mixes: &[(String, String, String)]) {
    let mut guard = db();
    let Some(db) = guard.as_mut() else { return };
    let Ok(tx) = db.transaction() else { return };
    for id in from_ids {
        let _ = tx.execute("DELETE FROM library_mixes WHERE from_id = ?1", params![id]);
    }
    for (from, to, settings) in mixes {
        if from_ids.contains(from) {
            let _ = tx.execute(
                "INSERT OR REPLACE INTO library_mixes (from_id, to_id, settings) VALUES (?1, ?2, ?3)",
                params![from, to, settings],
            );
        }
    }
    let _ = tx.commit();
}

/// When someone sings in each song, from its synced lyrics, kept so a mix
/// is planned the same before its lyrics are fetched again as after. Made
/// outside `MIGRATIONS`, as `JUDGEMENTS` is.
const SUNG: &str = "CREATE TABLE IF NOT EXISTS sung (
        video_id TEXT PRIMARY KEY,
        spans BLOB NOT NULL,
        learned_at INTEGER NOT NULL
    );";

/// When someone sings in `video_id`, as last learned from its lyrics.
pub fn sung(video_id: &str) -> Option<Vec<(f64, f64)>> {
    let guard = db();
    let db = guard.as_ref()?;
    let blob: Vec<u8> = db
        .query_row("SELECT spans FROM sung WHERE video_id = ?1", params![video_id], |row| row.get(0))
        .optional()
        .ok()??;
    let values = blob_to_floats(&blob);
    Some(values.chunks_exact(2).map(|p| (p[0] as f64, p[1] as f64)).collect())
}

/// Keeps when someone sings in `video_id`.
pub fn save_sung(video_id: &str, spans: &[(f64, f64)]) {
    let guard = db();
    let Some(db) = guard.as_ref() else { return };
    let values: Vec<f32> = spans.iter().flat_map(|&(a, b)| [a as f32, b as f32]).collect();
    let _ = db.execute(
        "INSERT OR REPLACE INTO sung (video_id, spans, learned_at) VALUES (?1, ?2, ?3)",
        params![video_id, floats_to_blob(&values), now()],
    );
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn floats_to_blob(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn blob_to_floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

/// A song's analysis: from the current analyzer, or from an older one that
/// is still good enough to mix with, until it is redone. None when it has
/// none.
pub fn analysis(video_id: &str) -> Option<Analysis> {
    let guard = db();
    let db = guard.as_ref()?;
    db.query_row(
        "SELECT length, bpm, bpm_confidence, grid_start, beats, key, key_confidence, waveform
         FROM analysis WHERE video_id = ?1 AND analyzer_version >= ?2",
        params![video_id, crate::analysis::OLDEST_USABLE],
        |row| {
            // The beats, then a NaN, then the downbeats, so the table needs
            // no new column and older copies of Tonearm can still open it.
            let mut beats = blob_to_floats(&row.get::<_, Vec<u8>>(4)?);
            let downbeats = match beats.iter().position(|b| b.is_nan()) {
                Some(at) => {
                    let after = beats.split_off(at);
                    after[1..].to_vec()
                }
                None => Vec::new(),
            };
            Ok(Analysis {
                length: row.get(0)?,
                bpm: row.get(1)?,
                bpm_confidence: row.get(2)?,
                grid_start: row.get(3)?,
                beats,
                key: row.get::<_, Option<u8>>(5)?,
                key_confidence: row.get(6)?,
                waveform: row.get(7)?,
                downbeats,
            })
        },
    )
    .optional()
    .map_err(|e| eprintln!("library: {e}"))
    .ok()
    .flatten()
}

/// Drops every saved analysis, for testing that songs come from the shared
/// ones on the server. Gives how many went.
pub fn forget_analyses() -> usize {
    db().as_ref().and_then(|db| db.execute("DELETE FROM analysis", []).ok()).unwrap_or(0)
}

/// Drops one song's saved analysis, as when it turns out to be of other
/// audio than the song plays, so it is worked out again.
pub fn forget_analysis(video_id: &str) {
    if let Some(db) = db().as_ref() {
        let _ = db.execute("DELETE FROM analysis WHERE video_id = ?1", params![video_id]);
    }
}

/// Whether a song has an analysis from the current analyzer, or a newer one.
pub fn has_analysis(video_id: &str) -> bool {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        // Without the database nothing can be kept, so nothing is worth
        // analyzing either.
        return true;
    };
    db.query_row(
        "SELECT 1 FROM analysis WHERE video_id = ?1 AND analyzer_version >= ?2",
        params![video_id, ANALYZER_VERSION],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// The version of the analyzer that made a song's analysis, if it has one.
pub fn analysis_version(video_id: &str) -> Option<u32> {
    let guard = db();
    guard
        .as_ref()?
        .query_row("SELECT analyzer_version FROM analysis WHERE video_id = ?1", params![video_id], |row| row.get(0))
        .optional()
        .ok()
        .flatten()
}

const ANALYSES_AFTER: &str = "SELECT video_id, analyzed_at FROM analysis
    WHERE analyzer_version >= ?1 AND (analyzed_at, video_id) > (?2, ?3)
    ORDER BY analyzed_at, video_id LIMIT ?4";

/// Analyses from `version` on made after `after` (analyzed_at seconds,
/// then video id), oldest first, at most `limit`: for sharing through the
/// account the ones made before it did.
pub fn analyses_after(version: u32, after: (i64, &str), limit: usize) -> Vec<(String, i64)> {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return Vec::new();
    };
    let Ok(mut query) = db.prepare(ANALYSES_AFTER) else {
        return Vec::new();
    };
    query
        .query_map(params![version, after.0, after.1, limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn save_analysis(video_id: &str, a: &Analysis) {
    save_analysis_as(video_id, a, ANALYZER_VERSION, now());
}

/// Keeps an analysis made by `version` of the analyzer, here or on another
/// device of the account, `at` that time in seconds. Never replaces one from
/// a newer analyzer.
pub fn save_analysis_as(video_id: &str, a: &Analysis, version: u32, at: i64) {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return;
    };
    let saved = db.execute(
        "INSERT INTO analysis (video_id, analyzer_version, length, bpm,
            bpm_confidence, grid_start, beats, key, key_confidence, waveform, analyzed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(video_id) DO UPDATE SET analyzer_version = excluded.analyzer_version,
            length = excluded.length, bpm = excluded.bpm, bpm_confidence = excluded.bpm_confidence,
            grid_start = excluded.grid_start, beats = excluded.beats, key = excluded.key,
            key_confidence = excluded.key_confidence, waveform = excluded.waveform,
            analyzed_at = excluded.analyzed_at
         WHERE excluded.analyzer_version >= analysis.analyzer_version",
        params![
            video_id,
            version,
            a.length,
            a.bpm,
            a.bpm_confidence,
            a.grid_start,
            floats_to_blob(&a.beats.iter().copied().chain([f32::NAN]).chain(a.downbeats.iter().copied()).collect::<Vec<_>>()),
            a.key,
            a.key_confidence,
            a.waveform,
            at,
        ],
    );
    if let Err(e) = saved {
        eprintln!("library: {e}");
    }
    // A planned mix may now be beat matched.
    crate::next_song::replan();
}

/// A song's tempo and key, for a track list. No waveform or beats.
#[derive(Clone, Copy, Debug)]
pub struct Summary {
    pub bpm: f32,
    pub steady: bool,
    pub key: Option<u8>,
    pub key_confidence: f32,
}

impl Summary {
    /// The tempo and key as rows and the player show them: "129", or "~129"
    /// when the tempo wanders, and the key's Camelot name only when the
    /// finder is sure of it.
    pub fn shown(&self) -> (String, String) {
        let bpm = match (self.bpm > 0.0, self.steady) {
            (true, true) => format!("{:.0}", self.bpm),
            (true, false) => format!("~{:.0}", self.bpm),
            _ => String::new(),
        };
        (bpm, self.key.filter(|_| self.key_confidence >= 0.4).map(crate::analysis::camelot).unwrap_or_default())
    }

    /// The tempo and key as heard while a mix changes the song: its tempo
    /// times `tempo` to a tenth, as a mix moves it by less than a beat a
    /// minute, and its key moved by `pitch` to the nearest semitone.
    pub fn heard(&self, tempo: f64, pitch: f64) -> (String, String) {
        let semitones = (12.0 * pitch.log2()).round() as i32;
        let key = self.key.map(|key| {
            let (tonic, minor) = (key % 12, key >= 12);
            (tonic as i32 + semitones).rem_euclid(12) as u8 + if minor { 12 } else { 0 }
        });
        let (_, key) = Summary { key, ..*self }.shown();
        let bpm = if self.bpm > 0.0 { heard_tempo(self.bpm as f64 * tempo) } else { String::new() };
        (bpm, key)
    }
}

/// A tempo heard during a mix, to a tenth. It is the tempo at that moment,
/// so it has no "~" even for a song whose tempo wanders.
pub fn heard_tempo(bpm: f64) -> String {
    format!("{bpm:.1}")
}

/// The tempo and key of each of `video_ids` that has an analysis.
pub fn summaries(video_ids: &[String]) -> HashMap<String, Summary> {
    let mut found = HashMap::new();
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return found;
    };
    // One read of the file for the whole list, not one a song.
    let _reading = db.unchecked_transaction();
    let Ok(mut query) = db.prepare_cached(
        "SELECT bpm, bpm_confidence, length(beats) / 4, key, key_confidence
         FROM analysis WHERE video_id = ?1 AND analyzer_version >= ?2",
    ) else {
        return found;
    };
    for id in video_ids {
        let row = query
            .query_row(params![id, crate::analysis::OLDEST_USABLE], |row| {
                let (bpm, confidence, beats): (f32, f32, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
                Ok(Summary {
                    bpm,
                    // As `Analysis::steady` has it.
                    steady: bpm > 0.0 && confidence >= 0.6 && beats >= 32,
                    key: row.get(3)?,
                    key_confidence: row.get(4)?,
                })
            })
            .optional();
        if let Ok(Some(summary)) = row {
            found.insert(id.clone(), summary);
        }
    }
    found
}

/// What Tonearm Mixes picks songs by: tempo, key and how driving a song is.
#[derive(Clone, Copy, Debug)]
pub struct Feel {
    pub bpm: f32,
    pub steady: bool,
    pub key: Option<u8>,
    pub key_confidence: f32,
    /// Seconds analysed.
    pub length: f32,
    /// How full the song stays, 0 to 1: the average of its loudness, each
    /// band against its own loudest moment, the bass counting most. A song
    /// that drives all the way through is near 1, a quiet one with a few
    /// loud moments low. Only comparable between songs, as a rank.
    pub fullness: f32,
    /// What the song sounds like: its low, mid and high loudness on
    /// average, then how much each moves, all 0 to 1. Songs far apart
    /// here sound unlike each other: a bass heavy beat and a guitar.
    pub sound: [f32; 6],
    /// Its first and last half minute's low, mid and high loudness: where
    /// a mix leaves one song and comes into the next.
    pub intro: [f32; 3],
    pub outro: [f32; 3],
    /// How punchy the bass is: its sudden rises against its loudness. High
    /// with a kick drum, low for a held bass line. Only comparable as a rank.
    pub drums: f32,
}

/// The `Feel` of each of `video_ids` that has an analysis.
pub fn feels(video_ids: &[String]) -> HashMap<String, Feel> {
    let mut found = HashMap::new();
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return found;
    };
    let Ok(mut query) = db.prepare_cached(
        "SELECT bpm, bpm_confidence, length(beats) / 4, key, key_confidence, length, waveform
         FROM analysis WHERE video_id = ?1 AND analyzer_version >= ?2",
    ) else {
        return found;
    };
    for id in video_ids {
        let row = query
            .query_row(params![id, crate::analysis::OLDEST_USABLE], |row| {
                let (bpm, confidence, beats): (f32, f32, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
                let waveform: Vec<u8> = row.get(6)?;
                let length: f32 = row.get(5)?;
                let shape = shape(&waveform, length);
                Ok(Feel {
                    bpm,
                    steady: bpm > 0.0 && confidence >= 0.6 && beats >= 32,
                    key: row.get(3)?,
                    key_confidence: row.get(4)?,
                    length,
                    fullness: fullness(&waveform),
                    sound: shape.0,
                    intro: shape.1,
                    outro: shape.2,
                    drums: shape.3,
                })
            })
            .optional();
        if let Ok(Some(feel)) = row {
            found.insert(id.clone(), feel);
        }
    }
    found
}

/// `Feel`'s sound, intro, outro and drums, from the waveform of a song
/// `length` seconds long.
fn shape(waveform: &[u8], length: f32) -> ([f32; 6], [f32; 3], [f32; 3], f32) {
    let frames: Vec<[f32; 3]> = waveform
        .chunks_exact(3)
        .map(|f| [f[0] as f32 / 255.0, f[1] as f32 / 255.0, f[2] as f32 / 255.0])
        .collect();
    if frames.len() < 16 || length <= 0.0 {
        return ([0.0; 6], [0.0; 3], [0.0; 3], 0.0);
    }
    let rate = frames.len() as f32 / length;
    let mean = |part: &[[f32; 3]]| {
        let mut m = [0.0f32; 3];
        for f in part {
            for b in 0..3 {
                m[b] += f[b];
            }
        }
        m.map(|v| v / part.len().max(1) as f32)
    };
    let all = mean(&frames);
    let mut spread = [0.0f32; 3];
    for f in &frames {
        for b in 0..3 {
            spread[b] += (f[b] - all[b]).powi(2);
        }
    }
    let spread = spread.map(|v| (v / frames.len() as f32).sqrt());
    let edge = ((30.0 * rate) as usize).clamp(1, frames.len() / 2);
    let intro = mean(&frames[..edge]);
    let outro = mean(&frames[frames.len() - edge..]);
    // Drums: how sharply the bass jumps up from one moment to the next,
    // against how loud it is. A kick drum is a run of sudden rises; a held
    // bass line or a pad barely rises at all.
    let rises: f32 = frames.windows(2).map(|w| (w[1][0] - w[0][0]).max(0.0)).sum::<f32>() / (frames.len() - 1) as f32;
    let drums = if all[0] > 0.0 { rises / all[0] } else { 0.0 };
    ([all[0], all[1], all[2], spread[0], spread[1], spread[2]], intro, outro, drums)
}

/// See `Feel::fullness`. The waveform is low, mid and high bytes in turn.
fn fullness(waveform: &[u8]) -> f32 {
    let frames = waveform.len() / 3;
    if frames == 0 {
        return 0.0;
    }
    let mut sums = [0u64; 3];
    for frame in waveform.chunks_exact(3) {
        for b in 0..3 {
            sums[b] += frame[b] as u64;
        }
    }
    let mean = |b: usize| sums[b] as f32 / frames as f32 / 255.0;
    0.5 * mean(0) + 0.3 * mean(1) + 0.2 * mean(2)
}

/// The transition chosen by hand from one song into another.
pub fn transition(from: &str, to: &str) -> Option<Settings> {
    let guard = db();
    let text: String = guard
        .as_ref()?
        .query_row(
            "SELECT settings FROM transitions WHERE from_id = ?1 AND to_id = ?2",
            params![from, to],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()?;
    Settings::from_json(&text)
}

/// For each pair of songs: `transition`, and whether the correction library
/// has a mix (`has_library_mix`). A long list's worth in one read.
pub fn pair_mixes(pairs: &[(&str, &str)]) -> Vec<(Option<Settings>, bool)> {
    let none = || pairs.iter().map(|_| (None, false)).collect();
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return none();
    };
    let _reading = db.unchecked_transaction();
    let (Ok(mut chosen), Ok(mut kept)) = (
        db.prepare_cached("SELECT settings FROM transitions WHERE from_id = ?1 AND to_id = ?2"),
        db.prepare_cached("SELECT 1 FROM library_mixes WHERE from_id = ?1 AND to_id = ?2"),
    ) else {
        return none();
    };
    pairs
        .iter()
        .map(|(from, to)| {
            let text: Option<String> = chosen.query_row(params![from, to], |row| row.get(0)).optional().ok().flatten();
            (text.and_then(|t| Settings::from_json(&t)), kept.exists(params![from, to]).unwrap_or(false))
        })
        .collect()
}

/// Every transition chosen by hand, as (from, to, settings as JSON), for
/// the Tonearm account to keep.
pub fn transitions() -> Vec<(String, String, String)> {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return Vec::new();
    };
    let Ok(mut query) = db.prepare("SELECT from_id, to_id, settings FROM transitions ORDER BY edited_at DESC") else {
        return Vec::new();
    };
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// The newest mix saved by hand for each pair ever saved, even one since
/// put back to Auto, newest first: the record Auto's timing is checked
/// against, so a fix for one pair can't quietly undo an earlier one.
pub fn mix_judgements() -> Vec<(String, String, String)> {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return Vec::new();
    };
    let Ok(mut query) = db.prepare(
        "SELECT j.from_id, j.to_id, j.settings FROM mix_judgements j
          WHERE j.saved_at = (SELECT MAX(saved_at) FROM mix_judgements k WHERE k.from_id = j.from_id AND k.to_id = j.to_id)
          GROUP BY j.from_id, j.to_id ORDER BY j.saved_at DESC",
    ) else {
        return Vec::new();
    };
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// `settings` with the analyzer versions of the two songs' analyses noted
/// on its fix, if it has one that doesn't say yet.
fn with_versions(from: &str, to: &str, mut settings: Settings) -> Settings {
    if let Some(fixed) = settings.fixed.as_mut().filter(|f| f.versions == (0, 0)) {
        fixed.versions = (analysis_version(from).unwrap_or(0), analysis_version(to).unwrap_or(0));
    }
    settings
}

/// How long mixes run with the crossfade setting as it is, as the mix
/// editor plans them.
fn mix_seconds() -> f64 {
    crate::next_song::mix_length(crate::settings::crossfade())
}

/// Fixes each beat matched mix saved before mixes kept exact times at the
/// song times it played at then (`transition::freeze`), once both its songs
/// are analysed here; until then it plays as before. When it was saved and
/// what it was judged stay as they were. The account gets the fix with the
/// next settings sync.
pub fn freeze_saved_mixes() {
    let mut froze = false;
    for (from, to, text) in transitions() {
        let Some(settings) = Settings::from_json(&text).filter(Settings::to_freeze) else {
            continue;
        };
        let (Some(out), Some(inn)) = (analysis(&from), analysis(&to)) else {
            continue;
        };
        let frozen = crate::transition::freeze(settings, &out, out.length as f64, &inn, mix_seconds());
        if frozen.fixed.is_none() {
            continue;
        }
        let frozen = with_versions(&from, &to, frozen);
        let guard = db();
        let Some(db) = guard.as_ref() else {
            return;
        };
        // Only over the mix it was worked out from, not one saved since.
        match db.execute(
            "UPDATE transitions SET settings = ?3 WHERE from_id = ?1 AND to_id = ?2 AND settings = ?4",
            params![from, to, frozen.to_json(), text],
        ) {
            Ok(n) => froze |= n > 0,
            Err(e) => eprintln!("library: {e}"),
        }
    }
    if froze {
        crate::next_song::replan();
    }
}

/// Saves a transition picked in the mix editor or by an assistant as it was
/// heard: at the exact song times it plays at now (`transition::kept`), as
/// the editor plans it. None goes back to Auto.
pub fn keep_transition(from: &str, to: &str, settings: Option<Settings>) {
    let settings = settings.map(|s| match (analysis(from), analysis(to)) {
        (Some(out), Some(inn)) => {
            let voices = crate::transition::Voices::of(from, to);
            crate::transition::kept(s, &out, out.length as f64, &inn, mix_seconds(), Some(&voices))
        }
        _ => s,
    });
    if let Some(s) = settings.as_ref() {
        crate::mix_lessons::fixed(from, to, s);
    }
    set_transition(from, to, settings);
}

/// Saves a transition chosen by hand, or with None goes back to Auto.
pub fn set_transition(from: &str, to: &str, settings: Option<Settings>) {
    let settings = settings.map(|s| with_versions(from, to, s));
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return;
    };
    let done = match settings {
        Some(s) => db
            .execute(
                "INSERT OR REPLACE INTO transitions (from_id, to_id, settings, edited_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![from, to, s.to_json(), now()],
            )
            .and_then(|_| {
                // Kept for good, once per distinct choice (a sync saving the
                // same again adds nothing).
                db.execute(
                    "INSERT INTO mix_judgements (from_id, to_id, settings, saved_at)
                     SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS
                       (SELECT 1 FROM mix_judgements WHERE from_id = ?1 AND to_id = ?2 AND settings = ?3)",
                    params![from, to, s.to_json(), now()],
                )
            }),
        None => db.execute(
            "DELETE FROM transitions WHERE from_id = ?1 AND to_id = ?2",
            params![from, to],
        ),
    };
    if let Err(e) = done {
        eprintln!("library: {e}");
    }
    // The pair's planned transition is stale.
    crate::next_song::replan();
}

/// When each playlist, album and artist was last played (`list_order`), by
/// its id without "VL", in unix
/// seconds. Made outside `MIGRATIONS`, as `JUDGEMENTS` is.
const PAGES_PLAYED: &str = "CREATE TABLE IF NOT EXISTS pages_played (
        page_id TEXT PRIMARY KEY,
        played_at INTEGER NOT NULL
    );";
/// How many are remembered, the latest ones: each is a key in
/// the account's settings too, which has room for only so many.
const PLAYED_KEPT: i64 = 300;

pub fn pages_played() -> std::collections::HashMap<String, i64> {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return Default::default();
    };
    let Ok(mut query) = db.prepare("SELECT page_id, played_at FROM pages_played") else {
        return Default::default();
    };
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Notes a page as played at `at`, now when None. A later play
/// already noted stays.
pub fn set_page_played(page_id: &str, at: Option<i64>) {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return;
    };
    let done = db
        .execute(
            "INSERT INTO pages_played (page_id, played_at) VALUES (?1, ?2)
             ON CONFLICT (page_id) DO UPDATE SET played_at = MAX(played_at, excluded.played_at)",
            params![page_id, at.unwrap_or_else(now)],
        )
        .and_then(|_| {
            db.execute(
                "DELETE FROM pages_played WHERE page_id NOT IN
                   (SELECT page_id FROM pages_played ORDER BY played_at DESC LIMIT ?1)",
                params![PLAYED_KEPT],
            )
        });
    if let Err(e) = done {
        eprintln!("library: {e}");
    }
}

pub fn forget_page_played(page_id: &str) {
    if let Some(db) = db().as_ref() {
        let _ = db.execute("DELETE FROM pages_played WHERE page_id = ?1", params![page_id]);
    }
}

/// The playlists with mix mode on.
pub fn mixed_playlists() -> std::collections::HashSet<String> {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return Default::default();
    };
    let Ok(mut query) = db.prepare("SELECT playlist_id FROM playlist_mix") else {
        return Default::default();
    };
    query
        .query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// The playlists with mix mode on, read once and kept until one changes,
/// for [`is_mixed`] to answer every row of a page without the database.
fn mixed_kept() -> &'static std::sync::Mutex<Option<std::collections::HashSet<String>>> {
    static KEPT: std::sync::OnceLock<std::sync::Mutex<Option<std::collections::HashSet<String>>>> = std::sync::OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Whether a playlist has mix mode on, by any form of its id: its page
/// ("VLPL…"), the playlist ("PL…"), or a Spotify playlist's. The setting
/// syncs with the account, so this is the same on every device signed in.
pub fn is_mixed(id: &str) -> bool {
    let bare = id.strip_prefix("VL").unwrap_or(id);
    let mut kept = mixed_kept().lock().unwrap();
    let set = kept.get_or_insert_with(mixed_playlists);
    set.contains(bare) || set.contains(&format!("VL{bare}"))
}

/// Mix mode on or off for a playlist in [`is_mixed`]'s answers at once,
/// before [`set_playlist_mix`] has written it, so rows drawn meanwhile
/// already say so.
pub fn note_mixed(playlist_id: &str, on: bool) {
    let bare = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
    if let Some(set) = mixed_kept().lock().unwrap().as_mut() {
        if on {
            set.insert(playlist_id.to_string());
        } else {
            set.remove(bare);
            set.remove(&format!("VL{bare}"));
        }
    }
}

pub fn set_playlist_mix(playlist_id: &str, on: bool) {
    write_playlist_mix(playlist_id, on);
    // Read afresh next time, now the database has it: cleared any earlier,
    // a read in between kept the old answer.
    *mixed_kept().lock().unwrap() = None;
}

fn write_playlist_mix(playlist_id: &str, on: bool) {
    let guard = db();
    let Some(db) = guard.as_ref() else {
        return;
    };
    let done = if on {
        db.execute(
            "INSERT OR REPLACE INTO playlist_mix (playlist_id, edited_at) VALUES (?1, ?2)",
            params![playlist_id, now()],
        )
    } else {
        // The desktop keys a playlist by its page ("VLPL…"), the phone by the
        // playlist ("PL…"), and the account's sync writes both: off is off
        // in either form.
        let bare = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        db.execute(
            "DELETE FROM playlist_mix WHERE playlist_id IN (?1, ?2)",
            params![bare, format!("VL{bare}")],
        )
    };
    if let Err(e) = done {
        eprintln!("library: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mix_moves_the_heard_tempo_and_key() {
        // A minor (8A) at 128.
        let song = Summary { bpm: 128.0, steady: true, key: Some(21), key_confidence: 0.9 };
        assert_eq!(song.heard(1.0, 1.0), ("128.0".to_string(), "8A".to_string()));
        // A semitone up is seven steps round the wheel.
        let up = 2f64.powf(1.0 / 12.0);
        assert_eq!(song.heard(up, up), ("135.6".to_string(), "3A".to_string()));
        assert_eq!(song.heard(up, 1.0), ("135.6".to_string(), "8A".to_string()));
        let wanders = Summary { steady: false, ..song };
        assert_eq!(wanders.heard(1.0, 1.0).0, "128.0");
    }

    #[test]
    fn migrations_run_once_and_in_order() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        migrate(&mut db).unwrap();
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
    }

    /// The backlog query runs every few minutes while the window waits for
    /// the database: it must never read the analyses themselves.
    #[test]
    fn the_backlog_is_read_from_its_index() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        let plan: String = db
            .query_row(&format!("EXPLAIN QUERY PLAN {ANALYSES_AFTER}"), params![1, 0, "", 50], |r| r.get(3))
            .unwrap();
        assert!(plan.contains("COVERING INDEX analysis_by_time"), "{plan}");
    }

    #[test]
    fn floats_survive_a_blob() {
        let beats = [0.5f32, 1.0, 1.25e-3, 300.0];
        assert_eq!(blob_to_floats(&floats_to_blob(&beats)), beats);
    }
}
