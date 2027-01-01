//! Minimal InnerTube client for music.youtube.com.
//!
//! Blocking HTTP on worker threads. No async runtime, which keeps both the
//! binary and the idle memory small.

pub mod challenge;
pub mod cookies;
pub mod model;
pub mod parse;
pub mod player;

use crate::item_line::{said, Parts};
use model::*;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Who YouTube Music took this run for while signed out. Asked for the rest
/// of one of its own playlists by a stranger, it starts the list over, for ever.
static VISITOR: OnceLock<String> = OnceLock::new();
const ORIGIN: &str = "https://music.youtube.com";
const BASE: &str = "https://music.youtube.com/youtubei/v1/";
pub(crate) const CLIENT_VERSION: &str = "1.20261101.01.00";
/// The YouTube website's client version, for `post_youtube`.
const WEB_CLIENT_VERSION: &str = "2.20261101.01.00";
/// The iOS YouTube app version the loudness lookup speaks as.
const IOS_VERSION: &str = "20.10.4";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0";

/// How many times the next part of a long page (a playlist's next songs,
/// more results) is tried before the app offers Try again.
pub const MORE_RETRIES: u32 = 3;

/// How long to wait before trying the next part of a page again after
/// `failures` failed tries in a row: a moment longer each time. None once
/// it is time to stop and offer Try again. The same on both apps.
pub fn more_retry_after(failures: u32) -> Option<Duration> {
    (failures < MORE_RETRIES).then(|| Duration::from_millis(1500 * failures as u64))
}

/// Has Google's image hosts cut a picture square around who is in it.
const SQUARED: &str = "-p";

/// An artist's wide picture as a square cover, at any size (`sized`).
fn squared(url: &str) -> String {
    match url.rfind('=') {
        Some(i) if url.contains("googleusercontent.com") => format!("{}=w544-h544-l90-rj{SQUARED}", &url[..i]),
        _ => url.to_string(),
    }
}

/// Artists' pictures, by their channel and by the browse id of the list of
/// their top songs, from the artists' pages opened so far.
static ARTIST_PICTURES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The picture of the artist an id in `ARTIST_PICTURES` is of, if known.
pub(crate) fn known_picture(id: &str) -> Option<String> {
    ARTIST_PICTURES.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

/// Whose songs a list mostly has: their page's browse id, and their name.
fn mostly_by(page: &Page) -> Option<(String, String)> {
    let mut songs: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for item in page.shelves.iter().flat_map(|s| &s.items) {
        if let Some((name, Some(id))) = item.artists.first().filter(|(_, id)| id.as_ref().is_some_and(|id| id.starts_with("UC"))) {
            songs.entry(id).or_insert((0, name)).0 += 1;
        }
    }
    songs.into_iter().max_by_key(|(_, (count, _))| *count).map(|(id, (_, name))| (id.to_string(), name.to_string()))
}

/// What an artist's list of all their top songs is called: YouTube Music
/// says only "Top songs".
fn top_songs_of(name: &str) -> String {
    let own = if name.ends_with(['s', 'S']) { "'" } else { "'s" };
    format!("{name}{own} top songs")
}

/// The one id of each artist whose page was opened, by every id it goes by:
/// an artist's songs, albums and library entry don't all name them the same.
static ARTIST_IDS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

fn note_artist(ids: &[&str], named: &str) {
    let mut known = ARTIST_IDS.lock().unwrap_or_else(|e| e.into_inner());
    for id in ids {
        known.insert(id.to_string(), named.to_string());
    }
}

/// Whether two ids open the same artist's page.
pub fn same_artist(a: &str, b: &str) -> bool {
    let known = ARTIST_IDS.lock().unwrap_or_else(|e| e.into_inner());
    let one = |id: &str| {
        let id = model::artist_page(id);
        known.get(&id).cloned().unwrap_or(id)
    };
    one(a) == one(b)
}

/// The id an artist's songs name them by, on the page `id` of theirs: their
/// page's, or their own YouTube channel's, which opens the same page.
fn artist_id(page: &Page, id: &str, name: &str) -> String {
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    for song in page.shelves.iter().flat_map(|s| &s.items).filter(|item| item.video_id.is_some() && !is_video(item)) {
        for (_, id) in song.artists.iter().filter(|(artist, _)| artist.trim().eq_ignore_ascii_case(name.trim())) {
            if let Some(id) = id {
                *named.entry(id).or_default() += 1;
            }
        }
    }
    if named.contains_key(id) {
        return id.to_string();
    }
    named.into_iter().max_by_key(|&(_, count)| count).map_or(id, |(named, _)| named).to_string()
}

/// Google's image hosts resize on request. Asking for the size we draw
/// saves both download and decode work.
pub fn sized(url: &str, px: u32) -> String {
    if let Some(mix) = sized_mixart(url, px) {
        return mix;
    }
    if let Some(cover) = sized_spotify(url, px) {
        return cover;
    }
    let resizable = url.contains("googleusercontent.com") || url.contains("ggpht.com");
    match url.rfind('=') {
        Some(i) if resizable => {
            let px = ready_size(px);
            // `squared` pictures stay so.
            let crop = if url.ends_with(SQUARED) { SQUARED } else { "" };
            format!("{}=w{px}-h{px}-l90-rj{crop}", &url[..i])
        }
        _ => url.to_string(),
    }
}

/// A Spotify cover is made at 64, 300 and 640 across and kept as it was
/// uploaded, 1000 to 2000, each at the same link with its own code in front.
/// Lists carry the 300, which the big cover blew up soft.
fn sized_spotify(url: &str, px: u32) -> Option<String> {
    const COVER: &str = "i.scdn.co/image/ab67616d0000";
    let code = url.find(COVER)? + COVER.len();
    let picture = url.get(code + 4..)?;
    let size = match px {
        0..=64 => "4851",
        65..=300 => "1e02",
        301..=640 => "b273",
        _ => "82c1",
    };
    Some(format!("{}{size}{picture}", &url[..code]))
}

/// The rows of black to cut from the top, and again from the bottom, of a
/// picture loaded from `url`: YouTube's 4:3 frames (hqdefault, sddefault)
/// are the 16:9 picture between bars, which a square crop would keep.
pub fn frame_bars(url: &str, width: u32, height: u32) -> u32 {
    // 4:3, give or take the rounding of a picture already scaled down.
    if !url.contains("ytimg.com/vi") || (width * 3).abs_diff(height * 4) > 4 {
        return 0;
    }
    height.saturating_sub(width * 9 / 16) / 2
}

/// The size to ask Google's image server for, for a picture `px` across.
/// It makes each size the first time it is asked for, and a large one it
/// hasn't made (1125, a 900 cover at 125%) can take 20 seconds or fail,
/// leaving the player without its cover. The large sizes YouTube's own apps
/// use are always made, so a large picture asks for the next one up and is
/// scaled down here; anything bigger gets the largest, 1200, stretched.
fn ready_size(px: u32) -> u32 {
    const READY: [u32; 2] = [720, 1200];
    if px <= 544 {
        return px;
    }
    READY.into_iter().find(|&ready| ready >= px).unwrap_or(1200)
}

/// A mix's art, as the Discover Mix's: `music.youtube.com/image/mixart?r=…`,
/// where `r` is a small protobuf in base64url whose first two fields are
/// the width and height. They are rewritten to `px`; YouTube Music draws the
/// art at that size. None for any other link, or one not laid out so.
fn sized_mixart(url: &str, px: u32) -> Option<String> {
    let (base, r) = url.split_once("/image/mixart?r=")?;
    let (r, rest) = match r.find('&') {
        Some(i) => (&r[..i], &r[i..]),
        None => (r, ""),
    };
    let bytes = crate::animated_art::base64url(r)?;
    // Field 2 (tag 0x10) then field 3 (tag 0x18), each a varint.
    let varint_end = |from: usize| -> Option<usize> {
        let mut i = from;
        while *bytes.get(i)? & 0x80 != 0 {
            i += 1;
        }
        Some(i + 1)
    };
    if bytes.first() != Some(&0x10) {
        return None;
    }
    let width_end = varint_end(1)?;
    if bytes.get(width_end) != Some(&0x18) {
        return None;
    }
    let height_end = varint_end(width_end + 1)?;
    let mut size = Vec::new();
    let mut v = px;
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            size.push(byte);
            break;
        }
        size.push(byte | 0x80);
    }
    let mut out = vec![0x10];
    out.extend(&size);
    out.push(0x18);
    out.extend(&size);
    out.extend(&bytes[height_end..]);
    let r = crate::services::base64(&out).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    Some(format!("{base}/image/mixart?r={r}{rest}"))
}

#[cfg(test)]
mod sized_tests {
    use super::*;

    #[test]
    fn mixart_takes_the_size_asked_for() {
        let small = "https://music.youtube.com/image/mixart?r=EMgBGMgBMhwIBxoNL2cvMTFqZnE3cXpuOBoJL20vMDkzMzZyYggKBgoECgJlbg";
        let big = "https://music.youtube.com/image/mixart?r=ENgEGNgEMhwIBxoNL2cvMTFqZnE3cXpuOBoJL20vMDkzMzZyYggKBgoECgJlbg";
        // 600 is how YouTube Music asks for its larger one.
        assert_eq!(sized(small, 600), big);
        assert_eq!(sized(big, 200), small);
    }

    #[test]
    fn a_spotify_cover_is_asked_for_at_the_size_drawn() {
        let listed = "https://i.scdn.co/image/ab67616d00001e02feeb61dfc3cbdd19edae48a3";
        let coded = |code| format!("https://i.scdn.co/image/ab67616d0000{code}feeb61dfc3cbdd19edae48a3");
        assert_eq!(sized(listed, 60), coded("4851"));
        assert_eq!(sized(listed, 300), listed);
        assert_eq!(sized(listed, 544), coded("b273"));
        assert_eq!(sized(listed, 1200), coded("82c1"));
        // An artist's picture has other codes, so it stays as it is.
        let artist = "https://i.scdn.co/image/ab6761610000e5ebfeeb61dfc3cbdd19edae48a3";
        assert_eq!(sized(artist, 1200), artist);
    }

    #[test]
    fn large_covers_ask_for_a_size_that_is_made() {
        let cover = "https://yt3.googleusercontent.com/abc=w544-h544-l90-rj";
        assert_eq!(sized(cover, 120), "https://yt3.googleusercontent.com/abc=w120-h120-l90-rj");
        assert_eq!(sized(cover, 544), cover);
        assert_eq!(sized(cover, 600), "https://yt3.googleusercontent.com/abc=w720-h720-l90-rj");
        assert_eq!(sized(cover, 1125), "https://yt3.googleusercontent.com/abc=w1200-h1200-l90-rj");
        assert_eq!(sized(cover, 1500), "https://yt3.googleusercontent.com/abc=w1200-h1200-l90-rj");
        assert_eq!(sized(cover, 1600), "https://yt3.googleusercontent.com/abc=w1200-h1200-l90-rj");
        let square = squared("https://yt3.googleusercontent.com/abc=w2880-h1200-p-l90-rj");
        assert_eq!(sized(&square, 440), "https://yt3.googleusercontent.com/abc=w440-h440-l90-rj-p");
        assert_eq!(sized(&sized(&square, 440), 720), "https://yt3.googleusercontent.com/abc=w720-h720-l90-rj-p");
    }
}

