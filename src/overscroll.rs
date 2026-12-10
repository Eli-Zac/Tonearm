//! Scrolling on past the page's top or bottom pulls the page instead: it
//! gives less the further it goes, and eases back once let go.
//!
//! The pull is kept as the distance scrolled past the edge, and shown
//! through a rubber band, `(1 - 1 / (d * C / h + 1)) * h / C` for distance
//! `d` and the page's height `h`, so a short pull follows the scroll almost
//! one for one and a long one barely moves (the curve iOS's scroll views
//! use). Letting go, a critically damped spring takes it back to the edge
//! without going past.

use slint::LogicalPosition;
use std::cell::Cell;
use std::time::{Duration, Instant};

/// The page list, as the window sees it.
pub struct PageList {
    /// Whether a point in the window is over the page, with nothing on top.
    pub under: Box<dyn Fn(LogicalPosition) -> bool>,
    /// Its scroll (Slint's `content-y`), its lowest scroll and its height.
    pub scroll: Box<dyn Fn() -> [f32; 3]>,
    pub set_scroll: Box<dyn Fn(f32)>,
    /// Slides the whole list down (positive) or up. Its scroll stays in
    /// range: Slint's list scrolls itself back from past its end.
    pub set_pull: Box<dyn Fn(f32)>,
}

/// Pulls the page list past its ends.
pub struct Pull {
    list: PageList,
    band: Overscroll,
    /// The scroll the pull began at, so a page opened meanwhile drops it.
    began: Cell<f32>,
    /// When the last scroll came, to tell coasting's speed.
    last: Cell<Option<Instant>>,
    /// This flick's coasting has bounced off an edge: the rest is spent.
    spent: Cell<bool>,
}

impl Pull {
    pub fn new(list: PageList) -> Self {
        Pull {
            list,
            band: Overscroll::default(),
            began: Cell::new(0.0),
            last: Cell::new(None),
            spent: Cell::new(false),
        }
    }

    /// A scroll of `dy` (positive toward the top) with the cursor `at`,
    /// `coasting` when it is a flick's momentum rather than the hand's, and
    /// `give` the share of it past the edge that stretches the page.
    /// Returns what is left for Slint to scroll.
    pub fn route(&self, dy: f32, at: LogicalPosition, coasting: bool, give: f32, now: Instant) -> f32 {
        if dy == 0.0 {
            return 0.0;
        }
        let since = self.last.replace(Some(now)).map(|then| now.saturating_duration_since(then).as_secs_f32());
        if !coasting {
            self.spent.set(false);
        }
        // Momentum never stretches the page: hitting the edge it bounces
        // once, and the rest of the coasting is spent.
        if coasting && (self.band.pulled() || self.spent.get()) {
            if !self.spent.replace(true) && self.band.pulled() {
                // Let go of a stretch: it goes on at the fingers' speed and
                // springs back straight away, in one movement.
                let dt = since.unwrap_or(1.0 / 60.0).clamp(0.004, 0.05);
                let outward = dy.signum() == self.band.side();
                self.band.kick(if outward { (dy / dt).clamp(-KICK_MOST, KICK_MOST) } else { 0.0 });
            }
            return 0.0;
        }
        let was = self.band.pulled();
        let dy = self.band.pay(dy, now);
        if was && !self.band.pulled() {
            (self.list.set_pull)(0.0);
        }
        if dy == 0.0 || !(self.list.under)(at) {
            return dy;
        }
        let [y, low, _] = (self.list.scroll)();
        let at_edge = if dy > 0.0 { y >= -0.5 } else { y <= low.min(0.0) + 0.5 };
        if !at_edge {
            return dy;
        }
        if !self.band.pulled() {
            // Slint's scroll sometimes stops a little past the top: the
            // pull starts from the edge itself.
            let y = if dy > 0.0 && y > 0.0 {
                (self.list.set_scroll)(0.0);
                0.0
            } else {
                y
            };
            self.began.set(y);
        }
        crate::wheel::log(format_args!("pull {dy:.1} coasting {coasting} at {y:.1}"));
        if coasting {
            // On past the edge at the speed it came in.
            let dt = since.unwrap_or(1.0 / 60.0).clamp(0.004, 0.05);
            let speed = dy / dt;
            // The last of the coasting, too slow to see, ends it quietly.
            if speed.abs() > KICK_LEAST {
                self.band.kick(speed.clamp(-KICK_MOST, KICK_MOST));
            }
            self.spent.set(true);
        } else {
            self.band.pull(dy * give, now);
        }
        0.0
    }

