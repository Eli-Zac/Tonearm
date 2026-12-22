//! A computer's lossless library played on the account's other devices at
//! home.
//!
//! The computer that holds the library (`local_library`) serves it on the
//! home network: `GET /library` lists the songs it has a file for, and
//! `GET /song/<video id>` sends the file, in byte ranges as the phone's
//! player asks. Both want the computer's key in an `X-Tonearm-Key` header.
//! The computer tells the account's other devices where it is and its key
//! through Tonearm Connect (`connect::Connect::send_library`), so the key
//! only travels over the account's own connection.
//!
//! A phone keeps the list of each library it heard of (`learn`), and plays
//! a song from one when it has the song and answers at once (`song`).
//! Anywhere else (out, or the computer off) the song streams as before.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The port the library is served on, the same each time so a firewall
/// rule made once keeps working. Another free one when it's taken.
const PORT: u16 = 47821;
/// How long a phone waits for a library to answer before streaming instead.
const ANSWER_WITHIN: Duration = Duration::from_millis(700);
/// How often a phone asks a library for its list again.
const RELIST_EVERY: Duration = Duration::from_secs(10 * 60);

// ------------------------------------------------------------ the computer

/// The port the server listens on, once started.
static SERVING: Mutex<Option<u16>> = Mutex::new(None);

/// Starts serving the library on the home network, once. The port, or
/// None when no port could be had.
pub fn serve() -> Option<u16> {
    let mut serving = SERVING.lock().unwrap();
    if let Some(port) = *serving {
        return Some(port);
    }
    let listener = TcpListener::bind(("0.0.0.0", PORT)).or_else(|_| TcpListener::bind(("0.0.0.0", 0))).ok()?;
    let port = listener.local_addr().ok()?.port();
    let key = key();
    std::thread::Builder::new()
        .name("library share".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let key = key.clone();
                let _ = std::thread::Builder::new().name("library request".into()).spawn(move || {
                    let _ = answer(stream, &key);
                });
            }
        })
        .ok()?;
    *serving = Some(port);
    Some(port)
}

/// What the other devices are told, for `Connect::send_library`: the
/// address on the home network, the key and how many songs. Null with no
/// library or no server.
pub fn advert() -> Value {
    let count = crate::local_library::status().matched;
    let (Some(port), Some(ip)) = (*SERVING.lock().unwrap(), home_ip()) else { return Value::Null };
    if count == 0 || crate::local_library::folder().is_none() {
        return Value::Null;
    }
    json!({ "url": format!("http://{ip}:{port}"), "key": key(), "count": count })
}

/// This computer's address on the home network. Traffic out to the
/// internet can leave by a VPN (ProtonVPN's 10.2.0.2, say), which a phone
/// at home can't reach, so the address towards each usual home router is
/// asked too and a home one (192.168.x.x, then 172.16-31.x.x) wins. (A UDP
/// "connect" sends nothing.)
fn home_ip() -> Option<IpAddr> {
    let towards = |target: &str| -> Option<IpAddr> {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect(target).ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    let found: Vec<IpAddr> = ["192.168.1.1:9", "192.168.0.1:9", "192.168.50.1:9", "172.16.0.1:9", "10.0.0.1:9", "192.0.2.1:9"]
        .iter()
        .filter_map(|t| towards(t))
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
        .collect();
    let rank = |ip: &IpAddr| match ip {
        IpAddr::V4(v4) if v4.octets()[0] == 192 && v4.octets()[1] == 168 => 0,
        IpAddr::V4(v4) if v4.octets()[0] == 172 && (16..32).contains(&v4.octets()[1]) => 1,
        IpAddr::V4(v4) if v4.octets()[0] == 169 && v4.octets()[1] == 254 => 9,
        _ => 2,
    };
    found.into_iter().filter(|ip| rank(ip) < 9).min_by_key(rank)
}

/// The key the library asks for: made once, kept with the app's secrets.
fn key() -> String {
    if let Some(key) = crate::store::load("library-key").filter(|k| k.len() >= 32) {
        return key;
    }
    use sha2::{Digest, Sha256};
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = Sha256::new();
    // Each RandomState is seeded from the system's randomness.
    for _ in 0..4 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(std::process::id() as u64);
        hasher.update(h.finish().to_le_bytes());
    }
    hasher.update(format!("{:?}", std::time::SystemTime::now()).as_bytes());
    let key: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let _ = crate::store::save("library-key", &key);
    key
}

