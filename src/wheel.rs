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
use slint::winit_030::winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent as WinitEvent};
use slint::winit_030::winit::keyboard::{Key, NamedKey};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, LogicalPosition, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

thread_local! {
    /// The scroll log, when `TONEARM_WHEEL` names a file: each wheel event
    /// as Windows sends it and each frame's move, in milliseconds since
    /// start, to find where scrolling stutters with real input.
    static LOG: RefCell<Option<(std::fs::File, Instant)>> = RefCell::new(
        std::env::var_os("TONEARM_WHEEL")
            .and_then(|path| std::fs::File::create(path).ok())
            .map(|file| (file, Instant::now())),
    );
}

/// Writes one line to the scroll log, if there is one.
pub(crate) fn log(line: std::fmt::Arguments) {
    LOG.with(|log| {
        if let Some((file, start)) = log.borrow_mut().as_mut() {
            use std::io::Write;
            let _ = writeln!(file, "{:.1} {line}", start.elapsed().as_secs_f64() * 1000.0);
        }
    });
}

/// Logical pixels per notch of a mouse wheel, and the touchpad's share of
/// one. Browsers scroll 100, which is too fast for these pages.
const LINE: f32 = 60.0;
/// How long a notch of a mouse wheel glides, before `NOTCH_SOFT` eases its
/// start and its end.
const NOTCH: Duration = Duration::from_millis(80);
const NOTCH_SOFT: f32 = 0.030;
/// How long each small step of a touchpad's stream glides: just past the
/// next one, 8 ms later with a finger down and 16 ms coasting, so the list
/// keeps with the finger. Followed softly: at 10 ms the speed surged with
/// every step and sagged before the next, a shudder in a recorded scroll
/// (frame to frame 0.064 of the speed); at 30 ms, coasting left as it was,
/// it is 0.055, still under 45 ms behind the finger.
const STREAM: Duration = Duration::from_millis(24);
const STREAM_SOFT: f32 = 0.030;
/// How softly a touchpad's coasting steps are followed.
const COAST_SOFT: f32 = 0.010;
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
/// ...and slowing down with this time constant, in seconds...
const BRIDGE_EASE: f32 = 0.2;
/// ...until it is this slow, in logical pixels a second, so it settles
/// rather than stopping dead. Cut off at `BRIDGE` while still going at
/// about 1000 px/s, a flick whose coasting never came ended in a jolt.
const BRIDGE_STOP: f32 = 120.0;
/// How long after the last step the distance gone on credit is still
/// owed. Windows can send a flick's coasting as one step half a second
/// late (recorded: 400 to 540 ms); it pays that back rather than setting
/// the list off again once it has settled.
const LATE: Duration = Duration::from_millis(700);
/// The longest a frame counts for, so a stall is not made up in one jump.
const FRAME: Duration = Duration::from_millis(50);

/// Scrolling in whole pixels of the screen. Slint rounds each text to one by
/// itself and draws pictures between them, so a page moved by part of a pixel
/// had its texts and covers jump at different frames, seen as it slowed down.
#[derive(Default)]
struct Whole {
    /// Scrolled but too little to show yet, per axis, in screen pixels.
    left: [f32; 2],
}

impl Whole {
    /// What to scroll now of `delta`, both in logical pixels.
    fn take(&mut self, delta: [f32; 2], scale: f32) -> [f32; 2] {
        std::array::from_fn(|a| {
            let all = self.left[a] + delta[a] * scale;
            self.left[a] = all - all.round();
            all.round() / scale
        })
    }
}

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
    /// A touchpad step against the way it was going, in the middle of a
    /// quick stream, waiting for the next to say whether it was a turn.
    held: Option<(Instant, [f32; 2])>,
}

