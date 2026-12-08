//! Smooth wheel scrolling, done here rather than by Slint.
//!
//! A precision touchpad's coasting reaches the window as one large wheel
//! step every 40 to 250 ms, and the first comes 150 to 350 ms after the
//! finger leaves the pad, carrying the distance owed for that wait. Slint
//! glides each step out over 180 ms, slowing to a stop, so the list stopped
//! and lurched forward several times a second. Here every step is spread
//! out in time instead, and when one runs out soon after fast scrolling,
//! the list keeps going, easing off, on credit: the late step pays it back.
//!
//! The list moves once for every frame drawn, just before it is, so on any
//! screen each frame shows it a little further on.

use slint::platform::WindowEvent;
use slint::winit_030::winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent as WinitEvent};
use slint::winit_030::winit::keyboard::{Key, NamedKey};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, LogicalPosition, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Logical pixels per notch of a mouse wheel, and the touchpad's share of
/// one: what browsers scroll.
const LINE: f32 = 100.0;
/// How long a notch of a mouse wheel glides, before `NOTCH_SOFT` eases its
/// start and its end.
const NOTCH: Duration = Duration::from_millis(80);
const NOTCH_SOFT: f32 = 0.030;
/// How long each small step of a touchpad's stream glides: just past the
/// next one, 8 ms later with a finger down and 16 ms coasting, so the list
/// keeps with the finger.
const STREAM: Duration = Duration::from_millis(28);
const STREAM_SOFT: f32 = 0.010;
/// A touchpad step that comes this long after the one before it is late
/// coasting, and glides until the next one is due.
const SPACED: std::ops::RangeInclusive<Duration> =
    Duration::from_millis(50)..=Duration::from_millis(250);
/// How long a big touchpad step glides that comes after a longer wait:
/// coasting sent all at once.
const COAST: Duration = Duration::from_millis(190);
/// Steps this soon after one only a touchpad sends (part of a notch) are
/// the touchpad's too, whole notches or not.
const TOUCHPAD: Duration = Duration::from_millis(1000);
/// The list keeps going on credit only this soon after the last step...
const BRIDGE: Duration = Duration::from_millis(350);
/// ...only when it was going at least this fast then, in logical pixels a
/// second...
const BRIDGE_SPEED: f32 = 2000.0;
/// ...no faster than this once the finger's stream ends, so a finger that
/// stops dead doesn't send the list far...
const BRIDGE_MOST: f32 = 6000.0;
/// ...and slowing down with this time constant, in seconds.
const BRIDGE_EASE: f32 = 0.2;
/// The longest a frame counts for, so a stall is not made up in one jump.
const FRAME: Duration = Duration::from_millis(50);

/// The scrolling still to do, and how fast to do it.
#[derive(Default)]
struct Pacer {
    /// Still to scroll, per axis. Past zero, against `dir`, it is credit:
    /// scrolled ahead of the steps, for the next one to pay back.
    pending: [f32; 2],
    /// Which way each axis last went: 1, -1, or 0 before any step.
    dir: [f32; 2],
    // Logical pixels a second, per axis.
    rate: [f32; 2],
    /// Paced out but not shown yet: the list follows this softly, so it
    /// picks up speed and comes to rest instead of starting and stopping.
    owed: [f32; 2],
    /// How softly, in seconds.
    soft: f32,
    last: Option<Instant>,
    /// When a step only a touchpad sends last came.
    touchpad: Option<Instant>,
    /// The last step was one of a touchpad's quick stream.
    stream: bool,
}

impl Pacer {
    /// A wheel step came in, in logical pixels.
    fn push(&mut self, now: Instant, delta: [f32; 2]) {
        let gap = self.last.map(|last| now.saturating_duration_since(last));
        self.last = Some(now);
        let part = delta.iter().any(|d| (d / LINE - (d / LINE).round()).abs() > 0.001);
        if part {
            self.touchpad = Some(now);
        }
        let touchpad = self
            .touchpad
            .is_some_and(|at| now.saturating_duration_since(at) < TOUCHPAD);
        if touchpad {
            self.touchpad = Some(now);
        }
        let big = delta.iter().any(|d| d.abs() > LINE);
        let quick = gap.is_some_and(|g| g < *SPACED.start());
        let glide = match gap.filter(|g| SPACED.contains(g)) {
            _ if !touchpad => NOTCH,
            Some(gap) => gap,
            None if big && !quick => COAST,
            None => STREAM,
        };
        self.soft = if touchpad { STREAM_SOFT } else { NOTCH_SOFT };
        self.stream = glide == STREAM;
        for axis in 0..2 {
            if delta[axis] != 0.0 {
                // Turning around drops what was still to come that way,
                // and any credit.
                if delta[axis] * self.dir[axis] < 0.0 {
                    self.pending[axis] = 0.0;
                    self.owed[axis] = 0.0;
                }
                self.dir[axis] = delta[axis].signum();
                self.pending[axis] += delta[axis];
            }
            // A step smaller than the credit leaves the rest unpaid.
            if self.pending[axis] * self.dir[axis] <= 0.0 {
                self.pending[axis] = 0.0;
            }
            self.rate[axis] = self.pending[axis] / glide.as_secs_f32();
        }
    }

