//! The way back to a queue the user replaced: one step, kept in memory. The
//! queue is moved here whole rather than copied, so it comes back as it was,
//! with shuffle's old order and autoplay's songs in their places.
//!
//! The app says when the user replaces its queue. It leaves out what has a
//! way back of its own or isn't the user's doing: a Party's queue, another
//! device's, an editor's preview.

use crate::queue::Queue;
use std::time::{Duration, Instant};

/// How long a queue can be put back.
pub const LASTS: Duration = Duration::from_secs(30 * 60);
/// A queue replaced before it played this long was one of several quick
/// picks: the way back stays to the queue before them, unless songs were
/// queued by hand since.
const QUICK: Duration = Duration::from_secs(30);

/// A queue as it was left.
#[derive(Debug)]
pub struct Left<T, F> {
    pub queue: Queue<T>,
    /// Where in its song it was, in milliseconds.
    pub position_ms: u64,
    /// Whether it was playing.
    pub playing: bool,
    /// Where it came from, as the app keeps that.
    pub from: F,
}

#[derive(Debug)]
pub struct PutBack<T, F> {
    /// The queue to put back, and when the last one was replaced.
    left: Option<(Left<T, F>, Instant)>,
    /// How long the queue in the player has played since.
    played: Duration,
    ticked: Option<Instant>,
}

impl<T, F> Default for PutBack<T, F> {
    fn default() -> Self {
        PutBack { left: None, played: Duration::ZERO, ticked: None }
    }
}

/// Whether losing `queue` is worth a way back: songs queued by hand, or at
/// least two still to come.
fn worth<T>(queue: &Queue<T>) -> bool {
    queue.queued() > 0 || queue.items().len() > queue.index() + 2
}

impl<T, F> PutBack<T, F> {
    /// The user replaced `left`, `again` with the list it came from. Whether
    /// that dropped songs queued by hand, for the app to say so: any other
    /// queue is offered back without a word.
    pub fn replaced(&mut self, left: Left<T, F>, again: bool, now: Instant) -> bool {
        // Another song of the same list: nothing is lost.
        let by_hand = left.queue.queued() > 0;
        if again && !by_hand {
            return false;
        }
        let quick = !by_hand && self.played < QUICK && self.offered(now);
        self.played = Duration::ZERO;
        self.ticked = None;
        if !quick {
            self.left = worth(&left.queue).then_some((left, now));
        } else if let Some((_, at)) = &mut self.left {
            *at = now;
        }
        by_hand
    }

    /// Told a few times a second whether the queue in the player is playing.
    pub fn tick(&mut self, playing: bool, now: Instant) {
        if let Some(last) = self.ticked.filter(|_| playing) {
            self.played += now.duration_since(last).min(Duration::from_secs(1));
        }
        self.ticked = playing.then_some(now);
    }

    /// Whether there is a queue to put back. One kept too long is let go.
    pub fn offered(&mut self, now: Instant) -> bool {
        if self.left.as_ref().is_some_and(|(_, at)| now.duration_since(*at) >= LASTS) {
            self.left = None;
        }
        self.left.is_some()
    }

    /// The queue to put back, once. Tonearm DJ's picks are left out, to be
    /// picked again.
    pub fn take(&mut self, now: Instant) -> Option<Left<T, F>> {
        self.offered(now);
        let (mut left, _) = self.left.take()?;
        left.queue.take_picks();
        Some(left)
    }

    /// The queue was replaced in a way that has no way back.
    pub fn forget(&mut self) {
        self.left = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{Part, Repeat};

    fn queue(songs: std::ops::Range<i32>, index: usize) -> Queue<i32> {
        let mut queue = Queue::default();
        queue.set(songs.collect(), index);
        queue
    }

    fn left(queue: Queue<i32>) -> Left<i32, &'static str> {
        Left { queue, position_ms: 61_500, playing: true, from: "Chill mix" }
    }

