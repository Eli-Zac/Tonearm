//! The one clock for what moves by itself in the window while music plays:
//! the lyrics' words, the playhead, the background and the playing bars. A
//! change to any of them draws the whole window again, so on timers of their
//! own, each asked for frames of its own; here those due go together.

use crate::App;
use slint::{Timer, TimerMode};
use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// What moves, in the order it does so in a step.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Mover {
    /// `App::tick`, which starts, stops and paces the rest.
    Tick,
    Words,
    Background,
    Bars,
}

const ALL: [Mover; 4] = [Mover::Tick, Mover::Words, Mover::Background, Mover::Bars];

#[derive(Default)]
pub(crate) struct Steps {
    timer: Timer,
    /// How often each moves, and when it last did. None while it is still.
    movers: [Cell<Option<(Duration, Instant)>>; ALL.len()],
}

impl Steps {
    pub(crate) fn begin(&self, app: Weak<App>, tick: Duration) {
        self.pace(Mover::Tick, Some(tick));
        self.timer.start(TimerMode::Repeated, tick, move || {
            if let Some(app) = app.upgrade() {
                app.step();
            }
        });
    }

    /// Moves `mover` this often from now on, or not at all.
    pub(crate) fn pace(&self, mover: Mover, every: Option<Duration>) {
        let place = &self.movers[mover as usize];
        if place.get().map(|(every, _)| every) == every {
            return;
        }
        place.set(every.map(|every| (every, Instant::now())));
        if let Some(step) = self.step().filter(|step| self.timer.running() && *step != self.timer.interval()) {
            self.timer.set_interval(step);
        }
    }

    pub(crate) fn moves(&self, mover: Mover) -> bool {
        self.movers[mover as usize].get().is_some()
    }

    /// As often as the quickest moves.
    pub(crate) fn step(&self) -> Option<Duration> {
        self.movers.iter().filter_map(|m| m.get()).map(|(every, _)| every).min()
    }

    /// Whether `mover` moves in the step at `now`.
    fn due(&self, mover: Mover, now: Instant) -> bool {
        let place = &self.movers[mover as usize];
        let (Some((every, last)), Some(step)) = (place.get(), self.step()) else { return false };
        let due = is_due(now.duration_since(last), every, step);
        if due {
            place.set(Some((every, now)));
        }
        due
    }
}

/// In the step nearest its time, not the first after it, which would be late
/// by up to a step each time.
fn is_due(since: Duration, every: Duration, step: Duration) -> bool {
    since + step / 2 >= every
}

impl App {
    fn step(self: &Rc<Self>) {
        crate::ui_timing::event_over();
        self.show_flow_ready();
        let now = Instant::now();
        for mover in ALL {
            // Asked as its turn comes: the tick may just have stopped it.
            if !self.steps.due(mover, now) {
                continue;
            }
            match mover {
                Mover::Tick => crate::ui_timing::time("tick", || self.tick()),
                Mover::Words => self.words_step(),
                Mover::Background => self.wave_step(),
                Mover::Bars => self.bars_step(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many steps of `step` ms have something move in them over a second,
    /// and how often each of `every` does.
    fn second(step: u64, every: &[u64]) -> (usize, Vec<usize>) {
        let ms = Duration::from_millis;
        let mut last = vec![0; every.len()];
        let mut moved = vec![0; every.len()];
        let mut frames = 0;
        for now in (step..=1000).step_by(step as usize) {
            let mut any = false;
            for (i, every) in every.iter().enumerate() {
                if is_due(ms(now - last[i]), ms(*every), ms(step)) {
                    last[i] = now;
                    moved[i] += 1;
                    any = true;
                }
            }
            frames += any as usize;
        }
        (frames, moved)
    }

    #[test]
    fn slower_movers_share_the_quickest_ones_frames() {
        let (frames, moved) = second(16, &[33, 16, 66, 66]);
        assert_eq!(frames, 62);
        assert_eq!(moved, [31, 62, 15, 15]);
    }

    #[test]
    fn nothing_moves_quicker_than_asked_when_the_quickest_stops() {
        assert_eq!(second(33, &[33, 66]), (30, vec![30, 15]));
        assert_eq!(second(66, &[250, 66]), (15, vec![3, 15]));
    }
}
