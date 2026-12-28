//! Song analyses shared by the whole community (docs/community-analysis.md):
//! one per song on the server for every user, so a song is only ever worked
//! out once. A build with the neural network for bar starts (the
//! computer's) uploads each analysis it makes, and the ones it made before.
//! Every build asks the server before working a song out: the phone takes
//! the computer's analysis instead of its own rougher one, and a computer
//! skips the work when someone has already done it. The first analysis of a
//! song is kept; only one from a newer analyzer replaces it.

use crate::analysis::Analysis;
use crate::{account, library, store};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

/// The time kept for an analysis the server gave, before any made here: it
/// is never sent back.
const FROM_SERVER: i64 = 0;
/// The version a shared analysis has to be to be worth taking: one made
/// with the neural network.
const SHARED_VERSION: u32 = 4;

/// The version a shared analysis has to be for this build to use it in
/// place of working the song out: its own analyzer's on a computer (an
/// older one is replaced by working it out again, then sharing that), any
/// shared one on the phone.
const GOOD_ENOUGH: u32 = if cfg!(feature = "beat-model") { crate::analysis::ANALYZER_VERSION } else { SHARED_VERSION };

fn round(x: f32) -> f64 {
    ((x as f64) * 10_000.0).round() / 10_000.0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn to_json(a: &Analysis) -> Value {
    json!({
        "length": round(a.length),
        "bpm": round(a.bpm),
        "bpm_confidence": round(a.bpm_confidence),
        "grid_start": round(a.grid_start),
        "beats": a.beats.iter().map(|&b| round(b)).collect::<Vec<_>>(),
        "downbeats": a.downbeats.iter().map(|&b| round(b)).collect::<Vec<_>>(),
        "key": a.key,
        "key_confidence": round(a.key_confidence),
        "waveform": hex(&a.waveform),
    })
}

fn from_json(v: &Value) -> Option<Analysis> {
    let float = |key: &str| v[key].as_f64().map(|x| x as f32);
    let floats = |key: &str| -> Option<Vec<f32>> {
        v[key].as_array()?.iter().map(|x| x.as_f64().map(|x| x as f32)).collect()
    };
    let analysis = Analysis {
        length: float("length")?,
        bpm: float("bpm")?,
        bpm_confidence: float("bpm_confidence")?,
        grid_start: float("grid_start")?,
        beats: floats("beats")?,
        downbeats: floats("downbeats").unwrap_or_default(),
        key: v["key"].as_u64().filter(|&k| k < 24).map(|k| k as u8),
        key_confidence: float("key_confidence").unwrap_or(0.0),
        waveform: v["waveform"].as_str().and_then(unhex).unwrap_or_default(),
    };
    (analysis.length > 0.0 && analysis.bpm.is_finite()).then_some(analysis)
}

// ------------------------------------------------------------ song names

/// A song's title and artist by its id, from the app's signed-in YouTube
/// Music, which names songs YouTube's public lookup can't (the server's
/// dashboard lists the community's songs by name).
type Namer = Box<dyn Fn(&str) -> Option<(String, String)> + Send + Sync>;
static NAMER: std::sync::OnceLock<Namer> = std::sync::OnceLock::new();

/// Gives the shared analyses a way to name songs; set once by each app.
pub fn name_songs_with(namer: impl Fn(&str) -> Option<(String, String)> + Send + Sync + 'static) {
    let _ = NAMER.set(Box::new(namer));
}

/// A song's title and artist from YouTube Music: what each app's namer does.
pub fn look_up_name(client: &crate::innertube::Client, video_id: &str) -> Option<(String, String)> {
    let song = client.song(video_id)?;
    let artist = if song.artists.is_empty() {
        song.subtitle
    } else {
        song.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")
    };
    Some((song.title, artist))
}

/// A song's title and artist, by the app's namer (YouTube Music). Waits.
pub fn name_of(video_id: &str) -> Option<(String, String)> {
    song_name(video_id)
}

fn song_name(video_id: &str) -> Option<(String, String)> {
    NAMER.get().and_then(|name| name(video_id))
}

/// Sends the names of songs the server said it has none for, on a thread
/// of its own so whoever asked for the analyses isn't kept waiting.
fn send_names(token: &str, ids: Vec<String>) {
    if ids.is_empty() || NAMER.get().is_none() {
        return;
    }
    let token = token.to_string();
    let _ = std::thread::Builder::new().name("song names".into()).spawn(move || {
        let names: Vec<Value> = ids
            .iter()
            .filter_map(|id| song_name(id).map(|(title, artist)| json!({ "video_id": id, "title": title, "artist": artist })))
            .collect();
        if !names.is_empty() {
            let _ = account::call("POST", "/v1/analysis-names", Some(&token), Some(json!({ "names": names })));
        }
    });
}

// ------------------------------------------------------------ uploading

/// Shares an analysis just made, on its own thread. Only a build with the
/// neural network shares, and only while signed in.
pub(crate) fn upload(video_id: &str, a: &Analysis) {
    if !cfg!(feature = "beat-model") || account::token().is_none() {
        return;
    }
    let (video_id, body) = (video_id.to_string(), to_json(a));
    let _ = std::thread::Builder::new().name("analysis share".into()).spawn(move || {
        if let Err(e) = send(&video_id, body) {
            eprintln!("sharing the analysis of {video_id}: {e}");
        }
    });
}

fn send(video_id: &str, data: Value) -> Result<(), String> {
    send_coded(video_id, data).map_err(|(_, message)| message)
}

/// `send`, keeping the server's status code on a failure (0: not reached).
fn send_coded(video_id: &str, data: Value) -> Result<(), (u16, String)> {
    let token = account::token().ok_or((401, "Not signed in".to_string()))?;
    let mut body = json!({ "version": crate::analysis::ANALYZER_VERSION, "data": data.to_string() });
    if let Some((title, artist)) = song_name(video_id) {
        body["title"] = json!(title);
        body["artist"] = json!(artist);
    }
    account::call_coded("PUT", &format!("/v1/analysis/{video_id}"), Some(&token), Some(body)).map(|_| ())
}

/// Where the backlog has got to. A new name from the old one's, so every
/// computer walks its whole library once more: the old walk stopped for good
/// at the first song too large for the server, and what it sent before
/// community sharing went to a per-account store that was never carried over.
const BACKLOG_MARK: &str = "community-shared-upto";

/// Shares the analyses made before sharing began, or while signed out or
/// offline, a song at a time on a thread of its own. Picks up where it
/// stopped. Safe to call more than once.
pub fn share_backlog() {
    static RUNNING: Mutex<bool> = Mutex::new(false);
    if !cfg!(feature = "beat-model") || account::token().is_none() {
        return;
    }
    {
        let mut running = RUNNING.lock().unwrap();
        if *running {
            return;
        }
        *running = true;
    }
    let _ = std::thread::Builder::new().name("analysis backlog".into()).spawn(|| {
        // Where it got to: analyzed_at and video id of the last one shared.
        let mut mark: (i64, String) = store::load(BACKLOG_MARK)
            .and_then(|text| {
                let (at, id) = text.split_once(' ')?;
                Some((at.parse().ok()?, id.to_string()))
            })
            .unwrap_or((FROM_SERVER + 1, String::new()));
        'outer: loop {
            let batch = library::analyses_after(SHARED_VERSION, (mark.0, &mark.1), 50);
            if batch.is_empty() {
                break;
            }
            for (video_id, at) in batch {
                if let Some(a) = library::analysis(&video_id) {
                    if library::analysis_version(&video_id).unwrap_or(0) >= SHARED_VERSION {
                        let data = to_json(&a);
                        let mut waits = 0;
                        loop {
                            match send_coded(&video_id, data.clone()) {
                                Ok(()) => break,
                                // Too many saves this minute: wait one out and
                                // try the same song again.
                                Err((429, e)) if e.contains("minute") && waits < 5 => {
                                    waits += 1;
                                    std::thread::sleep(std::time::Duration::from_secs(61));
                                }
                                // Offline, signed out, the day's limit or the
                                // server down: tried again next start.
                                Err((code, e)) if code == 0 || code == 401 || code == 429 || code >= 500 => {
                                    eprintln!("sharing old analyses: {e}");
                                    break 'outer;
                                }
                                // The server won't take this one (too large,
                                // say): past it, rather than stuck on it.
                                Err((_, e)) => {
                                    eprintln!("sharing the analysis of {video_id}: {e}");
                                    break;
                                }
                            }
                        }
                    }
                }
                mark = (at, video_id);
                store::save_soon(BACKLOG_MARK, &format!("{} {}", mark.0, mark.1));
                // Gently, and under the account's 120 saves a minute, which
                // the app's other saves share.
                std::thread::sleep(std::time::Duration::from_millis(700));
            }
        }
        *RUNNING.lock().unwrap() = false;
    });
}