/// One request: the list, or a song's bytes.
fn answer(stream: TcpStream, key: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let mut out = stream;
    if headers.get("x-tonearm-key").map(String::as_str) != Some(key) {
        return reply(&mut out, "403 Forbidden", "text/plain", b"");
    }
    let head = method == "HEAD";
    if method != "GET" && !head {
        return reply(&mut out, "405 Method Not Allowed", "text/plain", b"");
    }
    if path == "/library" {
        let songs: serde_json::Map<String, Value> = crate::local_library::songs().into_iter().map(|(id, format)| (id, Value::String(format))).collect();
        let body = json!({ "songs": songs }).to_string();
        return reply(&mut out, "200 OK", "application/json", if head { b"" } else { body.as_bytes() });
    }
    let Some(id) = path.strip_prefix("/song/").filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) else {
        return reply(&mut out, "404 Not Found", "text/plain", b"");
    };
    let Some(path) = crate::local_library::file_for(id) else {
        return reply(&mut out, "404 Not Found", "text/plain", b"");
    };
    send_file(&mut out, &path, headers.get("range").map(String::as_str), head)
}

fn reply(out: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    out.write_all(body)
}

/// A file, or the byte range asked for ("bytes=1000-1999" or "bytes=1000-").
fn send_file(out: &mut TcpStream, path: &Path, range: Option<&str>, head: bool) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len();
    let kind = match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("flac") => "audio/flac",
        Some("m4a" | "alac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("aif" | "aiff") => "audio/aiff",
        _ => "application/octet-stream",
    };
    let asked = range.and_then(|r| r.strip_prefix("bytes=")).and_then(|r| {
        let (from, to) = r.split_once('-')?;
        let from: u64 = from.trim().parse().ok()?;
        let to: u64 = to.trim().parse().unwrap_or(u64::MAX);
        Some((from, to.min(total.saturating_sub(1))))
    });
    let (status, from, to) = match asked {
        Some((from, _)) if from >= total => {
            write!(out, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            return Ok(());
        }
        Some((from, to)) => ("206 Partial Content", from, to),
        None => ("200 OK", 0, total.saturating_sub(1)),
    };
    let length = if total == 0 { 0 } else { to - from + 1 };
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\n")?;
    if asked.is_some() {
        write!(out, "Content-Range: bytes {from}-{to}/{total}\r\n")?;
    }
    write!(out, "Connection: close\r\n\r\n")?;
    if head || length == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(from))?;
    std::io::copy(&mut file.take(length), out)?;
    Ok(())
}

// --------------------------------------------------------------- the phone

/// A library on the home network, as a phone knows it.
struct Home {
    device: String,
    url: String,
    key: String,
    /// Song id to its format ("FLAC 16-bit 44.1 kHz").
    songs: HashMap<String, String>,
    listed: Option<Instant>,
    /// Asking for the list now.
    listing: bool,
}

static HOMES: Mutex<Vec<Home>> = Mutex::new(Vec::new());

/// The account's devices as Tonearm Connect lists them: libraries new or
/// moved are listed, gone ones forgotten. `me` is this device's id.
pub fn learn(devices: &[crate::connect::Device], me: &str) {
    let mut homes = HOMES.lock().unwrap();
    homes.retain(|h| devices.iter().any(|d| d.id == h.device && d.library.as_ref().is_some_and(|(url, key, _)| *url == h.url && *key == h.key)));
    for device in devices.iter().filter(|d| d.id != me) {
        let Some((url, key, _)) = &device.library else { continue };
        if !homes.iter().any(|h| h.device == device.id) {
            homes.push(Home {
                device: device.id.clone(),
                url: url.clone(),
                key: key.clone(),
                songs: HashMap::new(),
                listed: None,
                listing: false,
            });
        }
    }
    drop(homes);
    relist();
}

