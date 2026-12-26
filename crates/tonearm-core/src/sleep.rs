//! The sleep timer, the same on the computer and the phone: it fades the
//! music out and pauses it after a while, or stops it once the playing song
//! or the songs lined up end.

use crate::queue::Queue;
use std::time::{Duration, Instant};

/// The choices, in the order the apps show them. 0 is off.
pub const OPTIONS: [&str; 9] = [
    "Off",
    "5 minutes",
    "15 minutes",
    "30 minutes",
    "45 minutes",
    "1 hour",
    "Custom length",
    "End of song",
    "End of queue",
];

/// The minutes behind choices 1 to 5.
const MINUTES: [u64; 5] = [5, 15, 30, 45, 60];

/// The choice whose length the user types: the apps ask for it, then call
/// [`Timer::pick_length`].
pub const CUSTOM: usize = 6;
/// The choice that stops once the playing song ends.
pub const END_OF_SONG: usize = 7;
/// The choice that stops once the songs the user lined up are done.
pub const END_OF_QUEUE: usize = 8;
/// "Add 10 minutes", offered while a timed one runs.
pub const ADD: usize = 9;

const ADDED: Duration = Duration::from_secs(10 * 60);
/// The longest a timer runs, in minutes.
const LONGEST: u64 = 12 * 60;

/// What to type for a custom length.
pub const LENGTH_HINT: &str = "Minutes, or hours as 1:30";
/// What is wrong with a custom length `parse_length` refuses.
pub const LENGTH_WRONG: &str = "Choose from 1 minute to 12 hours";

/// What a timer that ran out says, on both apps.
pub const STOPPED: &str = "Sleep timer stopped the music";

/// How long before the end the music starts to fade out.
pub const FADE: Duration = Duration::from_secs(30);
/// How many times quieter the fade gets before the last of it reaches
/// silence: 40 dB.
const FADE_RANGE: f32 = 100.0;

/// The gain with `left` until the music stops: 1 until the last `FADE`, then
/// falling by about as many decibels each second, which sounds even, to 0.
pub fn fade(left: Duration) -> f32 {
    if left >= FADE {
        return 1.0;
    }
    let share = left.as_secs_f32() / FADE.as_secs_f32();
    (FADE_RANGE.powf(share) - 1.0) / (FADE_RANGE - 1.0)
}

/// A custom length as typed, in minutes: "90", or "1:30" for hours and
/// minutes. None when it isn't one, or is out of range.
pub fn parse_length(text: &str) -> Option<u64> {
    let minutes = match text.trim().split_once(':') {
        Some((hours, minutes)) => {
            let minutes = minutes.parse::<u64>().ok().filter(|m| *m < 60)?;
            hours.parse::<u64>().ok()?.checked_mul(60)?.checked_add(minutes)?
        }
        None => text.trim().parse().ok()?,
    };
    (1..=LONGEST).contains(&minutes).then_some(minutes)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sleep {
    #[default]
    Off,
    /// Pauses at this time.
    At(Instant),
    EndOfSong,
    EndOfQueue,
}

/// The timer, and the choice in `OPTIONS` it came from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timer {
    sleep: Sleep,
    choice: usize,
}

impl Timer {
    /// Starts the timer from a choice in `OPTIONS`, turns it off with 0, or
    /// adds to it with `ADD`.
    pub fn pick(&mut self, choice: usize, now: Instant) {
        match choice {
            ADD => {
                if let Sleep::At(at) = self.sleep {
                    let longest = now + Duration::from_secs(LONGEST * 60);
                    *self = Timer { sleep: Sleep::At((at + ADDED).min(longest)), choice: CUSTOM };
                }
            }
            END_OF_SONG => *self = Timer { sleep: Sleep::EndOfSong, choice },
            END_OF_QUEUE => *self = Timer { sleep: Sleep::EndOfQueue, choice },
            CUSTOM => {}
            _ => match choice.checked_sub(1).and_then(|n| MINUTES.get(n)) {
                Some(minutes) => *self = Timer { sleep: Sleep::At(now + Duration::from_secs(minutes * 60)), choice },
                None => *self = Timer::default(),
            },
        }
    }

    /// Starts the timer with a custom length, from `parse_length`.
    pub fn pick_length(&mut self, minutes: u64, now: Instant) {
        let minutes = minutes.clamp(1, LONGEST);
        *self = Timer { sleep: Sleep::At(now + Duration::from_secs(minutes * 60)), choice: CUSTOM };
    }

    /// The choice running, 0 for off.
    pub fn choice(self) -> usize {
        self.choice
    }

    /// When the music pauses, for the engine to fade out by. None when the
    /// timer is off or a song's own end is the end.
    pub fn stops_at(self) -> Option<Instant> {
        match self.sleep {
            Sleep::At(at) => Some(at),
            _ => None,
        }
    }

