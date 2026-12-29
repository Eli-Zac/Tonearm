//! The queue: the songs lined up, the one playing, and what the next,
//! previous and end of a song lead to. Only the deciding lives here; the
//! app plays what it says. The rules are the desktop app's:
//!
//! - Next moves on one, and past the end starts over only with repeat on.
//! - Previous starts the song again once it is past three seconds in, or
//!   at the start of the queue with nothing to wrap to.
//! - A song that ends plays again with repeat one, or else moves on.
//!
//! As on Spotify, the songs the user queues are kept apart from the list
//! playing: they sit right after the song playing, ahead of the rest of
//! the list (or radio). Play next puts a song first among them, Add to
//! queue last among them, and shuffle and smart shuffle leave them be.

use std::collections::{HashMap, VecDeque};

pub use crate::session::Repeat;

/// What a button or the end of a song leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Play the song at this place in the queue.
    Play(usize),
    /// Start the song playing again from the top.
    Restart,
    /// Nothing more to play.
    Stop,
}

/// What came of asking for a song to play next or join the queue, for the
/// app to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    /// The queue was empty: the song is the queue now, and should play.
    Started,
    /// It is in the queue now (moved, if it was already further on).
    Added,
    /// It is the song playing.
    Playing,
    /// It already plays next.
    AlreadyNext,
    /// It is already somewhere in the queue.
    AlreadyQueued,
}

/// Smart shuffle mixes in one suggested song after every this many.
pub const SMART_EVERY: usize = 3;
/// The most songs smart shuffle mixes in at once.
pub const SMART_MOST: usize = 12;

/// Smart shuffle's placing, the same on the computer and the phone: the
/// picks go into what is still to come after `index`, one after every
/// `SMART_EVERY` songs, and any left over at the end.
pub fn mix_in<T>(items: &mut Vec<T>, index: usize, picks: impl IntoIterator<Item = T>) {
    let mut at = index + 1;
    for item in picks.into_iter().take(SMART_MOST) {
        at = (at + SMART_EVERY).min(items.len());
        items.insert(at, item);
        at += 1;
    }
}

/// Previous goes back a song only this early in one.
pub const RESTART_AFTER_MS: u64 = 3000;

/// With fewer songs than this still to come, autoplay adds the last one's
/// radio, so the queue shows what plays after the list well before it ends.
pub const AUTOPLAY_AHEAD: usize = 10;

/// A part of what is still to come, as the queue view heads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The songs the user queued: "Next in queue".
    Queued,
    /// The rest of the list played from: "Next from" it.
    List,
    /// Songs autoplay added after the list, to keep the music going.
    Autoplay,
    /// What Tonearm DJ picked, never shown: the queue view says it is
    /// picking instead. There as long as it plays, with a pick or none.
    Dj,
}

