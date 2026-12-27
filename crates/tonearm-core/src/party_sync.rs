//! Keeping a Party guest's audio in step with the host's (docs/party.md,
//! "Staying in step").
//!
//! Two jobs, each done the way multiroom players such as Snapcast do them:
//!
//! 1. **A shared clock.** The host stamps its place in the song with the
//!    room server's time, and the guest reads that stamp against the same
//!    server's time, so the network delay between them drops out. Each
//!    device finds its offset from the server's clock the way NTP does: send
//!    a request, note when it left and when the answer came back, and put the
//!    server's stamp at the middle of the trip. A sample is only as good as
//!    its trip is quick (the error is at most half the round trip, and a slow
//!    trip is usually lopsided), so the quickest of the lately samples is
//!    the one used ([`ClockSync`]).
//! 2. **A steady hand on the engine.** The guest's engine reports its place
//!    ten times a second, so one reading is noisy. [`Governor`] takes the
//!    median of the last few errors, nudges the playback speed a hair (at
//!    most 1%, which nobody hears) to close a small gap, and only jumps
//!    (a seek, which is heard) when the gap is large.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Milliseconds on this device's own steady clock, from the first time any
/// code asked. It never jumps, unlike the wall clock.
#[cfg(target_os = "android")]
pub fn mono_ms() -> u64 {
    // `Instant` stops while a phone sleeps, which left another device's song
    // behind by the time slept. This one runs on.
    static START: OnceLock<u64> = OnceLock::new();
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: only writes to `t`; every Android has this clock.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) };
    let now = t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000;
    now - START.get_or_init(|| now).min(&now)
}

/// The same; a computer that slept opens its connection again.
#[cfg(not(target_os = "android"))]
pub fn mono_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// This device's offset from the room server's clock.
#[derive(Default)]
pub struct ClockSync {
    samples: VecDeque<Sample>,
}

#[derive(Clone, Copy)]
struct Sample {
    /// The server's time minus ours, in milliseconds.
    offset: i64,
    /// How long the request and its answer took, in milliseconds.
    rtt: u64,
}

impl ClockSync {
    /// How many of the latest samples are kept to choose from.
    const KEEP: usize = 8;
    /// A trip slower than this tells little: it is skipped.
    const SLOWEST_MS: u64 = 2000;

    /// One round trip: `sent` and `received` on our steady clock
    /// ([`mono_ms`]), `server` the server's clock when it answered.
    pub fn add(&mut self, sent: u64, received: u64, server: u64) {
        let rtt = received.saturating_sub(sent);
        if received < sent || rtt > Self::SLOWEST_MS {
            return;
        }
        // The answer was made halfway through the trip.
        let offset = server as i64 - (sent + rtt / 2) as i64;
        if self.samples.len() == Self::KEEP {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample { offset, rtt });
    }

    /// The server's time minus ours, from the quickest recent trip (the
    /// latest of equals). None until a trip has been made.
    pub fn offset(&self) -> Option<i64> {
        self.samples.iter().rev().min_by_key(|s| s.rtt).map(|s| s.offset)
    }

    /// How long the trip it is judged by took.
    pub fn rtt_ms(&self) -> Option<u64> {
        self.samples.iter().map(|s| s.rtt).min()
    }

    /// The server's time now, as best known.
    pub fn server_now(&self) -> Option<u64> {
        self.offset().map(|o| (mono_ms() as i64 + o).max(0) as u64)
    }

    pub fn samples(&self) -> usize {
        self.samples.len()
    }
}

/// What to do about the gap between the guest's place and the host's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Correction {
    /// Jump to the host's place now: the gap is too big to close by speed.
    pub seek: bool,
    /// The playback speed to set, when it has to be set (every beat while
    /// nudging, once on returning to normal). None leaves it as it is.
    pub speed: Option<f32>,
}

/// Decides, a few times a second, how to close the gap to the host.
pub struct Governor {
    /// The latest errors: our place minus the host's, in milliseconds.
    errors: VecDeque<i64>,
    /// The speed last asked for.
    speed: f32,
    last_seek: Option<Instant>,
    /// After a seek or a new song, the engine's place is not to be trusted
    /// for a moment.
    settled: Instant,
    /// Until when a gap is still from landing (after a seek or a new song,
    /// the host itself takes a moment to really play from its new place),
    /// and is jumped from a smaller size than later on.
    fresh_until: Instant,
    /// How many of those smaller jumps were made since landing.
    early_seeks: u32,
}

