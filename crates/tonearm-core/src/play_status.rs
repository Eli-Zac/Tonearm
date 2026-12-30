//! The line under Now playing's seek bar, the same in both apps: Buffering
//! while the song opens, Switching source while it waits for another one,
//! Mixing, what a mix waits on, and otherwise the quality it plays at.
//!
//! The Status line page's switches (`settings::DEV_STATUS`) add a second line about where
//! the song comes from, which the download and the resolver report here.

use crate::resolver::{format_of, quality_label};
use crate::settings::{dev_status, dev_status_all, DevStatus};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a note about an error or a switch stays on the second line.
const NOTE_FOR: Duration = Duration::from_secs(8);
/// How long each percent loaded shows for, so a song that arrives at once is
/// still counted through.
const PER_PERCENT: Duration = Duration::from_millis(20);
/// Links and songs remembered, newest last.
const KEPT: usize = 64;

/// A stream link given out for a song, and how much of its file is here.
struct Link {
    url: String,
    id: String,
    source: &'static str,
    loaded: u64,
    total: u64,
    /// The percentage the line has counted to, and when.
    counted: Option<(u64, Instant)>,
}

impl Link {
    /// The next percentage to show, on the way to what has loaded. A song all
    /// here before it was first looked at has nothing to count.
    fn count(&mut self, now: Instant) -> u64 {
        let loaded = (self.loaded * 100).checked_div(self.total).unwrap_or(0);
        let (was, at) = self.counted.unwrap_or((if loaded < 100 { 0 } else { 100 }, now));
        let steps = (now.duration_since(at).as_millis() / PER_PERCENT.as_millis()) as u32;
        let next = was + u64::from(steps);
        self.counted = Some(if next < loaded { (next, at + PER_PERCENT * steps) } else { (loaded, now) });
        next.min(loaded)
    }
}

/// What happened to a song's stream, for a few seconds after.
#[derive(Clone, Debug, PartialEq)]
enum Note {
    /// The source that failed, and how.
    Trouble(String, String),
    /// What the song played from before, and its format if that changed.
    Switched(String),
}

/// Where a song plays from, which a device also tells its remotes.
#[derive(Debug, PartialEq)]
struct Origin {
    source: String,
    note: Option<Note>,
}

impl Origin {
    /// The second line, with how much has loaded where that is known. News has
    /// it alone, short enough for a phone.
    fn line(&self, loaded: Option<u64>, on: impl Fn(DevStatus) -> bool) -> String {
        let source = &self.source;
        match &self.note {
            Some(Note::Trouble(failed, what)) if on(DevStatus::Errors) => return format!("{failed} {what}").trim().to_string(),
            Some(Note::Switched(was)) if on(DevStatus::Switches) => return format!("Switched from {was}"),
            _ => {}
        }
        let progress = loaded.filter(|_| on(DevStatus::Progress)).map(|percent| format!("Loaded: {percent}%"));
        let named = (on(DevStatus::Source) && !source.is_empty()).then(|| format!("Stream: {source}"));
        let parts: Vec<String> = named.into_iter().chain(progress).collect();
        if parts.is_empty() { "Stream stable".into() } else { parts.join(" • ") }
    }

    fn to_json(&self) -> Value {
        match &self.note {
            Some(Note::Trouble(failed, what)) => json!({ "source": self.source, "failed": failed, "trouble": what }),
            Some(Note::Switched(was)) => json!({ "source": self.source, "switched": was }),
            None => json!({ "source": self.source }),
        }
    }

    fn from_json(said: &Value) -> Option<Origin> {
        let text = |key: &str| said[key].as_str().map(str::to_string);
        let trouble = text("failed").zip(text("trouble")).map(|(failed, what)| Note::Trouble(failed, what));
        Some(Origin { source: text("source")?, note: trouble.or_else(|| text("switched").map(Note::Switched)) })
    }
}

/// The second line of a song with no source yet, unless one is being found.
const NO_SOURCE: &str = "Source selected on playback";

/// A song handed to the player, and the link it plays from.
struct Song {
    id: String,
    /// Empty for one that plays from a file here.
    url: String,
    /// How far along finding it another source is, in percent.
    switching: Option<u8>,
    /// Its sound has run out until more of it comes.
    starved: bool,
    note: Option<(Note, Instant)>,
}

struct Streams {
    links: VecDeque<Link>,
    songs: VecDeque<Song>,
    /// The songs a source is being found for, and how many of the sources
    /// have been asked, in percent.
    finding: Vec<(String, usize)>,
}

