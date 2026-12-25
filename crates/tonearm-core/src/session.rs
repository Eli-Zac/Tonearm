//! What was playing when the app closed: the queue, the song in it, how
//! far into that song you were, and the volume. Reopening the app puts it
//! all back, paused, so pressing play carries on where you left off.
//!
//! The file is encrypted with your Windows account, like the history.

use crate::innertube::model::Item;
use crate::queue::Queue;
use serde_json::{json, Value};

/// The repeat button: off, the whole queue, or the one song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
    pub fn number(self) -> i32 {
        self as i32
    }
    pub fn from_number(n: i64) -> Repeat {
        match n {
            1 => Repeat::All,
            2 => Repeat::One,
            _ => Repeat::Off,
        }
    }
}

/// Not "session": that name holds the sign in cookie.
const FILE: &str = "playback";
/// Songs kept before and after the playing one. A long radio queue can
/// grow without end, and most of it never gets played.
const BEFORE: usize = 50;
const AFTER: usize = 200;

#[derive(Debug, Default, Clone)]
pub struct Session {
    pub queue: Vec<Item>,
    pub index: usize,
    /// Seconds into the playing song.
    pub position: f32,
    /// The volume slider, from 0 to 1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Where the queue was played from (a playlist's id, as the apps key
    /// it), empty when unknown.
    pub from: String,
    /// Whether it plays mixed, as a playlist with mix mode on does, so a
    /// mix still mixes after a restart or a move to another device.
    pub mix: bool,
    /// How many of the songs next were queued by hand, or by a Party.
    pub queued: usize,
}

impl Session {
    /// The session as text for `store::save`. Trims the queue around the
    /// playing song.
    pub fn serialize(&self) -> String {
        let (queue, index) = (&self.queue, self.index);
        let start = index.saturating_sub(BEFORE);
        let end = (index + 1 + AFTER).min(queue.len());
        let items: Vec<Value> = queue
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .map(Item::to_json)
            .collect();
        json!({
            "queue": items,
            "index": index - start,
            "position": self.position,
            "volume": self.volume,
            "shuffle": self.shuffle,
            "repeat": self.repeat.number(),
            "from": self.from,
            "mix": self.mix,
            "queued": self.queued,
        })
        .to_string()
    }

    pub fn parse(text: &str) -> Option<Session> {
        let v: Value = serde_json::from_str(text).ok()?;
        let queue: Vec<Item> = v["queue"]
            .as_array()?
            .iter()
            .map(Item::from_json)
            .collect();
        let index = v["index"].as_u64().unwrap_or(0) as usize;
        if index >= queue.len() {
            return None;
        }
        Some(Session {
            queue,
            index,
            position: v["position"].as_f64().unwrap_or(0.0).max(0.0) as f32,
            volume: v["volume"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32,
            shuffle: v["shuffle"].as_bool().unwrap_or(false),
            repeat: Repeat::from_number(v["repeat"].as_i64().unwrap_or(0)),
            from: v["from"].as_str().unwrap_or_default().to_string(),
            mix: v["mix"].as_bool().unwrap_or(false),
            queued: v["queued"].as_u64().unwrap_or(0) as usize,
        })
    }

    /// Runs `change` on the queue as it will come back, and keeps what it
    /// did: for songs added while the session is set aside.
    pub fn change_queue<R>(&mut self, change: impl FnOnce(&mut Queue<Item>) -> R) -> R {
        let mut queue = Queue::default();
        queue.restore(std::mem::take(&mut self.queue), self.index, self.shuffle);
        queue.count_queued(self.queued);
        queue.repeat = self.repeat;
        let out = change(&mut queue);
        self.queue = queue.items().to_vec();
        self.index = queue.index();
        self.queued = queue.queued();
        self.repeat = queue.repeat;
        out
    }

    pub fn load() -> Option<Session> {
        Session::parse(&crate::store::load(FILE)?)
    }

    pub fn save(text: String) {
        let _ = crate::store::save(FILE, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(n: usize) -> Item {
        Item {
            title: format!("Song {n}"),
            video_id: Some(format!("v{n}")),
            artists: vec![("Wisp".into(), Some("UC1".into()))],
            ..Item::default()
        }
    }

    #[test]
    fn a_session_comes_back_as_it_was_saved() {
        let queue: Vec<Item> = (0..5).map(song).collect();
        let text = Session {
            queue: queue.clone(),
            index: 2,
            position: 61.5,
            volume: 0.4,
            shuffle: true,
            repeat: Repeat::One,
            from: "PLmix".into(),
            mix: true,
            queued: 2,
        }
        .serialize();
        let back = Session::parse(&text).unwrap();
        assert!(back.shuffle);
        assert!(back.mix);
        assert_eq!(back.from, "PLmix");
        assert_eq!(back.repeat, Repeat::One);
        assert_eq!(back.index, 2);
        assert_eq!(back.position, 61.5);
        assert_eq!(back.volume, 0.4);
        assert_eq!(back.queue.len(), 5);
        assert_eq!(back.queue[2].title, "Song 2");
        assert_eq!(back.queue[2].artists, queue[2].artists);
    }

    #[test]
    fn songs_added_while_set_aside_wait_in_the_queue() {
        let mut held = Session { queue: (0..5).map(song).collect(), index: 1, queued: 1, repeat: Repeat::One, ..Session::default() };
        held.change_queue(|queue| {
            queue.add(song(8), |s| s.title == "Song 8");
            queue.play_next(song(9), |s| s.title == "Song 9");
            queue.set_repeat(Repeat::Off);
        });
        let titles: Vec<&str> = held.queue.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Song 0", "Song 1", "Song 9", "Song 2", "Song 8", "Song 3", "Song 4"]);
        assert_eq!((held.index, held.queued, held.repeat), (1, 3, Repeat::Off));
    }

    #[test]
    fn a_long_queue_is_trimmed_around_the_playing_song() {
        let queue: Vec<Item> = (0..1000).map(song).collect();
        let saved = Session {
            queue,
            index: 500,
            ..Session::default()
        };
        let back = Session::parse(&saved.serialize()).unwrap();
        assert_eq!(back.queue.len(), BEFORE + 1 + AFTER);
        assert_eq!(back.queue[back.index].title, "Song 500");
    }

    #[test]
    fn a_broken_session_is_ignored() {
        assert!(Session::parse("not json").is_none());
        assert!(Session::parse(r#"{"queue":[],"index":0}"#).is_none());
    }
}
