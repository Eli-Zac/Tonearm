//! Your Spotify library in Tonearm: your playlists and Liked Songs.
//!
//! They are read with the web player token that Canvas already gets from
//! the `sp_dc` cookie (see `canvas.rs`), so they are whatever your Spotify
//! account sees, private playlists and Spotify's own mixes included. The
//! public Web API answers that token with 429 at once, so we ask what the
//! web player itself asks: its GraphQL endpoint, "pathfinder", where each
//! query is named and known by a hash. When Spotify changes a query its
//! hash stops working, the library says so, and the hashes below need
//! updating from the web player.
//!
//! Tonearm plays from YouTube Music, so each song is then matched to its
//! YouTube Music song (see `find`), and the matches are kept on disk so a
//! song is only looked up once.

use crate::innertube::model::{Header, Item, Kind, Page, PageKind, Shelf};
use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// The web player's queries: your library's playlists, a playlist's
/// songs, Liked Songs, an artist and an album.
const LIBRARY: (&str, &str) = ("libraryV3", "973e511ca44261fda7eebac8b653155e7caee3675abb4fb110cc1b8c78b091c3");
const PLAYLIST: (&str, &str) = ("fetchPlaylist", "346811f856fb0b7e4f6c59f8ebea78dd081c6e2fb01b77c954b26259d5fc6763");
const LIKED_SONGS: (&str, &str) = ("fetchLibraryTracks", "087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240");
const ARTIST: (&str, &str) = ("queryArtistOverview", "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7");
const ALBUM: (&str, &str) = ("getAlbum", "0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f");
/// Spotify's own Liked Songs picture, the purple heart.
pub const LIKED_COVER: &str = "https://misc.scdn.co/liked-songs/liked-songs-640.png";
/// A request to Spotify's servers made as its web player makes it, signed
/// with `token`.
pub(crate) fn as_web_player(request: ureq::Request, token: &str) -> ureq::Request {
    request
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/json")
        .set("App-Platform", "WebPlayer")
        .set("Origin", "https://open.spotify.com")
        .set("Referer", "https://open.spotify.com/")
        .set("User-Agent", USER_AGENT)
}

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
/// The browse ids Spotify pages open with, so they go through the same
/// routes, history and play buttons as YouTube Music pages.
pub const PREFIX: &str = "spotify:";
pub const LIKED: &str = "spotify:liked";
/// Spotify's DJ, the same playlist id for everyone; left out of the library.
const DJ: &str = "37i9dQZF1EYkqdzj48dyYq";

/// A playlist in your library.
#[derive(Clone, Debug, Default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub thumb: String,
    pub count: u64,
    pub about: String,
    /// Whether this account may add songs to it and take them out: its
    /// own playlists and ones it collaborates on, not Spotify's mixes.
    pub editable: bool,
    /// This account made it, so may also rename it. Only a playlist's own
    /// page says.
    pub own: bool,
    /// Its owner, as "spotify:user:…".
    pub owner_uri: String,
    /// When Spotify says it was last played, in unix seconds; 0 when it
    /// doesn't say.
    pub played_at: i64,
}

/// A song in a playlist or in Liked Songs.
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub thumb: String,
    pub duration_ms: u64,
    pub explicit: bool,
    /// Its place in a playlist, which taking it out needs. Empty in Liked
    /// Songs and search results.
    pub uid: String,
    /// In a Blend: the listeners it is there for, as Spotify shows them
    /// beside the song. Empty elsewhere.
    pub listeners: Vec<Listener>,
}

/// One of a Blend's listeners a song is there for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listener {
    pub name: String,
    pub image: String,
    /// Why it is there for them, in Spotify's words: "Listened to this
    /// song", "Listened to this artist".
    pub note: String,
}

/// The listeners a playlist entry is there for, from a Blend's
/// `multiUserAttributionMetadata` attribute: names and pictures.
fn listeners_of(entry: &Value) -> Vec<Listener> {
    let metadata = entry
        .get("attributes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|a| a.get("key").and_then(Value::as_str) == Some("multiUserAttributionMetadata"))
        .and_then(|a| a.get("value").and_then(Value::as_str))
        .and_then(|v| serde_json::from_str::<Value>(v).ok());
    metadata
        .as_ref()
        .and_then(|m| m.get("attributed_users"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|u| Listener {
            name: text(u, "/display_name"),
            image: text(u, "/image_url"),
            note: text(u, "/description"),
        })
        .filter(|l| !l.name.is_empty() || !l.image.is_empty())
        .collect()
}

/// Everyone a Blend is for, in the order they first come up in its songs.
pub fn listeners(tracks: &[Track]) -> Vec<Listener> {
    let mut all: Vec<Listener> = Vec::new();
    for listener in tracks.iter().flat_map(|t| &t.listeners) {
        if !all.iter().any(|l| l.name == listener.name) {
            all.push(listener.clone());
        }
    }
    all
}

impl Track {
    pub fn duration_secs(&self) -> f32 {
        self.duration_ms as f32 / 1000.0
    }
}

// --------------------------------------------------------------------- api

/// One pathfinder query. Spotify sometimes asks for a short wait first.
fn query(http: &ureq::Agent, token: &str, (name, hash): (&str, &str), variables: Value) -> Result<Value, String> {
    let body = json!({
        "variables": variables,
        "operationName": name,
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } },
    })
    .to_string();
    let call = || {
        as_web_player(http.post(PATHFINDER), token)
            .set("Content-Type", "application/json;charset=UTF-8")
            .send_string(&body)
    };
    let mut response = call();
    // Spotify closes connections left idle, and a request sent down one
    // fails at once ("forcibly closed", os error 10054). Queries only
    // read, so it goes again, on a new connection.
    if matches!(response, Err(ureq::Error::Transport(_))) {
        response = call();
    }
    // Its servers fail now and then (500, 502, 503) and answer the same
    // query a moment later.
    if matches!(response, Err(ureq::Error::Status(500..=599, _))) {
        std::thread::sleep(std::time::Duration::from_millis(500));
        response = call();
    }
    for _ in 0..3 {
        let wait = match &response {
            Err(ureq::Error::Status(429, r)) => r
                .header("Retry-After")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(2),
            _ => break,
        };
        if wait > 10 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(wait.max(1)));
        response = call();
    }
    let root: Value = match response {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(401, _)) => {
            crate::spotify_token::forget_token();
            return Err("Spotify signed Tonearm out. Copy a fresh sp_dc cookie in Settings.".into());
        }
        Err(ureq::Error::Status(429, _)) => return Err("Spotify is busy. Try again in a minute.".into()),
        Err(ureq::Error::Status(code, _)) => return Err(format!("Spotify's {name} answered {code}")),
        Err(e) => return Err(format!("Could not reach Spotify: {e}")),
    };
    if let Some(message) = root.pointer("/errors/0/message").and_then(Value::as_str) {
        // A changed query comes back as an unknown hash.
        return Err(format!("Spotify's {name} failed: {message}"));
    }
    Ok(root)
}

/// Where the pages after the first start, when it held `len` of `total`.
/// Guards against a list that never ends: 100 pages at most.
fn later_pages(len: usize, total: u64) -> Vec<u64> {
    (len as u64..total).step_by(len.max(1)).take(if len == 0 { 0 } else { 99 }).collect()
}

/// Pages through a query, `limit` at a time, the pages after the first a
/// few at once. `list` points at the paged object in a response, which has
/// `items` and `totalCount`. `first` gets the first whole response, even
/// when it has no items, and `each` gets the whole response and one item,
/// in the list's order.
#[allow(clippy::too_many_arguments)]
fn paged(
    http: &ureq::Agent,
    token: &str,
    op: (&str, &str),
    limit: u64,
    vars: Value,
    list: &str,
    mut first: impl FnMut(&Value),
    mut each: impl FnMut(&Value, &Value),
) -> Result<(), String> {
    let read = |offset: u64| {
        let mut v = vars.clone();
        v["offset"] = json!(offset);
        v["limit"] = json!(limit);
        query(http, token, op, v)
    };
    let mut give = |root: &Value| -> Result<(usize, u64), String> {
        let paged = root
            .pointer(list)
            .ok_or_else(|| format!("Spotify's {} sent nothing", op.0))?;
        let items = paged.get("items").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        for item in items {
            each(root, item);
        }
        Ok((items.len(), paged.get("totalCount").and_then(Value::as_u64).unwrap_or(0)))
    };
    let root = read(0)?;
    first(&root);
    let (len, total) = give(&root)?;
    for offsets in later_pages(len, total).chunks(4) {
        let pages: Vec<Result<Value, String>> = std::thread::scope(|scope| {
            let read = &read;
            let reading: Vec<_> = offsets.iter().map(|&at| scope.spawn(move || read(at))).collect();
            reading.into_iter().map(|r| r.join().unwrap_or_else(|_| Err("Reading Spotify failed".into()))).collect()
        });
        for page in pages {
            give(&page?)?;
        }
    }
    Ok(())
}

