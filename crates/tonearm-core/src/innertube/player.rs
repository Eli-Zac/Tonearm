//! Stream links straight from InnerTube's `player` endpoint.
//!
//! We ask a short list of clients that need no proof-of-origin token, in
//! order, and take the first that hands over a link that opens. Anything
//! odd is a `Miss`, and the song then cannot play.
//!
//! The visionOS client goes first. It states plain links, with neither a
//! signature nor an `n` challenge to solve, and asks for no token. The
//! Samsung TV client comes next, for songs visionOS will not play, such as
//! those made for kids. Its links need the player script's challenges
//! solved, which `challenge.rs` does. Signed in, YouTube Music's web client
//! comes last: its links open only for Premium accounts, as anyone else
//! needs a PO token for them. It alone has their 256 kbps, so a download at
//! High asks it first. These follow yt-dlp's choices as of
//! 2026.11.23. Android VR is left out, as it now wants sign in for every
//! video, and so is the web embedded client, which wants a PO token.
//!
//! Every request carries a visitor id, as yt-dlp's do. Without one,
//! signed out, YouTube answers most songs with "Sign in to confirm you're
//! not a bot". The id comes from the first reply, refused or not, and is
//! kept for the rest of the run, unless YouTube takes it for a bot's.

use super::challenge::{self, PlayerJs, Solved};
use crate::resolver::Stream;
use serde_json::{json, Value};

/// Why a resolve gave up. The kind is for logs and the debug command, and
/// a network failure is asked again on a fresh connection.
#[derive(Debug)]
pub enum Miss {
    /// The network failed under a request. Worth asking again on a fresh
    /// connection, as a change of network leaves kept ones dead.
    Network(String),
    /// The video wants something Tonearm cannot do: a PO token, SABR
    /// only formats, sign in for age, and so on.
    Unsupported(String),
    /// Network trouble, an odd reply, a challenge that would not solve.
    Failed(String),
}

const AGE_LIMIT: &str = "YouTube has an age limit on this song, so it can't play here.";
const NOT_AVAILABLE: &str = "This song isn't available on YouTube.";

/// Whether what a resolve told the listener is about that one song, so the
/// next may well play. Anything else would stop the next one too.
pub fn only_this_song(message: &str) -> bool {
    message == AGE_LIMIT || is_gone(message)
}

/// Whether what a resolve told the listener is that YouTube no longer has
/// this upload.
pub fn is_gone(message: &str) -> bool {
    message == NOT_AVAILABLE
}

/// What a song says that YouTube only gives to someone signed in.
pub const WANTS_SIGN_IN: &str = "YouTube wants a sign in for this song. Check you're signed in to YouTube Music.";

impl Miss {
    /// What to tell the listener. Each client's own answer is in the log.
    pub fn in_words(&self) -> &'static str {
        match self {
            Miss::Network(_) => "Can't reach YouTube. Check your internet connection.",
            Miss::Unsupported(why) if why.contains("confirm your age") => AGE_LIMIT,
            Miss::Unsupported(why) if why.contains("LOGIN_REQUIRED") => WANTS_SIGN_IN,
            Miss::Unsupported(why) if why.contains("UNPLAYABLE") || why.contains("ERROR") => NOT_AVAILABLE,
            Miss::Unsupported(_) | Miss::Failed(_) => "YouTube didn't send this song. Try again in a moment.",
        }
    }
}

impl Miss {
    /// YouTube took the request for a bot's.
    fn doubted(&self) -> bool {
        matches!(self, Miss::Unsupported(why) | Miss::Failed(why) if why.contains("not a bot"))
    }
}

impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Miss::Network(why) => write!(f, "network: {why}"),
            Miss::Unsupported(why) => write!(f, "unsupported: {why}"),
            Miss::Failed(why) => write!(f, "failed: {why}"),
        }
    }
}

// ----------------------------------------------------------------- clients

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// The visionOS YouTube app. Plain links, no token, no sign in.
    Visionos,
    /// music.youtube.com's own web client, signed in.
    WebMusic,
    /// The Samsung TV app. Its links need the player's challenges solved.
    TvSamsung,
}

