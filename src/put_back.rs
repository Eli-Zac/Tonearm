//! Restore queue, after a play replaced it (`tonearm_core::put_back`).

use crate::mixing::Held;
use crate::party::Own;
use crate::{innertube, App, PlayingFrom};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tonearm_core::audio;
use tonearm_core::innertube::model::Item;
use tonearm_core::put_back::Left;
use tonearm_core::queue::Queue;

pub(crate) type PutBack = tonearm_core::put_back::PutBack<Item, PlayingFrom>;

impl App {
    /// The user is about to replace the queue here, or the one `set_aside`
    /// for a preview, with a list from `next`.
    pub(crate) fn queue_replaced(self: &Rc<Self>, set_aside: Option<&Held>, next: &PlayingFrom) {
        // A Party has its own rules.
        if self.party.borrow().is_some() {
            self.put_back.borrow_mut().forget();
            return;
        }
        let left = match set_aside {
            Some(held) => {
                let mut queue = Queue::default();
                held.session.put_in(&mut queue, |item| Some(item.clone()));
                Left { queue, position_ms: (held.session.position * 1000.0) as u64, playing: held.playing, from: held.playing_from.clone() }
            }
            None => {
                let (position_ms, playing) = (self.place_ms(), self.plays_here());
                let from = self.playing_from.borrow().clone();
                let queue = self.player.borrow_mut().queue.take();
                Left { queue, position_ms, playing, from }
            }
        };
        let again = !next.key.is_empty() && left.from.key == next.key;
        let tell = self.put_back.borrow_mut().replaced(left, again, Instant::now());
        if tell {
            self.toast_with("Queue replaced", "Undo", |app| app.put_queue_back());
        }
    }

    /// Whether Restore queue shows.
    fn can_put_back(&self) -> bool {
        self.put_back.borrow_mut().offered(Instant::now()) && self.party.borrow().is_none() && !self.connect_showing()
    }

    /// Each tick: whether the queue here plays, and whether the queue panel
    /// offers the one before it.
    pub(crate) fn put_back_tick(&self) {
        let status = &self.audio.status;
        let own = status.generation.load(Ordering::SeqCst) == self.player.borrow().generation;
        let playing = own && status.state.load(Ordering::SeqCst) == audio::PLAYING;
        self.put_back.borrow_mut().tick(playing, Instant::now());
        self.ui.set_queue_back(self.can_put_back());
    }

    /// The queue from before the last play, at its place. It plays if it was
    /// playing then, or something is now.
    pub(crate) fn put_queue_back(self: &Rc<Self>) {
        if !self.can_put_back() {
            return;
        }
        let Some(left) = self.put_back.borrow_mut().take(Instant::now()) else { return };
        let play = left.playing || self.plays_here();
        // An editor's preview ends, with the queue it set aside.
        self.held.borrow_mut().take();
        self.previewing.borrow_mut().take();
        self.preview_track.borrow_mut().take();
        // Nothing still on its way in from the queue that goes plays after.
        self.hand_fade.borrow_mut().take();
        self.drop_ahead();
        self.picks.set(self.picks.get() + 1);
        self.set_starting("");
        self.video_mode.set(left.queue.current().is_some_and(innertube::wide_art));
        let (dj, index) = (left.queue.dj(), left.queue.index());
        self.party_own_back(Own { queue: left.queue, position: left.position_ms as f32 / 1000.0, playing_from: left.from });
        if dj {
            self.dj_took_over();
            self.sync_up_next();
        }
        {
            let queue = &self.player.borrow().queue;
            self.ui.set_shuffle(queue.shuffle());
            self.ui.set_smart_shuffle(queue.smart());
            self.ui.set_repeat(queue.repeat.number());
        }
        self.ui.set_queue_back(false);
        if play {
            self.change_by("queue put back").play_index(index);
        }
    }

    /// Whether this computer's own player plays, or is about to.
    fn plays_here(&self) -> bool {
        let state = self.play_hold.apply(self.audio.status.state.load(Ordering::SeqCst));
        matches!(state, audio::PLAYING | audio::LOADING) || self.ui.get_buffering()
    }
}
