//! Playlists and albums downloaded whole. Each is remembered with its songs
//! in order, opens with no connection, and is kept up to date: songs added
//! to it download, and those taken off it go, unless they were downloaded
//! by themselves or another list has them.

use super::space::{too_big, Start};
use super::waiting::{self, Why};
use super::{cover_file, downloads_dir, now, smart, state, undo, write_atomic, Event, EVENTS};
use crate::innertube::model::{Header, Item, Kind, Page, PageKind, Shelf};
use crate::innertube::Client;
use crate::spotify::{self, Track};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::Duration;

/// How old a list gets before it is looked at again, in seconds: a little
/// under a day, so one looked at each night is due the next.
const DUE: u64 = 20 * 3600;
/// After the app starts, and between looks at whether a list is due.
const SETTLE: Duration = Duration::from_secs(60);
const REST: Duration = Duration::from_secs(30 * 60);
/// How many of a Spotify list's songs are looked for before those found join
/// the downloads.
const FEW: usize = 20;

#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    item: Item,
    songs: Vec<String>,
    /// Songs of it whose downloads were removed by hand, not to come back.
    skipped: Vec<String>,
    /// When it was downloaded, and last found up to date, in Unix seconds.
    at: u64,
    checked: u64,
    /// Its downloads were cancelled while its songs were still being found:
    /// those found later stay away too.
    stopped: bool,
}

impl List {
    fn id(&self) -> &str {
        self.item.browse_id.as_deref().unwrap_or_default()
    }

    fn has(&self, video_id: &str) -> bool {
        self.songs.iter().any(|id| id == video_id) && !self.skipped.iter().any(|id| id == video_id)
    }

    /// Puts songs found since in it, in its order, and leaves out none it had.
    fn join(&mut self, now: Vec<String>, here: impl Fn(&str) -> bool) {
        if self.stopped {
            let new = now.iter().filter(|id| !self.songs.contains(id) && !self.skipped.contains(id) && !here(id));
            let new: Vec<String> = new.cloned().collect();
            self.skipped.extend(new);
        }
        self.songs = joined(&self.songs, now);
    }
}

fn lists() -> MutexGuard<'static, Vec<List>> {
    static LISTS: OnceLock<Mutex<Vec<List>>> = OnceLock::new();
    LISTS
        .get_or_init(|| Mutex::new(read(&file().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default())))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn file() -> Option<std::path::PathBuf> {
    Some(downloads_dir()?.join("lists.json"))
}

fn read(text: &str) -> Vec<List> {
    let lists: Value = serde_json::from_str(text).unwrap_or_default();
    let ids = |list: &Value, key: &str| list[key].as_array().into_iter().flatten().filter_map(|id| Some(id.as_str()?.to_string())).collect();
    let lists = lists.as_array().into_iter().flatten();
    lists
        .map(|list| List {
            item: Item::from_json(&list["item"]),
            songs: ids(list, "songs"),
            skipped: ids(list, "skipped"),
            at: list["at"].as_u64().unwrap_or(0),
            checked: list["checked"].as_u64().unwrap_or(0),
            stopped: list["stopped"].as_bool().unwrap_or(false),
        })
        .filter(|list| !list.id().is_empty())
        .collect()
}

fn write(lists: &[List]) -> String {
    let lists = lists.iter().map(|list| {
        json!({ "item": list.item.to_json(), "songs": list.songs, "skipped": list.skipped, "at": list.at, "checked": list.checked, "stopped": list.stopped })
    });
    Value::from(lists.collect::<Vec<_>>()).to_string()
}

fn save(lists: &[List]) {
    if let Some(path) = file() {
        let _ = write_atomic(&path, write(lists).as_bytes());
    }
}

/// The page a list is known by: its own, or the one of the playlist behind
/// it where a card came with only that.
pub fn id_of(item: &Item) -> Option<String> {
    item.browse_id.clone().or_else(|| Some(format!("VL{}", item.playlist_id.as_ref()?)))
}

