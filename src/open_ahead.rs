//! A mix's preview, opened at its place before anything changes: the song
//! playing carries on, on show and heard, until the preview can be.

use crate::{App, audio};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tonearm_core::{mix::Transition, next_song};

/// Seconds the song playing takes to give way.
const TAKE_OVER: f64 = 0.25;

/// The song being opened to play next, part way in.
pub(crate) struct Ahead {
    /// Names it to the audio engine.
    token: u64,
    song: String,
    /// Where it starts, in seconds.
    at: f32,
    /// Its length, once its stream is found.
    duration: f32,
    since: Instant,
    /// Plays it. None once that is under way.
    play: Option<Box<dyn FnOnce(&Rc<App>)>>,
}

impl App {
    /// Runs `play`, which plays `song` from `at` seconds in, once that is
    /// open; at once when nothing plays here to wait for.
    pub(crate) fn open_ahead(self: &Rc<Self>, song: String, at: f32, play: impl FnOnce(&Rc<App>) + 'static) {
        self.drop_ahead();
        let status = &self.audio.status;
        let sounding = status.generation.load(Ordering::SeqCst) == self.player.borrow().generation
            && status.state.load(Ordering::SeqCst) == audio::PLAYING;
        if !sounding || self.party_guest() {
            play(self);
            return;
        }
        // A song armed to follow would start in this one's place.
        self.hand_fade.borrow_mut().take();
        if self.fade_next.borrow_mut().take().is_some_and(|n| n.armed) {
            self.audio.unfollow();
        }
        let token = self.fade_token.get() + 1;
        self.fade_token.set(token);
        *self.ahead.borrow_mut() =
            Some(Ahead { token, song: song.clone(), at, duration: 0.0, since: Instant::now(), play: Some(Box::new(play)) });
        self.open_song(song, token, at as f64, move |app, duration| {
            let mut ahead = app.ahead.borrow_mut();
            let ahead = ahead.as_mut().filter(|a| a.token == token);
            ahead.map(|a| a.duration = duration).is_some()
        });
    }

    /// Something else was asked for: what is still opening won't play.
    pub(crate) fn drop_ahead(&self) {
        let waiting = self.ahead.borrow_mut().take_if(|a| a.play.is_some());
        if waiting.is_some() {
            self.preview_not_starting();
        }
    }

    /// Each tick while a song plays: whether one is being opened to take its
    /// place, and None, or whether it just did.
    pub(crate) fn ahead_check(self: &Rc<Self>) -> Option<bool> {
        let ready = {
            let ahead = self.ahead.borrow();
            let ahead = ahead.as_ref()?;
            self.audio.status.prepared.load(Ordering::SeqCst) == ahead.token || ahead.since.elapsed() > next_song::HAND_FADE_WAIT
        };
        Some(ready && self.play_ahead())
    }

    /// Plays the song being opened now, ready or not. False without one.
    pub(crate) fn play_ahead(self: &Rc<Self>) -> bool {
        let play = self.ahead.borrow_mut().as_mut().and_then(|a| a.play.take());
        let Some(play) = play else { return false };
        play(self);
        self.ahead.borrow_mut().take();
        true
    }

    /// Goes over to the song at `index` if it is the one opened ahead. False
    /// leaves it to be started from nothing.
    pub(crate) fn start_ahead(self: &Rc<Self>, index: usize) -> bool {
        let Some(ahead) = self.ahead.borrow_mut().take() else { return false };
        let status = &self.audio.status;
        let seconds = |ms: u64| ms as f32 / 1000.0;
        let left = next_song::hand_fade_seconds(
            true,
            1,
            status.state.load(Ordering::SeqCst) == audio::PLAYING,
            seconds(status.duration_ms.load(Ordering::SeqCst)),
            seconds(status.position_ms.load(Ordering::SeqCst)),
        );
        let wanted = {
            let player = self.player.borrow();
            player.queue.items().get(index).and_then(|i| i.video_id.as_ref()) == Some(&ahead.song)
                && player.resume_at.as_ref().is_some_and(|(id, at)| *id == ahead.song && *at == ahead.at)
        };
        if left.is_none() || !wanted || status.prepared.load(Ordering::SeqCst) != ahead.token {
            return false;
        }
        eprintln!("preview: open at {:.1} s after {} ms", ahead.at, ahead.since.elapsed().as_millis());
        self.moved_on(index, ahead.duration, |app, generation| {
            app.player.borrow_mut().resume_at = None;
            let plan = Transition { in_from: ahead.at as f64, ..Transition::fade(TAKE_OVER) };
            app.audio.crossfade(ahead.token, generation, plan);
        });
        true
    }
}
