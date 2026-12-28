//! Lossless files on this computer, played in place of YouTube Music's
//! stream.
//!
//! You pick a folder. Each FLAC, ALAC (in an .m4a), WAV or AIFF file in it
//! has its tags read (title, artist, album, length) and is matched to a
//! YouTube Music song by the same strict test the song-version swap uses:
//! the same title, the same lead artist and a length within three seconds.
//! A matched song keeps its YouTube Music id everywhere (queue, likes,
//! mixes, Tonearm Connect, Party, analysis) and only its sound comes from
//! the file: `offline::local_file` asks here first.
//!
//! Files that match nothing are listed with why, and never play on their
//! own. What was read and matched is kept in `local_library.json`, so a
//! file is looked up once; a changed file (size or time) is read again.

use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

/// The file names read as lossless audio. An .m4a counts only when it holds
/// ALAC, not AAC.
const EXTENSIONS: [&str; 6] = ["flac", "m4a", "wav", "aif", "aiff", "alac"];
/// Rest between searches, so a big folder doesn't hammer YouTube Music.
const SEARCH_GAP: Duration = Duration::from_millis(400);
/// Matched in a row before what was found is written to disk.
const SAVE_EVERY: usize = 20;

/// One file in the folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub path: PathBuf,
    size: u64,
    modified: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: f32,
    /// "FLAC", "ALAC", "WAV" or "AIFF".
    pub codec: String,
    /// Bits per sample; 0 when not stated.
    pub bits: u32,
    /// Samples per second.
    pub rate: u32,
    /// The YouTube Music song it plays as, once matched.
    pub video_id: Option<String>,
    /// Looked up on YouTube Music (matched or not).
    pub tried: bool,
    /// Why it isn't matched: "No title in its tags", "No song on YouTube
    /// Music matched it", or a search error. Empty when matched or untried.
    pub reason: String,
}

impl File {
    /// "FLAC 24-bit 96 kHz".
    pub fn format_text(&self) -> String {
        let rate = if self.rate % 1000 == 0 { format!("{} kHz", self.rate / 1000) } else { format!("{:.1} kHz", self.rate as f32 / 1000.0) };
        if self.bits > 0 {
            format!("{} {}-bit {rate}", self.codec, self.bits)
        } else {
            format!("{} {rate}", self.codec)
        }
    }

    /// The name to show for it: its title and artist, or else its file name.
    pub fn name(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} • {}", self.title, self.artist),
            (false, true) => self.title.clone(),
            _ => self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
}

/// How the library stands, for its settings card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub folder: Option<PathBuf>,
    pub files: usize,
    pub matched: usize,
    pub unmatched: usize,
    /// Not looked up yet.
    pub waiting: usize,
    pub scanning: bool,
    /// The folder couldn't be read, its drive unplugged say.
    pub missing: bool,
    /// While the folder is read: files looked at so far, of how many.
    pub reading: Option<(usize, usize)>,
    /// While matching: about how long is left, in seconds, once known.
    pub seconds_left: Option<u64>,
}

impl Status {
    /// How far the scan is, 0 to 1: reading the folder is the first tenth,
    /// matching the rest.
    pub fn progress(&self) -> f32 {
        if let Some((done, of)) = self.reading {
            return 0.1 * done as f32 / of.max(1) as f32;
        }
        if self.files == 0 {
            return 0.0;
        }
        0.1 + 0.9 * (self.files - self.waiting) as f32 / self.files as f32
    }
}

/// How the scan under way is going, for `status`.
#[derive(Default)]
struct Progress {
    missing: bool,
    reading: Option<(usize, usize)>,
    seconds_left: Option<u64>,
}

static PROGRESS: Mutex<Progress> = Mutex::new(Progress { missing: false, reading: None, seconds_left: None });

/// How the matcher judges files. Raised when it changes, so files it
/// missed before are looked up again once.
const MATCHER: u64 = 3;

#[derive(Default)]
struct Library {
    folder: Option<PathBuf>,
    files: Vec<File>,
    /// Plays from a file count in the YouTube Music history too (off by
    /// default: the song wasn't streamed from YouTube).
    history: bool,
    /// Song id to its file, for `file_for`.
    by_song: HashMap<String, usize>,
}

