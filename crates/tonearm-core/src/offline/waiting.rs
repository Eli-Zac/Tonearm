//! The songs waiting to download, one at a time: a whole album does not
//! start forty stream lookups at once. They are kept on disk, so what was
//! still to come when the app closed goes on when it starts again. With no
//! connection, on one Settings keeps downloads off, or with the drive nearly
//! full, they wait.

use super::{download, downloads_dir, now, safe, state, write_atomic, Event, EVENTS};
use crate::innertube::model::Item;
use crate::resolver::Resolver;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::Duration;

/// Tries at a song before it is given up.
const TRIES: u32 = 3;
/// Seconds before a song that failed is tried again, times its tries.
const TRY_AGAIN: u64 = 20;
/// How often what holds the songs up is looked at again.
const LOOK: Duration = Duration::from_secs(5);
/// Seconds before YouTube is tried again once it could not be reached.
const OFFLINE: u64 = 15;
/// Bytes left free on the drive, and by what nobody asked for just now.
pub(super) const ROOM: u64 = 200 << 20;
const UPKEEP_ROOM: u64 = 500 << 20;

/// Why a song is downloaded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// Asked for by itself: kept until it is removed.
    Song,
    /// One of a list asked for: kept as long as a list has it.
    List,
    /// A list kept up to date, or a smart download: as `List`, after what
    /// was asked for, never on mobile data, and with nothing said of it.
    Upkeep,
}

/// What the songs still to come are waiting for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Held {
    Connection,
    Wifi,
    Space,
}

impl Held {
    pub fn words(self) -> &'static str {
        match self {
            Held::Wifi => "Waiting for Wi-Fi",
            Held::Connection => "Waiting for a connection",
            Held::Space => "Not enough space",
        }
    }

    /// The same where there is little room.
    pub fn short(self) -> &'static str {
        match self {
            Held::Wifi | Held::Connection => "Waiting",
            Held::Space => "No space",
        }
    }
}

/// What downloads have to go by at a moment.
#[derive(Clone, Copy)]
struct Terms {
    metered: bool,
    wifi_only: bool,
    /// Bytes free on the drive.
    free: u64,
}

impl Terms {
    fn now(means: &Means) -> Terms {
        // Before the first download the folder itself isn't there yet.
        let free = downloads_dir().and_then(|dir| dir.ancestors().find_map(super::space::free)).unwrap_or(u64::MAX);
        Terms { metered: (means.metered)(), wifi_only: wifi_only(), free }
    }

    /// What a song downloaded for `why` has to wait for.
    fn hold(self, why: Why) -> Option<Held> {
        let upkeep = why == Why::Upkeep;
        if self.free < if upkeep { UPKEEP_ROOM } else { ROOM } {
            Some(Held::Space)
        } else {
            (self.metered && (self.wifi_only || upkeep)).then_some(Held::Wifi)
        }
    }
}

#[derive(Clone)]
struct Waiting {
    item: Item,
    why: Why,
    tries: u32,
    /// Not before this, in Unix seconds.
    after: u64,
    /// The songs asked for in one go with it.
    batch: u64,
}

impl Waiting {
    fn id(&self) -> &str {
        self.item.video_id.as_deref().unwrap_or_default()
    }
}

#[derive(Default)]
struct Line {
    loaded: bool,
    songs: Vec<Waiting>,
    /// The one downloading, and what stops it. It stays in `songs`.
    running: Option<(String, Arc<AtomicBool>)>,
    /// How many of each batch are done, and how many it has.
    batches: HashMap<u64, (usize, usize)>,
    last_batch: u64,
    /// YouTube could not be reached: not tried before this, in Unix seconds.
    offline_until: u64,
    means: Option<Means>,
}

#[derive(Clone)]
struct Means {
    resolver: Arc<dyn Resolver>,
    http: ureq::Agent,
    /// Whether the connection is paid by the amount.
    metered: fn() -> bool,
}