/// The page ids of every list kept.
pub fn ids() -> Vec<String> {
    lists().iter().map(|list| list.id().to_string()).collect()
}

/// Whether an album or playlist can be downloaded whole: Spotify's too, whose
/// songs are looked for on YouTube Music first.
pub fn can_keep(item: &Item) -> bool {
    crate::menu::is_collection(item) || item.browse_id.as_deref().is_some_and(spotify::has_songs)
}

pub fn is_kept(id: &str) -> bool {
    lists().iter().any(|list| list.id() == id)
}

/// A list whose songs are being looked up.
struct Search {
    ticket: u64,
    id: String,
    /// How many songs are known to be left.
    left: usize,
    /// Nothing it finds will download.
    quiet: bool,
}

static SEARCHES: Mutex<Vec<Search>> = Mutex::new(Vec::new());

fn searches() -> MutexGuard<'static, Vec<Search>> {
    SEARCHES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many of a list's songs are still to be found. None for one that isn't
/// being looked up.
pub(super) fn to_find(id: &str) -> Option<usize> {
    searches().iter().find(|search| search.id == id && !search.quiet).map(|search| search.left)
}

/// How many songs of all lists are still to be found before they download.
pub fn finding() -> usize {
    searches().iter().filter(|search| !search.quiet).map(|search| search.left).sum()
}

/// Marks a list as asked for until it goes. The search ends early once its
/// mark is taken away.
struct Asked {
    id: String,
    ticket: u64,
}

impl Asked {
    fn new(id: String, quiet: bool) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let ticket = LAST.fetch_add(1, Ordering::Relaxed);
        searches().push(Search { ticket, id: id.clone(), left: 0, quiet });
        EVENTS.emit(Event::Changed);
        Asked { id, ticket }
    }

    fn left(&self, songs: usize) {
        if let Some(search) = searches().iter_mut().find(|search| search.ticket == self.ticket) {
            search.left = songs;
        }
        EVENTS.emit(Event::Changed);
    }

    fn goes_on(&self) -> bool {
        searches().iter().any(|search| search.ticket == self.ticket)
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        searches().retain(|search| search.ticket != self.ticket);
        EVENTS.emit(Event::Changed);
    }
}

/// Downloads a playlist or album whole and remembers it. Gives the songs
/// that weren't here yet, or asks first when they won't fit, unless told to
/// `anyway`. Blocks on the network for what is in it, but not for finding a
/// Spotify list's songs, which goes on by itself.
pub fn download(client: &Client, http: &ureq::Agent, item: &Item, anyway: bool) -> Result<Start, String> {
    let too_big = |songs: &[Item]| if anyway { None } else { too_big(songs) };
    let _asked = match id_of(item).map(|id| Asked::new(id, false)) {
        Some(asked) if spotify::has_songs(&asked.id) => {
            let tracks = spotify_songs(http, &asked.id)?;
            let songs: Vec<Item> = tracks.iter().map(|track| spotify::song_item(track, spotify::known(track).flatten().as_ref())).collect();
            if let Some(ask) = too_big(&songs) {
                return Ok(Start::NoRoom(ask));
            }
            return download_spotify(client, http, item, asked, tracks).map(Start::Coming);
        }
        asked => asked,
    };
    let songs = songs_now(client, item)?;
    if songs.is_empty() {
        return Err("There are no songs in it".into());
    }
    if let Some(ask) = too_big(&songs) {
        return Ok(Start::NoRoom(ask));
    }
    Ok(Start::Coming(keep(http, item, songs, 0).0))
}