impl Library {
    fn index(&mut self) {
        self.by_song = self.files.iter().enumerate().filter_map(|(i, f)| Some((f.video_id.clone()?, i))).collect();
    }
}

static LIBRARY: Mutex<Option<Library>> = Mutex::new(None);
static SCANNING: AtomicBool = AtomicBool::new(false);
/// Set to stop a scan under way (the folder changed or was removed).
static STOP: AtomicBool = AtomicBool::new(false);

fn with<T>(f: impl FnOnce(&mut Library) -> T) -> T {
    let mut guard = LIBRARY.lock().unwrap();
    f(guard.get_or_insert_with(load))
}

fn index_path() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join("local_library.json"))
}

fn load() -> Library {
    let Some(text) = index_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return Library::default() };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return Library::default() };
    let mut library = Library {
        folder: v["folder"].as_str().filter(|s| !s.is_empty()).map(PathBuf::from),
        history: v["history"].as_bool().unwrap_or(false),
        files: v["files"].as_array().map(|files| files.iter().filter_map(file_from).collect()).unwrap_or_default(),
        by_song: HashMap::new(),
    };
    // Matched by an older matcher: what it missed is looked up again.
    if v["matcher"].as_u64().unwrap_or(1) < MATCHER {
        for file in library.files.iter_mut().filter(|f| f.video_id.is_none()) {
            file.tried = false;
            file.reason.clear();
        }
    }
    library.index();
    library
}

