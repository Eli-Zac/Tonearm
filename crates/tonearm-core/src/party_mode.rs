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

/// What the modes do, for the top of the picker.
const ABOUT: &str = "Normal plays songs in the order people add them. Take turns gives everyone's next song a fair spot, the host's too, so one person can't fill the queue. Voting plays the song with the most votes next, and votes from more than half the Party skip a song. Karaoke takes turns at singing: vocals turn down by themselves, big lyrics show on the host's screen, and the queue says who's up next. Party DJ has Tonearm DJ keep the music going and mix it, picking songs that suit everyone in the Party, with the songs people add worked in.";

/// The picker's words, with why a mode can't be used here. Reads files.
pub fn about() -> String {
    match Mode::Dj.unavailable() {
        Some(why) => format!("{ABOUT}\n\nParty DJ can't be used here yet. {why}{}", if why.ends_with('.') { "" } else { "." }),
        None => ABOUT.into(),
    }
}

/// Who queued a song: a guest's name, or None for the host.
type Owner = Option<String>;

impl Mode {
    /// In the order the picker lists them.
    pub const ALL: [Mode; 5] = [Mode::Normal, Mode::Turns, Mode::Voting, Mode::Karaoke, Mode::Dj];

    pub fn names() -> Vec<String> {
        Self::ALL.iter().map(|m| m.name().to_string()).collect()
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
        state["mode"].as_str().and_then(Mode::from_id).unwrap_or_default()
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
    fn takes_turns(self) -> bool {
        matches!(self, Mode::Turns | Mode::Karaoke | Mode::Dj)
    }

    /// Whether guests may put a song next, play one at once or drag the
    /// queue, where the host lets them change what's playing.
    pub fn guests_reorder(self) -> bool {
        !self.takes_turns()
    }

    /// Whether a song the host picks to play takes their turn in the queue
    /// instead of starting at once.
    pub fn host_waits(self) -> bool {
        self.takes_turns() || self.by_votes()
    }

    /// Whether the votes alone order the queue, so that nobody drags it or puts
    /// a song next, the host neither.
    pub fn by_votes(self) -> bool {
        self == Mode::Voting
    }

    /// Where Add to queue puts `who`'s song among the queued ones, for
    /// [`Queue::add_where`]. `owner` says who queued a song.
    pub fn place<T>(self, who: Option<&str>, owner: impl Fn(&T) -> Owner) -> impl FnOnce(Option<&T>, &[T]) -> usize {
        let who = who.map(str::to_string);
        move |playing, queued| {
            if self.takes_turns() {
                turn_place(&playing.and_then(&owner), &queued.iter().map(&owner).collect::<Vec<_>>(), &who)
            } else {
                queued.len()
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
        queue.add_where(song, |s| *s == song, mode.place(who.as_deref(), owner))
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
    fn karaoke_takes_turns() {
        let mut queue = playing(&["A0"]);
        for song in ["A1", "A2", "B1"] {
            add(Mode::Karaoke, &mut queue, song);
        }
        assert_eq!(queue.items(), ["A0", "B1", "A1", "A2"]);
        assert!(Mode::Karaoke.host_waits() && !Mode::Karaoke.guests_reorder());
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
        for (i, mode) in Mode::ALL.into_iter().enumerate() {
            assert_eq!(Mode::of_state(&json!({ "mode": mode.id() })), mode);
            assert_eq!((mode.index(), Mode::at(i)), (i, mode));
        }
    }
}