const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0";
const VISIONOS_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const TV_SAMSUNG_UA: &str = "Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/2.4.0 TV Safari/538.1";

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Visionos => "visionos",
            Kind::WebMusic => "web_music",
            Kind::TvSamsung => "tv_samsung",
        }
    }

    /// Its name for people, in the status line.
    fn name(self) -> &'static str {
        match self {
            Kind::Visionos => "visionOS",
            Kind::WebMusic => "YouTube Music",
            Kind::TvSamsung => "Samsung TV",
        }
    }

    fn user_agent(self) -> &'static str {
        match self {
            Kind::Visionos => VISIONOS_UA,
            Kind::TvSamsung => TV_SAMSUNG_UA,
            Kind::WebMusic => BROWSER_UA,
        }
    }

    /// Whether the links come with ciphers from the web player script, so
    /// the request must name that script's `signatureTimestamp`.
    fn needs_player_js(self) -> bool {
        matches!(self, Kind::WebMusic | Kind::TvSamsung)
    }

    /// The `X-YouTube-Client-Name` number and the version, as the apps
    /// send them.
    fn client_header(self) -> (&'static str, &'static str) {
        match self {
            Kind::WebMusic => ("67", super::CLIENT_VERSION),
            Kind::Visionos => ("101", "1.02"),
            Kind::TvSamsung => ("7", "5.20260707"),
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Kind::WebMusic => "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
            _ => "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
        }
    }

    fn context(self) -> Value {
        match self {
            Kind::WebMusic => json!({"client": {
                "clientName": "WEB_REMIX",
                "clientVersion": super::CLIENT_VERSION,
                "hl": "en",
            }}),
            Kind::Visionos => json!({"client": {
                "clientName": "VISIONOS",
                "clientVersion": "1.02",
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1",
                "osName": "visionOS",
                "osVersion": "26.5.23O471",
                "hl": "en",
            }}),
            Kind::TvSamsung => json!({"client": {
                "clientName": "TVHTML5",
                "clientVersion": "5.20260707",
                "deviceMake": "Samsung",
                "deviceModel": "UKS9800",
                "osName": "Tizen",
                "osVersion": "2.4.0",
                "hl": "en",
            }}),
        }
    }
}

/// The clients to ask, in order. One whose link was lately cut off
/// partway goes last, and of those, the one cut off latest: with more than
/// one refused, the usual order would ask the same one again and again.
/// `best` puts the one with the best quality ahead of the quickest.
fn order(signed_in: bool, best: bool) -> Vec<Kind> {
    let mut kinds = if signed_in && best {
        vec![Kind::WebMusic, Kind::Visionos, Kind::TvSamsung]
    } else if signed_in {
        vec![Kind::Visionos, Kind::TvSamsung, Kind::WebMusic]
    } else {
        vec![Kind::Visionos, Kind::TvSamsung]
    };
    let refused = refused_lately();
    kinds.sort_by_key(|kind| refused.iter().position(|r| r == kind).map_or(0, |at| at + 1));
    kinds
}

/// YouTube sometimes cuts every link one client hands out after its first
/// megabyte, for minutes at a time, while a link checked the moment before
/// still opened. For that long the client's links come last.
const REFUSED_FOR: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The links given out, each with its song and client, newest last, and the
/// clients whose links were cut off, with when, the latest last.
static SERVED: std::sync::Mutex<Vec<(String, String, Kind)>> = std::sync::Mutex::new(Vec::new());
static REFUSED: std::sync::Mutex<Vec<(Kind, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

fn served(url: &str, video_id: &str, kind: Kind) {
    let mut served = SERVED.lock().unwrap();
    if served.len() >= 64 {
        served.remove(0);
    }
    served.push((url.to_string(), video_id.to_string(), kind));
    crate::play_status::link_given(url, video_id, kind.name());
}

fn refused_lately() -> Vec<Kind> {
    let mut refused = REFUSED.lock().unwrap();
    refused.retain(|(_, at)| at.elapsed() < REFUSED_FOR);
    refused.iter().map(|(kind, _)| *kind).collect()
}

/// A song's link stopped playing partway: its client's links come last for
/// a while, so the next resolve, of this song or any, goes to another.
pub fn link_refused(video_id: &str) {
    refuse(video_id, |(_, id, _)| id == video_id);
}

/// As `link_refused`, for the link itself: another of the song's may have
/// been given out since, by a client that is fine.
pub fn url_refused(video_id: &str, url: &str) {
    refuse(video_id, |(link, ..)| link == url);
}

fn refuse(video_id: &str, which: impl Fn(&(String, String, Kind)) -> bool) {
    let kind = SERVED.lock().unwrap().iter().rev().find(|link| which(link)).map(|(.., kind)| *kind);
    if let Some(kind) = kind {
        crate::audio::note(&format!("stream for {video_id}: {} link refused, its links go last for now", kind.label()));
        goes_last(kind);
    }
}

fn goes_last(kind: Kind) {
    let mut refused = REFUSED.lock().unwrap();
    refused.retain(|(k, _)| *k != kind);
    refused.push((kind, std::time::Instant::now()));
}

// ----------------------------------------------------------------- resolve

/// Which stream to find.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    /// M4A audio, for the audio engine.
    Audio,
    /// The very audio file another link was for, by its format number and
    /// length in bytes: a download cut off partway can only carry on in that
    /// one. Clients differ in what they offer (a Premium account's 256 kbps),
    /// and the rest of another file is noise where the first left off.
    File { itag: u64, length: u64 },
    /// The best M4A audio YouTube Music's own client has, asked while the
    /// song already plays from a quicker one.
    Better,
    /// The picture of a music video alone, as H.264 in an MP4 (which both
    /// Windows and Android decode on the graphics chip), no taller than
    /// this many lines. These come as fragmented MP4, which Android plays
    /// and Windows' own MP4 reader does not.
    Video { max_height: u32 },
    /// A music video as one plain (not fragmented) MP4 with its sound in,
    /// as YouTube still serves at 360 lines (itag 18): what Windows' own
    /// MP4 reader can open.
    Plain,
}