    /// Plays the queue in the player for `seconds` from `at`, giving when
    /// that is over.
    fn play(back: &mut PutBack<i32, &'static str>, at: Instant, seconds: u64) -> Instant {
        for quarter in 0..=seconds * 4 {
            back.tick(true, at + Duration::from_millis(quarter * 250));
        }
        at + Duration::from_secs(seconds)
    }

    fn first(back: &mut PutBack<i32, &'static str>, now: Instant) -> Option<i32> {
        back.take(now).map(|left| left.queue.items()[0])
    }

    #[test]
    fn another_song_of_the_same_list_loses_only_what_was_queued() {
        let now = Instant::now();
        let mut back = PutBack::default();
        assert!(!back.replaced(left(queue(0..9, 0)), true, now));
        let mut by_hand = queue(0..9, 0);
        by_hand.add(50, |s| *s == 50);
        assert!(back.replaced(left(by_hand), true, now));
        // The way back stays through more songs of that list.
        assert!(!back.replaced(left(queue(0..9, 3)), true, now));
        assert!(back.offered(now));
    }

    #[test]
    fn only_a_queue_with_something_to_lose_is_kept() {
        let kept = |queue| {
            let (mut back, now) = (PutBack::default(), Instant::now());
            back.replaced(left(queue), false, now);
            back.offered(now)
        };
        assert!(!kept(Queue::default()));
        assert!(!kept(queue(0..1, 0)));
        assert!(!kept(queue(0..2, 0)));
        assert!(!kept(queue(0..9, 7)));
        assert!(kept(queue(0..3, 0)));
        assert!(kept(queue(0..9, 6)));
        // One song queued by hand is enough.
        let mut by_hand = queue(0..1, 0);
        by_hand.add(9, |&s| s == 9);
        assert!(kept(by_hand));
    }

    #[test]
    fn only_songs_queued_by_hand_are_told_of() {
        let now = Instant::now();
        let mut back = PutBack::default();
        assert!(!back.replaced(left(queue(0..9, 0)), false, now));
        assert!(back.offered(now));
        // They are what comes back, however soon they were replaced.
        let mut by_hand = queue(100..109, 0);
        by_hand.add(50, |s| *s == 50);
        assert!(back.replaced(left(by_hand), false, now));
        assert!(!back.replaced(left(queue(200..209, 0)), false, now));
        assert_eq!(first(&mut back, now), Some(100));
    }

    #[test]
    fn everything_comes_back_as_it_was() {
        let same = |a: &i32, b: &i32| a == b;
        let mut was = queue(0..40, 3);
        was.extend_autoplay(100..105);
        was.set_shuffle(true, same);
        was.set_repeat(Repeat::All);
        was.add(50, |&s| s == 50);
        was.add(51, |&s| s == 51);
        was.go(4);
        let (items, order) = (was.items().to_vec(), {
            let mut plain = was.clone();
            plain.set_shuffle(false, same);
            plain.items().to_vec()
        });

        let now = Instant::now();
        let mut back = PutBack::default();
        let taken = was.take();
        assert!(back.replaced(left(taken), false, now));
        // The buttons stay as they were for the queue that comes in.
        assert!(was.items().is_empty());
        assert!(was.shuffle());
        assert_eq!(was.repeat, Repeat::All);
        was.start(vec![7, 8, 9], 0);
        was.set_shuffle(false, same);
        was.set_repeat(Repeat::Off);

        let mut left = back.take(now).unwrap();
        assert_eq!(left.queue.items(), items);
        assert_eq!((left.queue.index(), left.queue.current()), (4, Some(&50)));
        assert_eq!(left.queue.queued_items(), [51]);
        assert!(left.queue.shuffle());
        assert_eq!(left.queue.repeat, Repeat::All);
        assert_eq!((left.position_ms, left.playing, left.from), (61_500, true, "Chill mix"));
        // Turning shuffle off still finds the list's own order.
        left.queue.set_shuffle(false, same);
        assert_eq!(left.queue.items(), order);
        // Once only.
        assert!(!back.offered(now));
        assert!(back.take(now).is_none());
    }

