//! A Party's modes (docs/party.md): how the queue decides whose song is
//! next. The host picks one at any time; it travels in the host's state.

use crate::dj::live;
use crate::queue::Queue;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Songs play in the order people add them.
    #[default]
    Normal,
    /// Nobody gets a second song before everyone waiting has had theirs.
    Turns,
    /// The most voted of the songs waiting plays next (`party_votes`).
    Voting,
    /// Turns, sung by whoever added each song (`party_karaoke`).
    Karaoke,
    /// Tonearm DJ plays for the Party, with the songs people add worked in,
    /// taking turns.
    Dj,
}

/// Who queued a song: a guest, as `party::owner` tells them apart, or None for
/// the host.
type Owner = Option<String>;

impl Mode {
    /// In the order the picker lists them.
    pub const ALL: [Mode; 5] = [Mode::Normal, Mode::Turns, Mode::Voting, Mode::Karaoke, Mode::Dj];

    pub fn names() -> Vec<String> {
        Self::ALL.iter().map(|m| m.name().to_string()).collect()
    }

    /// What each does, or why it can't be used here, under its name in the
    /// picker. Reads files.
    pub fn abouts() -> Vec<String> {
        Self::ALL.iter().map(|m| m.unavailable().unwrap_or(m.about()).to_string()).collect()
    }

    fn about(self) -> &'static str {
        match self {
            Mode::Normal => "Songs play in the order people add them.",
            Mode::Turns => "Everyone's next song gets a fair spot, the host's too.",
            Mode::Voting => "The most voted song plays next. Enough votes skip one.",
            Mode::Karaoke => "Whoever added a song sings it, with the vocals off.",
            Mode::Dj => "Tonearm DJ mixes for everyone, with your songs worked in.",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Normal => "Normal",
            Mode::Turns => "Take turns",
            Mode::Voting => "Voting",
            Mode::Karaoke => "Karaoke",
            Mode::Dj => "Party DJ",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Turns => "turns",
            Mode::Voting => "voting",
            Mode::Karaoke => "karaoke",
            Mode::Dj => "dj",
        }
    }

    pub fn from_id(id: &str) -> Option<Mode> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// The mode in a host's state. Normal from an older host, or for a mode
    /// newer than this app.
    pub fn of_state(state: &Value) -> Mode {
        Mode::said_in(state).unwrap_or_default()
    }

    /// As [`Mode::of_state`], None when the state doesn't say. The host's
    /// device playing now may be older than the one the mode was picked on,
    /// so such a state changes nothing.
    pub fn said_in(state: &Value) -> Option<Mode> {
        state["mode"].as_str().map(|id| Mode::from_id(id).unwrap_or_default())
    }

    /// Its place in the picker.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    pub fn at(index: usize) -> Mode {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Why this host can't use it, for them to read. Reads files.
    pub fn unavailable(self) -> Option<&'static str> {
        if self == Mode::Dj { live::unavailable() } else { None }
    }

    /// Whether nobody gets a second song before everyone waiting has had
    /// theirs.
    pub fn takes_turns(self) -> bool {
        matches!(self, Mode::Turns | Mode::Karaoke | Mode::Dj)
    }

    /// Whether guests may put a song next, play one at once or drag the
    /// queue, where the host lets them change what's playing.
    pub fn guests_reorder(self) -> bool {
        !self.takes_turns()
    }

    /// Whether a song picked to play, by the host or a guest who may change
    /// what's playing, joins the queue instead of starting at once.
    pub fn host_waits(self) -> bool {
        self.takes_turns() || self.by_votes()
    }

    /// Whether a song the host picks now waits: with nothing `on` there is
    /// no turn to wait for, unless the song up is a guest's, as after a
    /// restart. `playing` says whose that is.
    pub fn pick_waits(self, on: bool, playing: Owner) -> bool {
        self.host_waits() && (on || playing.is_some())
    }

    /// Whether the votes alone order the queue, so that nobody drags it or puts
    /// a song next, the host neither.
    pub fn by_votes(self) -> bool {
        self == Mode::Voting
    }

    /// Where Add to queue puts `who`'s song among the queued ones, for
    /// [`Queue::add_where`]. `owner` says who queued a song, and `batch`
    /// that the song is one of a whole list added at once.
    pub fn place<T>(self, who: Option<&str>, batch: bool, owner: impl Fn(&T) -> Owner) -> impl FnOnce(Option<&T>, &[T]) -> usize {
        let who = who.map(str::to_string);
        move |playing, queued| {
            let owners: Vec<Owner> = queued.iter().map(&owner).collect();
            if self.takes_turns() {
                turn_place(&playing.and_then(&owner), &owners, &who)
            } else if batch || self.by_votes() {
                owners.len()
            } else {
                before_batch(&owners, &who)
            }
        }
    }

    /// Puts the songs already queued in this mode's order, when the host
    /// switches to it.
    pub fn arrange<T>(self, queue: &mut Queue<T>, owner: impl Fn(&T) -> Owner) {
        if self.takes_turns() {
            let playing = queue.current().and_then(&owner);
            let queued: Vec<Owner> = queue.queued_items().iter().map(&owner).collect();
            queue.order_queued(&turn_order(&playing, &queued));
        }
    }
}