static MOVED: Condvar = Condvar::new();

fn line() -> MutexGuard<'static, Line> {
    static LINE: OnceLock<Mutex<Line>> = OnceLock::new();
    let mut line = LINE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
    if !line.loaded {
        line.loaded = true;
        line.songs = load();
        let left = line.songs.len();
        line.batches.insert(0, (0, left));
    }
    line
}

fn file() -> Option<std::path::PathBuf> {
    Some(downloads_dir()?.join("waiting.json"))
}

fn load() -> Vec<Waiting> {
    let text = file().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
    read(&text).into_iter().filter(|song| safe(song.id()) && !super::is_downloaded(song.id())).collect()
}

fn read(text: &str) -> Vec<Waiting> {
    let songs: Value = serde_json::from_str(text).unwrap_or_default();
    let songs = songs.as_array().into_iter().flatten();
    songs
        .map(|song| Waiting {
            item: Item::from_json(&song["item"]),
            why: match song["why"].as_str() {
                Some("song") => Why::Song,
                Some("list") => Why::List,
                _ => Why::Upkeep,
            },
            tries: 0,
            after: 0,
            batch: 0,
        })
        .collect()
}

fn write(songs: &[Waiting]) -> String {
    let songs = songs.iter().map(|song| {
        let why = match song.why {
            Why::Song => "song",
            Why::List => "list",
            Why::Upkeep => "upkeep",
        };
        json!({ "item": song.item.to_json(), "why": why })
    });
    Value::from(songs.collect::<Vec<_>>()).to_string()
}

fn save(line: &Line) {
    let Some(path) = file() else { return };
    if line.songs.is_empty() {
        let _ = std::fs::remove_file(path);
    } else {
        let _ = write_atomic(&path, write(&line.songs).as_bytes());
    }
}

/// Starts the downloads, those left from last time first, found and fetched
/// with these. Only the first call counts.
pub fn begin(resolver: Arc<dyn Resolver>, http: ureq::Agent, metered: fn() -> bool) {
    static BEGUN: Once = Once::new();
    BEGUN.call_once(|| {
        line().means = Some(Means { resolver, http, metered });
        let _ = std::thread::Builder::new().name("downloads".into()).spawn(work);
    });
}

/// Queues songs to download in the background, and gives those it took:
/// not the ones saved or on their way already. Each one's result comes back
/// as `Event::Finished`.
pub fn queue(items: Vec<Item>, why: Why) -> Vec<Item> {
    queue_more(items, why, 0).0
}

/// `queue`, with `to_come` songs more that aren't known yet: `join` brings
/// them, so all of them end as one. Gives the batch they are.
pub(super) fn queue_more(items: Vec<Item>, why: Why, to_come: usize) -> (Vec<Item>, u64) {
    let batch = {
        let mut line = line();
        line.last_batch += 1;
        let batch = line.last_batch;
        if items.len() + to_come > 0 {
            line.batches.insert(batch, (0, items.len() + to_come));
        }
        batch
    };
    let places = items.len();
    (join(batch, items, why, places), batch)
}

/// Queues songs of a batch begun before, for `places` of those it still had
/// to come: the places no song takes are let go. Gives those it took.
pub(super) fn join(batch: u64, items: Vec<Item>, why: Why, places: usize) -> Vec<Item> {
    let saved = super::take_as(&items, why);
    let mut line = line();
    let mut fresh = Vec::new();
    for item in items {
        let Some(id) = item.video_id.clone().filter(|id| safe(id) && !saved.contains(id)) else { continue };
        if let Some(waiting) = line.songs.iter_mut().find(|song| song.id() == id) {
            waiting.why = stronger(waiting.why, why);
            continue;
        }
        fresh.push(item.clone());
        line.songs.push(Waiting { item, why, tries: 0, after: 0, batch });
    }
    for _ in fresh.len()..places {
        line.count(batch, false);
    }
    save(&line);
    drop(line);
    MOVED.notify_all();
    fresh
}