/// Remembers the list and queues its songs, `to_come` more of them still to
/// be found. Gives those that weren't here yet, and their batch.
fn keep(http: &ureq::Agent, item: &Item, songs: Vec<Item>, to_come: usize) -> (Vec<Item>, u64) {
    let Some(id) = id_of(item) else { return waiting::queue_more(songs, Why::Song, to_come) };
    let item = Item { browse_id: Some(id.clone()), ..item.clone() };
    super::save_cover(http, &item, &cover_name(&id));
    // One with songs to find is looked at again should the app close first.
    let checked = if to_come == 0 { now() } else { 0 };
    let before = {
        let mut lists = lists();
        let before = lists.iter().position(|list| list.id() == id).map(|at| lists.remove(at).songs);
        lists.push(List { item, songs: video_ids(&songs), skipped: Vec::new(), at: now(), checked, stopped: false });
        save(&lists);
        before.unwrap_or_default()
    };
    clear_unneeded(&before);
    waiting::queue_more(songs, Why::List, to_come)
}

/// What a list's cover is kept as. Spotify's ids have colons, which a file
/// name can't.
fn cover_name(id: &str) -> String {
    id.replace(':', "_")
}

/// A Spotify list's songs. Blocks.
fn spotify_songs(http: &ureq::Agent, id: &str) -> Result<Vec<Track>, String> {
    let cookie = crate::services::Settings::load().spotify_cookie;
    Ok(spotify::page(http, &cookie, id)?.1)
}

/// Those of a Spotify list's songs found on YouTube Music so far.
fn found(tracks: &[Track]) -> Vec<Item> {
    tracks.iter().filter_map(|track| Some(spotify::song_item(track, Some(&spotify::known(track)??)))).collect()
}

fn not_looked_for(tracks: &[Track]) -> Vec<Track> {
    tracks.iter().filter(|track| spotify::known(track).is_none()).cloned().collect()
}

/// Downloads the songs of a Spotify list found already, and the others as
/// they are. Gives all that will come, as far as is known.
fn download_spotify(client: &Client, http: &ureq::Agent, item: &Item, asked: Asked, tracks: Vec<Track>) -> Result<Vec<Item>, String> {
    if tracks.is_empty() {
        return Err("There are no songs in it".into());
    }
    let missing = not_looked_for(&tracks);
    asked.left(missing.len());
    let (mut fresh, batch) = keep(http, item, found(&tracks), missing.len());
    if !missing.is_empty() {
        fresh.extend(missing.iter().map(|track| spotify::song_item(track, None)));
        let client = client.clone();
        let _ = std::thread::Builder::new().name("spotify-list".into()).spawn(move || {
            find_rest(&client, &asked, &tracks, |songs, places| {
                waiting::join(batch, songs, Why::List, places);
            });
        });
    }
    Ok(fresh)
}

/// Looks for the songs of a Spotify list not looked for yet, a few at a time,
/// and adds those it finds to the list. `came` hears the ones found and how
/// many were looked for. Stops once the list is let go of or its downloads
/// are cancelled. Blocks.
fn find_rest(client: &Client, asked: &Asked, tracks: &[Track], mut came: impl FnMut(Vec<Item>, usize)) {
    let id = &asked.id;
    let missing = not_looked_for(tracks);
    let mut left = missing.len();
    for few in missing.chunks(FEW) {
        if !asked.goes_on() || !is_kept(id) {
            came(Vec::new(), left);
            return;
        }
        spotify::match_all(client, few, |_| {});
        left -= few.len();
        add(id, &found(tracks));
        came(wanted(id, found(few)), few.len());
        asked.left(left);
    }
    checked(id);
}

fn add(id: &str, songs: &[Item]) {
    let mut lists = lists();
    if let Some(list) = lists.iter_mut().find(|list| list.id() == id) {
        list.join(video_ids(songs), super::is_downloaded);
        save(&lists);
    }
}

fn joined(had: &[String], now: Vec<String>) -> Vec<String> {
    let known: HashSet<&String> = now.iter().collect();
    let others: Vec<String> = had.iter().filter(|id| !known.contains(id)).cloned().collect();
    now.into_iter().chain(others).collect()
}

