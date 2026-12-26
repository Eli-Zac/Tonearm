//! Songs kept on this computer.
//!
//! Two folders under the app's local data folder:
//!
//! - `cache` holds every track that played to the end of its download, and
//!   the next track in the queue, fetched ahead. Playing a track again starts
//!   at once and needs no stream lookup or network. The oldest played go first once
//!   the cache passes its size limit.
//! - `downloads` holds the songs you chose to keep. They are never evicted,
//!   carry their details and cover in `index.json`, and play with no
//!   connection at all. Their lyrics are beside them (`lyrics_saved`).

use crate::hook::Hook;
use crate::innertube::model::{Item, Kind, Page, Shelf};
use crate::innertube::Client;
use crate::resolver::Resolver;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// What the download queue tells the app. Sent from worker threads.
pub enum Event {
    /// A running download got further. Read it with `progress`.
    Progress(String),
    /// One song of a batch finished, `n` of `total` counting from zero.
    Finished {
        item: Item,
        result: Result<(), String>,
        n: usize,
        total: usize,
    },
}

static EVENTS: Hook<Event> = Hook::new();

/// Where download events go. Set once at start.
pub fn listen(listener: impl Fn(Event) + Send + Sync + 'static) {
    EVENTS.set(listener);
}

/// Cache size when the user has not picked one.
pub const DEFAULT_CACHE_MB: u64 = 1024;
/// The sizes Settings offers, in MB. Zero turns the cache off.
pub const CACHE_CHOICES: [u64; 5] = [0, 512, 1024, 2048, 5120];

const AUDIO: &str = "m4a";
const COVER: &str = "jpg";
const LYRICS: &str = "lyrics";
const VOICE: &str = "voice";
const COVER_PX: u32 = 544;

struct Saved {
    item: Item,
    /// Seconds, from the stream. Zero when unknown.
    seconds: f32,
    /// When it was downloaded, in Unix seconds.
    at: u64,
}

#[derive(Default)]
struct State {
    loaded: bool,
    downloads: HashMap<String, Saved>,
    /// Being downloaded right now, or fetched into the cache ahead.
    busy: HashSet<String>,
    /// Queued to download, or downloading: the songs `queue` took. Songs
    /// fetched ahead into the cache are not among them.
    /// Each with its title, for a notice of what is downloading.
    saving: Vec<(String, String)>,
    /// How far each running download has got, from 0 to 1.
    progress: HashMap<String, f32>,
    cache_mb: Option<u64>,
    /// Songs being fetched ahead, each with what stops it.
    ahead: HashMap<String, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Songs the player is streaming whole, to keep (`streaming`), each
    /// with how many streams of it are running.
    streaming: HashMap<String, usize>,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    let mut state = STATE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !state.loaded {
        state.loaded = true;
        load_index(&mut state);
        state.cache_mb = load_cache_limit();
    }
    state
}

fn root() -> Option<PathBuf> {
    crate::store::data_dir()
}

fn cache_dir() -> Option<PathBuf> {
    Some(root()?.join("cache"))
}

fn downloads_dir() -> Option<PathBuf> {
    Some(root()?.join("downloads"))
}