#[derive(Clone)]
struct Auth {
    cookie: String,
    sapisid: String,
    /// Tonearm signed in itself, so this copy is the session's only one
    /// and may be rotated. A cookie pasted from a browser is not.
    own: bool,
}

/// Told the cookie header whenever the session's cookies change, to save
/// it and hand it to whatever else signs requests with it.
type Listener = Box<dyn Fn(&str) + Send + Sync>;

/// When the session is next rotated, and how the last rotations went.
#[derive(Default)]
struct Rotation {
    /// When the next rotation is due. None while signed out.
    next: Option<Instant>,
    /// When a rotation last started, whatever came of it.
    attempted: Option<Instant>,
    /// How long the last answer asked to wait.
    asked: Option<Duration>,
    failures: u32,
    /// A rotation is under way.
    running: bool,
    /// Rotations done in this run, so a request that failed can tell
    /// whether the session changed since it started.
    done: u64,
}

/// Why a rotation is wanted.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// The clock says it is time.
    Due,
    /// A request was refused as signed out. Allowed when no rotation was
    /// tried in the last ten minutes.
    Recover,
    /// Asked for by hand.
    Now,
}

impl Rotation {
    /// A fresh session's clock: the first rotation ten minutes on. Not at
    /// once: right after a sign in the sign in page may still rotate the
    /// same session itself, and a restart soon after the last rotation
    /// would only be answered with HTTP 429.
    fn starting() -> Self {
        Rotation {
            next: Some(Instant::now() + cookies::ROTATE_EVERY),
            ..Rotation::default()
        }
    }

    fn allows(&self, want: Want) -> bool {
        match want {
            Want::Due => self.next.is_some_and(|at| Instant::now() >= at),
            Want::Recover => self.attempted.is_none_or(|at| at.elapsed() >= cookies::ROTATE_EVERY),
            Want::Now => true,
        }
    }
}

/// The signed-in session, shared with the rotation thread.
#[derive(Default)]
struct Session {
    auth: RwLock<Option<Auth>>,
    listener: RwLock<Option<Listener>>,
    rotation: Mutex<Rotation>,
    /// Held while the listener saves, so saves never overlap and the last
    /// one saved is the newest cookie.
    saving: Mutex<()>,
}

impl Session {
    fn auth(&self) -> Option<Auth> {
        self.auth.read().unwrap().clone()
    }

    /// Takes in an answer's `Set-Cookie` headers. Changes nothing when the
    /// answer set none, or when the account signed out or changed while
    /// it was on its way.
    fn take_cookies(&self, sent_as: &str, set_cookies: &[&str]) -> bool {
        if set_cookies.is_empty() {
            return false;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        {
            let mut auth = self.auth.write().unwrap();
            let Some(current) = auth.as_mut().filter(|a| a.sapisid == sent_as) else {
                return false;
            };
            let merged = cookies::merge(&current.cookie, set_cookies, now);
            if merged == current.cookie {
                return false;
            }
            // An answer that takes the sign in away, or swaps the key it
            // is signed with, leaves the old cookie be: it fails as it
            // would have, and says so.
            if sapisid(&merged) != Some(current.sapisid.as_str()) {
                eprintln!("innertube: an answer changed or took away SAPISID; keeping the old cookies");
                return false;
            }
            current.cookie = merged;
        }
        self.tell();
        true
    }

    /// Hands the newest cookie to the listener.
    fn tell(&self) {
        let _saving = self.saving.lock().unwrap();
        let Some(cookie) = self.auth().map(|a| a.cookie) else {
            return;
        };
        if let Some(listener) = self.listener.read().unwrap().as_ref() {
            listener(&cookie);
        }
    }

    /// Rotates the session's cookies once, as music.youtube.com does in its
    /// hidden frame. Blocks for two requests. True when cookies changed.
    fn rotate(&self, http: &ureq::Agent) -> Result<bool, String> {
        let auth = self.auth().ok_or("Not signed in")?;
        let cookie = auth.cookie.clone();
        let page = http
            .get(cookies::ROTATE_PAGE)
            .set("User-Agent", USER_AGENT)
            .set("Referer", "https://music.youtube.com/")
            .set("Cookie", &cookie)
            .call();
        // Without the page, the fixed body still rotates.
        let mut set: Vec<String> = Vec::new();
        let id = match page {
            Ok(page) => {
                set.extend(page.all("set-cookie").into_iter().map(str::to_string));
                page.into_string().ok().and_then(|text| cookies::rotation_id(&text).map(str::to_string))
            }
            Err(e) => {
                eprintln!("innertube: the rotation page failed: {e}");
                None
            }
        };
        let answer = http
            .post(cookies::ROTATE_URL)
            .set("User-Agent", USER_AGENT)
            .set("Content-Type", "application/json")
            .set("Origin", cookies::ROTATE_ORIGIN)
            .set("Referer", cookies::ROTATE_PAGE)
            .set("Cookie", &cookie)
            .send_string(&cookies::rotation_body(id.as_deref()));
        let (asked, set) = match answer {
            Ok(answer) => {
                set.extend(answer.all("set-cookie").into_iter().map(str::to_string));
                let text = answer.into_string().unwrap_or_default();
                (cookies::next_interval(&text), set)
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("Rotating the sign in: HTTP {code}"));
            }
            Err(e) => return Err(format!("Rotating the sign in: {e}")),
        };
        let lines: Vec<&str> = set.iter().map(String::as_str).collect();
        let before = cookie;
        let changed = self.take_cookies(&auth.sapisid, &lines);
        if changed {
            let after = self.auth().map(|a| a.cookie).unwrap_or_default();
            eprintln!("innertube: rotated the sign in: {:?}", cookies::changed_names(&before, &after));
        }
        self.rotation.lock().unwrap().asked = asked;
        Ok(changed)
    }

    /// Notes a rotation's outcome, and when the next one is due.
    fn rotated(&self, result: &Result<bool, String>) {
        let mut rotation = self.rotation.lock().unwrap();
        rotation.running = false;
        match result {
            Ok(_) => {
                rotation.failures = 0;
                rotation.done += 1;
            }
            Err(message) => {
                eprintln!("innertube: {message}");
                rotation.failures += 1;
            }
        }
        let wait = cookies::rotation_wait(rotation.asked.take(), rotation.failures);
        // Signed out meanwhile: nothing more to rotate.
        if rotation.next.is_some() {
            rotation.next = Some(Instant::now() + wait);
        }
    }

    /// Claims a rotation of a session of our own, when `want` allows one
    /// and none is under way.
    fn claim_rotation(&self, want: Want) -> bool {
        if !self.auth().is_some_and(|a| a.own) {
            return false;
        }
        let mut rotation = self.rotation.lock().unwrap();
        if rotation.running || !rotation.allows(want) {
            return false;
        }
        rotation.running = true;
        rotation.attempted = Some(Instant::now());
        true
    }
}

/// Whether a request's error says YouTube couldn't be reached at all.
pub fn unreachable(message: &str) -> bool {
    message.starts_with("Network error")
}

/// Why a request failed, so a refused sign in can be told apart.
enum Refused {
    SignIn(String),
    Other(String),
}

impl Refused {
    fn into_message(self) -> String {
        match self {
            Refused::SignIn(message) | Refused::Other(message) => message,
        }
    }
}

pub struct Client {
    /// Replaced when a request fails to connect: after a change of network
    /// its pooled connections are dead, and the first page would fail on them.
    agent: RwLock<ureq::Agent>,
    session: Arc<Session>,
}

/// A copy for another thread: the same sign-in (the session is shared, so
/// a sign-in or sign-out reaches both), and the same connections for now.
impl Clone for Client {
    fn clone(&self) -> Self {
        let agent = self.agent.read().map(|a| a.clone()).unwrap_or_else(|e| e.into_inner().clone());
        Client { agent: RwLock::new(agent), session: self.session.clone() }
    }
}

pub fn agent(read_timeout: Duration) -> ureq::Agent {
    let builder = ureq::AgentBuilder::new();
    // The computer's own TLS. Android has rustls built in, with Mozilla's
    // roots.
    #[cfg(not(target_os = "android"))]
    let builder = builder.tls_connector(Arc::new(
        native_tls::TlsConnector::new().expect("system TLS is unavailable"),
    ));
    builder
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(read_timeout)
        .try_proxy_from_env(true)
        .build()
}

/// Pulls one cookie value out of a `name=value; name=value` header.
fn cookie_value<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
    cookie.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then_some(value)
    })
}

/// The `Authorization` header signed-in requests to music.youtube.com carry.
pub(crate) fn sapisid_hash(sapisid: &str) -> String {
    sapisid_hash_for(sapisid, ORIGIN)
}

/// As `sapisid_hash`, for a request made from `origin`.
fn sapisid_hash_for(sapisid: &str, origin: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let digest = Sha1::digest(format!("{now} {sapisid} {origin}"));
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("SAPISIDHASH {now}_{hex}")
}

/// A client playback nonce: 16 characters the player makes up for each
/// play, from the 64 that are safe in a URL.
pub(crate) fn playback_nonce(video_id: &str) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut seed = now ^ video_id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    (0..16)
        .map(|_| {
            // xorshift, enough to make each play's nonce its own.
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            CHARS[(seed & 63) as usize] as char
        })
        .collect()
}

/// The SAPISID a cookie header signs requests with, if it has one.
pub(crate) fn sapisid(cookie: &str) -> Option<&str> {
    cookie_value(cookie, "__Secure-3PAPISID").or_else(|| cookie_value(cookie, "SAPISID"))
}

/// A music video rather than a song: search labels it, and its subtitle
/// counts views where a song names its album or plays; or its picture is a
/// YouTube video frame, as a video in a playlist whose line names only the
/// artist. A song's cover comes from googleusercontent instead, except a
/// song YouTube's own search found: its frame holds the cover in the middle,
/// and its line counts plays as only a song's does, so it is no video.
pub fn is_video(item: &Item) -> bool {
    if item.video_id.is_none() {
        return false;
    }
    if said(item).any(|p| p == "Video" || p.ends_with(" views") || p == "1 view") {
        return true;
    }
    item.thumb.contains(VIDEO_FRAME) && !item.thumb.ends_with(SONG_FRAME) && item.plays().is_none()
}

/// In the link of every frame of a YouTube video.
const VIDEO_FRAME: &str = "i.ytimg.com/vi";

/// Ends the link of a frame that holds a song's cover, so the song stays one
/// wherever it is kept or sent. A link's `#` part is never asked for.
const SONG_FRAME: &str = "#song";

/// A video for drawing: the same as `is_video`, so the list, the player and
/// the Song | Video switch agree on what is one.
pub fn wide_art(item: &Item) -> bool {
    is_video(item)
}

/// The heading an artist's top songs get on their page.
pub const POPULAR: &str = "Popular";

/// An artist page's top songs: the first few, with the rest behind its `more`.
pub fn popular(shelves: &[Shelf]) -> Option<&Shelf> {
    shelves.iter().find(|s| !s.carousel && s.title == POPULAR)
}

