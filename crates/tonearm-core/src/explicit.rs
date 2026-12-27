//! Which songs are explicit, beyond YouTube Music's own badge. It leaves the
//! badge off nearly every music video, and off some songs that swear.
//!
//! A clean version often has the same name as the explicit one, so nothing
//! here may mark a song that could be it:
//!
//! - A song without the badge whose twin (same title, artist and length) has
//!   it is the clean one.
//! - A music video goes by its song: explicit when the song is, and no clean
//!   one is listed beside it.
//!   One Deezer doesn't have is still looked for on YouTube Music.
//! - YouTube Music leaves "(Clean)" out of some videos' names, so one is
//!   only marked once its own title on YouTube has been read.
//! - With no badge on either, Deezer's label decides, if it lists the song as
//!   explicit and no clean one.
//! - A song no one labels goes by its lyrics, once they are shown.
//!
//! What the user says of a song always holds. Answers are kept on the device.
//! A list's songs are looked up behind it, a few a second, signed out so
//! that nothing lands in the user's search history.

use crate::innertube::model::{Item, Kind};
use crate::innertube::Client;
use crate::song_version::{clean_title, same_artist, same_length, same_title, VIDEO_SLACK};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a song found not to be explicit is left before asking again.
const RECHECK_DAYS: u64 = 60;
/// Answers from before this moment, when the lookups last got better, are
/// asked for again.
const RULES_SINCE: u64 = 1798391647;
/// The most songs waiting to be looked up.
const WAITING: usize = 400;
/// Between two songs of a list. Deezer allows 50 requests in 5 seconds.
const PACE: Duration = Duration::from_millis(250);
/// Answers kept: past this the oldest "no"s go.
const KEEP: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    No,
    /// No, though its lyrics swear: not asked again when they next show.
    SurelyNo,
    Yes,
    UserNo,
    UserYes,
}

impl Answer {
    fn explicit(self) -> bool {
        matches!(self, Answer::Yes | Answer::UserYes)
    }

    fn by_user(self) -> bool {
        matches!(self, Answer::UserNo | Answer::UserYes)
    }

    fn code(self) -> u64 {
        self as u64
    }

    fn from_code(code: u64) -> Option<Answer> {
        [Answer::No, Answer::SurelyNo, Answer::Yes, Answer::UserNo, Answer::UserYes].into_iter().find(|a| a.code() == code)
    }
}

/// A song to look up.
#[derive(Clone, Debug)]
struct Song {
    id: String,
    title: String,
    artist: String,
    seconds: f32,
    video: bool,
}

struct Wanted {
    song: Song,
    at: Instant,
    /// Its lyrics have strong swearing in them.
    swears: bool,
}

type Found = Box<dyn Fn(&str, bool) + Send + Sync>;

static WANTED: Mutex<VecDeque<Wanted>> = Mutex::new(VecDeque::new());
static WAKE: Condvar = Condvar::new();
static FOUND: OnceLock<Found> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// --------------------------------------------------------------- answers

fn file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::store::data_dir()?.join("explicit.json"))
}

/// Each song's answer and when it came, in seconds.
fn answers() -> MutexGuard<'static, HashMap<String, (Answer, u64)>> {
    static ANSWERS: OnceLock<Mutex<HashMap<String, (Answer, u64)>>> = OnceLock::new();
    lock(ANSWERS.get_or_init(|| {
        let kept = file()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|text| serde_json::from_slice::<HashMap<String, (u64, u64)>>(&text).ok())
            .unwrap_or_default();
        Mutex::new(kept.into_iter().filter_map(|(id, (code, at))| {
            let answer = Answer::from_code(code)?;
            (answer.by_user() || at >= RULES_SINCE).then_some((id, (answer, at)))
        }).collect())
    }))
}