fn stronger(a: Why, b: Why) -> Why {
    let rank = |why| match why {
        Why::Song => 0,
        Why::List => 1,
        Why::Upkeep => 2,
    };
    if rank(a) <= rank(b) { a } else { b }
}

/// Takes songs still to come out of the line, the one downloading too.
pub fn cancel(ids: &HashSet<String>) {
    take_out(|song| ids.contains(song.id()));
}

/// `cancel`, but for those asked for by themselves. Gives those it took out.
pub(super) fn cancel_unless_asked(ids: &HashSet<String>) -> Vec<Item> {
    take_out(|song| song.why != Why::Song && ids.contains(song.id()))
}

fn take_out(which: impl Fn(&Waiting) -> bool) -> Vec<Item> {
    let mut line = line();
    let (out, stay): (Vec<Waiting>, Vec<Waiting>) = std::mem::take(&mut line.songs).into_iter().partition(which);
    line.songs = stay;
    if out.is_empty() {
        return Vec::new();
    }
    if let Some((_, stop)) = line.running.as_ref().filter(|(id, _)| out.iter().any(|song| song.id() == id)) {
        stop.store(true, Ordering::SeqCst);
    }
    let gone: Vec<u64> = out.iter().map(|song| song.batch).collect();
    for batch in gone {
        line.count(batch, false);
    }
    save(&line);
    drop(line);
    EVENTS.emit(Event::Changed);
    out.into_iter().map(|song| song.item).collect()
}

impl Line {
    /// One song of `batch` is over with. How many were before it, and of
    /// how many.
    fn count(&mut self, batch: u64, done: bool) -> (usize, usize) {
        let Some((ended, total)) = self.batches.get_mut(&batch) else { return (0, 1) };
        let before = *ended;
        if done {
            *ended += 1;
        } else {
            *total -= 1;
        }
        let of = *total;
        if *ended >= *total {
            self.batches.remove(&batch);
        }
        (before, of)
    }
}

/// Every song still to come, in the order they will.
pub fn queued() -> Vec<String> {
    let line = line();
    let mut songs: Vec<&Waiting> = line.songs.iter().collect();
    let running = line.running.as_ref().map(|(id, _)| id.as_str());
    songs.sort_by_key(|song| (Some(song.id()) != running, song.why == Why::Upkeep));
    songs.into_iter().map(|song| song.id().to_string()).collect()
}

/// The songs still to come.
pub(super) fn items() -> Vec<Item> {
    line().songs.iter().map(|song| song.item.clone()).collect()
}

/// The title of a song still to come.
pub fn queued_title(video_id: &str) -> Option<String> {
    line().songs.iter().find(|song| song.id() == video_id).map(|song| song.item.title.clone())
}

pub(super) fn waiting_for(which: impl Fn(Why) -> bool) -> Vec<String> {
    line().songs.iter().filter(|song| which(song.why)).map(|song| song.id().to_string()).collect()
}

pub(super) fn is_queued(video_id: &str) -> bool {
    line().songs.iter().any(|song| song.id() == video_id)
}

/// What the songs still to come wait for. None while one downloads or can,
/// and with none to come.
pub fn held() -> Option<Held> {
    let line = line();
    if line.running.is_some() || line.songs.is_empty() {
        return None;
    }
    if line.offline_until > now() {
        return Some(Held::Connection);
    }
    holds(&line.songs, Terms::now(line.means.as_ref()?))
}

/// What to tell the user once these were asked for.
pub fn on_their_way(fresh: &[Item]) -> String {
    say(fresh, held())
}

fn say(fresh: &[Item], held: Option<Held>) -> String {
    let what = match fresh {
        [] => return "Already downloaded".into(),
        [one] => one.title.clone(),
        all => format!("{} songs", all.len()),
    };
    match held {
        None => format!("Downloading {what}"),
        Some(Held::Wifi) => format!("{what} will download on Wi-Fi"),
        Some(Held::Connection) => format!("{what} will download once you're online"),
        Some(Held::Space) => format!("Not enough space to download {what}"),
    }
}

