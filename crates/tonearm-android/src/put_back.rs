//! Put my queue back, after a play replaced it (`tonearm_core::put_back`).

use crate::mix::Held;
use crate::playing_from::PlayingFrom;
use crate::{party, resume, Song, Tonearm};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tonearm_core::audio;
use tonearm_core::put_back::Left;
use tonearm_core::queue::Queue;

/// Where a queue came from: its playlist, whether it mixed, Now playing's
/// line, and the songs its radio added.
#[derive(Default)]
pub(crate) struct Came {
    origin: Option<String>,
    mix: bool,
    line: Option<PlayingFrom>,
    topped: HashSet<String>,
}

pub(crate) type PutBack = tonearm_core::put_back::PutBack<Song, Came>;

/// When songs queued by hand were last replaced, until the app says so.
static NOTE: Mutex<Option<Instant>> = Mutex::new(None);
/// Later than this it is no news: the app was closed meanwhile.
const NEWS: Duration = Duration::from_secs(10);

#[uniffi::export]
impl Tonearm {
    /// Whether songs queued by hand were just replaced, to say so. Once.
    pub fn take_queue_replaced(&self) -> bool {
        NOTE.lock().unwrap().take().is_some_and(|at| at.elapsed() < NEWS)
    }

    /// Whether Put my queue back shows.
    pub fn can_put_queue_back(&self) -> bool {
        self.put_back.lock().unwrap().offered(Instant::now()) && party::ticket().is_none() && self.remote_view().is_none()
    }

    /// The queue from before the last play, at its place. It plays if it
    /// was playing then, or something is now.
    pub fn put_queue_back(self: Arc<Self>) {
        if !self.can_put_queue_back() {
            return;
        }
        let Some(left) = self.put_back.lock().unwrap().take(Instant::now()) else { return };
        let play = left.playing || self.plays_here();
        // An editor's preview ends, with the queue it set aside.
        self.held.lock().unwrap().take();
        self.silence();
        self.note.lock().unwrap().clear();
        let Came { origin, mix, line, topped } = left.from;
        self.apply_queue(left.queue, left.position_ms, origin, mix);
        self.keep_playing_from(line);
        *self.topped.lock().unwrap() = topped;
        if play {
            self.play_waiting();
        }
    }
}

impl Tonearm {
    /// The user is about to replace the queue here, or the one `set_aside`
    /// for a preview.
    pub(crate) fn queue_replaced(&self, set_aside: Option<Held>) {
        // A Party has its own rules.
        if party::ticket().is_some() {
            return self.put_back.lock().unwrap().forget();
        }
        let left = match set_aside {
            Some(Held { session, playing }) => {
                let mut queue = Queue::default();
                session.put_in(&mut queue, resume::from_saved);
                Left {
                    queue,
                    position_ms: (session.position * 1000.0) as u64,
                    playing,
                    from: Came { origin: Some(session.from).filter(|f| !f.is_empty()), mix: session.mix, ..Came::default() },
                }
            }
            None => {
                let position_ms = self.place_ms(self.audio.status.state.load(Ordering::SeqCst));
                let playing = self.plays_here();
                let from = Came {
                    origin: self.playlist_origin.lock().unwrap().clone(),
                    mix: self.mix_mode.load(Ordering::SeqCst),
                    line: self.from.lock().unwrap().clone(),
                    topped: std::mem::take(&mut *self.topped.lock().unwrap()),
                };
                let queue = self.queue.lock().unwrap().take();
                Left { queue, position_ms, playing, from }
            }
        };
        let key = |from: &Option<PlayingFrom>| from.as_ref().map(|f| f.key.clone()).filter(|k| !k.is_empty());
        let next = key(&self.from_next.lock().unwrap());
        let again = next.is_some() && next == key(&left.from.line);
        if self.put_back.lock().unwrap().replaced(left, again, Instant::now()) {
            *NOTE.lock().unwrap() = Some(Instant::now());
        }
    }

    /// Whether this phone's own player plays, or is about to.
    fn plays_here(&self) -> bool {
        let state = self.play_hold.apply(self.audio.status.state.load(Ordering::SeqCst));
        self.loading.load(Ordering::SeqCst) || matches!(state, audio::PLAYING | audio::LOADING)
    }
}