impl Part {
    /// Its heading in the queue view, `from` the name of the list played.
    pub fn heading(self, from: Option<&str>) -> String {
        match (self, from.filter(|name| !name.is_empty())) {
            (Part::Queued, _) => "Next in queue".into(),
            (Part::List, Some(name)) => format!("Next from: {name}"),
            (Part::List, None) => "Next up".into(),
            (Part::Autoplay, _) => "Autoplay".into(),
            (Part::Dj, _) => format!("Next from: {}", crate::dj::live::NAME),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Queue<T> {
    items: Vec<T>,
    index: usize,
    /// Where the songs the user queued end: they are the ones after the
    /// song playing and before this place. Read through `queued_end`,
    /// which keeps it in range.
    end: usize,
    pub repeat: Repeat,
    shuffle: bool,
    /// Smart shuffle: shuffle that also mixes in suggested songs.
    smart: bool,
    /// The queue as it was before shuffle, to put back when it ends.
    unshuffled: Option<Vec<T>>,
    /// Where the songs autoplay added begin, once it has added some. Read
    /// through `autoplay_start`, which keeps it in range.
    autoplay: Option<usize>,
    /// Tonearm DJ is playing: the songs after the queued ones are its picks.
    dj: bool,
    /// The song next is Tonearm DJ's too, leading into the first of the
    /// queued ones (`lead`). Only ever with one queued after it.
    led: bool,
    /// Party DJ is on: what it put aside.
    aside: Option<Aside<T>>,
}

/// A song taken out of the queue, and where it was (`Queue::put_back`).
#[derive(Clone, Debug)]
pub struct Taken<T> {
    pub song: T,
    at: usize,
    /// Before the song playing.
    played: bool,
    /// One of those the user queued.
    queued: bool,
    /// One autoplay added.
    autoplay: bool,
    /// Its place in the order from before shuffle.
    unshuffled: Option<usize>,
}

/// The list playing when Party DJ came on, to carry on with after.
#[derive(Clone, Debug)]
struct Aside<T> {
    /// Tonearm DJ was playing already, and plays on after.
    own: bool,
    rest: Vec<T>,
    /// Where in `rest` autoplay's songs begin.
    autoplay: Option<usize>,
    unshuffled: Option<Vec<T>>,
    repeat: Repeat,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Queue {
            items: Vec::new(),
            index: 0,
            end: 1,
            repeat: Repeat::Off,
            shuffle: false,
            smart: false,
            unshuffled: None,
            autoplay: None,
            dj: false,
            led: false,
            aside: None,
        }
    }
}

/// Shuffle, as the desktop's button does it: the song playing stays, the
/// songs after it are mixed, and turning it off puts the order back.
impl<T: Clone> Queue<T> {
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn smart(&self) -> bool {
        self.smart
    }

    /// Turns smart shuffle on or off. It only counts with shuffle on; the
    /// caller mixes the suggestions in, or takes them out.
    pub fn set_smart(&mut self, on: bool) {
        self.smart = on && self.shuffle;
    }

    /// Smart shuffle's picks from a radio: the songs not in the queue
    /// already, each once, at most [`SMART_MOST`]. The same on both apps.
    pub fn smart_picks(&self, radio: impl IntoIterator<Item = T>, same: impl Fn(&T, &T) -> bool) -> Vec<T> {
        let mut picks: Vec<T> = Vec::new();
        for item in radio {
            if picks.len() == SMART_MOST {
                break;
            }
            if !self.items.iter().chain(&picks).any(|known| same(known, &item)) {
                picks.push(item);
            }
        }
        picks
    }

    /// Mixes suggested songs into what is still to come, as `mix_in` does,
    /// after the songs the user queued.
    pub fn mix_in(&mut self, picks: impl IntoIterator<Item = T>) {
        let last_queued = self.queued_end().max(1) - 1;
        mix_in(&mut self.items, last_queued, picks);
        // Mixed through the list and autoplay's songs alike.
        self.autoplay = None;
    }

    /// Takes out songs still to come that `suggested` picks out: smart
    /// shuffle's, as it ends. Songs played already stay. Whether any went.
    pub fn take_out(&mut self, suggested: impl Fn(&T) -> bool) -> bool {
        let before = self.items.len();
        let end = self.queued_end();
        let autoplay = self.autoplay;
        let mut gone_before_autoplay = 0;
        let mut position = 0;
        self.items.retain(|item| {
            let keep = position < end || !suggested(item);
            if !keep && autoplay.is_some_and(|a| position < a) {
                gone_before_autoplay += 1;
            }
            position += 1;
            keep
        });
        self.end = end;
        self.autoplay = autoplay.map(|a| a - gone_before_autoplay);
        before != self.items.len()
    }

    /// Starts a new queue at `index`. With shuffle on, that song plays
    /// first and the rest follow mixed, as the desktop starts a list.
    pub fn start(&mut self, items: Vec<T>, index: usize) {
        if self.shuffle && index < items.len() {
            self.unshuffled = Some(items.clone());
            let mut rest = items;
            let first = rest.remove(index);
            let mut out = vec![first];
            out.extend(shuffled(rest));
            self.set(out, 0);
        } else {
            self.unshuffled = None;
            self.set(items, index);
        }
    }

    /// A new list as it comes, unshuffled even with shuffle on: a list
    /// that must keep its order, or a Party host's queue shown to a guest.
    /// Shuffle stays as it was; turning it off then leaves the order.
    pub fn replace(&mut self, items: Vec<T>, index: usize) {
        self.unshuffled = None;
        self.set(items, index);
    }

    /// As `start` (or `replace`, `in_order`), but the songs queued stay
    /// next: a Party's host playing a list never loses anybody's songs. With
    /// `pair` they wait for the song after the first too, which it mixes into.
    pub fn start_keeping(&mut self, items: Vec<T>, index: usize, in_order: bool, pair: bool, same: impl Fn(&T, &T) -> bool) {
        let mut queued = self.queued_items().to_vec();
        if in_order {
            self.replace(items, index);
        } else {
            self.start(items, index);
        }
        if pair {
            queued.splice(..0, self.items.get(self.index + 1).cloned());
        }
        for song in queued {
            self.add(song.clone(), |item| same(item, &song));
        }
    }

    /// Puts a new list behind the song playing and the queued ones, in place
    /// of the rest of the old one: from after its song at `index`, or all of
    /// it mixed with shuffle on. Tonearm DJ gives way to it, unless it plays
    /// for Party DJ.
    pub fn fill_behind(&mut self, mut list: Vec<T>, index: usize, same: impl Fn(&T, &T) -> bool) {
        if self.party_dj() || self.items.is_empty() {
            return;
        }
        self.take_picks();
        self.dj = false;
        let end = self.queued_end();
        if !self.shuffle {
            list.drain(..(index + 1).min(list.len()));
        }
        self.items.truncate(end);
        list.retain(|item| !self.items[self.index..].iter().any(|known| same(known, item)));
        self.autoplay = None;
        self.unshuffled = self.shuffle.then(|| [&self.items[..], &list[..]].concat());
        self.items.extend(if self.shuffle { shuffled(list) } else { list });
    }

    /// Puts `new` in place of the item at `index`, if that is still the one
    /// `is_old` picks (and in the order kept from before shuffle too): a
    /// music video swapped for its song. False when it has moved on.
    pub fn swap_at(&mut self, index: usize, is_old: impl Fn(&T) -> bool, new: T) -> bool {
        if !self.items.get(index).is_some_and(&is_old) {
            return false;
        }
        if let Some(old) = self.unshuffled.as_mut().and_then(|list| list.iter_mut().find(|i| is_old(i))) {
            *old = new.clone();
        }
        self.items[index] = new;
        true
    }

    /// The queue as a session keeps it: Tonearm DJ's picks are left out, to
    /// be picked again, and a list Party DJ put aside (`lent`) is back.
    pub fn kept(&self, same: impl Fn(&T, &T) -> bool) -> Vec<T> {
        if !self.dj {
            return self.items.clone();
        }
        let (next, queued) = ((self.index + 1).min(self.items.len()), self.queued_start());
        let mut kept = [&self.items[..next], &self.items[queued..self.queued_end()]].concat();
        for item in self.aside.iter().flat_map(|aside| &aside.rest) {
            if !kept.iter().any(|k| same(k, item)) {
                kept.push(item.clone());
            }
        }
        kept
    }

    /// Whether the order from before shuffle is kept, to put back when
    /// shuffle ends.
    pub fn has_order(&self) -> bool {
        self.unshuffled.is_some()
    }

    /// Songs found after a shuffled list started (a Spotify playlist still
    /// being matched): each goes somewhere random among the songs still to
    /// play after the ones the user queued, as if it had been there when
    /// shuffle dealt them, and at the end of the list's own order, so
    /// turning shuffle off puts it where it belongs. A song already in the
    /// queue is left out. `pick(n)` chooses from 0 to below n.
    pub fn shuffle_in(&mut self, items: impl IntoIterator<Item = T>, same: impl Fn(&T, &T) -> bool, pick: impl Fn(usize) -> usize) {
        for item in items {
            if self.items.iter().any(|q| same(q, &item)) {
                continue;
            }
            if let Some(order) = self.unshuffled.as_mut() {
                order.push(item.clone());
            }
            let first = self.queued_end().max((self.index + 1).min(self.items.len()));
            let at = (first + pick(self.items.len() - first + 1)).min(self.items.len());
            self.items.insert(at, item);
            self.shift_autoplay(at, true);
        }
    }

    /// Puts back a queue saved as it was: already in its shuffled order if
    /// shuffle was on, so nothing is mixed again. Its old order is not
    /// kept, so turning shuffle off leaves the songs where they are.
    pub fn restore(&mut self, items: Vec<T>, index: usize, shuffle: bool) {
        self.unshuffled = None;
        self.shuffle = shuffle;
        self.smart = false;
        self.set(items, index);
    }

    /// The list playing was sorted again, its songs now as in `order`: the
    /// song playing plays on from its new place, with the songs sorted
    /// before it behind it and the rest to come. The songs the user queued
    /// and autoplay's stay where they are, and a song `order` hasn't got
    /// stays on its side of the song playing. Shuffled, only the order put
    /// back after changes. `key` is one song's, whichever entry it is.
    pub fn follow_order(&mut self, order: &[T], key: impl Fn(&T) -> String) {
        if self.dj || self.items.is_empty() || self.autoplay.is_some_and(|start| start <= self.index) {
            return;
        }
        let autoplay = self.autoplay_start();
        // A song in the list twice has a place for each.
        let mut places: HashMap<String, VecDeque<usize>> = HashMap::new();
        for (place, item) in order.iter().enumerate() {
            places.entry(key(item)).or_default().push_back(place);
        }
        let mut placed = |items: Vec<T>| -> Vec<(Option<usize>, T)> {
            items.into_iter().map(|item| (places.get_mut(&key(&item)).and_then(VecDeque::pop_front), item)).collect()
        };
        let sorted = |mut items: Vec<(Option<usize>, T)>| -> Vec<T> {
            items.sort_by_key(|(place, _)| place.unwrap_or(usize::MAX));
            items.into_iter().map(|(_, item)| item).collect()
        };
        if let Some(list) = self.unshuffled.take() {
            self.unshuffled = Some(sorted(placed(list)));
            return;
        }
        let end = self.queued_end();
        let queued = self.queued();
        let mut items = std::mem::take(&mut self.items);
        let tail = items.split_off(autoplay);
        let after = items.split_off(end);
        let playing = items.split_off(self.index);
        // The song playing first, so its place is its own.
        let playing = placed(playing);
        let here = playing[0].0;
        let (before, after) = (placed(items), placed(after));
        let (mut behind, mut ahead) = (Vec::new(), Vec::new());
        for (was_behind, song) in before.into_iter().map(|s| (true, s)).chain(after.into_iter().map(|s| (false, s))) {
            let goes_behind = match (song.0, here) {
                (Some(place), Some(here)) => place < here,
                _ => was_behind,
            };
            if goes_behind { behind.push(song) } else { ahead.push(song) }
        }
        self.items = sorted(behind);
        self.index = self.items.len();
        self.end = self.index + 1 + queued;
        self.items.extend(playing.into_iter().map(|(_, item)| item));
        self.items.extend(sorted(ahead));
        self.items.extend(tail);
    }

    /// Turns shuffle on or off. `same` tells two entries are one song.
    pub fn set_shuffle(&mut self, on: bool, same: impl Fn(&T, &T) -> bool) {
        // A DJ's picks have no order to shuffle.
        if on == self.shuffle || self.dj {
            return;
        }
        self.shuffle = on;
        if !on {
            self.smart = false;
        }
        // Shuffled, autoplay's songs mix with the list's.
        self.autoplay = None;
        // The songs the user queued stay as they are, next.
        let end = self.queued_end();
        if on {
            self.unshuffled = Some(self.items.clone());
            if end < self.items.len() {
                let rest = self.items.split_off(end);
                self.items.extend(shuffled(rest));
            }
        } else if let Some(mut out) = self.unshuffled.take() {
            let Some(current) = self.current().cloned() else { return };
            let queued: Vec<T> = self.items[self.index + 1..end].to_vec();
            // Playing a song added while shuffled, the list carries on from
            // the last of its own played.
            if !out.iter().any(|o| same(o, &current)) {
                let last = self.items[..self.index].iter().rev().find_map(|item| out.iter().position(|o| same(o, item)));
                out.insert(last.map_or(0, |at| at + 1), current.clone());
            }
            // Other songs added go at the end, those heard already left
            // out; songs taken out stay out.
            for item in &self.items[self.index..] {
                if !out.iter().any(|o| same(o, item)) {
                    out.push(item.clone());
                }
            }
            out.retain(|o| self.items.iter().any(|q| same(q, o)));
            out.retain(|o| same(o, &current) || !queued.iter().any(|q| same(q, o)));
            let index = out.iter().position(|o| same(o, &current)).unwrap_or(0);
            let count = queued.len();
            let tail = out.split_off((index + 1).min(out.len()));
            out.extend(queued);
            out.extend(tail);
            self.set(out, index);
            self.end = index + 1 + count;
        }
    }
}

impl<T> Queue<T> {
    /// Puts `items` in the queue, at `index`.
    /// None of them counts as queued by the user.
    pub fn set(&mut self, items: Vec<T>, index: usize) {
        self.index = index.min(items.len().saturating_sub(1));
        self.end = self.index + 1;
        self.autoplay = None;
        self.dj = false;
        self.led = false;
        self.aside = None;
        self.items = items;
    }

    /// Takes the queue out whole, copying no songs. The empty one left has
    /// shuffle and repeat as they were, for the list that comes in.
    pub fn take(&mut self) -> Queue<T> {
        let left = Queue { repeat: self.repeat, shuffle: self.shuffle, smart: self.smart, ..Queue::default() };
        std::mem::replace(self, left)
    }

    /// Tonearm DJ takes over from the song playing: what was still to come
    /// goes, other than the songs the user queued.
    pub fn start_dj(&mut self) {
        self.items.truncate(self.queued_end());
        self.unshuffled = None;
        self.autoplay = None;
        self.repeat = Repeat::Off;
        self.dj = true;
    }

    /// The repeat button. Tonearm DJ has nothing to repeat: its next song
    /// is always one still to be picked. Repeating the list takes out the
    /// songs autoplay added after it, unless one of them is playing.
    pub fn set_repeat(&mut self, repeat: Repeat) {
        if self.dj {
            return;
        }
        self.repeat = repeat;
        if repeat == Repeat::All && self.autoplay.is_some_and(|start| self.index < start) {
            self.items.truncate(self.autoplay_start());
            self.autoplay = None;
        }
    }

    /// Tonearm DJ takes up a queue put back from `kept`: what is to come
    /// are the songs the user queued.
    pub fn resume_dj(&mut self) {
        self.end = self.items.len();
        self.start_dj();
    }

    /// Tonearm DJ stops: autoplay carries on from here.
    pub fn end_dj(&mut self) {
        self.dj = false;
    }

    /// Whether Tonearm DJ is picking the songs.
    pub fn dj(&self) -> bool {
        self.dj
    }

    /// Party DJ comes on: Tonearm DJ takes over from the song playing, and
    /// the rest of the list is put aside. With Tonearm DJ playing already it
    /// plays on, and after Party DJ too, unless it plays for Party DJ
    /// `again`, after a restart.
    pub fn start_party_dj(&mut self, again: bool) {
        if self.aside.is_some() {
            return;
        }
        let end = self.queued_end();
        let mut aside = Aside { own: self.dj && !again, rest: Vec::new(), autoplay: None, unshuffled: None, repeat: self.repeat };
        if !self.dj {
            aside.autoplay = self.autoplay.map(|a| a.saturating_sub(end));
            aside.rest = self.items.split_off(end);
            aside.unshuffled = self.unshuffled.take();
            self.start_dj();
        }
        self.aside = Some(aside);
    }

    /// Party DJ goes off: the songs queued stay, and the list put aside
    /// carries on after them, less the songs heard or queued meanwhile.
    /// False when Tonearm DJ plays on.
    pub fn end_party_dj(&mut self, same: impl Fn(&T, &T) -> bool) -> bool {
        let Some(aside) = self.aside.take().filter(|a| !a.own) else { return false };
        self.take_picks();
        self.dj = false;
        self.repeat = aside.repeat;
        self.unshuffled = aside.unshuffled;
        let mut autoplay = None;
        for (at, item) in aside.rest.into_iter().enumerate() {
            if aside.autoplay.is_some_and(|a| at >= a) {
                autoplay.get_or_insert(self.items.len());
            }
            if !self.items.iter().any(|q| same(q, &item)) {
                self.items.push(item);
            }
        }
        self.autoplay = autoplay;
        true
    }

    /// Whether Party DJ is on.
    pub fn party_dj(&self) -> bool {
        self.aside.is_some()
    }

    /// Whether Tonearm DJ has the queue only while Party DJ is on. A session
    /// keeps it as the list it was, for a Party over by the time it is back.
    pub fn lent(&self) -> bool {
        self.aside.as_ref().is_some_and(|aside| !aside.own)
    }

    /// The repeat mode a session keeps.
    pub fn kept_repeat(&self) -> Repeat {
        self.aside.as_ref().map_or(self.repeat, |aside| aside.repeat)
    }

    /// Tonearm DJ's song to lead from the one playing into the first of the
    /// queued ones. Nothing without one queued, or with one leading already.
    pub fn lead(&mut self, item: T) {
        if self.dj && !self.led && self.queued() > 0 {
            self.items.insert(self.index + 1, item);
            self.end += 1;
            self.led = true;
        }
    }

    /// Whether the song next is one that `lead` put there.
    pub fn led(&self) -> bool {
        self.led
    }

    fn drop_lead(&mut self) -> Option<T> {
        std::mem::take(&mut self.led).then(|| {
            self.end = self.queued_end() - 1;
            self.items.remove(self.index + 1)
        })
    }

    /// With no queued song left to lead into, the lead is a pick as any
    /// other.
    fn check_lead(&mut self) {
        if self.led && self.queued_end() <= self.index + 2 {
            self.led = false;
            self.end = self.index + 1;
        }
    }

    /// Whether Tonearm DJ should pick a song now: one is always ready, so
    /// that it can be mixed into.
    pub fn wants_pick(&self) -> bool {
        self.dj && !self.items.is_empty() && self.queued_end() == self.items.len()
    }

    /// Whether Next has nothing to go to until Tonearm DJ's pick is in.
    pub fn picking(&self) -> bool {
        self.dj && self.index + 1 == self.items.len()
    }

    /// Takes the DJ's picks out, to be picked again: one mixes out of the
    /// song before it, and that has changed.
    pub fn take_picks(&mut self) -> Vec<T> {
        if !self.dj {
            return Vec::new();
        }
        let last = self.items.split_off(self.queued_end());
        last.into_iter().chain(self.drop_lead()).collect()
    }

    /// The place of the first song the user queued, or where it would be.
    fn queued_start(&self) -> usize {
        (self.index + 1 + self.led as usize).min(self.queued_end())
    }

    /// The place after the last song the user queued: where Add to queue
    /// puts the next one, and where the rest of the list carries on.
    pub fn queued_end(&self) -> usize {
        self.end.max(self.index + 1).min(self.items.len())
    }

    /// Readies the song at `index` to play with nobody's queued songs skipped,
    /// giving its place now: one of them moves to the front, and with one
    /// further on in the list they come along behind it.
    pub fn bring(&mut self, index: usize) -> usize {
        let (first, end) = (self.index + 1, self.queued_end());
        if index <= first || index >= self.items.len() || end == first {
            return index;
        }
        if index < end {
            self.move_item(index, first);
            return first;
        }
        let count = end - first;
        self.led = false;
        self.items[first..=index].rotate_left(count);
        self.end = index + 1;
        self.autoplay = self.autoplay.map(|a| if index >= a { a - count } else { a });
        index - count
    }

    /// Takes out everything to come, other than the queued songs `keep` picks.
    pub fn clear(&mut self, keep: impl Fn(&T) -> bool) {
        let (start, end) = (self.queued_start(), self.queued_end());
        let mut kept: Vec<T> = self.items.drain((self.index + 1).min(self.items.len())..).collect();
        kept.truncate(end.saturating_sub(self.index + 1));
        kept.drain(..start.saturating_sub(self.index + 1).min(kept.len()));
        kept.retain(keep);
        self.items.extend(kept);
        self.end = self.items.len();
        self.autoplay = None;
        self.unshuffled = None;
        self.led = false;
        if let Some(aside) = self.aside.as_mut() {
            aside.rest.clear();
            aside.autoplay = None;
            aside.unshuffled = None;
        }
    }

    /// Where the queued song still to come that `is` picks sits.
    pub fn find_queued(&self, is: impl Fn(&T) -> bool) -> Option<usize> {
        (self.index + 1..self.queued_end()).find(|&at| is(&self.items[at]))
    }

    /// Counts the `count` songs next as queued, as a session kept them.
    pub fn count_queued(&mut self, count: usize) {
        self.end = (self.index + 1 + count).min(self.items.len());
    }

    /// Where autoplay's songs begin, for a session to keep. Tonearm DJ's
    /// queue is kept without them.
    pub fn kept_autoplay(&self) -> Option<usize> {
        self.autoplay.filter(|_| !self.dj).map(|_| self.autoplay_start())
    }

    /// Counts the songs from `start` on as autoplay's, as a session kept them.
    pub fn count_autoplay(&mut self, start: Option<usize>) {
        self.autoplay = start.filter(|start| *start <= self.items.len());
    }

    /// Counts the songs to come as queued again, up to the last that `added`
    /// says somebody queued: a restart puts them back as part of the list.
    pub fn requeue(&mut self, added: impl Fn(&T) -> bool) {
        let next = (self.index + 1).min(self.items.len());
        if let Some(last) = self.items[next..].iter().rposition(added) {
            self.end = self.queued_end().max(next + last + 1);
        }
    }

    /// Where the song that was at `was` is now, others having come and gone
    /// around it: the nearest one `is` picks, never the one playing.
    pub fn moved_to(&self, was: usize, is: impl Fn(&T) -> bool) -> Option<usize> {
        (0..self.items.len()).filter(|&at| at != self.index && is(&self.items[at])).min_by_key(|at| at.abs_diff(was))
    }

    /// How many songs the user queued are still to come, right after the
    /// song playing: the queue view's "Next in queue".
    pub fn queued(&self) -> usize {
        self.queued_end() - self.queued_start()
    }

    /// How many songs play before the rest of the list: the queued ones, and
    /// Tonearm DJ's leading into them. What `count_queued` takes elsewhere.
    pub fn ahead(&self) -> usize {
        self.queued_end().saturating_sub(self.index + 1)
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// The songs the user queued that are still to come.
    pub fn queued_items(&self) -> &[T] {
        &self.items[self.queued_start()..self.queued_end()]
    }

    /// Makes the song at `at`, further on in the list, the last of the ones
    /// the user queued.
    pub fn queue_up(&mut self, at: usize) {
        let end = self.queued_end();
        if at < end || at >= self.items.len() {
            return;
        }
        self.move_item(at, end);
        self.end = end + 1;
        self.autoplay = self.autoplay.map(|a| a.max(end + 1));
    }

    /// Puts the songs the user queued in `order`, their places now.
    pub fn order_queued(&mut self, order: &[usize]) {
        let (start, end) = (self.queued_start(), self.queued_end());
        if start >= end || order.len() != end - start {
            return;
        }
        let mut songs: Vec<Option<T>> = self.items.drain(start..end).map(Some).collect();
        let ordered: Vec<T> = order.iter().filter_map(|&at| songs.get_mut(at)?.take()).collect();
        self.items.splice(start..start, ordered);
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn current(&self) -> Option<&T> {
        self.items.get(self.index)
    }

    /// Adds `items` at the end, as more of the list is found. The song
    /// playing stays where it is.
    pub fn extend(&mut self, items: impl IntoIterator<Item = T>) {
        self.items.extend(items);
    }

    /// Adds autoplay's songs at the end: a radio found for the last song, to
    /// keep the music going after the list.
    pub fn extend_autoplay(&mut self, items: impl IntoIterator<Item = T>) {
        let start = self.autoplay.unwrap_or(self.items.len());
        self.autoplay = Some(start);
        self.items.extend(items);
    }

    /// Where autoplay's songs begin: the end, before it has added any.
    pub fn autoplay_start(&self) -> usize {
        self.autoplay.unwrap_or(self.items.len()).clamp(self.queued_end(), self.items.len())
    }

    /// Whether it plays autoplay's songs, the list it was given being over.
    pub fn past_list(&self) -> bool {
        self.autoplay.is_some() && self.index() >= self.autoplay_start()
    }

    /// Whether the user chose the song at `at`: queued it, or played the
    /// list it is from. Not one autoplay added or Tonearm DJ picked.
    pub fn chosen(&self, at: usize) -> bool {
        let queued = at >= self.queued_start() && at < self.queued_end();
        queued || (!self.dj && at < self.autoplay.unwrap_or(self.items.len()))
    }

    /// Whether nothing the user chose is still to come: what follows is
    /// autoplay's, Tonearm DJ's or the queue over again.
    pub fn on_last_chosen(&self) -> bool {
        self.repeat == Repeat::One || (self.queued() == 0 && !self.chosen(self.index + 1))
    }

    /// Whether autoplay should add the last song's radio now: repeat is off
    /// and fewer than [`AUTOPLAY_AHEAD`] songs are still to come.
    pub fn wants_autoplay(&self) -> bool {
        !self.dj && self.repeat == Repeat::Off && !self.items.is_empty() && self.items.len() - (self.index + 1) < AUTOPLAY_AHEAD
    }

    /// What is still to come, in its parts and their places, in order; a
    /// part with nothing in it is left out.
    pub fn parts(&self) -> Vec<(Part, std::ops::Range<usize>)> {
        let (queued, autoplay) = (self.queued_end(), self.autoplay_start());
        let next = self.index + 1;
        if self.led {
            return vec![(Part::Dj, next..next + 1), (Part::Queued, next + 1..queued)];
        }
        let after = if self.dj {
            [(Part::Dj, queued..self.items.len()), (Part::List, 0..0)]
        } else {
            [(Part::List, queued..autoplay), (Part::Autoplay, autoplay..self.items.len())]
        };
        std::iter::once((Part::Queued, next.min(queued)..queued))
            .chain(after)
            .filter(|(part, places)| *part == Part::Dj || !places.is_empty())
            .collect()
    }

    /// A song went in (`added`) at `at`, or came out from there: autoplay's
    /// songs begin a place later or earlier if it was before them. One put in
    /// right where they begin goes before them.
    fn shift_autoplay(&mut self, at: usize, added: bool) {
        if let Some(a) = self.autoplay.as_mut() {
            if added && at <= *a {
                *a += 1;
            } else if !added && at < *a {
                *a -= 1;
            }
        }
    }

    /// Puts `item` in at `at`, or the end if that is past it. The song
    /// playing stays the one playing; one put among the songs the user
    /// queued counts as one of them.
    pub fn insert(&mut self, at: usize, item: T) {
        // Put before the song it leads into, a lead leads nowhere.
        if at == self.index + 1 {
            self.drop_lead();
        }
        let at = at.min(self.items.len());
        let end = self.queued_end();
        if !self.items.is_empty() && at <= self.index {
            self.index += 1;
        }
        self.end = if at < end { end + 1 } else { end };
        self.shift_autoplay(at, true);
        self.items.insert(at, item);
    }

    /// Makes `index` the song playing. Ignored past the end. Songs the
    /// user queued that it skips past count as played.
    pub fn go(&mut self, index: usize) {
        if index < self.items.len() {
            if index < self.index {
                self.drop_lead();
            }
            self.led &= index == self.index;
            // Going back, or round again, queues nothing.
            self.end = if index < self.index && self.queued() == 0 { index + 1 } else { self.queued_end().max(index + 1) };
            self.index = index;
        }
    }

    /// Puts `item` right after the song playing, as the desktop's Play
    /// next: a song already in the queue moves up rather than appearing
    /// twice. `same` tells whether a queued song is this one.
    pub fn play_next(&mut self, item: T, same: impl Fn(&T) -> bool) -> Added {
        if self.items.is_empty() {
            self.set(vec![item], 0);
            return Added::Started;
        }
        if self.items.get(self.index).is_some_and(&same) {
            return Added::Playing;
        }
        if self.items.get(self.index + 1).is_some_and(&same) {
            // Next already, now as one the user queued.
            self.led = false;
            self.end = self.queued_end().max(self.index + 2);
            return Added::AlreadyNext;
        }
        self.take_away(&same);
        let at = (self.index + 1).min(self.items.len());
        self.insert(at, item);
        // First of the songs the user queued, even when there were none.
        self.end = self.end.max(at + 1);
        Added::Added
    }

    /// Add to queue: after the other songs the user queued, before the
    /// rest of the list. A song further on in the list moves up into them;
    /// one queued already stays where it is.
    pub fn add(&mut self, item: T, same: impl Fn(&T) -> bool) -> Added {
        self.add_where(item, same, |_, queued| queued.len())
    }

    /// Add to queue at a place of its own among the songs the user queued:
    /// `place` gives it from the song playing and those songs.
    pub fn add_where(&mut self, item: T, same: impl Fn(&T) -> bool, place: impl FnOnce(Option<&T>, &[T]) -> usize) -> Added {
        if self.items.is_empty() {
            self.set(vec![item], 0);
            return Added::Started;
        }
        if self.current().is_some_and(&same) {
            return Added::Playing;
        }
        let end = self.queued_end();
        if self.items[self.queued_start()..end].iter().any(&same) {
            return Added::AlreadyQueued;
        }
        self.take_away(&same);
        let at = (self.queued_start() + place(self.current(), self.queued_items())).min(self.queued_end());
        self.insert(at, item);
        // Put at the end of the user's songs, it is one of them.
        self.end = self.end.max(at + 1);
        Added::Added
    }

    /// Puts `item` in at `at`, as a song dropped there. One already in the
    /// queue moves there instead of showing twice.
    pub fn put_at(&mut self, at: usize, item: T, same: impl Fn(&T) -> bool) -> Added {
        if self.items.is_empty() {
            self.set(vec![item], 0);
            return Added::Started;
        }
        if self.current().is_some_and(&same) {
            return Added::Playing;
        }
        match self.items.iter().position(&same) {
            Some(from) => self.move_item(from, if from < at { at - 1 } else { at }),
            None => self.insert(at, item),
        }
        Added::Added
    }

    /// Takes out the song `same` picks out, other than the one playing,
    /// so that it can go back in elsewhere without showing twice.
    fn take_away(&mut self, same: impl Fn(&T) -> bool) {
        let Some(at) = self.items.iter().enumerate().position(|(i, s)| i != self.index && same(s)) else {
            return;
        };
        let end = self.queued_end();
        self.led &= at != self.index + 1;
        self.items.remove(at);
        self.shift_autoplay(at, false);
        if at < self.index {
            self.index -= 1;
        }
        if at < end {
            self.end = end - 1;
        }
        self.check_lead();
    }

    /// Takes the song at `at` out of the queue: Remove from queue. Never the
    /// song playing. With shuffle on it goes from the order put back after
    /// too (`same` finds it there). Whether it went.
    pub fn remove(&mut self, at: usize, same: impl Fn(&T, &T) -> bool) -> bool {
        self.pull_out(at, same).is_some()
    }

    /// As `remove`, giving what `put_back` needs.
    pub fn pull_out(&mut self, at: usize, same: impl Fn(&T, &T) -> bool) -> Option<Taken<T>> {
        if at >= self.items.len() || at == self.index {
            return None;
        }
        let end = self.queued_end();
        let played = at < self.index;
        let queued = !played && at < end;
        let autoplay = at >= self.autoplay_start();
        self.led &= at != self.index + 1;
        let gone = self.items.remove(at);
        self.shift_autoplay(at, false);
        let mut unshuffled = None;
        if let Some(order) = self.unshuffled.as_mut() {
            unshuffled = order.iter().position(|s| same(s, &gone));
            if let Some(i) = unshuffled {
                order.remove(i);
            }
        }
        if at < self.index {
            self.index -= 1;
        }
        if at < end {
            self.end = end - 1;
        }
        self.check_lead();
        Some(Taken { song: gone, at, played, queued, autoplay, unshuffled })
    }

    /// Undoes `pull_out`: the song goes back to its place, or right after the
    /// song playing once that has got past it, among the songs the user
    /// queued if it was one.
    pub fn put_back(&mut self, taken: Taken<T>)
    where
        T: Clone,
    {
        let Taken { song, at, played, queued, autoplay, unshuffled } = taken;
        if let (Some(order), Some(i)) = (self.unshuffled.as_mut(), unshuffled) {
            order.insert(i.min(order.len()), song.clone());
        }
        if played {
            return self.insert(at.min(self.index), song);
        }
        // After a pick that leads into the queued ones.
        let first = (self.index + 1 + usize::from(self.led)).min(self.items.len());
        let end = self.queued_end();
        let at = if queued { at.clamp(first, end.max(first)) } else { at.clamp(end.max(first), self.items.len()) };
        let begins = self.autoplay;
        self.insert(at, song);
        if queued {
            self.end = end.max(first) + 1;
        }
        // The first of autoplay's songs is one of them still.
        if autoplay && begins == Some(at) {
            self.autoplay = begins;
        }
    }

    /// Moves the song at `from` to `to`, the rest closing up behind it. The
    /// song playing stays the one playing, wherever it ends up. A song
    /// dragged among the ones the user queued becomes one of them, and one
    /// dragged out of them one of the list's.
    pub fn move_item(&mut self, mut from: usize, mut to: usize) {
        let len = self.items.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let lead = self.index + 1;
        if self.led && from == lead {
            return;
        }
        // Moved to before the song it leads into, a lead leads nowhere.
        if self.led && (from < lead || to <= lead) {
            self.drop_lead();
            from -= usize::from(from > lead);
            to -= usize::from(to > lead);
            if from == to {
                return;
            }
        }
        let mut end = self.queued_end();
        let was_queued = from > self.index && from < end;
        if from < end {
            end -= 1;
        }
        if to < end || (to == end && was_queued) {
            end += 1;
        }
        self.end = end;
        // Dragged into autoplay's songs, it becomes one of them, and out of
        // them, one of the list's.
        if let Some(a) = self.autoplay.as_mut() {
            let was_autoplay = from >= *a;
            if !was_autoplay {
                *a -= 1;
            }
            if to < *a || (to == *a && !was_autoplay) {
                *a += 1;
            }
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        let index = self.index;
        self.index = if from == index {
            to
        } else if from < index && to >= index {
            index - 1
        } else if from > index && to <= index {
            index + 1
        } else {
            index
        };
        self.check_lead();
    }

    /// The next button.
    pub fn next(&self) -> Step {
        self.after(self.index)
    }

    /// The next button, pressed while the song at `index` is on its way in.
    pub fn after(&self, index: usize) -> Step {
        let next = index + 1;
        if next < self.items.len() {
            Step::Play(next)
        } else if self.repeat != Repeat::Off && !self.items.is_empty() {
            Step::Play(0)
        } else {
            Step::Stop
        }
    }

    /// The previous button, `position_ms` into the song playing.
    pub fn previous(&self, position_ms: u64) -> Step {
        let wrap = self.index == 0 && self.repeat != Repeat::Off && self.items.len() > 1;
        if position_ms > RESTART_AFTER_MS || (self.index == 0 && !wrap) {
            Step::Restart
        } else if wrap {
            Step::Play(self.items.len() - 1)
        } else {
            Step::Play(self.index - 1)
        }
    }

    /// The place of the song the playing one runs into at its end, when
    /// that can be a crossfade or a gapless start: never under repeat one,
    /// where the song plays again, nor into itself.
    pub fn follows(&self) -> Option<usize> {
        if self.repeat == Repeat::One {
            return None;
        }
        match self.next() {
            Step::Play(next) if next != self.index => Some(next),
            _ => None,
        }
    }

    /// The song playing has run out.
    pub fn ended(&self) -> Step {
        if self.repeat == Repeat::One && self.current().is_some() {
            Step::Restart
        } else {
            self.next()
        }
    }
}

/// `items` in a random order, for shuffle. A small xorshift seeded from the
/// clock: good enough to mix a queue, with no crate for it.
pub fn shuffled<T>(mut items: Vec<T>) -> Vec<T> {
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
        | 1;
    for i in (1..items.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        items.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    items
}

/// A song's line in the queue: who it is by, then how long it is.
pub fn line(artist: &str, duration: &str) -> String {
    [artist.trim(), duration.trim()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" • ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_line_leaves_out_what_is_not_known() {
        assert_eq!(line("Shelly", "3:49"), "Shelly • 3:49");
        assert_eq!(line("Shelly", ""), "Shelly");
        assert_eq!(line("", "3:49"), "3:49");
    }

    #[test]
    fn what_is_to_come_is_in_parts_the_queued_the_list_and_autoplay() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3], 0);
        assert!(q.wants_autoplay());
        q.extend_autoplay([7, 8]);
        q.add(9, |i| *i == 9);
        assert_eq!(q.items(), &[1, 9, 2, 3, 7, 8][..]);
        assert_eq!(q.parts(), vec![(Part::Queued, 1..2), (Part::List, 2..4), (Part::Autoplay, 4..6)]);
        // More found for the list goes on autoplay's end; more autoplay too.
        q.extend_autoplay([10]);
        assert_eq!(q.autoplay_start(), 4);
        // Taken out before autoplay's songs, they begin a place earlier.
        assert!(q.remove(2, |a, b| a == b));
        assert_eq!(q.autoplay_start(), 3);
        // Dragged out of them, a song is one of the list's.
        q.move_item(4, 2);
        assert_eq!(q.items(), &[1, 9, 8, 3, 7, 10][..]);
        assert_eq!(q.autoplay_start(), 4);
        // On autoplay's own songs, the list has run out.
        q.go(4);
        assert_eq!(q.parts(), vec![(Part::Autoplay, 5..6)]);
        // A new list has none.
        q.set(vec![1], 0);
        assert_eq!(q.parts(), vec![]);
    }

    #[test]
    fn repeating_the_list_leaves_autoplays_songs_out() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2], 1);
        q.extend_autoplay([3, 4]);
        q.set_repeat(Repeat::All);
        assert_eq!((q.items(), q.next()), (&[1, 2][..], Step::Play(0)));
        // Off again, autoplay can add them again.
        q.set_repeat(Repeat::Off);
        assert!(q.wants_autoplay());
        q.extend_autoplay([3, 4]);
        assert_eq!(q.autoplay_start(), 2);
        // On one of autoplay's own songs, the whole queue repeats.
        q.go(2);
        q.set_repeat(Repeat::All);
        assert_eq!(q.items(), [1, 2, 3, 4]);
    }

