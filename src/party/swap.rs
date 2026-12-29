//! Swap song: another song in the exact place of one you queued in the Party
//! (`tonearm_core::party_swap`), and the overlay it is picked in.

use super::Here;
use crate::{on_ui, App, Target};
use slint::{Image, Model, ModelRc, TimerMode, VecModel};
use std::rc::Rc;
use tonearm_core::innertube::model::Item;
use tonearm_core::party::{self, Adder};
use tonearm_core::party_swap::{self, Sent, Swap};
use tonearm_core::queue::Queue;
use tonearm_core::youtube_songs;

/// The song being swapped, and what is offered for it.
#[derive(Default)]
pub(crate) struct Picker {
    old: Option<Item>,
    /// The user's other songs waiting.
    others: Vec<Item>,
    found: Vec<Item>,
    /// Counts up each time others are asked for, so a late answer or cover
    /// for older ones is dropped.
    generation: u64,
}

fn id(item: &Item) -> Option<&str> {
    item.video_id.as_deref()
}

impl Here {
    /// Whether this user queued a song. The host's own may have no name on it.
    fn is_mine(&self, item: &Item) -> bool {
        match self.adder(item) {
            Some(by) => party::is_by(&self.members, &self.ticket.member_id, Some(by)),
            None => self.ticket.host,
        }
    }

    /// Whether the song at `at` is one of this user's own waiting. `plays`:
    /// this computer plays the Party it hosts.
    pub(super) fn swaps(&self, queue: &Queue<Item>, at: usize, plays: bool) -> bool {
        let (queued, end) = (queue.queued(), queue.queued_end());
        let shown = if self.ticket.host { plays } else { self.own.is_some() };
        shown && (end - queued..end).contains(&at) && self.is_mine(&queue.items()[at])
    }
}

impl App {
    /// Whether Swap song is offered for the song at `at` in the queue.
    pub(crate) fn party_can_swap(&self, at: usize) -> bool {
        let plays = self.connect_holds_party() && self.held.borrow().is_none();
        self.party.borrow().as_ref().is_some_and(|here| here.swaps(&self.player.borrow().queue, at, plays))
    }

    /// Opens the overlay for the song at `at`.
    pub(crate) fn party_swap_open(self: &Rc<Self>, at: usize) {
        if !self.party_can_swap(at) {
            return;
        }
        let queue = self.player.borrow().queue.clone();
        let old = queue.items()[at].clone();
        self.ui.set_swap_about(format!("Instead of {}", old.title).into());
        self.ui.set_swap_query("".into());
        {
            let party = self.party.borrow();
            let Some(here) = party.as_ref() else { return };
            let mut picker = self.party_picker.borrow_mut();
            picker.others = party_swap::others(&queue, here.mode, id(&old).unwrap_or_default(), id, |song| here.is_mine(song));
            picker.old = Some(old);
        }
        self.ui.set_swap_open(true);
        self.party_swap_search("");
    }

    /// Offers the songs `query` finds. With none: the user's others waiting,
    /// and the ones played lately.
    pub(crate) fn party_swap_search(self: &Rc<Self>, query: &str) {
        let query = query.trim().to_string();
        let generation = {
            let mut picker = self.party_picker.borrow_mut();
            picker.generation += 1;
            picker.generation
        };
        self.ui.set_swap_heading("".into());
        self.ui.set_swap_others(ModelRc::default());
        self.ui.set_swap_found(ModelRc::default());
        if query.is_empty() {
            self.party_swap_timer.stop();
            let others = self.party_picker.borrow().others.clone();
            let recent = self.taste.borrow().recent(true, party_swap::RECENT);
            let lately = party_swap::lately(recent, &self.player.borrow().queue, id);
            self.ui.set_swap_others(self.party_swap_rows(generation, &others, 0));
            self.ui.set_swap_heading(if lately.is_empty() { "" } else { "Played lately" }.into());
            self.party_swap_offer(generation, Ok(lately));
            return;
        }
        self.ui.set_swap_loading(true);
        let weak = Rc::downgrade(self);
        self.party_swap_timer.start(TimerMode::SingleShot, crate::studio::TYPING, move || {
            let Some(app) = weak.upgrade() else { return };
            let (client, query) = (app.client.clone(), query.clone());
            app.api.run(move || {
                let found = youtube_songs::songs(&client, &query);
                on_ui(move |app| app.party_swap_offer(generation, found));
            });
        });
    }

    fn party_swap_rows(self: &Rc<Self>, generation: u64, songs: &[Item], first: usize) -> ModelRc<crate::ItemData> {
        let row = |(i, song): (usize, &Item)| self.list_data(song, first + i, Target::SwapFound { generation, id: first + i });
        ModelRc::new(VecModel::from(songs.iter().enumerate().map(row).collect::<Vec<_>>()))
    }