impl Governor {
    /// The most the speed moves from normal: 1%, about a sixth of a
    /// semitone, which is below what people hear.
    pub const MAX_NUDGE: f32 = 0.01;
    /// A gap this big is jumped, not nudged: at 1% it would take too long.
    pub const SEEK_MS: i64 = 500;
    /// A gap this big starts a nudge. Two copies of a song 35 ms apart
    /// start to sound like a slap echo; the engine's place, read with
    /// `Status::position_now_ms`, is good to a few milliseconds.
    pub const START_MS: i64 = 35;
    /// A nudge in progress ends once the gap is this small.
    pub const STOP_MS: i64 = 10;
    /// A nudge aims to close the gap in this long.
    const HORIZON_MS: f32 = 4000.0;
    /// How many errors the median is taken over.
    const WINDOW: usize = 5;
    /// The least between two seeks.
    const SEEK_EVERY: Duration = Duration::from_secs(2);
    /// How long the engine's place is left alone after a seek or a new song.
    const SETTLE: Duration = Duration::from_millis(1200);
    /// Just after landing, a gap this big is jumped: at 1% it would be heard
    /// as an echo for half a minute, and a second small jump is less noticed.
    pub const EARLY_SEEK_MS: i64 = 150;
    /// How long after settling a gap counts as one from landing.
    const FRESH: Duration = Duration::from_secs(6);
    /// The most of those small jumps per landing, so a gap that won't close
    /// isn't jumped at again and again.
    const EARLY_SEEKS: u32 = 2;

    pub fn new() -> Governor {
        let now = Instant::now();
        Governor {
            errors: VecDeque::new(),
            speed: 1.0,
            last_seek: None,
            settled: now,
            fresh_until: now + Self::FRESH,
            early_seeks: 0,
        }
    }

    /// A new song was opened, or the engine was seeked: forget what was seen.
    pub fn reset(&mut self, now: Instant) {
        self.errors.clear();
        self.settled = now + Self::SETTLE;
        self.fresh_until = self.settled + Self::FRESH;
        self.early_seeks = 0;
    }

    /// The speed the engine should have, for when it was moved onto another
    /// output (which starts again at normal speed).
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// One reading: `error_ms` is the engine's place minus the host's,
    /// positive when this device is ahead.
    pub fn step(&mut self, error_ms: i64, now: Instant) -> Correction {
        if now < self.settled {
            return Correction::default();
        }
        if self.errors.len() == Self::WINDOW {
            self.errors.pop_front();
        }
        self.errors.push_back(error_ms);
        // A few readings before judging: one is noise.
        if self.errors.len() < 3 {
            return Correction::default();
        }
        let mut sorted: Vec<i64> = self.errors.iter().copied().collect();
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2];

        if median.abs() >= Self::SEEK_MS {
            if self.last_seek.is_some_and(|at| now.duration_since(at) < Self::SEEK_EVERY) {
                return Correction::default();
            }
            self.last_seek = Some(now);
            self.reset(now);
            let back = (self.speed != 1.0).then_some(1.0);
            self.speed = 1.0;
            return Correction { seek: true, speed: back };
        }

        // Just landed and still off by more than a nudge should carry: one
        // more small jump. It doesn't open a new landing of its own.
        if now < self.fresh_until && self.early_seeks < Self::EARLY_SEEKS && median.abs() >= Self::EARLY_SEEK_MS {
            self.early_seeks += 1;
            self.last_seek = Some(now);
            self.errors.clear();
            self.settled = now + Self::SETTLE;
            let back = (self.speed != 1.0).then_some(1.0);
            self.speed = 1.0;
            return Correction { seek: true, speed: back };
        }

        let nudging = self.speed != 1.0;
        let wanted = if median.abs() > Self::START_MS || (nudging && median.abs() > Self::STOP_MS) {
            // Ahead: slower. Behind: faster. Closing the gap in the horizon.
            let nudge = (-(median as f32) / Self::HORIZON_MS).clamp(-Self::MAX_NUDGE, Self::MAX_NUDGE);
            // Thousandths: a change smaller than that is not worth sending.
            1.0 + (nudge * 1000.0).round() / 1000.0
        } else {
            1.0
        };
        self.speed = wanted;
        // While nudging, the speed is sent every beat (a new output starts
        // at normal); returning to normal is sent once.
        let speed = if wanted != 1.0 || nudging { Some(wanted) } else { None };
        Correction { seek: false, speed }
    }
}

