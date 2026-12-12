//! A short record of every time the queue was replaced and why, kept on
//! disk (`queue-log`) so a song that "just changed" can be traced back to
//! what changed it: a pick here, a Tonearm Connect command, a take-over,
//! the history check. The newest line last.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::store;

const NAME: &str = "queue-log";
const KEPT: usize = 100;

/// Notes a replaced queue: why, how long it is and the song it starts on.
pub fn note(cause: &str, songs: usize, first: &str) {
    // One writer at a time, so two notes never drop each other's line.
    static WRITING: Mutex<()> = Mutex::new(());
    let _held = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = format!("{at} {cause}: {songs} songs from {first}");
    eprintln!("tonearm: queue: {line}");
    let mut lines: Vec<String> = store::load(NAME).unwrap_or_default().lines().map(String::from).collect();
    lines.push(line);
    let skip = lines.len().saturating_sub(KEPT);
    let _ = store::save(NAME, &lines[skip..].join("\n"));
}

/// The record, oldest first.
pub fn read() -> String {
    store::load(NAME).unwrap_or_default()
}
