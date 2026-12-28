//! Time synced lyrics.
//!
//! We ask a few public services, in this order, and stop at the first one
//! that has the track:
//!
//! 1. lrc.red, syllable timed TTML filed by ISRC
//! 2. BetterLyrics, the same kind of TTML matched on title and artist
//! 3. LRCLIB, whole line timings
//! 4. The captions a video's uploader wrote, whole line timings
//! 5. YouTube Music's own Lyrics tab, plain text
//!
//! A music video first gets its song's lyrics from 1 to 3, moved to fit the
//! video by matching the two by sound (`video_sync`), then its captions.
//!
//! LyricsPlus is another such service. Its community mirrors were down when
//! we built this, so it is not wired in yet.

use crate::innertube::{agent, Client};
use crate::kept::Kept;
use serde_json::Value;
use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const AGENT: &str = concat!("tonearm/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, PartialEq)]
pub struct Syllable {
    pub start: u32,
    pub end: u32,
    /// Ends with a space when the syllable closes a word.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub start: u32,
    pub end: u32,
    pub text: String,
    /// Empty when the source only times whole lines.
    pub syllables: Vec<Syllable>,
    /// Where the singer's lines sit: 0 left, 1 right, 2 centred for a group.
    pub align: u8,
    /// Backing vocals sung along with the line, without their brackets.
    pub background: Vec<Syllable>,
    pub background_text: String,
    /// Translations the source ships with the line, as language tag and
    /// text, such as ("en", "Hello").
    pub official: Vec<(String, String)>,
    /// The translation on show under the line. Empty for none.
    pub translation: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// False for plain text. Then every start and end is zero.
    pub synced: bool,
    pub source: &'static str,
}

/// A wait this long between synced lines gets the three interlude dots.
pub const GAP_MS: u32 = 5000;

/// A row down the lyrics, the same on both apps: a line (by number), or
/// the dots of a long wait from `start` to `end` before the line `next`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Line(usize),
    Gap { start: u32, end: u32, next: usize },
}

/// The rows for lyrics whose lines run from and to these times (in
/// milliseconds). Plain lyrics are only their lines.
pub fn rows_of(synced: bool, times: impl IntoIterator<Item = (u32, u32)>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut previous_end = 0u32;
    for (number, (start, end)) in times.into_iter().enumerate() {
        if synced && start > previous_end.saturating_add(GAP_MS) {
            rows.push(Row::Gap { start: previous_end, end: start, next: number });
        }
        rows.push(Row::Line(number));
        previous_end = end;
    }
    rows
}

impl Lyrics {
    /// See [`rows_of`].
    pub fn rows(&self) -> Vec<Row> {
        rows_of(self.synced, self.lines.iter().map(|l| (l.start, l.end)))
    }
}

pub struct Query<'a> {
    pub video_id: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub seconds: f32,
    /// A music video: its song's lyrics come first, moved to fit the video
    /// (an intro or a skit puts them out of step otherwise), then its own
    /// captions.
    pub video: bool,
}

/// Lyrics found this run, by video id: looked up ahead while the song before
/// plays, or for a song played again.
static FOUND: Kept<Lyrics> = Kept::new(40);
/// Machine translations made this run, by their lines and language.
static TRANSLATED: Kept<Vec<String>> = Kept::new(40);

/// The lyrics already found for a song, without asking anyone.
pub fn cached(video_id: &str) -> Option<Lyrics> {
    FOUND.get(video_id)
}

/// The song whose lyrics were last asked for to show. Better ones kept for
/// it meanwhile wait until it next comes on, so the lines on show never move.
static SHOWN: Mutex<String> = Mutex::new(String::new());

/// The song's lyrics, to show: those found already, those kept with its
/// download, or the first source's that has them. Blocks.
pub fn fetch(client: &Client, q: &Query) -> Option<Lyrics> {
    let last = std::mem::replace(&mut *SHOWN.lock().unwrap_or_else(PoisonError::into_inner), q.video_id.to_string());
    let found = find(client, q, last == q.video_id);
    if let Some(lyrics) = &found {
        crate::explicit::lyrics_came(q, &lyrics.lines);
    }
    found
}

/// As `fetch`, for a song not on yet, or not to show.
pub(crate) fn fetch_ahead(client: &Client, q: &Query) -> Option<Lyrics> {
    let on_show = *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) == q.video_id;
    find(client, q, on_show)
}

fn find(client: &Client, q: &Query, on_show: bool) -> Option<Lyrics> {
    if q.video_id.is_empty() {
        return look_up(client, q).ok().flatten();
    }
    if !on_show && crate::lyrics_saved::take_better(q.video_id) {
        FOUND.forget(q.video_id);
    }
    FOUND.get_or(q.video_id, || {
        let looked = match crate::offline::lyrics_song(q.video_id) {
            Some(song) => crate::lyrics_saved::fetch(client, q.video_id, song, q.seconds),
            None => look_up(client, q),
        };
        note(q.video_id, &looked);
        looked.ok().flatten()
    })
}

/// Songs whose lyrics weren't found because a source couldn't be reached.
static UNSURE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn note(video_id: &str, looked: &Result<Option<Lyrics>, Failed>) {
    let mut unsure = UNSURE.lock().unwrap_or_else(PoisonError::into_inner);
    if looked.is_err() {
        unsure.insert(video_id.to_string());
    } else {
        unsure.remove(video_id);
    }
}

/// Whether the last search for a song's lyrics couldn't ask every source, so
/// finding none doesn't mean it has none.
pub fn unsure(video_id: &str) -> bool {
    UNSURE.lock().unwrap_or_else(PoisonError::into_inner).contains(video_id)
}