static STREAMS: Mutex<Streams> = Mutex::new(Streams::new());

impl Streams {
    const fn new() -> Self {
        Streams { links: VecDeque::new(), songs: VecDeque::new(), finding: Vec::new() }
    }

    fn link(&mut self, url: &str) -> Option<&mut Link> {
        self.links.iter_mut().rev().find(|l| l.url == url)
    }

    fn song(&mut self, id: &str) -> Option<&mut Song> {
        self.songs.iter_mut().rev().find(|s| s.id == id)
    }

    /// The song a link was given out for, once the player has it.
    fn song_of(&mut self, url: &str) -> Option<&mut Song> {
        let id = self.link(url)?.id.clone();
        self.song(&id)
    }

    fn add_link(&mut self, url: &str, id: &str, source: &'static str) {
        if self.link(url).is_some() {
            return;
        }
        if self.links.len() >= KEPT {
            self.links.pop_front();
        }
        self.links.push_back(Link { url: url.into(), id: id.into(), source, loaded: 0, total: 0, counted: None });
    }

    fn trouble(&mut self, url: &str, what: &str) {
        let Some(source) = self.link(url).map(|l| l.source) else { return };
        if let Some(song) = self.song_of(url) {
            song.note = Some((Note::Trouble(source.to_string(), what.to_string()), Instant::now()));
        }
    }

    fn switched(&mut self, from: &str, to: &str) {
        let Some(old) = self.link(from) else { return };
        let (loaded, total, counted, source) = (old.loaded, old.total, old.counted, old.source);
        let Some(new) = self.link(to) else { return };
        if new.total == 0 {
            (new.loaded, new.total, new.counted) = (loaded, total, counted);
        }
        let format = format_of(from).map(|(_, was)| was).filter(|was| format_of(to).is_some_and(|(_, now)| now != *was));
        let was = format.map_or_else(|| source.to_string(), |format| format!("{source}, {format}"));
        if let Some(song) = self.song_of(from) {
            song.url = to.to_string();
            song.switching = None;
            song.note = Some((Note::Switched(was), Instant::now()));
        }
    }

    /// Where the player has a song from, or None before it has it. `saved` is
    /// where it plays from when it isn't streaming.
    fn origin(&mut self, id: &str, saved: impl Fn() -> &'static str) -> Option<Origin> {
        let song = self.song(id)?;
        let note = song.note.as_ref().filter(|(_, at)| at.elapsed() < NOTE_FOR).map(|(note, _)| note.clone());
        let url = song.url.clone();
        let source = self.link(&url).map_or_else(saved, |link| link.source).to_string();
        Some(Origin { source, note })
    }

    /// There is always something to say, so the line never comes and goes.
    fn details(&mut self, id: &str, saved: impl Fn() -> &'static str, loading: bool, on: impl Fn(DevStatus) -> bool) -> String {
        let Some(origin) = self.origin(id, saved) else {
            let finding = self.finding.iter().find(|(song, _)| song == id).map(|(_, percent)| *percent);
            return match finding.or(loading.then_some(0)) {
                Some(percent) => format!("Selecting best source • {percent}%"),
                None => NO_SOURCE.into(),
            };
        };
        let url = self.song(id).map(|s| s.url.clone()).unwrap_or_default();
        let percent = self.link(&url).map_or(100, |link| link.count(Instant::now()));
        origin.line(Some(percent), on)
    }

    /// How much of a song on its way here has come, in percent.
    fn percent_here(&self, id: &str) -> Option<u64> {
        let link = self.links.iter().rev().find(|l| l.id == id && l.total > 0)?;
        Some(link.loaded * 100 / link.total)
    }
}

/// "1.0 MB".
pub(crate) fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn streams() -> std::sync::MutexGuard<'static, Streams> {
    STREAMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `source` gave `url` out for a song.
pub(crate) fn link_given(url: &str, video_id: &str, source: &'static str) {
    streams().add_link(url, video_id, source);
}

/// How many of the sources have been asked for a song, in percent; None once
/// that is over.
pub(crate) fn finding(video_id: &str, percent: Option<usize>) {
    let mut streams = streams();
    streams.finding.retain(|(id, _)| id != video_id);
    if let Some(percent) = percent {
        streams.finding.push((video_id.to_string(), percent));
    }
}

/// A song goes to the player, streaming from `url`.
pub fn streams_from(video_id: &str, url: &str) {
    streams().add_link(url, video_id, "");
    plays_from(video_id, url);
}