fn text(v: &Value, pointer: &str) -> String {
    v.pointer(pointer).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The source nearest `want` pixels wide from an image's sources, which
/// Spotify lists in no fixed order.
fn source(sources: Option<&Value>, want: u64) -> String {
    let list = sources.and_then(Value::as_array).cloned().unwrap_or_default();
    let width = |v: &Value| v.get("width").and_then(Value::as_u64).unwrap_or(want);
    list.iter()
        .min_by_key(|v| width(v).abs_diff(want))
        .and_then(|v| v.get("url").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

/// Descriptions come as HTML, with links and entities in them.
fn html_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// A song's `data` object, from a playlist or Liked Songs. Podcast
/// episodes and local files have no track uri and are left out: neither
/// can be found on YouTube Music.
fn track_of(data: &Value, uri: &str) -> Option<Track> {
    let id = uri.strip_prefix("spotify:track:")?.to_string();
    let title = text(data, "/name");
    if title.is_empty() {
        return None;
    }
    let artists = data
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|a| text(a, "/profile/name"))
        .filter(|n| !n.is_empty())
        .collect();
    let duration = data
        .pointer("/trackDuration/totalMilliseconds")
        .or_else(|| data.pointer("/duration/totalMilliseconds"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(Track {
        id,
        title,
        artists,
        album: text(data, "/albumOfTrack/name"),
        thumb: source(data.pointer("/albumOfTrack/coverArt/sources"), 300),
        duration_ms: duration,
        explicit: text(data, "/contentRating/label") == "EXPLICIT",
        uid: String::new(),
        listeners: Vec::new(),
    })
}

/// Your playlists, the ones you made and the ones you follow, in your
/// library's order. Liked Songs is not among them: see `liked`.
pub fn playlists(http: &ureq::Agent, cookie: &str) -> Result<Vec<Playlist>, String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    let vars = json!({
        "filters": ["Playlists"],
        "order": null,
        "textFilter": "",
        "features": ["LIKED_SONGS", "YOUR_EPISODES_V2", "PRERELEASES", "EVENTS"],
        "flatten": true,
        "expandedFolders": [],
        "folderUri": null,
        "includeFoldersWhenFlattening": false,
    });
    let mut lists: Vec<Playlist> = Vec::new();
    paged(http, &token, LIBRARY, 50, vars, "/data/me/libraryV3", |_| {}, |_, entry| {
        let item = &entry["item"];
        let data = &item["data"];
        if data.get("__typename").and_then(Value::as_str) != Some("Playlist") {
            return;
        }
        let uri = text(item, "/_uri");
        let Some(id) = uri.strip_prefix("spotify:playlist:") else { return };
        let name = text(data, "/name");
        // Spotify's DJ has no songs to read: Spotify's own apps make it
        // as it plays, with a voice between songs. It opened empty here.
        if name.is_empty() || id == DJ {
            return;
        }
        // One played between two pages moves up, and the next page repeats one.
        if lists.iter().any(|l| l.id == id) {
            return;
        }
        lists.push(Playlist {
            id: id.to_string(),
            name,
            owner: text(data, "/ownerV2/data/name"),
            thumb: source(data.pointer("/images/items/0/sources"), 300),
            count: 0,
            about: html_text(&text(data, "/description")),
            // Only a playlist's own page says; see `playlist`.
            editable: false,
            own: false,
            owner_uri: text(data, "/ownerV2/data/uri"),
            played_at: seconds_at(&text(entry, "/playedAt/isoString")),
        });
    })?;
    Ok(lists)
}

/// A date as Spotify writes it ("2026-12-16T09:43:30Z"), in unix seconds;
/// 0 when it isn't one.
fn seconds_at(date: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(date).map_or(0, |at| at.timestamp())
}

/// When each of your Spotify playlists was last played on Spotify, by
/// Tonearm's id for it, from the list last fetched.
pub fn playlists_played() -> Vec<(String, i64)> {
    let lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let lists = lists.iter().flat_map(|(_, lists)| lists);
    lists.filter(|l| l.played_at > 0).map(|l| (playlist_key(&l.id), l.played_at)).collect()
}

/// Your Liked Songs, newest first.
pub fn liked(http: &ureq::Agent, cookie: &str) -> Result<Vec<Track>, String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    let mut tracks = Vec::new();
    paged(http, &token, LIKED_SONGS, 100, json!({}), "/data/me/library/tracks", |_| {}, |_, entry| {
        let wrapper = &entry["track"];
        let uri = match wrapper.get("_uri").and_then(Value::as_str) {
            Some(uri) => uri.to_string(),
            None => text(wrapper, "/data/uri"),
        };
        tracks.extend(track_of(&wrapper["data"], &uri));
    })?;
    with_songs(|songs| songs.insert(LIKED.to_string(), (Instant::now(), tracks.clone())));
    Ok(tracks)
}

/// A playlist and its songs.
pub fn playlist(http: &ureq::Agent, cookie: &str, id: &str) -> Result<(Playlist, Vec<Track>), String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    let vars = json!({ "uri": format!("spotify:playlist:{id}"), "enableWatchFeedEntrypoint": false });
    let mut head: Option<Playlist> = None;
    let mut tracks = Vec::new();
    // From the first page, songs or not: an empty playlist still has its
    // name, and may still be yours to fill.
    let first = |root: &Value| {
        let p = &root["data"]["playlistV2"];
        head = Some(Playlist {
            id: id.to_string(),
            name: text(p, "/name"),
            owner: text(p, "/ownerV2/data/name"),
            thumb: source(p.pointer("/images/items/0/sources"), 640),
            count: p.pointer("/content/totalCount").and_then(Value::as_u64).unwrap_or(0),
            about: html_text(&text(p, "/description")),
            editable: p
                .pointer("/currentUserCapabilities/canEditItems")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            own: p
                .pointer("/currentUserCapabilities/canAdministratePermissions")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            owner_uri: text(p, "/ownerV2/data/uri"),
            played_at: 0,
        });
    };
    paged(http, &token, PLAYLIST, 100, vars, "/data/playlistV2/content", first, |_, entry| {
        let item = &entry["itemV2"];
        let data = &item["data"];
        let uri = match data.get("uri").and_then(Value::as_str) {
            Some(uri) => uri.to_string(),
            None => text(item, "/_uri"),
        };
        if let Some(mut track) = track_of(data, &uri) {
            track.uid = text(entry, "/uid");
            track.listeners = listeners_of(entry);
            tracks.push(track);
        }
    })?;
    let head = head.unwrap_or(Playlist { id: id.to_string(), ..Playlist::default() });
    with_songs(|songs| songs.insert(id.to_string(), (Instant::now(), tracks.clone())));
    Ok((head, tracks))
}

/// Each playlist's songs as last read, by its id ([`LIKED`] for Liked
/// Songs), for the ticks in Add to playlist. One changed here is read again.
static SONGS: Mutex<Option<HashMap<String, (Instant, Vec<Track>)>>> = Mutex::new(None);
const SONGS_FRESH: Duration = Duration::from_secs(10 * 60);

fn with_songs<T>(f: impl FnOnce(&mut HashMap<String, (Instant, Vec<Track>)>) -> T) -> T {
    f(SONGS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

fn songs_cached(http: &ureq::Agent, cookie: &str, id: &str) -> Result<Vec<Track>, String> {
    let kept = with_songs(|songs| songs.get(id).filter(|(at, _)| at.elapsed() < SONGS_FRESH).map(|(_, t)| t.clone()));
    match kept {
        Some(tracks) => Ok(tracks),
        None if id == LIKED => liked(http, cookie),
        None => playlist(http, cookie, id).map(|(_, tracks)| tracks),
    }
}

/// A song's copies in a playlist: every one of the Spotify song it is, or
/// else the one that is the same song under another id.
fn copies_of<'a>(tracks: &'a [Track], item: &Item, spotify_id: Option<&str>) -> Vec<&'a Track> {
    let same: Vec<&Track> = tracks.iter().filter(|t| Some(t.id.as_str()) == spotify_id).collect();
    if !same.is_empty() {
        return same;
    }
    same_song_in(tracks, item).map(|n| &tracks[n]).into_iter().collect()
}

/// Whether the song is in Liked Songs. Blocks while they are read, the
/// first time for a while.
pub fn is_liked(item: &Item) -> Result<bool, String> {
    let (http, cookie) = session()?;
    let tracks = songs_cached(&http, &cookie, LIKED)?;
    if same_song_in(&tracks, item).is_some() {
        return Ok(true);
    }
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let track = find_on_spotify(&http, &token, item)?;
    Ok(track.is_some_and(|track| tracks.iter().any(|t| t.id == track.id)))
}

/// Calls `found` with Liked Songs and each of the user's own playlists (as
/// `playlist_key`) that has the song, as they are read, a few at a time.
pub fn playlists_with(item: &Item, found: impl Fn(String) + Sync) -> Result<(), String> {
    let mut lists = vec![(LIKED.to_string(), LIKED.to_string())];
    lists.extend(own_playlist_details()?.into_iter().map(|l| (playlist_key(&l.id), l.id)));
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let track = find_on_spotify(&http, &token, item).ok().flatten();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while let Some((key, id)) = lists.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let tracks = match songs_cached(&http, &cookie, id) {
                        Ok(tracks) => tracks,
                        Err(e) => {
                            eprintln!("Add to playlist couldn't check {key}: {e}");
                            continue;
                        }
                    };
                    if !copies_of(&tracks, item, track.as_ref().map(|t| t.id.as_str())).is_empty() {
                        found(key.clone());
                    }
                }
            });
        }
    });
    Ok(())
}

/// Takes a song out of a Spotify playlist or Liked Songs, by the song: Add
/// to playlist's untick. Read afresh first, so it is the place it has now.
pub fn remove_item(playlist: &str, item: &Item) -> Result<(), String> {
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let track = find_on_spotify(&http, &token, item)?;
    let spotify_id = track.as_ref().map(|t| t.id.as_str());
    if playlist == LIKED {
        let tracks = liked(&http, &cookie)?;
        let ids: Vec<String> = copies_of(&tracks, item, spotify_id).iter().map(|t| t.id.clone()).collect();
        return like_tracks(&http, &cookie, &ids, false);
    }
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let (_, tracks) = self::playlist(&http, &cookie, id)?;
    let places: Vec<String> = copies_of(&tracks, item, spotify_id).iter().map(|t| t.uid.clone()).collect();
    remove_tracks(&http, &cookie, id, &places)
}

/// Spotify's own answer for a playlist's first songs, as it comes, for
/// looking into what it sends (`--probe spotify-raw`).
pub fn playlist_raw(http: &ureq::Agent, cookie: &str, id: &str) -> Result<Value, String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    let vars = json!({ "uri": format!("spotify:playlist:{id}"), "enableWatchFeedEntrypoint": false, "offset": 0, "limit": 25 });
    query(http, &token, PLAYLIST, vars)
}

/// A cheap fingerprint of a playlist or of Liked Songs, which changes
/// whenever a song is added or taken out: a playlist's revision, or Liked
/// Songs' count and newest song.
pub fn fingerprint(http: &ureq::Agent, cookie: &str, id: &str) -> Result<String, String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    if id == LIKED {
        let root = query(http, &token, LIKED_SONGS, json!({ "offset": 0, "limit": 1 }))?;
        let list = root.pointer("/data/me/library/tracks").ok_or("Spotify sent nothing")?;
        let count = list.get("totalCount").and_then(Value::as_u64).unwrap_or(0);
        return Ok(format!("{count}|{}", text(list, "/items/0/track/_uri")));
    }
    let playlist_id = id
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_prefix("playlist:"))
        .ok_or("Not a Spotify playlist")?;
    let vars = json!({
        "uri": format!("spotify:playlist:{playlist_id}"),
        "offset": 0,
        "limit": 1,
        "enableWatchFeedEntrypoint": false,
    });
    let root = query(http, &token, PLAYLIST, vars)?;
    let p = &root["data"]["playlistV2"];
    let count = p.pointer("/content/totalCount").and_then(Value::as_u64).unwrap_or(0);
    Ok(format!("{}|{count}", text(p, "/revisionId")))
}

/// Your playlists, kept for a few minutes so going back to Library does
/// not ask Spotify again.
static LISTS: Mutex<Option<(Instant, Vec<Playlist>)>> = Mutex::new(None);
const LISTS_FRESH: Duration = Duration::from_secs(5 * 60);

pub fn playlists_cached(http: &ureq::Agent, cookie: &str) -> Result<Vec<Playlist>, String> {
    if let Some((at, lists)) = LISTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < LISTS_FRESH {
            return Ok(lists.clone());
        }
    }
    let lists = playlists(http, cookie)?;
    *LISTS.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), lists.clone()));
    Ok(lists)
}

/// Forgets what was read, when Spotify is signed in to or out of.
pub fn account_changed() {
    crate::spotify_token::forget_token();
    forget_playlists();
    crate::liked_by::forget();
}

/// Drops the kept playlists, when the account signed in changes.
pub fn forget_playlists() {
    *LISTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    with_songs(HashMap::clear);
}

// ------------------------------------------------------------------- edits
//
// What two-way sync changes on Spotify, done as the web player does it:
// its own mutations through pathfinder, and its playlist service for a new
// playlist. None of this is a published API, so a change on Spotify's side
// shows up as an error here rather than as a wrong edit.

const ADD_TO_PLAYLIST: (&str, &str) = ("addToPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a");
const REMOVE_FROM_PLAYLIST: (&str, &str) =
    ("removeFromPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a");
const ADD_TO_LIBRARY: (&str, &str) = ("addToLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148");
const REMOVE_FROM_LIBRARY: (&str, &str) =
    ("removeFromLibrary", "896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148");
const PROFILE: (&str, &str) = ("profileAttributes", "08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0");
const SEARCH_TRACKS: (&str, &str) = ("searchTracks", "b02683192a98dde7966b5e6655a79eeb62713eab703eda9902c932818dd52751");
const PLAYLIST_SERVICE: &str = "https://spclient.wg.spotify.com/playlist/v2";

/// A mutation's answer can carry its own error without a failing status.
fn mutate(http: &ureq::Agent, token: &str, op: (&str, &str), variables: Value) -> Result<(), String> {
    let root = query(http, token, op, variables)?;
    let failed = root
        .pointer("/data")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|data| data.values())
        .find_map(|v| {
            let kind = v.get("__typename").and_then(Value::as_str)?;
            kind.ends_with("Error").then(|| text(v, "/message"))
        });
    match failed {
        Some(message) => Err(format!("Spotify's {} failed: {message}", op.0)),
        None => Ok(()),
    }
}

fn track_uris(ids: &[String]) -> Vec<String> {
    ids.iter().map(|id| format!("spotify:track:{id}")).collect()
}

/// Adds songs, by track id, to the end of a playlist, in order.
pub fn add_tracks(http: &ureq::Agent, cookie: &str, playlist_id: &str, ids: &[String]) -> Result<(), String> {
    with_songs(|songs| songs.remove(playlist_id));
    let token = crate::spotify_token::web_token(http, cookie)?;
    for batch in ids.chunks(100) {
        mutate(
            http,
            &token,
            ADD_TO_PLAYLIST,
            json!({
                "playlistItemUris": track_uris(batch),
                "playlistUri": format!("spotify:playlist:{playlist_id}"),
                "newPosition": { "moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null },
                "interactionId": null,
            }),
        )?;
    }
    Ok(())
}

/// Takes songs out of a playlist, by their places in it (`Track::uid`).
pub fn remove_tracks(http: &ureq::Agent, cookie: &str, playlist_id: &str, uids: &[String]) -> Result<(), String> {
    with_songs(|songs| songs.remove(playlist_id));
    let token = crate::spotify_token::web_token(http, cookie)?;
    for batch in uids.chunks(100) {
        mutate(
            http,
            &token,
            REMOVE_FROM_PLAYLIST,
            json!({ "playlistUri": format!("spotify:playlist:{playlist_id}"), "uids": batch }),
        )?;
    }
    Ok(())
}

/// Likes songs, or takes them out of Liked Songs.
pub fn like_tracks(http: &ureq::Agent, cookie: &str, ids: &[String], like: bool) -> Result<(), String> {
    with_songs(|songs| songs.remove(LIKED));
    let token = crate::spotify_token::web_token(http, cookie)?;
    for batch in ids.chunks(50) {
        let (op, vars) = if like {
            (ADD_TO_LIBRARY, json!({ "libraryItemUris": track_uris(batch), "interactionId": null }))
        } else {
            (REMOVE_FROM_LIBRARY, json!({ "libraryItemUris": track_uris(batch) }))
        };
        mutate(http, &token, op, vars)?;
    }
    Ok(())
}

/// The signed in account's username, which a new playlist is filed under.
fn username(http: &ureq::Agent, token: &str) -> Result<String, String> {
    let root = query(http, token, PROFILE, json!({}))?;
    let name = text(&root, "/data/me/profile/username");
    if name.is_empty() {
        return Err("Spotify did not say whose account this is".into());
    }
    Ok(name)
}

/// One change to the playlist service, in the web player's own form:
/// protobuf as JSON, which turns away any field it does not know, so the
/// bodies carry only what the web player's own encoder writes. `step`
/// names the change in an error.
fn playlist_service(http: &ureq::Agent, token: &str, step: &str, path: &str, body: Value) -> Result<Value, String> {
    let response = as_web_player(http.post(&format!("{PLAYLIST_SERVICE}{path}")), token)
        .set("Content-Type", "application/json;charset=UTF-8")
        .send_string(&body.to_string());
    match response {
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(401, _)) => {
            crate::spotify_token::forget_token();
            Err("Spotify signed Tonearm out. Copy a fresh sp_dc cookie in Settings.".into())
        }
        Err(ureq::Error::Status(code, r)) => {
            // Its reason, when it gives one, says what it wanted instead.
            let why: String = r.into_string().unwrap_or_default().chars().take(160).collect();
            eprintln!("spotify {step}: {code} {why}");
            Err(format!("Spotify would not {step} ({code})"))
        }
        Err(e) => Err(format!("Could not reach Spotify: {e}")),
    }
}