/// Video ids are short and URL safe. Anything else never reaches the disk.
fn safe(video_id: &str) -> bool {
    !video_id.is_empty()
        && video_id.len() <= 64
        && video_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn cache_file(video_id: &str) -> Option<PathBuf> {
    safe(video_id).then(|| Some(cache_dir()?.join(format!("{video_id}.{AUDIO}"))))?
}

fn voice_file(video_id: &str) -> Option<PathBuf> {
    safe(video_id).then(|| Some(cache_dir()?.join(format!("{video_id}.{VOICE}"))))?
}

fn download_file(video_id: &str) -> Option<PathBuf> {
    safe(video_id).then(|| Some(downloads_dir()?.join(format!("{video_id}.{AUDIO}"))))?
}

fn cover_file(video_id: &str) -> Option<PathBuf> {
    safe(video_id).then(|| Some(downloads_dir()?.join(format!("{video_id}.{COVER}"))))?
}

fn lyrics_file(video_id: &str) -> Option<PathBuf> {
    safe(video_id).then(|| Some(downloads_dir()?.join(format!("{video_id}.{LYRICS}"))))?
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Writes through a `.part` file, so a crash never leaves half a track
/// that looks whole.
fn write_atomic(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().ok_or("No local data folder")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut partial = path.clone().into_os_string();
    partial.push(".part");
    std::fs::write(&partial, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, path).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ lookup

/// The file to play instead of streaming: a download, or a cached copy.
/// A cache hit counts as a play, so it is the last to be evicted.
pub fn local_file(video_id: &str) -> Option<PathBuf> {
    let path = file_here(video_id)?;
    crate::play_status::plays_saved(video_id);
    Some(path)
}

/// As `local_file`, for something other than playing the song.
pub fn file_here(video_id: &str) -> Option<PathBuf> {
    // A lossless file of the song, in the folder picked, comes first.
    if let Some(path) = crate::local_library::file_for(video_id) {
        return Some(path);
    }
    if is_downloaded(video_id) {
        if let Some(path) = download_file(video_id).filter(|p| p.is_file()) {
            return Some(path);
        }
    }
    let path = cache_file(video_id).filter(|p| p.is_file())?;
    touch(&path);
    Some(path)
}

/// Marks a cached file as just used, so it is among the last to go.
fn touch(path: &PathBuf) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// The download or cached copy of a song, to read without counting it as
/// a play.
pub fn saved_file(video_id: &str) -> Option<PathBuf> {
    download_file(video_id)
        .filter(|p| is_downloaded(video_id) && p.is_file())
        .or_else(|| cache_file(video_id).filter(|p| p.is_file()))
}

/// The quality of a song's download or cached copy, from the file's size
/// over the song's length: "Quality: Normal AAC 128 kbps". Both are AAC
/// (an M4A), at one of YouTube's few AAC rates. None with no whole file on
/// the phone, or its length unknown. Doesn't count as a play.
pub fn file_quality(video_id: &str, duration_ms: u64) -> Option<String> {
    if duration_ms < 1000 {
        return None;
    }
    let bytes = std::fs::metadata(saved_file(video_id)?).ok()?.len();
    // Bits per millisecond are kilobits per second.
    let kbps = bytes * 8 / duration_ms;
    let rate = [48u64, 128, 256].into_iter().min_by_key(|r| r.abs_diff(kbps))?;
    let level = match rate {
        256 => "High",
        128 => "Normal",
        _ => "Low",
    };
    Some(crate::resolver::quality_label(level, &format!("AAC {rate} kbps")))
}

/// Whether the song is the user's to keep here: downloaded, or a file in
/// their lossless folder. A cached copy fetched ahead is not.
pub fn is_kept(video_id: &str) -> bool {
    is_downloaded(video_id) || crate::local_library::file_for(video_id).is_some()
}

pub fn is_downloaded(video_id: &str) -> bool {
    state().downloads.contains_key(video_id)
}

/// How far a download has got, from 0 to 1. Zero while it waits its turn.
pub fn progress(video_id: &str) -> f32 {
    state().progress.get(video_id).copied().unwrap_or(0.0)
}

pub fn is_downloading(video_id: &str) -> bool {
    state().busy.contains(video_id)
}

/// Whether a song's audio is on its way here: downloading, fetched ahead,
/// or streaming whole for the player.
pub fn coming_in(video_id: &str) -> bool {
    let state = state();
    state.busy.contains(video_id) || state.streaming.contains_key(video_id)
}

/// Marks `video_id` as streaming whole for the player until the guard
/// goes, for `coming_in`.
pub fn streaming(video_id: &str) -> Streaming {
    *state().streaming.entry(video_id.to_string()).or_default() += 1;
    Streaming(video_id.to_string())
}

pub struct Streaming(String);

impl Drop for Streaming {
    fn drop(&mut self) {
        let mut state = state();
        if let Some(count) = state.streaming.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                state.streaming.remove(&self.0);
            }
        }
    }
}

/// The video ids of every downloaded song, in no order. Reads no files.
pub fn downloaded_ids() -> Vec<String> {
    state().downloads.keys().cloned().collect()
}

pub(crate) fn ids_newest_first() -> Vec<String> {
    let state = state();
    let mut saved: Vec<(u64, String)> = state.downloads.iter().map(|(id, s)| (s.at, id.clone())).collect();
    saved.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    saved.into_iter().map(|(_, id)| id).collect()
}

/// A download as the lyrics sources are asked for it. None for a song that
/// isn't one.
pub(crate) fn lyrics_song(video_id: &str) -> Option<crate::lyrics_saved::Song> {
    let state = state();
    let saved = state.downloads.get(video_id)?;
    let item = &saved.item;
    let artist = crate::history::artist_of(item);
    let listed = item.duration_secs();
    Some(crate::lyrics_saved::Song {
        title: item.title.clone(),
        artist: if artist.is_empty() { song_artist(item) } else { artist },
        seconds: if listed > 0.0 { listed } else { saved.seconds },
        video: crate::innertube::is_video(item),
    })
}

/// What `lyrics_saved` keeps for a download.
pub(crate) fn lyrics_text(video_id: &str) -> Option<String> {
    let path = lyrics_file(video_id).filter(|_| is_downloaded(video_id))?;
    std::fs::read_to_string(path).ok()
}

/// False when it couldn't be written, or the download is gone: looked at and
/// written in one go, so none is left behind by a removal.
pub(crate) fn keep_lyrics(video_id: &str, text: &str) -> bool {
    let state = state();
    state.downloads.contains_key(video_id)
        && lyrics_file(video_id).is_some_and(|path| write_atomic(&path, text.as_bytes()).is_ok())
}

/// The web link of a download's cover, for another device: the cover file
/// the download plays with is only on this one.
pub fn web_thumb(video_id: &str) -> Option<String> {
    let state = state();
    let thumb = &state.downloads.get(video_id)?.item.thumb;
    thumb.starts_with("http").then(|| thumb.clone())
}

/// Songs queued to download or downloading, in the order asked.
pub fn queued() -> Vec<String> {
    state().saving.iter().map(|(id, _)| id.clone()).collect()
}

/// The title of a song queued to download.
pub fn queued_title(video_id: &str) -> Option<String> {
    state()
        .saving
        .iter()
        .find(|(id, _)| id == video_id)
        .map(|(_, title)| title.clone())
}

/// Downloaded songs, newest first.
pub fn downloads() -> Vec<Item> {
    let state = state();
    let mut saved: Vec<&Saved> = state.downloads.values().collect();
    saved.sort_by(|a, b| b.at.cmp(&a.at));
    saved
        .into_iter()
        .map(|s| {
            let mut item = s.item.clone();
            if let Some(cover) = item.video_id.as_deref().and_then(cover_file) {
                if cover.is_file() {
                    item.thumb = format!("file:{}", cover.display());
                }
            }
            if item.duration.is_empty() && s.seconds > 0.0 {
                item.duration = crate::words::clock_seconds(s.seconds as f32);
            }
            item
        })
        .collect()
}

/// The Downloads page. Built from disk, so it opens with no connection.
pub fn downloads_page() -> Page {
    let items = downloads();
    let count = items.len();
    Page {
        title: "Downloads".into(),
        subtitle: match count {
            0 => "Songs you download play here, even offline".into(),
            1 => "1 song".into(),
            n => format!("{n} songs"),
        },
        thumb: String::new(),
        shelves: if items.is_empty() {
            Vec::new()
        } else {
            vec![Shelf {
                title: String::new(),
                carousel: false,
                items,
                more: None,
                ..Default::default()
            }]
        },
        continuation: None,
        header: None,
        ..Default::default()
    }
}

// ------------------------------------------------------------------- cache

pub fn cache_limit_mb() -> u64 {
    state().cache_mb.unwrap_or(DEFAULT_CACHE_MB)
}

fn limit_file() -> Option<PathBuf> {
    Some(root()?.join("cache-limit.txt"))
}

fn load_cache_limit() -> Option<u64> {
    std::fs::read_to_string(limit_file()?).ok()?.trim().parse().ok()
}

pub fn set_cache_limit_mb(mb: u64) {
    // The last size the cache had, for turning it on again.
    let kept = if mb > 0 { mb } else { cache_limit_mb() };
    if kept > 0 {
        crate::store::save_soon("cache-last", &kept.to_string());
    }
    state().cache_mb = Some(mb);
    if let Some(path) = limit_file() {
        let _ = write_atomic(&path, mb.to_string().as_bytes());
    }
    trim_cache();
}

/// Keeps a fully fetched track for next time. Downloads already have it.
pub fn store_cache(video_id: &str, bytes: &[u8]) {
    // Every whole song fetched comes through here, kept or not, so this is
    // where songs get their beat and key worked out.
    if !bytes.is_empty() {
        crate::analysis::submit(video_id, bytes);
    }
    if bytes.is_empty() || cache_limit_mb() == 0 || is_downloaded(video_id) {
        return;
    }
    let Some(path) = cache_file(video_id) else {
        return;
    };
    if path.is_file() {
        return;
    }
    if write_atomic(&path, bytes).is_ok() {
        trim_cache();
    }
}

/// Whether YouTube can be reached at all: a quick look, to tell "no
/// connection" (wait for one) from a song that won't play (say so). With no
/// network the name lookup fails at once, so it is quick then too.
pub fn online() -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let Ok(mut addresses) = ("music.youtube.com", 443).to_socket_addrs() else {
        return false;
    };
    addresses
        .next()
        .is_some_and(|a| TcpStream::connect_timeout(&a, std::time::Duration::from_secs(4)).is_ok())
}

