//! A whole list a Party's guest presses Play on: what they are asked, and
//! what goes to the host for each answer.

use crate::party_mode::Mode;
use crate::queue::Queue;
use serde_json::{json, Value};

/// The most songs of one list a guest adds.
pub const MOST: usize = 100;
/// Songs in one message, well inside the room's 64 KB.
const IN_ONE: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    First,
    All,
    /// The first plays at once for everyone, the others are added.
    Now,
}

impl Pick {
    /// The answers offered, `now` where the guest may change what's playing.
    pub fn all(now: bool) -> &'static [Pick] {
        if now { &[Pick::First, Pick::All, Pick::Now] } else { &[Pick::First, Pick::All] }
    }

    /// Its words, for a list of `count` songs whose first is `first`.
    pub fn label(self, first: &str, count: usize) -> String {
        match self {
            Pick::First => format!("Add {first}"),
            Pick::All if count > MOST => format!("Add the first {MOST} songs"),
            Pick::All => format!("Add all {count} songs"),
            Pick::Now => "Play now for everyone".into(),
        }
    }

    /// What the guest is told once it is sent to `party`.
    pub fn told(self, first: &str, count: usize, party: &str) -> String {
        match self {
            Pick::First => format!("Added {first} to {party}"),
            Pick::All => format!("Added {} songs to {party}", count.min(MOST)),
            Pick::Now => format!("Playing {first} in {party}"),
        }
    }

    /// The messages to the host, from the songs as a Party has them.
    pub fn messages(self, mut songs: Vec<Value>) -> Vec<Value> {
        songs.truncate(if self == Pick::First { 1 } else { MOST });
        if songs.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self == Pick::Now {
            out.push(json!({ "type": "play_item", "item": songs.remove(0) }));
        }
        if self == Pick::First {
            return vec![json!({ "type": "add", "item": songs[0], "next": false })];
        }
        // `items` even for one song left over, which says it is of a list. An
        // older host reads `item` alone, and adds the first.
        out.extend(songs.chunks(IN_ONE).map(|part| json!({ "type": "add", "item": part[0], "items": part, "next": false })));
        out
    }
}

/// What an app has asked its user, until they answer.
pub enum Asked<S> {
    /// A guest, how much to add of a list, the song picked first.
    List(Vec<S>),
    /// A host clearing the queue, about the songs others queued.
    Clear,
    /// A host who removed this person, about the songs they queued.
    Songs(crate::party::Adder),
}

fn songs(count: usize) -> String {
    if count == 1 { "1 song".into() } else { format!("{count} songs") }
}

/// The answers to `Asked::Clear`, the first keeping the songs others queued.
pub fn clear_choices(others: usize) -> [String; 2] {
    ["Clear only my songs".into(), format!("Clear everything, with {} others added", songs(others))]
}

/// What a host is told once cleared, with `keep` for only their own songs.
pub fn cleared(keep: bool) -> &'static str {
    if keep { "Your songs were cleared" } else { "Queue cleared" }
}

/// The question of `Asked::Songs` and its answers, the first keeping them.
pub fn songs_choices(name: &str, count: usize) -> (String, [String; 2]) {
    (format!("Keep the songs {name} added?"), ["Keep them".into(), format!("Take out {}", songs(count))])
}

/// What a host is told of a list picked while the Party's mode has them wait.
pub fn fills_in(first: &str) -> String {
    format!("Added {first} to the queue. The rest of the list plays when nobody's songs are waiting.")
}

/// What playing songs comes to in a Party, for an assistant to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Played {
    /// They play at once, as outside a Party.
    Now,
    /// The first joins the queue, and with `rest` the others play behind it.
    Queued { rest: bool },
    /// As `Queued`, with the first in the queue already.
    Waiting { rest: bool },
    /// A guest is asked how much of the list to add.
    Asked,
}

impl Played {
    /// For `count` songs whose first is `first`.
    pub fn told(self, first: &str, count: usize) -> String {
        let others = |rest: bool| match (count.saturating_sub(1), rest) {
            (0, _) => String::new(),
            (n, true) => format!(" The rest of the list ({}) plays when nobody's songs are waiting.", songs(n)),
            (n, false) => format!(" The rest of the list ({}) wasn't added.", songs(n)),
        };
        match self {
            Played::Now if count == 1 => format!("Playing {first}."),
            Played::Now => format!("Playing {count} songs, starting with {first}."),
            Played::Queued { rest } => format!("Added {first} to the Party's queue, where it waits to play.{}", others(rest)),
            Played::Waiting { rest } => format!("{first} is in the Party's queue already.{}", others(rest)),
            Played::Asked => {
                format!("Nothing plays yet: the user is a guest in a Party, and is asked on screen how much of the list ({}) to add.", songs(count))
            }
        }
    }
}

/// What a guest is told of a Spotify list with `count` songs still being
/// looked for, which can't go to the Party.
pub fn still_matching(count: usize) -> String {
    let are = if count == 1 { "is" } else { "are" };
    format!("{} {are} still being found on YouTube Music, so only the others can be added", songs(count))
}

/// Why a guest can't hear a mix from its own place.
pub const NO_MIX: &str = "Leave the Party to hear this mix";

/// The songs a guest's `add` holds.
pub fn added(args: &Value) -> Vec<crate::innertube::model::Item> {
    match args["items"].as_array() {
        Some(items) => items.iter().take(IN_ONE).filter_map(crate::party::song_from).collect(),
        None => crate::party::song_from(&args["item"]).into_iter().collect(),
    }
}

