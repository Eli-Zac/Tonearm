//! Tonearm Lab (docs/tonearm-lab.md): work on songs that a developer's computer
//! does for everyone, by hand or while nobody uses it. A batch takes one song
//! at a time through one kind of work, whichever it is, and pauses, stops and
//! says how it goes the same way for all of them. Enhanced vocals are made on Windows only.

pub mod beats;
#[cfg_attr(not(windows), path = "lab/card_elsewhere.rs")]
mod card;
pub mod vocals;

use crate::innertube::model::Item;
use crate::resolver::Resolver;
use crate::{account, analysis, karaoke, listening, offline};
use sha2::{Digest, Sha256};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

/// How often a computer working by itself looks for songs, and the part of
/// that which is its turn: about what a song takes, so the next to look finds
/// it made.
const LOOK: u64 = 10 * 60;
const TURN: u64 = 2 * 60;
/// The most songs a list has.
const LIST: usize = 100;
/// How many of the most played songs a list is picked from.
const PLAYED: usize = 500;

/// A kind of work, in the order a batch does them: the quick one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Work {
    /// The song's tempo, key and beat lines (`beats`).
    Beats,
    /// Its better voice map (`vocals`).
    Vocals,
}

impl Work {
    /// How long a song takes, next to the other kinds.
    pub fn takes(self) -> f32 {
        match self {
            Work::Beats => 1.0,
            Work::Vocals => 6.0,
        }
    }
}

/// One kind of work on one song, by its id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Task {
    pub work: Work,
    pub song: String,
}

/// Written as `beats:<id>`, or a voice map's as the id alone.
impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let work = match self.work {
            Work::Beats => "beats:",
            Work::Vocals => "",
        };
        write!(f, "{work}{}", self.song)
    }
}

impl From<&str> for Task {
    fn from(text: &str) -> Task {
        let (work, song) = text.strip_prefix("beats:").map_or((Work::Vocals, text), |song| (Work::Beats, song));
        Task { work, song: song.to_string() }
    }
}

/// A song there is work on.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub item: Item,
    /// How often it was played here. None for one listeners used.
    pub plays: Option<u64>,
}

impl Candidate {
    pub fn id(&self) -> &str {
        self.item.video_id.as_deref().unwrap_or_default()
    }
}

/// What a batch is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    /// Fetching the better model, this much of it so far.
    Model(f32),
    /// Leaving the computer alone for now.
    Waiting(Wait),
    /// On the task at this place in the list, this far through it.
    Song(usize, f32),
    /// Testing the computer, this much of it so far.
    Testing(f32),
}

/// What the computer is left alone for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wait {
    /// A game, or another full screen app.
    FullScreen,
    /// Other apps have the graphics card's memory.
    Memory,
    /// Someone is using the computer, and the batch is for when nobody is.
    InUse,
}

/// Held by the work under way, which goes on for a moment once stopped. The
/// next waits for it: two models don't fit in the graphics card's memory.
static AT_WORK: Mutex<()> = Mutex::new(());

fn at_work() -> MutexGuard<'static, ()> {
    AT_WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// How a song's work ended without being done.
enum Failed {
    /// This song can't be done.
    Song(String),
    /// Nor could any after it.
    Batch(String),
    Stopped,
}

/// One song's turn in a batch.
struct Job<'a> {
    song: &'a str,
    /// Its place in the batch.
    at: usize,
    resolver: &'a dyn Resolver,
    stop: &'a Arc<AtomicBool>,
    busy: &'a dyn Fn() -> Option<Wait>,
    doing: &'a dyn Fn(Doing),
}

