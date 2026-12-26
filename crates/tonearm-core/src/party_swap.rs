//! Swapping a song somebody picked in a Party for another, which takes its
//! exact place. A guest asks with an `add` that names the old song in
//! `instead` (docs/party.md); the host does it here, and the guest works it
//! out first on the host's queue as they see it, to say what comes of it.

use crate::innertube::model::Item;
use crate::party::{self, Adder};
use crate::party_list::waiting_already;
use crate::party_mode::Mode;
use crate::queue::Queue;
use serde_json::{json, Value};

/// How many songs played lately the picker offers, out of the `RECENT` last.
const LATELY: usize = 30;
pub const RECENT: usize = 100;

/// What came of a swap.
#[derive(Clone, Debug, PartialEq)]
pub enum Swap {
    /// The new song is where the old one was.
    Placed,
    /// Both were theirs and waiting: they changed places.
    Traded,
    /// The new song is in the queue already, and stays where it is: what to
    /// say of it.
    Taken(String),
    /// The old song isn't theirs to swap any more.
    Gone { playing: bool },
}

impl Swap {
    pub fn done(&self) -> bool {
        matches!(self, Swap::Placed | Swap::Traded)
    }

    /// What whoever swapped `old` for `new` is told.
    pub fn told(&self, old: &str, new: &str) -> String {
        match self {
            Swap::Placed => format!("Swapped {old} for {new}"),
            Swap::Traded => format!("{old} and {new} changed places"),
            Swap::Taken(why) => why.clone(),
            Swap::Gone { playing: true } => format!("{old} is playing already"),
            Swap::Gone { playing: false } => format!("{old} isn't in the queue any more"),
        }
    }
}

fn place<T: Clone>(queue: &Queue<T>, old: &str, id: impl Fn(&T) -> Option<&str>, mine: impl Fn(&T) -> bool) -> Result<usize, Swap> {
    let waits = queue.queued_items().iter().position(|song| id(song) == Some(old) && mine(song));
    waits.ok_or_else(|| Swap::Gone { playing: queue.current().and_then(&id) == Some(old) })
}

/// Why the song `old` can't be swapped any more: it plays, or left the queue.
/// None while it waits.
pub fn over<T: Clone>(queue: &Queue<T>, old: &str, id: impl Fn(&T) -> Option<&str>, mine: impl Fn(&T) -> bool) -> Option<Swap> {
    place(queue, old, id, mine).err()
}

/// Puts `new` in the exact place of the queued song `old`. `mine` says which
/// songs are whose swap it is. Whose the new song is, the app notes.
pub fn swap<T: Clone>(
    queue: &mut Queue<T>,
    mode: Mode,
    old: &str,
    new: T,
    id: impl Fn(&T) -> Option<&str>,
    mine: impl Fn(&T) -> bool,
) -> Swap {
    let at = match place(queue, old, &id, &mine) {
        Ok(at) => at,
        Err(gone) => return gone,
    };
    let is_new = |song: &T| id(song) == id(&new);
    let playing = queue.current().is_some_and(is_new);
    let waiting = queue.queued_items().iter().position(is_new);
    if let Some(other) = waiting.filter(|&other| !playing && !mode.by_votes() && mine(&queue.queued_items()[other])) {
        let mut order: Vec<usize> = (0..queue.queued()).collect();
        order.swap(at, other);
        queue.order_queued(&order);
        return Swap::Traded;
    }
    if playing || waiting.is_some() {
        let place = if playing { 0 } else { waiting.map_or(0, |other| other + 1) };
        return Swap::Taken(waiting_already(Some(place), queue.queued()).unwrap_or_default());
    }
    // Elsewhere in the list, it moves here rather than showing twice.
    if let Some(other) = queue.items().iter().position(is_new) {
        queue.remove(other, |a, b| id(a) == id(b));
    }
    let at = queue.queued_end() - queue.queued() + at;
    queue.swap_at(at, |song| id(song) == Some(old), new);
    Swap::Placed
}

/// Whoever's other songs waiting, to change places with `old`. None where the
/// votes order the queue.
pub fn others<T: Clone>(queue: &Queue<T>, mode: Mode, old: &str, id: impl Fn(&T) -> Option<&str>, mine: impl Fn(&T) -> bool) -> Vec<T> {
    let queued = queue.queued_items().iter().filter(|_| !mode.by_votes());
    queued.filter(|song| id(song) != Some(old) && mine(song)).cloned().collect()
}

/// The songs played lately that aren't in the queue: `recent`, newest first.
pub fn lately<T>(recent: Vec<Item>, queue: &Queue<T>, id: impl Fn(&T) -> Option<&str>) -> Vec<Item> {
    let queued = |song: &Item| queue.current().into_iter().chain(queue.queued_items()).any(|q| id(q) == song.video_id.as_deref());
    recent.into_iter().filter(|song| song.video_id.is_some() && !queued(song)).take(LATELY).collect()
}

