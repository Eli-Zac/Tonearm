//! The time the lyrics show. The tick reads the player's place in steps that
//! can be a few hundredths of a second old, so words filling by it stalled and
//! ran on many times a second. This clock runs on by itself and only leans
//! towards each reading. It moves the window 60 times a second while words are
//! being sung, and hardly at all the rest of the time.

use crate::App;
use slint::{Timer, TimerMode};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tonearm_core::lyrics::{Line, Syllable};

/// A step while words are being sung. Their soft edge hides steps this small.
const STEP: Duration = Duration::from_millis(16);
/// How often the time moves while nothing on screen follows it closely.
const IDLE: Duration = Duration::from_millis(250);
/// A reading further off than this is a jump (a seek), not lateness.
const JUMP_MS: f64 = 150.0;
/// How far each reading pulls the clock towards it.
const LEAN: f64 = 0.2;
/// How long a sung word takes to settle back down after its end
/// (`SyllableView` in app.slint).
const RISE_MS: u32 = 700;
/// Longer than the tick, so the steps start before the first word does.
const AHEAD_MS: u32 = 50;

pub(crate) struct LyricsClock {
    /// The time shown in ms, and when it was that.
    at: Cell<(f64, Instant)>,
    moved: Cell<Instant>,
    /// The time last shown, and whether the main window's lyrics show it.
    shown: Cell<i32>,
    in_main: Cell<bool>,
    timer: Timer,
}

impl Default for LyricsClock {
    fn default() -> Self {
        let now = Instant::now();
        LyricsClock {
            at: Cell::new((0.0, now)),
            moved: Cell::new(now),
            shown: Cell::new(0),
            in_main: Cell::new(false),
            timer: Timer::default(),
        }
    }
}

impl LyricsClock {
    /// The time to show for the player's place `heard`.
    pub(crate) fn read(&self, heard: u64, playing: bool) -> i32 {
        let heard = heard as f64;
        let shown = if playing { lean(self.now(), heard) } else { heard };
        self.at.set((shown, Instant::now()));
        shown as i32
    }

    /// The last reading, run on. A stalled window doesn't run it far.
    fn now(&self) -> f64 {
        let (at, since) = self.at.get();
        at + since.elapsed().as_secs_f64().min(0.2) * 1000.0
    }

    pub(crate) fn stop(&self) {
        self.timer.stop();
    }
}

impl App {
    /// Shows the time `now`. While `singing`, steps of its own carry it on;
    /// otherwise the window is only touched when something follows the time
    /// (`due`) and now and then. The mini player shows it too, and alone
    /// while the main window's lyrics aren't seen (`in_main`).
    pub(crate) fn show_lyrics_time(self: &Rc<Self>, now: i32, singing: bool, due: bool, in_main: bool) {
        let clock = &self.lyrics_clock;
        clock.in_main.set(in_main);
        if singing {
            if !clock.timer.running() {
                let weak = Rc::downgrade(self);
                clock.timer.start(TimerMode::Repeated, STEP, move || {
                    if let Some(app) = weak.upgrade() {
                        app.set_lyrics_time(app.lyrics_clock.now() as i32);
                    }
                });
            }
        } else {
            clock.timer.stop();
        }
        let back = now < clock.shown.get();
        if due || (!singing && (back || clock.moved.get().elapsed() >= IDLE)) {
            clock.moved.set(Instant::now());
            self.set_lyrics_time(now);
        }
    }

    fn set_lyrics_time(&self, now: i32) {
        self.lyrics_clock.shown.set(now);
        if self.lyrics_clock.in_main.get() {
            self.ui.set_lyrics_time(now);
        }
        self.mini_lyrics_time(now);
    }
}

fn lean(running: f64, heard: f64) -> f64 {
    let off = heard - running;
    if off.abs() > JUMP_MS {
        heard
    } else {
        running + off * LEAN
    }
}

/// Whether a word of `lines` is filling or rising at `now`.
pub(crate) fn singing(lines: &[Line], now: i32) -> bool {
    let now = now.max(0) as u32;
    let within = |words: &[Syllable]| match (words.first(), words.last()) {
        (Some(first), Some(last)) => {
            let end = last.end + RISE_MS;
            (first.start.saturating_sub(AHEAD_MS)..end + AHEAD_MS).contains(&now)
        }
        _ => false,
    };
    lines.iter().any(|line| within(&line.syllables) || within(&line.background))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_readings_hardly_move_the_clock() {
        // Each reading up to 33 ms old: the clock never goes back.
        let mut shown = 1000.0;
        for (tick, late) in [0.0, 33.0, 12.0, 25.0, 3.0, 33.0].iter().enumerate() {
            let truth = 1033.0 + 33.0 * tick as f64;
            let next = lean(shown + 33.0, truth - late);
            assert!(next > shown + 20.0 && next < shown + 46.0, "{shown} to {next}");
            shown = next;
        }
        // A seek is followed at once.
        assert_eq!(lean(1000.0, 60_000.0), 60_000.0);
        assert_eq!(lean(60_000.0, 1000.0), 1000.0);
    }

    #[test]
    fn only_timed_words_are_sung() {
        let word = |start, end| Syllable { start, end, text: "la ".into() };
        let timed = Line { start: 1000, end: 3000, syllables: vec![word(1000, 1400), word(1500, 2000)], ..Line::default() };
        let whole = Line { start: 5000, end: 8000, ..Line::default() };
        let lines = [timed, whole];
        assert!(!singing(&lines, 500));
        assert!(singing(&lines, 1000) && singing(&lines, 2000));
        assert!(singing(&lines, 2600));
        assert!(!singing(&lines, 2800) && !singing(&lines, 6000));
    }
}