/// Makes a new, empty playlist in your library, at the top as Spotify
/// puts new ones, and gives its id.
pub fn create_playlist(http: &ureq::Agent, cookie: &str, name: &str) -> Result<String, String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    // A new playlist is one change to an empty one: its name. Only the
    // list of changes goes, with no "info" beside it, unlike the library
    // change below.
    let made = playlist_service(
        http,
        &token,
        "make the playlist",
        "/playlist",
        json!({
            "ops": [{
                "kind": "UPDATE_LIST_ATTRIBUTES",
                "updateListAttributes": { "newAttributes": { "values": { "name": name } } }
            }],
        }),
    )?;
    let uri = made.get("uri").and_then(Value::as_str).unwrap_or_default().to_string();
    let id = uri
        .strip_prefix("spotify:playlist:")
        .ok_or("Spotify did not make the playlist")?
        .to_string();
    // Made, but only in the library once it is in your list of playlists.
    let user = username(http, &token)?;
    let now = unix_now() * 1000;
    playlist_service(
        http,
        &token,
        "add the new playlist to your library",
        &format!("/user/{user}/rootlist/changes"),
        json!({
            "deltas": [{
                "ops": [{
                    "kind": "ADD",
                    "add": {
                        "addFirst": true,
                        "items": [{ "uri": uri, "attributes": { "timestamp": now.to_string() } }]
                    }
                }],
                "info": { "source": { "client": "WEBPLAYER" } },
            }],
        }),
    )?;
    *LISTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(id)
}

// ------------------------------------------------- editing your playlists
//
// Your own Spotify playlists take the edits a YouTube Music one does: Add
// to playlist, Remove from playlist, Edit order, and Edit playlist's name,
// description and Delete. `Client`'s playlist edits pass a Spotify browse
// id ("spotify:playlist:…") on to these, so both apps edit either kind the
// same way. The cookie is read from the settings saved on this device.

const MOVE_IN_PLAYLIST: (&str, &str) =
    ("moveItemsInPlaylist", "b907ad6b088d5bf7680fa81198996d58398c2d55dfcdf59fcc959e0be98a418a");

/// The Spotify playlist id in a browse id, when it is one.
pub fn playlist_id_of(id: &str) -> Option<&str> {
    id.strip_prefix(PREFIX)?.strip_prefix("playlist:")
}

fn session() -> Result<(ureq::Agent, String), String> {
    let cookie = crate::services::Settings::load().spotify_cookie;
    if cookie.is_empty() {
        return Err("Connect Spotify in Settings to change your Spotify playlists.".into());
    }
    Ok((crate::innertube::agent(Duration::from_secs(15)), cookie))
}

/// Your account's "spotify:user:…", kept once asked.
static ME: Mutex<Option<String>> = Mutex::new(None);

fn my_uri(http: &ureq::Agent, token: &str) -> Result<String, String> {
    if let Some(me) = ME.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(me);
    }
    let me = format!("spotify:user:{}", username(http, token)?);
    *ME.lock().unwrap_or_else(|e| e.into_inner()) = Some(me.clone());
    Ok(me)
}

/// The playlists you made, for Add to playlist: name and browse id.
pub fn own_playlists() -> Result<Vec<(String, String)>, String> {
    Ok(own_playlist_details()?.into_iter().map(|l| (l.name, playlist_key(&l.id))).collect())
}

/// The user's own Spotify playlists in full: cover and song count too,
/// for Add to playlist.
pub fn own_playlist_details() -> Result<Vec<Playlist>, String> {
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let me = my_uri(&http, &token)?;
    Ok(playlists_cached(&http, &cookie)?.into_iter().filter(|l| l.owner_uri == me).collect())
}

/// The id Tonearm uses for Spotify playlist `id`.
pub fn playlist_key(id: &str) -> String {
    format!("{PREFIX}playlist:{id}")
}

/// Adds a YouTube Music song to a Spotify playlist or Liked Songs, as the
/// Spotify song it is. Gives its place (`Track::uid`), or None when it was
/// in there already, so not added again, and for Liked Songs, which has no
/// places.
pub fn add_song(playlist: &str, item: &Item) -> Result<Option<String>, String> {
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let track = find_on_spotify(&http, &token, item)?
        .ok_or_else(|| format!("Spotify doesn\u{2019}t have {}", item.title))?;
    if playlist == LIKED {
        return like_tracks(&http, &cookie, std::slice::from_ref(&track.id), true).map(|()| None);
    }
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let (head, tracks) = self::playlist(&http, &cookie, id)?;
    if tracks.iter().any(|t| t.id == track.id) {
        return Ok(None);
    }
    add_tracks(&http, &cookie, id, std::slice::from_ref(&track.id))?;
    // Added at the end: its place is the last one.
    let vars = json!({
        "uri": format!("spotify:playlist:{id}"),
        "offset": head.count,
        "limit": 1,
        "enableWatchFeedEntrypoint": false,
    });
    let root = query(&http, &token, PLAYLIST, vars)?;
    let uid = text(&root, "/data/playlistV2/content/items/0/uid");
    Ok(Some(uid).filter(|u| !u.is_empty()))
}

/// Takes the song at `uid` out of a Spotify playlist.
pub fn remove_song(playlist: &str, uid: &str) -> Result<(), String> {
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let (http, cookie) = session()?;
    remove_tracks(&http, &cookie, id, &[uid.to_string()])
}

/// Edit order's Save on a Spotify playlist: the songs' places as the
/// playlist has them and as they should be. Moves only the songs that
/// have to, one at a time; says how many moved.
pub fn reorder(playlist: &str, before: &[String], after: &[String]) -> Result<usize, String> {
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let moves = crate::reorder::moves(before, after);
    if moves.is_empty() {
        return Ok(0);
    }
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    for (song, next) in &moves {
        let position = match next {
            Some(next) => json!({ "moveType": "BEFORE_UID", "fromUid": next }),
            None => json!({ "moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null }),
        };
        mutate(
            &http,
            &token,
            MOVE_IN_PLAYLIST,
            json!({ "playlistUri": format!("spotify:playlist:{id}"), "uids": [song], "newPosition": position }),
        )?;
    }
    Ok(moves.len())
}

/// Edit playlist's Save on a Spotify playlist: a new name, description or
/// both. An empty description takes it away.
pub fn edit_details(playlist: &str, name: Option<&str>, description: Option<&str>) -> Result<(), String> {
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let mut values = serde_json::Map::new();
    let mut gone = Vec::new();
    if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
        values.insert("name".into(), json!(name));
    }
    match description {
        Some("") => gone.push("LIST_DESCRIPTION"),
        Some(text) => {
            values.insert("description".into(), json!(text));
        }
        None => {}
    }
    if values.is_empty() && gone.is_empty() {
        return Ok(());
    }
    let mut attributes = json!({ "values": values });
    if !gone.is_empty() {
        attributes["noValue"] = json!(gone);
    }
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    playlist_service(
        &http,
        &token,
        "change the playlist",
        &format!("/playlist/{id}/changes"),
        json!({
            "deltas": [{
                "ops": [{ "kind": "UPDATE_LIST_ATTRIBUTES", "updateListAttributes": { "newAttributes": attributes } }],
                "info": { "source": { "client": "WEBPLAYER" } },
            }],
        }),
    )?;
    forget_playlists();
    Ok(())
}

/// Edit playlist's Delete on a Spotify playlist: out of your library, as
/// Spotify's own Delete does.
pub fn delete(playlist: &str) -> Result<(), String> {
    let id = playlist_id_of(playlist).ok_or("Not a Spotify playlist")?;
    let (http, cookie) = session()?;
    let token = crate::spotify_token::web_token(&http, &cookie)?;
    let user = username(&http, &token)?;
    playlist_service(
        &http,
        &token,
        "delete the playlist",
        &format!("/user/{user}/rootlist/changes"),
        json!({
            "deltas": [{
                "ops": [{
                    "kind": "REM",
                    "rem": { "items": [{ "uri": format!("spotify:playlist:{id}") }], "itemsAsKey": true }
                }],
                "info": { "source": { "client": "WEBPLAYER" } },
            }],
        }),
    )?;
    forget_playlists();
    Ok(())
}

// --------------------------------------------------------- the other way
//
// Two-way sync also needs a YouTube Music song's Spotify song. It is found
// by the same scoring as the other way, with the two swapped round.

/// A YouTube Music song as a Spotify song would be: its name, artists,
/// album and length, read from its title and subtitle.
fn as_track(item: &Item) -> Track {
    let artists: Vec<String> = if item.artists.is_empty() {
        vec![item.subtitle.split(" • ").next().unwrap_or("").to_string()]
    } else {
        item.artists.iter().map(|(n, _)| n.clone()).collect()
    };
    let secs = if item.duration.is_empty() { seconds_in(&item.subtitle).unwrap_or(0.0) } else { item.duration_secs() };
    Track {
        id: item.video_id.clone().unwrap_or_default(),
        title: video_title(&item.title, &artists),
        album: item.album.as_ref().map(|(n, _)| n.clone()).unwrap_or_default(),
        artists,
        duration_ms: (secs * 1000.0) as u64,
        ..Track::default()
    }
}

/// A Spotify song as a YouTube Music search result, for `score`.
fn as_result(track: &Track) -> Item {
    Item {
        kind: Kind::Song,
        title: track.title.clone(),
        subtitle: format!("{} • {} • {}", track.artists.join(", "), track.album, clock(track.duration_ms)),
        artists: track.artists.iter().map(|a| (a.clone(), None)).collect(),
        ..Item::default()
    }
}

/// Songs found on Spotify for a search.
pub fn search_tracks(http: &ureq::Agent, token: &str, words: &str, limit: u64) -> Result<Vec<Track>, String> {
    let root = query(
        http,
        token,
        SEARCH_TRACKS,
        json!({
            "searchTerm": words,
            "offset": 0,
            "limit": limit,
            "numberOfTopResults": 5,
            "includeAudiobooks": false,
            "includePreReleases": false,
            "includeAuthors": false,
        }),
    )?;
    Ok(root
        .pointer("/data/searchV2/tracksV2/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let data = &entry["item"]["data"];
            track_of(data, data.get("uri").and_then(Value::as_str)?)
        })
        .collect())
}

/// The Spotify song that is this YouTube Music song, or None. Remembered
/// either way, beside the matches the other way.
pub fn find_on_spotify(http: &ureq::Agent, token: &str, item: &Item) -> Result<Option<Track>, String> {
    let Some(video) = item.video_id.as_deref() else { return Ok(None) };
    if let Some(known) = known_track(video) {
        return Ok(known);
    }
    let want = as_track(item);
    let artist = want.artists.first().cloned().unwrap_or_default();
    let tries = [format!("{} {artist}", want.title), format!("{} {}", core_title_words(&want.title), want.artists.join(" "))];
    let mut best: Option<(f32, Track)> = None;
    for words in tries {
        if best.as_ref().is_some_and(|(s, _)| *s >= ENOUGH) {
            break;
        }
        // Spotify's order is its own guess at the best: it breaks ties.
        let found = search_tracks(http, token, &words, 10)?
            .into_iter()
            .enumerate()
            .filter_map(|(n, t)| Some((score(&want, &as_result(&t))? - 0.01 * n as f32, t)))
            .max_by(|a, b| {
                let fit = |(s, t): &(f32, Track)| s - other_cut(crate::explicit::is_explicit(item), t.explicit);
                fit(a).total_cmp(&fit(b))
            });
        if found.as_ref().map(|f| f.0) > best.as_ref().map(|b| b.0) {
            best = found;
        }
    }
    let found = best.filter(|(s, _)| *s >= ENOUGH).map(|(_, t)| t);
    remember_track(video, found.as_ref());
    Ok(found)
}

/// One person on a song's Credits card, as Spotify lists them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Credit {
    pub name: String,
    /// "Main Artist", "Producer", "Composer", in Spotify's order.
    pub roles: Vec<String>,
    /// Their Spotify page, which `page` opens.
    pub page: Option<String>,
}

const CREDITS_SERVICE: &str = "https://spclient.wg.spotify.com/track-credits-view/v0/experimental";

/// The credits of the Spotify song that is this YouTube Music song. None
/// when Spotify is not signed in, does not have the song, or says nothing.
pub fn credits_for(http: &ureq::Agent, cookie: &str, item: &Item) -> Option<Vec<Credit>> {
    if cookie.is_empty() {
        return None;
    }
    let said = |e: String| eprintln!("spotify credits: {e}");
    let token = crate::spotify_token::web_token(http, cookie).map_err(said).ok()?;
    let track = find_on_spotify(http, &token, item).map_err(said).ok()??;
    let credits = fetch_credits(http, &token, &track.id).map_err(said).ok()?;
    (!credits.is_empty()).then_some(credits)
}

fn fetch_credits(http: &ureq::Agent, token: &str, track: &str) -> Result<Vec<Credit>, String> {
    let url = format!("{CREDITS_SERVICE}/{track}/credits");
    let call = || {
        as_web_player(http.get(&url), token).call()
    };
    let mut response = call();
    // A connection Spotify closed while idle fails at once; reading goes again.
    if matches!(response, Err(ureq::Error::Transport(_))) {
        response = call();
    }
    match response {
        Ok(r) => Ok(credits_of(&r.into_json().map_err(|e| e.to_string())?)),
        Err(ureq::Error::Status(401, _)) => {
            crate::spotify_token::forget_token();
            Err("Spotify signed Tonearm out. Copy a fresh sp_dc cookie in Settings.".into())
        }
        Err(ureq::Error::Status(code, _)) => Err(format!("Spotify's credits answered {code}")),
        Err(e) => Err(format!("Could not reach Spotify: {e}")),
    }
}

