//! Reporting a mix that sounded off (docs/mix-reports.md), and counting the
//! mixes played so the server can show reports per 100 mixes per release.
//!
//! Both apps call `started` when a mix starts sounding. The last mix heard
//! stays reportable until the next one starts, so "Report last mix" never
//! means the one coming up. Only mixes Tonearm made: a mix the listener
//! dragged and saved is theirs, and clears it.

use crate::mix::Transition;
use crate::transition::Settings;
use crate::{account, library, store};
use serde_json::{json, Value};
use std::sync::Mutex;

/// A song of the pair, as the apps show it.
#[derive(Clone, Debug, Default)]
pub struct Side {
    pub video_id: String,
    pub title: String,
    pub artist: String,
}

impl Side {
    /// The song to play, from what the report knows of it.
    pub fn item(&self) -> Option<crate::innertube::model::Item> {
        crate::party::song_from(&json!({
            "video_id": self.video_id,
            "title": self.title,
            "subtitle": self.artist,
            "artists": [self.artist],
            "art": format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.video_id),
        }))
    }
}

/// The last mix heard, that can be reported.
#[derive(Clone, Debug)]
pub struct LastMix {
    pub from: Side,
    pub to: Side,
    /// What it was planned from; None for a plain crossfade.
    pub settings: Option<Settings>,
    pub plan: Transition,
    /// Seconds since the Unix epoch it started.
    pub at: i64,
}

/// The reasons offered, keys as the server knows them, in order.
pub const REASONS: [(&str, &str); 9] = [
    ("early", "Came in too early"),
    ("late", "Came in too late"),
    ("beats", "Beats didn't line up"),
    ("long", "Too long"),
    ("short", "Too short"),
    ("vocals", "Vocals clashed"),
    ("bass", "Bass sounded doubled or muddy"),
    ("volume", "Volume jumped"),
    ("other", "Other"),
];
pub const NOTE_MAX: usize = 200;

static LAST: Mutex<Option<LastMix>> = Mutex::new(None);
const COUNT_KEY: &str = "mix-count";
// Sent every this many mixes, and on the first mix of a new day.
const SEND_EVERY: u32 = 10;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A mix between `from` and `to` started sounding, planned from `settings`
/// (None for a crossfade).
pub fn started(from: Side, to: Side, settings: Option<Settings>, plan: &Transition) {
    count_one();
    // Played as the listener saved it: theirs, not Tonearm's.
    let saved = settings.as_ref().is_some_and(|s| {
        library::transition(&from.video_id, &to.video_id).is_some_and(|kept| kept.to_json() == s.to_json())
    });
    let mut last = LAST.lock().unwrap();
    *last = (!saved && !from.video_id.is_empty() && !to.video_id.is_empty() && from.video_id != to.video_id)
        .then(|| LastMix { from, to, settings, plan: plan.clone(), at: now() });
}

/// The last mix heard, when it can be reported.
pub fn last() -> Option<LastMix> {
    LAST.lock().unwrap().clone()
}

/// "Mixed in 3 min ago", for the sheet.
pub fn when(m: &LastMix) -> String {
    let secs = (now() - m.at).max(0);
    match secs {
        0..=59 => "Mixed in just now".into(),
        60..=3599 => format!("Mixed in {} min ago", secs / 60),
        _ => format!("Mixed in {} h ago", secs / 3600),
    }
}

/// What Tonearm chose, as the server keeps it with the report.
fn choice(m: &LastMix) -> Value {
    let mut out = json!({
        "out_at": m.plan.out_at,
        "in_from": m.plan.in_from,
        "length": m.plan.length,
        "from_title": m.from.title,
        "from_artist": m.from.artist,
        "to_title": m.to.title,
        "to_artist": m.to.artist,
        "from_analysis": library::analysis_version(&m.from.video_id),
        "to_analysis": library::analysis_version(&m.to.video_id),
    });
    match &m.settings {
        Some(s) => {
            out["style"] = s.label().into();
            out["timing"] = s.timing.into();
            out["beatmatch"] = s.beatmatch.into();
            out["settings"] = serde_json::from_str(&s.to_json()).unwrap_or(Value::Null);
        }
        None => out["style"] = "Crossfade".into(),
    }
    out
}

/// Sends a report of the last mix: `reasons` from REASONS' keys, `note`
/// the Other line. Needs an account.
pub fn send(reasons: &[String], note: &str) -> Result<(), String> {
    let m = last().ok_or("There's no mix to report")?;
    let token = account::token().ok_or("Sign in to your Tonearm account to report a mix")?;
    let note: String = note.trim().chars().take(NOTE_MAX).collect();
    let body = json!({
        "from": m.from.video_id,
        "to": m.to.video_id,
        "reasons": reasons.iter().filter(|r| REASONS.iter().any(|(k, _)| k == r)).collect::<Vec<_>>(),
        "note": note,
        "choice": choice(&m),
    });
    account::call("POST", "/v1/mix-reports", Some(&token), Some(body)).map(|_| ())
}

fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// Adds one to today's count, kept on disk so a restart doesn't lose it,
/// and sends it now and then. The server keeps the highest it was sent.
fn count_one() {
    let day = today();
    let (kept_day, mut n) = store::load(COUNT_KEY)
        .and_then(|s| s.split_once(' ').and_then(|(d, n)| Some((d.to_string(), n.parse::<u32>().ok()?))))
        .unwrap_or_default();
    if kept_day != day {
        // The day before goes once more in full, then today starts.
        if !kept_day.is_empty() && n > 0 {
            send_count(kept_day, n);
        }
        n = 0;
    }
    n += 1;
    let _ = store::save(COUNT_KEY, &format!("{day} {n}"));
    if n == 1 || n % SEND_EVERY == 0 {
        send_count(day, n);
    }
}