    /// Each frame: shows the pull, easing it back once let go. True while
    /// it wants more frames.
    pub fn frame(&self, held: bool, now: Instant) -> bool {
        if !self.band.pulled() {
            return false;
        }
        let [y, _, h] = (self.list.scroll)();
        if (y - self.began.get()).abs() > 1.0 {
            crate::wheel::log(format_args!("pull dropped: scroll moved to {y:.1}"));
            self.band.reset();
            (self.list.set_pull)(0.0);
            return false;
        }
        let (pull, moving) = self.band.frame(h, held, now);
        crate::wheel::log(format_args!("pull shown {pull:.1} held {held}"));
        (self.list.set_pull)(pull);
        moving
    }
}

/// How hard the band resists: the higher, the sooner it stiffens.
const C: f32 = 0.55;
/// The furthest the page ever goes, in logical pixels, however hard the
/// scroll. A touchpad swipe sends 100 to 160 pixels a frame, which with
/// the page's own height as the band's reach pulled it 400 pixels.
const REACH: f32 = 160.0;
/// The spring's speed back, per second: about half a second home.
const SPRING: f32 = 12.0;
/// A pull no scroll has added to for this long has been let go.
const LET_GO: Duration = Duration::from_millis(100);
/// The fastest coasting into an edge bounces off, in pixels a second:
/// about 60 pixels out at most.
const KICK_MOST: f32 = 3000.0;
/// Slower than this, coasting reaching an edge just stops, in pixels a second.
const KICK_LEAST: f32 = 200.0;

/// How far past an edge the page is pulled, and its easing back.
#[derive(Default)]
pub struct Overscroll {
    /// Distance scrolled past the edge, in logical pixels: positive past
    /// the top, negative past the bottom.
    past: Cell<f32>,
    /// Its speed while easing back, in pixels a second.
    speed: Cell<f32>,
    last_scroll: Cell<Option<Instant>>,
    last_frame: Cell<Option<Instant>>,
}

impl Overscroll {
    /// Whether the page is pulled, or bouncing off an edge.
    pub fn pulled(&self) -> bool {
        self.past.get() != 0.0 || self.speed.get() != 0.0
    }

    /// Which edge it is past: 1 the top, -1 the bottom, 0 neither.
    pub fn side(&self) -> f32 {
        let past = self.past.get();
        if past != 0.0 { past.signum() } else if self.speed.get() != 0.0 { self.speed.get().signum() } else { 0.0 }
    }

    /// Sets the page moving out past the edge at `speed`, to come back.
    pub fn kick(&self, speed: f32) {
        self.speed.set(speed);
        self.last_scroll.set(None);
    }

    /// A scroll of `dy` (positive toward the top) back from a pull pays it
    /// back first. Returns what is left for the list.
    pub fn pay(&self, dy: f32, now: Instant) -> f32 {
        let past = self.past.get();
        if past == 0.0 || dy == 0.0 || past.signum() == dy.signum() {
            return dy;
        }
        let after = past + dy;
        let (past, rest) = if after.signum() == past.signum() { (after, 0.0) } else { (0.0, after) };
        self.set(past, now);
        rest
    }

    /// A scroll of `dy` the list had no room for, at its edge: it pulls.
    pub fn pull(&self, dy: f32, now: Instant) {
        self.set(self.past.get() + dy, now);
    }

    fn set(&self, past: f32, now: Instant) {
        self.past.set(past);
        self.speed.set(0.0);
        self.last_scroll.set(Some(now));
    }

    /// Each frame: once let go (and `held` says no fingers are on the
    /// touchpad), eases the pull back. Returns how far to show the page
    /// pulled, for a page `height` tall, and whether it is still moving.
    pub fn frame(&self, height: f32, held: bool, now: Instant) -> (f32, bool) {
        let dt = self
            .last_frame
            .replace(Some(now))
            .map_or(0.0, |then| now.saturating_duration_since(then).as_secs_f32());
        // After frames stopped, the first is the start, not a long one: a
        // bounce leapt 50 ms out from the edge in one frame.
        let dt = if dt > 0.05 { 0.0 } else { dt };
        let mut past = self.past.get();
        if !self.pulled() {
            return (0.0, false);
        }
        let scrolled = self.last_scroll.get().is_some_and(|at| now.saturating_duration_since(at) < LET_GO);
        if !held && !scrolled {
            // x(t) = (x + (v + w x) t) e^(-w t), and its speed.
            let v = self.speed.get();
            let k = v + SPRING * past;
            let e = (-SPRING * dt).exp();
            let v2 = (v - SPRING * k * dt) * e;
            past = (past + k * dt) * e;
            if past.abs() < 0.3 && v2.abs() < 10.0 {
                past = 0.0;
            }
            self.past.set(past);
            // A bounce starts from the edge itself: only the stop above ends it.
            self.speed.set(if past == 0.0 && v2.abs() < 10.0 { 0.0 } else { v2 });
        }
        (band(past, height), self.pulled())
    }