/// Whether a track can play from disk, without counting it as a play.
pub fn has_local(video_id: &str) -> bool {
    crate::local_library::file_for(video_id).is_some()
        || (is_downloaded(video_id) && download_file(video_id).is_some_and(|p| p.is_file()))
        || cache_file(video_id).is_some_and(|p| p.is_file())
}

/// Throws away a cached file that would not play, so the next play
/// streams it again instead of failing the same way. Downloads are kept.
pub fn discard_broken(path: &std::path::Path) {
    if cache_dir().is_some_and(|dir| path.starts_with(dir)) {
        let _ = std::fs::remove_file(path);
    }
}

/// Files in a folder with their size and last play, oldest first.
fn listing(folder: Option<PathBuf>, extension: &str) -> Vec<(PathBuf, u64, SystemTime)> {
    let Some(entries) = folder.and_then(|f| std::fs::read_dir(f).ok()) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != extension {
                return None;
            }
            let meta = e.metadata().ok()?;
            Some((path, meta.len(), meta.modified().unwrap_or(UNIX_EPOCH)))
        })
        .collect();
    files.sort_by_key(|f| f.2);
    files
}

/// The song whose cached copy or download `path` is. None for a file of the
/// user's own.
pub(crate) fn song_of(path: &std::path::Path) -> Option<String> {
    let ours = [cache_dir(), downloads_dir()].into_iter().flatten().any(|dir| path.parent() == Some(&dir));
    ours.then(|| Some(path.file_stem()?.to_str()?.to_string()))?
}