/// Whether one of the account's computers shares its library.
pub fn offered() -> bool {
    !HOMES.lock().unwrap().is_empty()
}

/// Asks each library that's due for its list, on threads of their own.
fn relist() {
    let mut homes = HOMES.lock().unwrap();
    for home in homes.iter_mut().filter(|h| !h.listing && h.listed.is_none_or(|at| at.elapsed() > RELIST_EVERY)) {
        home.listing = true;
        let (device, url, key) = (home.device.clone(), home.url.clone(), home.key.clone());
        std::thread::spawn(move || {
            let songs = list(&url, &key);
            let mut homes = HOMES.lock().unwrap();
            if let Some(home) = homes.iter_mut().find(|h| h.device == device && h.url == url) {
                home.listing = false;
                // Not at home: kept as it was, and asked again later.
                if let Some(songs) = songs {
                    home.songs = songs;
                    home.listed = Some(Instant::now());
                }
            }
        });
    }
}

fn list(url: &str, key: &str) -> Option<HashMap<String, String>> {
    if !answers(url) {
        return None;
    }
    let http = crate::innertube::agent(Duration::from_secs(10));
    let v: Value = http.get(&format!("{url}/library")).set("X-Tonearm-Key", key).call().ok()?.into_json().ok()?;
    Some(v["songs"].as_object()?.iter().filter_map(|(id, f)| Some((id.clone(), f.as_str()?.to_string()))).collect())
}

/// Whether a library's computer takes a connection at once: at home, and on.
fn answers(url: &str) -> bool {
    let Some(address) = url.strip_prefix("http://").and_then(|a| a.parse::<SocketAddr>().ok()) else { return false };
    TcpStream::connect_timeout(&address, ANSWER_WITHIN).is_ok()
}

/// The songs last played from a library at home, newest last: only these
/// say so under the seek bar, not one the library has that was streamed
/// (away from home, or after leaving mid song).
static CHOSEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A song from a library at home, when one has it and answers now: the
/// address to stream it from, the header with the key, and what to say
/// ("Quality: Lossless FLAC 16-bit 44.1 kHz"). Blocks for up to
/// `ANSWER_WITHIN`.
pub fn song(video_id: &str) -> Option<(String, Vec<(String, String)>, String)> {
    relist();
    let found = {
        let homes = HOMES.lock().unwrap();
        homes.iter().find_map(|h| Some((h.url.clone(), h.key.clone(), h.songs.get(video_id)?.clone())))
    }?;
    let (url, key, format) = found;
    if !answers(&url) {
        return None;
    }
    let mut chosen = CHOSEN.lock().unwrap();
    chosen.retain(|id| id != video_id);
    chosen.push(video_id.to_string());
    if chosen.len() > 16 {
        chosen.remove(0);
    }
    crate::play_status::plays_saved(video_id);
    Some((format!("{url}/song/{video_id}"), vec![("X-Tonearm-Key".into(), key)], crate::resolver::quality_label("Lossless", &format)))
}

/// The song was streamed after all: it no longer says it's from home.
pub fn streamed(video_id: &str) {
    CHOSEN.lock().unwrap().retain(|id| id != video_id);
}

/// Whether a song played from a library at home: it's one to play on
/// from where it got to, streamed, should it fail.
pub fn played_from_home(video_id: &str) -> bool {
    CHOSEN.lock().unwrap().iter().any(|id| id == video_id)
}

/// Whether an address is a library's at home.
pub fn is_home(url: &str) -> bool {
    HOMES.lock().unwrap().iter().any(|h| url.starts_with(&format!("{}/", h.url)))
}

/// What a song played from a library at home says, without asking it. No
/// network.
pub fn label(video_id: &str) -> Option<String> {
    if !played_from_home(video_id) {
        return None;
    }
    let homes = HOMES.lock().unwrap();
    homes.iter().find_map(|h| Some(crate::resolver::quality_label("Lossless", h.songs.get(video_id)?)))
}