/// The people in Spotify's credits, each once with all their roles, the
/// ones Spotify makes most of first (its performers by their weight).
fn credits_of(root: &Value) -> Vec<Credit> {
    let mut people: Vec<(f64, String, Credit)> = Vec::new();
    for group in ["roleCredits", "extendedCredits"] {
        for role in root.get(group).and_then(Value::as_array).into_iter().flatten() {
            let title = role.get("roleTitle").and_then(Value::as_str).unwrap_or_default();
            for artist in role.get("artists").and_then(Value::as_array).into_iter().flatten() {
                let name = text(artist, "/name");
                if name.is_empty() {
                    continue;
                }
                let key = artist.get("uri").and_then(Value::as_str).filter(|u| !u.is_empty()).unwrap_or(&name).to_string();
                let weight = artist.get("weight").and_then(Value::as_f64).unwrap_or(0.0);
                let subroles: Vec<String> = artist
                    .get("subroles")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(title_case)
                    .collect();
                // "Producers" with no subrole is "Producer".
                let roles = if subroles.is_empty() { vec![title.strip_suffix('s').unwrap_or(title).to_string()] } else { subroles };
                let at = match people.iter().position(|(_, k, _)| *k == key) {
                    Some(at) => at,
                    None => {
                        let page = key.starts_with(ARTIST_PAGE).then(|| key.clone());
                        people.push((weight, key, Credit { name, page, ..Credit::default() }));
                        people.len() - 1
                    }
                };
                let (best, _, person) = &mut people[at];
                *best = best.max(weight);
                for role in roles.into_iter().filter(|r| !r.is_empty()) {
                    if !person.roles.contains(&role) {
                        person.roles.push(role);
                    }
                }
            }
        }
    }
    people.sort_by(|a, b| b.0.total_cmp(&a.0));
    people.into_iter().map(|(_, _, person)| person).collect()
}

/// "main artist" as "Main Artist".
fn title_case(words: &str) -> String {
    words
        .split_whitespace()
        .map(|w| w.chars().next().map(|c| c.to_uppercase().chain(w.chars().skip(1)).collect::<String>()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Which of `tracks` a YouTube Music song is, if one fits well enough:
/// the same song in another version or upload still counts as the one
/// already there, so sync does not bring in a second copy.
pub fn same_song_in(tracks: &[Track], item: &Item) -> Option<usize> {
    let as_song = Item {
        title: video_title(&item.title, &as_track(item).artists),
        ..item.clone()
    };
    tracks
        .iter()
        .enumerate()
        .filter_map(|(n, t)| Some((n, score(t, &as_song)?)))
        .filter(|(_, s)| *s >= ENOUGH)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(n, _)| n)
}

/// A title's words without its brackets and " - " part, for a second
/// search: "Uprising (Live)" is "Uprising".
fn core_title_words(title: &str) -> String {
    let base = title.split(" - ").next().unwrap_or(title);
    let mut out = String::new();
    let mut depth = 0i32;
    for c in base.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn track_json(t: &Track) -> Value {
    json!({
        "id": t.id, "title": t.title, "artists": t.artists, "album": t.album,
        "thumb": t.thumb, "ms": t.duration_ms, "explicit": t.explicit,
    })
}

fn track_from_json(v: &Value) -> Option<Track> {
    Some(Track {
        id: v.get("id")?.as_str()?.to_string(),
        title: text(v, "/title"),
        artists: v
            .get("artists")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect(),
        album: text(v, "/album"),
        thumb: text(v, "/thumb"),
        duration_ms: v.get("ms").and_then(Value::as_u64).unwrap_or(0),
        explicit: v.get("explicit").and_then(Value::as_bool).unwrap_or(false),
        uid: String::new(),
        listeners: Vec::new(),
    })
}

/// What we know of a YouTube Music song's Spotify song, as `known` does
/// the other way. Kept in the same file, under "yt:" and the video id.
pub fn known_track(video_id: &str) -> Option<Option<Track>> {
    with_matches(|map| {
        let entry = map.get(&format!("yt:{video_id}"))?;
        if let Some(track) = entry.get("track") {
            return track_from_json(track).map(Some);
        }
        let at = entry.get("none").and_then(Value::as_u64).unwrap_or(0);
        (unix_now().saturating_sub(at) < RETRY_MISSING).then_some(None)
    })
}

fn remember_track(video_id: &str, found: Option<&Track>) {
    let entry = match found {
        Some(t) => json!({ "track": track_json(t) }),
        None => json!({ "none": unix_now() }),
    };
    with_matches(|map| map.insert(format!("yt:{video_id}"), entry));
    if UNSAVED.fetch_add(1, Ordering::SeqCst) + 1 >= 25 {
        save_matches();
    }
}

// ------------------------------------------------------------------- pages

fn card(id: &str, title: &str, subtitle: String, thumb: &str) -> Item {
    Item {
        kind: Kind::Playlist,
        title: title.to_string(),
        subtitle,
        thumb: thumb.to_string(),
        browse_id: Some(id.to_string()),
        ..Item::default()
    }
}

/// Liked Songs, then your playlists, as cards.
pub(crate) fn cards(lists: &[Playlist]) -> Vec<Item> {
    let mut cards = vec![card(LIKED, "Liked Songs", "Playlist • Spotify".into(), LIKED_COVER)];
    for list in lists {
        let subtitle = match list.owner.as_str() {
            "" => "Playlist".to_string(),
            owner => format!("Playlist • {owner}"),
        };
        cards.push(card(&format!("{PREFIX}playlist:{}", list.id), &list.name, subtitle, &list.thumb));
    }
    cards
}

/// The row of your Spotify playlists over Library, with "Show all".
pub fn library_shelf(http: &ureq::Agent, cookie: &str) -> Result<Shelf, String> {
    let lists = playlists_cached(http, cookie)?;
    Ok(Shelf {
        title: "Spotify".into(),
        carousel: true,
        items: cards(&lists),
        more: Some((format!("{PREFIX}library"), None)),
        ..Shelf::default()
    })
}

/// The card Library shows before Spotify is connected, which opens the
/// steps in Settings.
pub const CONNECT: &str = "spotify:connect";

pub fn connect_shelf() -> Shelf {
    Shelf {
        title: "Spotify".into(),
        carousel: true,
        items: vec![card(CONNECT, "Connect Spotify", "Your Spotify playlists here, synced with YouTube Music".into(), "")],
        ..Shelf::default()
    }
}

fn clock(ms: u64) -> String {
    crate::words::clock(ms as i64)
}

/// "808 songs • 52 hours, 3 minutes", as YouTube Music words a playlist.
fn meta(tracks: &[Track]) -> String {
    let minutes = tracks.iter().map(|t| t.duration_ms).sum::<u64>() / 60_000;
    let songs = match tracks.len() {
        1 => "1 song".to_string(),
        n => format!("{n} songs"),
    };
    let plural = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{songs} • {}", plural(m, "minute")),
        (h, 0) => format!("{songs} • {}", plural(h, "hour")),
        (h, m) => format!("{songs} • {}, {}", plural(h, "hour"), plural(m, "minute")),
    }
}

/// A Spotify song as a row. It plays once `found` gives it the YouTube
/// Music song; until then it has no video id. The names stay Spotify's,
/// which is what the playlist shows on Spotify, with YouTube Music's links
/// to the artists and album where the names agree.
/// A song's Blend listeners who have a picture to show.
fn pictured(track: &Track) -> impl Iterator<Item = &Listener> {
    track.listeners.iter().filter(|l| !l.image.is_empty())
}

pub fn song_item(track: &Track, found: Option<&Item>) -> Item {
    let artists = track
        .artists
        .iter()
        .map(|name| {
            let link = found.and_then(|f| {
                f.artists
                    .iter()
                    .find(|(n, id)| id.is_some() && plain(n) == plain(name))
                    .and_then(|(_, id)| id.clone())
            });
            (name.clone(), link)
        })
        .collect();
    let mut subtitle = track.artists.join(", ");
    if !track.album.is_empty() {
        subtitle = format!("{subtitle} • {}", track.album);
    }
    Item {
        kind: Kind::Song,
        title: track.title.clone(),
        subtitle,
        thumb: track.thumb.clone(),
        duration: clock(track.duration_ms),
        video_id: found.and_then(|f| f.video_id.clone()),
        artists,
        // Spotify's album, linked when the match has one: a video, or a song
        // not found yet, still shows it in the Album column, not the line.
        album: match (track.album.is_empty(), found.and_then(|f| f.album.as_ref())) {
            (true, None) => None,
            (_, matched) => Some((track.album.clone(), matched.map(|(_, id)| id.clone()).unwrap_or_default())),
        },
        explicit: track.explicit,
        // A Blend's listeners the song is there for, beside it.
        added_by: pictured(track).map(|l| l.image.clone()).collect(),
        added_by_names: pictured(track).map(|l| l.name.clone()).collect(),
        added_by_notes: pictured(track).map(|l| l.note.clone()).collect(),
        ..Item::default()
    }
}

/// A playlist or Liked Songs by its browse id, with its songs.
pub fn load(http: &ureq::Agent, cookie: &str, id: &str) -> Result<(Playlist, Vec<Track>), String> {
    if cookie.is_empty() {
        return Err("Add your Spotify sp_dc cookie in Settings to open your Spotify library.".into());
    }
    if id == LIKED {
        let tracks = liked(http, cookie)?;
        let list = Playlist {
            name: "Liked Songs".into(),
            owner: "Spotify".into(),
            thumb: LIKED_COVER.into(),
            editable: true,
            ..Playlist::default()
        };
        return Ok((list, tracks));
    }
    let playlist_id = id
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_prefix("playlist:"))
        .ok_or("Tonearm cannot open that Spotify link")?;
    playlist(http, cookie, playlist_id)
}

/// Whether a browse id is a Spotify playlist or Liked Songs: something
/// with songs, which can be copied to YouTube Music.
pub fn is_playlist(id: &str) -> bool {
    id == LIKED || id.starts_with(&format!("{PREFIX}playlist:"))
}

/// How the browse ids of an artist's and an album's page start: Spotify's
/// own names for them.
pub const ARTIST_PAGE: &str = "spotify:artist:";
pub const ALBUM_PAGE: &str = "spotify:album:";

/// An artist's page: their popular songs, albums and singles, with the songs
/// for matching. An error for one Spotify has no music by, as many a writer
/// is only a name there.
fn artist(http: &ureq::Agent, cookie: &str, id: &str) -> Result<(Page, Vec<Track>), String> {
    static ARTISTS: crate::kept::Kept<(Page, Vec<Track>)> = crate::kept::Kept::new(10);
    let mut problem = String::new();
    let read = || {
        let token = crate::spotify_token::web_token(http, cookie)?;
        artist_of(&query(http, &token, ARTIST, json!({ "uri": id, "locale": "", "preReleaseV2": false }))?)
    };
    let found = ARTISTS.get_or(id, || read().map_err(|e| problem = e).ok());
    let (mut page, tracks) = found.ok_or(problem)?;
    match_known(&mut page, &tracks);
    Ok((page, tracks))
}

fn artist_of(root: &Value) -> Result<(Page, Vec<Track>), String> {
    let artist = root.pointer("/data/artistUnion").unwrap_or(&Value::Null);
    let list = |at: &str| artist.pointer(at).and_then(Value::as_array).into_iter().flatten();
    let name = text(artist, "/profile/name");
    let tracks: Vec<Track> =
        list("/discography/topTracks/items").filter_map(|i| track_of(i.get("track")?, &text(i, "/track/uri"))).collect();
    let releases = |title: &str, at: &str| Shelf {
        title: title.into(),
        carousel: true,
        items: list(at).filter_map(|i| release(i.pointer("/releases/items/0")?)).collect(),
        ..Shelf::default()
    };
    let popular = Shelf { title: "Popular".into(), items: tracks.iter().map(|t| song_item(t, None)).collect(), ..Shelf::default() };
    let shelves: Vec<Shelf> = [
        popular,
        releases("Albums", "/discography/albums/items"),
        releases("Singles and EPs", "/discography/singles/items"),
        releases("Appears on", "/relatedContent/appearsOn/items"),
    ]
    .into_iter()
    .filter(|shelf| !shelf.items.is_empty())
    .collect();
    if shelves.is_empty() {
        return Err(if name.is_empty() { "Spotify has no page for them".into() } else { format!("Spotify has no music by {name}") });
    }
    let listeners = match artist.pointer("/stats/monthlyListeners").and_then(Value::as_u64) {
        Some(1) => "1 monthly listener on Spotify".into(),
        Some(n) => format!("{} monthly listeners on Spotify", crate::lastfm_stats::thousands(n)),
        None => String::new(),
    };
    // Without a photo of them, the cover of their first song.
    let photo = source(artist.pointer("/visuals/avatarImage/sources"), 640);
    let cover = || shelves[0].items[0].thumb.clone();
    let header = Header {
        kind: PageKind::Artist,
        label: "Artist".into(),
        title: name.clone(),
        meta: listeners,
        about: html_text(&text(artist, "/profile/biography/text")),
        thumb: if photo.is_empty() { cover() } else { photo },
        ..Header::default()
    };
    Ok((Page { title: name, shelves, header: Some(header), ..Page::default() }, tracks))
}

/// An album or single on an artist's page, as a card.
fn release(data: &Value) -> Option<Item> {
    let id = data.get("uri").and_then(Value::as_str).filter(|uri| uri.starts_with(ALBUM_PAGE))?;
    let year = data.pointer("/date/year").and_then(Value::as_u64).map(|year| format!(" • {year}")).unwrap_or_default();
    let subtitle = format!("{}{year}", release_kind(data));
    Some(card(id, &text(data, "/name"), subtitle, &source(data.pointer("/coverArt/sources"), 300)))
}

/// "Album", "Single" or "EP".
fn release_kind(data: &Value) -> &'static str {
    match data.get("type").and_then(Value::as_str) {
        Some("SINGLE") => "Single",
        Some("EP") => "EP",
        _ => "Album",
    }
}