    /// The scrolling to do at `now`, `elapsed` after the last time.
    fn take(&mut self, now: Instant, elapsed: Duration) -> [f32; 2] {
        let since = self
            .last
            .map_or(Duration::MAX, |last| now.saturating_duration_since(last));
        let coasts = self
            .touchpad
            .is_some_and(|at| now.saturating_duration_since(at) < BRIDGE);
        let dt = elapsed.min(FRAME).as_secs_f32();
        let mut out = [0.0; 2];
        for axis in 0..2 {
            let want = self.rate[axis] * dt;
            let left = self.pending[axis] * self.dir[axis];
            let paced = if left > 0.0 && want.abs() < left {
                want
            } else if coasts && since < BRIDGE && (left < 0.0 || self.rate[axis].abs() >= BRIDGE_SPEED) {
                // The glide ran out soon after fast scrolling: a coasting
                // step is on its way. Keep going, easing off, on credit.
                if self.stream {
                    self.rate[axis] = self.rate[axis].clamp(-BRIDGE_MOST, BRIDGE_MOST);
                }
                let want = self.rate[axis] * dt;
                self.rate[axis] *= (-dt / BRIDGE_EASE).exp();
                // What is left comes first, whatever the speed.
                want.abs().max(left) * self.dir[axis]
            } else {
                // Done. Credit the steps never paid back is let go.
                let rest = left.max(0.0) * self.dir[axis];
                self.pending[axis] = rest;
                self.rate[axis] = 0.0;
                rest
            };
            self.pending[axis] -= paced;
            self.owed[axis] += paced;
            out[axis] = if self.rate[axis] == 0.0 && self.owed[axis].abs() < 0.2 {
                self.owed[axis]
            } else {
                self.owed[axis] * (1.0 - (-dt / self.soft.max(0.001)).exp())
            };
            self.owed[axis] -= out[axis];
        }
        out
    }

    fn idle(&self) -> bool {
        self.rate.iter().all(|r| *r == 0.0)
            && self.pending.iter().all(|p| p.abs() < 0.01)
            && self.owed.iter().all(|o| *o == 0.0)
    }
}

/// How long after the list last moved hover effects come back. A
/// touchpad's coasting can pause about this long between steps, and the
/// list must not count as still in the middle of one.
const HOLD: Duration = Duration::from_millis(300);

