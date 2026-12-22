//! The songs in your YouTube Music library: your likes, then every playlist's.
//! A Spotify song looked for on YouTube Music is taken from here first, so a
//! mix, a like or a playlist keeps to the version you already have.
//!
//! Read in the background when a match first needs them, kept on disk, and
//! read again once they are old.

use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::syncing::{youtube_songs, LIKED_MUSIC};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const FILE: &str = "your-songs";
/// How long they are gone by before they are read again, in seconds.
const FRESH: u64 = 6 * 3600;
/// How long after a try, one that failed included, before another.
const RETRY: Duration = Duration::from_secs(10 * 60);
/// How long a match waits for them when none are kept yet.
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// Playlists read at once, and at most.
const AT_ONCE: usize = 4;
const LISTS: usize = 80;

/// Your songs by what they are called (`song_version::edition_free`), likes
/// first.
pub struct Songs {
    /// When they were read, unix seconds.
    at: u64,
    by_title: HashMap<String, Vec<Item>>,
}

impl Songs {
    pub(crate) fn of(at: u64, items: impl IntoIterator<Item = Item>) -> Songs {
        let mut seen = HashSet::new();
        let mut by_title: HashMap<String, Vec<Item>> = HashMap::new();
        for mut item in items {
            if !item.video_id.as_ref().is_some_and(|id| seen.insert(id.clone())) {
                continue;
            }
            // Its place in the playlist it was read from says nothing here.
            item.set_video_id = None;
            by_title.entry(title_key(&item.title, &crate::history::artist_of(&item))).or_default().push(item);
        }
        Songs { at, by_title }
    }

    /// The ones called `title`, by whichever artist.
    pub(crate) fn called(&self, title: &str, artist: &str) -> &[Item] {
        self.by_title.get(&title_key(title, artist)).map_or(&[], Vec::as_slice)
    }

    fn load() -> Option<Songs> {
        let v: Value = serde_json::from_str(&crate::store::load(FILE)?).ok()?;
        Some(Songs::of(v["at"].as_u64()?, v["songs"].as_array()?.iter().map(Item::from_json)))
    }

    fn save(at: u64, items: &[Item]) {
        let songs: Vec<Value> = items.iter().map(Item::to_json).collect();
        let _ = crate::store::save(FILE, &json!({ "at": at, "songs": songs }).to_string());
    }
}

fn title_key(title: &str, artist: &str) -> String {
    crate::song_version::edition_free(title, artist)
}

#[derive(Default)]
struct State {
    loaded: bool,
    songs: Option<Arc<Songs>>,
    reading: bool,
    tried: Option<Instant>,
    /// Goes up when the songs are forgotten, so a read begun before that is
    /// dropped.
    account: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static READ: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, Option<State>> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.get_or_insert_default();
    state
}

fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

/// Your songs as last read, read again behind this when they are old. Waits
/// a few seconds the first time only. None when signed out or not read yet.
pub fn kept(client: &Client) -> Option<Arc<Songs>> {
    if !client.signed_in() {
        return None;
    }
    let mut guard = state();
    let state = guard.as_mut()?;
    if !state.loaded {
        state.loaded = true;
        state.songs = Songs::load().map(Arc::new);
    }
    let old = state.songs.as_ref().is_none_or(|songs| now().saturating_sub(songs.at) >= FRESH);
    if old && !state.reading && state.tried.is_none_or(|at| at.elapsed() >= RETRY) {
        state.reading = true;
        state.tried = Some(Instant::now());
        let (client, account) = (client.clone(), state.account);
        std::thread::spawn(move || {
            let items = read(&client);
            finish(account, items);
        });
    }
    if state.songs.is_none() {
        let left = FIRST_WAIT.saturating_sub(state.tried.map(|at| at.elapsed()).unwrap_or_default());
        let waiting = |s: &mut Option<State>| s.as_ref().is_some_and(|s| s.reading && s.songs.is_none());
        guard = READ.wait_timeout_while(guard, left, waiting).unwrap_or_else(|e| e.into_inner()).0;
    }
    guard.as_ref()?.songs.clone()
}

fn finish(account: u64, items: Result<Vec<Item>, String>) {
    let mut guard = state();
    let Some(state) = guard.as_mut().filter(|s| s.account == account) else { return };
    state.reading = false;
    match items {
        Ok(items) => {
            let at = now();
            Songs::save(at, &items);
            state.songs = Some(Arc::new(Songs::of(at, items)));
        }
        Err(e) => eprintln!("your songs could not be read: {e}"),
    }
    READ.notify_all();
}

/// Drops the songs, when the account signs out.
pub fn forget() {
    let mut guard = state();
    let account = guard.as_ref().map_or(0, |s| s.account) + 1;
    *guard = Some(State { account, ..State::default() });
    crate::store::clear(FILE);
    READ.notify_all();
}

/// Your likes, then your playlists' songs. A playlist that would not come is
/// left out; without the likes it is an error.
fn read(client: &Client) -> Result<Vec<Item>, String> {
    let mut songs = youtube_songs(client, LIKED_MUSIC)?.0;
    let lists: Vec<String> = crate::my_playlists::youtube(client)?
        .into_iter()
        .filter_map(|list| list.browse_id?.strip_prefix("VL").map(str::to_string))
        // Liked Music is read, and Episodes for Later has no songs.
        .filter(|id| id != LIKED_MUSIC && id != "SE")
        .take(LISTS)
        .collect();
    let next = AtomicUsize::new(0);
    let read: Mutex<Vec<(usize, Vec<Item>)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| {
                while let Some((n, id)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|n| Some((n, lists.get(n)?))) {
                    if let Ok((items, ..)) = youtube_songs(client, id) {
                        read.lock().unwrap_or_else(|e| e.into_inner()).push((n, items));
                    }
                }
            });
        }
    });
    let mut read = read.into_inner().unwrap_or_else(|e| e.into_inner());
    read.sort_by_key(|(n, _)| *n);
    songs.extend(read.into_iter().flat_map(|(_, items)| items));
    Ok(songs)
}