/// Where `who`'s next song goes among the `queued` ones: after their own
/// last song, before anyone gets a second one since it.
fn turn_place(playing: &Owner, queued: &[Owner], who: &Owner) -> usize {
    let start = queued.iter().rposition(|o| o == who).map_or(0, |last| last + 1);
    let mut had: Vec<&Owner> = Vec::new();
    if start == 0 && playing != who {
        had.push(playing);
    }
    for (at, owner) in queued.iter().enumerate().skip(start) {
        if had.contains(&owner) {
            return at;
        }
        had.push(owner);
    }
    queued.len()
}

/// This many songs in a row from one person are a batch, which others' songs
/// go ahead of.
const BATCH: usize = 5;

/// Where `who`'s song goes among the `queued` ones: at the end, but ahead of
/// anyone else's batch, so that nobody's list fills the night.
fn before_batch(queued: &[Owner], who: &Owner) -> usize {
    let mut at = 0;
    for run in queued.chunk_by(|a, b| a == b) {
        if run.len() >= BATCH && run[0] != *who {
            return at;
        }
        at += run.len();
    }
    at
}

/// The places of `queued` in turn order, as if added one by one.
fn turn_order(playing: &Owner, queued: &[Owner]) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::with_capacity(queued.len());
    for (i, who) in queued.iter().enumerate() {
        let placed: Vec<Owner> = order.iter().map(|&at| queued[at].clone()).collect();
        order.insert(turn_place(playing, &placed, who), i);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Added;
    use serde_json::json;

    /// Songs are named for who added them: "S1" is Sam's, "-1" the host's.
    fn owner(song: &&str) -> Owner {
        (!song.starts_with('-')).then(|| song[..1].to_string())
    }

    fn add(mode: Mode, queue: &mut Queue<&'static str>, song: &'static str) -> Added {
        let who = owner(&song);
        queue.add_where(song, |s| *s == song, mode.place(who.as_deref(), false, owner))
    }

    fn playing(list: &[&'static str]) -> Queue<&'static str> {
        let mut queue = Queue::default();
        queue.set(list.to_vec(), 0);
        queue
    }

    #[test]
    fn one_person_adding_many_cannot_take_over() {
        let mut queue = playing(&["-list", "-rest"]);
        for song in ["A1", "A2", "A3", "B1", "B2", "C1"] {
            assert_eq!(add(Mode::Turns, &mut queue, song), Added::Added);
        }
        assert_eq!(queue.items(), ["-list", "A1", "B1", "C1", "A2", "B2", "A3", "-rest"]);
        assert_eq!(queue.queued(), 6);
    }

    #[test]
    fn single_songs_go_ahead_of_somebodys_batch() {
        let mut queue = playing(&["-list", "-rest"]);
        add(Mode::Normal, &mut queue, "B0");
        for song in ["A1", "A2", "A3", "A4", "A5"] {
            queue.add_where(song, |s| *s == song, Mode::Normal.place(Some("A"), true, owner));
        }
        for song in ["B1", "C1", "A6", "B2"] {
            add(Mode::Normal, &mut queue, song);
        }
        assert_eq!(queue.queued_items(), ["B0", "B1", "C1", "B2", "A1", "A2", "A3", "A4", "A5", "A6"]);
        // Another batch waits behind the first.
        for song in ["D1", "D2", "D3", "D4", "D5"] {
            queue.add_where(song, |s| *s == song, Mode::Normal.place(Some("D"), true, owner));
        }
        add(Mode::Normal, &mut queue, "C2");
        assert_eq!(queue.queued_items()[4], "C2");
        assert_eq!(queue.queued_items()[10..], ["A6", "D1", "D2", "D3", "D4", "D5"]);
    }

    #[test]
    fn a_few_songs_from_one_person_are_no_batch() {
        let mut queue = playing(&["-list"]);
        for song in ["A1", "A2", "A3", "A4", "B1"] {
            add(Mode::Normal, &mut queue, song);
        }
        assert_eq!(queue.queued_items(), ["A1", "A2", "A3", "A4", "B1"]);
    }

    #[test]
    fn karaoke_takes_turns() {
        let mut queue = playing(&["A0"]);
        for song in ["A1", "A2", "B1"] {
            add(Mode::Karaoke, &mut queue, song);
        }
        assert_eq!(queue.items(), ["A0", "B1", "A1", "A2"]);
        assert!(Mode::Karaoke.host_waits() && !Mode::Karaoke.guests_reorder());
        assert!(!Mode::Turns.pick_waits(false, None) && Mode::Turns.pick_waits(true, None));
        assert!(Mode::Turns.pick_waits(false, Some("sam".into())) && !Mode::Normal.pick_waits(true, Some("sam".into())));
    }

    #[test]
    fn whoever_is_playing_waits_for_the_others() {
        let mut queue = playing(&["A0"]);
        for song in ["A1", "A2", "B1"] {
            add(Mode::Turns, &mut queue, song);
        }
        assert_eq!(queue.items(), ["A0", "B1", "A1", "A2"]);
        // B's turn is over as it plays: A is next, then B again before A's second.
        queue.go(1);
        add(Mode::Turns, &mut queue, "B2");
        assert_eq!(queue.items(), ["A0", "B1", "A1", "B2", "A2"]);
    }

    #[test]
    fn the_hosts_own_songs_take_turns_too() {
        let mut queue = playing(&["-list", "-rest"]);
        for song in ["-1", "-2", "S1", "S2"] {
            add(Mode::Turns, &mut queue, song);
        }
        assert_eq!(queue.items(), ["-list", "S1", "-1", "S2", "-2", "-rest"]);
    }

    #[test]
    fn normal_keeps_the_order_added() {
        let mut queue = playing(&["-list", "-rest"]);
        for song in ["A1", "A2", "B1"] {
            add(Mode::Normal, &mut queue, song);
        }
        assert_eq!(queue.items(), ["-list", "A1", "A2", "B1", "-rest"]);
        assert_eq!(add(Mode::Turns, &mut queue, "A2"), Added::AlreadyQueued);
    }

    #[test]
    fn switching_puts_the_waiting_songs_in_turn() {
        let mut queue = playing(&["-list", "-rest"]);
        for song in ["A1", "A2", "A3", "B1", "C1"] {
            add(Mode::Normal, &mut queue, song);
        }
        Mode::Turns.arrange(&mut queue, owner);
        assert_eq!(queue.items(), ["-list", "A1", "B1", "C1", "A2", "A3", "-rest"]);
        assert_eq!(queue.queued(), 5);
        // Again changes nothing, and nor does going back.
        Mode::Turns.arrange(&mut queue, owner);
        Mode::Normal.arrange(&mut queue, owner);
        assert_eq!(queue.items(), ["-list", "A1", "B1", "C1", "A2", "A3", "-rest"]);
    }

    #[test]
    fn the_hosts_drag_stays_where_it_was_put() {
        let mut queue = playing(&["-list"]);
        for song in ["A1", "B1", "A2"] {
            add(Mode::Turns, &mut queue, song);
        }
        queue.move_item(3, 1);
        add(Mode::Turns, &mut queue, "B2");
        assert_eq!(queue.items(), ["-list", "A2", "A1", "B1", "B2"]);
    }

    #[test]
    fn an_older_host_or_a_newer_mode_is_normal() {
        assert_eq!(Mode::of_state(&json!({ "playing": true })), Mode::Normal);
        assert_eq!(Mode::of_state(&json!({ "mode": "something new" })), Mode::Normal);
        // Only a state that says a mode changes the one before.
        assert_eq!(Mode::said_in(&json!({ "playing": true })), None);
        assert_eq!(Mode::said_in(&Value::Null), None);
        assert_eq!(Mode::said_in(&json!({ "mode": "something new" })), Some(Mode::Normal));
        for (i, mode) in Mode::ALL.into_iter().enumerate() {
            assert_eq!(Mode::of_state(&json!({ "mode": mode.id() })), mode);
            assert_eq!((mode.index(), Mode::at(i)), (i, mode));
        }
    }
}