/// An artist page's latest release: the newest of its albums, singles and
/// EPs by the year their line gives ("Single • 2025"), and of one year the
/// first listed, as each shelf lists its newest first. None when no release
/// on the page gives its year.
pub fn latest_release(shelves: &[Shelf]) -> Option<(&Item, i32)> {
    let year = |item: &Item| Parts::of(item).year.parse::<i32>().ok().filter(|year| (1900..=2200).contains(year));
    shelves
        .iter()
        .flat_map(|shelf| &shelf.items)
        .filter(|item| item.browse_id.as_deref().is_some_and(|id| id.starts_with("MPREb_")))
        .filter_map(|item| Some((item, year(item)?)))
        // The first of the newest, where `max_by_key` would keep the last.
        .fold(None, |best: Option<(&Item, i32)>, (item, year)| match best {
            Some((_, newest)) if newest >= year => best,
            _ => Some((item, year)),
        })
}

/// Whether a release of this year is out this year, here: new.
pub fn out_this_year(year: i32) -> bool {
    use chrono::Datelike;
    chrono::Local::now().year() == year
}

/// The kinds YouTube Music names at the start of a subtitle.
const KIND_LABELS: [&str; 10] = [
    "Song", "Video", "Album", "Single", "EP", "Artist", "Playlist", "Episode", "Podcast", "Profile",
];

/// What kind of thing an item is, as the All search tab names it: YouTube
/// Music's own word when its subtitle starts with one, else worked out from
/// the item (a video's subtitle often leaves "Video" out). Empty when it
/// can't tell.
pub fn kind_label(item: &Item) -> &'static str {
    let first = said(item).next().unwrap_or_default();
    if let Some(label) = KIND_LABELS.iter().find(|l| **l == first) {
        return label;
    }
    if is_video(item) {
        return "Video";
    }
    match item.kind {
        Kind::Song if item.video_id.is_some() => "Song",
        Kind::Album => "Album",
        Kind::Artist => "Artist",
        Kind::Playlist => "Playlist",
        _ => "",
    }
}

/// Accepts what people paste: the raw value or a whole `Cookie: ...` line.
pub fn normalize_cookie(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| l.contains("SAPISID"))?;
    let line = line
        .strip_prefix("Cookie:")
        .or_else(|| line.strip_prefix("cookie:"))
        .unwrap_or(line);
    let cookie = line.trim().to_string();
    cookie_value(&cookie, "__Secure-3PAPISID").or_else(|| cookie_value(&cookie, "SAPISID"))?;
    Some(cookie)
}

/// Gives a page whose header names no kind we know the one its id says: a
/// podcast's has only its author, and a playlist of YouTube's own can be
/// called anything, as "Chart".
fn kind_by_id(header: &mut Header, id: &str) {
    if header.kind != PageKind::Other {
        return;
    }
    if id.starts_with("MPSP") {
        header.kind = PageKind::Podcast;
        header.label = "Podcast".into();
    } else if id.starts_with("VL") {
        header.kind = PageKind::Playlist;
    }
}

impl Client {
    pub fn new() -> Self {
        Client {
            agent: RwLock::new(agent(Duration::from_secs(20))),
            session: Arc::default(),
        }
    }

    /// Signs in with a cookie pasted from a browser, or signs out with
    /// `None`. Returns false when the cookie has no SAPISID in it. The
    /// browser keeps using the same session, so it is never rotated.
    pub fn set_cookie(&self, cookie: Option<&str>) -> bool {
        self.set_session(cookie, false)
    }

    /// As `set_cookie`. `own` says Tonearm signed in itself and holds the
    /// session's only copy, as after its own sign in window: then its
    /// cookies are rotated every ten minutes or so while in use, as a
    /// browser does, and saved through `on_cookie_change`.
    pub fn set_session(&self, cookie: Option<&str>, own: bool) -> bool {
        let auth = cookie.and_then(|c| {
            let sapisid = sapisid(c)?;
            Some(Auth {
                cookie: c.to_string(),
                sapisid: sapisid.to_string(),
                own,
            })
        });
        let ok = auth.is_some();
        // After any save of the old session under way, so signing out and
        // then clearing the saved cookie cannot be undone by a late save.
        let _saving = self.session.saving.lock().unwrap();
        *self.session.auth.write().unwrap() = auth;
        // A new session starts its own rotation clock.
        *self.session.rotation.lock().unwrap() =
            if ok { Rotation::starting() } else { Rotation::default() };
        ok
    }