// ------------------------------------------------------------ fetching

/// Songs already asked of the account this run, found or not.
static ASKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Until when the account isn't asked, after a request failed.
static BACK_OFF: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// Songs waiting to be asked about in the background.
static WANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Songs being asked about right now.
static ASKING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether a song is waiting to be asked of the community, or being asked,
/// so the app can say it's coming from the server.
pub fn is_asking(video_id: &str) -> bool {
    ASKING.lock().unwrap().iter().any(|id| id == video_id) || WANTED.lock().unwrap().iter().any(|id| id == video_id)
}

/// Whether to ask the community for a song's analysis: signed in, not
/// asked yet, and nothing good enough here.
fn worth_asking(video_id: &str) -> bool {
    if account::token().is_none() {
        return false;
    }
    if library::analysis_version(video_id).unwrap_or(0) >= GOOD_ENOUGH {
        return false;
    }
    if BACK_OFF.lock().unwrap().is_some_and(|until| std::time::Instant::now() < until) {
        return false;
    }
    !ASKED.lock().unwrap().get_or_insert_with(HashSet::new).contains(video_id)
}

/// Asks the community for these songs' analyses and keeps those better
/// than what's here. Waits for the answer. The ids found good enough to
/// use in place of working them out.
fn fetch(ids: &[String]) -> Vec<String> {
    let Some(token) = account::token() else { return Vec::new() };
    ASKING.lock().unwrap().extend(ids.iter().cloned());
    if let Some(first) = ids.first() {
        crate::analysis::changed(first);
    }
    let found = ask(ids, &token);
    ASKING.lock().unwrap().retain(|id| !ids.contains(id));
    if let Some(first) = ids.first() {
        crate::analysis::changed(first);
    }
    found
}