fn save() {
    let Some(path) = file() else { return };
    static SAVING: Mutex<()> = Mutex::new(());
    let _one = lock(&SAVING);
    let text = {
        let mut answers = answers();
        if answers.len() > KEEP {
            let mut noes: Vec<(u64, String)> =
                answers.iter().filter(|(_, (a, _))| !a.explicit() && !a.by_user()).map(|(id, (_, at))| (*at, id.clone())).collect();
            noes.sort_unstable();
            for (_, id) in noes.into_iter().take(KEEP / 4) {
                answers.remove(&id);
            }
        }
        json!(answers.iter().map(|(id, (a, at))| (id.clone(), (a.code(), *at))).collect::<HashMap<_, _>>()).to_string()
    };
    let part = path.with_extension("part");
    if std::fs::write(&part, text).is_ok() {
        let _ = std::fs::rename(&part, &path);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn note(id: &str, answer: Answer) {
    let was = {
        let mut answers = answers();
        let was = answers.get(id).map(|(a, _)| *a);
        // The user may have said while it was looked up.
        if was.is_some_and(Answer::by_user) && !answer.by_user() {
            return;
        }
        answers.insert(id.to_string(), (answer, now()));
        was
    };
    if was.is_some_and(Answer::explicit) != answer.explicit() || answer.by_user() {
        if let Some(found) = FOUND.get() {
            found(id, answer.explicit());
        }
    }
}

/// Whether the song is explicit, as far as is known.
pub fn is_explicit(item: &Item) -> bool {
    let known = item.video_id.as_deref().and_then(|id| answers().get(id).map(|(a, _)| *a));
    match known {
        Some(answer) if answer.by_user() => answer.explicit(),
        known => item.explicit || known.is_some_and(Answer::explicit),
    }
}

/// `is_explicit` for a song about to be shown: one not known yet is looked
/// up behind the list, and `begin`'s `found` says if it turns out to be.
pub fn show(item: &Item) -> bool {
    if is_explicit(item) {
        return true;
    }
    let Some(id) = item.video_id.as_deref() else { return false };
    let fresh = answers().get(id).is_some_and(|(a, at)| a.by_user() || now().saturating_sub(*at) < RECHECK_DAYS * 86_400);
    if FOUND.get().is_some() && !fresh && item.kind == Kind::Song && !item.episode && !crate::song_version::metered() {
        want(song_of(item, id), false);
    }
    false
}

/// The user says whether the song is explicit.
pub fn set(video_id: &str, explicit: bool) {
    note(video_id, if explicit { Answer::UserYes } else { Answer::UserNo });
    std::thread::spawn(save);
}

/// The song's lyrics are here: with strong swearing in them, a song without
/// the badge is looked up at once.
pub(crate) fn lyrics_came(q: &crate::lyrics::Query, lines: &[crate::lyrics::Line]) {
    if FOUND.get().is_none() || q.video_id.is_empty() {
        return;
    }
    let settled = answers().get(q.video_id).is_some_and(|(a, _)| *a != Answer::No);
    if settled || !lines.iter().any(|line| swears(&line.text)) {
        return;
    }
    let song = Song { id: q.video_id.into(), title: q.title.into(), artist: q.artist.into(), seconds: q.seconds, video: q.video };
    want(song, true);
}

/// What to tell the user after `set`.
pub fn set_words(title: &str, explicit: bool) -> String {
    format!("Marked {title} as {}explicit", if explicit { "" } else { "not " })
}

// ---------------------------------------------------------------- lookups

fn song_of(item: &Item, id: &str) -> Song {
    let credited = item.artists.first().map(|(name, _)| name.clone());
    Song {
        id: id.into(),
        title: item.title.clone(),
        artist: credited.unwrap_or_else(|| crate::history::artist_of(item)),
        seconds: item.duration_secs(),
        video: crate::innertube::is_video(item),
    }
}

fn want(song: Song, swears: bool) {
    let mut wanted = lock(&WANTED);
    if let Some(at) = wanted.iter().position(|w| w.song.id == song.id) {
        if !swears {
            return;
        }
        wanted.remove(at);
    }
    let one = Wanted { song, at: Instant::now(), swears };
    if swears {
        // As the newest list's first.
        wanted.push_back(Wanted { at: one.at + Duration::from_secs(2), ..one });
    } else if wanted.len() < WAITING {
        wanted.push_back(one);
    } else if wanted.front().is_some_and(|w| w.at.elapsed() > Duration::from_secs(5)) {
        wanted.pop_front();
        wanted.push_back(one);
    }
    WAKE.notify_one();
}

/// The next to look up: the newest list's songs, from its top.
fn next() -> (Wanted, bool) {
    let mut wanted = lock(&WANTED);
    while wanted.is_empty() {
        wanted = WAKE.wait(wanted).unwrap_or_else(PoisonError::into_inner);
    }
    let starts = (1..wanted.len()).rev().find(|i| wanted[*i].at.saturating_duration_since(wanted[*i - 1].at) > Duration::from_secs(1));
    let one = wanted.remove(starts.unwrap_or(0)).unwrap();
    (one, wanted.is_empty())
}

/// Starts looking songs up. `found` hears of each whose mark changes, on
/// another thread.
pub fn begin(found: impl Fn(&str, bool) + Send + Sync + 'static) {
    if FOUND.set(Box::new(found)).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("explicit".into()).spawn(|| {
        let client = Client::public();
        let (mut unsaved, mut failures) = (0, 0u32);
        loop {
            let (one, last) = next();
            match look_up(&client, &one.song, one.swears) {
                Ok(explicit) => {
                    failures = 0;
                    unsaved += 1;
                    note(&one.song.id, if explicit { Answer::Yes } else if one.swears { Answer::SurelyNo } else { Answer::No });
                }
                Err(e) => {
                    failures += 1;
                    if failures == 3 {
                        eprintln!("explicit songs: {e}");
                    }
                    // Offline, or asked too often: those waiting are asked
                    // for again when next shown.
                    if failures >= 3 {
                        lock(&WANTED).clear();
                        std::thread::sleep(Duration::from_secs(60));
                    }
                }
            }
            if unsaved > 0 && (last || unsaved >= 50) {
                save();
                unsaved = 0;
            }
            std::thread::sleep(PACE);
        }
    });
}

/// How another service has the same recording: each one it lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Listed {
    explicit: bool,
    /// One without the badge, or labelled clean.
    clean: bool,
}

fn look_up(client: &Client, song: &Song, swears: bool) -> Result<bool, String> {
    if let Some(said) = title_says(&song.title) {
        return Ok(said);
    }
    if clean_title(&song.title, &song.artist).is_empty() || song.artist.is_empty() {
        return Ok(false);
    }
    // Search's first page and Home's cards come without lengths.
    let timed;
    let song = if song.seconds > 0.0 {
        song
    } else {
        let (items, _) = client.queue(Some(&song.id), None)?;
        let seconds = items.iter().find(|i| i.video_id.as_deref() == Some(&song.id)).map_or(0.0, Item::duration_secs);
        if seconds <= 0.0 {
            return Ok(false);
        }
        timed = Song { seconds, ..song.clone() };
        &timed
    };
    let deezer = on_deezer(song)?;
    // Most songs end here, with one small request.
    if !swears && !deezer.map_or(song.video, |d| d.explicit) {
        return Ok(false);
    }
    let deezer = deezer.unwrap_or_default();
    if !decide(song.video, on_youtube(client, song)?, deezer, swears) {
        return Ok(false);
    }
    // One whose title can't be read isn't marked.
    Ok(!song.video || own_title(&song.id)?.is_some_and(|title| title_says(&title) != Some(false)))
}

/// The video's title as its uploader wrote it. None when YouTube won't say.
fn own_title(id: &str) -> Result<Option<String>, String> {
    let link = format!("https://www.youtube.com/watch?v={id}");
    match agent().get("https://www.youtube.com/oembed").query("format", "json").query("url", &link).call() {
        Ok(answer) => Ok(answer.into_json::<Value>().map_err(|e| e.to_string())?["title"].as_str().map(str::to_string)),
        Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) && code != 429 => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| crate::innertube::agent(Duration::from_secs(10)))
}