/// Those of `songs` a list has, but for the ones removed from it by hand.
fn wanted(id: &str, songs: Vec<Item>) -> Vec<Item> {
    let lists = lists();
    let Some(list) = lists.iter().find(|list| list.id() == id) else { return Vec::new() };
    songs.into_iter().filter(|song| song.video_id.as_ref().is_some_and(|id| list.has(id))).collect()
}

/// A list was found up to date.
fn checked(id: &str) {
    let mut lists = lists();
    if let Some(list) = lists.iter_mut().find(|list| list.id() == id) {
        list.checked = now();
        save(&lists);
    }
}

/// Brings a Spotify list up to date. A song whose search failed may still be
/// in it, so then none are let go of. Blocks.
fn update_spotify(client: &Client, id: &str) {
    let http = crate::innertube::agent(Duration::from_secs(20));
    let Ok(tracks) = spotify_songs(&http, id) else { return };
    add(id, &found(&tracks));
    waiting::queue(wanted(id, found(&tracks)), Why::Upkeep);
    let missing = not_looked_for(&tracks).len();
    if missing > 0 {
        let stopped = lists().iter().any(|list| list.id() == id && list.stopped);
        let asked = Asked::new(id.to_string(), stopped);
        asked.left(missing);
        find_rest(client, &asked, &tracks, |songs, _| {
            waiting::queue(songs, Why::Upkeep);
        });
    }
    if not_looked_for(&tracks).is_empty() {
        changed(id, found(&tracks));
    }
}

fn video_ids(songs: &[Item]) -> Vec<String> {
    let mut seen = HashSet::new();
    songs.iter().filter_map(|song| song.video_id.clone()).filter(|id| seen.insert(id.clone())).collect()
}

/// Lets go of a list, and of its songs nothing else keeps. How many of
/// them went. `undo::put_back` brings it back for a little while, but for
/// smart downloads, which are turned off. Blocks on the disk.
pub fn forget(id: &str) -> usize {
    let smart = id == smart::ID;
    if smart {
        smart::switch_off();
    }
    let list = {
        let mut lists = lists();
        let Some(at) = lists.iter().position(|list| list.id() == id) else { return 0 };
        let list = lists.remove(at);
        save(&lists);
        list
    };
    searches().retain(|search| search.id != id);
    let unneeded = unneeded(&list.songs);
    let waiting = waiting::cancel_unless_asked(&unneeded);
    let gone = only_for_lists(unneeded);
    let removed = gone.len();
    let list = Gone { list, waiting };
    if smart {
        super::delete(&gone);
        list.settle();
    } else {
        undo::keep(undo::Removed { songs: super::take(&gone), skipped: Vec::new(), list: Some(list) });
    }
    EVENTS.emit(Event::Changed);
    removed
}

/// A list let go of, with those of its songs that were still to come.
pub(super) struct Gone {
    list: List,
    waiting: Vec<Item>,
}

impl Gone {
    /// It stays gone: its cover goes too, unless it was downloaded again.
    pub(super) fn settle(self) {
        if let Some(cover) = cover_file(&cover_name(self.list.id())).filter(|_| !is_kept(self.list.id())) {
            let _ = std::fs::remove_file(cover);
        }
    }

    pub(super) fn put_back(self) {
        let mut lists = lists();
        if !lists.iter().any(|list| list.id() == self.list.id()) {
            lists.push(self.list);
            save(&lists);
        }
        drop(lists);
        waiting::queue(self.waiting, Why::List);
    }
}

/// Removes those of `songs` that no list has and that weren't downloaded by
/// themselves, here or still to come. How many went.
pub(super) fn clear_unneeded(songs: &[String]) -> usize {
    let unneeded = unneeded(songs);
    waiting::cancel_unless_asked(&unneeded);
    let gone = only_for_lists(unneeded);
    super::delete(&gone);
    gone.len()
}

/// Those of `songs` that no list has.
fn unneeded(songs: &[String]) -> HashSet<String> {
    let lists = lists();
    songs.iter().filter(|id| !lists.iter().any(|list| list.has(id))).cloned().collect()
}

