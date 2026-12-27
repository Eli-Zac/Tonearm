//! Playlists and albums downloaded whole. Each is remembered with its songs
//! in order, opens with no connection, and is kept up to date: songs added
//! to it download, and those taken off it go, unless they were downloaded
//! by themselves or another list has them.

use super::waiting::{self, Why};
use super::{cover_file, downloads_dir, now, smart, state, undo, write_atomic, Event, EVENTS};
use crate::innertube::model::{Header, Item, Kind, Page, PageKind, Shelf};
use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::Duration;

/// How old a list gets before it is looked at again, in seconds: a little
/// under a day, so one looked at each night is due the next.
const DUE: u64 = 20 * 3600;
/// After the app starts, and between looks at whether a list is due.
const SETTLE: Duration = Duration::from_secs(60);
const REST: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    item: Item,
    songs: Vec<String>,
    /// Songs of it whose downloads were removed by hand, not to come back.
    skipped: Vec<String>,
    /// When it was downloaded, and last found up to date, in Unix seconds.
    at: u64,
    checked: u64,
}

impl List {
    fn id(&self) -> &str {
        self.item.browse_id.as_deref().unwrap_or_default()
    }

    fn has(&self, video_id: &str) -> bool {
        self.songs.iter().any(|id| id == video_id) && !self.skipped.iter().any(|id| id == video_id)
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
        })
        .filter(|list| !list.id().is_empty())
        .collect()
}

fn write(lists: &[List]) -> String {
    let lists = lists.iter().map(|list| {
        json!({ "item": list.item.to_json(), "songs": list.songs, "skipped": list.skipped, "at": list.at, "checked": list.checked })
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

pub fn is_kept(id: &str) -> bool {
    lists().iter().any(|list| list.id() == id)
}

/// The lists asked for whose songs are still being looked up.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn asked() -> MutexGuard<'static, Vec<String>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn is_asked(id: &str) -> bool {
    asked().iter().any(|asked| asked == id)
}

/// Marks a list as asked for until it goes.
struct Asked(String);

impl Asked {
    fn new(id: String) -> Self {
        asked().push(id.clone());
        EVENTS.emit(Event::Changed);
        Asked(id)
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        let mut asked = asked();
        if let Some(at) = asked.iter().position(|id| *id == self.0) {
            asked.remove(at);
        }
        drop(asked);
        EVENTS.emit(Event::Changed);
    }
}

/// Downloads a playlist or album whole and remembers it. Gives the songs
/// that weren't here yet. Blocks on the network for what is in it.
pub fn download(client: &Client, http: &ureq::Agent, item: &Item) -> Result<Vec<Item>, String> {
    let _asked = id_of(item).map(Asked::new);
    let songs = songs_now(client, item)?;
    if songs.is_empty() {
        return Err("There are no songs in it".into());
    }
    Ok(keep(http, item, songs))
}

fn keep(http: &ureq::Agent, item: &Item, songs: Vec<Item>) -> Vec<Item> {
    let Some(id) = id_of(item) else { return waiting::queue(songs, Why::Song) };
    let item = Item { browse_id: Some(id.clone()), ..item.clone() };
    super::save_cover(http, &item, &id);
    let before = {
        let mut lists = lists();
        let before = lists.iter().position(|list| list.id() == id).map(|at| lists.remove(at).songs);
        lists.push(List { item, songs: video_ids(&songs), skipped: Vec::new(), at: now(), checked: now() });
        save(&lists);
        before.unwrap_or_default()
    };
    clear_unneeded(&before);
    waiting::queue(songs, Why::List)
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
        if let Some(cover) = cover_file(self.list.id()).filter(|_| !is_kept(self.list.id())) {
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
    let own = if list.id() == smart::ID { list.songs.iter().find(|id| super::is_downloaded(id)).map(String::as_str) } else { Some(list.id()) };
    own.and_then(cover_file).filter(|path| path.is_file()).map_or_else(|| list.item.thumb.clone(), |path| format!("file:{}", path.display()))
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
    crate::upcoming::browse(client, id, params).or_else(|error| page(id).filter(|page| !page.shelves[0].items.is_empty()).ok_or(error))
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
        // One that can't be read, as when signed out, stays as it is.
        if let Ok(songs) = songs_now(client, &item) {
            changed(item.browse_id.as_deref().unwrap_or_default(), songs);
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
        let mut lists = lists();
        if let Some(list) = lists.iter_mut().find(|list| list.id() == id) {
            list.checked = now();
            save(&lists);
        }
        return;
    }
    let (new, lost) = {
        let mut lists = lists();
        let Some(list) = lists.iter_mut().find(|list| list.id() == id) else { return };
        let (new, lost) = take(list, &video_ids(&songs));
        list.checked = now();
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
    let asked = waiting::waiting_for(|why| why != Why::Upkeep);
    let all = waiting::queued().into_iter().collect();
    skip(&asked);
    waiting::cancel(&all);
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
        List { item, songs: strings(songs), skipped: strings(skipped), at: 5, checked: 6 }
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
        let lists = [list(&["a", "b"], &["b"])];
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
    fn a_card_with_only_its_playlist_is_known_by_its_page() {
        let card = Item { playlist_id: Some("PL1".into()), ..Item::default() };
        assert_eq!(id_of(&card).as_deref(), Some("VLPL1"));
        assert_eq!(id_of(&Item::default()), None);
    }
}