    /// A signed-out client, kept for what is the same for everyone.
    pub fn public() -> &'static Client {
        static PUBLIC: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
        PUBLIC.get_or_init(Client::new)
    }

    pub fn signed_in(&self) -> bool {
        self.session.auth.read().unwrap().is_some()
    }

    /// The cookie header requests are signed with now. It changes as the
    /// session's cookies are refreshed.
    pub fn cookie(&self) -> Option<String> {
        self.session.auth().map(|a| a.cookie)
    }

    /// Calls `listener` with the whole cookie header whenever the session's
    /// cookies change: from an answer's `Set-Cookie`, or from a rotation.
    /// The app saves it there, and gives it to the resolver. Called on the
    /// thread that made the request, one call at a time. Set once. It must
    /// not call back into this client's sign in.
    pub fn on_cookie_change(&self, listener: impl Fn(&str) + Send + Sync + 'static) {
        *self.session.listener.write().unwrap() = Some(Box::new(listener));
    }

    /// Rotates the session's cookies now, whatever the clock says, when it
    /// is a session of our own. For trying the rotation by hand; it still
    /// never runs two at once. Blocks.
    pub fn rotate_now(&self) -> Result<bool, String> {
        if !self.session.claim_rotation(Want::Now) {
            return Err("Not rotated: a pasted cookie is never rotated, and only one rotation runs at a time".into());
        }
        let result = self.session.rotate(&self.http());
        self.session.rotated(&result);
        result
    }

    /// Starts a rotation on a thread of its own when one is due.
    fn rotate_if_due(&self) {
        if !self.session.claim_rotation(Want::Due) {
            return;
        }
        let session = self.session.clone();
        let http = self.http();
        let started = std::thread::Builder::new()
            .name("rotate-cookies".into())
            .spawn(move || {
                let result = session.rotate(&http);
                session.rotated(&result);
            });
        if started.is_err() {
            self.session.rotation.lock().unwrap().running = false;
        }
    }

    /// After a request was refused as signed out: rotates once, if the
    /// session is our own and has not been rotated lately, and says whether
    /// the request is worth one more try. `done_before` is the rotation
    /// count when the request was sent.
    fn recover(&self, done_before: u64) -> bool {
        if self.session.rotation.lock().unwrap().done != done_before {
            // Rotated since the request went out: try the new cookies.
            return true;
        }
        if !self.session.claim_rotation(Want::Recover) {
            return false;
        }
        let result = self.session.rotate(&self.http());
        self.session.rotated(&result);
        result.is_ok()
    }

    fn http(&self) -> ureq::Agent {
        self.agent.read().unwrap().clone()
    }

    /// Starts over with no pooled connections.
    fn reset_http(&self) {
        *self.agent.write().unwrap() = agent(Duration::from_secs(20));
    }

    pub fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        let done_before = self.session.rotation.lock().unwrap().done;
        let result = match self.post_once(endpoint, body.clone()) {
            // The network may have changed under a kept connection: once more
            // on a fresh one before giving up.
            Err(Refused::Other(e)) if unreachable(&e) => {
                self.reset_http();
                self.post_once(endpoint, body)
            }
            // Signed out: a session of our own may only need rotating.
            // Once, and only when it was not rotated lately.
            Err(Refused::SignIn(e)) if self.recover(done_before) => {
                self.post_once(endpoint, body).map_err(|_| Refused::SignIn(e))
            }
            result => result,
        };
        if result.is_ok() {
            self.rotate_if_due();
        }
        result.map_err(Refused::into_message)
    }

    fn post_once(&self, endpoint: &str, mut body: Value) -> Result<Value, Refused> {
        body["context"] = json!({"client": {
            "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "hl": "en"
        }});
        let auth = self.session.auth();
        let visitor = VISITOR.get().filter(|_| auth.is_none());
        if let Some(visitor) = visitor {
            body["context"]["client"]["visitorData"] = json!(visitor);
        }
        let url = format!("{BASE}{endpoint}?prettyPrint=false");
        let mut request = self
            .http()
            .post(&url)
            .set("User-Agent", USER_AGENT)
            .set("Origin", ORIGIN)
            .set("X-Origin", ORIGIN)
            .set("Accept-Language", "en");
        if let Some(visitor) = visitor {
            request = request.set("X-Goog-Visitor-Id", visitor);
        }
        if let Some(auth) = &auth {
            request = request
                .set("Cookie", &auth.cookie)
                .set("Authorization", &sapisid_hash(&auth.sapisid))
                .set("X-Goog-AuthUser", "0");
        }
        let result = request.send_json(body);
        if let (Some(auth), Ok(response) | Err(ureq::Error::Status(_, response))) = (&auth, &result) {
            self.session.take_cookies(&auth.sapisid, &response.all("set-cookie"));
        }
        match result {
            Ok(response) => {
                let answer: Value = response.into_json().map_err(|e| Refused::Other(format!("Bad response: {e}")))?;
                if let Some(given) = answer["responseContext"]["visitorData"].as_str().filter(|_| auth.is_none()) {
                    VISITOR.get_or_init(|| player::pct_decode(given));
                }
                Ok(answer)
            }
            Err(ureq::Error::Status(401 | 403, _)) if auth.is_some() => Err(Refused::SignIn(
                "YouTube Music rejected the sign in. Sign in again in Settings.".into(),
            )),
            // No sign in left to send, as after one was refused.
            Err(ureq::Error::Status(401, _)) => Err(Refused::Other("Sign in to YouTube Music in Settings".into())),
            Err(ureq::Error::Status(code, _)) => {
                Err(Refused::Other(format!("YouTube Music answered with HTTP {code}")))
            }
            Err(e) => Err(Refused::Other(format!("Network error: {e}"))),
        }
    }

    /// A request to YouTube itself (www.youtube.com, as its web client), for
    /// what YouTube Music's web player leaves out, such as a playlist's
    /// comments. Signed in with the same session.
    pub fn post_youtube(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        self.post_as("https://www.youtube.com", "WEB", WEB_CLIENT_VERSION, endpoint, body)
    }

    /// A request from `origin` speaking as another client (`name` at
    /// `version`), signed in with the same session.
    pub fn post_as(&self, origin: &str, name: &str, version: &str, endpoint: &str, mut body: Value) -> Result<Value, String> {
        body["context"] = json!({"client": {"clientName": name, "clientVersion": version, "hl": "en"}});
        let url = format!("{origin}/youtubei/v1/{endpoint}?prettyPrint=false");
        let mut request = self
            .http()
            .post(&url)
            .set("User-Agent", USER_AGENT)
            .set("Origin", origin)
            .set("X-Origin", origin)
            .set("Accept-Language", "en");
        if let Some(auth) = self.session.auth() {
            request = request
                .set("Cookie", &auth.cookie)
                .set("Authorization", &sapisid_hash_for(&auth.sapisid, origin))
                .set("X-Goog-AuthUser", "0");
        }
        match request.send_json(body) {
            Ok(response) => response.into_json().map_err(|e| format!("Bad response: {e}")),
            Err(ureq::Error::Status(code, _)) => Err(format!("YouTube answered with HTTP {code}")),
            Err(e) => Err(format!("Network error: {e}")),
        }
    }

    /// A request to YouTube Music with a body already encoded (protobuf, or
    /// Google's positional "json+protobuf"), signed in as the web player.
    /// Gives the HTTP status, the answer's content type and its bytes.
    /// For calls whose JSON names aren't known, such as the phone app's.
    pub fn post_raw(&self, endpoint: &str, content_type: &str, body: &[u8]) -> Result<(u16, String, Vec<u8>), String> {
        let url = format!("{BASE}{endpoint}?prettyPrint=false");
        let mut request = self
            .http()
            .post(&url)
            .set("User-Agent", USER_AGENT)
            .set("Origin", ORIGIN)
            .set("X-Origin", ORIGIN)
            .set("Accept-Language", "en")
            .set("Content-Type", content_type)
            .set("X-Goog-Api-Format-Version", "2");
        if let Some(auth) = self.session.auth() {
            request = request
                .set("Cookie", &auth.cookie)
                .set("Authorization", &sapisid_hash(&auth.sapisid))
                .set("X-Goog-AuthUser", "0");
        }
        let response = match request.send_bytes(body) {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(format!("Network error: {e}")),
        };
        let status = response.status();
        let kind = response.content_type().to_string();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut response.into_reader(), &mut bytes).map_err(|e| format!("Bad response: {e}"))?;
        Ok((status, kind, bytes))
    }

    /// Tells YouTube Music of a play, as its web player does: the player
    /// endpoint gives the song's playback and watch time addresses. A ping
    /// to the first adds the song to the account's history; one to the
    /// second says which stretches were heard, the listening time YouTube
    /// Music counts. Does nothing when signed out. Blocks, so call it from
    /// a worker.
    pub fn record_play(&self, play: &crate::listen::Play) -> Result<(), String> {
        if !self.signed_in() {
            return Ok(());
        }
        let response = self.post("player", json!({"videoId": play.video_id}))?;
        let address = |name: &str| {
            response.pointer(&format!("/playbackTracking/{name}/baseUrl")).and_then(Value::as_str).map(str::to_string)
        };
        let playback = address("videostatsPlaybackUrl").ok_or("YouTube Music gave no address to record the play at")?;
        let seconds = |s: f32| format!("{s:.3}");
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(play.at);
        let each = |extra: Vec<(&'static str, String)>| {
            let mut params = vec![
                ("ver", "2".to_string()),
                ("c", "WEB_REMIX".to_string()),
                ("cver", CLIENT_VERSION.to_string()),
                ("cpn", play.nonce.clone()),
                ("rt", since.to_string()),
            ];
            params.extend(extra);
            params
        };
        self.stats_ping(&playback, &each(vec![("cmt", seconds(play.heard.first().map_or(0.0, |s| s.0)))]))?;
        let Some(watchtime) = address("videostatsWatchtimeUrl").filter(|_| !play.heard.is_empty()) else {
            return Ok(());
        };
        let list = |pick: fn(&(f32, f32)) -> f32| play.heard.iter().map(|s| seconds(pick(s))).collect::<Vec<_>>().join(",");
        self.stats_ping(
            &watchtime,
            &each(vec![
                ("cmt", seconds(play.heard.last().map_or(0.0, |s| s.1))),
                ("st", list(|s| s.0)),
                ("et", list(|s| s.1)),
                ("state", "paused".to_string()),
                ("final", "1".to_string()),
            ]),
        )
    }

    /// One signed ping to a playback stats address.
    fn stats_ping(&self, url: &str, params: &[(&str, String)]) -> Result<(), String> {
        // The cookies as they are after the player's answer.
        let Some(auth) = self.session.auth() else {
            return Ok(());
        };
        let request = params.iter().fold(self.http().get(url), |request, (name, value)| request.query(name, value));
        let response = request
            .set("User-Agent", USER_AGENT)
            .set("Origin", ORIGIN)
            .set("Cookie", &auth.cookie)
            .set("Authorization", &sapisid_hash(&auth.sapisid))
            .set("X-Goog-AuthUser", "0")
            .call()
            .map_err(|e| match e {
                ureq::Error::Status(code, _) => format!("YouTube answered with HTTP {code}"),
                e => format!("Network error: {e}"),
            })?;
        self.session.take_cookies(&auth.sapisid, &response.all("set-cookie"));
        Ok(())
    }

    /// A page's answer. Some artists' top songs (Eminem's, 2026-12-28) come
    /// back with nothing at all while signed in, and whole signed out: those
    /// lists, and the rest of a list, are asked for again that way.
    fn post_browse(&self, body: Value) -> Result<Value, String> {
        let answer = self.post("browse", body.clone())?;
        let public = body.get("continuation").is_some()
            || body["browseId"].as_str().is_some_and(|id| id.starts_with("VLOLAK5uy_"));
        let bare = ["contents", "continuationContents", "onResponseReceivedActions"].iter().all(|part| answer.get(part).is_none());
        if bare && public && self.signed_in() {
            return Ok(Client::new().post("browse", body).unwrap_or(answer));
        }
        Ok(answer)
    }

    pub fn browse(&self, id: &str, params: Option<&str>) -> Result<Page, String> {
        let mut body = json!({"browseId": id});
        // An artist's Popular "Show all" opens their top songs' playlist
        // with params, which YouTube Music answers without the playlist's
        // header, and on a signed-in account without its songs. Without
        // them it is the playlist as any other.
        if let Some(p) = params.filter(|_| !id.starts_with("VL")) {
            body["params"] = json!(p);
        }
        let mut page = parse::page(&self.post_browse(body)?);
        if let Some(h) = page.header.as_mut() {
            kind_by_id(h, id);
        }
        // The user's own playlists have no save button to name their
        // playlist. The browse id is the playlist id with "VL" in front.
        if let Some(h) = page.header.as_mut().filter(|h| h.playlist_id.is_none()) {
            if let Some(list) = id.strip_prefix("VL") {
                h.playlist_id = Some(list.to_string());
            }
        }
        // Album tracks do not name their album, since the page is the
        // album. Name it, so "Go to album" works on them in the queue.
        let album = page
            .header
            .as_ref()
            .filter(|h| matches!(h.kind, PageKind::Album | PageKind::Single))
            .filter(|_| id.starts_with("MPREb_"))
            .map(|h| (h.title.clone(), id.to_string()));
        // Nor their artist: the column holds a play count instead. Credit
        // the album's artist, or the player and scrobbles show "2M plays".
        let artist = page
            .header
            .as_ref()
            .filter(|h| !h.byline.is_empty())
            .map(|h| (h.byline.clone(), h.byline_browse_id.clone()));
        if let Some(album) = album {
            let tracks = page.shelves.iter_mut().filter(|s| !s.carousel);
            for item in tracks.flat_map(|s| s.items.iter_mut()) {
                if item.video_id.is_none() {
                    continue;
                }
                if item.album.is_none() {
                    item.album = Some(album.clone());
                }
                if item.artists.is_empty() {
                    if let Some(artist) = &artist {
                        item.artists = vec![artist.clone()];
                        item.subtitle = match item.plays() {
                            Some(plays) => format!("{} • {} • {plays}", artist.0, album.0),
                            None => format!("{} • {}", artist.0, album.0),
                        };
                    }
                }
            }
        }
        if let Some(name) = page.header.as_ref().filter(|h| h.kind == PageKind::Artist).map(|h| h.title.clone()) {
            let opened = model::artist_page(id);
            let named = artist_id(&page, &opened, &name);
            let channel = page.header.as_ref().and_then(|h| h.channel_id.as_deref());
            note_artist(&[&opened, channel.unwrap_or(&opened)], &named);
            page.header.iter_mut().for_each(|h| h.artist_id = Some(named.clone()));
        }
        self.name_top_songs(id, &mut page);
        Ok(page)
    }

    /// The list of all an artist's top songs has the artist's name and
    /// picture, where YouTube Music gives it its first song's cover.
    fn name_top_songs(&self, id: &str, page: &mut Page) {
        let Some(header) = &page.header else { return };
        if header.kind == PageKind::Artist {
            if header.thumb.is_empty() {
                return;
            }
            let picture = squared(&header.thumb);
            let popular = page.shelves.iter().find(|s| s.title == POPULAR).and_then(|s| s.more.as_ref());
            let mut known = ARTIST_PICTURES.lock().unwrap_or_else(|e| e.into_inner());
            for of in [Some(id), header.channel_id.as_deref(), popular.map(|(list, _)| list.as_str())].into_iter().flatten() {
                known.insert(of.to_string(), picture.clone());
            }
            return;
        }
        if !id.starts_with("VLOLAK5uy_") || header.title != "Top songs" {
            return;
        }
        let artist = mostly_by(page);
        let picture = known_picture(id).or_else(|| self.artist_picture(&artist.as_ref()?.0));
        let Some(header) = page.header.as_mut() else { return };
        if let Some((_, name)) = artist {
            header.title = top_songs_of(&name);
        }
        if let Some(picture) = picture {
            header.thumb = picture;
        }
    }

    /// An artist's picture, square, from their page where it wasn't opened
    /// yet. Blocks.
    pub(crate) fn artist_picture(&self, channel: &str) -> Option<String> {
        known_picture(channel).or_else(|| {
            self.browse(channel, None).ok()?;
            known_picture(channel)
        })
    }

    /// Your Liked Music, the newest likes first, a hundred songs a page.
    pub fn liked_songs(&self) -> Result<Vec<Item>, String> {
        const MOST_PAGES: usize = 50;
        let mut songs = Vec::new();
        let mut page = self.browse("VLLM", None)?;
        for _ in 1..MOST_PAGES {
            songs.extend(page.shelves.into_iter().flat_map(|s| s.items));
            let Some(token) = page.continuation else { return Ok(songs) };
            page = self.more(&token)?;
        }
        songs.extend(page.shelves.into_iter().flat_map(|s| s.items));
        Ok(songs)
    }

    pub fn more(&self, token: &str) -> Result<Page, String> {
        Ok(parse::page(&self.post_browse(json!({"continuation": token}))?))
    }

    pub fn search(&self, query: &str) -> Result<Page, String> {
        let mut page = parse::page(&self.post("search", json!({"query": query}))?);
        page.title = format!("Results for \u{201c}{query}\u{201d}");
        Ok(page)
    }

    /// Search results of one kind, for the tabs on the results page, in
    /// YouTube Music's order: 1 songs, 2 videos, 3 albums, 4 artists,
    /// 5 playlists, 6 podcasts. 0 is all.
    pub fn search_in(&self, query: &str, tab: usize) -> Result<Page, String> {
        if tab == 5 {
            return self.search_playlists(query);
        }
        // YouTube Music's filter codes, as its own search page sends them.
        let filter = match tab {
            1 => "II",
            2 => "IQ",
            3 => "IY",
            4 => "Ig",
            5 => "Io",
            6 => "JQ",
            _ => return self.search(query),
        };
        let params = format!("EgWKAQ{filter}AWoMEA4QChADEAQQCRAF");
        let mut page = parse::page(&self.post("search", json!({"query": query, "params": params}))?);
        page.title = format!("Results for \u{201c}{query}\u{201d}");
        Ok(page)
    }

    /// The Playlists tab: people's playlists and YouTube Music's own in one
    /// list, as its search page now offers them as two chips. The general
    /// playlists code it no longer offers is the fallback when both are empty.
    fn search_playlists(&self, query: &str) -> Result<Page, String> {
        let community = "EgeKAQQoAEABagwQDhAKEAMQBBAJEAU=";
        let featured = "EgeKAQQoADgBagwQDhAKEAMQBBAJEAU=";
        let ask = |params: &str| self.post("search", json!({"query": query, "params": params})).map(|r| parse::page(&r));
        let (people, own) = std::thread::scope(|scope| {
            let own = scope.spawn(|| ask(featured));
            (ask(community), own.join().unwrap_or_else(|_| Err("search failed".into())))
        });
        let mut page = match (people, own) {
            (Err(e), Err(_)) => return Err(e),
            (people, own) => {
                let mut page = people.unwrap_or_default();
                let mut items: Vec<Item> = page.shelves.drain(..).flat_map(|s| s.items).collect();
                for item in own.map(|p| p.shelves).unwrap_or_default().into_iter().flat_map(|s| s.items) {
                    if !items.iter().any(|i| i.browse_id.is_some() && i.browse_id == item.browse_id) {
                        items.push(item);
                    }
                }
                if !items.is_empty() {
                    page.shelves = vec![Shelf { title: "Playlists".into(), items, ..Shelf::default() }];
                }
                page
            }
        };
        if page.shelves.is_empty() {
            page = parse::page(&self.post("search", json!({"query": query, "params": "EgWKAQIoAWoMEA4QChADEAQQCRAF"}))?);
        }
        // Some accounts get "No results" for every playlist search while
        // signed out finds them; public playlists are the same for all.
        if page.shelves.is_empty() && self.signed_in() {
            page = Client::public().search_playlists(query)?;
        }
        page.title = format!("Results for \u{201c}{query}\u{201d}");
        Ok(page)
    }

    /// A search's answer as it came, for `--probe search-tab`.
    pub fn raw_search(&self, query: &str, params: &str) -> Result<Value, String> {
        self.post("search", json!({"query": query, "params": params}))
    }

    /// Playlists made by YouTube Music itself, such as its charts.
    pub fn search_featured(&self, query: &str) -> Result<Page, String> {
        let params = "EgeKAQQoADgBagwQDhAKEAMQBBAJEAU=";
        Ok(parse::page(&self.post("search", json!({"query": query, "params": params}))?))
    }

    /// The next page of search results. Search pages continue through the
    /// search endpoint, not browse.
    pub fn search_more(&self, token: &str) -> Result<Page, String> {
        Ok(parse::page(
            &self.post("search", json!({"continuation": token}))?,
        ))
    }

    /// What YouTube Music suggests while a search is typed: completed
    /// queries first, then a few songs, artists and albums.
    pub fn suggest(&self, input: &str) -> Result<(Vec<String>, Vec<Item>), String> {
        let response = self.post("music/get_search_suggestions", json!({"input": input}))?;
        Ok(parse::suggestions(&response))
    }

    /// A song by its id alone, as its radio lists it first: for its name
    /// when only the id is known.
    pub fn song(&self, video_id: &str) -> Option<Item> {
        let (items, _) = self.queue(Some(video_id), None).ok()?;
        items.into_iter().find(|i| i.video_id.as_deref() == Some(video_id))
    }

    /// The play queue for a song, a playlist, or both. With only a song we
    /// ask for its radio, which is what the web client does on a bare click.
    pub fn queue(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
    ) -> Result<(Vec<Item>, Option<String>), String> {
        self.queue_with(video_id, playlist_id, None)
    }

    /// As `queue`, with the params of a watch endpoint. They carry flags
    /// such as shuffle for an artist's shuffle button.
    pub fn queue_with(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        params: Option<&str>,
    ) -> Result<(Vec<Item>, Option<String>), String> {
        let mut body = json!({
            "isAudioOnly": true,
            "enablePersistentPlaylistPanel": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
        });
        if let Some(id) = video_id {
            body["videoId"] = json!(id);
        }
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        match (playlist_id, video_id) {
            (Some(list), _) => body["playlistId"] = json!(list),
            (None, Some(id)) => body["playlistId"] = json!(format!("RDAMVM{id}")),
            (None, None) => return Err("Nothing to play".into()),
        }
        let response = self.post("next", body)?;
        let lyrics = parse::lyrics_browse_id(&response);
        let items = parse::page(&response)
            .shelves
            .into_iter()
            .flat_map(|s| s.items)
            .filter(|i| i.video_id.is_some())
            .collect::<Vec<Item>>();
        // Whose each album is, for when its page comes back empty (out on
        // YouTube but not yet on YouTube Music).
        for item in &items {
            if let (Some((name, id)), Some((artist, artist_id))) = (&item.album, item.artists.first()) {
                crate::upcoming::note_album(id, name, artist, artist_id.as_deref());
            }
        }
        Ok((items, lyrics))
    }

    /// The song a music video is of, and its length, for the song's lyrics:
    /// the same title and artist at any length, as a video's intro and skits
    /// make it longer. `video_sync` then checks it is the same recording by
    /// its sound. None when no song has that title and artist.
    pub fn song_of_video(&self, video_id: &str, title: &str, artist: &str) -> Result<Option<(Item, f32)>, String> {
        use crate::song_version::{clean_title, same_artist, same_title};
        let clean = clean_title(title, artist);
        if clean.is_empty() || artist.is_empty() {
            return Ok(None);
        }
        let page = self.search_in(&format!("{clean} {artist}"), 1)?;
        for song in page.shelves.iter().flat_map(|s| s.items.iter()).take(5) {
            if song.video_id.is_none() || song.video_id.as_deref() == Some(video_id) {
                continue;
            }
            if !same_title(title, artist, &song.title) || !same_artist(artist, &crate::history::artist_of(song)) {
                continue;
            }
            let seconds = self.length_of(song)?;
            return Ok(Some((song.clone(), seconds)));
        }
        Ok(None)
    }

    /// The song of a music video, found by search and kept only when it is
    /// surely the same recording: the same title (less "Official Video" and
    /// the like), the same artist and a length within a few seconds. None
    /// when no song is that sure. (YouTube Music's own song/video pairing
    /// isn't sent to Tonearm.)
    pub fn song_version(&self, video: &Item) -> Result<Option<Item>, String> {
        use crate::song_version::{same_artist, same_length, same_title};
        let artist = crate::history::artist_of(video);
        let title = crate::song_version::clean_title(&video.title, &artist);
        if title.is_empty() || artist.is_empty() {
            return Ok(None);
        }
        let page = self.search_in(&format!("{title} {artist}"), 1)?;
        let mut video_seconds = None;
        for song in page.shelves.iter().flat_map(|s| s.items.iter()).take(5) {
            if song.video_id.is_none() || song.video_id == video.video_id {
                continue;
            }
            if !same_title(&video.title, &artist, &song.title) || !same_artist(&artist, &crate::history::artist_of(song)) {
                continue;
            }
            let video_seconds = match video_seconds {
                Some(s) => s,
                None => *video_seconds.insert(self.length_of(video)?),
            };
            let seconds = self.length_of(song)?;
            if same_length(seconds, video_seconds) {
                return Ok(Some(song.clone()));
            }
        }
        Ok(None)
    }

    /// The music video of a song, as `song_version` finds a video's song
    /// the other way round: the same title and artist, from the Videos
    /// search. Its length may stray further, by `VIDEO_SLACK`, as a video
    /// can open or end with a scene of its own. None when no video is that
    /// sure.
    pub fn video_version(&self, song: &Item) -> Result<Option<Item>, String> {
        use crate::song_version::{clean_title, is_still_upload, same_artist, same_title, VIDEO_SLACK};
        let artist = crate::history::artist_of(song);
        let title = clean_title(&song.title, &artist);
        if title.is_empty() || artist.is_empty() {
            return Ok(None);
        }
        let page = self.search_in(&format!("{title} {artist}"), 2)?;
        let mut song_seconds = None;
        // A still-picture upload is kept only when no real video matches.
        let mut still = None;
        for video in page.shelves.iter().flat_map(|s| s.items.iter()).take(5) {
            if video.video_id.is_none() || video.video_id == song.video_id {
                continue;
            }
            if !same_title(&video.title, &artist, &song.title) || !same_artist(&artist, &crate::history::artist_of(video)) {
                continue;
            }
            let song_seconds = match song_seconds {
                Some(s) => s,
                None => *song_seconds.insert(self.length_of(song)?),
            };
            let seconds = self.length_of(video)?;
            if song_seconds > 0.0 && seconds > 0.0 && (seconds - song_seconds).abs() <= VIDEO_SLACK {
                let mut video = video.clone();
                // Marked a video, as YouTube Music writes one, so both apps
                // show it as one wherever it goes.
                if !is_video(&video) {
                    video.subtitle = format!("Video • {}", video.subtitle);
                }
                if is_still_upload(&video.title) {
                    still.get_or_insert(video);
                    continue;
                }
                return Ok(Some(video));
            }
        }
        Ok(still)
    }

    /// The YouTube Music song a file on this computer is (its tags' title,
    /// artist and length), kept only when surely the same recording, as
    /// `song_version` judges. None when no song is that sure.
    pub fn find_song(&self, title: &str, artist: &str, seconds: f32) -> Result<Option<Item>, String> {
        use crate::song_version::{clean_title, same_artist, same_file_title};
        // A rip keeps more silence at its ends than YouTube's copy.
        const FILE_SLACK: f32 = 5.0;
        let clean = clean_title(title, artist);
        if clean.is_empty() || artist.trim().is_empty() || seconds <= 0.0 {
            return Ok(None);
        }
        // The lead artist alone: tags list every artist ("Ariana Grande;
        // Big Sean"), which only muddies the search.
        let lead = artist.split([';', '/']).next().unwrap_or(artist).trim();
        let page = self.search_in(&format!("{clean} {lead}"), 1)?;
        // Ten deep: other artists' songs of the same name can come first.
        for song in page.shelves.iter().flat_map(|s| s.items.iter()).take(10) {
            if song.video_id.is_none() {
                continue;
            }
            if !same_file_title(title, artist, &song.title) || !same_artist(artist, &crate::history::artist_of(song)) {
                continue;
            }
            let length = self.length_of(song)?;
            if length > 0.0 && (length - seconds).abs() <= FILE_SLACK {
                return Ok(Some(song.clone()));
            }
        }
        Ok(None)
    }

    /// How long an item runs, in seconds: from its details, or else from
    /// YouTube's player. 0 when neither says.
    fn length_of(&self, item: &Item) -> Result<f32, String> {
        let stated = item.duration_secs();
        if stated > 0.0 {
            return Ok(stated);
        }
        // Search rows put the length among the subtitle's parts.
        if let Some(seconds) = Parts::of(item).seconds() {
            return Ok(seconds);
        }
        let Some(id) = item.video_id.as_deref() else { return Ok(0.0) };
        let response = self.post("player", json!({"videoId": id}))?;
        Ok(response["videoDetails"]["lengthSeconds"]
            .as_str()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0))
    }

    /// Plain, untimed lyrics from the track's own Lyrics tab.
    pub fn plain_lyrics(&self, video_id: &str) -> Result<Option<String>, String> {
        let next = self.post("next", json!({"videoId": video_id, "isAudioOnly": true}))?;
        let Some(id) = parse::lyrics_browse_id(&next) else {
            return Ok(None);
        };
        Ok(parse::lyrics(
            &self.post("browse", json!({"browseId": id}))?,
        ))
    }

    /// What YouTube's iOS player is told about a video: its loudness, its
    /// caption tracks. The web player now holds those back without a proof
    /// of being a browser (it answers UNPLAYABLE).
    pub fn ios_player(&self, video_id: &str) -> Result<Value, String> {
        let body = json!({
            "videoId": video_id,
            "context": {"client": {
                "clientName": "IOS", "clientVersion": IOS_VERSION, "hl": "en"
            }},
        });
        self.http()
            .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
            .send_json(body)
            .map_err(|e| format!("Network error: {e}"))?
            .into_json()
            .map_err(|e| format!("Bad response: {e}"))
    }

    /// The song's measured loudness in LKFS, for volume levelling. Asked of
    /// YouTube's iOS player, the one client that states it without a sign
    /// in or a proof of being a browser. None when it gives no figure.
    pub fn loudness(&self, video_id: &str) -> Result<Option<f32>, String> {
        let response = self.ios_player(video_id)?;
        let config = &response["playerConfig"]["audioConfig"];
        Ok(config["trackAbsoluteLoudnessLkfs"]
            .as_f64()
            .or(config["perceptualLoudnessDb"].as_f64())
            .map(|v| v as f32))
    }

    /// A song's credits: each role, such as "Written by", with its names
    /// joined. Empty when YouTube Music has none for it.
    pub fn credits(&self, video_id: &str) -> Result<Vec<(String, String)>, String> {
        let response = self.post("browse", json!({"browseId": format!("MPTC{video_id}")}))?;
        let text = |v: &Value| -> String {
            v["runs"]
                .as_array()
                .map(|runs| {
                    runs.iter()
                        .filter_map(|r| r["text"].as_str())
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default()
        };
        let sections = response["onResponseReceivedActions"][0]["openPopupAction"]["popup"]
            ["dismissableDialogRenderer"]["sections"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        Ok(sections
            .iter()
            .map(|s| &s["dismissableDialogContentSectionRenderer"])
            .map(|s| (text(&s["title"]), text(&s["subtitle"])))
            .filter(|(role, names)| !role.is_empty() && !names.is_empty())
            .collect())
    }

    /// Whether the signed-in user has liked a song, as the player's heart
    /// shows it. None signed out, or when YouTube Music doesn't say.
    pub fn liked(&self, video_id: &str) -> Result<Option<bool>, String> {
        if !self.signed_in() {
            return Ok(None);
        }
        let response = self.post("next", json!({"videoId": video_id, "isAudioOnly": true}))?;
        // Signed in, the heart is always offered: a response in a shape
        // not read yet shows it empty rather than not at all.
        Ok(Some(parse::like_status(&response, video_id).unwrap_or(false)))
    }

    pub fn rate(&self, video_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like { "like/like" } else { "like/removelike" };
        self.post(endpoint, json!({"target": {"videoId": video_id}}))?;
        crate::liked_by::changed(video_id, like);
        Ok(())
    }

    /// Saves an album or playlist to the library, or takes it out.
    pub fn rate_playlist(&self, playlist_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like { "like/like" } else { "like/removelike" };
        self.post(endpoint, json!({"target": {"playlistId": playlist_id}}))
            .map(|_| ())
    }

    /// Follows an artist's channel, or stops following it.
    pub fn subscribe(&self, channel_id: &str, follow: bool) -> Result<(), String> {
        let endpoint = if follow {
            "subscription/subscribe"
        } else {
            "subscription/unsubscribe"
        };
        self.post(endpoint, json!({"channelIds": [channel_id]}))
            .map(|_| ())
    }

    /// All the playlists in the library, for "Add to playlist": title and
    /// playlist id. Liked Music and the episodes list are left out, as
    /// songs cannot be added to them by hand.
    pub fn my_playlists(&self) -> Result<Vec<(String, String)>, String> {
        Ok(crate::my_playlists::youtube(self)?
            .into_iter()
            .filter_map(|i| {
                let list = i.browse_id.as_deref()?.strip_prefix("VL")?.to_string();
                (list != "LM" && list != "SE").then_some((i.title, list))
            })
            .collect())
    }

    /// Makes a playlist, private, with these songs in it. Gives its id.
    pub fn create_playlist(&self, title: &str, video_ids: &[String]) -> Result<String, String> {
        self.create_described(title, "", video_ids)
    }

    /// As `create_playlist`, with a description under the title.
    pub fn create_described(&self, title: &str, description: &str, video_ids: &[String]) -> Result<String, String> {
        self.create_seen_by(title, description, "PRIVATE", video_ids)
    }

    /// As `create_described`, seen by `privacy`: "PUBLIC", "UNLISTED" or
    /// "PRIVATE".
    pub fn create_seen_by(
        &self,
        title: &str,
        description: &str,
        privacy: &str,
        video_ids: &[String],
    ) -> Result<String, String> {
        // YouTube Music refuses a name with angle brackets, and the whole
        // playlist over one id that isn't a YouTube video (a saved file, a
        // Spotify song).
        let title: String = title.chars().filter(|c| !matches!(c, '<' | '>')).collect();
        let title = title.trim();
        let videos: Vec<&String> = video_ids.iter().filter(|id| is_video_id(id)).collect();
        let made = |videos: &[&String]| -> Result<Result<String, Value>, String> {
            let mut body = json!({"title": title, "description": description, "privacyStatus": privacy});
            if !videos.is_empty() {
                body["videoIds"] = json!(videos);
            }
            let response = self.post("playlist/create", body)?;
            Ok(match response.get("playlistId").and_then(Value::as_str) {
                Some(id) => Ok(id.to_string()),
                None => Err(response),
            })
        };
        let result = match made(&videos)? {
            Ok(id) => Ok(id),
            // Refused with songs: made empty, then each song added on its
            // own, so one it won't take doesn't sink the rest.
            Err(_) if !videos.is_empty() => match made(&[])? {
                Ok(id) => {
                    for video in &videos {
                        let _ = self.add_to_playlist(&id, video);
                    }
                    Ok(id)
                }
                Err(response) => Err(response),
            },
            Err(response) => Err(response),
        };
        crate::my_playlists::forget();
        result.map_err(|response| match refusal(&response) {
            Some(reason) => format!("YouTube Music did not make the playlist: {reason}"),
            None => "YouTube Music did not make the playlist".into(),
        })
    }

    /// The browse ids of the playlists the user made, not those they only
    /// saved, with their Spotify ones when Spotify is connected.
    pub fn own_playlists(&self) -> Result<Vec<String>, String> {
        let spotify = std::thread::spawn(crate::spotify::own_playlists);
        let mut own: Vec<String> =
            crate::my_playlists::youtube(self)?.into_iter().filter(|i| i.editable).filter_map(|i| i.browse_id).collect();
        if let Ok(Ok(more)) = spotify.join() {
            own.extend(more.into_iter().map(|(_, id)| id));
        }
        Ok(own)
    }

    /// Adds a song to a playlist of either service, giving its place as
    /// `add_to_playlist_placed` does.
    pub fn add_song_placed(&self, playlist_id: &str, item: &Item) -> Result<Option<String>, String> {
        if crate::spotify::is_playlist(playlist_id) {
            return crate::spotify::add_song(playlist_id, item);
        }
        let video_id = item.video_id.as_deref().ok_or("That has no song to add")?;
        self.add_to_playlist_placed(playlist_id, video_id)
    }

    pub fn delete_playlist(&self, playlist_id: &str) -> Result<(), String> {
        if crate::spotify::playlist_id_of(playlist_id).is_some() {
            return crate::spotify::delete(playlist_id);
        }
        crate::my_playlists::forget();
        self.post("playlist/delete", json!({"playlistId": playlist_id}))
            .map(|_| ())
    }

    pub fn rename_playlist(&self, playlist_id: &str, title: &str) -> Result<(), String> {
        self.edit_playlist(
            playlist_id,
            json!([{"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title}]),
        )
    }

    /// Edit playlist's Save: the title, description and visibility given
    /// ("PUBLIC", "UNLISTED" or "PRIVATE"), in one edit. Those left None
    /// stay as they are; with nothing to change it sends nothing.
    pub fn edit_playlist_details(
        &self,
        playlist_id: &str,
        title: Option<&str>,
        description: Option<&str>,
        privacy: Option<&str>,
    ) -> Result<(), String> {
        // A Spotify playlist has no visibility to set here.
        if crate::spotify::playlist_id_of(playlist_id).is_some() {
            return crate::spotify::edit_details(playlist_id, title, description);
        }
        if title.is_some() {
            crate::my_playlists::forget();
        }
        let mut actions = Vec::new();
        if let Some(title) = title {
            actions.push(json!({"action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title}));
        }
        if let Some(description) = description {
            actions.push(json!({"action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": description}));
        }
        if let Some(privacy) = privacy {
            actions.push(json!({"action": "ACTION_SET_PLAYLIST_PRIVACY", "playlistPrivacy": privacy}));
        }
        if actions.is_empty() {
            return Ok(());
        }
        self.edit_playlist(playlist_id, Value::Array(actions))
    }

    /// Adds a song to a playlist. A song already in it is not added twice.
    pub fn add_to_playlist(&self, playlist_id: &str, video_id: &str) -> Result<(), String> {
        self.edit_playlist(
            playlist_id,
            json!([{
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": video_id,
                "dedupeOption": "DEDUPE_OPTION_SKIP"
            }]),
        )
    }

    /// The playlists a song can be saved to, as YouTube Music's own "Save
    /// to playlist" lists them (most recently changed first), each with
    /// whether the song is already in it.
    pub fn save_targets(&self, video_id: &str) -> Result<Vec<SaveTarget>, String> {
        let body = json!({"videoIds": [video_id]});
        // YouTube Music's answer no longer says which playlists have the
        // song; YouTube's own, for the same account, does.
        let (answer, has, liked) = std::thread::scope(|s| {
            let has = s.spawn(|| self.post_youtube("playlist/get_add_to_playlist", body.clone()));
            let liked = s.spawn(|| self.liked(video_id));
            let answer = self.post("playlist/get_add_to_playlist", body.clone());
            (answer, has.join(), liked.join().ok().and_then(Result::ok).flatten() == Some(true))
        });
        let answer = answer?;
        let mut options = Vec::new();
        collect_key(&answer, "playlistAddToOptionRenderer", &mut options);
        let has = has.ok().and_then(Result::ok).unwrap_or_default();
        let mut theirs = Vec::new();
        collect_key(&has, "playlistAddToOptionRenderer", &mut theirs);
        let has: std::collections::HashSet<&str> = theirs
            .iter()
            .filter(|o| o["containsSelectedVideos"].as_str() == Some("ALL"))
            .filter_map(|o| o["playlistId"].as_str())
            .collect();
        Ok(options
            .into_iter()
            .filter_map(|o| {
                let id = o["playlistId"].as_str()?.to_string();
                let title = text_of(&o["title"]);
                (!title.is_empty()).then(|| SaveTarget {
                    title,
                    line: text_of(&o["shortBylineText"]),
                    art: parse::find(o, "thumbnails")
                        .and_then(Value::as_array)
                        .and_then(|t| t.last())
                        .and_then(|t| t["url"].as_str())
                        .unwrap_or_default()
                        .to_string(),
                    contains: has.contains(id.as_str())
                        || o["containsSelectedVideos"].as_str() == Some("ALL")
                        || (id == "LM" && liked),
                    id,
                })
            })
            .collect())
    }

    /// Whether a song is in any of the user's own playlists (Watch later
    /// aside), for the player's tick. Liked Music isn't counted: the like
    /// is known apart. A music-only track YouTube can't see is found in the
    /// playlists Add to playlist has read ([`Self::youtube_playlists_with`]).
    pub fn in_a_playlist(&self, video_id: &str) -> Result<bool, String> {
        let answer = self.post_youtube("playlist/get_add_to_playlist", json!({"videoIds": [video_id]}))?;
        let mut options = Vec::new();
        collect_key(&answer, "playlistAddToOptionRenderer", &mut options);
        Ok(options
            .iter()
            .any(|o| o["containsSelectedVideos"].as_str() == Some("ALL") && o["playlistId"].as_str() != Some("WL"))
            || held().lock().unwrap().values().any(|(_, songs)| songs.contains(video_id)))
    }

    /// [`Self::in_a_playlist`], and when it says no, the user's YouTube
    /// Music playlists read for the song: a music-only track is in them
    /// though YouTube can't see it. An error when it was in none of those
    /// read and some could not be. Blocks, the first time for a while.
    pub fn in_a_playlist_read(&self, video_id: &str) -> Result<bool, String> {
        if self.in_a_playlist(video_id)? {
            return Ok(true);
        }
        let targets = self.save_targets(video_id)?;
        let listed = std::sync::atomic::AtomicBool::new(false);
        let all = self.youtube_playlists_with(video_id, &targets, |_| listed.store(true, std::sync::atomic::Ordering::SeqCst));
        match listed.into_inner() {
            false if !all => Err("Some playlists couldn't be read".to_string()),
            listed => Ok(listed),
        }
    }

    /// Calls `found` with each of `targets` (as [`Self::save_choices`] gave
    /// them) that holds the song, whichever service it is on: Add to
    /// playlist's ticks and the player's tick both come from here. Spotify
    /// doesn't say which playlists have a song, so each is read. YouTube's
    /// own check can't see a music-only track, so when it ticked no playlist
    /// of its own, those are read too. Blocks until both are done.
    pub fn playlists_holding(&self, item: &Item, targets: &[SaveTarget], found: impl Fn(String) + Sync) {
        let on_spotify = |t: &SaveTarget| crate::spotify::is_playlist(&t.id);
        let ticked_here = targets.iter().any(|t| t.contains && t.id != "LM" && !on_spotify(t));
        std::thread::scope(|scope| {
            if targets.iter().any(on_spotify) {
                scope.spawn(|| {
                    let _ = crate::spotify::playlists_with(item, &found);
                });
            }
            if let Some(video_id) = item.video_id.as_deref().filter(|_| !ticked_here) {
                scope.spawn(|| self.youtube_playlists_with(video_id, targets, &found));
            }
        });
    }

    /// Calls `found` with each of `targets` (YouTube Music playlists, as
    /// [`Self::save_targets`] gave them) that holds the song, reading them
    /// a few at a time. YouTube's own check, which the ticks come from,
    /// can't see a music-only track (some album tracks show only on YouTube
    /// Music), so for one of those it ticks none. A playlist's songs are
    /// kept while its count line stays the same. Returns whether every one
    /// could be read. Blocks.
    pub fn youtube_playlists_with(&self, video_id: &str, targets: &[SaveTarget], found: impl Fn(String) + Sync) -> bool {
        let lists: Vec<&SaveTarget> = targets
            .iter()
            .filter(|t| t.id != "LM" && t.id != "WL" && !crate::spotify::is_playlist(&t.id))
            .collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let all = std::sync::atomic::AtomicBool::new(true);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while let Some(list) = lists.get(next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)) {
                        let kept = held().lock().unwrap().get(&list.id).filter(|(line, _)| *line == list.line).map(|(_, s)| s.contains(video_id));
                        let has = match kept {
                            Some(has) => has,
                            None => {
                                let Ok(songs) = self.playlist_song_ids(&list.id) else {
                                    all.store(false, std::sync::atomic::Ordering::SeqCst);
                                    continue;
                                };
                                let has = songs.contains(video_id);
                                held().lock().unwrap().insert(list.id.clone(), (list.line.clone(), songs));
                                has
                            }
                        };
                        if has {
                            found(list.id.clone());
                        }
                    }
                });
            }
        });
        all.into_inner()
    }

    /// Every song id in a YouTube Music playlist, every page of it.
    fn playlist_song_ids(&self, playlist: &str) -> Result<std::collections::HashSet<String>, String> {
        let page = self.browse(&format!("VL{playlist}"), None)?;
        let mut songs: std::collections::HashSet<String> =
            crate::menu::songs_of(&page).into_iter().filter_map(|s| s.video_id).collect();
        let mut token = page.continuation;
        // 10,000 songs at 100 a page.
        for _ in 0..100 {
            let Some(t) = token.take() else { break };
            let more = self.more(&t)?;
            songs.extend(crate::menu::songs_of(&more).into_iter().filter_map(|s| s.video_id));
            token = more.continuation;
        }
        Ok(songs)
    }

    /// Every playlist Add to playlist offers for `item`: for a YouTube
    /// song, Liked Music and the user's playlists with ticks where it is
    /// already ([`Self::save_targets`]); for anything else (a Spotify
    /// song), the playlists without ticks. Spotify's Liked Songs, ticked
    /// when it has the song, and their own playlists there follow either way.
    pub fn save_choices(&self, item: &Item) -> Result<Vec<SaveTarget>, String> {
        /// How long the list waits for Liked Songs' tick once the rest is
        /// in; a later one comes from [`Client::playlists_holding`].
        const TICK_WAIT: Duration = Duration::from_millis(1500);
        let spotify = std::thread::spawn(crate::spotify::own_playlist_details);
        let (tell, liked) = std::sync::mpsc::channel();
        let asked = item.clone();
        std::thread::spawn(move || tell.send(crate::spotify::is_liked(&asked)));
        let plain = |(title, id): (String, String), line: &str| SaveTarget {
            id,
            title,
            line: line.to_string(),
            art: String::new(),
            contains: false,
        };
        let mut list = match item.video_id.as_deref().filter(|id| is_video_id(id)) {
            _ if !self.signed_in() => Vec::new(),
            Some(id) => self.save_targets(id)?,
            None => self.my_playlists()?.into_iter().map(|p| plain(p, "")).collect(),
        };
        if let Ok(Ok(more)) = spotify.join() {
            list.push(SaveTarget {
                id: crate::spotify::LIKED.to_string(),
                title: "Liked Songs".to_string(),
                art: crate::spotify::LIKED_COVER.to_string(),
                contains: matches!(liked.recv_timeout(TICK_WAIT), Ok(Ok(true))),
                ..SaveTarget::default()
            });
            list.extend(more.into_iter().map(|l| SaveTarget {
                id: crate::spotify::playlist_key(&l.id),
                // Spotify's list of playlists gives no count: none shown then.
                line: match l.count {
                    0 => String::new(),
                    1 => "1 song".to_string(),
                    n => format!("{n} songs"),
                },
                title: l.name,
                art: l.thumb,
                contains: false,
            }));
        }
        if list.is_empty() && !self.signed_in() {
            return Err("Sign in to YouTube Music to save songs".into());
        }
        crate::list_order::sort_choices(&mut list, |t| &t.id, |t| t.contains);
        Ok(list)
    }

    /// Takes a song out of a playlist of either service, by the song.
    pub fn take_out_of_playlist(&self, playlist_id: &str, item: &Item) -> Result<(), String> {
        if crate::spotify::is_playlist(playlist_id) {
            return crate::spotify::remove_item(playlist_id, item);
        }
        self.remove_song_from_playlist(playlist_id, item.video_id.as_deref().ok_or("That has no song to remove")?)
    }

    /// Takes every copy of a song out of a playlist, by the song alone.
    pub fn remove_song_from_playlist(&self, playlist_id: &str, video_id: &str) -> Result<(), String> {
        if let Some((_, songs)) = held().lock().unwrap().get_mut(playlist_id) {
            songs.remove(video_id);
        }
        self.edit_playlist(
            playlist_id,
            json!([{"action": "ACTION_REMOVE_VIDEO_BY_VIDEO_ID", "removedVideoId": video_id}]),
        )
    }

    /// Adds songs to a playlist in order, a batch per request, skipping any
    /// already in it. Calls `progress` with how many are in so far.
    pub fn add_many(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        mut progress: impl FnMut(usize),
    ) -> Result<(), String> {
        // YouTube Music's own app sends at most a few dozen at a time.
        for (n, batch) in video_ids.chunks(50).enumerate() {
            let actions: Vec<Value> = batch
                .iter()
                .map(|id| {
                    json!({
                        "action": "ACTION_ADD_VIDEO",
                        "addedVideoId": id,
                        "dedupeOption": "DEDUPE_OPTION_SKIP"
                    })
                })
                .collect();
            self.edit_playlist(playlist_id, Value::Array(actions))?;
            progress((n * 50 + batch.len()).min(video_ids.len()));
        }
        Ok(())
    }

    /// Takes a song out of a playlist. `set_video_id` says which copy.
    pub fn remove_from_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> Result<(), String> {
        if crate::spotify::playlist_id_of(playlist_id).is_some() {
            return crate::spotify::remove_song(playlist_id, set_video_id);
        }
        self.edit_playlist(
            playlist_id,
            json!([{
                "action": "ACTION_REMOVE_VIDEO",
                "removedVideoId": video_id,
                "setVideoId": set_video_id
            }]),
        )
    }

    /// Puts a playlist's songs in a new order, given by their places
    /// (`setVideoId`s) as the playlist has them and as they should be.
    /// Sends only the songs that have to move, all in one change; says how
    /// many moved.
    pub fn reorder_playlist(&self, playlist_id: &str, before: &[String], after: &[String]) -> Result<usize, String> {
        if crate::spotify::playlist_id_of(playlist_id).is_some() {
            return crate::spotify::reorder(playlist_id, before, after);
        }
        let moves = crate::reorder::moves(before, after);
        if moves.is_empty() {
            return Ok(0);
        }
        let actions: Vec<Value> = moves
            .iter()
            .map(|(song, next)| {
                let mut action = json!({"action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": song});
                if let Some(next) = next {
                    action["movedSetVideoIdSuccessor"] = json!(next);
                }
                action
            })
            .collect();
        self.edit_playlist(playlist_id.strip_prefix("VL").unwrap_or(playlist_id), Value::Array(actions))?;
        Ok(moves.len())
    }

    fn edit_playlist(&self, playlist_id: &str, actions: Value) -> Result<(), String> {
        self.edit_playlist_response(playlist_id, actions).map(|_| ())
    }

    fn edit_playlist_response(&self, playlist_id: &str, actions: Value) -> Result<Value, String> {
        let response = self.post(
            "browse/edit_playlist",
            json!({"playlistId": playlist_id, "actions": actions}),
        )?;
        match response.get("status").and_then(Value::as_str) {
            Some("STATUS_SUCCEEDED") | None => Ok(response),
            Some(_) => Err("YouTube Music did not change the playlist".into()),
        }
    }

    /// `add_to_playlist`, giving the song's place in the playlist (its
    /// `setVideoId`, which removing or moving it needs), or None when it
    /// was in the playlist already and so not added.
    pub fn add_to_playlist_placed(&self, playlist_id: &str, video_id: &str) -> Result<Option<String>, String> {
        if let Some((_, songs)) = held().lock().unwrap().get_mut(playlist_id) {
            songs.insert(video_id.to_string());
        }
        let response = self.edit_playlist_response(
            playlist_id,
            json!([{
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": video_id,
                "dedupeOption": "DEDUPE_OPTION_SKIP"
            }]),
        )?;
        Ok(response
            .get("playlistEditResults")
            .and_then(Value::as_array)
            .and_then(|results| results.first())
            .and_then(|r| r.pointer("/playlistEditVideoAddedResultData/setVideoId"))
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    /// The signed in account's name, picture and handle.
    pub fn account(&self) -> Result<Option<parse::Account>, String> {
        Ok(parse::account(
            &self.post("account/account_menu", json!({}))?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_of_no_known_kind_goes_by_its_id() {
        let kind = |label: &str, kind: PageKind, id: &str| {
            let mut header = Header { label: label.into(), kind, ..Header::default() };
            kind_by_id(&mut header, id);
            (header.kind, header.label)
        };
        assert_eq!(kind("Chart", PageKind::Other, "VLPL4f"), (PageKind::Playlist, "Chart".to_string()));
        assert_eq!(kind("Ann", PageKind::Other, "MPSP1"), (PageKind::Podcast, "Podcast".to_string()));
        assert_eq!(kind("Album", PageKind::Album, "VLOLAK1"), (PageKind::Album, "Album".to_string()));
        assert_eq!(kind("Talk", PageKind::Other, "MPED1").0, PageKind::Other);
    }

    #[test]
    #[ignore = "asks YouTube Music"]
    fn an_artists_top_songs_have_their_picture() {
        let client = Client::new();
        let artist = client.browse("UChC2OO1dG5Vge1Kuc-1QZRg", None).unwrap();
        let picture = squared(&artist.header.unwrap().thumb);
        let popular = artist.shelves.into_iter().find(|s| s.title == POPULAR).unwrap();
        let (list, params) = popular.more.unwrap();
        let shown = || client.browse(&list, params.as_deref()).unwrap().header.unwrap().thumb;
        assert_eq!(shown(), picture);
        // As a pin opened before the artist's page.
        ARTIST_PICTURES.lock().unwrap().clear();
        assert_eq!(shown(), picture);
    }

    #[test]
    fn an_artists_ids_are_one_artist() {
        note_artist(&["UCpage", "UCown"], "UCpage");
        assert!(same_artist("MPLAUCown", "UCpage"));
        assert!(!same_artist("UCother", "UCpage"));
    }

    #[test]
    fn a_top_songs_list_names_its_artist() {
        assert_eq!(top_songs_of("Eminem"), "Eminem's top songs");
        assert_eq!(top_songs_of("The Strokes"), "The Strokes' top songs");
        let song = |name: &str, id: &str| Item { artists: vec![(name.into(), Some(id.into()))], ..Item::default() };
        let mut page = Page::default();
        page.shelves.push(Shelf { items: vec![song("JENNIE", "UCb"), song("The Weeknd", "UCa"), song("The Weeknd", "UCa")], ..Shelf::default() });
        assert_eq!(mostly_by(&page), Some(("UCa".into(), "The Weeknd".into())));
    }

    #[test]
    fn plays_come_out_of_the_line() {
        let item = Item { subtitle: "Dice SoHo \u{2022} 10M plays".into(), ..Item::default() };
        assert_eq!(item.plays(), Some("10M plays"));
        let album = Item { subtitle: "Don Toliver \u{2022} NITROUS".into(), ..Item::default() };
        assert_eq!(album.plays(), None);
    }

    #[test]
    fn only_a_video_frames_bars_are_cut() {
        let frame = "https://i.ytimg.com/vi/abc/hqdefault.jpg";
        assert_eq!(frame_bars(frame, 480, 360), 45);
        // Scaled down by a decoder, and rounded.
        assert_eq!(frame_bars(frame, 213, 160), 20);
        assert_eq!(frame_bars(frame, 1280, 720), 0);
        assert_eq!(frame_bars("https://lh3.googleusercontent.com/a", 480, 360), 0);
    }

    #[test]
    fn the_latest_release_is_the_first_of_the_newest_year() {
        let release = |title: &str, subtitle: &str| Item {
            kind: Kind::Album,
            title: title.into(),
            subtitle: subtitle.into(),
            browse_id: Some(format!("MPREb_{title}")),
            ..Item::default()
        };
        let shelf = |items: Vec<Item>| Shelf { items, carousel: true, ..Shelf::default() };
        let shelves = vec![
            shelf(vec![Item { title: "Song".into(), subtitle: "Song • 2026".into(), ..Item::default() }]),
            shelf(vec![release("Old", "Album • 2019"), release("New", "Album • 2025")]),
            shelf(vec![release("Single", "Single • 2025"), release("Undated", "Single")]),
        ];
        let (item, year) = latest_release(&shelves).expect("a release");
        assert_eq!((item.title.as_str(), year), ("New", 2025));
        assert!(latest_release(&shelves[..1]).is_none());
    }

    #[test]
    fn answers_refresh_the_cookie_and_tell_the_app() {
        let client = Client::new();
        assert!(client.set_session(Some("SID=a; SAPISID=s; SIDCC=1"), true));
        let told = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = told.clone();
        client.on_cookie_change(move |c| sink.lock().unwrap().push(c.to_string()));
        let set = ["SIDCC=2; Domain=.youtube.com; Path=/"];
        assert!(client.session.take_cookies("s", &set));
        assert_eq!(client.cookie().as_deref(), Some("SID=a; SAPISID=s; SIDCC=2"));
        // The same again changes nothing and tells no one.
        assert!(!client.session.take_cookies("s", &set));
        // An answer for an account no longer signed in is left out.
        assert!(!client.session.take_cookies("other", &["SIDCC=3"]));
        // So is one that would take the sign in away.
        assert!(!client.session.take_cookies("s", &["SAPISID=; Max-Age=0"]));
        assert_eq!(client.cookie().as_deref(), Some("SID=a; SAPISID=s; SIDCC=2"));
        assert_eq!(*told.lock().unwrap(), vec!["SID=a; SAPISID=s; SIDCC=2".to_string()]);
        client.set_cookie(None);
        assert!(!client.session.take_cookies("s", &["SIDCC=4"]));
    }

    #[test]
    fn only_our_own_sessions_rotate() {
        let client = Client::new();
        assert!(!client.session.claim_rotation(Want::Now));
        client.set_cookie(Some("SAPISID=s"));
        assert!(!client.session.claim_rotation(Want::Now));
        assert!(!client.session.claim_rotation(Want::Recover));
        assert!(client.rotate_now().is_err());
        client.set_session(Some("SAPISID=s"), true);
        // Not due for ten minutes after signing in, but a refused request
        // may rotate once.
        assert!(!client.session.claim_rotation(Want::Due));
        assert!(client.session.claim_rotation(Want::Recover));
        // Never two at once.
        assert!(!client.session.claim_rotation(Want::Now));
        client.session.rotated(&Ok(true));
        assert!(!client.session.claim_rotation(Want::Due));
        assert!(!client.session.claim_rotation(Want::Recover));
        // Due once the clock says so.
        client.session.rotation.lock().unwrap().next = Some(Instant::now());
        assert!(client.session.claim_rotation(Want::Due));
        // After a failure the wait doubles.
        let before = Instant::now();
        client.session.rotated(&Err("HTTP 429".into()));
        let next = client.session.rotation.lock().unwrap().next.unwrap();
        assert!(next >= before + Duration::from_secs(20 * 60));
        assert!(next < before + Duration::from_secs(21 * 60));
        // Signing out stops it.
        client.set_cookie(None);
        assert!(!client.session.claim_rotation(Want::Now));
    }

    #[test]
    fn videos_are_told_from_songs() {
        let video = Item {
            video_id: Some("a".into()),
            subtitle: "Wisp • 531K views • 6.2K likes".into(),
            ..Item::default()
        };
        let song = Item {
            video_id: Some("b".into()),
            subtitle: "Wisp • 2.7M plays".into(),
            ..Item::default()
        };
        assert!(is_video(&video));
        assert!(!is_video(&song));
        // A video in a playlist names only the artist, but its picture is a frame.
        let in_playlist = Item {
            video_id: Some("c".into()),
            subtitle: "kuala".into(),
            thumb: "https://i.ytimg.com/vi/c/sddefault.jpg".into(),
            ..Item::default()
        };
        assert!(is_video(&in_playlist));
        // A song YouTube's own search found has the frame, and counts plays.
        let found = Item { thumb: in_playlist.thumb.clone(), ..song.clone() };
        assert!(!is_video(&found));
    }
}

/// A YouTube video's id: 11 letters, digits, - or _.
fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The words of the first message YouTube Music put in a reply, as when it
/// turns a request down.
fn refusal(response: &Value) -> Option<String> {
    match response {
        Value::Object(map) => {
            for key in ["responseText", "text", "message"] {
                if let Some(text) = map.get(key) {
                    let words = match text {
                        Value::String(s) => s.clone(),
                        _ => text["runs"]
                            .as_array()
                            .map(|runs| runs.iter().filter_map(|r| r["text"].as_str()).collect())
                            .unwrap_or_default(),
                    };
                    if !words.trim().is_empty() {
                        return Some(words.trim().to_string());
                    }
                }
            }
            map.values().find_map(refusal)
        }
        Value::Array(items) => items.iter().find_map(refusal),
        _ => None,
    }
}

/// A playlist in Add to playlist: its browse id (no VL), name, the line
/// under it, its picture, and whether the song is in it already.
#[derive(Clone, Debug, Default)]
pub struct SaveTarget {
    pub id: String,
    pub title: String,
    pub line: String,
    pub art: String,
    pub contains: bool,
}

/// The user's YouTube Music playlists read by
/// [`Client::youtube_playlists_with`]: each one's count line when read and
/// the song ids in it, by playlist id.
fn held() -> &'static Mutex<std::collections::HashMap<String, (String, std::collections::HashSet<String>)>> {
    static HELD: std::sync::OnceLock<Mutex<std::collections::HashMap<String, (String, std::collections::HashSet<String>)>>> =
        std::sync::OnceLock::new();
    HELD.get_or_init(Default::default)
}

/// Another account signed in: those playlists are someone else's.
pub(crate) fn forget_held() {
    held().lock().unwrap().clear();
}

/// Every value under `key`, anywhere in the reply.
fn collect_key<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                if k == key {
                    out.push(child);
                } else {
                    collect_key(child, key, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| collect_key(i, key, out)),
        _ => {}
    }
}

/// A text as YouTube Music sends it: plain, or in runs.
fn text_of(v: &Value) -> String {
    v["simpleText"].as_str().map(str::to_string).unwrap_or_else(|| {
        v["runs"].as_array().map(|r| r.iter().filter_map(|r| r["text"].as_str()).collect()).unwrap_or_default()
    })
}
