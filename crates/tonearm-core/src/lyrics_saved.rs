//! Lyrics kept beside downloads, so a song saved here shows them with no
//! connection, just as it does online.
//!
//! Each download has a small JSON file of its own (`offline` says where)
//! with its lyrics and the translations made of them, or a note that nobody
//! had any. One that can't be read is taken as not there and looked up again.
//!
//! `lyrics::fetch` reads them first. One thread (`begin`) looks up the rest:
//! songs just downloaded, better lyrics for a song that comes on, and, a few
//! at a time, downloads that have none yet.

use crate::innertube::Client;
use crate::lyrics::{self, Failed, Line, Lyrics, Query, Syllable};
use crate::offline;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The shape of the files. Another one is looked up again.
const VERSION: u64 = 1;
/// A song nobody had lyrics for is asked about again after this many seconds.
const WEEK: u64 = 7 * 24 * 60 * 60;
/// One whose look-up failed is left alone for this many seconds.
const RETRY: u64 = 60 * 60;
/// How many older downloads are asked for in a round.
const ROUND: usize = 5;
/// The app starts in peace before the first round.
const SETTLE: Duration = Duration::from_secs(2 * 60);
/// Between two songs of a round, and between rounds.
const PAUSE: Duration = Duration::from_secs(15);
const REST: Duration = Duration::from_secs(5 * 60);
/// Between songs just downloaded, as an album lands.
const BREATHER: Duration = Duration::from_secs(2);

/// What a download's file says.
#[derive(Clone, Debug, PartialEq)]
enum Kept {
    Found {
        lyrics: Lyrics,
        /// Machine translations by language: a line each for the lines with
        /// no translation of their own in it.
        translated: BTreeMap<String, Vec<String>>,
    },
    /// Nobody had any, asked at this time (Unix seconds).
    Nobody { at: u64 },
}

/// A download as the lyrics sources are asked for it.
pub(crate) struct Song {
    pub title: String,
    pub artist: String,
    /// Zero when unknown.
    pub seconds: f32,
    pub video: bool,
}

impl Song {
    fn query<'a>(&'a self, video_id: &'a str) -> Query<'a> {
        Query { video_id, title: &self.title, artist: &self.artist, seconds: self.seconds, video: self.video }
    }
}

// ------------------------------------------------------------------- files

fn to_text(kept: &Kept) -> String {
    let (lyrics, translated) = match kept {
        Kept::Nobody { at } => return json!({ "version": VERSION, "nobody": at }).to_string(),
        Kept::Found { lyrics, translated } => (lyrics, translated),
    };
    let syllables = |all: &[Syllable]| all.iter().map(|s| json!([s.start, s.end, s.text])).collect::<Vec<Value>>();
    let lines: Vec<Value> = lyrics
        .lines
        .iter()
        .map(|l| {
            json!({
                "start": l.start,
                "end": l.end,
                "text": l.text,
                "syllables": syllables(&l.syllables),
                "align": l.align,
                "background": syllables(&l.background),
                "background_text": l.background_text,
                "official": l.official,
            })
        })
        .collect();
    json!({
        "version": VERSION,
        "source": lyrics.source,
        "synced": lyrics.synced,
        "lines": lines,
        "translated": translated,
    })
    .to_string()
}