fn decide(video: bool, youtube: Listed, deezer: Listed, swears: bool) -> bool {
    if deezer.clean {
        return false;
    }
    if youtube.explicit {
        return video && !youtube.clean;
    }
    deezer.explicit || swears
}

/// "(Explicit)" or "(Clean)" in the title itself.
fn title_says(title: &str) -> Option<bool> {
    let lower = title.to_lowercase();
    let notes = lower.split(['(', '[', '|']).skip(1).chain(lower.rsplit_once(" - ").map(|(_, tail)| tail));
    let mut said = None;
    for note in notes {
        let has = |word: &str| note.split(|c: char| !c.is_alphanumeric()).any(|w| w == word);
        if has("clean") || has("censored") || has("edited") || note.contains("radio edit") {
            return Some(false);
        }
        if has("explicit") || has("uncensored") {
            said = Some(true);
        }
    }
    said
}

fn same(song: &Song, title: &str, artist: &str, seconds: f32) -> bool {
    let near = if song.video { seconds > 0.0 && (seconds - song.seconds).abs() <= VIDEO_SLACK } else { same_length(seconds, song.seconds) };
    near && same_title(&song.title, &song.artist, title) && same_artist(&song.artist, artist)
}

fn on_youtube(client: &Client, song: &Song) -> Result<Listed, String> {
    let page = client.search_in(&format!("{} {}", clean_title(&song.title, &song.artist), song.artist), 1)?;
    let mut listed = Listed::default();
    for other in page.shelves.iter().flat_map(|s| &s.items) {
        if other.video_id.as_deref() == Some(&song.id) || !same(song, &other.title, &crate::history::artist_of(other), other.duration_secs()) {
            continue;
        }
        if other.explicit {
            listed.explicit = true;
        } else {
            listed.clean = true;
        }
    }
    Ok(listed)
}

