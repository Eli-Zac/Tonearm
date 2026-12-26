//! Swap song: another song in the exact place of one you queued in the Party
//! (`tonearm_core::party_swap`), for the sheet it is picked in.

use super::{adder_set, party_song, Here, ADDERS, PARTY};
use crate::{pages, song, song_item, Item, Song, Tonearm, TonearmError};
use tonearm_core::innertube::model;
use tonearm_core::party::{self, Adder};
use tonearm_core::party_mode::Mode;
use tonearm_core::party_swap::{self, Sent, Swap};
use tonearm_core::queue::Queue;
use tonearm_core::youtube_songs;

/// What the sheet offers for a song before anything is searched for.
#[derive(uniffi::Record, Clone)]
pub struct PartySwapOffer {
    /// The song to swap.
    pub old: Item,
    /// This phone's user's other songs waiting, to change places with it.
    pub others: Vec<Item>,
    pub lately: Vec<Item>,
}

/// The song can't be swapped any more.
#[derive(uniffi::Record, Clone)]
pub struct PartySwapOver {
    /// Why, unless the Party went with it.
    pub told: Option<String>,
}

/// What came of a swap.
#[derive(uniffi::Record, Clone)]
pub struct PartySwapped {
    pub told: String,
    /// Swapped, so it can be undone.
    pub done: bool,
}

fn id(song: &Song) -> Option<&str> {
    Some(&song.video_id)
}

fn items(songs: &[model::Item]) -> Vec<Item> {
    songs.iter().map(pages::item).collect()
}

/// The places of the queued songs that are `mine`.
fn own_places(queue: &Queue<Song>, mine: impl Fn(&Song) -> bool) -> Vec<u32> {
    let end = queue.queued_end();
    (end - queue.queued()..end).filter(|&at| mine(&queue.items()[at])).map(|at| at as u32).collect()
}

/// Whose songs are this phone's user's.
fn mine(here: &Here) -> impl Fn(&Song) -> bool {
    let host = here.ticket.host;
    let mut adders = ADDERS.lock().unwrap().clone().filter(|_| host).unwrap_or_default();
    if !host {
        adders.extend(here.songs.iter().filter_map(|(song, by)| Some((song.video_id.clone(), by.clone()?))));
    }
    let (members, me) = (here.members.clone(), here.ticket.member_id.clone());
    // The host's own may have no name on it.
    move |song| adders.get(&song.video_id).map_or(host, |by| party::is_by(&members, &me, Some(by)))
}

#[uniffi::export]
impl Tonearm {
    /// Whether Swap song is offered for a song in the queue.
    pub fn party_can_swap(&self, video_id: String) -> bool {
        self.swap_view().is_some_and(|(queue, _, mine)| party_swap::over(&queue, &video_id, id, mine).is_none())
    }

    /// The places in the queue whose rows have a button for it: this user's
    /// own waiting, where the Party takes turns.
    pub fn party_swap_buttons(&self) -> Vec<u32> {
        let turns = self.swap_view().filter(|(_, mode, _)| mode.takes_turns());
        turns.map(|(queue, _, mine)| own_places(&queue, mine)).unwrap_or_default()
    }

    /// What to offer for a song in the queue. None once it can't be swapped.
    pub fn party_swap_offer(&self, video_id: String) -> Option<PartySwapOffer> {
        let (queue, mode, mine) = self.swap_view()?;
        let old = queue.queued_items().iter().find(|song| song.video_id == video_id && mine(song))?.clone();
        let others: Vec<_> = party_swap::others(&queue, mode, &old.video_id, id, mine).iter().map(song_item).collect();
        let recent = self.taste.lock().unwrap().recent(true, party_swap::RECENT);
        let lately = party_swap::lately(recent, &queue, id);
        Some(PartySwapOffer { old: pages::item(&song_item(&old)), others: items(&others), lately: items(&lately) })
    }

    /// The songs `query` finds. Blocks on the network.
    pub fn party_swap_search(&self, query: String) -> Result<Vec<Item>, TonearmError> {
        Ok(items(&youtube_songs::songs(&self.client, &query)?))
    }

