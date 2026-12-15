//! Lessons for Auto (docs/automix-plan.md, step 3), from developer accounts
//! only: every fix saved by hand, and a one-tap rating after each mix Auto
//! planned by itself. Each is sent with what Auto offered for the pair
//! (`transition::offer`), so a batch can see what it chose between.
//!
//! A fixed third of pairs is held back (`held_back`): never trained or tuned
//! on, only scored. Chosen by the pair alone, so it never changes and every
//! device agrees without syncing anything.

use crate::mix::Transition;
use crate::mix_report::Side;
use crate::transition::Settings;
use crate::{account, library};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Whether this account is a developer's, as last asked of the server.
static DEVELOPER: AtomicBool = AtomicBool::new(false);
/// The mix waiting for a rating, once it has finished.
static ASKING: Mutex<Option<Asking>> = Mutex::new(None);
/// How long the rating strip stays after a mix ends.
const SHOWN: Duration = Duration::from_secs(20);

/// The ratings offered, keys as the server knows them, in order.
pub const RATINGS: [(&str, &str); 4] = [("good", "Good"), ("early", "Early"), ("late", "Late"), ("beats", "Beats off")];

struct Asking {
    from: Side,
    to: Side,
    /// When the mix ends, and the strip shows.
    from_time: Instant,
    /// What played, as a report keeps it.
    played: Value,
}

pub(crate) fn note_developer(developer: bool) {
    DEVELOPER.store(developer, Ordering::SeqCst);
}

pub fn is_developer() -> bool {
    DEVELOPER.load(Ordering::SeqCst)
}

/// Whether the pair is in the held-back third. FNV-1a of "from/to", so it
/// stays the same across runs, devices and versions.
pub fn held_back(from: &str, to: &str) -> bool {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in from.bytes().chain([b'/']).chain(to.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h % 3 == 0
}

fn mix_seconds() -> f64 {
    crate::next_song::mix_length(crate::settings::crossfade())
}

fn send(kind: &str, from: &str, to: &str, extra: Value) {
    if !is_developer() {
        return;
    }
    let Some(token) = account::token() else { return };
    let (kind, from, to) = (kind.to_string(), from.to_string(), to.to_string());
    let _ = std::thread::Builder::new().name("mix-lesson".into()).spawn(move || {
        let mut body = json!({
            "kind": kind,
            "from": from,
            "to": to,
            "held_back": held_back(&from, &to),
            "auto": crate::transition::offer(&from, &to, mix_seconds()),
        });
        if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
            body.extend(extra.clone());
        }
        let _ = account::call("POST", "/v1/mix-lessons", Some(&token), Some(body));
    });
}

/// A mix saved by hand in the editor (`settings`, at exact times).
pub(crate) fn fixed(from: &str, to: &str, settings: &Settings) {
    if settings.assistant {
        return;
    }
    let picked = serde_json::from_str::<Value>(&settings.to_json()).unwrap_or(Value::Null);
    send("fix", from, to, json!({ "picked": picked }));
}

/// A mix started: asks for a rating once it ends, when Auto planned it by
/// itself (not saved here, nor from the correction library).
pub(crate) fn started(from: &Side, to: &Side, settings: Option<&Settings>, plan: &Transition, played: &Value) {
    let mut asking = ASKING.lock().unwrap();
    *asking = None;
    let Some(s) = settings.filter(|_| is_developer()) else { return };
    let same = |kept: Option<Settings>| kept.is_some_and(|k| k.to_json() == s.to_json());
    if s.fixed.is_some()
        || same(library::transition(&from.video_id, &to.video_id))
        || same(library::library_mix(&from.video_id, &to.video_id))
    {
        return;
    }
    *asking = Some(Asking {
        from: from.clone(),
        to: to.clone(),
        from_time: Instant::now() + Duration::from_secs_f64(plan.length.max(0.0)),
        played: played.clone(),
    });
}

/// The pair to ask about now, as (old song, new song) titles: from the end
/// of the mix for `SHOWN`, while `playing` (a video id) is still the song
/// it went into. A song picked by hand drops the question.
pub fn asking(playing: &str) -> Option<(String, String)> {
    let mut asking = ASKING.lock().unwrap();
    let now = Instant::now();
    match asking.as_ref() {
        Some(a) if now > a.from_time + SHOWN || a.to.video_id != playing => {
            *asking = None;
            None
        }
        Some(a) if now >= a.from_time => Some((a.from.title.clone(), a.to.title.clone())),
        _ => None,
    }
}

/// Rates the mix asked about (`rating`, a RATINGS key), or with None closes
/// the strip unrated.
pub fn rate(rating: Option<&str>) {
    let Some(a) = ASKING.lock().unwrap().take() else { return };
    if let Some(rating) = rating.filter(|r| RATINGS.iter().any(|(k, _)| k == r)) {
        send("rating", &a.from.video_id, &a.to.video_id, json!({ "rating": rating, "played": a.played }));
    }
}

/// Every lesson kept, oldest first, for the scoreboard and improvement
/// batches. Developer accounts only; blocks on the network.
pub fn fetch_all() -> Result<Vec<Value>, String> {
    let token = account::token().ok_or("Not signed in")?;
    let (mut all, mut after) = (Vec::new(), 0i64);
    loop {
        let page = account::call("GET", &format!("/v1/mix-lessons?after={after}"), Some(&token), None)?;
        all.extend(page["lessons"].as_array().cloned().unwrap_or_default());
        match page["next"].as_i64() {
            Some(next) => after = next,
            None => return Ok(all),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_a_third_of_pairs_is_held_back_and_always_the_same() {
        let pairs: Vec<(String, String)> = (0..3000).map(|i| (format!("song{i}"), format!("song{}", i * 7 + 1))).collect();
        let held = pairs.iter().filter(|(a, b)| held_back(a, b)).count();
        assert!((900..1100).contains(&held), "{held}");
        assert_eq!(held_back("abc", "def"), held_back("abc", "def"));
        assert_ne!(
            (0..50).map(|i| held_back("x", &i.to_string())).collect::<Vec<_>>(),
            (0..50).map(|i| held_back(&i.to_string(), "x")).collect::<Vec<_>>()
        );
    }
}