/// An album with its songs.
fn album(http: &ureq::Agent, cookie: &str, id: &str) -> Result<(Page, Vec<Track>), String> {
    let token = crate::spotify_token::web_token(http, cookie)?;
    let mut header = Header::default();
    let mut tracks = Vec::new();
    paged(
        http,
        &token,
        ALBUM,
        50,
        json!({ "uri": id, "locale": "" }),
        "/data/albumUnion/tracksV2",
        |root| header = album_header(root),
        |_, item| tracks.extend(item.get("track").and_then(|t| track_of(t, &text(t, "/uri")))),
    )?;
    header.meta = [header.meta, meta(&tracks)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" • ");
    // Its songs name neither the album nor its cover.
    for track in &mut tracks {
        track.album = header.title.clone();
        track.thumb = header.thumb.clone();
    }
    let items = tracks.iter().map(|t| song_item(t, known(t).flatten().as_ref())).collect();
    let shelves = vec![Shelf { items, ..Shelf::default() }];
    Ok((Page { title: header.title.clone(), shelves, header: Some(header), ..Page::default() }, tracks))
}

fn album_header(root: &Value) -> Header {
    let album = root.pointer("/data/albumUnion").unwrap_or(&Value::Null);
    let artists = album.pointer("/artists/items").and_then(Value::as_array).cloned().unwrap_or_default();
    Header {
        kind: if release_kind(album) == "Album" { PageKind::Album } else { PageKind::Single },
        label: release_kind(album).into(),
        title: text(album, "/name"),
        byline: artists.iter().map(|a| text(a, "/profile/name")).collect::<Vec<_>>().join(", "),
        byline_browse_id: artists.first().map(|a| text(a, "/uri")).filter(|uri| uri.starts_with(ARTIST_PAGE)),
        // The year.
        meta: text(album, "/date/isoString").chars().take(4).collect(),
        thumb: source(album.pointer("/coverArt/sources"), 640),
        ..Header::default()
    }
}

/// A Spotify page by its browse id: your library as a grid, an artist, or
/// an album, a playlist or Liked Songs with its songs. Songs matched before come back
/// ready to play; the tracks go back too, for matching the rest.
pub fn page(http: &ureq::Agent, cookie: &str, id: &str) -> Result<(Page, Vec<Track>), String> {
    if cookie.is_empty() {
        return Err("Add your Spotify sp_dc cookie in Settings to open your Spotify library.".into());
    }
    if id == format!("{PREFIX}library") {
        let lists = playlists_cached(http, cookie)?;
        let page = Page {
            title: "Spotify".into(),
            shelves: vec![Shelf {
                carousel: true,
                items: cards(&lists),
                ..Shelf::default()
            }],
            ..Page::default()
        };
        return Ok((page, Vec::new()));
    }
    if id.starts_with(ARTIST_PAGE) {
        return artist(http, cookie, id);
    }
    if id.starts_with(ALBUM_PAGE) {
        return album(http, cookie, id);
    }
    let (list, tracks) = load(http, cookie, id)?;
    // Your own playlist takes the same edits as one on YouTube Music, which
    // `Client` passes on here: each song's place is its Spotify uid.
    let own = list.own && id != LIKED;
    let items: Vec<Item> = tracks
        .iter()
        .map(|t| {
            let mut item = song_item(t, known(t).flatten().as_ref());
            item.set_video_id = (own && !t.uid.is_empty()).then(|| t.uid.clone());
            item
        })
        .collect();
    let header = Header {
        playlist_id: own.then(|| id.to_string()),
        editable: own,
        kind: PageKind::Playlist,
        label: "Spotify playlist".into(),
        title: list.name.clone(),
        byline: list.owner.clone(),
        meta: meta(&tracks),
        about: list.about.clone(),
        thumb: list.thumb.clone(),
        // A Blend: who it's for, under its title.
        listeners: listeners(&tracks).into_iter().map(|l| l.image).filter(|i| !i.is_empty()).collect(),
        ..Header::default()
    };
    let page = Page {
        title: list.name,
        shelves: vec![Shelf {
            items,
            ..Shelf::default()
        }],
        header: Some(header),
        ..Page::default()
    };
    Ok((page, tracks))
}

/// Puts the matches known by now on a playlist's page made before them.
pub fn match_known(page: &mut Page, tracks: &[Track]) {
    let Some(shelf) = page.shelves.first_mut() else { return };
    for (item, track) in shelf.items.iter_mut().zip(tracks) {
        if item.video_id.is_none() {
            if let Some(Some(found)) = known(track) {
                let place = item.set_video_id.take();
                *item = song_item(track, Some(&found));
                item.set_video_id = place;
            }
        }
    }
}

// ---------------------------------------------------------------- matching

/// Matches made, by Spotify track id: the YouTube Music song, or when
/// none was found, when we last looked. Kept on disk.
static MATCHES: Mutex<Option<HashMap<String, Value>>> = Mutex::new(None);
/// Matches made since the file was last written.
static UNSAVED: AtomicUsize = AtomicUsize::new(0);
/// A song not found is looked for again after this long: YouTube Music
/// may have it by then.
const RETRY_MISSING: u64 = 7 * 24 * 3600;

fn matches_file() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join("spotify-matches.json"))
}

fn with_matches<T>(f: impl FnOnce(&mut HashMap<String, Value>) -> T) -> T {
    let mut guard = MATCHES.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(|| {
        matches_file()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    });
    f(map)
}