/// None when Deezer doesn't have the song.
fn on_deezer(song: &Song) -> Result<Option<Listed>, String> {
    let lead = song.artist.split([',', '&']).next().unwrap_or_default().trim().replace('"', "");
    let title = clean_title(&song.title, &song.artist);
    let answer: Value = agent()
        .get("https://api.deezer.com/search")
        .set("User-Agent", "Tonearm")
        .query("q", &format!("artist:\"{lead}\" track:\"{title}\""))
        .query("limit", "15")
        .call()
        .map_err(|e| e.to_string())?
        .into_json()
        .map_err(|e| e.to_string())?;
    let songs = answer["data"].as_array().ok_or_else(|| answer["error"]["message"].as_str().unwrap_or("no answer").to_string())?;
    Ok(deezer_lists(song, songs))
}

fn deezer_lists(song: &Song, songs: &[Value]) -> Option<Listed> {
    let mut found = None;
    for other in songs {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        if !same(song, &text(&other["title"]), &text(&other["artist"]["name"]), other["duration"].as_f64().unwrap_or(0.0) as f32) {
            continue;
        }
        let listed = found.get_or_insert_with(Listed::default);
        // 0 is not explicit, 1 explicit, 3 the clean version of one; the
        // rest say it isn't known.
        match other["explicit_content_lyrics"].as_u64() {
            Some(1) => listed.explicit = true,
            Some(3) => listed.clean = true,
            _ => {}
        }
    }
    found
}

// ----------------------------------------------------------------- lyrics