/// What the song next in turn waits for, when all of them wait.
fn holds(songs: &[Waiting], terms: Terms) -> Option<Held> {
    if songs.iter().any(|song| terms.hold(song.why).is_none()) {
        return None;
    }
    terms.hold(songs.iter().min_by_key(|song| song.why == Why::Upkeep)?.why)
}

/// Whether downloads wait for a connection that isn't paid by the amount.
pub fn wifi_only() -> bool {
    crate::store::load_switch("download-wifi-only", false)
}

pub fn set_wifi_only(on: bool) {
    crate::store::save_switch("download-wifi-only", on);
    connection_changed();
}

/// The connection changed: looks at once whether they can go on.
pub fn connection_changed() {
    line().offline_until = 0;
    MOVED.notify_all();
    EVENTS.emit(Event::Changed);
}

/// Which song is next: those asked for before upkeep, in the order asked.
fn next(songs: &[Waiting], terms: Terms, now: u64) -> Option<usize> {
    let ready = |song: &&(usize, &Waiting)| song.1.after <= now && terms.hold(song.1.why).is_none();
    let songs: Vec<(usize, &Waiting)> = songs.iter().enumerate().collect();
    songs.iter().filter(ready).min_by_key(|(n, song)| (song.why == Why::Upkeep, *n)).map(|(n, _)| *n)
}

fn work() {
    crate::karaoke::step_back();
    loop {
        let (song, stop, means) = {
            let mut line = line();
            loop {
                let means = line.means.clone().filter(|_| !line.songs.is_empty() && line.offline_until <= now());
                let found = means.and_then(|means| Some((next(&line.songs, Terms::now(&means), now())?, means)));
                if let Some((at, means)) = found {
                    let song = line.songs[at].clone();
                    let stop = Arc::new(AtomicBool::new(false));
                    line.running = Some((song.id().to_string(), stop.clone()));
                    break (song, stop, means);
                }
                line = if line.songs.is_empty() {
                    MOVED.wait(line).unwrap_or_else(PoisonError::into_inner)
                } else {
                    MOVED.wait_timeout(line, LOOK).unwrap_or_else(PoisonError::into_inner).0
                };
            }
        };
        let id = song.id().to_string();
        // Fetched ahead for the player at this moment: that copy will do.
        while !state().busy.insert(id.clone()) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let result = download(Some(means.resolver.as_ref()), &means.http, &song.item, song.why, &stop);
        {
            let mut state = state();
            state.busy.remove(&id);
            state.progress.remove(&id);
        }
        ended(song, result, stop.load(Ordering::SeqCst));
    }
}