    #[test]
    fn autoplay_and_the_dj_choose_their_own_songs() {
        let mut q: Queue<i32> = Queue::default();
        q.set(vec![1, 2], 0);
        q.extend_autoplay([3, 4]);
        assert_eq!([0, 1, 2, 3].map(|at| q.chosen(at)), [true, true, false, false]);
        // On one of autoplay's, with a song queued after it.
        q.go(2);
        q.add(5, |s| *s == 5);
        assert_eq!([2, 3, 4].map(|at| q.chosen(at)), [false, true, false]);
        q.start_dj();
        assert!(!q.chosen(2));
    }

    #[test]
    fn a_restart_can_count_the_queued_songs_again() {
        let mut q: Queue<i32> = Queue::default();
        q.restore(vec![1, 2, 3, 4, 5], 0, false);
        q.requeue(|_| false);
        assert_eq!(q.queued(), 0);
        // Up to the last one somebody queued, with those between.
        q.requeue(|s| *s == 2 || *s == 4);
        assert_eq!(q.queued_items(), [2, 3, 4]);
        // The song playing is not to come.
        q.restore(vec![1, 2], 1, false);
        q.requeue(|_| true);
        assert_eq!(q.queued(), 0);
    }

    #[test]
    fn a_dj_picks_after_the_songs_queued() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3], 1);
        q.add(9, |i| *i == 9);
        q.start_dj();
        assert_eq!(q.items(), &[1, 2, 9][..]);
        assert!(q.wants_pick() && !q.wants_autoplay());
        assert_eq!(q.parts(), vec![(Part::Queued, 2..3), (Part::Dj, 3..3)]);
        q.extend([20]);
        assert!(!q.wants_pick());
        // One more queued goes before the pick, which is picked again.
        q.add(10, |i| *i == 10);
        assert_eq!(q.items(), &[1, 2, 9, 10, 20][..]);
        assert_eq!(q.take_picks(), vec![20]);
        assert!(q.wants_pick());
        // Its last pick playing, the next is wanted.
        q.extend([21]);
        q.go(4);
        assert!(q.wants_pick());
        // Put back after a restart, the songs queued are still to come.
        q.add(11, |i| *i == 11);
        q.extend([22]);
        let (kept, index) = (q.kept(|a, b| a == b), q.index());
        q.restore(kept, index, false);
        q.resume_dj();
        assert_eq!(q.items(), &[1, 2, 9, 10, 21, 11][..]);
        assert_eq!(q.parts(), vec![(Part::Queued, 5..6), (Part::Dj, 6..6)]);
        // A list played ends it.
        q.set(vec![1, 2], 0);
        assert!(!q.dj() && q.take_picks().is_empty());
    }

    #[test]
    fn a_lead_is_the_djs_and_comes_before_the_songs_queued() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1], 0);
        q.start_dj();
        q.lead(20);
        assert!(!q.led(), "nothing to lead into");
        q.add(9, |i| *i == 9);
        q.lead(20);
        assert_eq!((q.items(), q.queued_items()), (&[1, 20, 9][..], &[9][..]));
        assert_eq!((q.queued(), q.ahead(), Queue::<u32>::default().ahead()), (1, 2, 0));
        assert_eq!(q.parts(), vec![(Part::Dj, 1..2), (Part::Queued, 2..3)]);
        assert_eq!([1, 2].map(|at| q.chosen(at)), [false, true]);
        assert_eq!(q.kept(|a, b| a == b), [1, 9]);
        // Songs added go after it, and an order given leaves it be.
        q.add_where(10, |i| *i == 10, |_, queued| {
            assert_eq!(queued, [9]);
            0
        });
        assert_eq!(q.items(), [1, 20, 10, 9]);
        q.order_queued(&[1, 0]);
        assert_eq!(q.items(), [1, 20, 9, 10]);
        // Playing, it is over, and the queued songs are next.
        q.go(1);
        assert!(!q.led());
        assert_eq!((q.queued_items(), q.queued()), (&[9, 10][..], 2));
    }

    #[test]
    fn a_lead_goes_when_it_leads_nowhere() {
        let led = || {
            let mut q: Queue<u32> = Queue::default();
            q.set(vec![0, 1], 1);
            q.start_dj();
            q.add(9, |i| *i == 9);
            q.add(10, |i| *i == 10);
            q.lead(20);
            q
        };
        let same = |a: &u32, b: &u32| a == b;
        // Something put, or dragged, right after the song playing.
        let mut q = led();
        q.play_next(7, |i| *i == 7);
        assert_eq!((q.items(), q.led(), q.queued()), (&[0, 1, 7, 9, 10][..], false, 3));
        let mut q = led();
        q.move_item(4, 2);
        assert_eq!((q.items(), q.led(), q.queued()), (&[0, 1, 10, 9][..], false, 2));
        let mut q = led();
        q.go(0);
        assert_eq!((q.items(), q.led()), (&[0, 1, 9, 10][..], false));
        // Dragged among the queued songs behind it, it stays.
        let mut q = led();
        q.move_item(3, 4);
        assert_eq!((q.items(), q.led(), q.queued()), (&[0, 1, 20, 10, 9][..], true, 2));
        // The songs queued taken out: a pick as any other.
        assert!(q.remove(4, same) && q.led());
        assert!(q.remove(3, same));
        assert_eq!((q.items(), q.led(), q.queued()), (&[0, 1, 20][..], false, 0));
        assert_eq!(q.parts(), vec![(Part::Dj, 2..3)]);
        // Asked for by somebody, it is theirs.
        let mut q = led();
        assert_eq!(q.add(20, |i| *i == 20), Added::Added);
        assert_eq!((q.items(), q.led(), q.queued()), (&[0, 1, 9, 10, 20][..], false, 3));
        let mut q = led();
        assert_eq!(q.play_next(20, |i| *i == 20), Added::AlreadyNext);
        assert_eq!((q.led(), q.queued()), (false, 3));
        assert_eq!(led().take_picks(), [20]);
    }

    #[test]
    fn party_dj_puts_the_list_aside_and_back() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3, 4], 0);
        q.set_repeat(Repeat::All);
        q.extend_autoplay([5, 6]);
        q.add(9, |i| *i == 9);
        q.start_party_dj(false);
        assert_eq!((q.items(), q.repeat), (&[1, 9][..], Repeat::Off));
        assert!(q.dj() && q.party_dj());
        // 3 is asked for, and heard, meanwhile; the DJ plays 20.
        q.lead(20);
        q.add(3, |i| *i == 3);
        q.go(3);
        q.extend([21]);
        q.add(10, |i| *i == 10);
        assert!(q.end_party_dj(same));
        assert_eq!(q.items(), [1, 20, 9, 3, 10, 2, 4, 5, 6]);
        assert_eq!((q.current(), q.queued(), q.repeat), (Some(&3), 1, Repeat::All));
        assert_eq!(q.parts(), vec![(Part::Queued, 4..5), (Part::List, 5..7), (Part::Autoplay, 7..9)]);
        assert!(!q.dj() && !q.end_party_dj(same));
    }

    #[test]
    fn a_session_keeps_the_list_party_dj_put_aside() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3], 0);
        q.set_repeat(Repeat::All);
        q.start_party_dj(false);
        q.add(3, |i| *i == 3);
        q.lead(20);
        assert!(q.lent());
        assert_eq!((q.kept(same), q.queued(), q.kept_repeat()), (vec![1, 3, 2], 1, Repeat::All));
        // The Party still on, it goes aside again; over, the list plays on.
        let (kept, queued) = (q.kept(same), q.queued());
        q.restore(kept, 0, false);
        q.count_queued(queued);
        assert!(!q.dj());
        q.start_party_dj(true);
        assert_eq!(q.items(), [1, 3]);
        assert!(q.end_party_dj(same));
        assert_eq!(q.items(), [1, 3, 2]);
        // A set of the host's own is kept as one.
        q.start_dj();
        q.start_party_dj(false);
        assert!(!q.lent());
    }

    #[test]
    fn party_dj_gives_shuffle_its_order_back() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.set((0..9).collect(), 0);
        q.set_shuffle(true, same);
        q.start_party_dj(false);
        q.add(20, |i| *i == 20);
        q.end_party_dj(same);
        q.set_shuffle(false, same);
        assert_eq!(q.items(), [0, 20, 1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn tonearm_dj_already_playing_plays_on_after_party_dj() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1], 0);
        q.start_dj();
        q.start_party_dj(false);
        assert!(q.party_dj() && !q.end_party_dj(same));
        assert!(q.dj() && !q.party_dj());
        // Put back after a restart, it was Party DJ's.
        q.start_party_dj(true);
        assert!(q.end_party_dj(same) && q.wants_autoplay());
        // A new list ends it all.
        q.start_party_dj(false);
        q.set(vec![4, 5], 0);
        assert!(!q.party_dj() && !q.dj());
    }

    #[test]
    fn autoplay_waits_until_fewer_than_ten_are_to_come() {
        let mut q: Queue<usize> = Queue::default();
        q.set((0..20).collect(), 9);
        assert!(!q.wants_autoplay());
        q.go(10);
        assert!(q.wants_autoplay());
        q.repeat = Repeat::All;
        assert!(!q.wants_autoplay());
    }

    #[test]
    fn a_list_sorted_while_it_plays_carries_on_in_its_new_order() {
        let key = |i: &u32| i.to_string();
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![5, 3, 1, 4, 2], 1);
        q.add(9, |i| *i == 9);
        q.extend_autoplay([1, 8]);
        q.follow_order(&[1, 2, 3, 4, 5], key);
        assert_eq!(q.items(), &[1, 2, 3, 9, 4, 5, 1, 8][..]);
        assert_eq!((q.current(), q.queued(), q.autoplay_start()), (Some(&3), 1, 6));
        // On a song queued by hand, each side is sorted on its own.
        q.go(3);
        q.follow_order(&[5, 4, 3, 2, 1], key);
        assert_eq!(q.items(), &[3, 2, 1, 9, 5, 4, 1, 8][..]);
        // Once autoplay plays, the list is over.
        q.go(6);
        q.follow_order(&[1, 2, 3, 4, 5], key);
        assert_eq!(q.items(), &[3, 2, 1, 9, 5, 4, 1, 8][..]);
        // A song twice in the list keeps both places, and one the order
        // hasn't got yet stays on its side.
        q.set(vec![1, 2, 1, 7], 0);
        q.follow_order(&[1, 1, 2], key);
        assert_eq!((q.items(), q.index()), (&[1, 1, 2, 7][..], 0));
    }

    #[test]
    fn a_list_sorted_while_shuffled_has_its_new_order_when_shuffle_ends() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![5, 3, 1, 4, 2], 1);
        q.set_shuffle(true, same);
        let shuffled = q.items().to_vec();
        q.follow_order(&[1, 2, 3, 4, 5], |i| i.to_string());
        assert_eq!(q.items(), shuffled);
        q.set_shuffle(false, same);
        assert_eq!((q.items(), q.current()), (&[1, 2, 3, 4, 5][..], Some(&3)));
    }

    #[test]
    fn a_song_comes_out_of_the_queue() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3, 4], 1);
        q.add(9, |i| *i == 9);
        assert_eq!(q.items(), &[1, 2, 9, 3, 4][..]);
        assert_eq!(q.queued(), 1);
        // Never the song playing.
        assert!(!q.remove(1, |a, b| a == b));
        // The one queued by hand: none left queued.
        assert!(q.remove(2, |a, b| a == b));
        assert_eq!((q.items(), q.queued()), (&[1, 2, 3, 4][..], 0));
        // One already played: the song playing stays the one playing.
        assert!(q.remove(0, |a, b| a == b));
        assert_eq!((q.items(), q.current()), (&[2, 3, 4][..], Some(&2)));
        // Shuffled, it is gone from the order put back too.
        q.set_shuffle(true, |a, b| a == b);
        let at = q.items().iter().position(|i| *i == 4).unwrap();
        assert!(q.remove(at, |a, b| a == b));
        q.set_shuffle(false, |a, b| a == b);
        assert_eq!(q.items(), &[2, 3][..]);
    }

    #[test]
    fn a_video_swaps_for_its_song_in_both_orders() {
        let mut q: Queue<u32> = Queue::default();
        q.set_shuffle(true, |a, b| a == b);
        q.start(vec![1, 2, 3], 0);
        let at = q.items().iter().position(|i| *i == 2).unwrap();
        assert!(q.swap_at(at, |i| *i == 2, 20));
        assert_eq!(q.items()[at], 20);
        q.set_shuffle(false, |a, b| a == b);
        assert_eq!(q.items(), &[1, 20, 3][..]);
        // Moved on meanwhile: left alone.
        assert!(!q.swap_at(0, |i| *i == 2, 21));
        assert_eq!(q.items()[0], 1);
    }

    #[test]
    fn found_songs_go_after_the_ones_queued_and_into_the_old_order() {
        let mut q: Queue<u32> = Queue::default();
        q.set_shuffle(true, |a, b| a == b);
        q.start(vec![1, 2, 3], 0);
        assert!(q.has_order());
        q.add(9, |s| *s == 9);
        // Always the last place it may take: after 9, the song queued.
        q.shuffle_in([4, 2, 5], |a, b| a == b, |n| n - 1);
        assert_eq!(q.items().len(), 6, "2 is in already");
        assert_eq!(q.items()[0], 1);
        assert_eq!(q.items()[1], 9);
        assert_eq!(q.queued(), 1);
        // The first place it may take: still after 9.
        q.shuffle_in([6], |a, b| a == b, |_| 0);
        assert_eq!(q.items()[2], 6);
        // Shuffle off: the list's own order, the found songs at its end.
        q.set_shuffle(false, |a, b| a == b);
        assert_eq!(q.items(), &[1, 9, 2, 3, 4, 5, 6][..]);
    }

    #[test]
    fn smart_picks_leave_out_songs_queued_or_repeated() {
        let mut q: Queue<u32> = Queue::default();
        q.set(vec![1, 2, 3], 0);
        let picks = q.smart_picks([2, 4, 4, 5], |a, b| a == b);
        assert_eq!(picks, vec![4, 5]);
        let many = q.smart_picks(10..100, |a, b| a == b);
        assert_eq!(many.len(), SMART_MOST);
    }

    #[test]
    fn replace_keeps_the_order_given() {
        let mut q: Queue<u32> = Queue::default();
        q.set_shuffle(true, |a, b| a == b);
        q.replace(vec![1, 2, 3], 1);
        assert_eq!((q.items(), q.index()), (&[1, 2, 3][..], 1));
        assert!(q.shuffle() && !q.has_order());
    }

    #[test]
    fn a_song_taken_out_goes_back_where_it_was() {
        let same = |a: &u32, b: &u32| a == b;
        let mut q: Queue<u32> = Queue::default();
        q.start((0..6).collect(), 0);
        q.play_next(10, |s| *s == 10);
        q.play_next(11, |s| *s == 11);
        let before = (q.items().to_vec(), q.queued_end());
        for at in 1..q.items().len() {
            let taken = q.pull_out(at, same).unwrap();
            assert_ne!(q.items(), before.0);
            q.put_back(taken);
            assert_eq!((q.items().to_vec(), q.queued_end()), before, "the song at {at}");
        }
        assert!(q.pull_out(0, same).is_none(), "never the song playing");
        // The music moved past its place meanwhile: it is next.
        let taken = q.pull_out(4, same).unwrap();
        q.go(6);
        q.put_back(taken);
        assert_eq!(q.items()[7], 2);
        let before = (q.items().to_vec(), q.index());
        let taken = q.pull_out(3, same).unwrap();
        q.put_back(taken);
        assert_eq!((q.items().to_vec(), q.index()), before, "one played already");
        // Shuffled, it is in the order put back after too.
        q.set_shuffle(true, same);
        let taken = q.pull_out(2, same).unwrap();
        let song = taken.song;
        q.put_back(taken);
        assert_eq!(q.items()[2], song);
        q.set_shuffle(false, same);
        assert_eq!(q.items().iter().filter(|s| **s == song).count(), 1);
    }

    #[test]
    fn insert_keeps_the_song_playing() {
        let mut q: Queue<u32> = Queue::default();
        q.insert(5, 1);
        assert_eq!((q.items(), q.index()), (&[1][..], 0));
        q.insert(0, 0);
        assert_eq!((q.items(), q.index()), (&[0, 1][..], 1));
        q.insert(9, 3);
        q.insert(2, 2);
        assert_eq!((q.items(), q.index()), (&[0, 1, 2, 3][..], 1));
    }

    #[test]
    fn smart_shuffle_mixes_in_and_takes_out() {
        let mut q: Queue<u32> = Queue::default();
        q.start((0..8).collect(), 1);
        q.set_shuffle(true, |a, b| a == b);
        q.set_smart(true);
        assert!(q.smart());
        q.go(1);
        let order: Vec<u32> = q.items().to_vec();
        q.mix_in([100, 101]);
        // One after every three still to come.
        assert_eq!(q.items()[5], 100);
        assert_eq!(q.items()[9], 101);
        assert!(q.take_out(|&s| s >= 100));
        assert_eq!(q.items(), &order[..]);
        q.set_shuffle(false, |a, b| a == b);
        assert!(!q.smart());
    }

    #[test]
    fn shuffle_keeps_the_song_playing_and_comes_back() {
        let mut q = queue(20, 3, Repeat::Off);
        q.set_shuffle(true, |a, b| a == b);
        assert_eq!(&q.items()[..4], &[0, 1, 2, 3]);
        assert_eq!(q.current(), Some(&3));
        // Of the songs added while shuffled, one gone past doesn't come back,
        // and one waiting stays next.
        q.add(98, |&s| s == 98);
        q.go(10);
        q.add(99, |&s| s == 99);
        let playing = *q.current().unwrap();
        q.set_shuffle(false, |a, b| a == b);
        let mut expected: Vec<usize> = (0..20).collect();
        expected.insert(playing + 1, 99);
        assert_eq!(q.items(), &expected[..]);
        assert_eq!(q.current(), Some(&playing));
        // A new list with shuffle on starts at the song picked.
        q.set_shuffle(true, |a, b| a == b);
        q.start((0..10).collect(), 6);
        assert_eq!(q.current(), Some(&6));
        assert_eq!(q.index(), 0);
    }

    #[test]
    fn a_hosts_new_list_keeps_the_queued_songs_next() {
        let same = |a: &usize, b: &usize| a == b;
        let mut queue = queue(5, 1, Repeat::Off);
        queue.add(50, |i| *i == 50);
        queue.add(21, |i| *i == 21);
        queue.start_keeping(vec![20, 21, 22, 23], 0, false, false, same);
        assert_eq!((queue.items(), queue.index(), queue.queued()), (&[20, 50, 21, 22, 23][..], 0, 2));
        // The one picked was waiting: it plays, once.
        queue.start_keeping(vec![30, 50, 31], 1, false, false, same);
        assert_eq!((queue.items(), queue.index(), queue.queued()), (&[30, 50, 21, 31][..], 1, 1));
        // A mix played from its place keeps its pair together.
        queue.start_keeping(vec![40, 41, 42], 0, true, true, same);
        assert_eq!((queue.items(), queue.queued()), (&[40, 41, 21, 42][..], 2));
        // Tonearm DJ takes over with them still waiting.
        queue.start_keeping(vec![60], 0, false, false, same);
        queue.start_dj();
        assert_eq!(queue.items(), [60, 41, 21]);
    }

    #[test]
    fn going_back_or_round_again_queues_nothing() {
        let mut q = queue(3, 2, Repeat::All);
        assert_eq!(q.next(), Step::Play(0));
        q.go(0);
        q.add(9, |s| *s == 9);
        assert_eq!((q.items(), q.queued()), (&[0, 9, 1, 2][..], 1));
        let mut q = queue(3, 1, Repeat::Off);
        q.go(0);
        assert_eq!(q.queued(), 0);
    }

    #[test]
    fn shuffle_off_on_a_queued_song_keeps_the_list_to_come() {
        let same = |a: &usize, b: &usize| a == b;
        let mut q = queue(5, 0, Repeat::Off);
        q.set_shuffle(true, same);
        q.add(9, |s| *s == 9);
        q.go(1);
        q.set_shuffle(false, same);
        assert_eq!((q.items(), q.current()), (&[0, 9, 1, 2, 3, 4][..], Some(&9)));
    }

    #[test]
    fn a_suggested_song_somebody_queued_stays() {
        let mut q = queue(8, 0, Repeat::Off);
        q.set_shuffle(true, |a, b| a == b);
        q.set_smart(true);
        q.mix_in([100, 101]);
        q.add(100, |s| *s == 100);
        assert!(q.take_out(|s| *s >= 100));
        assert_eq!((q.queued_items(), q.items().len()), (&[100][..], 9));
    }

    #[test]
    fn a_song_picked_further_on_skips_nobodys_songs() {
        let mut q = queue(6, 0, Repeat::Off);
        for song in [50, 51, 52] {
            q.add(song, |s| *s == song);
        }
        let at = q.bring(3);
        q.go(at);
        assert_eq!((q.items(), q.current(), q.queued()), (&[0, 52, 50, 51, 1, 2, 3, 4, 5][..], Some(&52), 2));
        let at = q.bring(6);
        q.go(at);
        assert_eq!((q.items(), q.current(), q.queued()), (&[0, 52, 1, 2, 3, 50, 51, 4, 5][..], Some(&3), 2));
        // The next song, and one behind, are left where they are.
        assert_eq!((q.bring(5), q.bring(2)), (5, 2));
    }

    #[test]
    fn clearing_keeps_only_the_queued_songs_asked_for() {
        let mut q = queue(4, 1, Repeat::Off);
        for song in [50, 51] {
            q.add(song, |s| *s == song);
        }
        q.extend_autoplay([90]);
        q.clear(|s| *s == 51 || *s == 3);
        assert_eq!((q.items(), q.queued()), (&[0, 1, 51][..], 1));
        q.clear(|_| false);
        assert_eq!((q.items(), q.queued()), (&[0, 1][..], 0));
    }

    #[test]
    fn a_new_list_fills_in_behind_the_queued_songs() {
        let same = |a: &usize, b: &usize| a == b;
        let mut queue = queue(5, 1, Repeat::Off);
        queue.add(50, |i| *i == 50);
        queue.extend_autoplay(vec![9]);
        queue.fill_behind(vec![20, 50, 21, 1, 22], 0, same);
        assert_eq!((queue.items(), queue.queued()), (&[0, 1, 50, 21, 22][..], 1));
        assert_eq!(queue.autoplay_start(), queue.items().len());
        // Shuffled, the songs before the one picked play too, and the list's
        // own order comes back.
        queue.set_shuffle(true, same);
        queue.fill_behind(vec![30, 31, 32, 33], 2, same);
        assert_eq!(queue.items()[..3], [0, 1, 50]);
        assert_eq!(queue.items().len(), 7);
        queue.set_shuffle(false, same);
        assert_eq!(queue.items(), [0, 1, 50, 30, 31, 32, 33]);
        // Party DJ picks what comes after. A set of the host's own gives way.
        queue.start_party_dj(false);
        queue.extend([60]);
        queue.fill_behind(vec![70, 71], 0, same);
        assert_eq!(queue.items(), [0, 1, 50, 60]);
        queue.end_party_dj(same);
        queue.start_dj();
        queue.extend([61]);
        queue.fill_behind(vec![70, 71], 0, same);
        assert_eq!((queue.items(), queue.dj()), (&[0, 1, 50, 71][..], false));
    }

    #[test]
    fn shuffled_keeps_every_item() {
        let mut out = shuffled((0..50).collect::<Vec<_>>());
        out.sort();
        assert_eq!(out, (0..50).collect::<Vec<_>>());
    }

    fn queue(len: usize, index: usize, repeat: Repeat) -> Queue<usize> {
        let mut queue = Queue::default();
        queue.set((0..len).collect(), index);
        queue.repeat = repeat;
        queue
    }

    #[test]
    fn next_stops_at_the_end_unless_repeating() {
        assert_eq!(queue(3, 0, Repeat::Off).next(), Step::Play(1));
        assert_eq!(queue(3, 2, Repeat::Off).next(), Step::Stop);
        assert_eq!(queue(3, 2, Repeat::All).next(), Step::Play(0));
        assert_eq!(queue(0, 0, Repeat::All).next(), Step::Stop);
    }

    #[test]
    fn next_pressed_again_goes_past_the_song_opening() {
        assert_eq!(queue(4, 0, Repeat::Off).after(1), Step::Play(2));
        assert_eq!(queue(2, 0, Repeat::Off).after(1), Step::Stop);
        assert_eq!(queue(2, 0, Repeat::All).after(1), Step::Play(0));
    }

    #[test]
    fn tonearm_dj_never_wraps_round() {
        let mut q = queue(3, 0, Repeat::All);
        q.start_dj();
        assert_eq!(q.next(), Step::Stop);
        q.set_repeat(Repeat::One);
        assert_eq!(q.ended(), Step::Stop);
        // Repeat is the user's again once it stops.
        q.end_dj();
        q.set_repeat(Repeat::All);
        assert_eq!(q.next(), Step::Play(0));
    }

    #[test]
    fn previous_restarts_a_song_under_way() {
        assert_eq!(queue(3, 1, Repeat::Off).previous(500), Step::Play(0));
        assert_eq!(queue(3, 1, Repeat::Off).previous(4000), Step::Restart);
        assert_eq!(queue(3, 0, Repeat::Off).previous(500), Step::Restart);
        assert_eq!(queue(3, 0, Repeat::All).previous(500), Step::Play(2));
        assert_eq!(queue(1, 0, Repeat::All).previous(500), Step::Restart);
    }

    #[test]
    fn a_song_ending_moves_on_or_repeats() {
        assert_eq!(queue(3, 0, Repeat::Off).ended(), Step::Play(1));
        assert_eq!(queue(3, 2, Repeat::Off).ended(), Step::Stop);
        assert_eq!(queue(3, 1, Repeat::One).ended(), Step::Restart);
    }

    #[test]
    fn moving_keeps_the_song_playing() {
        // Playing 2; 4 moves up before it.
        let mut q = queue(5, 2, Repeat::Off);
        q.move_item(4, 1);
        assert_eq!(q.items(), &[0, 4, 1, 2, 3]);
        assert_eq!(q.current(), Some(&2));
        // 0 moves down past it.
        q.move_item(0, 4);
        assert_eq!(q.items(), &[4, 1, 2, 3, 0]);
        assert_eq!(q.current(), Some(&2));
        // The song playing itself moves.
        q.move_item(2, 3);
        assert_eq!(q.items(), &[4, 1, 3, 2, 0]);
        assert_eq!(q.current(), Some(&2));
        assert_eq!(q.index(), 3);
        // Out of range is ignored.
        q.move_item(9, 0);
        assert_eq!(q.items().len(), 5);
    }

    #[test]
    fn a_song_dropped_at_a_place_goes_there_once() {
        let mut q = queue(6, 1, Repeat::Off);
        assert_eq!(q.put_at(4, 9, |&s| s == 9), Added::Added);
        assert_eq!(q.items(), [0, 1, 2, 3, 9, 4, 5]);
        // In the queue already: it moves, down and up.
        assert_eq!(q.put_at(6, 2, |&s| s == 2), Added::Added);
        assert_eq!(q.items(), [0, 1, 3, 9, 4, 2, 5]);
        assert_eq!(q.put_at(2, 5, |&s| s == 5), Added::Added);
        assert_eq!(q.items(), [0, 1, 5, 3, 9, 4, 2]);
        assert_eq!(q.put_at(7, 0, |&s| s == 0), Added::Added);
        assert_eq!(q.items(), [1, 5, 3, 9, 4, 2, 0]);
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.put_at(3, 1, |&s| s == 1), Added::Playing);
    }

    #[test]
    fn a_song_is_followed_as_others_come_and_go() {
        let mut q = queue(5, 1, Repeat::Off);
        // 2 is on its way in as somebody puts 9 next.
        q.play_next(9, |&s| s == 9);
        assert_eq!(q.moved_to(2, |&s| s == 2), Some(3));
        // Of two copies the nearer, and never the one playing.
        q.extend([2, 1]);
        assert_eq!(q.moved_to(2, |&s| s == 2), Some(3));
        assert_eq!(q.moved_to(2, |&s| s == 1), Some(7));
        assert_eq!(q.moved_to(2, |&s| s == 50), None);
    }

    #[test]
    fn play_next_goes_after_the_song_playing() {
        let mut q = queue(5, 1, Repeat::Off);
        assert_eq!(q.play_next(9, |&s| s == 9), Added::Added);
        assert_eq!(q.items(), &[0, 1, 9, 2, 3, 4]);
        // Already queued later: moves up instead of doubling.
        assert_eq!(q.play_next(4, |&s| s == 4), Added::Added);
        assert_eq!(q.items(), &[0, 1, 4, 9, 2, 3]);
        assert_eq!(q.current(), Some(&1));
        // Queued before the song playing: the playing one keeps its place.
        assert_eq!(q.play_next(0, |&s| s == 0), Added::Added);
        assert_eq!(q.items(), &[1, 0, 4, 9, 2, 3]);
        assert_eq!(q.current(), Some(&1));
        assert_eq!(q.play_next(0, |&s| s == 0), Added::AlreadyNext);
        assert_eq!(q.play_next(1, |&s| s == 1), Added::Playing);
        let mut empty = queue(0, 0, Repeat::Off);
        assert_eq!(empty.play_next(7, |&s| s == 7), Added::Started);
        assert_eq!(empty.current(), Some(&7));
    }

    #[test]
    fn add_goes_after_the_songs_queued_before_the_list() {
        let mut q = queue(5, 0, Repeat::Off);
        assert_eq!(q.add(10, |&s| s == 10), Added::Added);
        assert_eq!(q.add(11, |&s| s == 11), Added::Added);
        assert_eq!(q.items(), &[0, 10, 11, 1, 2, 3, 4]);
        assert_eq!(q.queued(), 2);
        // Play next goes ahead of them, and counts as queued.
        assert_eq!(q.play_next(12, |&s| s == 12), Added::Added);
        assert_eq!(q.items(), &[0, 12, 10, 11, 1, 2, 3, 4]);
        assert_eq!(q.add(13, |&s| s == 13), Added::Added);
        assert_eq!(q.items(), &[0, 12, 10, 11, 13, 1, 2, 3, 4]);
        // Already queued: stays. Further on in the list: moves up.
        assert_eq!(q.add(10, |&s| s == 10), Added::AlreadyQueued);
        assert_eq!(q.add(3, |&s| s == 3), Added::Added);
        assert_eq!(q.items(), &[0, 12, 10, 11, 13, 3, 1, 2, 4]);
        assert_eq!(q.add(0, |&s| s == 0), Added::Playing);
        // Playing through them uses them up.
        q.go(2);
        assert_eq!(q.queued(), 3);
        q.go(6);
        assert_eq!(q.queued(), 0);
        assert_eq!(q.add(20, |&s| s == 20), Added::Added);
        assert_eq!(q.items(), &[0, 12, 10, 11, 13, 3, 1, 20, 2, 4]);
        // A new list has none.
        q.start(vec![1, 2, 3], 0);
        assert_eq!(q.queued(), 0);
        let mut empty = queue(0, 0, Repeat::Off);
        assert_eq!(empty.add(7, |&s| s == 7), Added::Started);
    }

    #[test]
    fn play_next_onto_an_empty_block_is_queued() {
        let mut q = queue(4, 1, Repeat::Off);
        q.play_next(9, |&s| s == 9);
        q.add(8, |&s| s == 8);
        assert_eq!(q.items(), &[0, 1, 9, 8, 2, 3]);
        // The song already next becomes queued by the user.
        let mut q = queue(4, 1, Repeat::Off);
        assert_eq!(q.play_next(2, |&s| s == 2), Added::AlreadyNext);
        q.add(8, |&s| s == 8);
        assert_eq!(q.items(), &[0, 1, 2, 8, 3]);
    }

    #[test]
    fn shuffle_and_smart_leave_the_queued_songs_next() {
        let mut q = queue(30, 0, Repeat::Off);
        q.add(100, |&s| s == 100);
        q.add(101, |&s| s == 101);
        q.set_shuffle(true, |a, b| a == b);
        assert_eq!(&q.items()[..3], &[0, 100, 101]);
        q.set_smart(true);
        q.mix_in([200]);
        assert_eq!(&q.items()[..3], &[0, 100, 101]);
        assert_eq!(q.items()[6], 200);
        assert!(q.take_out(|&s| s >= 200));
        assert_eq!(q.queued(), 2);
        q.set_shuffle(false, |a, b| a == b);
        let mut expected = vec![0, 100, 101];
        expected.extend(1..30);
        assert_eq!(q.items(), &expected[..]);
        assert_eq!(q.queued(), 2);
    }

    #[test]
    fn dragging_in_and_out_of_the_queued_songs() {
        let mut q = queue(5, 0, Repeat::Off);
        q.add(10, |&s| s == 10);
        q.add(11, |&s| s == 11);
        // [0, 10, 11, 1, 2, 3, 4]: 3 dragged among the queued.
        q.move_item(5, 2);
        assert_eq!(q.items(), &[0, 10, 3, 11, 1, 2, 4]);
        assert_eq!(q.queued(), 3);
        // 10 dragged out, past the list's first song.
        q.move_item(1, 4);
        assert_eq!(q.items(), &[0, 3, 11, 1, 10, 2, 4]);
        assert_eq!(q.queued(), 2);
        // 3 dragged to the edge of them stays queued.
        q.move_item(1, 2);
        assert_eq!(q.items(), &[0, 11, 3, 1, 10, 2, 4]);
        assert_eq!(q.queued(), 2);
    }

    #[test]
    fn set_keeps_the_index_in_range() {
        let mut q = queue(0, 0, Repeat::Off);
        q.set(vec![1, 2], 5);
        assert_eq!(q.index(), 1);
        q.go(9);
        assert_eq!(q.index(), 1);
    }
}