impl Want {
    /// The file `url` is a link to, from what YouTube writes in it.
    pub fn file_of(url: &str) -> Option<Want> {
        let number = |name: &str| query_get(url, name)?.parse().ok();
        Some(Want::File { itag: number("itag")?, length: number("clen")? })
    }

    fn is_audio(self) -> bool {
        matches!(self, Want::Audio | Want::File { .. } | Want::Better)
    }
}

/// Resolves a video id to an M4A audio stream. `cookie` is the raw
/// `Cookie:` header when signed in.
pub fn resolve(
    http: &ureq::Agent,
    cookie: Option<&str>,
    video_id: &str,
) -> Result<Stream, Miss> {
    resolve_for(http, cookie, video_id, Want::Audio)
}

/// Resolves a video id to the stream `want` asks for.
pub fn resolve_for(
    http: &ureq::Agent,
    cookie: Option<&str>,
    video_id: &str,
    want: Want,
) -> Result<Stream, Miss> {
    let cookie = cookie.filter(|c| super::sapisid(c).is_some());
    let ask = || {
        let had_visitor = visitor().is_some();
        match resolve_once(http, cookie, video_id, want) {
            // A resolve with no visitor id is mostly refused signed out.
            // The replies have handed one over by now, so ask again with it.
            Err(_) if !had_visitor && visitor().is_some() => resolve_once(http, cookie, video_id, want),
            result => result,
        }
    };
    let result = again_while_doubted(ask(), cookie.is_some(), std::thread::sleep, || {
        forget_visitor();
        ask()
    });
    if want == Want::Audio {
        crate::play_status::finding(video_id, None);
    }
    result
}

/// How often a song is asked for again, signed out, while YouTube takes the
/// request for a bot's, and how long to wait before each.
const DOUBTED_WAITS: [u64; 2] = [400, 1500];

/// Signed out, YouTube refuses some visitor ids with "confirm you're not a
/// bot", and the very same song can play when asked with a new one, as
/// `ask` does. A network it refuses every time gets the refusal in the end.
fn again_while_doubted<T>(
    first: Result<T, Miss>,
    signed_in: bool,
    wait: impl Fn(std::time::Duration),
    mut ask: impl FnMut() -> Result<T, Miss>,
) -> Result<T, Miss> {
    let mut result = first;
    for ms in DOUBTED_WAITS {
        if signed_in || !matches!(&result, Err(miss) if miss.doubted()) {
            break;
        }
        wait(std::time::Duration::from_millis(ms));
        result = ask();
    }
    result
}

fn resolve_once(http: &ureq::Agent, cookie: Option<&str>, video_id: &str, want: Want) -> Result<Stream, Miss> {
    let mut unsupported = Vec::new();
    let mut failed = Vec::new();
    let mut network = false;
    let kinds = match want {
        Want::Better if cookie.is_none() => Vec::new(),
        Want::Better => vec![Kind::WebMusic],
        _ => order(cookie.is_some(), want == Want::Audio && crate::settings::best_wanted()),
    };
    for (asked, &kind) in kinds.iter().enumerate() {
        if want == Want::Audio {
            crate::play_status::finding(video_id, Some(asked * 100 / kinds.len()));
        }
        let started = std::time::Instant::now();
        let result = attempt(http, kind, cookie, video_id, want);
        let took = started.elapsed().as_secs_f32();
        crate::audio::note(&match &result {
            Ok(_) => format!("stream for {video_id}: {} answered in {took:.2} s", kind.label()),
            Err(why) => format!("stream for {video_id}: nothing from {} in {took:.2} s: {why}", kind.label()),
        });
        match result {
            Ok(stream) => return Ok(stream),
            Err(Miss::Unsupported(why)) => unsupported.push(format!("{}: {why}", kind.label())),
            Err(Miss::Failed(why)) => failed.push(format!("{}: {why}", kind.label())),
            Err(Miss::Network(why)) => {
                network = true;
                failed.push(format!("{}: network: {why}", kind.label()));
            }
        }
    }
    if failed.is_empty() {
        return Err(Miss::Unsupported(unsupported.join("; ")));
    }
    failed.extend(unsupported);
    let why = failed.join("; ");
    Err(if network { Miss::Network(why) } else { Miss::Failed(why) })
}