/// How long a step against a touchpad's stream waits for the next one.
/// Precision touchpads now and then send one step the wrong way in the
/// middle of a stream (recorded: +1.5, +1.5, -6.9, +1.4, +1.5 lines 4 ms
/// apart), which turned the list round and lost what was still to come.
/// A real turn goes on the new way; one step and then the old way again
/// is dropped.
const TURN_WAIT: Duration = Duration::from_millis(60);

impl Pacer {
    /// A wheel step came in, in logical pixels.
    fn push(&mut self, now: Instant, delta: [f32; 2]) {
        let against = |dir: [f32; 2], d: [f32; 2]| (0..2).any(|a| d[a] * dir[a] < 0.0);
        if let Some((at, step)) = self.held.take() {
            // The step after a held one: the same way, a real turn, and
            // both count; the old way again, and the held one is dropped.
            let same = (0..2).any(|a| step[a] * delta[a] > 0.0);
            if same {
                self.apply(at, step);
            }
            self.apply(now, delta);
            return;
        }
        let quick = self.last.is_some_and(|last| now.saturating_duration_since(last) < TURN_WAIT);
        let touchpad = self.touchpad.is_some_and(|at| now.saturating_duration_since(at) < TOUCHPAD);
        if touchpad && quick && against(self.dir, delta) {
            self.held = Some((now, delta));
            return;
        }
        self.apply(now, delta);
    }

    /// A held step that no other followed in time: a real turn after all.
    fn release(&mut self, now: Instant) {
        if let Some((at, step)) = self.held {
            if now.saturating_duration_since(at) >= TURN_WAIT {
                self.held = None;
                self.apply(at, step);
            }
        }
    }

    fn apply(&mut self, now: Instant, delta: [f32; 2]) {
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
        // Softer while the finger streams; coasting keeps the quick follow
        // it had, so it holds an even speed and stops when it should.
        self.soft = if glide == STREAM { STREAM_SOFT } else if touchpad { COAST_SOFT } else { NOTCH_SOFT };
        self.stream = glide == STREAM;
        for axis in 0..2 {
            // Settled with credit still owed: this step pays it back, and
            // whatever it leaves owing is let go, so at most one step of
            // a new scroll the same way is taken by it.
            let settled = self.rate[axis] == 0.0 && self.pending[axis] * self.dir[axis] < 0.0;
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
            // A step smaller than the credit leaves the rest unpaid, or,
            // once settled, let go.
            if self.pending[axis] * self.dir[axis] <= 0.0 && (settled || delta[axis] != 0.0) {
                self.pending[axis] = 0.0;
            }
            self.rate[axis] = self.pending[axis] / glide.as_secs_f32();
        }
    }