/// Where a song's singing is, as `karaoke` kept it.
pub(crate) fn voice_map(video_id: &str) -> Option<Vec<u8>> {
    let path = voice_file(video_id)?;
    let bytes = std::fs::read(&path).ok()?;
    touch(&path);
    Some(bytes)
}

pub(crate) fn keep_voice_map(video_id: &str, bytes: &[u8]) {
    if cache_limit_mb() == 0 {
        return;
    }
    if voice_file(video_id).is_some_and(|path| write_atomic(&path, bytes).is_ok()) {
        trim_cache();
    }
}

/// Everything in the cache, the songs and where their singing is, the least
/// recently played first.
fn cached() -> Vec<(PathBuf, u64, SystemTime)> {
    let mut files = listing(cache_dir(), AUDIO);
    files.extend(listing(cache_dir(), VOICE));
    files.sort_by_key(|f| f.2);
    files
}

/// Drops the least recently played tracks until the cache fits its limit.
fn trim_cache() {
    let limit = cache_limit_mb() * 1024 * 1024;
    let files = cached();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (path, size, _) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

pub fn clear_cache() {
    for (path, _, _) in cached() {
        let _ = std::fs::remove_file(path);
    }
}

/// Bytes used by the cache and by downloads.
pub fn usage() -> (u64, u64) {
    let sum = |folder, ext| listing(folder, ext).iter().map(|f| f.1).sum::<u64>();
    (
        cached().iter().map(|f| f.1).sum(),
        sum(downloads_dir(), AUDIO) + sum(downloads_dir(), COVER) + sum(downloads_dir(), LYRICS),
    )
}

pub fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

// --------------------------------------------------------------- downloads

fn index_file() -> Option<PathBuf> {
    Some(downloads_dir()?.join("index.json"))
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Song => "song",
        Kind::Album => "album",
        Kind::Artist => "artist",
        Kind::Playlist => "playlist",
        Kind::Other => "other",
    }
}