/// Asks one client and checks that the link it gives opens.
fn attempt(
    http: &ureq::Agent,
    kind: Kind,
    cookie: Option<&str>,
    video_id: &str,
    want: Want,
) -> Result<Stream, Miss> {
    let player = if kind.needs_player_js() {
        Some(challenge::current_player(http).map_err(|e| Miss::Failed(format!("player script: {e}")))?)
    } else {
        None
    };
    let response = ask(http, kind, cookie, video_id, player.as_ref())?;
    let mut player = player;
    let (url, duration) = build(&response, want, &mut |sig, n| {
        // Ciphers in a reply from a client we sent no timestamp to are
        // rare, but they need a player all the same.
        if player.is_none() {
            player = Some(challenge::current_player(http)?);
        }
        challenge::solve(http, player.as_ref().unwrap(), sig, n)
    })?;
    let headers = vec![("User-Agent".to_string(), kind.user_agent().to_string())];
    verify(http, &url, &headers).inspect_err(|miss| {
        if let Miss::Failed(_) = miss {
            goes_last(kind);
        }
    })?;
    let quality = crate::resolver::quality(&url).unwrap_or_default();
    crate::audio::note(&format!("stream for {video_id}: {} link, {quality}", kind.label()));
    served(&url, video_id, kind);
    Ok(Stream {
        url,
        duration,
        headers,
    })
}

fn ask(
    http: &ureq::Agent,
    kind: Kind,
    cookie: Option<&str>,
    video_id: &str,
    player: Option<&PlayerJs>,
) -> Result<Value, Miss> {
    let mut body = json!({
        "videoId": video_id,
        "context": kind.context(),
        "contentCheckOk": true,
        "racyCheckOk": true,
        "playbackContext": {"contentPlaybackContext": {
            "html5Preference": "HTML5_PREF_WANTS",
        }},
    });
    if let Some(player) = player {
        body["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"] = json!(player.sts);
    }
    let (client_name, client_version) = kind.client_header();
    let mut request = http
        .post(kind.endpoint())
        .set("User-Agent", kind.user_agent())
        .set("Accept-Language", "en")
        .set("X-YouTube-Client-Name", client_name)
        .set("X-YouTube-Client-Version", client_version);
    if kind != Kind::WebMusic {
        request = request.set("Origin", "https://www.youtube.com");
    }
    let visitor = visitor();
    if let Some(visitor) = &visitor {
        body["context"]["client"]["visitorData"] = json!(visitor);
        request = request.set("X-Goog-Visitor-Id", visitor);
    }
    if kind == Kind::WebMusic {
        // Reached only when signed in, see `resolve`.
        let cookie = cookie.ok_or_else(|| Miss::Failed("no sign in".into()))?;
        let sapisid = super::sapisid(cookie).ok_or_else(|| Miss::Failed("no SAPISID".into()))?;
        request = request
            .set("Origin", super::ORIGIN)
            .set("X-Origin", super::ORIGIN)
            .set("Cookie", cookie)
            .set("Authorization", &super::sapisid_hash(sapisid))
            .set("X-Goog-AuthUser", "0");
    }
    match request.send_json(body) {
        Ok(response) => {
            let reply: Value = response
                .into_json()
                .map_err(|e| Miss::Failed(format!("bad response: {e}")))?;
            if visitor.is_none() {
                if let Some(given) = reply["responseContext"]["visitorData"].as_str() {
                    keep_visitor(&pct_decode(given));
                }
            }
            Ok(reply)
        }
        Err(ureq::Error::Status(code, _)) => Err(Miss::Failed(format!("player answered HTTP {code}"))),
        Err(e) => Err(Miss::Network(e.to_string())),
    }
}

static VISITOR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The visitor id YouTube gave this run, if it has given one yet.
fn visitor() -> Option<String> {
    VISITOR.lock().ok()?.clone()
}

fn keep_visitor(id: &str) {
    if let Ok(mut kept) = VISITOR.lock() {
        if kept.is_none() && !id.is_empty() {
            *kept = Some(id.to_string());
        }
    }
}

/// The next request goes without one, and its answer brings a new one.
fn forget_visitor() {
    if let Ok(mut kept) = VISITOR.lock() {
        *kept = None;
    }
}