/// Those of `songs` here that weren't downloaded by themselves.
fn only_for_lists(songs: HashSet<String>) -> Vec<String> {
    let state = state();
    songs.into_iter().filter(|id| state.downloads.get(id).is_some_and(|saved| !saved.own)).collect()
}

/// The downloads of songs in lists were removed by hand: they stay away.
/// The lists that had any, by page id, for `unskip`.
pub(super) fn skip(video_ids: &[String]) -> Vec<(String, String)> {
    let mut lists = lists();
    let mut skipped = Vec::new();
    for list in lists.iter_mut() {
        for id in video_ids.iter().filter(|id| list.has(id)).collect::<Vec<_>>() {
            list.skipped.push(id.clone());
            skipped.push((list.id().to_string(), id.clone()));
        }
    }
    if !skipped.is_empty() {
        save(&lists);
    }
    skipped
}

/// Undoes `skip`, by what it gave.
pub(super) fn unskip(skipped: &[(String, String)]) {
    if skipped.is_empty() {
        return;
    }
    let mut lists = lists();
    for list in lists.iter_mut() {
        let id = list.id().to_string();
        list.skipped.retain(|song| !skipped.iter().any(|(page, back)| *page == id && back == song));
    }
    save(&lists);
}

/// The lists, newest first, each saying how much of it is here: "Playlist •
/// 42 songs", or "Playlist • 12 of 42 songs".
pub fn cards() -> Vec<Item> {
    let mut lists = lists().clone();
    // The songs picked for you lead.
    lists.sort_by_key(|list| (list.id() != smart::ID, std::cmp::Reverse(list.at)));
    lists.into_iter().map(|list| Item { subtitle: card_line(&list), thumb: thumb(&list), ..list.item }).collect()
}

fn card_line(list: &List) -> String {
    let kind = match list.item.kind {
        _ if list.id() == smart::ID => "",
        Kind::Album => "Album • ",
        _ => "Playlist • ",
    };
    format!("{kind}{}", count_line(list))
}

fn count_line(list: &List) -> String {
    let state = state();
    let wanted: Vec<&String> = list.songs.iter().filter(|id| list.has(id)).collect();
    let here = wanted.iter().filter(|id| state.downloads.contains_key(**id)).count();
    counted(here, wanted.len())
}

fn counted(here: usize, of: usize) -> String {
    let songs = if of == 1 { "song" } else { "songs" };
    if here == of { format!("{of} {songs}") } else { format!("{here} of {of} {songs}") }
}

/// Its own cover, or for smart downloads their first song's.
fn thumb(list: &List) -> String {
    let own = if list.id() == smart::ID { list.songs.iter().find(|id| super::is_downloaded(id)).cloned() } else { Some(cover_name(list.id())) };
    own.and_then(|name| cover_file(&name)).filter(|path| path.is_file()).map_or_else(|| list.item.thumb.clone(), |path| format!("file:{}", path.display()))
}

/// A list's page from what is here alone, its songs in its order. None for
/// one that isn't downloaded.
pub fn page(id: &str) -> Option<Page> {
    let list = lists().iter().find(|list| list.id() == id)?.clone();
    let mut here: std::collections::HashMap<String, Item> =
        super::downloads().into_iter().filter_map(|song| Some((song.video_id.clone()?, song))).collect();
    let items: Vec<Item> = list.songs.iter().filter_map(|id| here.remove(id)).collect();
    let header = Header {
        kind: PageKind::Playlist,
        label: match (id == smart::ID, list.item.kind) {
            (true, _) => String::new(),
            (_, Kind::Album) => "Album".into(),
            _ => "Playlist".into(),
        },
        title: list.item.title.clone(),
        byline: list.item.artists.first().map(|(name, _)| name.clone()).unwrap_or_default(),
        meta: count_line(&list),
        thumb: thumb(&list),
        playlist_id: list.item.playlist_id.clone(),
        ..Header::default()
    };
    Some(Page {
        title: list.item.title.clone(),
        shelves: vec![Shelf { items, ..Shelf::default() }],
        header: Some(header),
        ..Page::default()
    })
}