    /// Lets go of any pull at once: a new page starts at rest.
    pub fn reset(&self) {
        self.past.set(0.0);
        self.speed.set(0.0);
    }
}

/// How far a pull `past` the edge shows, never beyond `REACH`.
fn band(past: f32, _height: f32) -> f32 {
    let h = REACH * C;
    (1.0 - 1.0 / (past.abs() * C / h + 1.0)) * h / C * past.signum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_back_pays_the_pull_first() {
        let o = Overscroll::default();
        let now = Instant::now();
        o.pull(10.0, now);
        // Up again adds to it; down pays its 10 first, then 15 for the list.
        assert_eq!(o.pay(5.0, now), 5.0);
        assert_eq!(o.pay(-25.0, now), -15.0);
        assert!(!o.pulled());
    }

    #[test]
    fn the_band_gives_less_the_further_it_goes() {
        let small = band(20.0, 800.0);
        let big = band(2000.0, 800.0);
        assert!(small > 15.0 && small < 20.0, "{small}");
        assert!(big < REACH && big > 100.0, "{big}");
        assert_eq!(band(-20.0, 800.0), -small);
    }

    #[test]
    fn let_go_it_eases_home_without_going_past() {
        let o = Overscroll::default();
        let start = Instant::now();
        o.pull(200.0, start);
        let mut t = start + LET_GO;
        let mut shown = Vec::new();
        for _ in 0..120 {
            t += Duration::from_millis(8);
            let (pull, moving) = o.frame(800.0, false, t);
            shown.push(pull);
            if !moving {
                break;
            }
        }
        assert_eq!(*shown.last().unwrap(), 0.0);
        assert!(shown.iter().all(|p| *p >= 0.0));
        assert!(shown.windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn a_kick_goes_out_and_comes_back() {
        let o = Overscroll::default();
        let mut t = Instant::now();
        o.frame(800.0, false, t);
        o.kick(KICK_MOST);
        let mut most: f32 = 0.0;
        for _ in 0..200 {
            t += Duration::from_millis(8);
            let (pull, moving) = o.frame(800.0, false, t);
            most = most.max(pull);
            if !moving {
                break;
            }
        }
        assert!(most > 30.0 && most < 80.0, "{most}");
        assert!(!o.pulled());
    }

    #[test]
    fn a_kick_from_rest_bounces_too() {
        // The first frame after a quiet spell can come at the same instant.
        let o = Overscroll::default();
        let mut t = Instant::now();
        o.kick(-KICK_MOST);
        let mut most: f32 = 0.0;
        for i in 0..600 {
            if i > 0 {
                t += Duration::from_millis(3);
            }
            let (pull, moving) = o.frame(800.0, false, t);
            most = most.min(pull);
            if !moving {
                break;
            }
        }
        assert!(most < -30.0, "{most}");
        assert!(!o.pulled());
    }

    #[test]
    fn a_kick_after_a_quiet_spell_starts_at_the_edge() {
        let o = Overscroll::default();
        let t = Instant::now();
        o.frame(800.0, false, t);
        o.kick(-KICK_MOST);
        let (first, _) = o.frame(800.0, false, t + Duration::from_secs(2));
        let (second, _) = o.frame(800.0, false, t + Duration::from_secs(2) + Duration::from_millis(3));
        assert_eq!(first, 0.0);
        assert!(second < 0.0 && second > -12.0, "{second}");
    }

    #[test]
    fn letting_go_of_a_stretch_springs_back_at_once() {
        let o = Overscroll::default();
        let t = Instant::now();
        o.pull(-120.0, t);
        o.frame(800.0, false, t);
        // The fingers leave the pad moving on: no pause before it moves.
        o.kick(-1500.0);
        let (a, _) = o.frame(800.0, false, t + Duration::from_millis(3));
        let (b, _) = o.frame(800.0, false, t + Duration::from_millis(20));
        assert!(b != a, "{a} {b}");
    }

    #[test]
    fn held_on_the_touchpad_it_stays() {
        let o = Overscroll::default();
        let start = Instant::now();
        o.pull(100.0, start);
        let (a, _) = o.frame(800.0, true, start + Duration::from_secs(1));
        let (b, _) = o.frame(800.0, true, start + Duration::from_secs(2));
        assert_eq!(a, b);
        assert!(a > 0.0);
    }
}