    fn party_swap_offer(self: &Rc<Self>, generation: u64, found: Result<Vec<Item>, String>) {
        let (found, first) = {
            let mut picker = self.party_picker.borrow_mut();
            if picker.generation != generation {
                return;
            }
            self.ui.set_swap_note(match &found {
                Ok(_) if self.ui.get_swap_query().trim().is_empty() => "Search for any song on YouTube Music.".into(),
                Ok(_) => "No songs found".into(),
                Err(why) => crate::plain(&format!("Couldn't search: {why}")).into(),
            });
            let old = picker.old.as_ref().and_then(id).map(str::to_string);
            picker.found = found.unwrap_or_default();
            picker.found.retain(|song| song.video_id.is_some() && song.video_id != old);
            (picker.found.clone(), picker.others.len())
        };
        self.fade_in();
        self.ui.set_swap_loading(false);
        self.ui.set_swap_found(self.party_swap_rows(generation, &found, first));
    }

    pub(crate) fn party_swap_cover(&self, generation: u64, id: usize, image: Image) {
        let (current, others) = {
            let picker = self.party_picker.borrow();
            (picker.generation == generation, picker.others.len())
        };
        let (rows, at) = if id < others { (self.ui.get_swap_others(), id) } else { (self.ui.get_swap_found(), id - others) };
        if let Some(mut song) = rows.row_data(at).filter(|_| current) {
            (song.art, song.has_art) = (image, true);
            rows.set_row_data(at, song);
        }
    }

    /// Swaps in a song offered, by its place among them all.
    pub(crate) fn party_swap_choose(self: &Rc<Self>, at: usize) {
        let (old, new) = {
            let picker = self.party_picker.borrow();
            let new = picker.others.iter().chain(&picker.found).nth(at).cloned();
            let Some(both) = picker.old.clone().zip(new) else { return };
            both
        };
        self.ui.set_swap_open(false);
        self.party_swap(&old, &new);
    }

    /// Closes the overlay once its song can't be swapped any more.
    pub(super) fn party_swap_tick(self: &Rc<Self>) {
        if !self.ui.get_swap_open() {
            return;
        }
        let Some(old) = self.party_picker.borrow().old.clone() else { return };
        let gone = {
            let (party, player) = (self.party.borrow(), self.player.borrow());
            let Some(here) = party.as_ref() else { return };
            party_swap::over(&player.queue, id(&old).unwrap_or_default(), id, |song| here.is_mine(song))
        };
        if let Some(gone) = gone {
            self.ui.set_swap_open(false);
            self.toast(gone.told(&old.title, ""));
        }
    }

    fn party_swap(self: &Rc<Self>, old: &Item, new: &Item) {
        let done = if self.party_guest() { self.party_swap_ask(old, new) } else { self.party_swap_in(None, id(old).unwrap_or_default(), new) };
        let Some(done) = done else {
            self.toast(party::HOST_AWAY);
            return;
        };
        let told = done.told(&old.title, &new.title);
        if done.done() {
            let (old, new) = (old.clone(), new.clone());
            self.toast_with(told, "Undo", move |app| app.party_swap(&new, &old));
        } else {
            self.toast(told);
        }
    }

    /// As a guest: asks the host, and says what comes of it by the host's
    /// queue as it shows here, where it shows at once. None while the host is
    /// away.
    fn party_swap_ask(self: &Rc<Self>, old: &Item, new: &Item) -> Option<Swap> {
        let mut party = self.party.borrow_mut();
        let here = party.as_mut().filter(|h| !party::host_away(&h.members))?;
        let mut queue = self.player.borrow().queue.clone();
        let done = party_swap::swap(&mut queue, here.mode, id(old).unwrap_or_default(), new.clone(), id, |song| here.is_mine(song));
        if done.done() {
            if let Some((by, new)) = here.adder(old).cloned().zip(new.video_id.clone()) {
                here.adders.insert(new, by);
            }
            let (old, new) = (party::song_json(old), party::song_json(new));
            here.live.send(party_swap::message(&old, &new));
            here.swapped = (done == Swap::Placed).then(|| Sent::new(&old, &new));
            drop(party);
            self.player.borrow_mut().queue = queue;
            self.rebuild_queue_model();
        }
        Some(done)
    }

    /// As host: swaps one of the songs of `who`, or with None of the host's
    /// own. None when this computer doesn't play the Party.
    pub(super) fn party_swap_in(self: &Rc<Self>, who: Option<&Adder>, old: &str, new: &Item) -> Option<Swap> {
        if !self.connect_holds_party() {
            return None;
        }
        let done = {
            let party = self.party.borrow();
            let here = party.as_ref()?;
            let theirs = |song: &Item| match who {
                Some(who) => here.adder(song).is_some_and(|by| by.same(who)),
                None => here.is_mine(song),
            };
            let swap = |queue: &mut Queue<Item>| party_swap::swap(queue, here.mode, old, new.clone(), id, theirs);
            self.change_held(swap).unwrap_or_else(|| swap(&mut self.player.borrow_mut().queue))
        };
        if done == Swap::Placed {
            self.party_added(new.video_id.clone().unwrap_or_default(), who);
        }
        if done.done() {
            self.party_count_votes();
            self.rebuild_queue_model();
            self.prefetch_next();
        }
        Some(done)
    }
}
