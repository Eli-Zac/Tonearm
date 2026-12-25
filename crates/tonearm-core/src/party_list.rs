//! A whole list a Party's guest presses Play on: what they are asked, and
//! what goes to the host for each answer.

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
        out.extend(songs.chunks(IN_ONE).map(|part| match part {
            [one] => json!({ "type": "add", "item": one, "next": false }),
            // An older host reads `item` alone, and adds the first.
            _ => json!({ "type": "add", "item": part[0], "items": part, "next": false }),
        }));
        out
    }
}

/// What a host clearing the queue may do about the songs others queued, the
/// first keeping them.
pub fn clear_choices(others: usize) -> [String; 2] {
    let songs = if others == 1 { "1 song".into() } else { format!("{others} songs") };
    ["Clear only my songs".into(), format!("Clear everything, with {songs} others added")]
}

/// What a host is told of a list picked while the Party's mode has them wait.
pub fn fills_in(first: &str) -> String {
    format!("Added {first} to the queue. The rest of the list plays when nobody's songs are waiting.")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(n: usize) -> Vec<Value> {
        (0..n).map(|i| json!({ "video_id": format!("v{i}"), "title": "x".repeat(400) })).collect()
    }

    #[test]
    fn a_whole_list_arrives_in_order_in_messages_the_room_takes() {
        let messages = Pick::All.messages(songs(250));
        assert!(messages.iter().all(|m| m.to_string().len() < 60_000 && m["type"] == "add"));
        let ids: Vec<_> = messages.iter().flat_map(added).filter_map(|i| i.video_id).collect();
        assert_eq!(ids, (0..MOST).map(|i| format!("v{i}")).collect::<Vec<_>>());
    }

    #[test]
    fn the_first_alone_and_playing_now() {
        assert_eq!(Pick::First.messages(songs(5)).len(), 1);
        let now = Pick::Now.messages(songs(3));
        assert_eq!((now[0]["type"].as_str(), now[0]["item"]["video_id"].as_str()), (Some("play_item"), Some("v0")));
        assert_eq!(added(&now[1]).len(), 2);
        assert!(Pick::Now.messages(Vec::new()).is_empty());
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