/// A song goes to the player from a file here.
pub(crate) fn plays_saved(video_id: &str) {
    plays_from(video_id, "");
}

fn plays_from(video_id: &str, url: &str) {
    let mut streams = streams();
    streams.songs.retain(|s| s.id != video_id);
    if streams.songs.len() >= KEPT {
        streams.songs.pop_front();
    }
    streams.songs.push_back(Song { id: video_id.into(), url: url.into(), switching: None, starved: false, note: None });
}

pub(crate) fn loaded(url: &str, bytes: u64, total: u64) {
    if let Some(link) = streams().link(url) {
        (link.loaded, link.total) = (bytes, total);
    }
}

/// The song's stream failed partway: `what` follows the source's name.
pub(crate) fn trouble(url: &str, what: &str) {
    streams().trouble(url, what);
}

/// How far along finding another source is; None once there is none to be
/// had, or it is ready ahead of being needed.
pub(crate) fn switching(url: &str, percent: Option<u8>) {
    if let Some(song) = streams().song_of(url) {
        song.switching = percent;
    }
}

/// The song carries on from the link `to`.
pub(crate) fn switched(from: &str, to: &str) {
    streams().switched(from, to);
}

pub(crate) fn starved(url: &str, on: bool) {
    if let Some(song) = streams().song_of(url) {
        song.starved = on;
    }
}

/// Whose screen a line is for. Percentages stay on this device: each change
/// would be one more message to send.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Viewer {
    Here,
    /// Remotes, which work Mixing out from the mix's times.
    Connect,
    /// A Party's guests.
    Party,
}

/// The song playing here, for its line.
pub struct Now<'a> {
    pub video_id: &'a str,
    pub loading: bool,
    pub mixing: bool,
    /// In a mix, the song playing and the next, each if it is a song and
    /// not a video: the mix waits on their analysis.
    pub waits: Option<(Option<&'a str>, Option<&'a str>)>,
    pub duration_ms: u64,
    pub viewer: Viewer,
}

/// What the line says; empty for nothing.
pub fn line(now: &Now) -> String {
    line_with(now, dev_status)
}

/// As `line`, with what the Status line page has on.
fn line_with(now: &Now, on: impl Fn(DevStatus) -> bool) -> String {
    let (percent, starved) = streams().song(now.video_id).map_or((None, false), |s| (s.switching, s.starved));
    let here = now.viewer == Viewer::Here;
    let percent = percent.filter(|_| here);
    let switching = |percent: u8| format!("Switching source • {percent}%");
    if now.loading || starved && percent.is_some() {
        return percent.map_or_else(|| "Buffering".into(), switching);
    }
    if now.mixing && now.viewer != Viewer::Connect {
        return "Mixing".into();
    }
    if let Some(percent) = percent.filter(|_| on(DevStatus::Switches)) {
        return switching(percent);
    }
    if let Some((playing, next)) = now.waits {
        if let Some(line) = crate::analysis::mix_wait(playing, next) {
            let coming = match line.as_str() {
                "Downloading this song" => playing,
                "Downloading next song" => next,
                _ => None,
            };
            let coming = coming.filter(|_| here && on(DevStatus::Progress));
            return match coming.and_then(|id| streams().percent_here(id)) {
                Some(percent) => format!("{line} • {percent}%"),
                None => line,
            };
        }
    }
    let quality = quality_of(now.video_id, now.duration_ms);
    if !quality.is_empty() {
        return quality;
    }
    let loaded = streams().song(now.video_id).is_some();
    match now.duration_ms {
        _ if !loaded => "Ready to play",
        0 => "Quality: Detecting",
        _ => "Quality: Unknown",
    }
    .into()
}

/// The second line, from what the Status line page has on.
pub fn details(video_id: &str, loading: bool) -> String {
    streams().details(video_id, || saved(video_id), loading, dev_status)
}

/// Where a song plays from when it isn't streaming.
fn saved(video_id: &str) -> &'static str {
    if lossless(video_id).is_some() {
        "Music library"
    } else if crate::offline::is_downloaded(video_id) {
        "Downloads"
    } else if crate::library_share::played_from_home(video_id) {
        "Home library"
    } else {
        "Local cache"
    }
}