/// Ranged GETs, so a link that will not open sends us on to the next
/// client now instead of failing at playback. Some links open at the start
/// and are refused from 1 MiB on, which ends the song when it is reached
/// or sought to, so a second range is asked from there: as long as the
/// download's own, as a short one is let through. Its answer is enough, and
/// the bytes are left unread.
fn verify(http: &ureq::Agent, url: &str, headers: &[(String, String)]) -> Result<(), Miss> {
    const MIB: u64 = 1024 * 1024;
    for range in ["bytes=0-1023".to_string(), format!("bytes={MIB}-{}", MIB + crate::audio::CHUNK - 1)] {
        let mut request = http.get(url).set("Range", &range);
        for (key, value) in headers {
            request = request.set(key, value);
        }
        match request.call() {
            // Past the end of a file shorter than that is no fault.
            Ok(_) | Err(ureq::Error::Status(416, _)) => {}
            Err(ureq::Error::Status(code, _)) => return Err(Miss::Failed(format!("link answered HTTP {code} at {range}"))),
            Err(e) => return Err(Miss::Network(format!("link check: {e}"))),
        }
    }
    Ok(())
}

// ----------------------------------------------------------------- parsing

/// A chosen format, before its challenges are solved.
#[derive(Debug)]
struct Pick {
    /// The link, or for a cipher the link it wraps.
    url: String,
    /// For a `signatureCipher`: the query parameter the signature goes in,
    /// and the scrambled signature.
    cipher: Option<(String, String)>,
    seconds: f32,
}

/// Reads a player reply and turns it into a ready link and its length.
/// `solve` is given the scrambled signatures and `n` values and returns
/// what they become.
fn build(
    response: &Value,
    want: Want,
    solve: &mut dyn FnMut(&[String], &[String]) -> Result<Solved, String>,
) -> Result<(String, f32), Miss> {
    let pick = pick(response, want)?;
    let mut url = pick.url;
    let sigs: Vec<String> = pick.cipher.iter().map(|(_, s)| s.clone()).collect();
    let ns: Vec<String> = query_get(&url, "n").into_iter().collect();
    if !sigs.is_empty() || !ns.is_empty() {
        let solved = solve(&sigs, &ns).map_err(|e| Miss::Failed(format!("challenge: {e}")))?;
        if let Some((param, scrambled)) = &pick.cipher {
            let sig = solved
                .sig
                .get(scrambled)
                .ok_or_else(|| Miss::Failed("signature was not solved".into()))?;
            url = query_set(&url, param, sig);
        }
        if let Some(n) = ns.first() {
            // Left as is, the link is throttled to a crawl.
            let better = solved
                .n
                .get(n)
                .ok_or_else(|| Miss::Failed("n challenge was not solved".into()))?;
            url = query_set(&url, "n", better);
        }
    }
    Ok((url, pick.seconds))
}

/// The AAC format to play at `quality` (Settings' playback quality):
/// Low the lightest, Normal itag 140 (128 kbps), High the best. Each falls
/// back to the nearest there is.
fn audio_at<'a, I: Iterator<Item = &'a Value>>(formats: impl Fn() -> I, quality: i32) -> Option<&'a Value> {
    let bitrate = |f: &&Value| f["bitrate"].as_u64().unwrap_or(0);
    match quality {
        crate::settings::QUALITY_LOW => formats().min_by_key(bitrate),
        crate::settings::QUALITY_NORMAL => formats()
            .find(|f| f["itag"].as_u64() == Some(140))
            .or_else(|| formats().max_by_key(bitrate)),
        _ => formats().max_by_key(bitrate),
    }
}

