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

/// Songs before the picked one a cut list always keeps, for the previous
/// button.
pub(crate) const LIST_BEFORE: usize = 20;

/// Which songs of `sizes` bytes around `index` fit in `most`: a few before,
/// as many after as fit, then more before with any room left.
pub(crate) fn fitting(sizes: &[usize], index: usize, most: usize) -> std::ops::Range<usize> {
    let mut room = most.saturating_sub(sizes[index]);
    let (mut start, mut end) = (index, index + 1);
    while start > 0 && index - start < LIST_BEFORE && sizes[start - 1] <= room {
        start -= 1;
        room -= sizes[start];
    }
    while end < sizes.len() && sizes[end] <= room {
        room -= sizes[end];
        end += 1;
    }
    while start > 0 && sizes[start - 1] <= room {
        start -= 1;
        room -= sizes[start];
    }
    start..end
}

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
    /// Where in the queue the songs autoplay added begin, once it has.
    pub autoplay: Option<usize>,
}

impl Session {
    /// With the playing song's measured length, where it was found without
    /// one (a search's top result, a Party guest's song), for the progress
    /// line when it comes back.
    pub fn timed(mut self, length_ms: u64) -> Self {
        if let Some(song) = self.queue.get_mut(self.index).filter(|s| length_ms >= 1000 && s.duration.is_empty()) {
            song.duration = crate::words::clock(length_ms as i64);
        }
        self
    }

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
            "autoplay": self.autoplay.map(|at| at.clamp(start, end) - start),
        })
        .to_string()
    }

    /// The session with no more songs around the playing one than fit
    /// `most` bytes, written down.
    pub fn fitted(&self, most: usize) -> Session {
        if self.index >= self.queue.len() {
            return self.clone();
        }
        let sizes: Vec<usize> = self.queue.iter().map(|song| song.to_json().to_string().len() + 1).collect();
        let fits = fitting(&sizes, self.index, most);
        let index = self.index - fits.start;
        let queued = self.queued.min(fits.end - self.index - 1);
        let autoplay = self.autoplay.map(|at| at.clamp(fits.start, fits.end) - fits.start);
        Session { queue: self.queue[fits].to_vec(), index, queued, autoplay, ..self.clone() }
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
            autoplay: v["autoplay"].as_u64().map(|at| at as usize),
        })
    }

    /// Puts the session's songs in `queue`, as an app's own songs from
    /// `read`, with the ones queued by hand still next.
    pub fn put_in<T: Clone>(&self, queue: &mut Queue<T>, read: impl Fn(&Item) -> Option<T>) {
        let playable = |to: usize| self.queue.iter().take(to).filter(|item| read(item).is_some()).count();
        let (before, autoplay) = (playable(self.index), self.autoplay.map(playable));
        let songs: Vec<T> = self.queue.iter().filter_map(|item| read(item)).collect();
        queue.restore(songs, before, self.shuffle);
        queue.count_queued(self.queued);
        queue.count_autoplay(autoplay);
        queue.repeat = self.repeat;
    }

    /// Changes the queue of a session set aside, as `change` would the one
    /// playing. `write` is `read` the other way.
    pub fn change_queue<T: Clone, R>(
        &mut self,
        read: impl Fn(&Item) -> Option<T>,
        write: impl Fn(&T) -> Item,
        change: impl FnOnce(&mut Queue<T>) -> R,
    ) -> R {
        let mut queue = Queue::default();
        self.put_in(&mut queue, read);
        let out = change(&mut queue);
        self.queue = queue.items().iter().map(|song| write(song)).collect();
        self.index = queue.index();
        self.queued = queue.queued();
        self.autoplay = queue.kept_autoplay();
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
    fn a_long_queue_is_cut_to_fit_around_the_playing_song() {
        let queue: Vec<Item> = (0..600).map(song).collect();
        let long = Session { queue, index: 300, queued: 290, mix: true, ..Session::default() };
        let cut = long.fitted(20_000);
        assert_eq!(cut.queue[cut.index].video_id.as_deref(), Some("v300"));
        assert!(cut.index == LIST_BEFORE && cut.queue.len() > 60 && cut.mix);
        assert_eq!(cut.queued, cut.queue.len() - cut.index - 1);
        let bytes = |s: &Session| s.queue.iter().map(|i| i.to_json().to_string().len() + 1).sum::<usize>();
        assert!(bytes(&cut) <= 20_000);
        assert_eq!(long.fitted(usize::MAX).queue.len(), 600);
        assert!(Session::default().fitted(10).queue.is_empty());
    }

    #[test]
    fn a_song_found_without_its_length_keeps_the_measured_one() {
        let mut queue: Vec<Item> = (0..2).map(song).collect();
        let session = |queue: &[Item]| Session { queue: queue.to_vec(), index: 1, ..Session::default() };
        assert_eq!(session(&queue).timed(241_000).queue[1].duration, "4:01");
        assert_eq!(session(&queue).timed(241_000).queue[0].duration, "");
        assert_eq!(session(&queue).timed(0).queue[1].duration, "");
        queue[1].duration = "3:50".into();
        assert_eq!(session(&queue).timed(241_000).queue[1].duration, "3:50");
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
            autoplay: None,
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
    fn songs_added_to_a_session_set_aside_are_next_when_it_comes_back() {
        // The first has no id: an app can't play it, and leaves it out.
        let mut session = Session { queue: (0..5).map(song).collect(), index: 2, queued: 1, repeat: Repeat::One, ..Session::default() };
        session.queue[0].video_id = None;
        let read = |item: &Item| item.video_id.clone();
        let write = |id: &String| Item { video_id: Some(id.clone()), ..Item::default() };
        let added = session.change_queue(read, write, |queue| {
            queue.set_repeat(Repeat::Off);
            queue.add("new".to_string(), |id| id == "new")
        });
        assert_eq!(added, crate::queue::Added::Added);
        assert_eq!((session.index, session.queued, session.repeat), (1, 2, Repeat::Off));
        let mut queue = Queue::default();
        session.put_in(&mut queue, read);
        assert_eq!(queue.items(), ["v1", "v2", "v3", "new", "v4"]);
        assert_eq!((queue.current().map(String::as_str), queue.queued()), (Some("v2"), 2));
    }

    #[test]
    fn autoplays_songs_are_still_autoplays_when_the_queue_comes_back() {
        let read = |item: &Item| item.video_id.clone();
        // Trimmed at the front, and one before autoplay's can't be played.
        let mut session = Session { queue: (0..1000).map(song).collect(), index: 500, autoplay: Some(503), ..Session::default() };
        session.queue[501].video_id = None;
        for back in [session.fitted(1_000_000), session.fitted(20_000), Session::parse(&session.serialize()).unwrap()] {
            let mut queue = Queue::default();
            back.put_in(&mut queue, read);
            assert_eq!(queue.items()[queue.kept_autoplay().unwrap()], "v503");
        }
        // Trimmed to end before autoplay's songs: they'd begin at its end.
        let short = session.fitted(4_000);
        assert_eq!(short.autoplay, Some(short.queue.len()));
        // One saved before this was kept has none.
        let none = Session { autoplay: None, ..session };
        assert_eq!(Session::parse(&none.serialize()).unwrap().autoplay, None);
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