/// What a device tells its remotes for their second line: null with
/// the Status line page's switches off, which the account's devices share, and no source
/// before there is one. How much has loaded stays here (see [`Viewer`]).
pub(crate) fn shared(video_id: Option<&str>) -> Value {
    let Some(id) = video_id.filter(|_| dev_status_all().contains(&true)) else { return Value::Null };
    streams().origin(id, || saved(id)).map_or_else(|| json!({}), |origin| origin.to_json())
}

/// The second line for what the device a remote controls has [`shared`],
/// from what the Status line page has on here.
pub(crate) fn remote_details(said: &Value, loading: bool, on: impl Fn(DevStatus) -> bool) -> String {
    match Origin::from_json(said) {
        // Loaded alone is on, which isn't sent.
        _ if ![DevStatus::Source, DevStatus::Errors, DevStatus::Switches].into_iter().any(&on) => String::new(),
        _ if !said.is_object() => String::new(),
        Some(origin) => origin.line(None, on),
        None if loading => "Selecting best source".into(),
        None => NO_SOURCE.into(),
    }
}

/// The format of a song's lossless file in this computer's library.
fn lossless(video_id: &str) -> Option<String> {
    crate::local_library::file_for(video_id)?;
    crate::local_library::format_for(video_id)
}

/// How good what plays is, as `line` tells: "High quality". Empty where it
/// isn't known, None where the line is about something else.
pub fn level(line: &str) -> Option<String> {
    if line.starts_with("Ready to play") {
        return Some(String::new());
    }
    let word = line.split_once("Quality: ")?.1.split(' ').next()?;
    let known = matches!(word, "Low" | "Normal" | "High" | "Lossless");
    Some(if known { format!("{word} quality") } else { String::new() })
}

/// Whether a line is about something under way, and gets the band of light.
pub fn is_busy(line: &str) -> bool {
    const BUSY: [&str; 7] =
        ["Buffering", "Mixing", "Analysing ", "Downloading ", "Switching source", "Selecting best source", "Quality: Detecting"];
    BUSY.iter().any(|s| line.starts_with(s)) || line.contains("Loaded: ") && !line.ends_with("Loaded: 100%")
}

/// Whether two lines differ in their numbers alone, which change in place
/// where other words fade over.
pub fn same_but_numbers(a: &str, b: &str) -> bool {
    let words = |s: &str| s.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    words(a) == words(b)
}

/// A piece of a line: words, then the percentage after them, if any, which
/// both apps draw with rolling digits.
#[derive(Debug, PartialEq)]
pub struct Part {
    pub text: String,
    pub percent: Option<u32>,
}

pub fn parts(line: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = line;
    let mut from = 0;
    while let Some(sign) = rest[from..].find('%').map(|at| at + from) {
        let digits = rest[..sign].bytes().rev().take_while(u8::is_ascii_digit).count();
        match rest[sign - digits..sign].parse() {
            Ok(percent) => {
                // A plain space at the end of a text has no width.
                let text = rest[..sign - digits].trim_end();
                let gap = if text.len() < sign - digits { "\u{a0}" } else { "" };
                parts.push(Part { text: format!("{text}{gap}"), percent: Some(percent) });
                rest = &rest[sign..];
                from = 1;
            }
            Err(_) => from = sign + 1,
        }
    }
    if !rest.is_empty() {
        parts.push(Part { text: rest.to_string(), percent: None });
    }
    parts
}

/// A downloaded song's quality worked out from its file, kept so the file
/// isn't read several times a second.
static FROM_FILE: Mutex<Option<(String, Option<String>)>> = Mutex::new(None);

fn file_quality(video_id: &str, duration_ms: u64) -> Option<String> {
    let mut known = FROM_FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, label)) = known.as_ref().filter(|(id, _)| id == video_id) {
        return label.clone();
    }
    let label = crate::offline::file_quality(video_id, duration_ms);
    // Worked out with the song's length, so not kept until that is known.
    if duration_ms > 0 {
        *known = Some((video_id.to_string(), label.clone()));
    }
    label
}