/// For audio, M4A only, as the audio engine decodes AAC and not Opus, at
/// the playback quality Settings ask for. For video, the tallest
/// H.264 MP4 picture within the height asked for, else the shortest.
fn pick(response: &Value, want: Want) -> Result<Pick, Miss> {
    let status = &response["playabilityStatus"];
    match status["status"].as_str() {
        Some("OK") => {}
        Some(other) => {
            let reason = status["reason"].as_str().unwrap_or("no reason given");
            return Err(Miss::Unsupported(format!("{other}: {reason}")));
        }
        None => return Err(Miss::Failed("reply has no playability status".into())),
    }
    let data = &response["streamingData"];
    if data.is_null() {
        return Err(Miss::Unsupported("no streaming data".into()));
    }
    // A song's own upload is its cover held still over the audio: no music
    // video to show. Not every client says which it is.
    if !want.is_audio()
        && response["videoDetails"]["musicVideoType"].as_str() == Some("MUSIC_VIDEO_TYPE_ATV")
    {
        return Err(Miss::Unsupported("a song, not a music video".into()));
    }
    let formats: Vec<&Value> = ["adaptiveFormats", "formats"]
        .iter()
        .filter_map(|k| data[*k].as_array())
        .flatten()
        .collect();
    let aac = |f: &&Value| {
        let mime = f["mimeType"].as_str().unwrap_or("");
        mime.starts_with("audio/mp4") && mime.contains("mp4a")
    };
    let h264 = |f: &&Value| {
        let mime = f["mimeType"].as_str().unwrap_or("");
        mime.starts_with("video/mp4") && mime.contains("avc1") && !mime.contains("mp4a")
    };
    let openable = |f: &&Value| f["url"].is_string() || f["signatureCipher"].is_string();
    let height = |f: &Value| f["height"].as_u64().unwrap_or(0);
    let plain = |f: &&Value| {
        let mime = f["mimeType"].as_str().unwrap_or("");
        mime.starts_with("video/mp4") && mime.contains("avc1") && mime.contains("mp4a")
    };
    let candidates: Vec<&Value> = match want {
        Want::Audio | Want::File { .. } | Want::Better => formats.iter().copied().filter(aac).collect(),
        Want::Video { .. } => formats.iter().copied().filter(h264).collect(),
        // Only the old single-file formats, not the adaptive ones.
        Want::Plain => data["formats"].as_array().into_iter().flatten().filter(plain).collect(),
    };
    let openable_ones = || candidates.iter().copied().filter(openable);
    let chosen = match want {
        Want::Audio => audio_at(openable_ones, crate::settings::quality_now()),
        Want::Better => audio_at(openable_ones, crate::settings::QUALITY_HIGH),
        Want::File { itag, length } => openable_ones().find(|f| {
            f["itag"].as_u64() == Some(itag) && f["contentLength"].as_str().and_then(|l| l.parse().ok()) == Some(length)
        }),
        Want::Video { max_height } => openable_ones()
            .filter(|f| height(f) <= max_height as u64)
            .max_by_key(|f| (height(f), f["bitrate"].as_u64().unwrap_or(0)))
            .or_else(|| openable_ones().min_by_key(|f| height(f))),
        Want::Plain => openable_ones().max_by_key(|f| height(f)),
    };
    let Some(format) = chosen else {
        return Err(Miss::Unsupported(if matches!(want, Want::File { .. }) {
            "not the same file".into()
        } else if !candidates.is_empty() || data["serverAbrStreamingUrl"].is_string() {
            "formats come as SABR only".into()
        } else if want.is_audio() {
            "no M4A audio format".into()
        } else if want == Want::Plain {
            "no plain MP4 format".into()
        } else {
            "no H.264 video format".into()
        }));
    };
    let seconds = format["approxDurationMs"]
        .as_str()
        .and_then(|ms| ms.parse::<f32>().ok())
        .map(|ms| ms / 1000.0)
        .or_else(|| {
            response["videoDetails"]["lengthSeconds"]
                .as_str()
                .and_then(|s| s.parse().ok())
        })
        .unwrap_or(0.0);
    if let Some(url) = format["url"].as_str() {
        return Ok(Pick {
            url: url.to_string(),
            cipher: None,
            seconds,
        });
    }
    let cipher = format["signatureCipher"].as_str().unwrap_or_default();
    let (mut url, mut s, mut sp) = (None, None, None);
    for pair in cipher.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = pct_decode(value);
        match key {
            "url" => url = Some(value),
            "s" => s = Some(value),
            "sp" => sp = Some(value),
            _ => {}
        }
    }
    match (url, s) {
        (Some(url), Some(s)) => Ok(Pick {
            url,
            cipher: Some((sp.unwrap_or_else(|| "signature".into()), s)),
            seconds,
        }),
        _ => Err(Miss::Failed("odd signatureCipher".into())),
    }
}

// ------------------------------------------------------------ query strings

pub(super) fn pct_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(b);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One query parameter's decoded value.
fn query_get(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| pct_decode(value))
    })
}