fn file_from(v: &Value) -> Option<File> {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Some(File {
        path: PathBuf::from(v["path"].as_str()?),
        size: v["size"].as_u64().unwrap_or(0),
        modified: v["modified"].as_u64().unwrap_or(0),
        title: text("title"),
        artist: text("artist"),
        album: text("album"),
        seconds: v["seconds"].as_f64().unwrap_or(0.0) as f32,
        codec: text("codec"),
        bits: v["bits"].as_u64().unwrap_or(0) as u32,
        rate: v["rate"].as_u64().unwrap_or(0) as u32,
        video_id: v["video_id"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        tried: v["tried"].as_bool().unwrap_or(false),
        reason: text("reason"),
    })
}

fn file_json(f: &File) -> Value {
    json!({
        "path": f.path.to_string_lossy(),
        "size": f.size,
        "modified": f.modified,
        "title": f.title,
        "artist": f.artist,
        "album": f.album,
        "seconds": f.seconds,
        "codec": f.codec,
        "bits": f.bits,
        "rate": f.rate,
        "video_id": f.video_id,
        "tried": f.tried,
        "reason": f.reason,
    })
}

fn save(library: &Library) {
    let Some(path) = index_path() else { return };
    let value = json!({
        "folder": library.folder.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "history": library.history,
        "matcher": MATCHER,
        "files": library.files.iter().map(file_json).collect::<Vec<_>>(),
    });
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let partial = path.with_extension("json.part");
    if std::fs::write(&partial, value.to_string()).is_ok() {
        let _ = std::fs::rename(&partial, &path);
    }
}

/// The folder picked, if any.
pub fn folder() -> Option<PathBuf> {
    with(|l| l.folder.clone())
}

/// Picks the folder (None forgets it and every file in it). A different
/// folder starts over: what was found in the old one goes.
pub fn set_folder(folder: Option<PathBuf>) {
    STOP.store(true, Ordering::SeqCst);
    with(|l| {
        if l.folder != folder {
            l.files.clear();
            l.index();
        }
        l.folder = folder;
        save(l);
    });
}

/// Whether a play from a file counts in the YouTube Music history.
pub fn counts_in_history() -> bool {
    with(|l| l.history)
}

pub fn set_counts_in_history(on: bool) {
    with(|l| {
        l.history = on;
        save(l);
    });
}

/// The lossless file to play for a song, when one matched it and is still
/// there. No network.
pub fn file_for(video_id: &str) -> Option<PathBuf> {
    if video_id.is_empty() {
        return None;
    }
    with(|l| l.by_song.get(video_id).map(|&i| l.files[i].path.clone())).filter(|p| !BROKEN.lock().unwrap().contains(p) && p.is_file())
}

/// Files that wouldn't play, streamed instead until Tonearm restarts.
static BROKEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The song's file wouldn't play: it streams from now on. False when no
/// file was playing for it.
pub fn pass_over(video_id: &str) -> bool {
    let Some(path) = file_for(video_id) else { return false };
    BROKEN.lock().unwrap().push(path);
    true
}

/// Every matched song and its file's format, for the home network share.
pub fn songs() -> Vec<(String, String)> {
    with(|l| l.files.iter().filter_map(|f| Some((f.video_id.clone()?, f.format_text()))).collect())
}

/// A song's lossless file's format, as "FLAC 24-bit 96 kHz".
pub fn format_for(video_id: &str) -> Option<String> {
    with(|l| l.by_song.get(video_id).map(|&i| l.files[i].format_text()))
}

pub fn status() -> Status {
    let (missing, reading, seconds_left) = {
        let progress = PROGRESS.lock().unwrap();
        (progress.missing, progress.reading, progress.seconds_left)
    };
    let scanning = SCANNING.load(Ordering::SeqCst);
    with(|l| {
        let matched = l.files.iter().filter(|f| f.video_id.is_some()).count();
        let waiting = l.files.iter().filter(|f| !f.tried).count();
        Status {
            folder: l.folder.clone(),
            files: l.files.len(),
            matched,
            unmatched: l.files.len() - matched - waiting,
            waiting,
            scanning,
            missing,
            reading: reading.filter(|_| scanning),
            seconds_left: seconds_left.filter(|_| scanning),
        }
    })
}

/// The files no song matched, with why, by name.
pub fn unmatched() -> Vec<File> {
    let mut files: Vec<File> = with(|l| l.files.iter().filter(|f| f.tried && f.video_id.is_none()).cloned().collect());
    files.sort_by_key(|f| f.name().to_lowercase());
    files
}

/// Whether a scan is under way.
pub fn scanning() -> bool {
    SCANNING.load(Ordering::SeqCst)
}

/// Reads the folder again and looks up what's new, calling `progress` as
/// it goes. Blocks for as long as that takes (a search per new file); a
/// second call while one runs does nothing. `retry` looks up again files
/// that matched nothing before.
///
/// What's read and matched goes into the library as it comes, and is saved
/// every so often, so songs already matched keep playing from their files
/// during a scan, and a scan cut short (Tonearm closed) carries on from
/// where it got to next time.
pub fn scan(client: &Client, retry: bool, progress: impl Fn(&Status)) {
    if SCANNING.swap(true, Ordering::SeqCst) {
        return;
    }
    STOP.store(false, Ordering::SeqCst);
    *PROGRESS.lock().unwrap() = Progress::default();
    let Some(folder) = folder() else {
        SCANNING.store(false, Ordering::SeqCst);
        progress(&status());
        return;
    };
    PROGRESS.lock().unwrap().reading = Some((0, 0));
    progress(&status());

    // What's in the folder now.
    let mut paths = Vec::new();
    let mut unread = Vec::new();
    walk(&folder, &mut paths, &mut unread);
    let missing = unread.contains(&folder);
    PROGRESS.lock().unwrap().missing = missing;
    let total = paths.len();
    PROGRESS.lock().unwrap().reading = Some((0, total));
    progress(&status());
    let same_folder = |l: &Library| l.folder.as_ref() == Some(&folder);

    // Each file: kept as found unless it changed, else read again.
    let mut since_save = 0;
    for (i, path) in paths.iter().enumerate() {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        // Gone since the folder was listed: what's known of it stays.
        let Some((size, modified)) = stamp(path) else { continue };
        let known = with(|l| l.files.iter().position(|f| &f.path == path).map(|at| (at, l.files[at].size == size && l.files[at].modified == modified)));
        match known {
            Some((at, true)) => with(|l| {
                let file = &mut l.files[at];
                // Looked up again: on asking, or when the search itself failed.
                if file.video_id.is_none() && (retry || file.reason.starts_with("Couldn't search")) {
                    file.tried = false;
                    file.reason.clear();
                }
            }),
            _ => {
                let read = read(path).map(|mut file| {
                    file.size = size;
                    file.modified = modified;
                    file
                });
                with(|l| {
                    if !same_folder(l) {
                        return;
                    }
                    match (known, read) {
                        (Some((at, _)), Some(file)) => l.files[at] = file,
                        (Some((at, _)), None) => {
                            l.files.remove(at);
                        }
                        (None, Some(file)) => l.files.push(file),
                        (None, None) => {}
                    }
                    l.index();
                    since_save += 1;
                    if since_save >= SAVE_EVERY {
                        save(l);
                        since_save = 0;
                    }
                });
            }
        }
        if i % 10 == 9 || i + 1 == total {
            PROGRESS.lock().unwrap().reading = Some((i + 1, total));
            progress(&status());
        }
    }
    // Files gone from the folder go from the library, but not those in a
    // folder that couldn't be read: its drive may be back next time.
    if !STOP.load(Ordering::SeqCst) {
        let seen: std::collections::HashSet<&PathBuf> = paths.iter().collect();
        with(|l| {
            if same_folder(l) {
                l.files.retain(|f| seen.contains(&f.path) || unread.iter().any(|dir| f.path.starts_with(dir)));
                l.index();
                save(l);
            }
        });
    }
    PROGRESS.lock().unwrap().reading = None;
    progress(&status());

    // Look up each file not yet tried, timing them to say how long is left.
    let started = std::time::Instant::now();
    let mut looked_up = 0u32;
    since_save = 0;
    loop {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        let Some(file) = with(|l| l.files.iter().find(|f| !f.tried).cloned()) else { break };
        let (video_id, reason) = if file.title.is_empty() || file.artist.is_empty() {
            (None, "No title or artist in its tags".to_string())
        } else {
            match client.find_song(&file.title, &file.artist, file.seconds) {
                Ok(Some(song)) => (song.video_id.clone(), String::new()),
                Ok(None) => (None, "No song on YouTube Music matched it".to_string()),
                Err(e) => (None, format!("Couldn't search YouTube Music: {e}")),
            }
        };
        let searched = !reason.starts_with("No title");
        let waiting = with(|l| {
            if let Some(f) = l.files.iter_mut().find(|f| f.path == file.path) {
                f.video_id = video_id;
                f.tried = true;
                f.reason = reason;
            }
            l.index();
            since_save += 1;
            if since_save >= SAVE_EVERY {
                save(l);
                since_save = 0;
            }
            l.files.iter().filter(|f| !f.tried).count()
        });
        if searched {
            std::thread::sleep(SEARCH_GAP);
            looked_up += 1;
        }
        // After a few, the pace so far says how long the rest will take.
        if looked_up >= 5 {
            let each = started.elapsed().as_secs_f64() / looked_up as f64;
            PROGRESS.lock().unwrap().seconds_left = Some((each * waiting as f64).round() as u64);
        }
        progress(&status());
    }
    with(|l| save(l));
    *PROGRESS.lock().unwrap() = Progress { missing, ..Progress::default() };
    SCANNING.store(false, Ordering::SeqCst);
    progress(&status());
}

/// Every audio file under `dir`, by extension, deepest folders included.
/// The folders that couldn't be read go in `unread`.
fn walk(dir: &Path, out: &mut Vec<PathBuf>, unread: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        unread.push(dir.to_path_buf());
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            walk(&path, out, unread);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())) {
            out.push(path);
        }
    }
}