/// The seconds to wait before each new search for the lyrics of an `unsure`
/// song on show.
pub const SEARCH_AGAIN: [u64; 3] = [5, 20, 60];

/// Gets the song up next's lyrics, and their translation where Settings ask
/// for one, so both are there when it starts. Blocks.
pub fn prepare(client: &Client, q: &Query) {
    let target = crate::settings::TRANSLATE_CHOICES[crate::settings::translate()];
    let Some(mut lyrics) = fetch_ahead(client, q).filter(|_| !target.is_empty()) else { return };
    let missing = official_translations(&mut lyrics.lines, target);
    translate_missing(&mut lyrics.lines, &missing, target);
}

/// Nothing was found, but not every source could be asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Failed;

/// What the sources are asked with, and whether one couldn't be reached.
struct Http {
    agent: ureq::Agent,
    trouble: Cell<bool>,
}

/// The song's lyrics from the sources, or None when nobody has any. Synced
/// ones also tell automix when someone sings (`vocals::learn`), so mixes
/// keep off it. Blocks.
pub(crate) fn look_up(client: &Client, q: &Query) -> Result<Option<Lyrics>, Failed> {
    let http = Http { agent: agent(Duration::from_secs(6)), trouble: Cell::new(false) };
    let found = fetch_from_sources(client, &http, q).filter(|found| !found.lines.is_empty());
    match &found {
        Some(lyrics) => crate::vocals::learn(q.video_id, lyrics),
        None if http.trouble.get() => return Err(Failed),
        None => {}
    }
    Ok(found)
}

fn fetch_from_sources(client: &Client, http: &Http, q: &Query) -> Option<Lyrics> {
    let wrap = |lines: Vec<Line>, source| Lyrics {
        lines,
        synced: true,
        source,
    };
    if q.video {
        if let Some(found) = video_lyrics(client, http, q) {
            return Some(found);
        }
        // A video with no song (a live set, a cover) can still be synced by
        // the captions its uploader wrote.
        if let Some(lines) = crate::captions::fetch(client, q.video_id) {
            return Some(wrap(lines, CAPTIONS));
        }
    }
    if let Some(lines) = lrc_red(http, q) {
        return Some(wrap(lines, "lrc.red"));
    }
    if let Some(lines) = better_lyrics(http, q) {
        return Some(wrap(lines, "BetterLyrics"));
    }
    if let Some(lines) = lrclib(http, q) {
        return Some(wrap(lines, "LRCLIB"));
    }
    // A video no service knows that YouTube Music files as a song can
    // still be synced by its captions.
    if !q.video {
        if let Some(lines) = crate::captions::fetch(client, q.video_id) {
            return Some(wrap(lines, CAPTIONS));
        }
    }
    let text = client.plain_lyrics(q.video_id).map_err(|_| http.trouble.set(true)).ok()??;
    let lines = text
        .lines()
        .map(|l| Line {
            text: l.trim().to_string(),
            ..Line::default()
        })
        .collect();
    Some(Lyrics {
        lines,
        synced: false,
        source: "YouTube Music",
    })
}

/// The source of lyrics from a video's own captions.
pub const CAPTIONS: &str = "YouTube captions";

/// Every source, in the order asked, those for a video's song first.
const SOURCES: [&str; 8] = [
    "lrc.red, timed to the video",
    "BetterLyrics, timed to the video",
    "LRCLIB, timed to the video",
    "lrc.red",
    "BetterLyrics",
    "LRCLIB",
    CAPTIONS,
    "YouTube Music",
];

/// The source `name` names, if it is one still asked.
pub(crate) fn source_named(name: &str) -> Option<&'static str> {
    SOURCES.into_iter().find(|source| *source == name)
}

fn by_word(lyrics: &Lyrics) -> bool {
    lyrics.lines.iter().any(|line| !line.syllables.is_empty())
}

/// Whether the times are surely the recording's own: a video's come from
/// its captions, or its song's moved to fit it.
fn in_step(lyrics: &Lyrics, video: bool) -> bool {
    !video || lyrics.source == CAPTIONS || lyrics.source.ends_with("timed to the video")
}

/// Whether `new` lyrics should take the place of `old` ones: timed over
/// plain, in step with the video, by the word over by the line, then the
/// source asked first.
pub(crate) fn better(new: &Lyrics, old: &Lyrics, video: bool) -> bool {
    let rank = |lyrics: &Lyrics| {
        let source = SOURCES.iter().position(|source| *source == lyrics.source);
        (lyrics.synced, in_step(lyrics, video), by_word(lyrics), Reverse(source.unwrap_or(SOURCES.len())))
    };
    rank(new) > rank(old)
}

/// Whether the sources are worth asking for better lyrics than these.
pub(crate) fn could_be_better(lyrics: &Lyrics, video: bool) -> bool {
    !(by_word(lyrics) && in_step(lyrics, video))
}