fn kind_from(name: &str) -> Kind {
    match name {
        "album" => Kind::Album,
        "artist" => Kind::Artist,
        "playlist" => Kind::Playlist,
        "other" => Kind::Other,
        _ => Kind::Song,
    }
}

fn load_index(state: &mut State) {
    let Some(text) = index_file().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let s = |e: &Value, k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
    for e in v["songs"].as_array().into_iter().flatten() {
        let Some(id) = s(e, "video") else { continue };
        // A song whose file went missing is no longer downloaded.
        if !download_file(&id).is_some_and(|p| p.is_file()) {
            continue;
        }
        let item = Item {
            kind: kind_from(&s(e, "kind").unwrap_or_default()),
            title: s(e, "title").unwrap_or_default(),
            subtitle: s(e, "subtitle").unwrap_or_default(),
            thumb: s(e, "thumb").unwrap_or_default(),
            duration: s(e, "duration").unwrap_or_default(),
            video_id: Some(id.clone()),
            playlist_id: s(e, "playlist"),
            browse_id: s(e, "browse"),
            params: s(e, "params"),
            artists: Item::artists_from_json(e.get("artist_links")),
            album: Item::album_from_json(e.get("album")),
            explicit: e.get("explicit").and_then(Value::as_bool).unwrap_or(false),
            ..Item::default()
        };
        state.downloads.insert(
            id,
            Saved {
                item,
                seconds: e["seconds"].as_f64().unwrap_or(0.0) as f32,
                at: e["at"].as_u64().unwrap_or(0),
            },
        );
    }
}

fn save_index(state: &State) {
    let songs: Vec<Value> = state
        .downloads
        .values()
        .map(|s| {
            let i = &s.item;
            let (artist_links, album) = i.links_json();
            json!({
                "kind": kind_name(i.kind),
                "title": i.title,
                "subtitle": i.subtitle,
                "thumb": i.thumb,
                "duration": i.duration,
                "video": i.video_id,
                "playlist": i.playlist_id,
                "browse": i.browse_id,
                "params": i.params,
                "artist_links": artist_links,
                "album": album,
                "explicit": i.explicit,
                "seconds": s.seconds,
                "at": s.at,
            })
        })
        .collect();
    if let Some(path) = index_file() {
        let _ = write_atomic(&path, json!({ "songs": songs }).to_string().as_bytes());
    }
}

/// Fetches the cover at a size that still looks sharp in the player.
fn save_cover(http: &ureq::Agent, item: &Item, video_id: &str) {
    let Some(path) = cover_file(video_id) else {
        return;
    };
    if let Some(bytes) = fetch_cover(http, item) {
        let _ = write_atomic(&path, &bytes);
    }
}