    /// Whether a timed timer has run out, and the music should pause now.
    /// The timer is off after.
    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.stops_at().is_some_and(|at| now >= at);
        if due {
            *self = Timer::default();
        }
        due
    }

    /// Whether it is set to the end of the playing song, whatever the queue.
    pub fn ends_with_song(self) -> bool {
        self.sleep == Sleep::EndOfSong
    }

    /// Whether the music stops at the end of the song `queue` is on. Nothing
    /// follows it then, not even a crossfade.
    pub fn stops_after<T>(self, queue: &Queue<T>) -> bool {
        match self.sleep {
            Sleep::EndOfSong => true,
            Sleep::EndOfQueue => queue.on_last_chosen(),
            _ => false,
        }
    }

    /// What the player shows beside the timer: the time left, rounded up to
    /// a minute, or "End of song". Empty when off.
    pub fn text(self, now: Instant) -> String {
        let Sleep::At(at) = self.sleep else {
            return if self.choice == 0 { String::new() } else { OPTIONS[self.choice].into() };
        };
        let minutes = at.saturating_duration_since(now).as_secs().div_ceil(60);
        match (minutes / 60, minutes % 60) {
            (hours, 0) if hours > 1 => format!("{hours} h left"),
            (hours, rest) if hours > 0 && rest > 0 => format!("{hours} h {rest} min left"),
            _ => format!("{minutes} min left"),
        }
    }

    /// The lines to offer, each with the choice it picks. While the timer
    /// runs, more time and turning it off come first. A Party guest's queue
    /// is the host's, whose end isn't known: not offered to a `guest`.
    pub fn lines(self, guest: bool) -> Vec<(usize, &'static str)> {
        let mut lines = Vec::new();
        if self.stops_at().is_some() {
            lines.push((ADD, "Add 10 minutes"));
        }
        lines.push((0, if self.choice == 0 { OPTIONS[0] } else { "Turn off" }));
        lines.extend(OPTIONS.iter().copied().enumerate().skip(1).filter(|(choice, _)| !guest || *choice != END_OF_QUEUE));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Repeat;

    const MINUTE: Duration = Duration::from_secs(60);

    fn picked(choice: usize, now: Instant) -> Timer {
        let mut timer = Timer::default();
        timer.pick(choice, now);
        timer
    }

    fn gain(timer: Timer, now: Instant) -> f32 {
        timer.stops_at().map_or(1.0, |at| fade(at.saturating_duration_since(now)))
    }

    #[test]
    fn choices() {
        let now = Instant::now();
        assert_eq!(picked(0, now), Timer::default());
        assert_eq!(picked(99, now), Timer::default());
        assert_eq!(picked(1, now).text(now), "5 min left");
        assert_eq!(picked(5, now).text(now), "60 min left");
        assert_eq!(picked(END_OF_SONG, now).text(now), "End of song");
        assert_eq!(picked(END_OF_QUEUE, now).text(now), "End of queue");
        assert!(picked(END_OF_SONG, now).ends_with_song());
        assert_eq!(OPTIONS[CUSTOM], "Custom length");
        // Asked for first: nothing changes until a length is given.
        let mut timer = picked(1, now);
        timer.pick(CUSTOM, now);
        assert_eq!(timer, picked(1, now));
    }

    #[test]
    fn the_fade_starts_whole_sounds_even_and_ends_silent() {
        assert_eq!(fade(FADE * 10), 1.0);
        assert_eq!(fade(FADE), 1.0);
        assert_eq!(fade(Duration::ZERO), 0.0);
        let db = |left: u64| 20.0 * fade(Duration::from_secs(left)).log10();
        // Halfway it is about 20 dB down, far under half the amplitude.
        assert!((-22.0..-19.0).contains(&db(15)), "{}", db(15));
        // The first and second five seconds take off about as much.
        let (first, second) = (db(30) - db(25), db(25) - db(20));
        assert!((first - second).abs() < 0.5, "{first} {second}");
        assert!((0..30).all(|left| fade(Duration::from_secs(left)) < fade(Duration::from_secs(left + 1))));
    }

    #[test]
    fn it_runs_out_once_and_leaves_no_timer() {
        let now = Instant::now();
        let mut timer = picked(1, now);
        assert!(!timer.take_due(now + 4 * MINUTE));
        assert!(timer.take_due(now + 5 * MINUTE));
        assert_eq!(timer, Timer::default());
        assert!(!timer.take_due(now + 6 * MINUTE));
        assert_eq!(gain(timer, now + 6 * MINUTE), 1.0);
    }

    #[test]
    fn cancelled_mid_fade_the_music_is_whole_again() {
        let now = Instant::now();
        let mut timer = picked(1, now);
        let fading = now + 5 * MINUTE - Duration::from_secs(10);
        assert!(gain(timer, fading) < 0.1);
        timer.pick(0, fading);
        assert_eq!(gain(timer, fading), 1.0);
        assert!(!timer.take_due(now + 5 * MINUTE));
    }

    #[test]
    fn more_time_mid_fade_starts_it_over_later() {
        let now = Instant::now();
        let mut timer = picked(1, now);
        let fading = now + 5 * MINUTE - Duration::from_secs(10);
        timer.pick(ADD, fading);
        assert_eq!(gain(timer, fading), 1.0);
        assert_eq!(timer.text(fading), "11 min left");
        assert!(!timer.take_due(now + 5 * MINUTE));
        assert!(gain(timer, fading + 10 * MINUTE) < 0.1);
        assert!(timer.take_due(now + 15 * MINUTE));
    }

    #[test]
    fn time_is_only_added_to_a_timed_one_and_never_past_the_longest() {
        let now = Instant::now();
        for choice in [0, END_OF_SONG, END_OF_QUEUE] {
            let mut timer = picked(choice, now);
            timer.pick(ADD, now);
            assert_eq!(timer, picked(choice, now));
        }
        let mut timer = Timer::default();
        timer.pick_length(LONGEST, now);
        timer.pick(ADD, now);
        assert_eq!(timer.text(now), "12 h left");
    }

    #[test]
    fn a_custom_length_is_from_a_minute_to_twelve_hours() {
        let typed = ["1", " 90 ", "720", "0:01", "1:30", "12:00"];
        assert_eq!(typed.map(parse_length), [Some(1), Some(90), Some(720), Some(1), Some(90), Some(720)]);
        for wrong in ["", "0", "721", "12:01", "1:60", "0:00", "-5", "ten", "1:", "99999999999999999999:00"] {
            assert_eq!(parse_length(wrong), None, "{wrong}");
        }
        let now = Instant::now();
        let mut timer = Timer::default();
        timer.pick_length(90, now);
        assert_eq!((timer.choice(), timer.text(now).as_str()), (CUSTOM, "1 h 30 min left"));
        timer.pick_length(0, now);
        assert_eq!(timer.stops_at(), Some(now + MINUTE));
        timer.pick_length(100_000, now);
        assert_eq!(timer.stops_at(), Some(now + 720 * MINUTE));
    }

    #[test]
    fn end_of_queue_stops_before_autoplays_songs() {
        let timer = picked(END_OF_QUEUE, Instant::now());
        let mut queue: Queue<u32> = Queue::default();
        queue.set(vec![1, 2], 0);
        queue.extend_autoplay([7, 8]);
        queue.add(9, |s| *s == 9);
        // 1, then 9 queued by hand, then 2 of the list, then autoplay.
        assert!(!timer.stops_after(&queue));
        queue.go(1);
        assert!(!timer.stops_after(&queue));
        queue.go(2);
        assert!(timer.stops_after(&queue));
        // Skipped on into autoplay, with a song queued after it.
        queue.go(3);
        assert!(timer.stops_after(&queue));
        queue.add(5, |s| *s == 5);
        assert!(!timer.stops_after(&queue));
        // No song to fade under: its own end is the end.
        assert_eq!(timer.stops_at(), None);
        assert!(picked(END_OF_SONG, Instant::now()).stops_after(&queue));
        assert!(!picked(1, Instant::now()).stops_after(&queue));
    }

    #[test]
    fn end_of_queue_ends_a_queue_that_repeats() {
        let timer = picked(END_OF_QUEUE, Instant::now());
        let mut queue: Queue<u32> = Queue::default();
        queue.set(vec![1, 2], 0);
        queue.set_repeat(Repeat::All);
        assert!(!timer.stops_after(&queue));
        queue.go(1);
        assert!(timer.stops_after(&queue));
        queue.go(0);
        queue.set_repeat(Repeat::One);
        assert!(timer.stops_after(&queue));
    }

    #[test]
    fn end_of_queue_waits_for_the_songs_behind_a_djs_lead() {
        let timer = picked(END_OF_QUEUE, Instant::now());
        let mut queue: Queue<u32> = Queue::default();
        queue.set(vec![1], 0);
        queue.start_dj();
        queue.add(9, |s| *s == 9);
        queue.lead(20);
        assert!(!timer.stops_after(&queue));
        queue.go(2);
        queue.extend([21]);
        assert!(timer.stops_after(&queue));
    }

    #[test]
    fn a_running_timer_offers_more_time_and_off_first() {
        let now = Instant::now();
        assert_eq!(Timer::default().lines(false)[..2], [(0, "Off"), (1, "5 minutes")]);
        assert_eq!(picked(1, now).lines(false)[..2], [(ADD, "Add 10 minutes"), (0, "Turn off")]);
        assert_eq!(picked(END_OF_SONG, now).lines(false)[0], (0, "Turn off"));
        assert_eq!(Timer::default().lines(false).last(), Some(&(END_OF_QUEUE, "End of queue")));
        assert_eq!(Timer::default().lines(true).last(), Some(&(END_OF_SONG, "End of song")));
    }
}