/// A music video's lyrics: its song's synced lyrics, moved to where the
/// video has each moment (`video_sync`). None when the video has no song,
/// the song no synced lyrics, or the two don't sound the same.
fn video_lyrics(client: &Client, http: &Http, q: &Query) -> Option<Lyrics> {
    let song = client.song_of_video(q.video_id, q.title, q.artist);
    let (song, seconds) = song.map_err(|_| http.trouble.set(true)).ok()??;
    let song_id = song.video_id.as_deref()?;
    let artist = crate::history::artist_of(&song);
    let sq = Query { video_id: song_id, title: &song.title, artist: &artist, seconds, video: false };
    let (lines, source) = lrc_red(http, &sq)
        .map(|l| (l, "lrc.red, timed to the video"))
        .or_else(|| better_lyrics(http, &sq).map(|l| (l, "BetterLyrics, timed to the video")))
        .or_else(|| lrclib(http, &sq).map(|l| (l, "LRCLIB, timed to the video")))?;
    let map = crate::video_sync::map(song_id, q.video_id)?;
    Some(Lyrics { lines: map.retime(lines), synced: true, source })
}

fn get(http: &Http, url: &str, query: &[(&str, &str)]) -> Option<String> {
    let mut request = http.agent.get(url).set("User-Agent", AGENT);
    for (key, value) in query {
        request = request.query(key, value);
    }
    let body = match request.call() {
        Ok(response) => response.into_string().ok(),
        // The source's way to say it doesn't have the song.
        Err(ureq::Error::Status(code, _)) if (400..500).contains(&code) && code != 408 && code != 429 => return None,
        Err(_) => None,
    };
    if body.is_none() {
        http.trouble.set(true);
    }
    body
}

// ---------------------------------------------------------------- lrc.red

fn lrc_red(http: &Http, q: &Query) -> Option<Vec<Line>> {
    let body = get(
        http,
        "https://lrc.red/search.json",
        &[("q", &format!("{} {}", without_credit(q.title), q.artist))],
    )?;
    let json: Value = serde_json::from_str(&body).ok()?;
    let hits = json.get("hits")?.as_array()?;
    let isrc = best_hit(hits, q)?;
    let ttml = get(http, &format!("https://lrc.red/s/{isrc}.ttml"), &[])?;
    Some(parse_ttml(&ttml)).filter(|l| !l.is_empty())
}

/// Lower case letters and digits only, single spaces.
fn normalized(s: &str) -> String {
    let spaced: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A title with no "(feat. Someone)": sources that list the song without it
/// don't find it with it.
fn without_credit(title: &str) -> String {
    let mut kept = title.to_string();
    let mut from = 0;
    while let Some(open) = kept[from..].find(['(', '[']).map(|at| from + at) {
        let Some(close) = kept[open..].find([')', ']']).map(|at| open + at) else { break };
        let first = kept[open + 1..close].split([' ', '.']).next().unwrap_or_default().to_lowercase();
        if matches!(first.as_str(), "feat" | "ft" | "featuring") {
            kept.replace_range(open..=close, "");
        } else {
            from = close + 1;
        }
    }
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if kept.is_empty() { title.to_string() } else { kept }
}

/// Splits "Song (Live) - 2011 Remaster" into "song" and its extras.
fn split_title(title: &str) -> (String, String) {
    let mut core = String::new();
    let mut extras = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth = (depth - 1).max(0);
                extras.push(' ');
            }
            _ if depth > 0 => extras.push(c),
            _ => core.push(c),
        }
    }
    if let Some((head, tail)) = core.split_once(" - ") {
        extras.push(' ');
        extras.push_str(tail);
        core = head.to_string();
    }
    (normalized(&core), normalized(&extras))
}

const VERSION_WORDS: [&str; 20] = [
    "live",
    "remix",
    "remixed",
    "mix",
    "acoustic",
    "unplugged",
    "instrumental",
    "karaoke",
    "cappella",
    "acapella",
    "demo",
    "edit",
    "version",
    "cover",
    "sped",
    "slowed",
    "reverb",
    "nightcore",
    "orchestral",
    "extended",
];

fn version_words(extras: &str) -> Vec<&str> {
    let mut words: Vec<&str> = extras
        .split(' ')
        .filter(|w| VERSION_WORDS.contains(w))
        .collect();
    words.sort_unstable();
    words.dedup();
    words
}

fn artists(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    let mut parts = vec![lower.as_str()];
    for separator in [
        ",", "&", ";", "/", " and ", " x ", " with ", " feat. ", " feat ", " ft. ", " ft ",
    ] {
        parts = parts.into_iter().flat_map(|p| p.split(separator)).collect();
    }
    parts
        .into_iter()
        .map(normalized)
        .filter(|p| !p.is_empty())
        .collect()
}