/// Strong swearing only: a label calls no song explicit over "damn" or
/// "hell". Words another common language uses innocently are left out.
fn swears(line: &str) -> bool {
    const WORDS: [&str; 34] = [
        "shit", "shits", "shitty", "shittin", "bullshit", "bitch", "bitches", "bitchin", "nigga", "niggas", "nigger", "niggers", "cunt",
        "cunts", "pussy", "asshole", "assholes", "whore", "whores", "slut", "sluts", "dickhead", "mierda", "pendejo", "pendejos",
        "chingar", "chingada", "cabrón", "cabrones", "putain", "enculé", "hurensohn", "fotze", "caralho",
    ];
    line.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| WORDS.contains(&word) || word.starts_with("fuck") || word.starts_with("motherfuck"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Listed = Listed { explicit: false, clean: false };
    const EXPLICIT: Listed = Listed { explicit: true, clean: false };
    const CLEAN: Listed = Listed { explicit: false, clean: true };
    const BOTH: Listed = Listed { explicit: true, clean: true };

    #[test]
    fn the_clean_one_of_two_is_never_marked() {
        for swears in [false, true] {
            // A song whose twin has the badge.
            assert!(!decide(false, EXPLICIT, EXPLICIT, swears));
            assert!(!decide(false, BOTH, NONE, swears));
            // A video that could be of either.
            assert!(!decide(true, BOTH, EXPLICIT, swears));
            assert!(!decide(true, EXPLICIT, BOTH, swears));
            assert!(!decide(false, NONE, BOTH, swears));
            assert!(!decide(false, NONE, CLEAN, swears));
        }
    }

    #[test]
    fn a_missing_badge_is_put_back() {
        assert!(decide(true, EXPLICIT, EXPLICIT, false));
        assert!(decide(false, NONE, EXPLICIT, false));
        assert!(decide(false, CLEAN, EXPLICIT, false));
        assert!(decide(false, NONE, NONE, true));
        assert!(!decide(false, NONE, NONE, false));
    }

    #[test]
    fn a_title_can_say_so_itself() {
        assert_eq!(title_says("Humble (Clean)"), Some(false));
        assert_eq!(title_says("I Wanna Love You (Explicit) [Radio Edit]"), Some(false));
        assert_eq!(title_says("Low (Official Video) [Explicit]"), Some(true));
        assert_eq!(title_says("Kendrick Lamar | Humble | clean"), Some(false));
        assert_eq!(title_says("Travis Scott - SICKO MODE (Clean - Lyrics) ft. Drake"), Some(false));
        assert_eq!(title_says("Clean Bandit - Rather Be"), None);
        assert_eq!(title_says("Explicit"), None);
    }

    #[test]
    fn only_strong_words_count() {
        assert!(swears("What the FUCK's up"));
        assert!(swears("ain't sayin' shit, homie"));
        assert!(!swears("Damn, what the hell"));
        assert!(!swears("Scunthorpe, class, Dick Van Dyke"));
    }

    /// What a playlist's songs come out as: `EXPLICIT_LIST=VL… cargo test
    /// -p tonearm-core --lib explicit::tests::live -- --ignored --nocapture`
    #[test]
    #[ignore = "asks YouTube Music and Deezer"]
    fn live() {
        let client = Client::public();
        for list in std::env::var("EXPLICIT_LIST").unwrap_or_default().split(',') {
            let page = client.browse(list, None).unwrap();
            println!("== {}", page.title);
            for item in page.shelves.iter().flat_map(|s| &s.items).take(60) {
                let Some(id) = item.video_id.as_deref() else { continue };
                let song = song_of(item, id);
                let deezer = on_deezer(&song);
                let answer = if item.explicit { Ok(true) } else { look_up(&client, &song, false) };
                let youtube = if deezer.as_ref().is_ok_and(|d| d.map_or(song.video, |d| d.explicit)) { on_youtube(&client, &song).ok() } else { None };
                println!(
                    "{} {:4} {:6} {} | {} | {deezer:?} {youtube:?}",
                    if item.explicit { "E " } else { "- " },
                    match answer { Ok(true) => "YES", Ok(false) => "no", Err(_) => "err" },
                    crate::song_marks::version(item), song.title, song.artist,
                );
                std::thread::sleep(PACE);
            }
        }
    }

    #[test]
    #[ignore = "asks YouTube Music and Deezer"]
    fn live_too_many_nights() {
        let client = Client::public();
        let song = |id: &str, title: &str, seconds: f32, video: bool| Song { id: id.into(), title: title.into(), artist: "Metro Boomin".into(), seconds, video };
        let chopped = "Too Many Nights (ChoppedNotSlopped) (feat. Don Toliver)";
        for seconds in [200.0, 0.0] {
            assert_eq!(look_up(&client, &song("8uoebWDLS10", chopped, seconds, true), false), Ok(true));
        }
        assert_eq!(look_up(&client, &song("T1yDdUs0uLg", "Too Many Nights (feat. Don Toliver)", 200.0, false), false), Ok(false));
    }

    #[test]
    fn deezer_counts_only_the_same_recording() {
        let song = Song { id: "x".into(), title: "HUMBLE.".into(), artist: "Kendrick Lamar".into(), seconds: 177.0, video: false };
        let row = |title: &str, artist: &str, secs: u32, code: u32| json!({"title": title, "artist": {"name": artist}, "duration": secs, "explicit_content_lyrics": code});
        assert_eq!(deezer_lists(&song, &[row("HUMBLE.", "Kendrick Lamar", 177, 1), row("HUMBLE.", "Lullaby Players", 177, 3)]), Some(EXPLICIT));
        assert_eq!(deezer_lists(&song, &[row("HUMBLE. (SKRILLEX REMIX)", "Kendrick Lamar", 176, 1), row("HUMBLE.", "Kendrick Lamar", 230, 1)]), None);
        assert_eq!(deezer_lists(&song, &[row("HUMBLE.", "Kendrick Lamar", 177, 1), row("HUMBLE.", "Kendrick Lamar", 177, 3)]), Some(BOTH));
    }
}