impl Job<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn part(&self, part: f32) {
        (self.doing)(Doing::Song(self.at, part));
    }

    /// Waits for as long as `held` has something to wait for.
    fn wait(&self, mut held: impl FnMut() -> Option<Wait>) {
        while let Some(wait) = held().filter(|_| !self.stopped()) {
            (self.doing)(Doing::Waiting(wait));
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    /// The song's file: the saved one, or fetched for this alone.
    fn file(&self) -> Result<Vec<u8>, Failed> {
        if let Some(bytes) = offline::saved_file(self.song).and_then(|path| std::fs::read(path).ok()) {
            return Ok(bytes);
        }
        let fetched = self.resolver.resolve(self.song);
        let fetched = fetched.and_then(|stream| crate::audio::fetch_all_until(&stream.url, &stream.headers, self.stop.clone()));
        fetched.map_err(|why| if self.stopped() || offline::online() { Failed::Song(why) } else { Failed::Batch("no connection".into()) })
    }
}

/// Does each of `tasks`, and shares what it makes, until `stop`. While `busy`,
/// the computer is left alone. `doing` hears how it goes and `done` how each
/// task went. An error ends the whole batch.
pub fn run(
    tasks: &[Task],
    resolver: &dyn Resolver,
    stop: &Arc<AtomicBool>,
    busy: impl Fn() -> Option<Wait>,
    doing: impl Fn(Doing),
    done: impl Fn(usize, Result<(), String>),
) -> Result<(), String> {
    let _at_work = at_work();
    let told = |now| {
        let on = if let Doing::Song(at, _) = now { Some(&tasks[at]) } else { None };
        karaoke::set_making(on.filter(|task| task.work == Work::Vocals).map(|task| task.song.as_str()));
        doing(now);
    };
    let ended = each(tasks, |at, vocals| {
        let task = &tasks[at];
        let job = Job { song: &task.song, at, resolver, stop, busy: &busy, doing: &told };
        if job.stopped() {
            return Err(Failed::Stopped);
        }
        job.part(0.0);
        let went = match task.work {
            Work::Beats => beats::make(&job),
            Work::Vocals => vocals::make(&job, vocals),
        };
        went.map_err(|failed| if job.stopped() { Failed::Stopped } else { failed })
    }, done);
    karaoke::set_making(None);
    analysis::rest();
    ended
}

/// Goes through `tasks` with `make`, which is lent what the better model needs
/// from one song to the next.
fn each(
    tasks: &[Task],
    make: impl Fn(usize, &mut Option<vocals::Model>) -> Result<(), Failed>,
    done: impl Fn(usize, Result<(), String>),
) -> Result<(), String> {
    let mut vocals = None;
    for at in 0..tasks.len() {
        match make(at, &mut vocals) {
            Ok(()) => done(at, Ok(())),
            Err(Failed::Song(why)) => done(at, Err(why)),
            Err(Failed::Batch(why)) => return Err(why),
            Err(Failed::Stopped) => break,
        }
    }
    Ok(())
}

/// The songs played most on this account, the most played first. Reads a
/// database.
pub fn played() -> Vec<Candidate> {
    let played = listening::most_played().into_iter().take(PLAYED);
    played.map(|(item, plays)| Candidate { item, plays: Some(plays) }).collect()
}

/// What there is to do with nobody at the computer, the `ticked` songs too, of
/// the kinds it is up to. Blocks on the network.
pub fn wanted(ticked: impl Iterator<Item = Task>) -> Vec<Task> {
    let mut tasks: Vec<Task> = ticked.collect();
    tasks.extend(beats::most_played(&played()).iter().map(|song| Task { work: Work::Beats, song: song.id().to_string() }));
    if vocals::able() {
        tasks.extend(vocals::wanted().unwrap_or_default().into_iter().map(|song| Task { work: Work::Vocals, song }));
    } else {
        tasks.retain(|task| task.work != Work::Vocals);
    }
    tasks
}

/// A number that `text` always gives on `device`, and another on the next.
fn own_number(device: &str, text: &str) -> u64 {
    let hash = Sha256::digest(format!("{device} {text}"));
    hash.iter().take(8).fold(0, |number, byte| number << 8 | u64::from(*byte))
}

fn this_device() -> String {
    account::current().map(|account| account.device_id).unwrap_or_default()
}

/// Where a task comes in this computer's own order. Computers that start on
/// the same songs so rarely make the same one.
pub fn own_order() -> impl Fn(&Task) -> (Work, u64) {
    let device = this_device();
    move |task| (task.work, own_number(&device, &task.song))
}

/// How long until this computer next looks for songs: each has its own turn, by
/// the clock.
pub fn until_look() -> Duration {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    Duration::from_secs(wait_for_turn(&this_device(), now))
}

fn wait_for_turn(device: &str, now: u64) -> u64 {
    let turn = own_number(device, "turn") % (LOOK / TURN) * TURN;
    LOOK - (now + LOOK - turn) % LOOK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn tasks(texts: &[&str]) -> Vec<Task> {
        texts.iter().map(|text| Task::from(*text)).collect()
    }

    #[test]
    fn a_task_reads_back_as_written() {
        for text in ["beats:a1", "a1"] {
            assert_eq!(Task::from(text).to_string(), text);
        }
        assert_eq!(Task::from("beats:a1").work, Work::Beats);
    }

    #[test]
    fn a_song_that_fails_is_passed_over_and_a_batch_that_fails_ends() {
        let went = RefCell::new(Vec::new());
        let make = |at: usize, _: &mut Option<vocals::Model>| match at {
            1 => Err(Failed::Song("too long".into())),
            3 => Err(Failed::Batch("no card".into())),
            _ => Ok(()),
        };
        let ended = each(&tasks(&["beats:a", "b", "c", "d", "e"]), make, |at, how| went.borrow_mut().push((at, how.is_ok())));
        assert_eq!(ended, Err("no card".into()));
        assert_eq!(went.into_inner(), [(0, true), (1, false), (2, true)]);
    }

    #[test]
    fn computers_go_their_own_way() {
        let order = |device: &str| {
            let mut songs: Vec<u32> = (0..20).collect();
            songs.sort_by_key(|song| own_number(device, &song.to_string()));
            songs
        };
        assert_eq!(order("one"), order("one"));
        assert_ne!(order("one"), order("two"));
    }

    #[test]
    fn a_turn_comes_every_ten_minutes_by_the_clock() {
        for device in ["one", "two", "three"] {
            let first = 5_000 + wait_for_turn(device, 5_000);
            assert_eq!(first % TURN, 0);
            assert_eq!(wait_for_turn(device, first), LOOK);
            assert_eq!(wait_for_turn(device, first - 1), 1);
            assert_eq!(wait_for_turn(device, first + 1), LOOK - 1);
        }
    }
}