/// Writes the matches to disk, by way of a temporary file so a crash
/// mid-write loses nothing.
pub fn save_matches() {
    UNSAVED.store(0, Ordering::SeqCst);
    let Some(path) = matches_file() else { return };
    let text = with_matches(|map| serde_json::to_string(map).unwrap_or_default());
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let temp = path.with_extension("tmp");
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// What we know of a song: Some(Some) its YouTube Music song, Some(None)
/// looked for lately and not found, None not looked for yet.
pub fn known(track: &Track) -> Option<Option<Item>> {
    with_matches(|map| {
        let entry = map.get(&track.id)?;
        if let Some(item) = entry.get("item") {
            let item = Item::from_json(item);
            // A match kept from before it was looked for properly: a video,
            // or a song of another length or name, is searched for once
            // more, and what that finds is kept.
            let video = item.subtitle.split(" • ").any(|part| part.trim().ends_with("views"));
            let stale = entry.get("v").and_then(Value::as_u64) != Some(MATCHING_VERSION);
            if stale && (video || score(track, &item).is_none_or(|s| s < ENOUGH)) {
                return None;
            }
            if item.explicit != track.explicit && entry.get("cut").is_none() {
                look_for_cut(track);
            }
            return Some(Some(item));
        }
        // A miss from an older way of looking is looked for again: the
        // search may find it now.
        if entry.get("v").and_then(Value::as_u64) != Some(MATCHING_VERSION) {
            return None;
        }
        let at = entry.get("none").and_then(Value::as_u64).unwrap_or(0);
        (unix_now().saturating_sub(at) < RETRY_MISSING).then_some(None)
    })
}

/// Raised when matching learns to find songs it missed before, so those
/// misses are retried. 2: videos by the artist count. 3: YouTube's own
/// search, for songs too new for YouTube Music's. 4: an empty answer is a
/// failed search, so misses it made are looked for again. 5: the same for
/// misses made while that was being corrected, now logged with their reason.
/// 6: a video must run the song's length (within a few seconds), so earlier
/// video matches are checked again. 7: the Songs tab's own search, which
/// leads with the artist's song, is tried before videos, so misses go again.
/// 8: the artist's own video may differ from Spotify's length by a few seconds.
const MATCHING_VERSION: u64 = 8;

fn remember(track: &Track, found: Option<&Item>) {
    let entry = match found {
        Some(item) => json!({ "item": item.to_json(), "v": MATCHING_VERSION, "cut": true }),
        None => json!({ "none": unix_now(), "v": MATCHING_VERSION }),
    };
    with_matches(|map| {
        map.insert(track.id.clone(), entry);
        // The same pair the other way, so two-way sync sees one song where
        // there is one, not a second to copy back.
        if let Some(video) = found.and_then(|i| i.video_id.as_deref()) {
            let key = format!("yt:{video}");
            if map.get(&key).is_none_or(|e| e.get("track").is_none()) {
                map.insert(key, json!({ "track": track_json(track) }));
            }
        }
    });
    if UNSAVED.fetch_add(1, Ordering::SeqCst) + 1 >= 25 {
        save_matches();
    }
}

/// Looks for a song's explicit upload, or its clean one, behind the page: its
/// match was made before the two were told apart, and is the wrong one of
/// them. That match plays until the right one is found, and stays if there
/// is none. Each song is looked for once a run, and never again once a
/// search has gone through.
fn look_for_cut(track: &Track) {
    static WANTED: OnceLock<Mutex<(mpsc::Sender<Track>, HashSet<String>)>> = OnceLock::new();
    /// Between songs: YouTube Music refuses many searches at once.
    const PACE: Duration = Duration::from_secs(1);
    let wanted = WANTED.get_or_init(|| {
        let (send, songs) = mpsc::channel::<Track>();
        let _ = std::thread::Builder::new().name("spotify cuts".into()).spawn(move || {
            for track in songs {
                let (found, sure) = search_for(Client::public(), &track);
                if let Some(item) = found.filter(|item| item.explicit == track.explicit) {
                    remember(&track, Some(&item));
                } else if sure {
                    with_matches(|map| {
                        if let Some(entry) = map.get_mut(&track.id) {
                            entry["cut"] = json!(true);
                        }
                    });
                }
                save_matches();
                std::thread::sleep(PACE);
            }
        });
        Mutex::new((send, HashSet::new()))
    });
    let mut wanted = wanted.lock().unwrap_or_else(|e| e.into_inner());
    if wanted.1.insert(track.id.clone()) {
        let _ = wanted.0.send(track.clone());
    }
}

/// Letters and digits, lowercased, with the common accents dropped, so
/// "Beyoncé" and "Beyonce" compare equal.
fn plain(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// The title without what versions add to it: Spotify's " - Remastered
/// 2009" and YouTube Music's "(Remastered 2009)", "(feat. X)" and the like.
fn core_title(title: &str) -> String {
    let base = title.split(" - ").next().unwrap_or(title);
    let mut out = String::new();
    let mut depth = 0i32;
    for c in base.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let core = plain(&out);
    // A title that is all brackets keeps them.
    if core.is_empty() { plain(title) } else { core }
}

/// Words that make a different recording of the same song. A match must
/// agree on these: a remix is not the original.
fn versions(title: &str) -> Vec<&'static str> {
    // These name the usual cut, not another one.
    let lower = title
        .to_lowercase()
        .replace("original mix", "")
        .replace("radio mix", "")
        .replace("album mix", "");
    [
        "remix", "live", "acoustic", "instrumental", "karaoke", "sped up", "slowed", "cover", "demo",
        "reprise", "stem", "stems", "nightcore", "8d", "extended", "a cappella", "acapella", "unplugged",
        "bass boosted", "reverb", "re-recorded", "rerecorded", "re-record", "mix",
    ]
    .into_iter()
        .filter(|word| {
            lower.match_indices(word).any(|(at, _)| {
                let before = lower[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
                let after = lower[at + word.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
                before && after
            })
        })
        .collect()
}

/// A search result's length: its own, which a video keeps apart from its
/// subtitle, or else the subtitle's "Artist • Album • 3:04".
fn seconds_of(candidate: &Item) -> Option<f32> {
    Some(candidate.duration_secs()).filter(|s| *s > 0.0).or_else(|| seconds_in(&candidate.subtitle))
}

/// A search result's length, from its subtitle: "Artist • Album • 3:04".
fn seconds_in(subtitle: &str) -> Option<f32> {
    subtitle.split(" • ").find_map(|part| {
        let pieces: Vec<&str> = part.trim().split(':').collect();
        if pieces.len() < 2 || pieces.len() > 3 {
            return None;
        }
        let mut total = 0u32;
        for piece in pieces {
            total = total * 60 + piece.parse::<u32>().ok()?;
        }
        Some(total as f32)
    })
}

/// How well a search result fits the song, or None when it is a
/// different song. Title, artist, length and version all count.
fn score(track: &Track, candidate: &Item) -> Option<f32> {
    let (want, have) = (core_title(&track.title), core_title(&candidate.title));
    let mut score = if want == have {
        3.0
    } else if want.len().min(have.len()) >= 3 && (have.contains(&want) || want.contains(&have)) {
        1.5
    } else {
        return None;
    };
    let theirs: Vec<String> = if candidate.artists.is_empty() {
        vec![plain(candidate.subtitle.split(" • ").next().unwrap_or(""))]
    } else {
        candidate.artists.iter().map(|(n, _)| plain(n)).collect()
    };
    let close = |a: &str, b: &str| {
        !a.is_empty() && !b.is_empty() && (a == b || (a.len().min(b.len()) >= 3 && (a.contains(b) || b.contains(a))))
    };
    let same_artist = track.artists.iter().any(|ours| theirs.iter().any(|t| close(&plain(ours), t)));
    // Someone else's song of the same name and length is a cover, never
    // the song, so a different artist weighs more than any length can.
    score += if same_artist { 2.0 } else { -3.0 };
    if let Some(length) = seconds_of(candidate).filter(|_| track.duration_ms > 0) {
        let off = (length - track.duration_secs()).abs();
        score += if off <= 2.5 {
            2.0
        } else if off <= 6.0 {
            1.0
        } else if off <= 15.0 {
            0.0
        } else if off <= 30.0 {
            // The artist's own song under the same title, in another edit:
            // better than nothing, which is what a bigger cost would leave.
            -1.5
        } else {
            // Not the same recording: an extended cut, a loop, a snippet.
            return None;
        };
    }
    // The same album breaks a tie with a compilation or a reissue.
    let their_album = candidate.subtitle.split(" • ").nth(1).unwrap_or("");
    if !track.album.is_empty() && core_title(&track.album) == core_title(their_album) {
        score += 0.5;
    }
    // Another recording, however well the rest fits.
    if versions(&track.title) != versions(&candidate.title) {
        score -= 5.0;
    }
    Some(score)
}

/// What the explicit upload of a song costs when the clean one is meant, or
/// the other way round, between results that both are the song: more than
/// the album or the plays can make up, as they often share both.
fn other_cut(wanted: bool, has: bool) -> f32 {
    if wanted == has { 0.0 } else { 1.5 }
}

/// How a result ranks among those that are the song: by its score, then the
/// one played most, the original over a re-upload.
fn rank(track: &Track, score: f32, item: &Item) -> f64 {
    (score - other_cut(track.explicit, item.explicit)) as f64 + 0.1 * (1.0 + plays_in(&item.subtitle)).log10()
}

/// The song of yours that is surely this one: the same title, artist and
/// length, and no other version. A song before a video of it.
fn yours(track: &Track, songs: &crate::your_songs::Songs) -> Option<Item> {
    let credit = track.artists.join(", ");
    let same: Vec<&Item> = songs
        .called(&track.title, &credit)
        .iter()
        .filter(|item| {
            crate::song_version::same_artist(&crate::history::artist_of(item), &credit)
                && seconds_of(item).is_some_and(|s| crate::song_version::same_length(s, track.duration_secs()))
                && versions(&item.title) == versions(&track.title)
                && item.explicit == track.explicit
        })
        .collect();
    same.iter().find(|item| !crate::innertube::is_video(item)).or(same.first()).map(|item| (*item).clone())
}

/// Good enough to play: the title and artist agree, or the title and the
/// length do.
const ENOUGH: f32 = 3.5;

/// How far, in seconds, the artist's own video upload may run from Spotify's
/// length: the same song in another edit.
const OWN_UPLOAD_SLACK: f32 = 12.0;

/// A search result's plays, from its subtitle: "… • 1.9M plays", or a
/// video's "… • 182K views".
fn plays_in(subtitle: &str) -> f64 {
    subtitle
        .split(" • ")
        .find_map(|part| {
            let part = part.trim();
            let number = ["plays", "play", "views", "view"]
                .iter()
                .find_map(|word| part.strip_suffix(word))?
                .trim_end();
            let (digits, scale) = match number.chars().last()? {
                'K' => (&number[..number.len() - 1], 1e3),
                'M' => (&number[..number.len() - 1], 1e6),
                'B' => (&number[..number.len() - 1], 1e9),
                _ => (number, 1.0),
            };
            Some(digits.replace(',', "").parse::<f64>().ok()? * scale)
        })
        .unwrap_or(0.0)
}

/// A video's title as a song title: "hannah ponce - beautiful places
/// (official audio)" is "beautiful places", once the artist in front is
/// taken off. `core_title` then drops the bracketed part.
fn video_title(title: &str, artists: &[String]) -> String {
    if let Some((front, rest)) = title.split_once(" - ") {
        if artists.iter().any(|a| plain(a) == plain(front)) {
            return rest.trim().to_string();
        }
    }
    title.to_string()
}

/// Where to search: YouTube Music's songs, or its videos for a song only
/// uploaded as one.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Songs,
    /// The search page's Songs tab as the app shows it, which leads with
    /// the searched artist's own song: a few requests, so only tried when
    /// the plain Songs search found nothing good.
    SongsTab,
    Videos,
    /// YouTube's own search, for a song too new for YouTube Music's.
    YouTube,
}

/// A search's results, tried a second time after a pause when the first
/// fails or comes back empty. Err once both have, with what went wrong
/// logged.
fn searched<E: std::fmt::Display>(
    what: &str,
    query: &str,
    empty_is_an_answer: bool,
    run: impl Fn() -> Result<Vec<Item>, E>,
) -> Result<Vec<Item>, ()> {
    for attempt in 0..2 {
        match run() {
            Ok(items) if !items.is_empty() || empty_is_an_answer => return Ok(items),
            Ok(_) => eprintln!("spotify search ({what}) answered nothing for {query:?}"),
            Err(error) => eprintln!("spotify search ({what}) failed for {query:?}: {error}"),
        }
        if attempt == 0 {
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }
    Err(())
}

/// The best result for the song with its score, by `rank`. An error when the
/// search itself did not go through.
fn best_of(
    client: &Client,
    track: &Track,
    query: &str,
    source: Source,
    trail: &mut Vec<String>,
) -> Result<Option<(f32, Item)>, ()> {
    // A search that fails, or answers with nothing at all, was blocked or
    // throttled, not "not on YouTube Music": a real miss still lists other
    // songs. It is tried once more after a pause before it counts as failed.
    let items: Vec<Item> = match source {
        // YouTube's own search has nothing for many a song: that is its answer.
        Source::YouTube => searched("YouTube", query, true, || crate::youtube_songs::search(client, query))?,
        Source::SongsTab => searched("songs tab", query, false, || {
            crate::youtube_songs::search_in(client, query, 1).map(|page| page.shelves.into_iter().flat_map(|s| s.items).collect())
        })?,
        _ => {
            let tab = if source == Source::Videos { 2 } else { 1 };
            searched(if tab == 1 { "songs" } else { "videos" }, query, false, || {
                client.search_in(query, tab).map(|page| page.shelves.into_iter().flat_map(|s| s.items).collect())
            })?
        }
    };
    // What the search offered first, for the log when nothing fits.
    for i in items.iter().take(8) {
        let credit: Vec<&str> = i.artists.iter().map(|(n, _)| n.as_str()).collect();
        trail.push(format!(
            "[{}] {:?} credit {credit:?} sub {:?} len {:?} score {:?}",
            query, i.title, i.subtitle, seconds_of(i), score(track, i)
        ));
    }
    Ok(items
        .into_iter()
        .filter(|i| i.video_id.is_some())
        .filter_map(|i| {
            let judged = match source {
                Source::Songs | Source::SongsTab => score(track, &i)?,
                // A video's sound only stands in for the song when it is the
                // same recording: the length alone says an intro or a scene
                // of its own is not.
                Source::Videos | Source::YouTube => {
                    // YouTube's clock drops the fraction of a second: so does this.
                    let (want, have) = (track.duration_secs().floor(), seconds_of(&i).unwrap_or(0.0));
                    // The artist's own upload can be another edit of the song:
                    // a wider gap passes for it, never for anyone else's.
                    let own = i.artists.iter().any(|(n, _)| track.artists.iter().any(|a| plain(a) == plain(n)));
                    if !crate::song_version::same_length(want, have) && !(own && have > 0.0 && (want - have).abs() <= OWN_UPLOAD_SLACK) {
                        return None;
                    }
                    let as_song = Item {
                        title: video_title(&i.title, &track.artists),
                        ..i.clone()
                    };
                    score(track, &as_song)?
                }
            };
            Some((judged, i))
        })
        .max_by(|a, b| rank(track, a.0, &a.1).total_cmp(&rank(track, b.0, &b.1))))
}

/// The YouTube Music song that is this Spotify song: the one in your library
/// when it is there, else searched for by its title and artist, then by its bare title and all its artists if that
/// finds nothing good. Last of all, a video: some songs are only on
/// YouTube as the artist's own upload, "Artist - Song (Official Audio)".
/// The row keeps Spotify's names and cover either way; only the sound
/// comes from the video. Remembered either way, unless a search failed and
/// nothing was found: then `known` still says it has not been looked for.
pub fn find(client: &Client, track: &Track) -> Option<Item> {
    if let Some(item) = crate::your_songs::kept(client).and_then(|songs| yours(track, &songs)) {
        remember(track, Some(&item));
        return Some(item);
    }
    let (found, sure) = search_for(client, track);
    if sure {
        remember(track, found.as_ref());
    }
    found
}

/// `find`'s searches: what they found, and whether that is worth keeping.
fn search_for(client: &Client, track: &Track) -> (Option<Item>, bool) {
    let artist = track.artists.first().map(String::as_str).unwrap_or("");
    let bare = track.title.split(" - ").next().unwrap_or(&track.title);
    let tries = [
        (format!("{} {artist}", track.title), Source::Songs),
        (format!("{bare} {}", track.artists.join(" ")), Source::Songs),
        (format!("{bare} {artist}"), Source::SongsTab),
        (format!("{bare} {artist}"), Source::Videos),
        // A song out today plays on YouTube Music before its search knows
        // it; YouTube's search has the artist's upload of it already.
        (format!("{bare} {artist}"), Source::YouTube),
    ];
    let mut best: Option<(f32, Item)> = None;
    let mut best_is_song = false;
    let mut failed = false;
    let mut trail = Vec::new();
    for (query, source) in tries {
        if best.as_ref().is_some_and(|(s, _)| *s >= ENOUGH) {
            break;
        }
        let found = best_of(client, track, &query, source, &mut trail).unwrap_or_else(|()| {
            failed = true;
            None
        });
        if found.as_ref().map(|f| f.0) > best.as_ref().map(|b| b.0) {
            best = found;
            best_is_song = matches!(source, Source::Songs | Source::SongsTab);
        }
    }
    if best.as_ref().is_none_or(|(s, _)| *s < ENOUGH) {
        let near = best.as_ref().map_or("nothing".to_string(), |(s, i)| {
            let credit: Vec<&str> = i.artists.iter().map(|(n, _)| n.as_str()).collect();
            format!("{} ({s:.1}) credit {credit:?} subtitle {:?} length {:?}", i.title, i.subtitle, seconds_of(i))
        });
        eprintln!(
            "spotify match: none for {} - {:?} {}s: best {near}, a search failed: {failed}; offered: {}",
            track.title,
            track.artists,
            track.duration_secs(),
            trail.join(" || ")
        );
    }
    let found = best.filter(|(s, _)| *s >= ENOUGH).map(|(_, item)| item);
    // After a failed search, a video found in its place plays now but is not
    // kept: the song itself, and its likes, are looked for again next time.
    let sure = !failed || (found.is_some() && best_is_song);
    (found, sure)
}

/// Every song's YouTube Music song, or None where there is none, in the
/// playlist's order: remembered matches at once, the rest searched four
/// at a time. Blocks. `progress` hears how many are answered so far.
pub fn match_all(client: &Client, tracks: &[Track], progress: impl Fn(usize) + Sync) -> Vec<Option<Item>> {
    let answers: Vec<Mutex<Option<Option<Item>>>> = tracks.iter().map(|t| Mutex::new(known(t))).collect();
    let pending: Vec<usize> = (0..tracks.len())
        .filter(|&i| answers[i].lock().unwrap_or_else(|e| e.into_inner()).is_none())
        .collect();
    let done = AtomicUsize::new(tracks.len() - pending.len());
    let next = AtomicUsize::new(0);
    progress(done.load(Ordering::SeqCst));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, Ordering::SeqCst);
                let Some(&i) = pending.get(n) else { return };
                let found = find(client, &tracks[i]);
                *answers[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
                progress(done.fetch_add(1, Ordering::SeqCst) + 1);
            });
        }
    });
    save_matches();
    answers
        .into_iter()
        .map(|a| a.into_inner().unwrap_or_else(|e| e.into_inner()).flatten())
        .collect()
}

/// Whether a match is worth a second look: its title or artist is not
/// plainly the Spotify song's. For checking matches by eye.
pub fn doubtful(track: &Track, found: &Item) -> bool {
    let video = found.title.contains(" - ") && !found.title.contains(" - Remaster");
    let title = video_title(&found.title, &track.artists);
    let same_title = core_title(&track.title) == core_title(&title);
    let same_artist = found
        .artists
        .iter()
        .any(|(n, _)| track.artists.iter().any(|a| plain(a) == plain(n)));
    !same_title || !same_artist || video
}

// ------------------------------------------------------------------ copies

/// Spotify playlists copied to YouTube Music: by Spotify browse id, the
/// YouTube Music playlist and when. Copying again adds to that playlist
/// instead of making another, and two-way sync will start from here.
fn copies_file() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join("spotify-copies.json"))
}