/// Any page by its browse id. A downloaded list whose page can't be had, as
/// with no connection, opens from what is here. Blocks.
pub fn browse(client: &Client, id: &str, params: Option<&str>) -> Result<Page, String> {
    if id == smart::ID {
        return page(id).ok_or_else(|| "Smart downloads are off".into());
    }
    crate::upcoming::browse(client, id, params).or_else(|error| here(id).ok_or(error))
}

/// A downloaded list's page, once any of its songs are here.
pub fn here(id: &str) -> Option<Page> {
    page(id).filter(|page| !page.shelves[0].items.is_empty())
}

/// The songs a list has now, never those from here (`browse`). Blocks.
fn songs_now(client: &Client, item: &Item) -> Result<Vec<Item>, String> {
    let id = id_of(item).ok_or("Nothing to download")?;
    let page = if crate::dj::is_dj(&id) {
        crate::dj::page(&id)?
    } else if id.starts_with(crate::liked_by::PREFIX) {
        crate::liked_by::open(client, &id)?
    } else {
        crate::upcoming::browse(client, &id, item.params.as_deref())?
    };
    crate::menu::every_song(client, &page)
}

/// Keeps the lists up to date while the app runs, on connections that
/// aren't paid by the amount. Only the first call counts.
pub fn begin(client: &Client, metered: fn() -> bool) {
    static BEGUN: Once = Once::new();
    let client = client.clone();
    BEGUN.call_once(|| {
        let _ = std::thread::Builder::new().name("downloaded-lists".into()).spawn(move || {
            std::thread::sleep(SETTLE);
            loop {
                if due() && !metered() && super::online() {
                    update(&client);
                }
                std::thread::sleep(REST);
            }
        });
    });
}

/// Brings the lists not looked at for a day up to date, smart downloads
/// among them. Blocks on the network; the songs themselves come after, as
/// `waiting` has them.
pub fn update(client: &Client) {
    static UPDATING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = UPDATING.lock().unwrap_or_else(PoisonError::into_inner);
    let due = |checked: u64| now().saturating_sub(checked) >= DUE;
    let old: Vec<Item> = lists().iter().filter(|list| list.id() != smart::ID && due(list.checked)).map(|list| list.item.clone()).collect();
    for item in old {
        let id = item.browse_id.as_deref().unwrap_or_default();
        if to_find(id).is_some() {
            continue;
        }
        if spotify::has_songs(id) {
            update_spotify(client, id);
            continue;
        }
        // One that can't be read, as when signed out, stays as it is.
        if let Ok(songs) = songs_now(client, &item) {
            changed(id, songs);
        }
    }
    let smart_checked = lists().iter().find(|list| list.id() == smart::ID).map_or(0, |list| list.checked);
    if smart::on() && due(smart_checked) {
        smart::refresh(client);
    }
}

/// Whether `update` has something to do.
fn due() -> bool {
    let old = |checked: u64| now().saturating_sub(checked) >= DUE;
    let lists = lists();
    lists.iter().any(|list| old(list.checked)) || smart::on() && !lists.iter().any(|list| list.id() == smart::ID)
}

/// A list has these songs now: downloads the new ones, and lets go of those
/// it lost.
pub(super) fn changed(id: &str, songs: Vec<Item>) {
    // Nothing to go by, as for a private playlist signed out: looked at
    // again in a day, with what is here left alone.
    if songs.is_empty() {
        return checked(id);
    }
    let (new, lost) = {
        let mut lists = lists();
        let Some(list) = lists.iter_mut().find(|list| list.id() == id) else { return };
        let (new, lost) = take(list, &video_ids(&songs));
        list.checked = now();
        list.stopped = false;
        save(&lists);
        (new, lost)
    };
    clear_unneeded(&lost);
    waiting::queue(songs.into_iter().filter(|song| song.video_id.as_ref().is_some_and(|id| new.contains(id))).collect(), Why::Upkeep);
    EVENTS.emit(Event::Changed);
}

