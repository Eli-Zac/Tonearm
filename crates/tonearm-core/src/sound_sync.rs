//! Sound sync: how much later each output (the phone's speaker, a car,
//! earbuds) is heard than the device can tell. On Android the output stream
//! measures its buffers and the delay the output reports
//! (`audio::heard_delay_ms`), on Windows the sound card's buffer is known
//! (`audio::OUTPUT_BUFFER`), but a car or speaker can hold the sound longer
//! without saying so. The user sets
//! that much more for it, and the lyrics, haptics and cover's pulse wait it
//! out on that output.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

/// The extra delay can be set from `LEAST_MS` to `MOST_MS`, in `STEP_MS`.
const LEAST_MS: i32 = -200;
const MOST_MS: i32 = 500;
const STEP_MS: i32 = 50;
/// The most outputs remembered: the longest unused go past it.
const KEEP: usize = 20;
const NAME: &str = "sound-sync";

/// An output played through, with the extra delay set for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub extra_ms: i32,
    /// When it was last played through, in Unix seconds.
    pub used: u64,
}

/// Held over each read and write, so two threads never lose each other's.
static LOCK: Mutex<()> = Mutex::new(());
/// The output in use, and its extra delay, read on every frame.
static CURRENT: Mutex<String> = Mutex::new(String::new());
static EXTRA_MS: AtomicI32 = AtomicI32::new(0);

/// The extra delays that can be set, in ms, from the earliest.
pub fn steps() -> Vec<i32> {
    (LEAST_MS..=MOST_MS).step_by(STEP_MS as usize).collect()
}

/// What each of [`steps`] reads: "−50 ms", "0 ms", "+50 ms".
pub fn labels() -> Vec<String> {
    let sign = |ms: i32| if ms > 0 { "+" } else if ms < 0 { "−" } else { "" };
    steps().into_iter().map(|ms| format!("{}{} ms", sign(ms), ms.abs())).collect()
}

/// The outputs played through, the latest first.
pub fn outputs() -> Vec<Output> {
    with(|all| all.clone())
}

/// `name` is the output playing now, at `now` in Unix seconds: its extra
/// delay is the one [`extra_ms`] gives.
pub fn use_output(name: &str, now: u64) {
    let extra = with(|all| used(all, name, now));
    *CURRENT.lock().unwrap() = name.to_string();
    EXTRA_MS.store(extra, Ordering::Relaxed);
}

/// Sets `name`'s extra delay, to the nearest step.
pub fn set_extra(name: &str, ms: i32) {
    let ms = stepped(ms);
    with(|all| {
        if let Some(output) = all.iter_mut().find(|o| o.name == name) {
            output.extra_ms = ms;
        }
    });
    if *CURRENT.lock().unwrap() == name {
        EXTRA_MS.store(ms, Ordering::Relaxed);
    }
}

/// The extra delay of the output playing now, in ms.
pub fn extra_ms() -> i32 {
    EXTRA_MS.load(Ordering::Relaxed)
}

/// Runs `change` on the saved outputs, saving them after.
fn with<T>(change: impl FnOnce(&mut Vec<Output>) -> T) -> T {
    let _held = LOCK.lock().unwrap();
    let saved = crate::store::load(NAME).and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok());
    let mut all: Vec<Output> = saved
        .iter()
        .flatten()
        .filter_map(|v| {
            Some(Output {
                name: v["name"].as_str()?.to_string(),
                extra_ms: v["extra_ms"].as_i64().unwrap_or(0) as i32,
                used: v["used"].as_u64().unwrap_or(0),
            })
        })
        .collect();
    let before = all.clone();
    let out = change(&mut all);
    if all != before {
        let list = all.iter().map(|o| json!({ "name": o.name, "extra_ms": o.extra_ms, "used": o.used }));
        let _ = crate::store::save(NAME, &Value::Array(list.collect()).to_string());
    }
    out
}

/// Moves `name` to the front as used at `now`, adding it if new: its extra
/// delay.
fn used(all: &mut Vec<Output>, name: &str, now: u64) -> i32 {
    let output = match all.iter().position(|o| o.name == name) {
        Some(at) => all.remove(at),
        None => Output { name: name.to_string(), extra_ms: 0, used: now },
    };
    let extra = output.extra_ms;
    all.insert(0, Output { used: now, ..output });
    all.truncate(KEEP);
    extra
}

/// `ms` in range, at the nearest step.
fn stepped(ms: i32) -> i32 {
    (ms.clamp(LEAST_MS, MOST_MS) - LEAST_MS + STEP_MS / 2) / STEP_MS * STEP_MS + LEAST_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_played_through_comes_first_and_keeps_its_delay() {
        let mut all = Vec::new();
        assert_eq!(used(&mut all, "Car", 1), 0);
        all[0].extra_ms = 150;
        used(&mut all, "Phone speaker", 2);
        assert_eq!(used(&mut all, "Car", 3), 150);
        let names: Vec<_> = all.iter().map(|o| (o.name.as_str(), o.used)).collect();
        assert_eq!(names, [("Car", 3), ("Phone speaker", 2)]);
    }

    #[test]
    fn the_longest_unused_go_past_the_most_kept() {
        let mut all = Vec::new();
        for i in 0..=KEEP as u64 {
            used(&mut all, &i.to_string(), i);
        }
        assert_eq!(all.len(), KEEP);
        assert!(all.iter().all(|o| o.name != "0"));
    }

    #[test]
    fn a_delay_set_lands_on_a_step_in_range() {
        assert_eq!(stepped(30), 50);
        assert_eq!(stepped(-20), 0);
        assert_eq!(stepped(-900), LEAST_MS);
        assert_eq!(stepped(900), MOST_MS);
        assert_eq!(steps().first(), Some(&LEAST_MS));
        assert_eq!(steps().last(), Some(&MOST_MS));
        assert_eq!(labels()[3..6], ["−50 ms", "0 ms", "+50 ms"]);
    }
}