/// The ISRC of the hit that is surely this recording. Wrong words scrolling
/// in time with the right song are worse than no words, so every test must
/// pass: same title, same version words, a shared artist, close in length.
fn best_hit(hits: &[Value], q: &Query) -> Option<String> {
    let (title, extras) = split_title(q.title);
    let version = version_words(&extras);
    let wanted = artists(q.artist);
    let field = |hit: &Value, key: &str| {
        hit.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    hits.iter()
        .filter_map(|hit| {
            let (hit_title, hit_extras) = split_title(&field(hit, "title"));
            let isrc = field(hit, "isrc");
            let valid = isrc.len() == 12
                && isrc
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            let shared = wanted.is_empty()
                || artists(&field(hit, "artist"))
                    .iter()
                    .any(|a| wanted.contains(a));
            let distance = match hit.get("duration").and_then(Value::as_f64) {
                Some(d) if q.seconds > 0.0 => (d as f32 - q.seconds).abs(),
                _ => 0.0,
            };
            let same = hit_title == title && version_words(&hit_extras) == version;
            (valid && same && shared && distance <= 3.0).then_some((distance, isrc))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, isrc)| isrc)
}

// ----------------------------------------------------------- BetterLyrics

fn better_lyrics(http: &Http, q: &Query) -> Option<Vec<Line>> {
    let plain = without_credit(q.title);
    better_lyrics_as(http, q, &plain).or_else(|| if plain == q.title { None } else { better_lyrics_as(http, q, q.title) })
}

fn better_lyrics_as(http: &Http, q: &Query, title: &str) -> Option<Vec<Line>> {
    let seconds = (q.seconds as u32).to_string();
    let mut query = vec![("s", title), ("a", q.artist)];
    if q.seconds > 0.0 {
        query.push(("d", &seconds));
    }
    let body = get(http, "https://lyrics-api.boidu.dev/getLyrics", &query)?;
    let json: Value = serde_json::from_str(&body).ok()?;
    Some(parse_ttml(json.get("ttml")?.as_str()?)).filter(|l| !l.is_empty())
}

// ----------------------------------------------------------------- LRCLIB

fn lrclib(http: &Http, q: &Query) -> Option<Vec<Line>> {
    let plain = without_credit(q.title);
    lrclib_as(http, q, q.title).or_else(|| if plain == q.title { None } else { lrclib_as(http, q, &plain) })
}

fn lrclib_as(http: &Http, q: &Query, title: &str) -> Option<Vec<Line>> {
    let seconds = (q.seconds as u32).to_string();
    let mut query = vec![("track_name", title), ("artist_name", q.artist)];
    if q.seconds > 0.0 {
        query.push(("duration", &seconds));
    }
    let body = get(http, "https://lrclib.net/api/get", &query)?;
    let json: Value = serde_json::from_str(&body).ok()?;
    Some(parse_lrc(json.get("syncedLyrics")?.as_str()?)).filter(|l| !l.is_empty())
}

pub fn parse_lrc(lrc: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = lrc
        .lines()
        .filter_map(|raw| {
            let rest = raw.trim().strip_prefix('[')?;
            let (stamp, text) = rest.split_once(']')?;
            let start = parse_time(stamp)?;
            Some(Line {
                start,
                end: 0,
                text: text.trim().to_string(),
                ..Line::default()
            })
        })
        .collect();
    lines.sort_by_key(|l| l.start);
    close_lines(&mut lines);
    lines.retain(|l| !l.text.is_empty());
    lines
}

/// A line with no end of its own lasts until the next one starts.
fn close_lines(lines: &mut [Line]) {
    for i in 0..lines.len() {
        if lines[i].end <= lines[i].start {
            lines[i].end = lines
                .get(i + 1)
                .map(|n| n.start)
                .unwrap_or(lines[i].start + 5000);
        }
    }
}

// ------------------------------------------------------------ translation

/// Whether two language tags name the same language: "en" and "en-GB" do,
/// "zh-CN" and "zh-TW" do not.
pub fn same_language(a: &str, b: &str) -> bool {
    let a = a.to_ascii_lowercase().replace('_', "-");
    let b = b.to_ascii_lowercase().replace('_', "-");
    let chinese = |t: &str| match t {
        "zh-tw" | "zh-hk" | "zh-hant" | "zh-mo" => "zh-hant",
        t if t.starts_with("zh") => "zh-hans",
        _ => "",
    };
    if a.starts_with("zh") && b.starts_with("zh") {
        return chinese(&a) == chinese(&b);
    }
    a.split('-').next() == b.split('-').next()
}

/// Puts each line's own translation into `target` under it, as both apps
/// show them: the lyrics' official translation in that language when they
/// have one, and nothing where it is the line itself. Gives the lines that
/// have none, for `translate` to fill. An empty `target` takes every
/// translation away.
pub fn official_translations(lines: &mut [Line], target: &str) -> Vec<usize> {
    let mut missing = Vec::new();
    for (index, line) in lines.iter_mut().enumerate() {
        if target.is_empty() {
            line.translation.clear();
            continue;
        }
        let official = line
            .official
            .iter()
            .find(|(lang, _)| same_language(lang, target))
            .map(|(_, text)| text.clone());
        line.translation = match official {
            Some(text) if text != line.text => text,
            Some(_) => String::new(),
            None => {
                missing.push(index);
                String::new()
            }
        };
    }
    missing
}

/// Fills the lines `missing` (from `official_translations`) with machine
/// translations into `target`. False when none could be had. Blocks.
pub fn translate_missing(lines: &mut [Line], missing: &[usize], target: &str) -> bool {
    fill_missing(lines, missing, |texts| translate(texts, target))
}

/// As `translate_missing`, from translations already made. Doesn't block.
pub fn translate_known(lines: &mut [Line], missing: &[usize], target: &str) -> bool {
    fill_missing(lines, missing, |texts| TRANSLATED.get(&translation_key(texts, target)))
}

fn translation_key(texts: &[String], target: &str) -> String {
    format!("{target}\n{}", texts.join("\n"))
}

fn fill_missing(lines: &mut [Line], missing: &[usize], translate: impl Fn(&[String]) -> Option<Vec<String>>) -> bool {
    let texts: Vec<String> = missing.iter().filter_map(|&i| lines.get(i)).map(|l| l.text.clone()).collect();
    if texts.is_empty() {
        return false;
    }
    let Some(translated) = translate(&texts) else {
        return false;
    };
    for (&index, text) in missing.iter().zip(translated) {
        if let Some(line) = lines.get_mut(index) {
            line.translation = text;
        }
    }
    true
}

/// The lines with no translation of their own into `target`.
fn untranslated(lines: &[Line], target: &str) -> Vec<String> {
    let mut lines = lines.to_vec();
    let missing = official_translations(&mut lines, target);
    missing.into_iter().map(|i| std::mem::take(&mut lines[i].text)).collect()
}

/// The machine translations `translate_missing` would fill in, to keep with
/// a download. None unless every line's could be had. Blocks.
pub(crate) fn whole_translation(lines: &[Line], target: &str) -> Option<Vec<String>> {
    let texts = untranslated(lines, target);
    if texts.is_empty() {
        return Some(texts);
    }
    if let Some(known) = TRANSLATED.get(&translation_key(&texts, target)) {
        return Some(known);
    }
    ask_translate(&texts, target).filter(|(_, whole)| *whole).map(|(translated, _)| translated)
}

/// Has the translations from an earlier `whole_translation` of the same
/// lines at hand for `translate_missing` and `translate_known`.
pub(crate) fn know_translation(lines: &[Line], target: &str, translated: &[String]) {
    let texts = untranslated(lines, target);
    if !texts.is_empty() && texts.len() == translated.len() {
        TRANSLATED.get_or(&translation_key(&texts, target), || Some(translated.to_vec()));
    }
}

/// Machine translations of `lines` into the language `target`, one per
/// line, from the Google Translate endpoint Chrome's translate extension
/// uses. (The better known `translate_a/single?client=gtx` one turns a
/// computer away for a while after a few requests.) A line comes back
/// empty when it could not be translated, or was already in that language.
pub fn translate(lines: &[String], target: &str) -> Option<Vec<String>> {
    // Kept only when every line was had, so the rest are asked for again.
    let mut part = None;
    let all = TRANSLATED.get_or(&translation_key(lines, target), || {
        let (translated, whole) = ask_translate(lines, target)?;
        if whole {
            return Some(translated);
        }
        part = Some(translated);
        None
    });
    all.or(part)
}

/// The translations, and whether every batch of lines was answered.
fn ask_translate(lines: &[String], target: &str) -> Option<(Vec<String>, bool)> {
    let http = agent(Duration::from_secs(10));
    let mut out = Vec::with_capacity(lines.len());
    let (mut any, mut whole) = (false, true);
    // Lines go a batch at a time, each its own `q`, keeping the address
    // short enough once Hangul and kana are escaped.
    let mut start = 0;
    while start < lines.len() {
        let mut end = start;
        let mut size = 0;
        while end < lines.len() && (end == start || size + lines[end].len() < 1200) {
            size += lines[end].len();
            end += 1;
        }
        let batch = &lines[start..end];
        match translate_batch(&http, batch, target) {
            Some(done) => {
                any = true;
                out.extend(done);
            }
            None => {
                whole = false;
                out.extend(batch.iter().map(|_| (String::new(), String::new())));
            }
        }
        start = end;
    }
    any.then(|| (shown_translations(lines, &out, target), whole))
}

/// What to show of `translated` ([translation, detected language], one per
/// line) under `lines`. Words already in `target`, such as an English
/// chorus, need no second copy; nor does a song mostly in it already,
/// where a short line guessed as another language ("Stare into") would
/// otherwise show a wrong translation ("Stay in").
fn shown_translations(lines: &[String], translated: &[(String, String)], target: &str) -> Vec<String> {
    let guessed: Vec<&str> = translated.iter().map(|(_, lang)| lang.as_str()).filter(|lang| !lang.is_empty()).collect();
    let native = guessed.iter().filter(|lang| same_language(lang, target)).count();
    let song_native = native * 2 > guessed.len();
    translated
        .iter()
        .zip(lines)
        .map(|((text, lang), line)| {
            if song_native || same_language(lang, target) || normalized(text) == normalized(line) {
                String::new()
            } else {
                text.trim().to_string()
            }
        })
        .collect()
}

fn translate_batch(http: &ureq::Agent, lines: &[String], target: &str) -> Option<Vec<(String, String)>> {
    let mut request = http
        .get("https://clients5.google.com/translate_a/t")
        .set("User-Agent", AGENT)
        .query("client", "dict-chrome-ex")
        .query("sl", "auto")
        .query("tl", target);
    for line in lines {
        request = request.query("q", line);
    }
    let response = request
        .call()
        .map_err(|e| eprintln!("lyrics: translating failed: {e}"))
        .ok()?;
    let json: Value = serde_json::from_str(&response.into_string().ok()?).ok()?;
    // One entry per line: [translation, detected language], or just the
    // translation when there is a single line.
    let entries: Vec<Value> = match json {
        Value::Array(entries) => entries,
        single => vec![single],
    };
    if entries.len() != lines.len() {
        return None;
    }
    Some(
        entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => (text.clone(), String::new()),
                entry => (
                    entry.get(0).and_then(Value::as_str).unwrap_or("").to_string(),
                    entry.get(1).and_then(Value::as_str).unwrap_or("").to_string(),
                ),
            })
            .collect(),
    )
}