/// Takes everything still to come out of the line. Songs of lists stay away
/// from now on; smart downloads are picked again another day.
pub fn cancel_all() {
    stop_searches();
    let asked = waiting::waiting_for(|why| why != Why::Upkeep);
    let all = waiting::queued().into_iter().collect();
    skip(&asked);
    waiting::cancel(&all);
}

fn stop_searches() {
    let stopped: Vec<Search> = std::mem::take(&mut *searches());
    let mut lists = lists();
    for list in lists.iter_mut().filter(|list| stopped.iter().any(|search| search.id == list.id())) {
        list.stopped = true;
        list.checked = now();
    }
    save(&lists);
}

/// Gives `list` the songs it has now. Those to have here, and those it lost.
fn take(list: &mut List, songs: &[String]) -> (HashSet<String>, Vec<String>) {
    let lost: Vec<String> = list.songs.iter().filter(|id| !songs.contains(id)).cloned().collect();
    list.songs = songs.to_vec();
    list.skipped.retain(|id| songs.contains(id));
    (songs.iter().filter(|id| list.has(id)).cloned().collect(), lost)
}

/// Remembers the smart downloads list, empty until `changed` fills it.
pub(super) fn add_smart(item: Item) {
    let mut lists = lists();
    if !lists.iter().any(|list| list.id() == smart::ID) {
        lists.push(List { item, at: now(), ..List::default() });
        save(&lists);
    }
}

