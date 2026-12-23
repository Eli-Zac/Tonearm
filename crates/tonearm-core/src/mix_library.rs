//! The correction library (docs/automix-plan.md, step 2): mixes a developer
//! fixed by hand, played for everyone who hasn't saved their own for that
//! pair (`library::played_mix`). Fetched for songs coming up, a few at a
//! time, once a run per song, and with any shared analyses fetched.

use crate::{account, library};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Mutex;

/// Songs whose library mixes were fetched this run.
static ASKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Songs waiting to be asked about.
static WANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Until when the account isn't asked, after a request failed.
static BACK_OFF: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// The pairs this developer account has in the library, as last fetched or
/// changed here; None until fetched.
static SHARED: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);

/// Whether a pair is in the library, as far as known here.
pub fn is_shared(from: &str, to: &str) -> Option<bool> {
    SHARED.lock().unwrap().as_ref().map(|s| s.contains(&(from.to_string(), to.to_string())))
}

/// Fetches which pairs are in the library (developer accounts only).
pub fn fetch_shared() -> Result<HashSet<(String, String)>, String> {
    let token = account::token().ok_or("Not signed in")?;
    let answer = account::call("GET", "/v1/mix-library", Some(&token), None)?;
    let pairs: HashSet<(String, String)> = answer["mixes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m["from"].as_str()?.to_string(), m["to"].as_str()?.to_string())))
        .collect();
    *SHARED.lock().unwrap() = Some(pairs.clone());
    Ok(pairs)
}

/// Puts the pair's saved mix in the library, as saved here (exact times
/// and all), or takes the pair out when `share` is false or none is saved.
/// Developer accounts only; waits for the server.
pub fn share(from: &str, to: &str, share: bool) -> Result<(), String> {
    let token = account::token().ok_or("Not signed in")?;
    let body = |extra: Option<Value>| {
        let mut b = serde_json::json!({ "from": from, "to": to });
        if let Some(settings) = extra {
            b["settings"] = settings;
        }
        Some(b)
    };
    let saved = library::transition(from, to).filter(|_| share).map(|s| s.to_json());
    match saved.as_deref().and_then(|json| serde_json::from_str::<Value>(json).ok()) {
        Some(settings) => {
            account::call("PUT", "/v1/mix-library", Some(&token), body(Some(settings)))?;
        }
        None => {
            account::call("DELETE", "/v1/mix-library", Some(&token), body(None))?;
        }
    }
    let pair = (from.to_string(), to.to_string());
    if let Some(set) = SHARED.lock().unwrap().as_mut() {
        if saved.is_some() {
            set.insert(pair);
        } else {
            set.remove(&pair);
        }
    }
    library::set_library_mix(from, to, saved.as_deref());
    Ok(())
}

/// Keeps the mixes an answer brought, `asked` being the songs it was for.
pub(crate) fn keep(asked: &[String], mixes: &Value) {
    let rows: Vec<(String, String, String)> = mixes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let settings = m["settings"].as_str()?;
            // Settings this version can't read (from a newer one) wait for an update.
            crate::transition::Settings::from_json(settings)?;
            Some((m["from"].as_str()?.to_string(), m["to"].as_str()?.to_string(), settings.to_string()))
        })
        .collect();
    library::keep_library_mixes(asked, &rows);
    ASKED.lock().unwrap().get_or_insert_with(HashSet::new).extend(asked.iter().cloned());
}

/// Whether a song's mixes are still to be asked for, and can be now.
fn to_ask(video_id: &str) -> bool {
    account::token().is_some()
        && !BACK_OFF.lock().unwrap().is_some_and(|until| std::time::Instant::now() < until)
        && !ASKED.lock().unwrap().get_or_insert_with(HashSet::new).contains(video_id)
}

/// Fetches the library's mixes out of `ids`, until a request fails.
fn fetch(ids: &[String], token: &str) {
    for chunk in ids.chunks(50) {
        match account::call("GET", &format!("/v1/mix-library/for?ids={}", chunk.join(",")), Some(token), None) {
            Ok(answer) => keep(chunk, &answer["mixes"]),
            Err(e) => {
                eprintln!("fetching library mixes: {e}");
                *BACK_OFF.lock().unwrap() = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
                break;
            }
        }
    }
}

/// Fetches the library's mixes out of the songs not asked about yet, and
/// waits for them.
pub(crate) fn fetch_new(ids: &[String]) {
    let new: Vec<String> = ids.iter().filter(|id| to_ask(id)).cloned().collect();
    if let Some(token) = account::token().filter(|_| !new.is_empty()) {
        fetch(&new, &token);
    }
}

/// Asks, in the background, for the library's mixes out of a song coming up.
pub(crate) fn want(video_id: &str) {
    if !to_ask(video_id) {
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
    let _ = std::thread::Builder::new().name("mix library".into()).spawn(|| loop {
        // A moment, so songs coming up together go in one request.
        std::thread::sleep(std::time::Duration::from_millis(400));
        let ids: Vec<String> = WANTED.lock().unwrap().clone();
        let Some(token) = account::token() else {
            WANTED.lock().unwrap().clear();
            break;
        };
        fetch(&ids, &token);
        WANTED.lock().unwrap().retain(|id| !ids.contains(id));
        if WANTED.lock().unwrap().is_empty() {
            break;
        }
    });
}
