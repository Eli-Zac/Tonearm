//! Remove from queue, and the Undo its message offers.

use crate::{party, Song, Tonearm};
use std::sync::Mutex;
use tonearm_core::innertube::model;
use tonearm_core::party::Adder;
use tonearm_core::queue::Taken;

/// The last song taken out of the queue.
enum Removed {
    /// From this phone's own: with who added it in a Party, and the songs
    /// it stood between, to know the queue again by.
    Here { taken: Taken<Song>, by: Option<Adder>, beside: Vec<String> },
    /// From the active device's, over Tonearm Connect.
    Remote { item: model::Item, index: usize },
    /// A guest's own, from the host's.
    Guest(Song),
}

static REMOVED: Mutex<Option<Removed>> = Mutex::new(None);

#[uniffi::export]
impl Tonearm {
    /// Remove from queue: the song at `index` in `queue()`, never the one
    /// playing. A Tonearm Connect remote asks the active device; a Party
    /// guest takes out only their own. Gives its title, empty when it stays.
    pub fn remove_from_queue(&self, index: u32) -> String {
        let index = index as usize;
        let removed = if party::guest() {
            self.party_take_out(index).map(Removed::Guest)
        } else if self.connect_remote_view().is_some() {
            let item = self.connect_remote_remove(index);
            self.changed();
            item.map(|item| Removed::Remote { item, index })
        } else {
            self.take_from_queue(index)
        };
        let title = match &removed {
            None => return String::new(),
            Some(Removed::Here { taken, .. }) => taken.song.title.clone(),
            Some(Removed::Remote { item, .. }) => item.title.clone(),
            Some(Removed::Guest(song)) => song.title.clone(),
        };
        *REMOVED.lock().unwrap() = removed;
        title
    }

    /// Puts the last song removed back where it was; a Party guest's joins
    /// the end of the host's queue. Gives what to tell the user, if anything.
    pub fn undo_remove_from_queue(&self) -> String {
        match REMOVED.lock().unwrap().take() {
            None => {}
            Some(Removed::Guest(song)) => return self.party_guest_add(&song, false).unwrap_or_default(),
            Some(Removed::Remote { item, index }) => {
                self.connect_remote_put_back(item, index);
                self.changed();
            }
            Some(Removed::Here { taken, by, beside }) => {
                {
                    let mut queue = self.queue.lock().unwrap();
                    if !queue.items().iter().any(|song| beside.contains(&song.video_id)) {
                        return "The queue has changed since".into();
                    }
                    if let Some(by) = by {
                        party::adder_set(&taken.song.video_id, &by);
                    }
                    queue.put_back(taken);
                }
                self.changed();
            }
        }
        String::new()
    }
}

impl Tonearm {
    fn take_from_queue(&self, at: usize) -> Option<Removed> {
        let removed = {
            let mut queue = self.queue.lock().unwrap();
            let beside = [at.checked_sub(1), Some(at + 1)].into_iter().flatten();
            let beside = beside.filter_map(|at| Some(queue.items().get(at)?.video_id.clone())).collect();
            let taken = queue.pull_out(at, |a, b| a.video_id == b.video_id)?;
            let by = party::adder_now(&taken.song.video_id);
            Removed::Here { taken, by, beside }
        };
        self.changed();
        Some(removed)
    }

    /// A guest took out a song of theirs: not this user's to undo.
    pub(crate) fn guest_took_out(&self, at: usize) {
        self.take_from_queue(at);
    }
}