fn send_count(day: String, mixes: u32) {
    let Some(token) = account::token() else { return };
    let _ = std::thread::Builder::new().name("mix-count".into()).spawn(move || {
        let _ = account::call("POST", "/v1/mix-counts", Some(&token), Some(json!({ "day": day, "mixes": mixes })));
    });
}

/// Whether this account is a developer, who sees the Mixes to fix list.
/// Asked of the server; false when it can't be reached.
pub fn is_developer() -> bool {
    let Some(token) = account::token() else { return false };
    account::call("GET", "/v1/me", Some(&token), None).ok().and_then(|v| v["developer"].as_bool()).unwrap_or(false)
}

/// A reported pair on the Mixes to fix list (developers only), all its
/// open reports together.
#[derive(Clone, Debug)]
pub struct Reported {
    pub from: Side,
    pub to: Side,
    pub reports: usize,
    /// Reason labels with how many reports gave each, most first.
    pub reasons: Vec<(String, usize)>,
    /// The notes written, newest first.
    pub notes: Vec<String>,
}

/// The list as last fetched, so a save in the editor can tell a reported
/// pair, and a link can open one, without asking again.
static REPORTED: Mutex<Vec<Reported>> = Mutex::new(Vec::new());

/// The open reports, most reported first. Developers only: anyone else is
/// refused by the server. Blocks on the network.
pub fn reported() -> Result<Vec<Reported>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("GET", "/v1/mix-reports", Some(&token), None)?;
    let label = |key: &str| REASONS.iter().find(|(k, _)| *k == key).map_or(key, |(_, l)| *l).to_string();
    let side = |p: &Value, which: &str| Side {
        video_id: p[which].as_str().unwrap_or_default().to_string(),
        title: p[format!("{which}_title")].as_str().unwrap_or_default().to_string(),
        artist: p[format!("{which}_artist")].as_str().unwrap_or_default().to_string(),
    };
    let pairs: Vec<Reported> = answer["pairs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let reports = p["reports"].as_array().cloned().unwrap_or_default();
            let mut reasons: Vec<(String, usize)> = p["reasons"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, n)| (label(k), n.as_u64().unwrap_or(0) as usize))
                .collect();
            reasons.sort_by(|a, b| b.1.cmp(&a.1));
            Reported {
                from: side(p, "from"),
                to: side(p, "to"),
                reports: reports.len(),
                reasons,
                notes: reports.iter().filter_map(|r| r["note"].as_str().filter(|n| !n.is_empty()).map(str::to_string)).collect(),
            }
        })
        .collect();
    *REPORTED.lock().unwrap() = pairs.clone();
    Ok(pairs)
}

/// A pair on the list as last fetched.
pub fn find(from: &str, to: &str) -> Option<Reported> {
    REPORTED.lock().unwrap().iter().find(|r| r.from.video_id == from && r.to.video_id == to).cloned()
}

/// A developer's fix of a reported mix, from any device: what Auto is tuned
/// from (the fix-mix skill's probe).
pub struct Correction {
    pub from: String,
    pub to: String,
    /// The mix saved by ear; None when only the beats were wrong.
    pub settings: Option<Settings>,
    pub beats_wrong: bool,
    /// The reasons of the reports it settled, labelled, and their notes,
    /// while the server still keeps them.
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

/// Every correction kept on the server, newest first. Developers only;
/// blocks on the network.
pub fn corrections() -> Result<Vec<Correction>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("GET", "/v1/mix-reports/corrections", Some(&token), None)?;
    let label = |key: &str| REASONS.iter().find(|(k, _)| *k == key).map_or(key, |(_, l)| *l).to_string();
    let strings = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect() };
    Ok(answer["corrections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| Correction {
            from: c["from"].as_str().unwrap_or_default().to_string(),
            to: c["to"].as_str().unwrap_or_default().to_string(),
            settings: c.get("settings").filter(|s| s.is_object()).and_then(|s| Settings::from_json(&s.to_string())),
            beats_wrong: c["beats_wrong"].as_bool().unwrap_or(false),
            reasons: strings(&c["reasons"]).iter().map(|k| label(k)).collect(),
            notes: strings(&c["notes"]),
        })
        .collect())
}

/// Marks a pair's open reports handled: fixed with the mix the developer
/// saved (`settings`, None for Auto as it is now), or dismissed. `beats_wrong`
/// says the songs' beats were tracked wrong, which no drag fixes. Blocks on
/// the network.
pub fn settle(from: &str, to: &str, fixed: bool, settings: Option<&Settings>, beats_wrong: bool) -> Result<(), String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let mut body = json!({ "from": from, "to": to, "status": if fixed { "resolved" } else { "dismissed" }, "beats_wrong": beats_wrong });
    if let Some(s) = settings.filter(|_| fixed) {
        body["settings"] = serde_json::from_str(&s.to_json()).unwrap_or(Value::Null);
    }
    account::call("POST", "/v1/mix-reports/settle", Some(&token), Some(body))?;
    REPORTED.lock().unwrap().retain(|r| !(r.from.video_id == from && r.to.video_id == to));
    Ok(())
}