impl Default for Governor {
    fn default() -> Self {
        Governor::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickest_trip_sets_the_offset() {
        let mut clock = ClockSync::default();
        // A slow, lopsided trip: the answer seems to come 200 ms from now.
        clock.add(1000, 1400, 1400 + 5000);
        // A quick one: the server is 5000 ms ahead.
        clock.add(2000, 2020, 2010 + 5000);
        clock.add(3000, 3300, 3300 + 5000);
        assert_eq!(clock.offset(), Some(5000));
        assert_eq!(clock.rtt_ms(), Some(20));
    }

    #[test]
    fn a_trip_that_ran_backwards_or_took_forever_is_ignored() {
        let mut clock = ClockSync::default();
        clock.add(500, 100, 0);
        clock.add(0, 60_000, 0);
        assert_eq!(clock.offset(), None);
        assert_eq!(clock.samples(), 0);
    }

    #[test]
    fn only_the_latest_samples_count() {
        let mut clock = ClockSync::default();
        // An early quick sample, then enough slower ones to push it out.
        clock.add(0, 10, 5 + 100);
        for i in 0..ClockSync::KEEP as u64 {
            clock.add(1000 * (i + 1), 1000 * (i + 1) + 50, 1000 * (i + 1) + 25 + 200);
        }
        assert_eq!(clock.offset(), Some(200));
    }

    /// `beats` readings of the same error, a quarter second apart, in steady
    /// playing (past the landing), and what each one said to do.
    fn feed(governor: &mut Governor, error: i64, beats: usize) -> Vec<Correction> {
        let start = governor.settled.max(governor.fresh_until) + Duration::from_millis(1);
        feed_from(governor, error, beats, start)
    }

    fn feed_from(governor: &mut Governor, error: i64, beats: usize, start: Instant) -> Vec<Correction> {
        let mut now = start;
        (0..beats)
            .map(|_| {
                let fix = governor.step(error, now);
                now += Duration::from_millis(250);
                fix
            })
            .collect()
    }

    fn quiet(fixes: &[Correction]) -> bool {
        fixes.iter().all(|f| *f == Correction::default())
    }

    #[test]
    fn in_step_changes_nothing() {
        let mut governor = Governor::new();
        assert!(quiet(&feed(&mut governor, 20, 8)));
        assert!(quiet(&feed(&mut governor, -30, 8)));
    }

    #[test]
    fn a_small_gap_is_closed_by_speed_not_a_jump() {
        let mut ahead = Governor::new();
        let fixes = feed(&mut ahead, 200, 6);
        assert!(fixes.iter().all(|f| !f.seek));
        let speed = fixes.last().unwrap().speed.unwrap();
        assert!(speed < 1.0 && speed >= 1.0 - Governor::MAX_NUDGE - 1e-6, "{speed}");

        let mut behind = Governor::new();
        assert!(feed(&mut behind, -200, 6).last().unwrap().speed.unwrap() > 1.0);
    }

    #[test]
    fn the_nudge_is_kept_up_each_beat_and_ends_once_close() {
        let mut governor = Governor::new();
        assert!(feed(&mut governor, 150, 6).last().unwrap().speed.is_some());
        // Still off a little: stays nudging, resent each beat.
        assert!(feed(&mut governor, 50, 6).last().unwrap().speed.is_some());
        // Close: back to normal, said once.
        let end = feed(&mut governor, 10, 6);
        assert!(end.contains(&Correction { seek: false, speed: Some(1.0) }));
        assert_eq!(governor.speed(), 1.0);
        // Nothing more to say.
        assert!(quiet(&feed(&mut governor, 10, 3)));
    }

    #[test]
    fn a_big_gap_is_a_seek_and_then_left_alone_while_it_settles() {
        let mut governor = Governor::new();
        let fixes = feed(&mut governor, 900, 5);
        assert_eq!(fixes.iter().filter(|f| f.seek).count(), 1);
        // The beats after the jump are not judged.
        assert!(fixes.last().unwrap().eq(&Correction::default()));
    }

    #[test]
    fn a_seek_puts_a_nudge_back_to_normal() {
        let mut governor = Governor::new();
        feed(&mut governor, 200, 6);
        assert_ne!(governor.speed(), 1.0);
        let fixes = feed(&mut governor, 800, 6);
        assert!(fixes.contains(&Correction { seek: true, speed: Some(1.0) }));
        assert_eq!(governor.speed(), 1.0);
    }

    #[test]
    fn a_gap_just_after_landing_is_jumped_not_nudged() {
        let mut governor = Governor::new();
        let now = Instant::now();
        governor.reset(now);
        // 350 ms off just after a seek: jumped, not half a minute of echo.
        let start = governor.settled + Duration::from_millis(1);
        let fixes = feed_from(&mut governor, 350, 5, start);
        assert_eq!(fixes.iter().filter(|f| f.seek).count(), 1);
        // The same gap in steady playing is nudged.
        let mut steady = Governor::new();
        assert!(feed(&mut steady, 350, 6).iter().all(|f| !f.seek));
    }

    #[test]
    fn small_jumps_after_landing_are_limited() {
        let mut governor = Governor::new();
        governor.reset(Instant::now());
        // A gap that won't close: two small jumps, then nudging.
        let start = governor.settled + Duration::from_millis(1);
        let fixes = feed_from(&mut governor, 300, 22, start);
        assert_eq!(fixes.iter().filter(|f| f.seek).count(), 2);
        assert!(fixes.last().unwrap().speed.is_some());
    }

    #[test]
    fn one_wild_reading_is_noise() {
        let mut governor = Governor::new();
        let mut now = governor.settled + Duration::from_millis(1);
        for error in [10, 12, 4000, 8, 11] {
            let fix = governor.step(error, now);
            assert!(!fix.seek, "jumped on {error}");
            now += Duration::from_millis(250);
        }
    }
}