/// Takes a song that is through out of the line, or leaves it for later.
fn ended(song: Waiting, result: Result<(), String>, stopped: bool) {
    let offline = result.is_err() && !stopped && !super::online();
    let mut line = line();
    line.running = None;
    if offline {
        line.offline_until = now() + OFFLINE;
        drop(line);
        EVENTS.emit(Event::Changed);
        return;
    }
    if stopped {
        drop(line);
        // It got here before the word did.
        if result.is_ok() {
            super::lists::clear_unneeded(&[song.id().to_string()]);
        }
        EVENTS.emit(Event::Changed);
        return;
    }
    if result.is_err() && song.tries + 1 < TRIES {
        if let Some(waiting) = line.songs.iter_mut().find(|other| other.id() == song.id()) {
            waiting.tries += 1;
            waiting.after = now() + TRY_AGAIN * u64::from(waiting.tries);
        }
        return;
    }
    let asked = line.songs.iter().any(|other| other.id() == song.id() && other.why == Why::Song);
    line.songs.retain(|other| other.id() != song.id());
    let (n, total) = line.count(song.batch, true);
    save(&line);
    drop(line);
    if result.is_ok() {
        // Asked for by itself while it was on its way for a list.
        if asked && song.why != Why::Song {
            super::take_as(std::slice::from_ref(&song.item), Why::Song);
        }
        crate::lyrics_saved::want(song.id(), false);
    }
    EVENTS.emit(Event::Finished { quiet: song.why == Why::Upkeep, item: song.item, result, n, total });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, why: Why) -> Waiting {
        let item = Item { title: id.to_uppercase(), video_id: Some(id.into()), ..Item::default() };
        Waiting { item, why, tries: 0, after: 0, batch: 0 }
    }

    const WIFI: Terms = Terms { metered: false, wifi_only: false, free: u64::MAX };
    const MOBILE: Terms = Terms { metered: true, ..WIFI };

    #[test]
    fn what_was_asked_for_goes_before_upkeep() {
        let songs = [song("a", Why::Upkeep), song("b", Why::List), song("c", Why::Song)];
        assert_eq!(next(&songs, WIFI, 10), Some(1));
        assert_eq!(next(&songs, Terms { wifi_only: true, ..MOBILE }, 10), None);
        assert_eq!(next(&songs[..1], MOBILE, 10), None, "upkeep never uses mobile data");
        let later = [Waiting { after: 20, ..song("a", Why::Song) }, song("b", Why::Song)];
        assert_eq!(next(&later, WIFI, 10), Some(1));
    }

    #[test]
    fn it_says_what_they_wait_for() {
        let songs = [song("a", Why::Upkeep), song("b", Why::Song)];
        assert_eq!(holds(&songs, MOBILE), None);
        assert_eq!(holds(&songs, Terms { wifi_only: true, ..MOBILE }), Some(Held::Wifi));
        assert_eq!(holds(&songs[..1], MOBILE), Some(Held::Wifi));
    }

    #[test]
    fn asking_for_songs_says_when_they_will_come() {
        let songs = [song("a", Why::Song).item, song("b", Why::Song).item];
        assert_eq!(say(&[], Some(Held::Wifi)), "Already downloaded");
        assert_eq!(say(&songs[..1], None), "Downloading A");
        assert_eq!(say(&songs, Some(Held::Wifi)), "2 songs will download on Wi-Fi");
        assert_eq!(say(&songs, Some(Held::Space)), "Not enough space to download 2 songs");
    }

    #[test]
    fn a_nearly_full_drive_is_left_room() {
        let songs = [song("a", Why::Upkeep), song("b", Why::Song)];
        let low = Terms { free: UPKEEP_ROOM - 1, ..WIFI };
        assert_eq!((next(&songs, low, 10), holds(&songs, low)), (Some(1), None));
        assert_eq!((next(&songs[..1], low, 10), holds(&songs[..1], low)), (None, Some(Held::Space)));
        let full = Terms { free: ROOM - 1, ..WIFI };
        assert_eq!((next(&songs, full, 10), holds(&songs, full)), (None, Some(Held::Space)));
    }

    #[test]
    fn the_line_comes_back_as_it_was() {
        let read = read(&write(&[song("a", Why::Song), song("b", Why::List), song("c", Why::Upkeep)]));
        let back: Vec<_> = read.iter().map(|s| (s.id(), s.item.title.as_str(), s.why)).collect();
        assert_eq!(back, [("a", "A", Why::Song), ("b", "B", Why::List), ("c", "C", Why::Upkeep)]);
        assert!(super::read("not json").is_empty());
    }

    #[test]
    fn a_batch_counts_what_was_not_cancelled() {
        let mut line = Line::default();
        line.batches.insert(1, (0, 3));
        assert_eq!(line.count(1, true), (0, 3));
        line.count(1, false);
        assert_eq!(line.count(1, true), (1, 2), "the last of the two left");
        assert!(line.batches.is_empty());
    }
}