/// The cover, from the web, at the size downloads keep.
fn fetch_cover(http: &ureq::Agent, item: &Item) -> Option<Vec<u8>> {
    if item.thumb.is_empty() || item.thumb.starts_with("file:") {
        return None;
    }
    let url = if item.thumb.starts_with("//") {
        format!("https:{}", item.thumb)
    } else {
        crate::innertube::sized(&item.thumb, COVER_PX)
    };
    let response = http
        .get(&url)
        .set("User-Agent", crate::innertube::USER_AGENT)
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    use std::io::Read;
    response
        .into_reader()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

// ------------------------------------------------------------ save to file

/// The name a song is saved to a file under, "Artist - Title.m4a", with
/// what file systems refuse taken out.
pub fn file_name(item: &Item) -> String {
    let artist = song_artist(item);
    let name = if artist.is_empty() { item.title.clone() } else { format!("{artist} - {}", item.title) };
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .collect();
    // Windows refuses a name ending in a dot or space.
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_end_matches(['.', ' ']);
    let clean = if clean.is_empty() { "Song" } else { clean };
    // Room for the extension under the usual 255.
    let clean: String = clean.chars().take(200).collect();
    format!("{clean}.{AUDIO}")
}

/// Who a song is by, for its file: the linked artists, or the subtitle's.
fn song_artist(item: &Item) -> String {
    if item.artists.is_empty() {
        crate::history::artist_of(item)
    } else {
        item.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")
    }
}

/// Saves a song as an .m4a file at `path`, with its title, artist, album
/// and cover written into it, so other players show them. A download or
/// cached copy is used when there is one; otherwise the song is fetched
/// (and kept in the cache). Blocks, so run it on a worker.
pub fn save_to_file(
    resolver: Option<&dyn Resolver>,
    http: &ureq::Agent,
    item: &Item,
    path: &std::path::Path,
) -> Result<(), String> {
    let video_id = item.video_id.as_deref().ok_or("That is not a song")?;
    let bytes = match saved_file(video_id).and_then(|p| std::fs::read(p).ok()) {
        Some(bytes) => bytes,
        None => {
            let resolver = resolver.ok_or("Playback is not set up yet")?;
            let stream = resolver.resolve(video_id)?;
            let bytes = crate::audio::fetch_all_with(&stream.url, &stream.headers, None)?;
            store_cache(video_id, &bytes);
            bytes
        }
    };
    std::fs::write(path, &bytes).map_err(|e| format!("Could not save the song: {e}"))?;
    // The details are a nicety: a file that takes none still plays.
    let cover = cover_file(video_id)
        .filter(|_| is_downloaded(video_id))
        .and_then(|p| std::fs::read(p).ok())
        .or_else(|| fetch_cover(http, item));
    if let Err(e) = tag(path, item, cover) {
        eprintln!("save to file: no details written: {e}");
    }
    Ok(())
}

/// Writes a song's details into the .m4a at `path`.
fn tag(path: &std::path::Path, item: &Item, cover: Option<Vec<u8>>) -> Result<(), String> {
    let mut tag = mp4ameta::Tag::read_from_path(path).map_err(|e| e.to_string())?;
    tag.set_title(item.title.clone());
    let artist = song_artist(item);
    if !artist.is_empty() {
        tag.set_artist(artist.clone());
        tag.set_album_artist(artist);
    }
    if let Some((album, _)) = &item.album {
        tag.set_album(album.clone());
    }
    if let Some(cover) = cover {
        tag.set_artwork(mp4ameta::Img::jpeg(cover));
    }
    tag.write_to_path(path).map_err(|e| e.to_string())
}

/// Downloads one song. Blocks, so run it on a worker. A cached copy is
/// moved over instead of fetched again.
pub fn download(
    resolver: Option<&dyn crate::resolver::Resolver>,
    http: &ureq::Agent,
    item: &Item,
) -> Result<(), String> {
    let video_id = item.video_id.as_deref().ok_or("That is not a song")?;
    let target = download_file(video_id).ok_or("No local data folder")?;
    let mut seconds = 0.0;
    // At the download quality from Settings, not the playback one.
    let wanted = crate::settings::download_quality();
    let stream = resolver.map(|r| crate::settings::with_quality(wanted, || r.resolve(video_id)));
    // A cached copy is kept if it's as good as that (or the link can't be
    // had, offline).
    let cached = cache_file(video_id).filter(|p| p.is_file()).filter(|p| match &stream {
        Some(Ok(stream)) if stream.duration > 0.0 => {
            let size = std::fs::metadata(p).map_or(0, |m| m.len());
            let kbps = size as f64 * 8.0 / stream.duration as f64 / 1000.0;
            crate::resolver::kbps(&stream.url).is_none_or(|want| kbps >= want as f64 * 0.85)
        }
        _ => true,
    });
    let moved = cached.is_some_and(|from| {
        std::fs::create_dir_all(target.parent().unwrap()).is_ok()
            && std::fs::rename(&from, &target).is_ok()
    });
    if !moved {
        let stream = stream.ok_or("Playback is not set up yet")??;
        seconds = stream.duration;
        // Shows on the song's row, every couple of percent.
        let id = video_id.to_string();
        let shown = Mutex::new(0.0f32);
        let report = move |so_far: u64, whole: u64| {
            let done = (so_far as f32 / whole.max(1) as f32).min(1.0);
            let mut last = shown.lock().unwrap();
            if done - *last >= 0.02 || done >= 1.0 {
                *last = done;
                state().progress.insert(id.clone(), done);
                EVENTS.emit(Event::Progress(id.clone()));
            }
        };
        let bytes =
            crate::audio::fetch_all_with(&stream.url, &stream.headers, Some(Box::new(report)))?;
        write_atomic(&target, &bytes).map_err(|e| format!("Could not save the song: {e}"))?;
        crate::analysis::submit(video_id, &bytes);
    }
    save_cover(http, item, video_id);
    let mut state = state();
    let mut item = item.clone();
    item.kind = Kind::Song;
    state.downloads.insert(
        video_id.to_string(),
        Saved {
            item,
            seconds,
            at: now(),
        },
    );
    save_index(&state);
    Ok(())
}

/// Albums with downloads saved before album tracks named their artist.
/// Those songs carry a play count where the artist belongs.
fn uncredited_albums() -> Vec<String> {
    let state = state();
    let mut albums: Vec<String> = state
        .downloads
        .values()
        .filter(|s| s.item.artists.is_empty())
        .filter_map(|s| s.item.album.as_ref().map(|(_, id)| id.clone()))
        .filter(|id| id.starts_with("MPREb_"))
        .collect();
    albums.sort();
    albums.dedup();
    albums
}

/// Takes the artist and subtitle of fresh tracks into saved songs that
/// have no artist. True when any changed.
fn credit(tracks: &[Item]) -> bool {
    let mut state = state();
    let mut changed = false;
    for track in tracks.iter().filter(|t| !t.artists.is_empty()) {
        let Some(saved) = track.video_id.as_deref().and_then(|id| state.downloads.get_mut(id)) else {
            continue;
        };
        if saved.item.artists.is_empty() {
            saved.item.artists = track.artists.clone();
            saved.item.subtitle = track.subtitle.clone();
            changed = true;
        }
    }
    if changed {
        save_index(&state);
    }
    changed
}

/// The title of a downloaded song.
pub fn title_of(video_id: &str) -> Option<String> {
    state().downloads.get(video_id).map(|s| s.item.title.clone())
}

/// Deletes a download, its cover and its lyrics. Blocks on the disk.
pub fn remove(video_id: &str) {
    let mut state = state();
    if state.downloads.remove(video_id).is_none() {
        return;
    }
    save_index(&state);
    drop(state);
    crate::lyrics_saved::forget(video_id);
    if let Some(folder) = downloads_dir().filter(|_| safe(video_id)) {
        delete_files(&folder, video_id);
    }
}

/// Deletes everything kept in `folder` for a download.
fn delete_files(folder: &std::path::Path, video_id: &str) {
    for extension in [AUDIO, COVER, LYRICS] {
        let _ = std::fs::remove_file(folder.join(format!("{video_id}.{extension}")));
    }
}

/// One download at a time, in the order asked, so a whole album does not
/// start forty stream lookups and downloads at once.
fn workers() -> &'static Mutex<crate::pool::Pool> {
    static POOL: OnceLock<Mutex<crate::pool::Pool>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(crate::pool::Pool::new("save", 1)))
}

