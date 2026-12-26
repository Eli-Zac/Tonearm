//! The sleep timer, as the desktop's: the core's `sleep` module does the
//! timing, and the queue thread pauses when it runs out.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use tonearm_core::sleep::{self, Timer};

use crate::Tonearm;

/// The sleep timer as Now Playing shows it.
#[derive(uniffi::Record)]
pub struct SleepTimer {
    /// The choice in `lines` that is running, 0 for off.
    pub choice: u32,
    /// The time left, or "End of song". Empty when off.
    pub text: String,
    /// What the sheet offers now.
    pub lines: Vec<SleepLine>,
    /// Goes up each time the timer stops the music, so the app can say so
    /// once.
    pub stops: u64,
}

#[derive(uniffi::Record)]
pub struct SleepLine {
    pub choice: u32,
    pub name: String,
    /// Asks for a length, for `set_sleep_length`, instead of `set_sleep`.
    pub asks: bool,
}

#[uniffi::export]
impl Tonearm {
    /// Picks one of the timer's `lines`.
    pub fn set_sleep(&self, choice: u32) {
        self.change_sleep(|timer| timer.pick(choice as usize, Instant::now()));
    }

    /// Starts the timer with the length typed. Gives what is wrong with one
    /// it can't take.
    pub fn set_sleep_length(&self, typed: String) -> Option<String> {
        let Some(minutes) = sleep::parse_length(&typed) else {
            return Some(sleep::LENGTH_WRONG.into());
        };
        self.change_sleep(|timer| timer.pick_length(minutes, Instant::now()));
        None
    }

    /// What to type for `set_sleep_length`.
    pub fn sleep_length_hint(&self) -> String {
        sleep::LENGTH_HINT.into()
    }

    pub fn sleep_timer(&self) -> SleepTimer {
        let timer = *self.sleep.lock().unwrap();
        SleepTimer {
            choice: timer.choice() as u32,
            text: timer.text(Instant::now()),
            lines: timer
                .lines(crate::party::guest())
                .into_iter()
                .map(|(choice, name)| SleepLine { choice: choice as u32, name: name.into(), asks: choice == sleep::CUSTOM })
                .collect(),
            stops: self.sleep_stops.load(Ordering::SeqCst),
        }
    }
}

impl Tonearm {
    fn change_sleep(&self, change: impl FnOnce(&mut Timer)) {
        // A song armed to follow this one is called off by the next tick.
        let mut timer = self.sleep.lock().unwrap();
        change(&mut timer);
        self.audio.sleep_at(timer.stops_at());
    }

    /// Whether the music stops once the playing song ends.
    pub(crate) fn sleeps_after_song(&self) -> bool {
        let timer = *self.sleep.lock().unwrap();
        timer.stops_after(&*self.queue.lock().unwrap())
    }

    /// The same for a Party guest listening here, whose own queue isn't the
    /// one playing.
    pub(crate) fn sleeps_after_host_song(&self) -> bool {
        self.sleep.lock().unwrap().ends_with_song()
    }

    /// Pauses once a timed timer runs out. From the queue thread's tick.
    pub(crate) fn sleep_tick(self: &Arc<Self>) {
        let due = self.sleep.lock().unwrap().take_due(Instant::now());
        if !due {
            return;
        }
        if self.party_engine_borrowed() {
            self.pause_here();
        } else {
            // A song still being found must not start after all.
            self.stand_down();
        }
        self.sleep_done();
    }

    /// The timer ran out. The music has stopped or is pausing.
    pub(crate) fn sleep_done(&self) {
        self.change_sleep(|timer| *timer = Timer::default());
        self.sleep_stops.fetch_add(1, Ordering::SeqCst);
        self.changed();
    }
}