/// What the song streams at, or for one the user downloaded, that it plays
/// from the download and at what quality. A song streamed before plays from
/// the cache, which counts as streamed.
fn quality_of(video_id: &str, duration_ms: u64) -> String {
    if let Some(format) = lossless(video_id) {
        return quality_label("Lossless", &format);
    }
    if let Some(label) = crate::library_share::label(video_id).filter(|_| !crate::offline::is_downloaded(video_id)) {
        return label;
    }
    let streamed = {
        let mut streams = streams();
        streams.song(video_id).and_then(|s| crate::resolver::quality(&s.url))
    };
    if !crate::offline::is_downloaded(video_id) {
        return streamed.or_else(|| file_quality(video_id, duration_ms)).unwrap_or_default();
    }
    match file_quality(video_id, duration_ms).or(streamed) {
        Some(quality) => format!("Downloaded • {quality}"),
        None => "Downloaded".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_tells_how_good_what_plays_is() {
        assert_eq!(level("Downloaded • Quality: High AAC 256 kbps").as_deref(), Some("High quality"));
        assert_eq!(level("Quality: Lossless FLAC 16-bit 44.1 kHz").as_deref(), Some("Lossless quality"));
        assert_eq!(level("Quality: Detecting").as_deref(), Some(""));
        assert_eq!(level("Ready to play").as_deref(), Some(""));
        assert_eq!(level("Buffering"), None);
    }

    const LOW: &str = "https://a/videoplayback?itag=140&id=status";
    const HIGH: &str = "https://b/videoplayback?itag=141&id=status";

    fn playing(id: &str) -> Now<'_> {
        Now { video_id: id, loading: false, mixing: false, waits: None, duration_ms: 0, viewer: Viewer::Here }
    }

    #[test]
    fn a_song_that_changes_source_shows_where_it_is_and_then_its_new_quality() {
        let id = "status-song";
        let line = |now: &Now| line_with(now, |_| false);
        link_given(LOW, id, "visionOS");
        streams_from(id, LOW);
        assert_eq!(line(&playing(id)), "Quality: Normal AAC 128 kbps");

        // Unheard, it is nobody's business; run out, the wait is explained.
        link_given(HIGH, id, "YouTube Music");
        switching(LOW, Some(40));
        assert_eq!(line(&playing(id)), "Quality: Normal AAC 128 kbps");
        assert_eq!(line_with(&playing(id), |s| s == DevStatus::Switches), "Switching source • 40%");
        starved(LOW, true);
        assert_eq!(line(&playing(id)), "Switching source • 40%");
        for viewer in [Viewer::Connect, Viewer::Party] {
            assert_eq!(line(&Now { viewer, loading: true, ..playing(id) }), "Buffering");
            assert_eq!(line(&Now { viewer, ..playing(id) }), "Quality: Normal AAC 128 kbps");
        }
        assert_eq!(line(&Now { viewer: Viewer::Party, mixing: true, ..playing(id) }), "Mixing");
        assert_eq!(line(&Now { viewer: Viewer::Connect, mixing: true, ..playing(id) }), "Quality: Normal AAC 128 kbps");

        switched(LOW, HIGH);
        starved(LOW, false);
        assert_eq!(line(&playing(id)), "Quality: High AAC 256 kbps");
    }

    #[test]
    fn the_second_line_has_what_is_on_and_puts_news_first() {
        let mut streams = Streams::new();
        assert_eq!(streams.details("a", || "", false, |_| true), "Source selected on playback");
        assert_eq!(streams.details("a", || "", true, |_| true), "Selecting best source • 0%");
        streams.finding.push(("a".into(), 33));
        assert_eq!(streams.details("a", || "", true, |_| true), "Selecting best source • 33%");
        streams.add_link(LOW, "a", "visionOS");
        streams.add_link(HIGH, "a", "YouTube Music");
        streams.songs.push_back(Song { id: "a".into(), url: LOW.into(), switching: None, starved: false, note: None });
        let link = streams.link(LOW).unwrap();
        (link.loaded, link.total, link.counted) = (1024 * 1024, 4 * 1024 * 1024, Some((25, Instant::now())));
        assert_eq!(streams.details("a", || "", false, |s| s == DevStatus::Errors), "Stream stable");
        assert_eq!(streams.details("a", || "", false, |_| true), "Stream: visionOS • Loaded: 25%");
        assert_eq!(streams.details("a", || "", false, |s| s == DevStatus::Progress), "Loaded: 25%");
        assert_eq!(streams.percent_here("a"), Some(25));

        streams.trouble(LOW, "refused at 1.0 MB (403)");
        assert_eq!(streams.details("a", || "", false, |_| true), "visionOS refused at 1.0 MB (403)");
        assert_eq!(streams.details("a", || "", false, |s| s == DevStatus::Source), "Stream: visionOS");

        streams.switched(LOW, HIGH);
        assert_eq!(streams.details("a", || "", false, |_| true), "Switched from visionOS, AAC 128 kbps");
        assert_eq!(streams.details("a", || "", false, |s| s == DevStatus::Source), "Stream: YouTube Music");
    }

    #[test]
    fn a_remote_has_the_second_line_without_what_has_loaded() {
        let mut streams = Streams::new();
        streams.add_link(LOW, "a", "visionOS");
        streams.add_link(HIGH, "a", "YouTube Music");
        streams.songs.push_back(Song { id: "a".into(), url: LOW.into(), switching: None, starved: false, note: None });
        let line = |streams: &mut Streams, on: fn(DevStatus) -> bool| {
            let said = streams.origin("a", || "").unwrap().to_json();
            remote_details(&said, false, on)
        };
        assert_eq!(line(&mut streams, |_| true), "Stream: visionOS");
        assert_eq!(line(&mut streams, |s| s == DevStatus::Errors), "Stream stable");
        assert_eq!(line(&mut streams, |s| s == DevStatus::Progress), "");
        streams.trouble(LOW, "refused at 1.0 MB (403)");
        assert_eq!(line(&mut streams, |_| true), "visionOS refused at 1.0 MB (403)");
        streams.switched(LOW, HIGH);
        assert_eq!(line(&mut streams, |_| true), "Switched from visionOS, AAC 128 kbps");
        assert_eq!(line(&mut streams, |s| s == DevStatus::Source), "Stream: YouTube Music");

        // Before it has a source, and from a device that says nothing of it.
        assert_eq!(remote_details(&json!({}), true, |_| true), "Selecting best source");
        assert_eq!(remote_details(&json!({}), false, |_| true), "Source selected on playback");
        assert_eq!(remote_details(&Value::Null, true, |_| true), "");
    }

    #[test]
    fn a_song_that_arrives_at_once_is_counted_through() {
        let mut streams = Streams::new();
        streams.add_link(LOW, "a", "visionOS");
        let link = streams.link(LOW).unwrap();
        let start = Instant::now();
        (link.loaded, link.total) = (66, 100);
        let mut shown: Vec<u64> = (0..200).map(|step| link.count(start + PER_PERCENT * step)).collect();
        shown.dedup();
        assert_eq!(shown, (0..=66).collect::<Vec<_>>());

        // On from where it waited, however long that was.
        link.loaded = 100;
        assert_eq!(link.count(start + PER_PERCENT * 201), 68);
        // Looked at rarely, it keeps its pace.
        assert_eq!(link.count(start + PER_PERCENT * 211), 78);
        assert_eq!(link.count(start + PER_PERCENT * 900), 100);

        // All here already.
        streams.add_link(HIGH, "a", "YouTube Music");
        let link = streams.link(HIGH).unwrap();
        (link.loaded, link.total) = (100, 100);
        assert_eq!(link.count(start), 100);
    }

    #[test]
    fn a_saved_song_says_where_it_plays_from() {
        let mut streams = Streams::new();
        streams.songs.push_back(Song { id: "a".into(), url: String::new(), switching: None, starved: false, note: None });
        assert_eq!(streams.details("a", || "Downloads", false, |_| true), "Stream: Downloads • Loaded: 100%");
        assert_eq!(streams.details("a", || "Downloads", false, |s| s == DevStatus::Source), "Stream: Downloads");
    }

    #[test]
    fn a_line_comes_apart_at_its_percentages() {
        let part = |text: &str, percent| Part { text: text.into(), percent };
        assert_eq!(parts("Quality: High AAC 256 kbps"), [part("Quality: High AAC 256 kbps", None)]);
        assert_eq!(
            parts("Downloading next song • 45% • Stream: YouTube Music • Loaded: 100%"),
            [part("Downloading next song •\u{a0}", Some(45)), part("% • Stream: YouTube Music • Loaded:\u{a0}", Some(100)), part("%", None)]
        );
        assert_eq!(parts("5% loaded"), [part("", Some(5)), part("% loaded", None)]);
        assert_eq!(parts("a % b"), [part("a % b", None)]);
        assert_eq!(parts(""), []);
    }

    #[test]
    fn only_numbers_change_in_place() {
        assert!(same_but_numbers("Switching source • 40%", "Switching source • 100%"));
        assert!(!same_but_numbers("Buffering", "Mixing"));
        assert!(is_busy("Switching source • 40%"));
        assert!(is_busy("Stream: YouTube Music • Loaded: 62%"));
        assert!(!is_busy("Stream: YouTube Music • Loaded: 100%"));
        assert!(!is_busy("Downloaded • AAC 128 kbps"));
    }
}