    /// The scrolling to do at `now`, `elapsed` after the last time.
    fn take(&mut self, now: Instant, elapsed: Duration) -> [f32; 2] {
        self.release(now);
        let since = self
            .last
            .map_or(Duration::MAX, |last| now.saturating_duration_since(last));
        let coasts = self
            .touchpad
            .is_some_and(|at| now.saturating_duration_since(at) < LATE);
        let dt = elapsed.min(FRAME).as_secs_f32();
        let mut out = [0.0; 2];
        for axis in 0..2 {
            let want = self.rate[axis] * dt;
            let left = self.pending[axis] * self.dir[axis];
            let paced = if left > 0.0 && want.abs() < left {
                want
            } else if coasts
                && self.rate[axis] != 0.0
                && ((since < BRIDGE && self.rate[axis].abs() >= BRIDGE_SPEED)
                    || (left < 0.0 && self.rate[axis].abs() > BRIDGE_STOP))
            {
                // The glide ran out soon after fast scrolling: a coasting
                // step is on its way. Keep going, easing off, on credit.
                if self.stream {
                    self.rate[axis] = self.rate[axis].clamp(-BRIDGE_MOST, BRIDGE_MOST);
                }
                let want = self.rate[axis] * dt;
                self.rate[axis] *= (-dt / BRIDGE_EASE).exp();
                // What is left comes first, whatever the speed.
                want.abs().max(left) * self.dir[axis]
            } else if coasts && left < 0.0 {
                // Settled on credit: still, but owed for a while, in case
                // the coasting comes late (`LATE`).
                self.rate[axis] = 0.0;
                0.0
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
        self.held.is_none()
            && self.rate.iter().all(|r| *r == 0.0)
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
pub fn install<C: ComponentHandle + 'static>(
    ui: &C,
    scrolling: impl Fn(bool) + 'static,
    navigate: impl Fn(bool) + 'static,
    // Escape pressed, or the window lost focus.
    cancel: impl Fn() + 'static,
    // Where the mouse is in the window, in logical pixels; None once it leaves.
    pointer: impl Fn(Option<LogicalPosition>) + 'static,
    // A mouse button pressed anywhere, which a Slint TouchArea only hears when
    // it reaches it: false as it goes down, true once Slint has had it. A
    // finger put down counts as one.
    pressed: impl Fn(bool) + 'static,
    // A mouse button let go: what it did may have changed what is under the mouse.
    released: impl Fn() + 'static,
    pull: crate::overscroll::Pull,
) {
    // Whether Alt is held, for Alt with an arrow.
    let alt = Cell::new(false);
    let pacer = Rc::new(RefCell::new(Pacer::default()));
    let whole = RefCell::new(Whole::default());
    // When the touchpad last moved the page: fingers resting still on it
    // for a while no longer hold a pull.
    #[cfg(windows)]
    let touched: Cell<Option<Instant>> = Cell::new(None);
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
    let pressed = Rc::new(pressed);
    ui.window().on_winit_window_event(move |window, event| {
        crate::ui_timing::event(event);
        match event {
            WinitEvent::CursorLeft { .. } if keep_hover => EventResult::PreventDefault,
            WinitEvent::CursorLeft { .. } => {
                pointer(None);
                EventResult::Propagate
            }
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
            WinitEvent::MouseInput { state: ElementState::Pressed, .. } => {
                pressed(false);
                let pressed = pressed.clone();
                Timer::single_shot(Duration::ZERO, move || pressed(true));
                EventResult::Propagate
            }
            WinitEvent::Touch(touch) if touch.phase == TouchPhase::Started => {
                let at = touch.location.to_logical::<f32>(window.scale_factor() as f64);
                pointer(Some(LogicalPosition::new(at.x, at.y)));
                pressed(false);
                let pressed = pressed.clone();
                Timer::single_shot(Duration::ZERO, move || pressed(true));
                EventResult::Propagate
            }
            WinitEvent::MouseInput { state: ElementState::Released, .. } => {
                released();
                EventResult::Propagate
            }
            WinitEvent::ModifiersChanged(modifiers) => {
                alt.set(modifiers.state().alt_key());
                EventResult::Propagate
            }
            WinitEvent::Focused(false) => {
                cancel();
                EventResult::Propagate
            }
            WinitEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                cancel();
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
                pointer(Some(at));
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
                log(format_args!("wheel lines {x} {y}"));
                pacer.borrow_mut().push(now, [x * LINE, y * LINE]);
                window.with_winit_window(|w| w.request_redraw());
                EventResult::PreventDefault
            }
            // A frame is about to be drawn: the list moves first, and asks for
            // the next one until it is at rest. Asked of the window itself, as
            // Slint's own asking goes by a timer, not by the screen.
            WinitEvent::RedrawRequested => {
                // A precision touchpad, through DirectManipulation: the system
                // follows the finger and coasts; the list takes each frame's
                // change in where it has got to.
                #[cfg(windows)]
                if let Some(([x, y], goes_on)) = crate::touchpad::frame() {
                    let scale = window.scale_factor();
                    if x != 0.0 || y != 0.0 {
                        settle.busy();
                        let coasting = crate::touchpad::coasting();
                        touched.set(Some(Instant::now()));
                        let dy = pull.route(y / scale, cursor.get(), coasting, 1.0, Instant::now());
                        let [dx, dy] = whole.borrow_mut().take([x / scale, dy], scale);
                        if dx != 0.0 || dy != 0.0 {
                            window.dispatch_event(WindowEvent::PointerScrolled {
                                position: cursor.get(),
                                delta_x: dx,
                                delta_y: dy,
                            });
                        }
                    }
                    if goes_on {
                        window.with_winit_window(|w| w.request_redraw());
                    }
                }
                if !pacer.borrow().idle() {
                    let now = Instant::now();
                    let since = now - last.replace(now);
                    let [dx, dy] = pacer.borrow_mut().take(now, since);
                    log(format_args!("frame gap {:.1} move {dy:.1}", since.as_secs_f64() * 1000.0));
                    if dx != 0.0 || dy != 0.0 {
                        settle.busy();
                    }
                    // A wheel's notches come in big steps: they stretch the page half as far.
                    let dy = pull.route(dy, cursor.get(), false, 0.5, now);
                    let [dx, dy] = whole.borrow_mut().take([dx, dy], window.scale_factor());
                    if dx != 0.0 || dy != 0.0 {
                        window.dispatch_event(WindowEvent::PointerScrolled {
                            position: cursor.get(),
                            delta_x: dx,
                            delta_y: dy,
                        });
                    }
                    window.with_winit_window(|w| w.request_redraw());
                }
                #[cfg(windows)]
                let held = crate::touchpad::held()
                    && touched.get().is_some_and(|at| at.elapsed() < Duration::from_millis(250));
                #[cfg(not(windows))]
                let held = false;
                if pull.frame(held, Instant::now()) {
                    window.with_winit_window(|w| w.request_redraw());
                }
                EventResult::Propagate
            }
            // A touchpad that reports pixels scrolls the way Slint does it,
            // gliding a little after each step, which HOLD outlasts.
            WinitEvent::MouseWheel { delta, .. } => {
                log(format_args!("wheel pixels {delta:?}"));
                settle.busy();
                EventResult::Propagate
            }
            _ => EventResult::Propagate,
        }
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
    fn a_page_moves_by_whole_pixels_and_loses_none() {
        for scale in [1.0, 1.5] {
            let mut whole = Whole::default();
            let mut gone = 0.0;
            for i in 0..200 {
                let [_, y] = whole.take([0.0, 9.0 * 0.97f32.powi(i)], scale);
                assert!((y * scale - (y * scale).round()).abs() < 1e-3 && y >= 0.0);
                gone += y;
            }
            assert!((gone - 9.0 * (1.0 - 0.97f32.powi(200)) / 0.03).abs() <= 0.51, "{gone}");
        }
    }

    #[test]
    fn one_step_the_wrong_way_in_a_stream_is_dropped() {
        // As recorded: +1.5 lines every 4 ms, one -6.9, then +1.4 again.
        let mut steps: Vec<(u64, f32)> = (0..12).map(|i| (i * 4, 1.5 * LINE)).collect();
        steps.push((48, -6.9 * LINE));
        steps.extend((0..12).map(|i| (52 + i * 4, 1.4 * LINE)));
        let moved = run(&steps, 400);
        assert!(moved.iter().all(|m| *m >= 0.0), "{moved:?}");
        // Nor does it stall there: the speed holds through the stream.
        assert!(moved[6..14].iter().all(|m| *m > 0.7 * moved[5]), "{moved:?}");
    }

    #[test]
    fn a_real_turn_on_a_touchpad_still_turns() {
        let mut steps: Vec<(u64, f32)> = (0..12).map(|i| (i * 4, 1.5 * LINE)).collect();
        steps.extend((0..12).map(|i| (48 + i * 4, -1.5 * LINE)));
        let moved = run(&steps, 400);
        assert!(moved.iter().any(|m| *m < 0.0), "{moved:?}");
    }

    #[test]
    fn a_turn_with_nothing_after_it_still_counts() {
        let mut steps: Vec<(u64, f32)> = (0..12).map(|i| (i * 4, 1.5 * LINE)).collect();
        steps.push((48, -1.5 * LINE));
        let moved = run(&steps, 600);
        assert!(moved.iter().any(|m| *m < 0.0), "{moved:?}");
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
        // At most the steps, plus a glide easing off from its top speed.
        assert!((1448.0..1448.0 + BRIDGE_MOST * BRIDGE_EASE).contains(&total), "{total}");
        let last = moved.iter().rposition(|m| *m != 0.0).unwrap() * 8;
        // The glide eases from its top speed down to `BRIDGE_STOP`, then
        // the soft follow of a stream settles (about 45 ms).
        let glide = BRIDGE_EASE * (BRIDGE_MOST / BRIDGE_STOP).ln() * 1000.0;
        assert!(last as f32 <= 56.0 + glide + 60.0, "{last}");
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
        let moved = run(&[(0, -LINE), (300, -LINE), (310, -LINE)], 1000);
        assert!((moved.iter().sum::<f32>() + 3.0 * LINE).abs() < 0.01);
    }

    #[test]
    fn a_single_notch_eases_in_and_out() {
        let moved = run(&[(0, -LINE)], 600);
        let fastest = moved.iter().map(|m| m.abs()).fold(0.0, f32::max);
        // It picks up speed, and most of it is there within 130 ms...
        assert!(moved[0].abs() < fastest / 2.0, "{moved:?}");
        assert!(moved[..130 / 8].iter().sum::<f32>() < -0.85 * LINE, "{moved:?}");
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

    /// Plays a scroll log (`TONEARM_WHEEL`) back through the pacer, at the
    /// recorded frame times, and prints how unevenly the list moved while
    /// the touchpad streamed: how much its speed changed from frame to
    /// frame, against its speed.
    /// `TONEARM_REPLAY=<log> cargo test ... replay -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay() {
        let path = std::env::var("TONEARM_REPLAY").expect("TONEARM_REPLAY");
        let start = Instant::now();
        let mut pacer = Pacer::default();
        let mut last_frame = 0.0f64;
        let (mut change, mut speed, mut n) = (0.0f64, 0.0f64, 0);
        let mut prev: Option<f64> = None;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let p: Vec<&str> = line.split_whitespace().collect();
            let t: f64 = p[0].parse().unwrap();
            let at = start + Duration::from_secs_f64(t / 1000.0);
            if p[1] == "wheel" && p[2] == "lines" {
                let y: f32 = p[4].parse().unwrap();
                if pacer.idle() {
                    last_frame = t;
                }
                pacer.push(at, [0.0, y * LINE]);
            } else if p[1] == "frame" {
                let gap = t - last_frame;
                last_frame = t;
                if pacer.idle() {
                    prev = None;
                    continue;
                }
                let m = pacer.take(at, Duration::from_secs_f64(gap.max(0.0) / 1000.0))[1] as f64;
                if gap > 0.5 && gap < 20.0 && m.abs() > 0.5 {
                    let v = m / gap;
                    if let Some(pv) = prev {
                        change += (v - pv).abs();
                        speed += v.abs();
                        n += 1;
                    }
                    prev = Some(v);
                } else {
                    prev = None;
                }
            }
        }
        println!("frames {n}, unevenness {:.3}", change / speed.max(1e-9));
    }

    #[test]
    fn the_list_keeps_with_the_finger() {
        // A slow drag, 8 px every 8 ms: never more than 45 ms behind.
        let moved = run(&(0..50).map(|i| (i * 8, -8.0)).collect::<Vec<_>>(), 392);
        let behind = 50.0 * 8.0 + moved.iter().sum::<f32>();
        assert!(behind < 45.0, "{behind}");
    }
}
