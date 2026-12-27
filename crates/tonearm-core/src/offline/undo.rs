//! The last downloads removed, kept a little while so Undo brings them back
//! without fetching them again.

use super::{clear_files, lists, Saved};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Longer than the message offering Undo stays up.
const KEPT: Duration = Duration::from_secs(12);

/// What went in one go.
#[derive(Default)]
pub(super) struct Removed {
    pub songs: Vec<(String, Saved)>,
    /// The lists the songs were in: each one's page id, and the song's.
    pub skipped: Vec<(String, String)>,
    pub list: Option<lists::Gone>,
}

static LAST: Mutex<Option<(Instant, Removed)>> = Mutex::new(None);

fn last() -> MutexGuard<'static, Option<(Instant, Removed)>> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds on to the files of what was just removed. Those of the removal
/// before it go now.
pub(super) fn keep(removed: Removed) {
    let at = Instant::now();
    let before = last().replace((at, removed));
    if let Some((_, before)) = before {
        settle(before);
    }
    let _ = std::thread::Builder::new().name("undo-download".into()).spawn(move || {
        std::thread::sleep(KEPT);
        let gone = last().take_if(|(kept, _)| *kept == at);
        if let Some((_, gone)) = gone {
            settle(gone);
        }
    });
}

/// Deletes the files, but for what was downloaded again meanwhile.
fn settle(removed: Removed) {
    for (id, _) in &removed.songs {
        if !super::is_downloaded(id) && !super::is_downloading(id) {
            clear_files(id);
        }
    }
    if let Some(list) = removed.list {
        list.settle();
    }
}

/// Undoes the last removal. False once its files are gone.
pub fn put_back() -> bool {
    let Some((_, removed)) = last().take() else { return false };
    {
        let mut state = super::state();
        for (id, saved) in removed.songs {
            state.downloads.entry(id).or_insert(saved);
        }
        super::save_index(&state);
    }
    lists::unskip(&removed.skipped);
    if let Some(list) = removed.list {
        list.put_back();
    }
    super::EVENTS.emit(super::Event::Changed);
    true
}