// ------------------------------------------------------------------- TTML

/// "1:02:03.5", "1:23.456" and "12.3" all mean a time. Returns milliseconds.
pub fn parse_time(s: &str) -> Option<u32> {
    let mut seconds = 0f64;
    for part in s.trim().trim_end_matches('s').split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some((seconds * 1000.0).round() as u32)
}

fn times(node: roxmltree::Node) -> Option<(u32, u32)> {
    Some((
        parse_time(node.attribute("begin")?)?,
        parse_time(node.attribute("end")?)?,
    ))
}

fn has_timed_child(node: roxmltree::Node) -> bool {
    node.descendants()
        .skip(1)
        .any(|d| d.attribute("begin").is_some())
}

/// Gathers the timed syllables under `node` into `out`, and backing vocals
/// into `bg`.
fn collect(node: roxmltree::Node, out: &mut Vec<Syllable>, bg: &mut Vec<Syllable>) {
    for child in node.children() {
        if child.is_text() {
            let text = child.text().unwrap_or("");
            match out.last_mut() {
                // White space between two spans is the word boundary.
                Some(last) if text.trim().is_empty() => {
                    if !text.is_empty() && !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                _ => {}
            }
        } else if child.is_element() {
            let role = child
                .attributes()
                .find(|a| a.name() == "role")
                .map(|a| a.value())
                .unwrap_or("");
            if role == "x-translation" || role == "x-roman" {
                continue;
            }
            if role == "x-bg" {
                if let Some(last) = out.last_mut() {
                    if !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                if let Some(last) = bg.last_mut() {
                    if !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                let mut nested = Vec::new();
                collect(child, bg, &mut nested);
                bg.append(&mut nested);
                continue;
            }
            match times(child) {
                Some((start, end)) if !has_timed_child(child) => {
                    let text: String = child
                        .descendants()
                        .filter_map(|d| d.text().filter(|_| d.is_text()))
                        .collect();
                    if !text.is_empty() {
                        out.push(Syllable { start, end, text });
                    }
                }
                _ => {
                    if let Some(last) = out.last_mut() {
                        if !last.text.ends_with(' ') {
                            last.text.push(' ');
                        }
                    }
                    collect(child, out, bg);
                }
            }
        }
    }
}

/// Takes the brackets off backing vocals, as they show apart from the line
/// anyway, and gives their text.
fn unbracket(syllables: &mut Vec<Syllable>) -> String {
    if let Some(first) = syllables.first_mut() {
        if let Some(rest) = first.text.strip_prefix('(') {
            first.text = rest.to_string();
        }
    }
    if let Some(last) = syllables.last_mut() {
        let trimmed = last.text.trim_end();
        last.text = trimmed.strip_suffix(')').unwrap_or(trimmed).to_string();
    }
    syllables.retain(|s| !s.text.trim().is_empty());
    syllables.iter().map(|s| s.text.as_str()).collect::<String>().trim().to_string()
}

pub fn parse_ttml(ttml: &str) -> Vec<Line> {
    let Ok(doc) = roxmltree::Document::parse(ttml) else {
        return Vec::new();
    };
    let attr = |n: roxmltree::Node, name: &str| -> Option<String> {
        n.attributes().find(|a| a.name() == name).map(|a| a.value().to_string())
    };
    // Groups of singers, such as everyone at once, sing from the middle.
    let groups: Vec<String> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "agent" && attr(*n, "type").as_deref() == Some("group"))
        .filter_map(|n| attr(n, "id"))
        .collect();
    let all_text = |n: roxmltree::Node| -> String {
        let text: String = n
            .descendants()
            .filter_map(|d| d.text().filter(|_| d.is_text()))
            .collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    // Apple's translations sit in the head, each keyed to a line:
    // <translation xml:lang="en"><text for="L1">…</text></translation>
    let mut keyed: Vec<(String, String, String)> = Vec::new();
    for translation in doc.descendants().filter(|n| n.tag_name().name() == "translation") {
        let Some(lang) = attr(translation, "lang") else { continue };
        for text in translation.children().filter(|n| n.tag_name().name() == "text") {
            if let Some(key) = attr(text, "for") {
                keyed.push((key, lang.clone(), all_text(text)));
            }
        }
    }
    // Singers take turns left and right, in the order they first sing.
    let mut singers: Vec<String> = Vec::new();
    let mut lines = Vec::new();
    for p in doc.descendants().filter(|n| n.has_tag_name("p")) {
        let mut official: Vec<(String, String)> = Vec::new();
        if let Some(key) = attr(p, "key") {
            for (_, lang, text) in keyed.iter().filter(|(k, _, _)| *k == key) {
                official.push((lang.clone(), text.clone()));
            }
        }
        // Others put the translation in the line itself.
        for span in p.descendants().filter(|n| attr(*n, "role").as_deref() == Some("x-translation")) {
            let lang = attr(span, "lang").unwrap_or_default();
            official.push((lang, all_text(span)));
        }
        official.retain(|(_, text)| !text.is_empty());
        let mut syllables = Vec::new();
        let mut background = Vec::new();
        collect(p, &mut syllables, &mut background);
        // A line of nothing but backing vocals is sung as the line.
        if syllables.is_empty() && !background.is_empty() {
            syllables = std::mem::take(&mut background);
        }
        let span = times(p);
        if let Some(last) = syllables.last_mut() {
            last.text = last.text.trim_end().to_string();
        }
        let background_text = unbracket(&mut background);
        let agent = p.ancestors().find_map(|n| attr(n, "agent"));
        let align = match agent {
            Some(id) if groups.contains(&id) || id == "v1000" => 2,
            Some(id) => {
                let index = singers.iter().position(|s| *s == id).unwrap_or_else(|| {
                    singers.push(id);
                    singers.len() - 1
                });
                (index % 2) as u8
            }
            None => 0,
        };
        let line = if syllables.is_empty() {
            let aside = |d: roxmltree::Node| {
                d.ancestors().any(|a| {
                    matches!(attr(a, "role").as_deref(), Some("x-translation" | "x-roman"))
                })
            };
            let text: String = p
                .descendants()
                .filter(|d| d.is_text() && !aside(*d))
                .filter_map(|d| d.text())
                .collect();
            let Some((start, end)) = span else { continue };
            Line {
                start,
                end,
                text: text.trim().to_string(),
                syllables,
                align,
                official,
                ..Line::default()
            }
        } else {
            let start = span
                .map(|s| s.0)
                .unwrap_or(u32::MAX)
                .min(syllables[0].start);
            let end = span
                .map(|s| s.1)
                .unwrap_or(0)
                .max(syllables.iter().chain(&background).map(|s| s.end).max().unwrap_or(0));
            let text = syllables.iter().map(|s| s.text.as_str()).collect();
            Line {
                start,
                end,
                text,
                syllables,
                align,
                background,
                background_text,
                official,
                translation: String::new(),
            }
        };
        if !line.text.is_empty() {
            lines.push(line);
        }
    }
    lines.sort_by_key(|l| l.start);
    close_lines(&mut lines);
    lengthen_clipped_ends(&mut lines);
    lines
}

/// Some syllable timed lyrics end each line's last syllable a few
/// hundredths of a second after it starts, though it is sung for a second
/// or more, so its fill jumped full at once. A last syllable shorter than
/// a tenth of a second is given the line's usual syllable length instead,
/// between 0.4 and 1.2 seconds, never running into the next line.
fn lengthen_clipped_ends(lines: &mut [Line]) {
    for i in 0..lines.len() {
        let next = lines.get(i + 1).map(|n| n.start);
        let line = &mut lines[i];
        let count = line.syllables.len();
        let Some(last) = line.syllables.last() else { continue };
        if last.end.saturating_sub(last.start) >= 100 {
            continue;
        }
        let usual = if count > 1 {
            line.syllables[..count - 1].iter().map(|s| s.end.saturating_sub(s.start)).sum::<u32>() / (count - 1) as u32
        } else {
            0
        };
        let start = last.start;
        let mut end = start + usual.clamp(400, 1200);
        if let Some(next) = next {
            end = end.min(next.max(last.end));
        }
        if end > last.end {
            line.syllables[count - 1].end = end;
            line.end = line.end.max(end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_search_is_not_a_song_without_lyrics() {
        note("unsure-test", &Err(Failed));
        assert!(unsure("unsure-test"));
        note("unsure-test", &Ok(None));
        assert!(!unsure("unsure-test"));
    }

    #[test]
    fn a_long_wait_gets_the_interlude_dots() {
        let times = [(6000, 8000), (9000, 12000), (17001, 19000)];
        assert_eq!(
            rows_of(true, times),
            vec![
                Row::Gap { start: 0, end: 6000, next: 0 },
                Row::Line(0),
                Row::Line(1),
                Row::Gap { start: 12000, end: 17001, next: 2 },
                Row::Line(2),
            ]
        );
        // Exactly the wait is not long enough, and plain lyrics never wait.
        assert_eq!(rows_of(true, [(5000, 6000)]), vec![Row::Line(0)]);
        assert_eq!(rows_of(false, [(0, 0), (0, 0)]), vec![Row::Line(0), Row::Line(1)]);
    }

    const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body>
      <div><p begin="1:03.354" end="1:04.701" ttm:agent="v1"><span begin="1:03.354" end="1:03.757">One</span> <span begin="1:03.757" end="1:04.207">more</span> <span begin="1:04.207" end="1:04.701">time</span></p>
      <p begin="1:04.710" end="1:06.819"><span begin="1:04.710" end="1:04.942">cel</span><span begin="1:04.942" end="1:05.409">e</span><span begin="1:05.409" end="1:06.819">brate</span>
        <span ttm:role="x-bg"><span begin="1:06.0" end="1:06.5">(oh)</span></span></p></div></body></tt>"#;

    #[test]
    fn a_clipped_last_syllable_is_given_room_to_fill() {
        let syllable = |start, end, text: &str| Syllable { start, end, text: text.to_string() };
        // Not For Radio's Magnet, from lrc.red: the last "far" lasts 20 ms.
        let mut lines = vec![
            Line {
                start: 30416,
                end: 33896,
                text: "So far away, so far".into(),
                syllables: vec![
                    syllable(30416, 31051, "So "),
                    syllable(31051, 31495, "far "),
                    syllable(31495, 33155, "away, "),
                    syllable(33155, 33876, "so "),
                    syllable(33876, 33896, "far"),
                ],
                ..Line::default()
            },
            Line { start: 34200, end: 36000, text: "Next".into(), ..Line::default() },
        ];
        lengthen_clipped_ends(&mut lines);
        // The usual 865 ms would run into the next line, so it stops there.
        assert_eq!(lines[0].syllables[4].end, 34200);
        assert_eq!(lines[0].end, 34200);
        // A syllable that already has its length is left alone.
        let before = lines[0].syllables[3].clone();
        lengthen_clipped_ends(&mut lines);
        assert_eq!(lines[0].syllables[3], before);
    }

    #[test]
    fn ttml_keeps_word_boundaries_and_syllable_times() {
        let lines = parse_ttml(TTML);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "One more time");
        assert_eq!(
            lines[0].syllables[1],
            Syllable {
                start: 63757,
                end: 64207,
                text: "more ".into()
            }
        );
        assert_eq!(lines[1].text, "celebrate");
        assert_eq!(lines[1].syllables.len(), 3);
        assert_eq!(lines[1].background_text, "oh");
        assert_eq!(lines[1].background[0].start, 66000);
        assert_eq!(lines[1].end, 66819);
    }

    #[test]
    fn singers_take_sides_and_groups_sit_in_the_middle() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
          <head><metadata><ttm:agent type="person" xml:id="v1"/><ttm:agent type="person" xml:id="v2"/><ttm:agent type="group" xml:id="v3"/></metadata></head>
          <body><div>
            <p begin="1.0" end="2.0" ttm:agent="v1">first</p>
            <p begin="2.0" end="3.0" ttm:agent="v2">second</p>
            <p begin="3.0" end="4.0" ttm:agent="v3">both</p>
            <p begin="4.0" end="5.0" ttm:agent="v1">first again</p>
          </div></body></tt>"#;
        let aligns: Vec<u8> = parse_ttml(ttml).iter().map(|l| l.align).collect();
        assert_eq!(aligns, [0, 1, 2, 0]);
    }

    #[test]
    fn a_kept_translation_shows_without_asking() {
        let line = |text: &str| Line { text: text.into(), ..Line::default() };
        let mut lines = vec![line("kept uno"), line("kept dos")];
        lines[0].official = vec![("en".into(), "one".into())];
        know_translation(&lines, "en", &["two".to_string()]);
        assert_eq!(whole_translation(&lines, "en"), Some(vec!["two".to_string()]));
        let missing = official_translations(&mut lines, "en");
        assert!(translate_known(&mut lines, &missing, "en"));
        assert_eq!((lines[0].translation.as_str(), lines[1].translation.as_str()), ("one", "two"));
    }

    #[test]
    fn a_song_mostly_in_the_language_shows_no_translations() {
        let lines: Vec<String> = ["Stare into", "Emptiness", "Turned to miss"].map(String::from).to_vec();
        let guessed = |pairs: &[(&str, &str)]| pairs.iter().map(|(t, l)| (t.to_string(), l.to_string())).collect::<Vec<_>>();
        let english = guessed(&[("Stay in", "nl"), ("Emptiness", "en"), ("Turned to miss", "en")]);
        assert_eq!(shown_translations(&lines, &english, "en"), ["", "", ""]);
        let korean: Vec<String> = ["사랑해", "보고 싶어", "Baby"].map(String::from).to_vec();
        let mostly_korean = guessed(&[("I love you", "ko"), ("I miss you", "ko"), ("Baby", "en")]);
        assert_eq!(shown_translations(&korean, &mostly_korean, "en"), ["I love you", "I miss you", ""]);
    }

    #[test]
    fn translations_come_from_the_head_or_the_line() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
          <head><metadata><iTunesMetadata xmlns="http://music.apple.com/lyric-ttml-internal"><translations>
            <translation type="subtitle" xml:lang="en"><text for="L1">My world at last</text></translation>
          </translations></iTunesMetadata></metadata></head>
          <body><div>
            <p begin="1.0" end="2.0" itunes:key="L1"><span begin="1.0" end="1.5">비로소</span> <span begin="1.5" end="2.0">내 세상</span></p>
            <p begin="2.0" end="3.0">안녕<span ttm:role="x-translation" xml:lang="en">Hello</span></p>
          </div></body></tt>"#;
        let lines = parse_ttml(ttml);
        assert_eq!(lines[0].official, [("en".to_string(), "My world at last".to_string())]);
        assert_eq!(lines[1].text, "안녕");
        assert_eq!(lines[1].official, [("en".to_string(), "Hello".to_string())]);
    }

    #[test]
    fn lrc_lines_end_where_the_next_one_starts() {
        let lines = parse_lrc("[00:10.00] first\n[00:12.50] second\n");
        assert_eq!((lines[0].start, lines[0].end), (10_000, 12_500));
        assert_eq!(lines[1].text, "second");
    }

    #[test]
    fn a_featuring_credit_is_left_out_of_the_search() {
        assert_eq!(without_credit("Too Many Nights (feat. Don Toliver)"), "Too Many Nights");
        assert_eq!(without_credit("Umbrella [ft. JAY-Z] (Live)"), "Umbrella (Live)");
        assert_eq!(without_credit("Song (Live) (Featuring Someone)"), "Song (Live)");
        assert_eq!(without_credit("Feature (Part 2"), "Feature (Part 2");
        assert_eq!(without_credit("(feat. X)"), "(feat. X)");
    }

    #[test]
    #[ignore = "asks the lyrics sources"]
    fn live_a_credited_song_gets_its_own_words() {
        let q = Query { video_id: "CmSRd6S9Gx4", title: "Too Many Nights (feat. Don Toliver)", artist: "Metro Boomin & Future", seconds: 200.0, video: false };
        let found = look_up(&Client::public(), &q).unwrap().unwrap();
        println!("{} {:?}", found.source, found.lines.iter().take(8).map(|l| &l.text).collect::<Vec<_>>());
        assert!(by_word(&found) && !found.lines.iter().any(|l| l.text.contains("--") || l.text.contains('–')));
    }

    #[test]
    fn search_hits_must_be_the_same_recording() {
        let hits: Vec<Value> = serde_json::from_str(
            r#"[{"isrc":"GBDUW0000054","title":"One More Time (Short Radio Edit)","artist":"Daft Punk","duration":235.4},
                {"isrc":"GBDUW0000053","title":"One More Time","artist":"Daft Punk","duration":320.3}]"#,
        )
        .unwrap();
        let q = Query {
            video_id: "",
            title: "One More Time",
            artist: "Daft Punk",
            seconds: 321.0,
            video: false,
        };
        assert_eq!(best_hit(&hits, &q).as_deref(), Some("GBDUW0000053"));
        let live = Query {
            title: "One More Time (Live)",
            ..q
        };
        assert_eq!(best_hit(&hits, &live), None);
    }
}