    /// Set once `old` can't be swapped any more: it plays, or left the queue.
    pub fn party_swap_over(&self, old: Item) -> Option<PartySwapOver> {
        let Some((queue, _, mine)) = self.swap_view() else { return Some(PartySwapOver { told: None }) };
        let over = party_swap::over(&queue, old.video_id.as_deref()?, id, mine)?;
        Some(PartySwapOver { told: Some(over.told(&old.title, "")) })
    }

    /// Puts `new` in the exact place of `old`.
    pub fn party_swap(&self, old: Item, new: Item) -> PartySwapped {
        let both = song(&pages::core_item(&old)).zip(song(&pages::core_item(&new)));
        let done = both.and_then(|(old, new)| {
            let guest = PARTY.lock().unwrap().as_ref().is_some_and(|here| !here.ticket.host);
            if guest { self.swap_ask(&old, &new) } else { self.party_swap_in(None, &old.video_id, &new) }
        });
        match done {
            Some(done) => PartySwapped { told: done.told(&old.title, &new.title), done: done.done() },
            None => PartySwapped { told: party::HOST_AWAY.into(), done: false },
        }
    }
}

impl Tonearm {
    /// The Party's queue as this phone shows it, its mode, and which songs
    /// are this user's. None where the host's songs can't be swapped here:
    /// another device plays the Party, or a mix's preview is on.
    fn swap_view(&self) -> Option<(Queue<Song>, Mode, impl Fn(&Song) -> bool)> {
        let (host, mode, mine) = {
            let party = PARTY.lock().unwrap();
            let here = party.as_ref()?;
            (here.ticket.host, here.mode, mine(here))
        };
        let queue = if !host {
            self.party_host_queue()?
        } else if crate::connect::holds_party() && self.held.lock().unwrap().is_none() {
            self.queue.lock().unwrap().clone()
        } else {
            return None;
        };
        Some((queue, mode, mine))
    }

    /// As a guest: asks the host, and says what comes of it by the host's
    /// queue as it shows here, where it shows at once. None while the host is
    /// away.
    fn swap_ask(&self, old: &Song, new: &Song) -> Option<Swap> {
        let (mut queue, mode, mine) = self.swap_view()?;
        let done = party_swap::swap(&mut queue, mode, &old.video_id, new.clone(), id, mine);
        let mut party = PARTY.lock().unwrap();
        let here = party.as_mut().filter(|here| !party::host_away(&here.members))?;
        if done.done() {
            let by = |song: &Song| {
                let whose = if song.video_id == new.video_id { old } else { song };
                here.songs.iter().find(|(s, _)| s.video_id == whose.video_id).and_then(|(_, by)| by.clone())
            };
            here.songs = queue.items().iter().map(|song| (song.clone(), by(song))).collect();
            let (old, new) = (party_song(old), party_song(new));
            here.live.send(party_swap::message(&old, &new));
            here.swapped = (done == Swap::Placed).then(|| Sent::new(&old, &new));
            drop(party);
            self.changed();
        }
        Some(done)
    }

    /// As host: swaps one of the songs of `who`, or with None of the host's
    /// own. None when this phone doesn't play the Party.
    pub(super) fn party_swap_in(&self, who: Option<&Adder>, old: &str, new: &Song) -> Option<Swap> {
        if !super::hosts_here() {
            return None;
        }
        let (mode, mine) = PARTY.lock().unwrap().as_ref().map(|here| (here.mode, mine(here)))?;
        let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
        let theirs = |song: &Song| match who {
            Some(who) => adders.get(&song.video_id).is_some_and(|by| by.same(who)),
            None => mine(song),
        };
        // The queue is held until the new song is somebody's, as the votes are
        // counted holding it: counted halfway, it would miss its adder's own.
        let done = self.with_own_queue(|queue| {
            let done = party_swap::swap(queue, mode, old, new.clone(), id, theirs);
            if done == Swap::Placed {
                match who {
                    Some(who) => adder_set(&new.video_id, who),
                    None => self.party_host_added(&new.video_id),
                }
            }
            done
        });
        if done.done() {
            self.party_count_votes();
            self.changed();
        }
        Some(done)
    }
}