/// Takes the window's wheel steps over from Slint and scrolls smoothly.
/// `scrolling` hears when scrolling starts, and when it has stopped for
/// `HOLD` (or the mouse moved once the list was still), so lists can hold
/// their hover effects meanwhile. A row lighting up as it slid under the
/// cursor made Windows send a touchpad flick's coasting as one jump half a
/// second late, rather than the stream of small steps it sends elsewhere.
///
/// The same hook (a window has one) takes the system's back and forward:
/// the mouse's side buttons, Alt with the left and right arrows, and a
/// keyboard's own Back and Forward keys, telling `navigate` (true for
/// forward), as a browser does.
pub fn install<C: ComponentHandle + 'static>(ui: &C, scrolling: impl Fn(bool) + 'static, navigate: impl Fn(bool) + 'static) {
    // Whether Alt is held, for Alt with an arrow.
    let alt = Cell::new(false);
    let pacer = Rc::new(RefCell::new(Pacer::default()));
    // Where the mouse is, in logical pixels: the scrolling goes there.
    let cursor = Rc::new(Cell::new(LogicalPosition::default()));
    // When the list was last moved.
    let last = Cell::new(Instant::now());
    let settle = Rc::new(Settle {
        active: Cell::new(false),
        timer: Timer::default(),
        notify: Box::new(scrolling),
    });
    // For tests driving a copy with posted mouse moves: Windows sends a
    // mouse leave at once, as the real cursor is elsewhere, which would
    // drop hover (and tooltips) straight away.
    let keep_hover = std::env::var_os("TONEARM_TEST_HOVER").is_some();
    ui.window().on_winit_window_event(move |window, event| match event {
        WinitEvent::CursorLeft { .. } if keep_hover => EventResult::PreventDefault,
        WinitEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Back, .. } => {
            navigate(false);
            EventResult::PreventDefault
        }
        WinitEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Forward, .. } => {
            navigate(true);
            EventResult::PreventDefault
        }
        // Their release, so nothing under the cursor hears half a click.
        WinitEvent::MouseInput { button: MouseButton::Back | MouseButton::Forward, .. } => EventResult::PreventDefault,
        WinitEvent::ModifiersChanged(modifiers) => {
            alt.set(modifiers.state().alt_key());
            EventResult::Propagate
        }
        WinitEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
            let way = match &event.logical_key {
                Key::Named(NamedKey::BrowserBack) => Some(false),
                Key::Named(NamedKey::BrowserForward) => Some(true),
                Key::Named(NamedKey::ArrowLeft) if alt.get() => Some(false),
                Key::Named(NamedKey::ArrowRight) if alt.get() => Some(true),
                _ => None,
            };
            match way {
                Some(forward) => {
                    navigate(forward);
                    EventResult::PreventDefault
                }
                None => EventResult::Propagate,
            }
        }
        WinitEvent::CursorMoved { position, .. } => {
            let scale = window.scale_factor();
            let at = LogicalPosition::new(position.x as f32 / scale, position.y as f32 / scale);
            let before = cursor.replace(at);
            // The hand is back on the mouse: hover at once. Windows also
            // sends moves that go nowhere, which do not count.
            let moved = (at.x - before.x).abs() + (at.y - before.y).abs() > 1.0;
            if moved && pacer.borrow().idle() {
                settle.end();
            }
            EventResult::Propagate
        }
        WinitEvent::MouseWheel {
            delta: MouseScrollDelta::LineDelta(x, y),
            ..
        } => {
            settle.busy();
            let now = Instant::now();
            if pacer.borrow().idle() {
                last.set(now);
            }
            pacer.borrow_mut().push(now, [x * LINE, y * LINE]);
            window.with_winit_window(|w| w.request_redraw());
            EventResult::PreventDefault
        }
        // A frame is about to be drawn: the list moves first, and asks for
        // the next one until it is at rest. Asked of the window itself, as
        // Slint's own asking goes by a timer, not by the screen.
        WinitEvent::RedrawRequested => {
            if !pacer.borrow().idle() {
                let now = Instant::now();
                let [dx, dy] = pacer.borrow_mut().take(now, now - last.replace(now));
                if dx != 0.0 || dy != 0.0 {
                    settle.busy();
                    window.dispatch_event(WindowEvent::PointerScrolled {
                        position: cursor.get(),
                        delta_x: dx,
                        delta_y: dy,
                    });
                }
                window.with_winit_window(|w| w.request_redraw());
            }
            EventResult::Propagate
        }
        // A touchpad that reports pixels scrolls the way Slint does it,
        // gliding a little after each step, which HOLD outlasts.
        WinitEvent::MouseWheel { .. } => {
            settle.busy();
            EventResult::Propagate
        }
        _ => EventResult::Propagate,
    });
}

/// Whether the list is scrolling, as `install` reports it.
struct Settle {
    active: Cell<bool>,
    timer: Timer,
    notify: Box<dyn Fn(bool)>,
}

impl Settle {
    /// The list moved: scrolling, until it has been still for `HOLD`.
    fn busy(self: &Rc<Self>) {
        if !self.active.replace(true) {
            (self.notify)(true);
        }
        let this = Rc::downgrade(self);
        self.timer.start(TimerMode::SingleShot, HOLD, move || {
            if let Some(this) = this.upgrade() {
                this.end();
            }
        });
    }