/// The message that asks for it, with both songs as `song_json` makes them.
pub fn message(old: &Value, new: &Value) -> Value {
    json!({ "type": "add", "item": new, "next": false, "instead": old })
}

/// The song a guest's `add` is to take the place of.
pub fn instead(args: &Value) -> Option<&str> {
    args["instead"]["video_id"].as_str().filter(|id| !id.is_empty())
}

/// A swap sent to a host that may be too old to know it, which only adds the
/// new song: the old one is taken out then.
#[derive(Clone, Debug)]
pub struct Sent {
    old: Value,
    new: String,
}

impl Sent {
    pub fn new(old: &Value, new: &Value) -> Sent {
        Sent { old: old.clone(), new: new["video_id"].as_str().unwrap_or_default().to_string() }
    }

    /// Looks at the host's next state. The message to send, if the host left
    /// the old song in; `sent` is empty once there is nothing to wait for.
    pub fn settle(sent: &mut Option<Sent>, state: &Value, mine: impl Fn(&Adder) -> bool) -> Option<Value> {
        let swap = sent.as_ref()?;
        let songs: Vec<_> = party::state_songs(state).into_iter().take(1 + party::queued(state)).collect();
        let find = |id: &str| songs.iter().position(|(song, _)| song.video_id.as_deref() == Some(id));
        let old = find(swap.old["video_id"].as_str().unwrap_or_default()).filter(|&at| at > 0);
        let new = find(&swap.new);
        if old.is_some() && new.is_none() {
            return None;
        }
        let swap = sent.take()?;
        let theirs = |at: usize| songs[at].1.as_ref().is_some_and(&mine);
        (theirs(old?) && theirs(new?)).then(|| json!({ "type": "take_out", "item": swap.old }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::party_votes::Votes;

    /// A song, and who queued it: "" for the list behind.
    type Song = (&'static str, &'static str);

    fn id<'a>(song: &'a Song) -> Option<&'a str> {
        Some(song.0)
    }

    /// One plays; Ann and Bo take turns; the list carries on behind.
    fn queue() -> Queue<Song> {
        let mut queue = Queue::default();
        queue.set(vec![("now", "bo"), ("l1", ""), ("l2", "")], 0);
        for song in [("a1", "ann"), ("b1", "bo"), ("a2", "ann"), ("b2", "bo")] {
            queue.add(song, |s| s.0 == song.0);
        }
        queue
    }

    fn ids(queue: &Queue<Song>) -> Vec<&str> {
        queue.items().iter().map(|s| s.0).collect()
    }

    fn ann(queue: &mut Queue<Song>, mode: Mode, old: &str, new: &'static str) -> Swap {
        swap(queue, mode, old, (new, "ann"), id, |s| s.1 == "ann")
    }

    #[test]
    fn the_new_song_takes_the_exact_place() {
        for mode in [Mode::Normal, Mode::Turns, Mode::Karaoke, Mode::Voting] {
            let mut queue = queue();
            assert_eq!(ann(&mut queue, mode, "a1", "x"), Swap::Placed);
            assert_eq!(ids(&queue), ["now", "x", "b1", "a2", "b2", "l1", "l2"]);
            assert_eq!(queue.queued(), 4);
            // Still in its turn.
            mode.arrange(&mut queue, |s| Some(s.1.to_string()));
            assert_eq!(ids(&queue)[1..5], ["x", "b1", "a2", "b2"]);
        }
    }

    #[test]
    fn a_song_from_the_list_behind_moves_up() {
        let mut queue = queue();
        assert_eq!(ann(&mut queue, Mode::Turns, "a2", "l1"), Swap::Placed);
        assert_eq!(ids(&queue), ["now", "a1", "b1", "l1", "b2", "l2"]);
        assert_eq!(queue.queued(), 4);
    }

    #[test]
    fn a_song_played_earlier_shows_once() {
        let mut queue = queue();
        queue.go(1);
        assert_eq!(ann(&mut queue, Mode::Turns, "a2", "now"), Swap::Placed);
        assert_eq!(ids(&queue), ["a1", "b1", "now", "b2", "l1", "l2"]);
        assert_eq!((queue.current().and_then(id), queue.queued()), (Some("a1"), 3));
    }

    #[test]
    fn only_their_own_waiting_song_can_go() {
        for (old, playing) in [("b1", false), ("l1", false), ("gone", false), ("now", true)] {
            let mut queue = queue();
            assert_eq!(ann(&mut queue, Mode::Turns, old, "x"), Swap::Gone { playing });
            assert_eq!(over(&queue, old, id, |s| s.1 == "ann"), Some(Swap::Gone { playing }));
            assert_eq!(ids(&queue), ["now", "a1", "b1", "a2", "b2", "l1", "l2"]);
        }
        assert_eq!(over(&queue(), "a2", id, |s| s.1 == "ann"), None);
    }

    #[test]
    fn their_own_two_songs_change_places() {
        let mut queue = queue();
        assert_eq!(others(&queue, Mode::Turns, "a1", id, |s| s.1 == "ann"), [("a2", "ann")]);
        assert_eq!(ann(&mut queue, Mode::Turns, "a1", "a2"), Swap::Traded);
        assert_eq!(ids(&queue), ["now", "a2", "b1", "a1", "b2", "l1", "l2"]);
    }

    #[test]
    fn a_song_of_somebody_elses_stays_put() {
        for (new, told) in [("b2", "Already in the queue, 4 songs away"), ("now", "That is playing now")] {
            let mut queue = queue();
            assert_eq!(ann(&mut queue, Mode::Normal, "a1", new), Swap::Taken(told.into()));
            assert_eq!(ids(&queue), ["now", "a1", "b1", "a2", "b2", "l1", "l2"]);
        }
        // Where votes order the queue, two of one's own can't trade either.
        let mut queue = queue();
        assert!(matches!(ann(&mut queue, Mode::Voting, "a1", "a2"), Swap::Taken(_)));
        assert!(others(&queue, Mode::Voting, "a1", id, |s| s.1 == "ann").is_empty());
    }

    #[test]
    fn undo_gives_the_first_queue_back() {
        for (old, new) in [("a1", "x"), ("a1", "a2")] {
            let mut queue = queue();
            assert!(ann(&mut queue, Mode::Turns, old, new).done());
            assert!(ann(&mut queue, Mode::Turns, new, old).done());
            assert_eq!(ids(&queue), ["now", "a1", "b1", "a2", "b2", "l1", "l2"]);
        }
    }

    #[test]
    fn the_votes_start_over() {
        let mut queue = queue();
        let mut votes = Votes::default();
        let adder = |s: &Song| Some(s.1.to_string());
        votes.follow(&queue, id, adder);
        votes.again("bo", "a1");
        assert_eq!(votes.count("a1"), 2);
        ann(&mut queue, Mode::Voting, "a1", "x");
        votes.arrange(&mut queue, id, adder);
        assert_eq!((votes.count("x"), votes.voted("x", "ann"), votes.count("a1")), (1, true, 0));
        assert_eq!(ids(&queue)[1..5], ["b1", "a2", "b2", "x"]);
    }

    #[test]
    fn lately_leaves_out_what_is_queued() {
        let song = |id: &str| Item { video_id: Some(id.into()), ..Default::default() };
        let offered = lately(vec![song("a1"), song("x"), song("now"), song("l1"), Item::default()], &queue(), id);
        assert_eq!(offered.iter().filter_map(|s| s.video_id.as_deref()).collect::<Vec<_>>(), ["x", "l1"]);
    }

    fn state(next: &[(&str, &str)]) -> Value {
        let song = |(id, by): &(&str, &str)| json!({ "video_id": id, "title": id, "added_by": by });
        json!({ "song": song(&("now", "Bo")), "next": next.iter().map(song).collect::<Vec<_>>(), "queued": next.len() })
    }

    #[test]
    fn an_older_host_is_asked_once_to_take_the_old_song_out() {
        let (old, new) = (json!({ "video_id": "a1" }), json!({ "video_id": "x" }));
        let asked = message(&old, &new);
        assert_eq!((instead(&asked), crate::party_list::added(&asked).len()), (Some("a1"), 1));
        let settle = |sent: &mut Option<Sent>, next: &[(&str, &str)]| Sent::settle(sent, &state(next), |by| by.name == "Ann");

        // It hasn't got there yet; then both wait.
        let mut sent = Some(Sent::new(&old, &new));
        assert_eq!(settle(&mut sent, &[("a1", "Ann")]), None);
        let took = settle(&mut sent, &[("a1", "Ann"), ("x", "Ann")]);
        assert_eq!(took, Some(json!({ "type": "take_out", "item": old })));
        assert_eq!(settle(&mut sent, &[("a1", "Ann"), ("x", "Ann")]), None);

        // Swapped, or the new one is somebody else's.
        for next in [&[("x", "Ann")][..], &[("a1", "Ann"), ("x", "Bo")]] {
            let mut sent = Some(Sent::new(&old, &new));
            assert_eq!(settle(&mut sent, next), None);
            assert!(sent.is_none());
        }
    }
}