fn ask(ids: &[String], token: &str) -> Vec<String> {
    let mut found = Vec::new();
    for chunk in ids.chunks(50) {
        let answer = match account::call("GET", &format!("/v1/analysis?ids={}", chunk.join(",")), Some(token), None) {
            Ok(answer) => answer,
            Err(e) => {
                eprintln!("fetching shared analyses: {e}");
                // Offline, most likely: songs are worked out here for a while.
                *BACK_OFF.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
                // Not marked as asked: tried again later.
                return found;
            }
        };
        ASKED.lock().unwrap().get_or_insert_with(HashSet::new).extend(chunk.iter().cloned());
        let unnamed = answer["unnamed"].as_array().into_iter().flatten().filter_map(|id| id.as_str());
        send_names(token, unnamed.filter(|id| chunk.iter().any(|c| c == id)).map(str::to_string).collect());
        // Servers before the correction library send no mixes: nothing kept.
        if answer.get("mixes").is_some() {
            crate::mix_library::keep(chunk, &answer["mixes"]);
        }
        let Some(analyses) = answer["analyses"].as_object() else { continue };
        for (id, entry) in analyses {
            let version = entry["version"].as_u64().unwrap_or(0) as u32;
            if version < SHARED_VERSION || !chunk.contains(id) {
                continue;
            }
            let data = entry["data"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
            if let Some(analysis) = data.as_ref().and_then(from_json) {
                library::save_analysis_as(id, &analysis, version, FROM_SERVER);
                if version >= GOOD_ENOUGH {
                    found.push(id.clone());
                }
            }
        }
    }
    found
}

/// Never asks the community for this song again this run: what it sent was
/// of other audio than plays here, and would only come back.
pub fn distrust(video_id: &str) {
    ASKED.lock().unwrap().get_or_insert_with(HashSet::new).insert(video_id.to_string());
}

/// Asks the community for one song's analysis before working it out here,
/// waiting for the answer. Whether it came.
pub(crate) fn fetch_now(video_id: &str) -> bool {
    worth_asking(video_id) && !fetch(&[video_id.to_string()]).is_empty()
}

/// Asks the community for the analyses of many songs at once, those not
/// here yet, and waits: Tonearm Mixes' candidates. Signed out, asks nothing.
pub fn fetch_many(video_ids: &[String]) {
    let ids: Vec<String> = video_ids.iter().filter(|id| worth_asking(id)).cloned().collect();
    if !ids.is_empty() {
        fetch(&ids);
    }
}

/// Asks the community for a song's analysis in the background: songs
/// coming up, asked about together ahead of their turn, and songs with only
/// a rougher one here. Each found is announced as done.
pub(crate) fn want(video_id: &str) {
    // Whatever its analysis, a song coming up may have a library mix.
    crate::mix_library::want(video_id);
    if !worth_asking(video_id) {
        return;
    }
    let start = {
        let mut wanted = WANTED.lock().unwrap();
        if wanted.iter().any(|id| id == video_id) {
            return;
        }
        wanted.push(video_id.to_string());
        wanted.len() == 1
    };
    if !start {
        return;
    }
    let _ = std::thread::Builder::new().name("analysis fetch".into()).spawn(|| loop {
        // A moment, so songs asked for together go in one request.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let ids: Vec<String> = WANTED.lock().unwrap().clone();
        let found = fetch(&ids);
        WANTED.lock().unwrap().retain(|id| !ids.contains(id));
        for id in found {
            crate::analysis::announce(&id);
        }
        if WANTED.lock().unwrap().is_empty() {
            break;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_analysis_survives_the_trip() {
        let a = Analysis {
            length: 201.5,
            bpm: 174.0,
            bpm_confidence: 0.91,
            grid_start: 0.3125,
            beats: vec![0.3125, 0.6573, 1.0021],
            downbeats: vec![0.3125],
            key: Some(21),
            key_confidence: 0.62,
            waveform: vec![0, 17, 255, 128],
        };
        let back = from_json(&serde_json::from_str(&to_json(&a).to_string()).unwrap()).unwrap();
        assert_eq!(back.waveform, a.waveform);
        assert_eq!(back.key, a.key);
        assert_eq!(back.beats.len(), 3);
        assert!((back.beats[1] - a.beats[1]).abs() < 1e-3);
        assert!((back.bpm - a.bpm).abs() < 1e-3);
    }
}