fn read_copies() -> serde_json::Map<String, Value> {
    copies_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// The YouTube Music playlist a Spotify playlist was copied to, if any.
pub fn copy_of(id: &str) -> Option<String> {
    read_copies()
        .get(id)?
        .get("playlist")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Notes that `id` was copied to `playlist`: how many songs went in, and
/// which Spotify songs YouTube Music does not have.
pub fn record_copy(id: &str, playlist: &str, added: usize, missing: &[&Track]) {
    let mut copies = read_copies();
    copies.insert(
        id.to_string(),
        json!({
            "playlist": playlist,
            "at": unix_now(),
            "songs": added,
            "missing": missing.iter().map(|t| json!({ "id": t.id, "title": t.title, "artists": t.artists })).collect::<Vec<_>>(),
        }),
    );
    let Some(path) = copies_file() else { return };
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let temp = path.with_extension("tmp");
    if std::fs::write(&temp, Value::Object(copies).to_string()).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
}

/// How far a copy has got, for the toast that follows it.
pub enum Stage {
    /// Songs answered, of all of them.
    Finding(usize, usize),
    /// Songs added to the YouTube Music playlist, of all found.
    Adding(usize, usize),
}

/// What a copy did.
pub struct Copied {
    /// The YouTube Music playlist's id.
    pub playlist: String,
    /// Songs found on YouTube Music and sent to the playlist.
    pub songs: usize,
    /// Songs YouTube Music does not have.
    pub missing: usize,
    /// The playlist was there from a copy before, and only took the songs
    /// it lacked.
    pub updated: bool,
}

/// Copies a Spotify playlist, or Liked Songs, into a private YouTube Music
/// playlist of the same name. One copied before takes the songs it lacks
/// instead, in order at its end, so copying again brings in what was added
/// on Spotify. Nothing is ever taken out: that waits for two-way sync and
/// its safeguards. Blocks for as long as the matching takes.
pub fn copy(
    client: &Client,
    http: &ureq::Agent,
    cookie: &str,
    id: &str,
    progress: impl Fn(Stage) + Sync,
) -> Result<Copied, String> {
    let (list, tracks) = load(http, cookie, id)?;
    let found = match_all(client, &tracks, |n| progress(Stage::Finding(n, tracks.len())));
    // In the playlist's order, each song once.
    let mut ids: Vec<String> = Vec::new();
    for video in found.iter().flatten().filter_map(|i| i.video_id.clone()) {
        if !ids.contains(&video) {
            ids.push(video);
        }
    }
    let missing: Vec<&Track> = tracks.iter().zip(&found).filter(|(_, f)| f.is_none()).map(|(t, _)| t).collect();
    if ids.is_empty() {
        return Err("None of these songs are on YouTube Music".into());
    }
    let add = |playlist: &str| client.add_many(playlist, &ids, |n| progress(Stage::Adding(n, ids.len())));
    let make = || -> Result<String, String> {
        // "Liked Songs" alone would sit beside YouTube Music's own liked list.
        let name = if id == LIKED { "Spotify Liked Songs".to_string() } else { list.name.clone() };
        let playlist = client.create_described(&name, "Copied from Spotify by Tonearm.", &[])?;
        add(&playlist)?;
        Ok(playlist)
    };
    let (playlist, updated) = match copy_of(id) {
        Some(existing) => match add(&existing) {
            Ok(()) => (existing, true),
            Err(message) => {
                // Deleted on YouTube Music: make it again. Anything else,
                // such as no connection, is reported, or a second copy
                // would appear.
                if client.browse(&format!("VL{existing}"), None).is_ok() {
                    return Err(message);
                }
                forget_copy(id);
                (make()?, false)
            }
        },
        None => (make()?, false),
    };
    record_copy(id, &playlist, ids.len(), &missing);
    Ok(Copied {
        playlist,
        songs: ids.len(),
        missing: missing.len(),
        updated,
    })
}

/// Forgets a copy whose YouTube Music playlist is gone, so the next copy
/// makes a new one.
pub fn forget_copy(id: &str) {
    let mut copies = read_copies();
    if copies.remove(id).is_none() {
        return;
    }
    if let Some(path) = copies_file() {
        let _ = std::fs::write(path, Value::Object(copies).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_after_the_first_cover_the_rest_of_the_list_once() {
        assert_eq!(later_pages(100, 820), [100, 200, 300, 400, 500, 600, 700, 800]);
        assert_eq!(later_pages(100, 200), [100]);
        // Fewer to a page than asked for: the next starts where it ended.
        assert_eq!(later_pages(50, 120), [50, 100]);
        assert!(later_pages(40, 40).is_empty());
        assert!(later_pages(0, 40).is_empty());
        assert_eq!(later_pages(100, 1_000_000).len(), 99);
    }

    #[test]
    fn an_artist_page_has_their_songs_and_releases_and_none_is_an_error() {
        let release = |id: &str, kind: &str| json!({ "releases": { "items": [{
            "uri": format!("spotify:album:{id}"), "name": id, "type": kind, "date": { "year": 2020 }
        }] } });
        let root = json!({ "data": { "artistUnion": {
            "profile": { "name": "Elliott Kozel" },
            "stats": { "monthlyListeners": 12345 },
            "discography": {
                "topTracks": { "items": [{ "track": { "uri": "spotify:track:t1", "name": "Song", "artists": { "items": [{ "profile": { "name": "Elliott Kozel" } }] }, "duration": { "totalMilliseconds": 60000 } } }] },
                "albums": { "items": [release("a1", "ALBUM")] },
                "singles": { "items": [release("s1", "EP")] },
            },
        } } });
        let (page, tracks) = artist_of(&root).unwrap();
        assert_eq!(page.shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Popular", "Albums", "Singles and EPs"]);
        assert_eq!((tracks.len(), tracks[0].id.as_str()), (1, "t1"));
        let single = &page.shelves[2].items[0];
        assert_eq!((single.browse_id.as_deref(), single.subtitle.as_str()), (Some("spotify:album:s1"), "EP • 2020"));
        assert_eq!(page.header.unwrap().meta, "12,345 monthly listeners on Spotify");

        let nobody = json!({ "data": { "artistUnion": { "profile": { "name": "Stint" } } } });
        assert_eq!(artist_of(&nobody).unwrap_err(), "Spotify has no music by Stint");
    }

    /// Reads an artist's page and their first album from Spotify, signed in
    /// as this device is: `SPOTIFY_ARTIST=<id> cargo test -p tonearm-core
    /// --lib live_artist_page -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_artist_page() {
        let (http, cookie) = session().expect("Spotify connected");
        let id = std::env::var("SPOTIFY_ARTIST").expect("SPOTIFY_ARTIST is an artist's id");
        let show = |id: &str| {
            let (page, tracks) = page(&http, &cookie, id).unwrap();
            let header = page.header.unwrap();
            println!("{} | {} | {} | {}, {} songs", header.label, header.title, header.byline, header.meta, tracks.len());
            for shelf in &page.shelves {
                println!("  {} ({})", shelf.title, shelf.items.len());
                shelf.items.iter().take(3).for_each(|i| println!("    {} | {} | {}", i.title, i.subtitle, i.duration));
            }
            page.shelves.iter().flat_map(|s| &s.items).find_map(|i| i.browse_id.clone())
        };
        if let Some(album) = show(&format!("{ARTIST_PAGE}{id}")) {
            show(&album);
        }
    }

    #[test]
    fn a_video_is_measured_by_its_own_length_not_its_subtitle() {
        let video = |duration: &str| Item {
            title: "Streets".into(),
            subtitle: "Doja Cat • 400M views".into(),
            duration: duration.into(),
            ..Item::default()
        };
        // The subtitle of a video has no length; its own field does.
        assert_eq!(seconds_of(&video("3:46")), Some(226.0));
        assert_eq!(seconds_of(&video("")), None);
        // From a song row the subtitle still says it.
        let song = Item { subtitle: "Doja Cat • Hot Pink • 3:46".into(), ..Item::default() };
        assert_eq!(seconds_of(&song), Some(226.0));
        // The same recording or not, as a few seconds or a music video's 20.
        assert!(crate::song_version::same_length(226.0, 227.5));
        assert!(!crate::song_version::same_length(226.0, 246.0));
        assert!(!crate::song_version::same_length(226.0, 0.0));
    }

    #[test]
    fn a_video_match_from_before_is_looked_for_again_once() {
        let track = |id: &str| Track {
            id: id.into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            ..Track::default()
        };
        let item = |subtitle: &str| Item { title: "Song".into(), subtitle: subtitle.into(), video_id: Some("v".into()), ..Item::default() };
        // A video kept by the old way (no version), a song, and a video
        // kept by this one.
        with_matches(|map| {
            map.insert("old-video".into(), json!({ "item": item("Artist • 162M views").to_json() }));
            map.insert("old-song".into(), json!({ "item": item("Artist • Album • 592M plays").to_json() }));
            map.insert("new-video".into(), json!({ "item": item("Artist • 162M views").to_json(), "v": MATCHING_VERSION }));
        });
        assert!(known(&track("old-video")).is_none());
        assert!(known(&track("old-song")).is_some());
        assert!(known(&track("new-video")).is_some());

        // An old song match of another length (a cover, a live cut) is
        // looked for again; one of the right length stays.
        let long = Track { id: "old-long".into(), duration_ms: 396_000, ..track("old-long") };
        let timed = |duration: &str| Item { duration: duration.into(), ..item("Artist • Album • 592M plays") };
        with_matches(|map| {
            map.insert("old-long".into(), json!({ "item": timed("5:18").to_json() }));
            map.insert("old-fits".into(), json!({ "item": timed("6:36").to_json() }));
        });
        assert!(known(&long).is_none());
        assert!(known(&Track { id: "old-fits".into(), ..long }).is_some());
    }

    #[test]
    fn your_own_version_of_a_song_wins_only_when_it_is_the_same_song() {
        let song = |id: &str, title: &str, artist: &str, duration: &str| Item {
            title: title.into(),
            subtitle: format!("{artist} • Album"),
            artists: vec![(artist.into(), None)],
            duration: duration.into(),
            video_id: Some(id.into()),
            ..Item::default()
        };
        let track = |title: &str, seconds: u64| Track {
            title: title.into(),
            artists: vec!["Wisp".into(), "Another".into()],
            duration_ms: seconds * 1000,
            ..Track::default()
        };
        let found = |songs: &[Item], track: &Track| {
            yours(track, &crate::your_songs::Songs::of(0, songs.to_vec())).and_then(|i| i.video_id)
        };
        let guide = track("Guide Light", 200);
        assert_eq!(found(&[song("mine", "Guide Light", "Wisp", "3:21")], &guide).as_deref(), Some("mine"));
        assert_eq!(found(&[song("mine", "Guide Light (feat. Another)", "Wisp", "3:21")], &guide).as_deref(), Some("mine"));
        for other in [
            song("live", "Guide Light (Live)", "Wisp", "3:20"),
            song("live-video", "Guide Light (Official Live Video)", "Wisp", "3:20"),
            song("slowed", "Guide Light (Slowed)", "Wisp", "3:20"),
            song("long", "Guide Light", "Wisp", "3:50"),
            song("no-length", "Guide Light", "Wisp", ""),
            song("cover", "Guide Light", "Somebody", "3:20"),
            Item { explicit: true, ..song("explicit", "Guide Light", "Wisp", "3:20") },
        ] {
            assert_eq!(found(&[other], &guide), None);
        }
        // The live one you have is the live one asked for.
        let live = track("Guide Light - Live", 200);
        assert_eq!(found(&[song("studio", "Guide Light", "Wisp", "3:20")], &live), None);
        let video = Item { subtitle: "Wisp • 2M views".into(), ..song("video", "Guide Light (Official Video)", "Wisp", "3:20") };
        assert_eq!(found(&[video.clone(), song("mine", "Guide Light", "Wisp", "3:20")], &guide).as_deref(), Some("mine"));
        assert_eq!(found(&[video], &guide).as_deref(), Some("video"));
    }

    #[test]
    fn a_song_is_found_in_a_playlist_by_its_id_then_by_what_it_is() {
        let track = |id: &str, uid: &str, title: &str| Track {
            id: id.into(),
            uid: uid.into(),
            title: title.into(),
            artists: vec!["Foo Fighters".into()],
            album: "The Colour and the Shape".into(),
            duration_ms: 250_000,
            ..Track::default()
        };
        let tracks = [track("a", "1", "Everlong"), track("b", "2", "Monkey Wrench"), track("a", "3", "Everlong")];
        let song = as_result(&tracks[0]);
        // Every copy of it, and nothing else.
        let places = |tracks: &[Track], id: &str| copies_of(tracks, &song, Some(id)).iter().map(|t| t.uid.clone()).collect::<Vec<_>>();
        assert_eq!(places(&tracks, "a"), ["1", "3"]);
        // Under another id there, it is still the same song.
        assert_eq!(places(&tracks[..2], "other"), ["1"]);
        assert!(places(&tracks[1..2], "a").is_empty());
    }

    /// Changes a real playlist and puts it back: renames it, adds a song,
    /// moves it to the top, takes it out, then restores the name,
    /// description and order, whatever failed on the way. Writes to the
    /// signed in Spotify account, so only by hand:
    /// `SPOTIFY_EDIT_TEST=<playlist id> cargo test -p tonearm-core --lib
    /// live_playlist_edits -- --ignored --nocapture`. `SPOTIFY_EDIT_NAME`
    /// gives the name to restore when an earlier run left it renamed.
    #[test]
    #[ignore]
    fn live_playlist_edits() {
        let id = std::env::var("SPOTIFY_EDIT_TEST").expect("SPOTIFY_EDIT_TEST names the playlist");
        let browse = format!("{PREFIX}playlist:{id}");
        let (http, cookie) = session().expect("Spotify connected");
        let read = || self::playlist(&http, &cookie, &id);
        let (before, songs) = read().expect("playlist reads");
        assert!(before.own, "only a playlist of your own");
        let name = std::env::var("SPOTIFY_EDIT_NAME").unwrap_or(before.name.clone());
        let about = if before.about == "checking edits" { String::new() } else { before.about.clone() };
        let order: Vec<String> = songs.iter().map(|t| t.uid.clone()).collect();
        println!("before: {:?} {:?}, {} songs", before.name, before.about, songs.len());
        let mut added = None;
        let mut run = || -> Result<(), String> {
            edit_details(&browse, Some("tonearm edit test"), Some("checking edits"))?;
            let (renamed, _) = read()?;
            println!("renamed: {:?} {:?}", renamed.name, renamed.about);
            assert_eq!((renamed.name.as_str(), renamed.about.as_str()), ("tonearm edit test", "checking edits"));

            // A YouTube Music song as it would come, made from Spotify's own.
            let token = crate::spotify_token::web_token(&http, &cookie)?;
            let found = search_tracks(&http, &token, "Guide Light Wisp", 5)?;
            let mut song = as_result(found.first().ok_or("no Guide Light on Spotify")?);
            song.video_id = Some("tonearm-edit-test".into());
            let uid = add_song(&browse, &song)?.ok_or("not added")?;
            added = Some(uid.clone());
            let (_, songs) = read()?;
            println!("added: {:?} at {uid}", songs.last().map(|t| &t.title));
            assert_eq!(songs.last().map(|t| t.uid.as_str()), Some(uid.as_str()));
            assert_eq!(add_song(&browse, &song)?, None, "not added twice");

            let now: Vec<String> = songs.iter().map(|t| t.uid.clone()).collect();
            let mut top = vec![uid.clone()];
            top.extend(now.iter().filter(|u| **u != uid).cloned());
            println!("moves: {}", reorder(&browse, &now, &top)?);
            let (_, songs) = read()?;
            println!("moved: first {:?}", songs.first().map(|t| &t.title));
            assert_eq!(songs.first().map(|t| t.uid.as_str()), Some(uid.as_str()));
            Ok(())
        };
        let result = run();
        // Back as it was, whatever happened.
        if let Some(uid) = &added {
            remove_song(&browse, uid).expect("remove");
        }
        let (_, songs) = read().expect("playlist reads");
        let left: Vec<String> = songs.iter().map(|t| t.uid.clone()).collect();
        reorder(&browse, &left, &order).expect("order back");
        edit_details(&browse, Some(&name), Some(&about)).expect("name back");
        let (after, songs) = read().expect("playlist reads");
        println!("after: {:?} {:?}, {} songs", after.name, after.about, songs.len());
        assert_eq!((after.name.as_str(), after.about.as_str()), (name.as_str(), about.as_str()));
        assert_eq!(songs.iter().map(|t| t.uid.clone()).collect::<Vec<_>>(), order);
        result.expect("edits");
    }

    #[test]
    fn a_blend_says_who_each_song_is_for() {
        let users = r#"{"attributed_users":[{"username":"a","display_name":"Eli","image_url":"https://i.scdn.co/image/eli","description":"Listened to this song"},{"username":"b","display_name":"seidey!","image_url":"https://i.scdn.co/image/seidey","description":"Listened to this artist"}]}"#;
        let entry = json!({ "attributes": [
            { "key": "multiUserAttributionMetadata", "value": users },
            { "key": "shuffle.group_shuffle", "value": "cluster0" },
        ]});
        let listeners = listeners_of(&entry);
        let names: Vec<_> = listeners.iter().map(|l| (l.name.as_str(), l.note.as_str())).collect();
        assert_eq!(names, vec![("Eli", "Listened to this song"), ("seidey!", "Listened to this artist")]);
        let one = Track { listeners: listeners[1..].to_vec(), ..Track::default() };
        let both = Track { listeners, ..Track::default() };
        // Everyone once, in the order they first come up.
        assert_eq!(super::listeners(&[one.clone(), both]).len(), 2);
        let item = song_item(&one, None);
        assert_eq!(item.added_by, vec!["https://i.scdn.co/image/seidey".to_string()]);
        assert_eq!(item.added_by_notes, vec!["Listened to this artist".to_string()]);
        // Any other playlist's songs are for no one in particular.
        assert!(listeners_of(&json!({ "attributes": [] })).is_empty());
    }

    #[test]
    fn search_lists_matching_playlists_first() {
        let list = |id: &str, name: &str| Playlist { id: id.into(), name: name.into(), ..Playlist::default() };
        let lists = [list("a", "Beabadoobee + Wisp setlist"), list("b", "ily")];
        let mut page = Page {
            shelves: vec![
                Shelf { title: crate::search_results::TOP.into(), items: vec![Item::default()], ..Shelf::default() },
                Shelf { items: vec![Item::default()], ..Shelf::default() },
            ],
            ..Page::default()
        };
        crate::library_search::add_to_search(&mut page, &cards(&lists), "wisp BEABADOOBEE");
        assert_eq!(page.shelves[0].items.len(), 1);
        let found = &page.shelves[1].items[0];
        assert_eq!(found.title, "Beabadoobee + Wisp setlist");
        assert_eq!(found.browse_id.as_deref(), Some("spotify:playlist:a"));
        assert_eq!(page.shelves[1].items.len(), 2);
    }

    fn track(title: &str, artists: &[&str], secs: u64) -> Track {
        Track {
            id: "x".into(),
            title: title.into(),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            duration_ms: secs * 1000,
            ..Track::default()
        }
    }

    fn result(title: &str, artists: &[&str], length: &str) -> Item {
        Item {
            title: title.into(),
            subtitle: format!("{} • Album • {length} • 1M plays", artists.join(" & ")),
            artists: artists.iter().map(|a| (a.to_string(), None)).collect(),
            video_id: Some("v".into()),
            ..Item::default()
        }
    }

    #[test]
    fn a_remaster_matches_across_both_ways_of_writing_it() {
        let t = track("Body Movin' - Remastered 2009", &["Beastie Boys"], 184);
        let s = score(&t, &result("Body Movin' (Remastered 2009)", &["Beastie Boys"], "3:04")).unwrap();
        assert!(s >= ENOUGH, "{s}");
    }

    #[test]
    fn a_remix_of_the_song_is_not_the_song() {
        let t = track("Body Movin' - Remastered 2009", &["Beastie Boys"], 184);
        let s = score(&t, &result("Body Movin' (Fatboy Slim Remix/Remastered 2009)", &["Beastie Boys"], "5:33"));
        assert!(s.is_none_or(|s| s < ENOUGH), "{s:?}");
    }

    #[test]
    fn accents_and_joined_artists_still_match() {
        let t = track("Si Me Voy (with The Marías)", &["Cuco", "The Marías"], 203);
        let s = score(&t, &result("Si Me Voy", &["Cuco", "The Marias"], "3:24")).unwrap();
        assert!(s >= ENOUGH, "{s}");
    }

    #[test]
    fn another_song_with_another_title_is_no_match() {
        let t = track("Uprising", &["Muse"], 305);
        assert!(score(&t, &result("Supermassive Black Hole", &["Muse"], "3:32")).is_none());
    }

    #[test]
    fn a_cover_of_the_same_length_is_not_the_song() {
        let t = track("Intergalactic", &["Beastie Boys"], 210);
        let s = score(&t, &result("Intergalactic", &["Dolladolla"], "3:29")).unwrap();
        assert!(s < ENOUGH, "{s}");
    }

    #[test]
    fn the_artists_own_song_in_another_edit_still_plays() {
        let t = track("Intergalactic", &["Beastie Boys"], 210);
        let s = score(&t, &result("Intergalactic", &["Beastie Boys"], "3:51")).unwrap();
        assert!(s >= ENOUGH, "{s}");
    }

    #[test]
    fn half_a_minute_off_is_another_recording() {
        let t = track("Uprising", &["Muse"], 305);
        assert!(score(&t, &result("Uprising", &["Muse"], "6:10")).is_none());
    }

    #[test]
    fn the_same_album_wins_a_tie() {
        let mut t = track("Uprising", &["Muse"], 305);
        t.album = "The Resistance".into();
        let mut on_album = result("Uprising", &["Muse"], "5:05");
        on_album.subtitle = "Muse • The Resistance • 5:05 • 500M plays".into();
        let mut compilation = result("Uprising", &["Muse"], "5:05");
        compilation.subtitle = "Muse • Rock Hits 2010 • 5:05 • 500M plays".into();
        assert!(score(&t, &on_album).unwrap() > score(&t, &compilation).unwrap());
    }

    #[test]
    fn the_explicit_upload_wins_for_an_explicit_song_and_the_clean_one_for_a_clean() {
        let mut t = track("DONNY DARKO (FEAT. LIL UZI VERT)", &["Don Toliver", "Lil Uzi Vert"], 116);
        let clean = result("DONNY DARKO (feat. Lil Uzi Vert)", &["Don Toliver"], "1:57");
        let mut explicit = Item { explicit: true, ..clean.clone() };
        explicit.subtitle = "Don Toliver • HARDSTONE PSYCHO • 1:57 • 2K plays".into();
        let ranked = |t: &Track, item: &Item| rank(t, score(t, item).unwrap(), item);
        assert!(ranked(&t, &clean) > ranked(&t, &explicit));
        t.explicit = true;
        assert!(ranked(&t, &explicit) > ranked(&t, &clean));
        // Only between uploads of the song: a cover's badge makes it no better.
        let cover = Item { explicit: true, ..result("DONNY DARKO", &["Mia Love"], "1:57") };
        assert!(ranked(&t, &clean) > ranked(&t, &cover));
    }

    /// Searches YouTube Music, so only by hand.
    #[test]
    #[ignore]
    fn live_explicit_songs_find_their_explicit_upload() {
        for (title, artist, ms) in [("DONNY DARKO (FEAT. LIL UZI VERT)", "Don Toliver", 116_733), ("GEEKED UP (FEAT. YEAT)", "Don Toliver", 157_613)] {
            let t = Track { duration_ms: ms, explicit: true, album: "HARDSTONE PSYCHO".into(), ..track(title, &[artist], 0) };
            let (found, sure) = search_for(Client::public(), &t);
            let found = found.expect("found");
            println!("{title}: {:?} {}", found.video_id, found.subtitle);
            assert!(sure && found.explicit);
        }
    }

    #[test]
    fn a_stem_is_not_the_song() {
        let t = track("Ice Ice Baby", &["Vanilla Ice"], 255);
        let s = score(&t, &result("Ice Ice Baby (Bass Stem)", &["Vanilla Ice"], "4:15")).unwrap();
        assert!(s < ENOUGH, "{s}");
    }

    #[test]
    fn the_artists_own_upload_stands_in_for_the_song() {
        let t = track("Beautiful Places", &["Hannah Ponce"], 176);
        let mut video = result("x", &["Hannah Ponce"], "2:57");
        video.title = video_title("hannah ponce - beautiful places (official audio)", &t.artists);
        video.subtitle = "Hannah Ponce • 182K views • 2:57".into();
        let s = score(&t, &video).unwrap();
        assert!(s >= ENOUGH, "{s}");
    }

    #[test]
    fn a_fans_slowed_upload_does_not() {
        let t = track("Beautiful Places", &["Hannah Ponce"], 176);
        let mut video = result("x", &["luu_muu"], "3:37");
        video.title = video_title("hannah ponce - beautiful places   slowed and reverb", &t.artists);
        assert!(score(&t, &video).is_none_or(|s| s < ENOUGH));
    }

    #[test]
    fn plays_read_from_the_subtitle() {
        assert_eq!(plays_in("Hannah Ponce • 182K views • 2:57"), 182e3);
        assert_eq!(plays_in("Muse • The Resistance • 5:05 • 1.9M plays"), 1.9e6);
        assert_eq!(plays_in("Luqman • Altered Thinking • 2:06 • 273 plays"), 273.0);
        assert_eq!(plays_in("Muse • The Resistance"), 0.0);
    }

    #[test]
    fn lengths_read_from_the_subtitle() {
        assert_eq!(seconds_in("Muse • The Resistance • 5:05 • 300M plays"), Some(305.0));
        assert_eq!(seconds_in("Muse • 1:02:03"), Some(3723.0));
        assert_eq!(seconds_in("Muse • The Resistance"), None);
    }

    #[test]
    fn credits_list_each_person_once_with_every_role_heaviest_first() {
        let root = json!({
            "roleCredits": [
                { "roleTitle": "Performers", "artists": [
                    { "uri": "a", "name": "AFROJACK", "subroles": ["main artist"], "weight": 11.0 },
                    { "uri": "b", "name": "Nayer", "subroles": ["featured artist"], "weight": 9.0 },
                    { "uri": "c", "name": "Pitbull", "subroles": ["main artist"], "weight": 12.0 } ] },
                { "roleTitle": "Writers", "artists": [
                    { "uri": "d", "name": "Armando C. Perez", "subroles": ["composer", "lyricist"], "weight": 8.0 } ] },
                { "roleTitle": "Producers", "artists": [
                    { "uri": "a", "name": "AFROJACK", "subroles": ["producer"], "weight": 5.0 },
                    { "uri": "e", "name": "Someone", "subroles": [], "weight": 4.0 } ] },
            ],
            "extendedCredits": [],
        });
        let credits = credits_of(&root);
        let names: Vec<&str> = credits.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Pitbull", "AFROJACK", "Nayer", "Armando C. Perez", "Someone"]);
        assert_eq!(credits[1].roles, ["Main Artist", "Producer"]);
        assert_eq!(credits[3].roles, ["Composer", "Lyricist"]);
        // No subrole: the group's name, one of them.
        assert_eq!(credits[4].roles, ["Producer"]);
    }
}