/// A file's size and last change, in Unix seconds, to tell when it changed.
fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Some((meta.len(), modified))
}

/// A file's tags and format. None when it isn't lossless audio symphonia
/// can read (an .m4a of AAC, say).
fn read(path: &Path) -> Option<File> {
    use symphonia::core::codecs::{CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_NULL};
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::{MetadataOptions, StandardTagKey};
    use symphonia::core::probe::Hint;

    let source = std::fs::File::open(path).ok()?;
    let stream = MediaSourceStream::new(Box::new(source), Default::default());
    let mut hint = Hint::new();
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    hint.with_extension(&extension);
    let mut probed = symphonia::default::get_probe().format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default()).ok()?;
    let track = probed.format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
    let params = &track.codec_params;
    let codec = if params.codec == CODEC_TYPE_FLAC {
        "FLAC"
    } else if params.codec == CODEC_TYPE_ALAC {
        "ALAC"
    } else if is_pcm(params.codec) {
        if extension.starts_with("aif") { "AIFF" } else { "WAV" }
    } else {
        return None;
    };
    let rate = params.sample_rate.unwrap_or(0);
    let seconds = match (params.n_frames, rate) {
        (Some(frames), r) if r > 0 => frames as f32 / r as f32,
        _ => 0.0,
    };
    let bits = params.bits_per_sample.or(params.bits_per_coded_sample).unwrap_or(0);

    let mut file = File { path: path.to_path_buf(), codec: codec.into(), bits, rate, seconds, ..File::default() };
    let mut album_artist = String::new();
    // Tags before the audio (ID3) and in the container (Vorbis comments,
    // MP4 atoms); the container's win.
    let mut take = |tags: &[symphonia::core::meta::Tag]| {
        for tag in tags {
            let value = tag.value.to_string().trim().to_string();
            if value.is_empty() {
                continue;
            }
            match tag.std_key {
                Some(StandardTagKey::TrackTitle) => file.title = value,
                Some(StandardTagKey::Artist) => file.artist = value,
                Some(StandardTagKey::AlbumArtist) => album_artist = value,
                Some(StandardTagKey::Album) => file.album = value,
                _ => {}
            }
        }
    };
    if let Some(revision) = probed.metadata.get().as_ref().and_then(|m| m.current().cloned()) {
        take(revision.tags());
    }
    if let Some(revision) = probed.format.metadata().current() {
        take(revision.tags());
    }
    if file.artist.is_empty() {
        file.artist = album_artist;
    }
    // No tags: "Artist - Title" from the file name.
    if file.title.is_empty() {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = stem.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ' || c == '-');
        match stem.split_once(" - ") {
            Some((artist, title)) if file.artist.is_empty() => {
                file.artist = artist.trim().to_string();
                file.title = title.trim().to_string();
            }
            Some((_, title)) => file.title = title.trim().to_string(),
            None => file.title = stem.trim().to_string(),
        }
    }
    Some(file)
}