/// None for a file that is broken, or of another version.
fn from_text(text: &str) -> Option<Kept> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["version"].as_u64()? != VERSION {
        return None;
    }
    if let Some(at) = v["nobody"].as_u64() {
        return Some(Kept::Nobody { at });
    }
    let string = |v: &Value| v.as_str().map(str::to_string);
    let lines: Vec<Line> = v["lines"].as_array()?.iter().map(line_from).collect::<Option<_>>()?;
    if lines.is_empty() {
        return None;
    }
    let translated = v["translated"]
        .as_object()?
        .iter()
        .map(|(language, texts)| {
            let texts = texts.as_array()?.iter().map(string).collect::<Option<Vec<String>>>()?;
            Some((language.clone(), texts))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    let lyrics = Lyrics { lines, synced: v["synced"].as_bool()?, source: lyrics::source_named(v["source"].as_str()?)? };
    Some(Kept::Found { lyrics, translated })
}

fn line_from(v: &Value) -> Option<Line> {
    let string = |v: &Value| v.as_str().map(str::to_string);
    let ms = |v: &Value| u32::try_from(v.as_u64()?).ok();
    let syllables = |v: &Value| {
        v.as_array()?
            .iter()
            .map(|s| Some(Syllable { start: ms(&s[0])?, end: ms(&s[1])?, text: string(&s[2])? }))
            .collect::<Option<Vec<Syllable>>>()
    };
    Some(Line {
        start: ms(&v["start"])?,
        end: ms(&v["end"])?,
        text: string(&v["text"])?,
        syllables: syllables(&v["syllables"])?,
        align: u8::try_from(v["align"].as_u64()?).ok()?,
        background: syllables(&v["background"])?,
        background_text: string(&v["background_text"])?,
        official: v["official"]
            .as_array()?
            .iter()
            .map(|pair| Some((string(&pair[0])?, string(&pair[1])?)))
            .collect::<Option<_>>()?,
        translation: String::new(),
    })
}

fn read(video_id: &str) -> Option<Kept> {
    from_text(&offline::lyrics_text(video_id)?)
}

/// False when it couldn't be, as when the download went meanwhile.
fn write(video_id: &str, kept: &Kept) -> bool {
    let written = offline::keep_lyrics(video_id, &to_text(kept));
    if written {
        shared().notes.insert(video_id.to_string(), Note::of(Some(kept)));
    }
    written
}

// ------------------------------------------------------------------- rules

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether a song nobody had lyrics for `at` is asked about again. A time
/// still to come is from a clock set wrong.
fn week_over(at: u64, now: u64) -> bool {
    at > now || now - at >= WEEK
}

/// What to keep after a look-up, or None to leave what is kept: a failed
/// look-up says nothing, and lyrics only make way for better ones.
fn settle(kept: Option<&Kept>, looked: Result<Option<Lyrics>, Failed>, video: bool, now: u64) -> Option<Kept> {
    match (kept, looked.ok()?) {
        (Some(Kept::Found { .. }), None) => None,
        (Some(Kept::Found { lyrics: old, .. }), Some(new)) if !lyrics::better(&new, old, video) => None,
        (_, Some(lyrics)) => Some(Kept::Found { lyrics, translated: BTreeMap::new() }),
        (_, None) => Some(Kept::Nobody { at: now }),
    }
}

/// A file in short, to pick what to ask for next without reading them all
/// each time.
#[derive(Clone, Debug, PartialEq)]
enum Note {
    Missing,
    Nobody(u64),
    /// With the languages it is translated into.
    Found(Vec<String>),
}

impl Note {
    fn of(kept: Option<&Kept>) -> Note {
        match kept {
            None => Note::Missing,
            Some(Kept::Nobody { at }) => Note::Nobody(*at),
            Some(Kept::Found { translated, .. }) => Note::Found(translated.keys().cloned().collect()),
        }
    }
}

/// The downloads to ask for in the next round, of `songs`, newest first:
/// those never asked for, then those nobody had a week ago, then those not
/// yet translated into `target` (empty for no translation). `tried` holds
/// when a song's look-up last failed.
fn due(songs: &[(String, Note)], tried: &HashMap<String, u64>, target: &str, now: u64) -> Vec<String> {
    let mut due: Vec<(u8, &String)> = songs
        .iter()
        .filter(|(id, _)| tried.get(id).is_none_or(|at| now.saturating_sub(*at) >= RETRY))
        .filter_map(|(id, note)| {
            let turn = match note {
                Note::Missing => 0,
                Note::Nobody(at) if week_over(*at, now) => 1,
                Note::Found(languages) if !target.is_empty() && !languages.iter().any(|l| l == target) => 2,
                _ => return None,
            };
            Some((turn, id))
        })
        .collect();
    due.sort_by_key(|(turn, _)| *turn);
    due.into_iter().take(ROUND).map(|(_, id)| id.clone()).collect()
}

// ------------------------------------------------------------------ playing

/// A download's lyrics: those kept with it at once, else the sources', which
/// are kept then. `seconds` is its length where the download doesn't know
/// it. Blocks.
pub(crate) fn fetch(client: &Client, video_id: &str, mut song: Song, seconds: f32) -> Option<Lyrics> {
    let kept = read(video_id);
    match &kept {
        Some(Kept::Found { lyrics, translated }) => {
            crate::vocals::learn(video_id, lyrics);
            for (target, texts) in translated {
                lyrics::know_translation(&lyrics.lines, target, texts);
            }
            if lyrics::could_be_better(lyrics, song.video) {
                want(video_id, true);
            }
            return Some(lyrics.clone());
        }
        Some(Kept::Nobody { at }) if !week_over(*at, now()) => return None,
        _ => {}
    }
    if song.seconds <= 0.0 {
        song.seconds = seconds;
    }
    let looked = lyrics::look_up(client, &song.query(video_id));
    let found = looked.clone().ok().flatten();
    if let Some(new) = settle(kept.as_ref(), looked, song.video, now()) {
        write(video_id, &new);
        // Its translation is kept too.
        want(video_id, false);
    }
    found
}

/// Whether better lyrics than those last read were kept for a song. True
/// once.
pub(crate) fn take_better(video_id: &str) -> bool {
    shared().better.remove(video_id)
}

/// A download was removed, its file with it.
pub(crate) fn forget(video_id: &str) {
    let mut shared = shared();
    shared.better.remove(video_id);
    shared.asked.remove(video_id);
    shared.notes.remove(video_id);
}

// --------------------------------------------------------------- background

#[derive(Default)]
struct Shared {
    /// Songs to ask for before any round, each with whether it is for better
    /// lyrics than it has.
    wants: VecDeque<(String, bool)>,
    /// Songs asked for better lyrics, so each is once a run.
    asked: HashSet<String>,
    /// Songs better lyrics were kept for since they were last read.
    better: HashSet<String>,
    notes: HashMap<String, Note>,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);
static WOKEN: Condvar = Condvar::new();

/// Never held while calling `offline`, which has a lock of its own.
fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks for a download's lyrics in the background: `better` for a song
/// coming on that has some.
pub(crate) fn want(video_id: &str, better: bool) {
    let mut shared = shared();
    if better {
        if !shared.asked.insert(video_id.to_string()) {
            return;
        }
        shared.wants.push_front((video_id.to_string(), true));
    } else {
        shared.wants.push_back((video_id.to_string(), false));
    }
    WOKEN.notify_one();
}

/// Starts looking up downloads' lyrics in the background. `metered` says
/// whether the connection is paid by the amount now. Only the first call
/// counts.
pub fn begin(client: &Client, metered: fn() -> bool) {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if BEGUN.swap(true, Ordering::SeqCst) {
        return;
    }
    let client = client.clone();
    let _ = std::thread::Builder::new().name("saved-lyrics".into()).spawn(move || work(&client, metered));
}

fn work(client: &Client, metered: fn() -> bool) {
    let mut tried: HashMap<String, u64> = HashMap::new();
    let mut round: VecDeque<String> = VecDeque::new();
    let mut next = Instant::now() + SETTLE;
    loop {
        let wanted = next_want(next);
        let hurried = wanted.is_some();
        let (id, better) = match wanted {
            Some(want) => want,
            None => {
                if metered() {
                    round.clear();
                } else if round.is_empty() {
                    round = due(&notes(), &tried, target(), now()).into();
                    if !round.is_empty() && !offline::online() {
                        round.clear();
                    }
                }
                let id = round.pop_front();
                next = Instant::now() + if round.is_empty() { REST } else { PAUSE };
                match id {
                    Some(id) => (id, false),
                    None => continue,
                }
            }
        };
        if tend(client, &id, better, metered) {
            tried.remove(&id);
        } else {
            if better {
                shared().asked.remove(&id);
            }
            tried.insert(id, now());
        }
        if hurried {
            std::thread::sleep(BREATHER);
        }
    }
}

/// The next song asked for, or None once it is `until`.
fn next_want(until: Instant) -> Option<(String, bool)> {
    let mut shared = shared();
    loop {
        if let Some(want) = shared.wants.pop_front() {
            return Some(want);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        shared = WOKEN.wait_timeout(shared, left).unwrap_or_else(PoisonError::into_inner).0;
    }
}

/// Every download with its note, newest first. Reads the files not read yet.
fn notes() -> Vec<(String, Note)> {
    offline::ids_newest_first()
        .into_iter()
        .map(|id| {
            let known = shared().notes.get(&id).cloned();
            let note = known.unwrap_or_else(|| {
                let note = Note::of(read(&id).as_ref());
                shared().notes.insert(id.clone(), note.clone());
                note
            });
            (id, note)
        })
        .collect()
}

/// The language picked in Settings to translate lyrics into, or empty.
fn target() -> &'static str {
    crate::settings::TRANSLATE_CHOICES[crate::settings::translate()]
}

/// Looks up what a download lacks: its lyrics (or `better` ones) and their
/// translation. False when something couldn't be had for now.
fn tend(client: &Client, video_id: &str, better: bool, metered: fn() -> bool) -> bool {
    let Some(song) = offline::lyrics_song(video_id) else { return true };
    let mut kept = read(video_id);
    let lacking = match &kept {
        Some(Kept::Found { .. }) => better,
        Some(Kept::Nobody { at }) => week_over(*at, now()),
        None => true,
    };
    let mut done = true;
    if lacking {
        // Lining a video's lyrics up fetches its song whole.
        if song.video && metered() {
            return false;
        }
        // Those found for playing it are as good as asking again.
        let looked = match lyrics::cached(video_id).filter(|_| !better) {
            Some(found) => Ok(Some(found)),
            None => lyrics::look_up(client, &song.query(video_id)),
        };
        done = looked.is_ok();
        if let Some(new) = settle(kept.as_ref(), looked, song.video, now()) {
            if write(video_id, &new) && better {
                shared().better.insert(video_id.to_string());
            }
            kept = Some(new);
        }
    }
    let target = target();
    if let Some(Kept::Found { lyrics, mut translated }) = kept {
        if !target.is_empty() && !translated.contains_key(target) {
            match lyrics::whole_translation(&lyrics.lines, target) {
                Some(texts) => {
                    translated.insert(target.to_string(), texts);
                    write(video_id, &Kept::Found { lyrics, translated });
                }
                None => done = false,
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syllable(start: u32, end: u32, text: &str) -> Syllable {
        Syllable { start, end, text: text.into() }
    }

    fn lyrics(source: &'static str, synced: bool, words: bool) -> Lyrics {
        let line = |start: u32| Line {
            start: if synced { start } else { 0 },
            end: if synced { start + 900 } else { 0 },
            text: "one more".into(),
            syllables: if words { vec![syllable(start, start + 400, "one "), syllable(start + 400, start + 900, "more")] } else { vec![] },
            ..Line::default()
        };
        Lyrics { lines: vec![line(1000), line(2000)], synced, source }
    }

    fn found(lyrics: Lyrics) -> Kept {
        Kept::Found { lyrics, translated: BTreeMap::new() }
    }

    #[test]
    fn every_kind_of_lyrics_comes_back_as_it_was_kept() {
        let mut duet = lyrics("lrc.red", true, true);
        duet.lines[1].align = 1;
        duet.lines[1].background = vec![syllable(2100, 2500, "oh "), syllable(2500, 2800, "\"yeah\"")];
        duet.lines[1].background_text = "oh \"yeah\"".into();
        duet.lines[0].text = "비로소 내 세상".into();
        duet.lines[0].official = vec![("en".into(), "My world at last".into())];
        let translated = BTreeMap::from([("en".to_string(), vec!["Again".to_string()]), ("ja".to_string(), vec![])]);
        for kept in [
            Kept::Found { lyrics: duet, translated },
            found(lyrics("LRCLIB", true, false)),
            found(lyrics("BetterLyrics, timed to the video", true, true)),
            found(lyrics(lyrics::CAPTIONS, true, false)),
            found(lyrics("YouTube Music", false, false)),
            Kept::Nobody { at: 1_700_000_000 },
        ] {
            assert_eq!(from_text(&to_text(&kept)), Some(kept));
        }
    }

    #[test]
    fn a_broken_or_older_file_is_as_none_at_all() {
        let whole = to_text(&found(lyrics("lrc.red", true, true)));
        assert_eq!(from_text(""), None);
        assert_eq!(from_text(&whole[..whole.len() / 2]), None);
        assert_eq!(from_text(&whole.replace("\"version\":1", "\"version\":0")), None);
        assert_eq!(from_text(&whole.replace("lrc.red", "a source long gone")), None);
        assert_eq!(from_text(&whole.replace("\"start\":1000", "\"start\":\"soon\"")), None);
        assert_eq!(from_text(r#"{"version":1,"source":"LRCLIB","synced":true,"lines":[],"translated":{}}"#), None);
        // So it is asked for again, and what is found takes its place.
        assert_eq!(due(&[("a".into(), Note::of(None))], &HashMap::new(), "", 0), ["a"]);
        assert!(settle(None, Ok(Some(lyrics("LRCLIB", true, false))), false, 0).is_some());
    }

    #[test]
    fn a_song_nobody_has_lyrics_for_is_asked_about_after_a_week() {
        let at = 1_700_000_000;
        assert_eq!(settle(None, Ok(None), false, at), Some(Kept::Nobody { at }));
        let songs = [("a".to_string(), Note::Nobody(at))];
        let ask = |now| due(&songs, &HashMap::new(), "", now);
        assert!(ask(at).is_empty());
        assert!(ask(at + WEEK - 1).is_empty());
        assert_eq!(ask(at + WEEK), ["a"]);
        assert_eq!(ask(at - 1), ["a"], "a clock that was ahead doesn't hold it up for longer");
        // Still nobody: noted anew. Found at last: kept.
        let kept = Kept::Nobody { at };
        assert_eq!(settle(Some(&kept), Ok(None), false, at + WEEK), Some(Kept::Nobody { at: at + WEEK }));
        let new = lyrics("LRCLIB", true, false);
        assert_eq!(settle(Some(&kept), Ok(Some(new.clone())), false, at + WEEK), Some(found(new)));
    }

    #[test]
    fn only_better_lyrics_replace_those_kept() {
        let replaces = |new: Lyrics, old: Lyrics, video| settle(Some(&found(old)), Ok(Some(new)), video, 0).is_some();
        let words = || lyrics("BetterLyrics", true, true);
        let lines = || lyrics("LRCLIB", true, false);
        let plain = || lyrics("YouTube Music", false, false);
        assert!(replaces(words(), lines(), false));
        assert!(replaces(words(), plain(), false));
        assert!(replaces(lines(), plain(), false));
        assert!(!replaces(lines(), words(), false));
        assert!(!replaces(plain(), lines(), false));
        assert!(!replaces(words(), words(), false), "the same again changes nothing");
        // Alike otherwise, the source asked first wins, but never lines
        // over words.
        assert!(replaces(lyrics("lrc.red", true, true), words(), false));
        assert!(!replaces(lyrics("lrc.red", true, false), words(), false));
        // A video's own timing comes before the song's.
        assert!(replaces(lyrics(lyrics::CAPTIONS, true, false), words(), true));
        assert!(replaces(lyrics("LRCLIB, timed to the video", true, false), lyrics(lyrics::CAPTIONS, true, false), true));
        assert!(!replaces(words(), lyrics("LRCLIB, timed to the video", true, false), true));
        // Nothing found, or nobody reached, takes nothing away.
        assert_eq!(settle(Some(&found(lines())), Ok(None), false, 0), None);
        assert_eq!(settle(Some(&found(lines())), Err(Failed), false, 0), None);
        assert_eq!(settle(None, Err(Failed), false, 0), None, "a failure is not noted as nobody having any");

        assert!(!lyrics::could_be_better(&words(), false));
        assert!(lyrics::could_be_better(&words(), true));
        assert!(lyrics::could_be_better(&lines(), false));
    }

    #[test]
    fn older_downloads_are_asked_for_a_few_at_a_time() {
        let now = 1_700_000_000;
        let mut songs: Vec<(String, Note)> = vec![
            ("translated".into(), Note::Found(vec!["en".into()])),
            ("untranslated".into(), Note::Found(vec!["ja".into()])),
            ("nobody".into(), Note::Nobody(now - WEEK)),
            ("lately".into(), Note::Nobody(now - 60)),
            ("new".into(), Note::Missing),
            ("old".into(), Note::Missing),
        ];
        let mut tried = HashMap::new();
        assert_eq!(due(&songs, &tried, "en", now), ["new", "old", "nobody", "untranslated"]);
        assert_eq!(due(&songs, &tried, "", now), ["new", "old", "nobody"]);
        // One that failed waits its hour.
        tried.insert("new".to_string(), now);
        assert_eq!(due(&songs, &tried, "", now + RETRY - 1), ["old", "nobody"]);
        assert_eq!(due(&songs, &tried, "", now + RETRY), ["new", "old", "nobody"]);
        songs.extend((0..20).map(|n| (format!("more{n}"), Note::Missing)));
        assert_eq!(due(&songs, &HashMap::new(), "en", now), ["new", "old", "more0", "more1", "more2"]);
    }

    #[test]
    fn a_removed_download_leaves_nothing_to_go_by() {
        let id = "lyrics-saved-test-removed";
        shared().notes.insert(id.into(), Note::Nobody(1));
        shared().better.insert(id.into());
        shared().asked.insert(id.into());
        forget(id);
        assert!(!take_better(id));
        let shared = shared();
        assert!(!shared.notes.contains_key(id) && !shared.asked.contains(id));
    }
}