    #[test]
    fn autoplay_keeps_its_place() {
        let mut was = queue(0..3, 0);
        was.extend_autoplay(10..12);
        let now = Instant::now();
        let mut back = PutBack::default();
        back.replaced(left(was), false, now);
        assert_eq!(back.take(now).unwrap().queue.parts(), vec![(Part::List, 1..3), (Part::Autoplay, 3..5)]);
    }

    #[test]
    fn the_dj_picks_again() {
        let mut was = queue(0..1, 0);
        was.start_dj();
        was.extend([7]);
        was.add(9, |&s| s == 9);
        let now = Instant::now();
        let mut back = PutBack::default();
        assert!(back.replaced(left(was), false, now));
        let left = back.take(now).unwrap();
        assert!(left.queue.dj());
        assert_eq!(left.queue.items(), [0, 9]);
    }

    #[test]
    fn several_quick_picks_keep_the_first_queue() {
        let mut back = PutBack::default();
        let mut now = Instant::now();
        back.replaced(left(queue(0..9, 0)), false, now);
        now = play(&mut back, now, 29);
        back.replaced(left(queue(100..109, 0)), false, now);
        // Each is counted from its own start.
        now = play(&mut back, now, 29);
        back.replaced(left(queue(200..209, 0)), false, now);
        assert_eq!(first(&mut back, now), Some(0));
    }

    #[test]
    fn a_queue_that_played_a_while_takes_the_place_of_the_one_before() {
        let mut back = PutBack::default();
        let start = Instant::now();
        back.replaced(left(queue(0..9, 0)), false, start);
        let now = play(&mut back, start, 30);
        back.replaced(left(queue(100..109, 0)), false, now);
        assert_eq!(first(&mut back, now), Some(100));

        // One not worth keeping leaves nothing to put back.
        back.replaced(left(queue(0..9, 0)), false, start);
        let now = play(&mut back, start, 30);
        back.replaced(left(queue(100..101, 0)), false, now);
        assert!(!back.offered(now));
    }

    #[test]
    fn time_paused_is_not_time_played() {
        let mut back = PutBack::default();
        let start = Instant::now();
        back.replaced(left(queue(0..9, 0)), false, start);
        let mut now = play(&mut back, start, 10);
        back.tick(false, now);
        now += Duration::from_secs(300);
        back.tick(false, now);
        now = play(&mut back, now, 10);
        back.replaced(left(queue(100..109, 0)), false, now);
        assert_eq!(first(&mut back, now), Some(0));
    }

    #[test]
    fn it_lasts_thirty_minutes_from_the_last_pick() {
        let start = Instant::now();
        let mut back = PutBack::default();
        back.replaced(left(queue(0..9, 0)), false, start);
        assert!(back.offered(start + LASTS - Duration::from_secs(1)));
        assert!(!back.offered(start + LASTS));
        assert!(back.take(start).is_none());

        let later = start + Duration::from_secs(60);
        back.replaced(left(queue(0..9, 0)), false, start);
        back.replaced(left(queue(100..109, 0)), false, later);
        assert!(back.offered(start + LASTS));
        assert!(!back.offered(later + LASTS));

        // Too old to go back to, so the queue replaced now is the one kept.
        back.replaced(left(queue(0..9, 0)), false, start);
        back.replaced(left(queue(100..109, 0)), false, start + LASTS);
        assert_eq!(first(&mut back, start + LASTS), Some(100));
    }

    #[test]
    fn a_queue_replaced_with_no_way_back_drops_the_one_kept() {
        let now = Instant::now();
        let mut back = PutBack::default();
        back.replaced(left(queue(0..9, 0)), false, now);
        back.forget();
        assert!(!back.offered(now));
    }
}