pub(super) fn songs_of(id: &str) -> Vec<String> {
    lists().iter().find(|list| list.id() == id).map(|list| list.songs.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(songs: &[&str], skipped: &[&str]) -> List {
        let strings = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let item = Item { kind: Kind::Playlist, title: "Mine".into(), browse_id: Some("VLPL1".into()), ..Item::default() };
        List { item, songs: strings(songs), skipped: strings(skipped), at: 5, checked: 6, stopped: false }
    }

    #[test]
    fn a_list_follows_its_playlist() {
        let mut mine = list(&["a", "b", "c"], &["b", "c"]);
        let (wanted, lost) = take(&mut mine, &["d".into(), "b".into(), "a".into()]);
        assert_eq!(lost, ["c"]);
        assert_eq!(wanted, HashSet::from(["a".into(), "d".into()]), "b was removed by hand");
        assert_eq!(mine.songs, ["d", "b", "a"]);
        assert_eq!(mine.skipped, ["b"]);
        // Added again after it was gone, it is wanted like any other.
        take(&mut mine, &["a".into()]);
        assert!(take(&mut mine, &["a".into(), "b".into()]).0.contains("b"));
    }

    #[test]
    fn lists_come_back_as_they_were() {
        let lists = [list(&["a", "b"], &["b"]), List { stopped: true, ..list(&["c"], &[]) }];
        assert_eq!(read(&write(&lists)), lists);
        assert!(read("").is_empty());
    }

    #[test]
    fn a_list_says_how_much_of_it_is_here() {
        assert_eq!(counted(3, 3), "3 songs");
        assert_eq!(counted(1, 1), "1 song");
        assert_eq!(counted(0, 12), "0 of 12 songs");
    }

    #[test]
    fn songs_found_later_take_their_place_and_none_is_lost() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(joined(&ids(&["a", "c", "x"]), ids(&["a", "b", "c"])), ["a", "b", "c", "x"]);
    }

    #[test]
    fn songs_found_after_a_cancel_stay_away() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let mut mine = List { stopped: true, ..list(&["a", "b"], &["b"]) };
        mine.join(ids(&["a", "b", "c", "d"]), |id| id == "d");
        assert_eq!(mine.songs, ["a", "b", "c", "d"]);
        assert_eq!(mine.skipped, ["b", "c"], "d is here already");
        mine.stopped = false;
        mine.join(ids(&["e"]), |_| false);
        assert!(mine.has("e"));
    }

    #[test]
    fn a_search_ends_with_its_own_mark_alone() {
        let (id, quiet) = ("spotify:playlist:marks", "spotify:playlist:quiet");
        let first = Asked::new(id.into(), false);
        first.left(5);
        assert_eq!(to_find(id), Some(5));
        searches().retain(|search| search.id != id);
        let second = Asked::new(id.into(), false);
        second.left(3);
        assert!(!first.goes_on() && second.goes_on());
        first.left(9);
        drop(first);
        assert_eq!(to_find(id), Some(3), "asked for again, the old search changes nothing");
        let _quiet = Asked::new(quiet.into(), true);
        assert_eq!(to_find(quiet), None);
    }

    /// Live: every song of a Spotify list joins the downloads, and its button
    /// says it is on its way all along.
    #[test]
    #[ignore]
    fn a_spotify_lists_songs_come_as_they_are_found() {
        use crate::offline::page::{self, Step};
        let id = "spotify:playlist:test";
        let songs = [("Guide light", "Wisp", 0), ("Instant Crush", "Daft Punk", 337_560), ("Creep", "Radiohead", 238_640), ("Yellow", "Coldplay", 266_773)];
        let tracks: Vec<Track> = songs
            .iter()
            .enumerate()
            .map(|(n, (title, artist, ms))| Track { id: format!("test-{}-{n}", now()), title: title.to_string(), artists: vec![artist.to_string()], duration_ms: *ms, ..Track::default() })
            .collect();
        forget(id);
        let client = Client::new();
        let item = Item { kind: Kind::Playlist, title: "Test".into(), browse_id: Some(id.into()), ..Item::default() };
        let first = spotify::find(&client, &tracks[1]).and_then(|song| song.video_id).expect("the first match");
        let coming = download_spotify(&client, &crate::innertube::agent(Duration::from_secs(20)), &item, Asked::new(id.into(), false), tracks.clone()).unwrap();
        println!("{} to come; {:?}", coming.len(), page::of(Some(id), &[first.clone()]).map(|now| (now.step, now.far)));
        assert_eq!(coming.len(), 4);
        while to_find(id).is_some() {
            let shown: Vec<String> = std::iter::once(first.clone()).chain(video_ids(&found(&tracks))).collect();
            assert_eq!(page::of(Some(id), &shown).unwrap().step, Step::Coming);
            std::thread::sleep(Duration::from_millis(50));
        }
        let all = video_ids(&found(&tracks));
        println!("found {} of 4; in the list {}; {:?}", all.len(), songs_of(id).len(), page::of(Some(id), &all).map(|now| now.step));
        assert!(all.len() >= 3 && all.iter().all(|song| waiting::is_queued(song)));
        assert_eq!((songs_of(id), page::of(Some(id), &all).unwrap().step), (all, Step::Coming));
        forget(id);
    }

    #[test]
    fn a_spotify_list_downloads_whole() {
        let page = |id: &str| Item { kind: Kind::Playlist, browse_id: Some(id.into()), ..Item::default() };
        assert!(can_keep(&page("spotify:liked")) && can_keep(&page("spotify:playlist:37i9")) && can_keep(&page("VLPL1")));
        assert!(!can_keep(&page("spotify:library")) && !can_keep(&page("spotify:artist:1")));
        assert!(cover_file(&cover_name("spotify:playlist:37i9")).is_some(), "its cover has a name a file can have");
    }

    #[test]
    fn a_card_with_only_its_playlist_is_known_by_its_page() {
        let card = Item { playlist_id: Some("PL1".into()), ..Item::default() };
        assert_eq!(id_of(&card).as_deref(), Some("VLPL1"));
        assert_eq!(id_of(&Item::default()), None);
    }
}