// ------------------------------------------------------------------- queue

/// Queues songs to download in the background. Songs already saved or on
/// their way are skipped. Returns the songs queued; each one's result
/// comes back as `Event::Finished`.
pub fn queue(
    resolver: Option<Arc<dyn Resolver>>,
    http: &ureq::Agent,
    items: Vec<Item>,
) -> Vec<Item> {
    let fresh: Vec<Item> = {
        let mut state = state();
        items
            .into_iter()
            .filter(|i| {
                i.video_id.as_deref().is_some_and(|id| {
                    safe(id) && !state.downloads.contains_key(id) && state.busy.insert(id.into())
                })
            })
            .collect()
    };
    state().saving.extend(
        fresh
            .iter()
            .filter_map(|i| Some((i.video_id.clone()?, i.title.clone()))),
    );
    let total = fresh.len();
    for (n, item) in fresh.iter().cloned().enumerate() {
        let resolver = resolver.clone();
        let http = http.clone();
        workers().lock().unwrap().run(move || {
            let result = download(resolver.as_deref(), &http, &item);
            let video_id = item.video_id.clone().unwrap_or_default();
            {
                let mut state = state();
                state.busy.remove(&video_id);
                state.progress.remove(&video_id);
                state.saving.retain(|(id, _)| *id != video_id);
            }
            if result.is_ok() {
                crate::lyrics_saved::want(&video_id, false);
            }
            EVENTS.emit(Event::Finished {
                item,
                result,
                n,
                total,
            });
        });
    }
    fresh
}