fn is_pcm(codec: symphonia::core::codecs::CodecType) -> bool {
    use symphonia::core::codecs::*;
    [
        CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S16BE, CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S24BE, CODEC_TYPE_PCM_S32LE,
        CODEC_TYPE_PCM_S32BE, CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_F32BE, CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_F64BE,
        CODEC_TYPE_PCM_U8, CODEC_TYPE_PCM_S8,
    ]
    .contains(&codec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_read_as_people_write_them() {
        let f = File { codec: "FLAC".into(), bits: 24, rate: 96_000, ..File::default() };
        assert_eq!(f.format_text(), "FLAC 24-bit 96 kHz");
        let f = File { codec: "ALAC".into(), bits: 16, rate: 44_100, ..File::default() };
        assert_eq!(f.format_text(), "ALAC 16-bit 44.1 kHz");
        let f = File { codec: "WAV".into(), bits: 0, rate: 48_000, ..File::default() };
        assert_eq!(f.format_text(), "WAV 48 kHz");
    }

    #[test]
    fn a_folder_that_cant_be_read_is_told_from_an_empty_one() {
        let dir = std::env::temp_dir().join(format!("tonearm-lossless-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        std::fs::write(dir.join("a.flac"), "x").unwrap();
        let (mut files, mut unread) = (Vec::new(), Vec::new());
        walk(&dir, &mut files, &mut unread);
        assert_eq!((files.len(), unread.len()), (1, 0));
        std::fs::remove_dir_all(&dir).unwrap();
        walk(&dir, &mut files, &mut unread);
        assert_eq!(unread, [dir]);
    }

    #[test]
    fn a_saved_file_reads_back_the_same() {
        let f = File {
            path: PathBuf::from("C:/Music/a.flac"),
            size: 10,
            modified: 20,
            title: "Charm".into(),
            artist: "Clairo".into(),
            album: "Charm".into(),
            seconds: 201.5,
            codec: "FLAC".into(),
            bits: 16,
            rate: 44_100,
            video_id: Some("abc".into()),
            tried: true,
            reason: String::new(),
        };
        assert_eq!(file_from(&file_json(&f)), Some(f));
    }
}
