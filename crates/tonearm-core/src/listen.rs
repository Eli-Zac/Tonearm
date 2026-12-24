//! When a play counts, for both apps: told a few times a second whether
//! the song under a generation is playing, it says when to tell Last.fm
//! (and Discord) it started, paused or resumed, when it has played long
//! enough to scrobble, and when it counts as a listen in the history. It
//! also keeps what of the song was heard, which YouTube Music is told with
//! the play.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Something to act on, from `Listen::tick`.
#[derive(Clone, Debug, PartialEq)]
pub enum Moment {
    /// A new song started playing: tell the services, and leave a small
    /// mark in the history.
    Started,
    /// It played for half its length or four minutes, as Last.fm asks.
    Scrobble,
    /// Half a minute in, or half a short song: a real listen, as heard so
    /// far.
    Counted(Play),
    /// A play that counted is paused, with what was heard of it so far.
    Heard(Play),
    /// It is over, with all that was heard of it.
    Ended(Play),
    Paused,
    Resumed,
}

/// One play of a song, as YouTube Music's own player reports it: the
/// stretches heard, under one nonce that every report of the play carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Play {
    pub video_id: String,
    pub nonce: String,
    /// When it started, in Unix seconds.
    pub at: u64,
    /// Start and end of each stretch heard, in the song's seconds.
    pub heard: Vec<(f32, f32)>,
}

impl Play {
    /// A play of `video_id` started at `at`, in Unix seconds, with nothing
    /// heard yet.
    pub fn new(video_id: &str, at: u64) -> Play {
        Play { video_id: video_id.to_string(), nonce: crate::innertube::playback_nonce(video_id), at, heard: Vec::new() }
    }
}

/// A step forward in the song longer than this between ticks is a seek,
/// not listening.
const LONGEST_STEP: f32 = 2.0;

#[derive(Default)]
pub struct Listen {
    generation: u64,
    played: Duration,
    last: Option<Instant>,
    scrobbled: bool,
    counted: bool,
    was_playing: bool,
    play: Option<Play>,
    /// Where the stretch being heard began, and where it has reached.
    stretch: (f32, f32),
}

impl Listen {
    /// The song `video_id` under `generation`, `duration` seconds long, is
    /// `playing` or not, at `position` seconds into it. Gives what happened
    /// since the last tick.
    pub fn tick(&mut self, generation: u64, video_id: &str, playing: bool, duration: f32, position: f32) -> Vec<Moment> {
        let now = Instant::now();
        let mut moments = Vec::new();
        if self.generation != generation {
            if !playing {
                return moments;
            }
            if self.counted {
                moments.extend(self.so_far().map(Moment::Ended));
            }
            *self = Listen {
                generation,
                was_playing: true,
                last: Some(now),
                play: Some(Play::new(video_id, SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()))),
                stretch: (position, position),
                ..Listen::default()
            };
            moments.push(Moment::Started);
            return moments;
        }
        if playing {
            if let Some(last) = self.last {
                self.played += now.duration_since(last).min(Duration::from_secs(1));
            }
            self.heard_to(position);
            let needed = (duration / 2.0).min(240.0);
            if !self.scrobbled && duration > 30.0 && self.played.as_secs_f32() >= needed {
                self.scrobbled = true;
                moments.push(Moment::Scrobble);
            }
            // Skips only leave the small mark from the start.
            if !self.counted && self.played.as_secs_f32() >= needed.min(30.0).max(5.0) {
                self.counted = true;
                moments.extend(self.so_far().map(Moment::Counted));
            }
        }
        if playing != self.was_playing {
            self.was_playing = playing;
            if !playing && self.counted {
                moments.extend(self.so_far().map(Moment::Heard));
            }
            moments.push(if playing { Moment::Resumed } else { Moment::Paused });
        }
        self.last = playing.then_some(now);
        moments
    }

    /// Playing on to `position`: the stretch being heard grows, or a seek
    /// starts another.
    fn heard_to(&mut self, position: f32) {
        let (from, to) = self.stretch;
        if (0.0..=LONGEST_STEP).contains(&(position - to)) {
            self.stretch.1 = position;
            return;
        }
        if let Some(play) = self.play.as_mut().filter(|_| to > from) {
            play.heard.push((from, to));
        }
        self.stretch = (position, position);
    }

    /// The play so far, the stretch still being heard included.
    fn so_far(&self) -> Option<Play> {
        let mut play = self.play.clone()?;
        let (from, to) = self.stretch;
        if to > from {
            play.heard.push((from, to));
        }
        Some(play)
    }
}

/// The first credited artist, the one Last.fm is told of: the first linked
/// artist, else the joined names up to the first comma or ampersand.
pub fn lead_artist(artists: &[(String, Option<String>)], artist: &str) -> String {
    if let Some((name, _)) = artists.iter().find(|(name, _)| !name.trim().is_empty()) {
        return name.trim().to_string();
    }
    let cut = [", ", " & "].iter().filter_map(|sep| artist.find(sep)).min().unwrap_or(artist.len());
    artist[..cut].trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_song_starts_once_playing() {
        let mut listen = Listen::default();
        assert!(listen.tick(1, "v", false, 200.0, 0.0).is_empty());
        assert_eq!(listen.tick(1, "v", true, 200.0, 0.0), vec![Moment::Started]);
        assert!(listen.tick(1, "v", true, 200.0, 0.0).is_empty());
        assert_eq!(listen.tick(1, "v", false, 200.0, 0.0), vec![Moment::Paused]);
        assert_eq!(listen.tick(1, "v", true, 200.0, 0.0), vec![Moment::Resumed]);
    }

    #[test]
    fn a_seek_starts_another_stretch_heard() {
        let mut listen = Listen::default();
        listen.tick(1, "v", true, 200.0, 0.0);
        for position in [1.0, 2.0, 3.0, 60.0, 61.0, 62.0] {
            listen.heard_to(position);
        }
        assert_eq!(listen.so_far().unwrap().heard, [(0.0, 3.0), (60.0, 62.0)]);
    }

    #[test]
    fn a_play_that_counted_ends_with_the_next_song() {
        let mut listen = Listen::default();
        listen.tick(1, "a", true, 200.0, 0.0);
        listen.counted = true;
        listen.heard_to(1.5);
        let moments = listen.tick(2, "b", true, 200.0, 0.0);
        let Moment::Ended(play) = &moments[0] else { panic!("{moments:?}") };
        assert_eq!((play.video_id.as_str(), play.heard.as_slice()), ("a", &[(0.0, 1.5)][..]));
        assert_eq!(moments[1], Moment::Started);
        // A skip that never counted reports nothing.
        assert_eq!(listen.tick(3, "c", true, 200.0, 0.0), vec![Moment::Started]);
    }

    #[test]
    fn lead_artist_cuts_at_the_first_join() {
        assert_eq!(lead_artist(&[], "A, B & C"), "A");
        assert_eq!(lead_artist(&[("X".into(), None)], "A, B"), "X");
    }
}