/// Fills in the artist of downloads saved without one, from their album
/// pages. Blocks on the network; a no-op once every song is credited.
/// True when any changed.
pub fn repair(client: &Client) -> bool {
    let mut changed = false;
    for id in uncredited_albums() {
        if let Ok(page) = client.browse(&id, None) {
            let tracks: Vec<Item> = page.shelves.into_iter().flat_map(|s| s.items).collect();
            changed |= credit(&tracks);
        }
    }
    changed
}

/// Fetches the whole of a track into the cache, so it starts at once and
/// keeps playing if the connection drops. Blocks on the network. Does
/// nothing when the cache is off or the track is already here.
pub fn fetch_ahead(resolver: &dyn Resolver, video_id: &str) {
    if cache_limit_mb() == 0 || has_local(video_id) {
        return;
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut state = state();
        if !state.busy.insert(video_id.to_string()) {
            return;
        }
        state.ahead.insert(video_id.to_string(), stop.clone());
    }
    let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
    if let Ok(stream) = resolver.resolve(video_id) {
        if !stopped() {
            if let Ok(bytes) = crate::audio::fetch_all_until(&stream.url, &stream.headers, stop.clone()) {
                store_cache(video_id, &bytes);
            }
        }
    }
    let mut state = state();
    state.busy.remove(video_id);
    state.ahead.remove(video_id);
}

/// Stops fetching ahead every song but `keep`: one taken out of the queue,
/// or moved back, no longer holds a worker or the connection up for the
/// song that is next now.
pub fn keep_ahead(keep: &[&str]) {
    for (id, stop) in &state().ahead {
        if !keep.contains(&id.as_str()) {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// The storage line in Settings.
pub fn storage_note() -> String {
    let (cache, saved) = usage();
    format!(
        "Cache {} of {} • Downloads {}",
        size_text(cache),
        match cache_limit_mb() {
            0 => "off".to_string(),
            mb => size_text(mb * 1024 * 1024),
        },
        size_text(saved),
    )
}

/// Which of `CACHE_CHOICES` is in use.
pub fn cache_choice() -> usize {
    let limit = cache_limit_mb();
    CACHE_CHOICES.iter().position(|&c| c == limit).unwrap_or(2)
}

/// Which of `CACHE_CHOICES` turning the cache on brings back: the last
/// size it had, or the default if it never had one.
pub fn cache_last_choice() -> usize {
    crate::store::load("cache-last")
        .and_then(|text| text.trim().parse::<u64>().ok())
        .and_then(|mb| CACHE_CHOICES.iter().position(|&c| c == mb))
        .filter(|&choice| choice > 0)
        .unwrap_or(2)
}

/// The size in MB of one of `CACHE_CHOICES`.
pub fn choice_mb(choice: i32) -> u64 {
    CACHE_CHOICES
        .get(choice.max(0) as usize)
        .copied()
        .unwrap_or(DEFAULT_CACHE_MB)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_ids_reach_the_disk() {
        assert!(safe("dQw4w9WgXcQ"));
        assert!(!safe("../evil"));
        assert!(!safe("a b"));
        assert!(!safe(""));
    }

    #[test]
    fn a_removed_download_takes_its_lyrics_along() {
        let folder = std::env::temp_dir().join(format!("tonearm-offline-{}", std::process::id()));
        for name in ["gone.m4a", "gone.jpg", "gone.lyrics", "stays.lyrics"] {
            write_atomic(&folder.join(name), b"x").unwrap();
        }
        delete_files(&folder, "gone");
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name()).collect();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(left, ["stays.lyrics"], "and no .part of a file written whole");
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size_text(5 * 1024 * 1024), "5 MB");
        assert_eq!(size_text(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }
}