    fn end(&self) {
        self.timer.stop();
        if self.active.replace(false) {
            (self.notify)(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a pacer through steps given as (ms after the start, pixels),
    /// ticking every 8 ms, and returns how far each tick scrolled.
    fn run(steps: &[(u64, f32)], until: u64) -> Vec<f32> {
        let start = Instant::now();
        let mut pacer = Pacer::default();
        let mut moved = Vec::new();
        let mut next = steps.iter().peekable();
        let mut t = 0;
        while t <= until {
            while let Some((at, px)) = next.next_if(|(at, _)| *at <= t) {
                pacer.push(start + Duration::from_millis(*at), [0.0, *px]);
            }
            let now = start + Duration::from_millis(t);
            moved.push(pacer.take(now, Duration::from_millis(8))[1]);
            t += 8;
        }
        moved
    }

    #[test]
    fn touchpad_coasting_keeps_an_even_speed() {
        // As recorded from a precision touchpad: a quick stream while the
        // finger is down, then, coasting, a big step every 190 ms.
        let mut steps: Vec<(u64, f32)> = (0..8).map(|i| (i * 8, -310.0)).collect();
        steps.extend((1..=5).map(|i| (56 + i * 190, -3010.0)));
        let moved = run(&steps, 56 + 5 * 190);
        // From the flick to the last coasting step, the list never stops,
        // not even when the finger leaves the pad...
        let all = &moved[..((56 + 5 * 190) / 8)];
        assert!(all.iter().all(|m| *m < 0.0), "{moved:?}");
        // ...and while it coasts, it hardly changes speed.
        let between = &moved[((56 + 190) / 8 + 5)..((56 + 5 * 190) / 8)];
        let fastest = between.iter().map(|m| m.abs()).fold(0.0, f32::max);
        let slowest = between.iter().map(|m| m.abs()).fold(f32::MAX, f32::min);
        assert!(fastest / slowest < 1.5, "{fastest} / {slowest}");
    }

    #[test]
    fn a_late_first_coasting_step_does_not_stop_the_list() {
        // As recorded: the finger leaves the pad, and the first coasting
        // step comes 315 ms later, carrying the distance for the wait.
        // Then the coasting tails off, as it does, in ever smaller steps.
        let mut steps: Vec<(u64, f32)> = (0..8).map(|i| (i * 8, -181.0)).collect();
        let mut at = 56 + 315;
        for px in [-6000.0, -1500.0, -500.0, -150.0, -60.0, -30.0] {
            steps.push((at, px));
            at += 110;
        }
        let moved = run(&steps, 56 + 315 + 110);
        assert!(moved.iter().all(|m| *m < 0.0), "{moved:?}");
        // All of it is scrolled in the end, and little more.
        let input: f32 = -steps.iter().map(|s| s.1).sum::<f32>();
        let total: f32 = -run(&steps, 3000).iter().sum::<f32>();
        assert!(total >= input - 1.0 && total < input * 1.1, "{total} of {input}");
    }

    #[test]
    fn credit_is_bounded_when_no_coasting_comes() {
        // A fast flick, then nothing (a touchpad always coasts after one,
        // but if not): the list goes on a little, then stops for good.
        let steps: Vec<(u64, f32)> = (0..8).map(|i| (i * 8, -181.0)).collect();
        let moved = run(&steps, 2000);
        let total: f32 = -moved.iter().sum::<f32>();
        assert!((1448.0..1448.0 * 1.75).contains(&total), "{total}");
        let last = moved.iter().rposition(|m| *m != 0.0).unwrap() * 8;
        assert!(last <= 56 + 350 + 120, "{last}");
    }

    #[test]
    fn turning_around_drops_the_rest() {
        let steps = [(0, -121.0), (8, -400.0), (16, -900.0), (200, -3000.0), (390, 250.0)];
        let moved = run(&steps, 1000);
        // After the turn, nothing more goes down, and exactly the new
        // step goes up.
        let after = &moved[(392 / 8)..];
        assert!(after.iter().all(|m| *m >= 0.0), "{after:?}");
        assert!((after.iter().sum::<f32>() - 250.0).abs() < 0.01);
    }

    #[test]
    fn slow_scrolling_is_exact() {
        // Mouse notches: no credit, every pixel arrives and no more.
        let moved = run(&[(0, -100.0), (300, -100.0), (310, -100.0)], 1000);
        assert!((moved.iter().sum::<f32>() + 300.0).abs() < 0.01);
    }

    #[test]
    fn a_single_notch_eases_in_and_out() {
        let moved = run(&[(0, -100.0)], 600);
        let fastest = moved.iter().map(|m| m.abs()).fold(0.0, f32::max);
        // It picks up speed, and most of it is there within 130 ms...
        assert!(moved[0].abs() < fastest / 2.0, "{moved:?}");
        assert!(moved[..130 / 8].iter().sum::<f32>() < -85.0, "{moved:?}");
        // ...then it slows to a stop, never faster again.
        let top = moved.iter().position(|m| m.abs() == fastest).unwrap();
        assert!(moved[top..].windows(2).all(|w| w[1].abs() <= w[0].abs() + 0.2), "{moved:?}");
        assert!(moved.iter().rposition(|m| *m != 0.0).unwrap() * 8 < 320, "{moved:?}");
    }

    #[test]
    fn a_fast_wheel_does_not_run_on() {
        let steps: Vec<(u64, f32)> = (0..10).map(|i| (i * 15, -300.0)).collect();
        assert!((run(&steps, 1500).iter().sum::<f32>() + 3000.0).abs() < 0.01);
    }

    #[test]
    fn the_list_keeps_with_the_finger() {
        // A slow drag, 8 px every 8 ms: never more than 45 ms behind.
        let moved = run(&(0..50).map(|i| (i * 8, -8.0)).collect::<Vec<_>>(), 392);
        let behind = 50.0 * 8.0 + moved.iter().sum::<f32>();
        assert!(behind < 45.0, "{behind}");
    }
}