/// Whether a guest's `add` is part of a whole list, however many songs of it
/// this message holds.
pub fn is_batch(args: &Value) -> bool {
    args["items"].is_array()
}

/// What a guest is told of a song waiting already, at `place` among the
/// host's songs (0 plays now), with `queued` of them queued after it. None
/// for one to add: not there, or only further on in the list.
pub fn waiting_already(place: Option<usize>, queued: usize) -> Option<String> {
    match place? {
        0 => Some("That is playing now".into()),
        1 if queued > 0 => Some("Already in the queue, it plays next".into()),
        at if at <= queued => Some(format!("Already in the queue, {at} songs away")),
        _ => None,
    }
}

/// What somebody is told who adds a song waiting already in a Party that
/// votes: wanting it too is a vote for it.
pub fn voted_for(title: &str) -> String {
    format!("{title} is in the queue already, so you voted for it")
}

/// A guest's Play next (`next`) of a song queued already: it moves up, still
/// whoever's it was. Whether it moved; where votes order the queue, never.
pub fn ask_again<T>(queue: &mut Queue<T>, mode: Mode, next: bool, is: impl Fn(&T) -> bool) -> bool {
    let waiting = queue.find_queued(is).filter(|_| next && !mode.by_votes());
    waiting.is_some_and(|at| queue.bring(at) != at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_next_moves_up_a_song_queued_already() {
        let mut queue: Queue<u32> = Queue::default();
        queue.set(vec![1, 2], 0);
        for song in [7, 8, 9] {
            queue.add(song, |s| *s == song);
        }
        assert!(!ask_again(&mut queue, Mode::Normal, false, |s| *s == 9));
        assert!(!ask_again(&mut queue, Mode::Voting, true, |s| *s == 9));
        assert_eq!(queue.items(), [1, 7, 8, 9, 2]);
        assert!(ask_again(&mut queue, Mode::Normal, true, |s| *s == 9));
        assert_eq!((queue.items(), queue.queued()), (&[1, 9, 7, 8, 2][..], 3));
        // Next already, playing, or only in the list.
        for song in [9, 1, 2] {
            assert!(!ask_again(&mut queue, Mode::Normal, true, |s| *s == song));
        }
    }

    fn list(n: usize) -> Vec<Value> {
        (0..n).map(|i| json!({ "video_id": format!("v{i}"), "title": "x".repeat(400) })).collect()
    }

    #[test]
    fn a_whole_list_arrives_in_order_in_messages_the_room_takes() {
        let messages = Pick::All.messages(list(250));
        assert!(messages.iter().all(|m| m.to_string().len() < 60_000 && m["type"] == "add"));
        let ids: Vec<_> = messages.iter().flat_map(added).filter_map(|i| i.video_id).collect();
        assert_eq!(ids, (0..MOST).map(|i| format!("v{i}")).collect::<Vec<_>>());
    }

    #[test]
    fn a_song_left_over_is_still_of_the_list() {
        let messages = Pick::All.messages(list(IN_ONE + 1));
        assert_eq!(messages.iter().map(|m| added(m).len()).collect::<Vec<_>>(), [IN_ONE, 1]);
        assert!(messages.iter().all(is_batch));
        assert!(is_batch(&Pick::Now.messages(list(2))[1]));
        assert!(!is_batch(&Pick::First.messages(list(5))[0]));
    }

    #[test]
    fn the_first_alone_and_playing_now() {
        assert_eq!(Pick::First.messages(list(5)).len(), 1);
        let now = Pick::Now.messages(list(3));
        assert_eq!((now[0]["type"].as_str(), now[0]["item"]["video_id"].as_str()), (Some("play_item"), Some("v0")));
        assert_eq!(added(&now[1]).len(), 2);
        assert!(Pick::Now.messages(Vec::new()).is_empty());
    }

    #[test]
    fn an_assistant_says_what_came_of_playing() {
        assert_eq!(Played::Now.told("Hey", 1), "Playing Hey.");
        assert_eq!(Played::Now.told("Hey", 3), "Playing 3 songs, starting with Hey.");
        assert_eq!(Played::Queued { rest: false }.told("Hey", 1), "Added Hey to the Party's queue, where it waits to play.");
        let behind = Played::Queued { rest: true }.told("Hey", 3);
        assert!(behind.ends_with("The rest of the list (2 songs) plays when nobody's songs are waiting."));
        let waiting = Played::Waiting { rest: false }.told("Hey", 2);
        assert_eq!(waiting, "Hey is in the Party's queue already. The rest of the list (1 song) wasn't added.");
        assert!(Played::Asked.told("Hey", 3).starts_with("Nothing plays yet"));
    }

    #[test]
    fn songs_not_found_yet_are_counted() {
        assert!(still_matching(1).starts_with("1 song is still being found"));
        assert!(still_matching(12).starts_with("12 songs are still being found"));
    }

    #[test]
    fn a_song_waiting_already_is_said_to_be() {
        assert_eq!(waiting_already(None, 3), None);
        assert_eq!(waiting_already(Some(0), 0).as_deref(), Some("That is playing now"));
        assert_eq!(waiting_already(Some(3), 3).as_deref(), Some("Already in the queue, 3 songs away"));
        // One of the host's list moves up when somebody adds it.
        assert_eq!(waiting_already(Some(4), 3), None);
        assert_eq!(waiting_already(Some(1), 0), None);
    }
}