/// The link with one query parameter set, in place when it is there and
/// on the end when not. The rest is left byte for byte as it was, since
/// parts of the query are signed.
fn query_set(url: &str, name: &str, value: &str) -> String {
    let encoded = format!("{name}={}", pct_encode(value));
    let Some((base, query)) = url.split_once('?') else {
        return format!("{url}?{encoded}");
    };
    let mut found = false;
    let mut pairs: Vec<String> = query
        .split('&')
        .map(|pair| {
            if pair.split_once('=').map(|(k, _)| k) == Some(name) {
                found = true;
                encoded.clone()
            } else {
                pair.to_string()
            }
        })
        .collect();
    if !found {
        pairs.push(encoded);
    }
    format!("{base}?{}", pairs.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_client_whose_link_was_cut_off_goes_last() {
        assert_eq!(order(true, true), [Kind::WebMusic, Kind::Visionos, Kind::TvSamsung]);
        served("https://a/one", "cut-off-song", Kind::Visionos);
        link_refused("cut-off-song");
        assert_eq!(order(true, false), [Kind::TvSamsung, Kind::WebMusic, Kind::Visionos]);
        assert_eq!(order(false, false), [Kind::TvSamsung, Kind::Visionos]);
        // Another refused after it: the first is asked before that one.
        served("https://a/two", "cut-off-song", Kind::WebMusic);
        link_refused("cut-off-song");
        assert_eq!(order(true, false), [Kind::TvSamsung, Kind::Visionos, Kind::WebMusic]);
        assert_eq!(order(true, true), [Kind::TvSamsung, Kind::Visionos, Kind::WebMusic]);
        // The first link refused again, by a second download that had it:
        // its own client is to blame, not the one given out since.
        url_refused("cut-off-song", "https://a/one");
        assert_eq!(order(true, false), [Kind::TvSamsung, Kind::WebMusic, Kind::Visionos]);
        REFUSED.lock().unwrap().clear();
        assert_eq!(order(false, true), [Kind::Visionos, Kind::TvSamsung]);
    }

    #[test]
    fn a_download_carries_on_only_in_the_same_file() {
        let format = |itag: u64, length: &str| {
            json!({ "itag": itag, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": itag, "contentLength": length,
                "url": format!("https://x/videoplayback?itag={itag}&clen={length}") })
        };
        let response = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [format(141, "8800"), format(140, "4400")] } });
        let stale = "https://y/videoplayback?expire=1&itag=140&clen=4400&c=VISIONOS";
        let want = Want::file_of(stale).unwrap();
        assert_eq!(want, Want::File { itag: 140, length: 4400 });
        assert!(pick(&response, want).unwrap().url.contains("itag=140"));
        // The same format of another upload is another file.
        assert!(matches!(pick(&response, Want::File { itag: 140, length: 4401 }), Err(Miss::Unsupported(_))));
        assert_eq!(Want::file_of("https://y/videoplayback?itag=140"), None);
    }

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/innertube/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn never(_: &[String], _: &[String]) -> Result<Solved, String> {
        Err("the solver should not have been asked".into())
    }

    #[test]
    fn plain_url_takes_itag_140() {
        let (url, seconds) = build(&fixture("plain_url.json"), Want::Audio, &mut never).unwrap();
        assert!(url.contains("itag=140"), "{url}");
        assert!((seconds - 213.089).abs() < 0.01, "{seconds}");
    }

    #[test]
    fn video_takes_the_tallest_h264_within_the_height() {
        let format = |itag: u32, mime: &str, height: u32| {
            serde_json::json!({
                "itag": itag,
                "mimeType": mime,
                "height": height,
                "bitrate": height * 1000,
                "url": format!("https://example.invalid/?itag={itag}"),
            })
        };
        let response = serde_json::json!({
            "playabilityStatus": {"status": "OK"},
            "streamingData": {"adaptiveFormats": [
                format(140, "audio/mp4; codecs=\"mp4a.40.2\"", 0),
                format(137, "video/mp4; codecs=\"avc1.640028\"", 1080),
                format(136, "video/mp4; codecs=\"avc1.4d401f\"", 720),
                format(135, "video/mp4; codecs=\"avc1.4d401e\"", 480),
                format(247, "video/webm; codecs=\"vp9\"", 720),
            ]},
        });
        let pick = |max_height| pick(&response, Want::Video { max_height }).unwrap().url;
        assert!(pick(720).contains("itag=136"));
        assert!(pick(600).contains("itag=135"));
        // Nothing short enough: the shortest there is.
        assert!(pick(240).contains("itag=135"));
        assert!(super::pick(&response, Want::Audio).unwrap().url.contains("itag=140"));
    }

    #[test]
    fn cipher_is_solved_into_the_link() {
        let mut asked = 0;
        let (url, _) = build(&fixture("signature_cipher.json"), Want::Audio, &mut |sig, n| {
            asked += 1;
            assert_eq!(sig, ["SCRAMBLED_SIG=="]);
            assert_eq!(n, ["NVALUE_SCRAMBLED"]);
            Ok(Solved {
                sig: HashMap::from([("SCRAMBLED_SIG==".to_string(), "REAL/SIG".to_string())]),
                n: HashMap::from([("NVALUE_SCRAMBLED".to_string(), "fast_n".to_string())]),
            })
        })
        .unwrap();
        assert_eq!(asked, 1);
        assert!(url.contains("itag=140"));
        assert!(url.contains("&sig=REAL%2FSIG"), "{url}");
        assert!(url.contains("&n=fast_n"), "{url}");
        assert!(!url.contains("NVALUE_SCRAMBLED"));
        // Everything else is as it came.
        assert!(url.contains("&sparams=expire%2Cei%2Cip"), "{url}");
    }

    #[test]
    fn unsolved_n_is_a_failure() {
        let result = build(&fixture("signature_cipher.json"), Want::Audio, &mut |_, _| {
            Ok(Solved {
                sig: HashMap::from([("SCRAMBLED_SIG==".to_string(), "x".to_string())]),
                n: HashMap::new(),
            })
        });
        assert!(matches!(result, Err(Miss::Failed(_))), "{result:?}");
        let result = build(&fixture("signature_cipher.json"), Want::Audio, &mut |_, _| Err("no player".into()));
        assert!(matches!(result, Err(Miss::Failed(_))), "{result:?}");
    }

    #[test]
    fn login_required_is_unsupported() {
        let result = build(&fixture("login_required.json"), Want::Audio, &mut never);
        match result {
            Err(Miss::Unsupported(why)) => assert!(why.contains("LOGIN_REQUIRED"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_refusal_is_told_in_plain_words() {
        let words = |status: &str, reason: &str| {
            let response = json!({ "playabilityStatus": { "status": status, "reason": reason } });
            pick(&response, Want::Audio).err().unwrap().in_words()
        };
        assert!(words("LOGIN_REQUIRED", "Sign in to confirm you\u{2019}re not a bot").contains("signed in"));
        assert!(words("LOGIN_REQUIRED", "Sign in to confirm your age").contains("age limit"));
        assert!(words("UNPLAYABLE", "Video unavailable").contains("isn't available"));
        assert!(only_this_song(words("UNPLAYABLE", "Video unavailable")));
        assert!(only_this_song(words("LOGIN_REQUIRED", "Sign in to confirm your age")));
        assert!(!only_this_song(words("LOGIN_REQUIRED", "Sign in to confirm you\u{2019}re not a bot")));
        assert!(!only_this_song(Miss::Network(String::new()).in_words()));
    }

    #[test]
    fn a_doubted_song_is_asked_for_again_only_signed_out() {
        let doubted = || Miss::Unsupported("visionos: LOGIN_REQUIRED: Sign in to confirm you’re not a bot".into());
        let asked = std::cell::Cell::new(0);
        let run = |first: Result<(), Miss>, signed_in, plays_at| {
            asked.set(0);
            again_while_doubted(first, signed_in, |_| {}, || {
                asked.set(asked.get() + 1);
                if asked.get() == plays_at { Ok(()) } else { Err(doubted()) }
            })
        };
        assert!(run(Err(doubted()), false, 2).is_ok());
        assert_eq!(asked.get(), 2);
        // Never for good, and it still says it wants a sign in.
        let gave_up = run(Err(doubted()), false, 99).unwrap_err();
        assert_eq!(asked.get(), DOUBTED_WAITS.len());
        assert!(gave_up.in_words().contains("sign in"));
        assert!(run(Err(doubted()), true, 1).is_err());
        assert!(run(Err(Miss::Unsupported("UNPLAYABLE".into())), false, 1).is_err());
        assert_eq!(asked.get(), 0);
    }

    #[test]
    fn sabr_only_is_unsupported() {
        let result = build(&fixture("sabr_only.json"), Want::Audio, &mut never);
        match result {
            Err(Miss::Unsupported(why)) => assert!(why.contains("SABR"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn query_edits_keep_the_rest() {
        assert_eq!(query_set("https://h/p?a=1&n=old&b=2", "n", "new"), "https://h/p?a=1&n=new&b=2");
        assert_eq!(query_set("https://h/p?a=1", "sig", "a/b"), "https://h/p?a=1&sig=a%2Fb");
        assert_eq!(query_get("https://h/p?a=1&n=x%20y", "n").as_deref(), Some("x y"));
        assert_eq!(pct_decode("a%2Fb%"), "a/b%");
    }

    /// Needs the network: `cargo test resolves_a_song -- --ignored --nocapture`.
    /// The visionOS client needs no challenge, so this passes without
    /// `challenge.rs`; the web clients behind it do need it.
    #[test]
    #[ignore]
    fn resolves_a_song() {
        let http = crate::innertube::agent(std::time::Duration::from_secs(20));
        // First, with no visitor id yet: a song YouTube answered with
        // "confirm you're not a bot" when asked signed out without one.
        let stream = resolve(&http, None, "olf4IO9Dx4E").unwrap();
        assert!(stream.duration > 180.0 && stream.duration < 200.0);
        let stream = resolve(&http, None, "dQw4w9WgXcQ").unwrap();
        eprintln!("{} {:?}", stream.url, stream.headers);
        assert!(stream.url.starts_with("https://"));
        assert!(stream.duration > 200.0 && stream.duration < 230.0);
        assert!(!stream.headers.is_empty());
    }
}
