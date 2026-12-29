//! Quick access: songs, albums, artists and playlists pinned to the side
//! menu, and the top of the phone's Home.
//!
//! They are kept as plain items in a JSON file in the data folder, oldest
//! first, so the list reads in the order it was built up. Nothing in it is
//! secret, unlike the sign in and the listening history.
//!
//! A pin can sit in a folder, named by the user. The folder's name is kept
//! on each of its pins (a "folder" field beside the item's own), so it
//! syncs with the pin and a folder is simply every pin with that name. A
//! folder stands in the list where its first pin is.

use std::collections::HashSet;
use crate::innertube::model::{Header, Item, Kind, PageKind};
use crate::store::Reading;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

const FILE: &str = "quick-access.json";
/// What the file was called while Quick access was "favorites". Read once,
/// when the new file is not there yet, so nothing pinned is lost.
const OLD_FILE: &str = "favorites.json";
/// The field on a pin's JSON naming its folder.
const FOLDER: &str = "folder";

#[derive(Default)]
pub struct QuickAccess {
    items: Vec<Item>,
    /// The folder each pin is in, by its key. Pins in none are not here.
    folders: HashMap<String, String>,
}

/// A line of Quick access as shown: a pin on its own, by its place in
/// `items`, or a folder, by name, where its first pin is.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Pin(usize),
    Folder(String),
}

fn path() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join(FILE))
}

/// What names a pin: a song's video, or the page an album, artist or
/// playlist opens. The two never clash: a page id is never a video id.
pub fn key(item: &Item) -> Option<&str> {
    match item.video_id.as_deref() {
        Some(video) => Some(video),
        None => item.browse_id.as_deref(),
    }
}

/// Whether something can be pinned: a song, which plays from its tile, or
/// an album, artist or playlist with a page to open. Not mixes with no page.
pub fn can_pin(item: &Item) -> bool {
    key(item).is_some()
        && (item.video_id.is_some() || matches!(item.kind, Kind::Album | Kind::Artist | Kind::Playlist))
}

/// The pin an open page stands for, made from its hero and the id it was
/// opened with. None for pages that are not an album, artist or playlist.
pub fn from_page(header: &Header, id: &str, params: Option<&str>) -> Option<Item> {
    let kind = match header.kind {
        PageKind::Artist => Kind::Artist,
        PageKind::Album | PageKind::Single => Kind::Album,
        PageKind::Playlist => Kind::Playlist,
        _ => return None,
    };
    let item = Item {
        kind,
        title: header.title.clone(),
        subtitle: header.byline.clone(),
        thumb: header.thumb.clone(),
        browse_id: Some(id.to_string()),
        params: params.map(str::to_string),
        ..Item::default()
    };
    can_pin(&item).then_some(item)
}

/// The " • " part of a line that counts songs: "25 songs", "1 song",
/// "12 tracks", "40 episodes".
fn count_part(line: &str) -> Option<&str> {
    crate::item_line::pieces(line).find(|part| {
        let mut words = part.split_whitespace();
        let number = words.next().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == ','));
        let unit = words.next().is_some_and(|u| matches!(u, "song" | "songs" | "track" | "tracks" | "episode" | "episodes"));
        number && unit && words.next().is_none()
    })
}

/// `item` (a card or tile kept from earlier) with the name, cover and song
/// count its page shows now. None when nothing differs.
pub fn freshen(item: &Item, header: &Header) -> Option<Item> {
    let mut fresh = item.clone();
    if !header.title.is_empty() {
        fresh.title = header.title.clone();
    }
    if !header.thumb.is_empty() && !header.banner {
        fresh.thumb = header.thumb.clone();
    }
    if let (Some(old), Some(new)) = (count_part(&item.subtitle), count_part(&header.meta)) {
        if old != new {
            fresh.subtitle = item.subtitle.replacen(old, new, 1);
        }
    }
    // An artist's page lists their albums by the year alone.
    if matches!(header.kind, PageKind::Album | PageKind::Single)
        && !header.label.is_empty()
        && !header.byline.is_empty()
        && !item.subtitle.contains(&header.byline)
    {
        fresh.subtitle = format!("{} • {}", header.label, header.byline);
    }
    (fresh.title != item.title || fresh.thumb != item.thumb || fresh.subtitle != item.subtitle).then_some(fresh)
}

/// A page was opened: the pins and YouTube Music's picks that open it take
/// its name, cover and song count as they are now. True when either
/// changed, so Quick access is shown again.
pub fn note_page(header: &Header, id: &str) -> bool {
    let mut changed = false;
    let mut pins = QuickAccess::load();
    if let Some(fresh) = pins.items.iter().find(|i| opens(i, id)).and_then(|i| freshen(i, header)) {
        pins.put(fresh);
        QuickAccess::save(pins.serialize());
        changed = true;
    }
    let mut picks = suggested();
    let mut picks_changed = false;
    for pick in picks.iter_mut().filter(|i| opens(i, id)) {
        if let Some(fresh) = freshen(pick, header) {
            *pick = fresh;
            picks_changed = true;
        }
    }
    if picks_changed && save_picks(&picks) {
        changed = true;
    }
    changed
}

/// Whether two ids name the same page: a playlist's page is its id with
/// "VL" in front.
pub fn same_page(a: &str, b: &str) -> bool {
    a == b || a.strip_prefix("VL") == Some(b) || b.strip_prefix("VL") == Some(a)
}

/// Whether `item` opens the page `id` (a browse id or a playlist id).
fn opens(item: &Item, id: &str) -> bool {
    item.video_id.is_none()
        && (item.browse_id.as_deref().is_some_and(|b| same_page(b, id))
            || item.playlist_id.as_deref().is_some_and(|p| same_page(p, id)))
}

/// Forgets a page that is gone, as a playlist deleted: its pin and its
/// place among YouTube Music's picks. True when either changed.
pub fn forget(id: &str) -> bool {
    let mut changed = false;
    let mut pins = QuickAccess::load();
    let before = pins.items.len();
    pins.items.retain(|i| !opens(i, id));
    if pins.items.len() != before {
        QuickAccess::save(pins.serialize());
        changed = true;
    }
    let mut picks = suggested();
    let before = picks.len();
    picks.retain(|i| !opens(i, id));
    if picks.len() != before && save_picks(&picks) {
        changed = true;
    }
    changed
}

/// Writes YouTube Music's picks as changed here (not as home brought them)
/// and marks them changed, so Quick access is read again.
fn save_picks(picks: &[Item]) -> bool {
    let Some(dir) = crate::store::data_dir() else { return false };
    let path = dir.join(SUGGESTED_FILE);
    let temp = path.with_extension("tmp");
    let text = Value::Array(picks.iter().map(Item::to_json).collect()).to_string();
    let saved = std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, &path).is_ok();
    if saved {
        SUGGESTED_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    saved
}

/// Opens each pinned page again and takes its cover and title as they are
/// now. A pin keeps the cover link it was made with, and some links expire:
/// a playlist's own cover is a signed link that stops working after a few
/// days, leaving the tile blank. Blocks on the network, a page per pin, so
/// run it on a worker, once a start. Saves only when something changed,
/// into the list as it is by then, so a pin made or removed meanwhile
/// stays as it was. Returns whether anything changed.
pub fn refresh(client: &crate::innertube::Client) -> bool {
    let mut fresh: Vec<Item> = Vec::new();
    for pin in QuickAccess::load().items() {
        // A song's cover is YouTube's own, which lasts; it has no page.
        if pin.video_id.is_some() {
            continue;
        }
        let Some(id) = key(pin) else { continue };
        let Ok(page) = client.browse(id, pin.params.as_deref()) else { continue };
        let Some(header) = page.header else { continue };
        if let Some(item) = freshen(pin, &header) {
            fresh.push(item);
        }
    }
    if fresh.is_empty() {
        return false;
    }
    let mut list = QuickAccess::load();
    for item in fresh {
        if list.contains(&item) {
            list.put(item);
        }
    }
    QuickAccess::save(list.serialize());
    true
}

/// Where YouTube Music's own picks for Quick access are kept between starts.
const SUGGESTED_FILE: &str = "speed-dial.json";

/// Whether the picks changed since `take_suggested_change` was last asked.
static SUGGESTED_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// YouTube Music's own picks for its app's Speed dial: what its home's
/// "Listen again" holds (the web gets no Speed dial of its own, but the
/// same mix of playlists, mixes, albums, artists and songs, in its order).
/// As they were when home was last read, so they are there at once.
pub fn suggested() -> Vec<Item> {
    crate::store::data_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join(SUGGESTED_FILE)).ok())
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Keeps home's "Listen again" as the picks. Only marks a change when
/// what they open, their order or what they show changed, so Quick access
/// isn't read again (and reshuffled) for nothing.
pub fn set_suggested(items: &[Item]) {
    let items: Vec<Item> = items.iter().filter(|i| can_pin(i)).cloned().collect();
    if items.is_empty() {
        return;
    }
    let shown = |list: &[Item]| {
        list.iter()
            .map(|i| (key(i).map(str::to_string), i.title.clone(), i.subtitle.clone(), i.thumb.clone()))
            .collect::<Vec<_>>()
    };
    let changed = shown(&suggested()) != shown(&items);
    let Some(dir) = crate::store::data_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(SUGGESTED_FILE);
    let temp = path.with_extension("tmp");
    let text = Value::Array(items.iter().map(Item::to_json).collect()).to_string();
    if std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, &path).is_ok() && changed {
        SUGGESTED_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The picks were another account's.
pub(crate) fn forget_suggested() {
    let gone = crate::store::data_dir().is_some_and(|dir| std::fs::remove_file(dir.join(SUGGESTED_FILE)).is_ok());
    if gone {
        SUGGESTED_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What names a shortcut or a card: an artist and a playlist have an id with
/// and without a prefix.
pub fn name_of(item: &Item) -> Option<String> {
    let key = crate::history::key_of(item)?;
    if item.video_id.is_some() {
        return Some(key);
    }
    Some(["VL", "MPLA"].iter().find_map(|with| key.strip_prefix(with)).unwrap_or(&key).to_string())
}

/// At most this many of the picks are artists, so one kind can't take over.
const MOST_ARTISTS: usize = 3;
/// And mixes made for the listener.
const MOST_MIXES: usize = 1;

/// The shortcuts at Home's top, `count` of them: the pages played most
/// lately, pinned or not. Where there are few of those, `pins`, which were
/// likely pinned for being played a lot, then YouTube Music's picks
/// (`suggested`). Songs only fill what is left. Tonearm Mixes have a row of
/// their own right under them.
pub fn picks(pins: &QuickAccess, taste: &crate::history::History, suggested: &[Item], count: usize) -> Vec<Item> {
    let mut skip = HashSet::new();
    let (songs, pages): (Vec<&Item>, Vec<&Item>) = suggested.iter().partition(|item| item.video_id.is_some());
    let pages = taste.lately().into_iter().chain(pins.items().iter().chain(pages).cloned());
    let played = taste.recent(true, count).into_iter().map(|song| crate::item_line::kept(&song));
    let songs = played.chain(songs.into_iter().cloned());
    let (mut artists, mut mixes) = (0, 0);
    let mut out: Vec<Item> = Vec::new();
    for item in pages.chain(songs) {
        if out.len() >= count {
            break;
        }
        let (artist, mix) = (item.kind == Kind::Artist, crate::home::is_mix(&item));
        let full = (artist && artists >= MOST_ARTISTS) || (mix && mixes >= MOST_MIXES);
        let own_row = item.browse_id.as_deref().is_some_and(crate::dj::is_dj);
        if full || own_row || !can_pin(&item) || !name_of(&item).is_some_and(|name| skip.insert(name)) {
            continue;
        }
        artists += usize::from(artist);
        mixes += usize::from(mix);
        out.push(item);
    }
    out
}

/// True once after the picks changed, so Quick access is read again.
pub fn take_suggested_change() -> bool {
    SUGGESTED_CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

fn parse(text: &str) -> Vec<Item> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(Item::from_json)
        .filter(can_pin)
        .collect()
}

/// The folder named on a pin's JSON, if any.
fn folder_in(json: &Value) -> Option<String> {
    json.get(FOLDER).and_then(Value::as_str).map(str::trim).filter(|f| !f.is_empty()).map(str::to_string)
}

impl QuickAccess {
    /// The pins written as `serialize` writes them, folders and all.
    pub fn parse(text: &str) -> Self {
        let mut list = QuickAccess::default();
        let values = serde_json::from_str::<Value>(text).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        for json in &values {
            list.put_json(json);
        }
        list
    }

    pub fn load() -> Self {
        let Some(path) = path() else {
            return QuickAccess::default();
        };
        if let Ok(text) = std::fs::read_to_string(&path) {
            return QuickAccess::parse(&text);
        }
        // Pins saved under the old name move to the new one.
        let old = path.with_file_name(OLD_FILE);
        match std::fs::read_to_string(&old) {
            Ok(text) => {
                let list = QuickAccess::parse(&text);
                QuickAccess::save(list.serialize());
                let _ = std::fs::remove_file(old);
                list
            }
            Err(_) => QuickAccess::default(),
        }
    }

    /// How the pins' file reads. Unpinning everything leaves an empty list in
    /// it, so a missing file is lost, not empty.
    pub(crate) fn reading() -> Reading {
        let Some(path) = path() else { return Reading::Later };
        match std::fs::read(&path) {
            Ok(text) if serde_json::from_slice::<Value>(&text).is_ok_and(|v| v.is_array()) => Reading::Fine,
            Ok(_) => Reading::Lost,
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Reading::Later,
            // `load` moves these to the new name.
            Err(_) if path.with_file_name(OLD_FILE).exists() => Reading::Fine,
            Err(_) => Reading::Lost,
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn contains(&self, item: &Item) -> bool {
        key(item).is_some_and(|k| self.items.iter().any(|i| key(i) == Some(k)))
    }

    /// Pins the item, or unpins it when it is pinned already. Returns true
    /// when it was pinned.
    pub fn toggle(&mut self, item: &Item) -> bool {
        let Some(k) = key(item) else { return false };
        if let Some(at) = self.items.iter().position(|i| key(i) == Some(k)) {
            self.items.remove(at);
            self.folders.remove(k);
            false
        } else {
            self.items.push(crate::item_line::kept(item));
            true
        }
    }

    /// Adds the pin, or replaces the one for the same page.
    pub fn put(&mut self, item: Item) {
        match key(&item).and_then(|k| self.items.iter().position(|i| key(i) == Some(k))) {
            Some(at) => self.items[at] = item,
            None => self.items.push(item),
        }
    }

    /// Adds or replaces a pin synced from another device, leaving its
    /// folder as it is here: folders and order sync on their own
    /// (`layout`), as versions before folders send pins without them.
    pub fn put_synced(&mut self, json: &Value) {
        let item = Item::from_json(json);
        if can_pin(&item) {
            self.put(item);
        }
    }

    /// The order of the pins and the folder of each, by key: what syncs
    /// between devices besides the pins themselves.
    pub fn layout(&self) -> Value {
        let order: Vec<&str> = self.items.iter().filter_map(key).collect();
        let folders: serde_json::Map<String, Value> = self
            .items
            .iter()
            .filter_map(key)
            .filter_map(|k| Some((k.to_string(), Value::String(self.folders.get(k)?.clone()))))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_iter()
            .collect();
        serde_json::json!({ "order": order, "folders": folders })
    }

    /// Puts the pins in a synced `layout`'s order and folders. Pins it
    /// doesn't name (pinned since, by an older version, or before joining
    /// the account) stay after the ones it does, in the order and folders
    /// they were in.
    pub fn apply_layout(&mut self, layout: &Value) {
        let order: Vec<&str> = layout["order"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let place = |item: &Item| key(item).and_then(|k| order.iter().position(|o| *o == k)).unwrap_or(usize::MAX);
        self.items.sort_by_key(|i| place(i));
        if let Some(folders) = layout["folders"].as_object() {
            self.folders.retain(|k, _| !order.contains(&k.as_str()));
            self.folders.extend(
                folders
                    .iter()
                    .filter_map(|(k, f)| Some((k.clone(), f.as_str()?.trim().to_string())))
                    .filter(|(_, f)| !f.is_empty()),
            );
        }
    }

    /// Adds or replaces a pin as `pin_json` wrote it, taking its folder
    /// (or its lack of one) too: a pin synced from another device.
    pub fn put_json(&mut self, json: &Value) {
        let item = Item::from_json(json);
        if !can_pin(&item) {
            return;
        }
        let Some(k) = key(&item).map(str::to_string) else { return };
        match folder_in(json) {
            Some(folder) => self.folders.insert(k, folder),
            None => self.folders.remove(&k),
        };
        self.put(item);
    }

    /// Removes the pin for a page.
    pub fn remove(&mut self, id: &str) {
        self.items.retain(|i| key(i) != Some(id));
        self.folders.remove(id);
    }

    /// A pin as JSON, with its folder: what `serialize` and the sync write.
    pub fn pin_json(&self, item: &Item) -> Value {
        let mut json = item.to_json();
        if let (Some(folder), Value::Object(map)) = (self.folder_of(item), &mut json) {
            map.insert(FOLDER.into(), Value::String(folder.to_string()));
        }
        json
    }

    /// The list as text for `save`.
    pub fn serialize(&self) -> String {
        Value::Array(self.items.iter().map(|i| self.pin_json(i)).collect()).to_string()
    }

    /// The folder a pin is in, if it is pinned and in one.
    pub fn folder_of(&self, item: &Item) -> Option<&str> {
        let k = key(item)?;
        if !self.items.iter().any(|i| key(i) == Some(k)) {
            return None;
        }
        self.folders.get(k).map(String::as_str)
    }

    /// Pins the item if it isn't, and puts it in `folder`, or in none.
    pub fn place(&mut self, item: &Item, folder: Option<&str>) {
        let Some(k) = key(item).map(str::to_string) else { return };
        if !self.contains(item) {
            self.items.push(crate::item_line::kept(item));
        }
        match folder.map(str::trim).filter(|f| !f.is_empty()) {
            Some(folder) => {
                // After the folder's last pin, so the folder stays where it
                // stands rather than jumping to where this pin was.
                let last = self.in_folder(folder).into_iter().filter(|&i| key(&self.items[i]) != Some(k.as_str())).last();
                if let (Some(last), Some(at)) = (last, self.items.iter().position(|i| key(i) == Some(k.as_str()))) {
                    let pin = self.items.remove(at);
                    self.items.insert(if at < last { last } else { last + 1 }, pin);
                }
                self.folders.insert(k, folder.to_string())
            }
            None => self.folders.remove(&k),
        };
    }

    /// The folders, in the order they stand in the list.
    pub fn folder_names(&self) -> Vec<String> {
        self.rows()
            .into_iter()
            .filter_map(|r| match r {
                Row::Folder(name) => Some(name),
                Row::Pin(_) => None,
            })
            .collect()
    }

    /// The places of the pins in a folder, in list order.
    pub fn in_folder(&self, folder: &str) -> Vec<usize> {
        (0..self.items.len())
            .filter(|&i| key(&self.items[i]).and_then(|k| self.folders.get(k)).is_some_and(|f| f == folder))
            .collect()
    }

    /// Quick access as shown: pins in no folder, and each folder once,
    /// where its first pin is.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            match key(item).and_then(|k| self.folders.get(k)) {
                Some(folder) => {
                    if !rows.iter().any(|r| matches!(r, Row::Folder(f) if f == folder)) {
                        rows.push(Row::Folder(folder.clone()));
                    }
                }
                None => rows.push(Row::Pin(i)),
            }
        }
        rows
    }

    /// Renames a folder. A name already in use joins the two.
    pub fn rename_folder(&mut self, from: &str, to: &str) {
        let to = to.trim();
        if to.is_empty() {
            return;
        }
        for folder in self.folders.values_mut().filter(|f| *f == from) {
            *folder = to.to_string();
        }
    }

    /// Moves a pin, by its key, to stand before the pin keyed `before` (at
    /// the end when None or not found), in `folder` or in none.
    pub fn move_pin(&mut self, pin: &str, before: Option<&str>, folder: Option<&str>) {
        let Some(at) = self.items.iter().position(|i| key(i) == Some(pin)) else { return };
        let item = self.items.remove(at);
        let to = before
            .and_then(|b| self.items.iter().position(|i| key(i) == Some(b)))
            .unwrap_or(self.items.len());
        self.items.insert(to, item);
        match folder {
            Some(f) => self.folders.insert(pin.to_string(), f.to_string()),
            None => self.folders.remove(pin),
        };
    }

    /// Moves a folder, all its pins together, to stand before the pin
    /// keyed `before` (at the end when None, not found or in the folder).
    pub fn move_folder(&mut self, name: &str, before: Option<&str>) {
        let inside = |q: &QuickAccess, i: &Item| key(i).and_then(|k| q.folders.get(k)).is_some_and(|f| f == name);
        let moving: Vec<Item> = self.items.iter().filter(|i| inside(self, i)).cloned().collect();
        if moving.is_empty() {
            return;
        }
        let kept: Vec<Item> = self.items.iter().filter(|i| !inside(self, i)).cloned().collect();
        let to = before.and_then(|b| kept.iter().position(|i| key(i) == Some(b))).unwrap_or(kept.len());
        let mut items = kept;
        items.splice(to..to, moving);
        self.items = items;
    }

    /// Takes a folder away; its pins stay, in no folder.
    pub fn remove_folder(&mut self, name: &str) {
        self.folders.retain(|_, f| f != name);
    }

    /// Writes the file by way of a temporary one, so a crash mid-write
    /// leaves the old list rather than half of a new one.
    pub fn save(text: String) {
        let Some(path) = path() else { return };
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let temp = path.with_extension("tmp");
        if std::fs::write(&temp, text).is_ok() {
            let _ = std::fs::rename(&temp, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_are_pages_used_lately_and_songs_only_fill_up() {
        let song = |id: &str| Item { title: id.into(), video_id: Some(id.into()), ..Item::default() };
        let page = |kind: Kind, id: &str| Item { kind, title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let names = |list: Vec<Item>| list.into_iter().map(|i| i.title).collect::<Vec<_>>();
        let mut taste = crate::history::History::default();
        // The most used first.
        let used = [
            page(Kind::Artist, "UC1"), page(Kind::Artist, "UC2"), page(Kind::Artist, "UC3"), page(Kind::Artist, "UC4"),
            page(Kind::Playlist, "Replay Mix"), page(Kind::Playlist, "My Mix 1"), page(Kind::Playlist, "tonearm:dj:01"),
        ];
        for (n, item) in used.iter().enumerate() {
            taste.record(item, 0.5);
            (0..9 - n).for_each(|_| taste.played_from(&item.title));
        }
        taste.record(&song("played"), 1.0);
        let suggested = [song("suggested"), page(Kind::Artist, "MPLAUC1"), page(Kind::Album, "MPREb1")];
        let mut pins = QuickAccess::default();
        pins.put(page(Kind::Playlist, "VLpinned"));
        // Three artists, one mix, no Tonearm mix, nothing twice, and a pin
        // that isn't played only where there is room.
        assert_eq!(names(picks(&pins, &taste, &suggested, 8)), ["UC1", "UC2", "UC3", "Replay Mix", "VLpinned", "MPREb1", "played", "suggested"]);
        assert_eq!(names(picks(&pins, &taste, &suggested, 4)), ["UC1", "UC2", "UC3", "Replay Mix"]);
        // Played, it earns its place like any other.
        let mut played = crate::history::History::default();
        [&used[0], &page(Kind::Playlist, "VLpinned")].iter().for_each(|item| played.record(item, 0.5));
        (0..5).for_each(|_| played.played_from("VLpinned"));
        assert_eq!(names(picks(&pins, &played, &suggested, 2)), ["VLpinned", "UC1"]);
        // A new account has only YouTube Music's picks.
        assert_eq!(names(picks(&pins, &Default::default(), &suggested, 8)), ["VLpinned", "MPLAUC1", "MPREb1", "suggested"]);
    }

    #[test]
    fn a_kept_card_takes_the_pages_name_and_song_count() {
        let card = Item {
            kind: Kind::Playlist,
            title: "Old name".into(),
            subtitle: "Playlist • Eli • 25 songs".into(),
            thumb: "old.jpg".into(),
            browse_id: Some("VLPLabc".into()),
            ..Item::default()
        };
        let header = Header {
            title: "New name".into(),
            meta: "2026 • 1,204 songs • 3 hours".into(),
            thumb: "new.jpg".into(),
            ..Header::default()
        };
        let fresh = freshen(&card, &header).unwrap();
        assert_eq!(fresh.title, "New name");
        assert_eq!(fresh.subtitle, "Playlist • Eli • 1,204 songs");
        assert_eq!(fresh.thumb, "new.jpg");
        // Nothing new: nothing to do.
        assert!(freshen(&fresh, &header).is_none());
        // A deleted playlist is found by its playlist id or its page's.
        assert!(opens(&card, "PLabc") && opens(&card, "VLPLabc") && !opens(&card, "PLabcd"));
    }

    fn album(id: &str, title: &str) -> Item {
        Item {
            kind: Kind::Album,
            title: title.into(),
            browse_id: Some(id.into()),
            ..Item::default()
        }
    }

    #[test]
    fn pins_and_folders_move_where_they_are_dropped() {
        let mut pins = QuickAccess::default();
        for id in ["a", "b", "c", "d", "e"] {
            pins.place(&album(id, id), None);
        }
        // Folder pins apart, as a list synced from older versions can be.
        pins.folders.insert("b".into(), "F".into());
        pins.folders.insert("d".into(), "F".into());
        let order = |q: &QuickAccess| q.items().iter().map(|i| i.title.clone()).collect::<Vec<_>>().join("");
        // A pin moved before another, out of its folder.
        pins.move_pin("d", Some("a"), None);
        assert_eq!(order(&pins), "dabce");
        assert_eq!(pins.in_folder("F"), vec![2]);
        // Into the folder, at the end of the list.
        pins.move_pin("e", None, Some("F"));
        assert_eq!(order(&pins), "dabce");
        assert_eq!(pins.in_folder("F"), vec![2, 4]);
        // The folder, both its pins together, to the top.
        pins.move_folder("F", Some("d"));
        assert_eq!(order(&pins), "bedac");
        assert_eq!(pins.rows()[0], Row::Folder("F".into()));
    }

    #[test]
    fn order_and_folders_sync_and_outlast_pins_from_older_versions() {
        let mut here = QuickAccess::default();
        for id in ["a", "b", "c"] {
            here.place(&album(id, id), None);
        }
        here.place(&album("c", "c"), Some("F"));
        here.move_pin("c", Some("a"), Some("F"));
        let order = |q: &QuickAccess| q.items().iter().map(|i| i.title.clone()).collect::<Vec<_>>().join("");
        assert_eq!(order(&here), "cab");

        let mut there = QuickAccess::default();
        for id in ["a", "b", "c", "d"] {
            there.place(&album(id, id), None);
        }
        there.apply_layout(&serde_json::from_str(&here.layout().to_string()).unwrap());
        // Its own pin, not in the layout, stays after the rest.
        assert_eq!(order(&there), "cabd");
        assert_eq!(there.folder_of(&album("c", "c")), Some("F"));
        // An older version sends the pin back without its folder.
        there.put_synced(&album("c", "c renamed").to_json());
        assert_eq!(there.folder_of(&album("c", "c")), Some("F"));
        assert_eq!(there.layout(), {
            let mut q = QuickAccess::parse(&there.serialize());
            q.apply_layout(&there.layout());
            q.layout()
        });
    }

    #[test]
    fn a_pin_put_in_a_folder_leaves_the_folder_where_it_stands() {
        let mut pins = QuickAccess::default();
        for id in ["a", "b", "c", "d"] {
            pins.place(&album(id, id), None);
        }
        pins.place(&album("c", "c"), Some("F"));
        pins.place(&album("d", "d"), Some("F"));
        // From above the folder: joins its end, the folder keeps its place.
        pins.place(&album("a", "a"), Some("F"));
        let order = |q: &QuickAccess| q.items().iter().map(|i| i.title.clone()).collect::<Vec<_>>().join("");
        assert_eq!(order(&pins), "bcda");
        assert_eq!(pins.rows()[1], Row::Folder("F".into()));
    }

    #[test]
    fn toggling_pins_then_unpins_and_keeps_order() {
        let mut pinned = QuickAccess::default();
        assert!(pinned.toggle(&album("a", "One")));
        assert!(pinned.toggle(&album("b", "Two")));
        assert!(pinned.contains(&album("a", "Renamed")));
        assert!(!pinned.toggle(&album("a", "One")));
        assert!(!pinned.contains(&album("a", "One")));
        assert_eq!(pinned.items().len(), 1);
        assert_eq!(pinned.items()[0].title, "Two");
    }

    #[test]
    fn songs_pin_but_pageless_items_do_not() {
        let song = Item {
            kind: Kind::Song,
            title: "Guide Light".into(),
            video_id: Some("v".into()),
            browse_id: Some("b".into()),
            ..Item::default()
        };
        assert!(can_pin(&song));
        assert!(!can_pin(&Item { kind: Kind::Album, ..Item::default() }));
        assert!(can_pin(&album("a", "One")));

        // A song is named by its video, so it pins and unpins on its own,
        // apart from its album, and survives being saved.
        let mut pinned = QuickAccess::default();
        assert!(pinned.toggle(&album("b", "Album")));
        assert!(pinned.toggle(&song));
        assert_eq!(pinned.items().len(), 2);
        let back = parse(&pinned.serialize());
        assert_eq!(back[1].video_id.as_deref(), Some("v"));
        assert!(!pinned.toggle(&song));
        assert_eq!(pinned.items().len(), 1);
    }

    #[test]
    fn folders_stand_where_their_first_pin_is_and_survive_saving() {
        let mut pins = QuickAccess::default();
        pins.place(&album("a", "One"), None);
        pins.place(&album("b", "Two"), Some("Events"));
        pins.place(&album("c", "Three"), None);
        pins.place(&album("d", "Four"), Some("Events"));
        assert_eq!(pins.rows(), vec![Row::Pin(0), Row::Folder("Events".into()), Row::Pin(3)]);
        assert_eq!(pins.in_folder("Events"), vec![1, 2]);

        let mut back = QuickAccess::parse(&pins.serialize());
        assert_eq!(back.folder_of(&album("d", "Four")), Some("Events"));
        back.rename_folder("Events", "Awards");
        assert_eq!(back.folder_names(), vec!["Awards".to_string()]);

        // Unpinned and pinned again, it comes back in no folder.
        back.toggle(&album("b", "Two"));
        back.toggle(&album("b", "Two"));
        assert_eq!(back.folder_of(&album("b", "Two")), None);

        // Taking the folder away keeps its pins.
        back.remove_folder("Awards");
        assert_eq!(back.items().len(), 4);
        assert!(back.folder_names().is_empty());

        // A pin synced without a folder leaves the one it was in.
        pins.put_json(&album("d", "Four").to_json());
        assert_eq!(pins.in_folder("Events"), vec![1]);
    }

    #[test]
    fn survives_a_round_trip() {
        let mut pinned = QuickAccess::default();
        let liked = Item {
            kind: Kind::Playlist,
            title: "Liked Songs".into(),
            browse_id: Some("spotify:liked".into()),
            ..Item::default()
        };
        pinned.toggle(&liked);
        pinned.toggle(&album("a", "One"));
        let back = parse(&pinned.serialize());
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].browse_id.as_deref(), Some("spotify:liked"));
        assert_eq!(back[1].kind, Kind::Album);
    }

    #[test]
    fn a_layout_leaves_the_folders_of_pins_it_does_not_name() {
        let pin = |id: &str| Item { title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let mut here = QuickAccess::default();
        here.place(&pin("VLmine"), Some("Gym"));
        here.place(&pin("VLboth"), Some("Old"));
        here.apply_layout(&serde_json::json!({ "order": ["VLboth"], "folders": {} }));
        assert_eq!(here.folder_of(&pin("VLmine")), Some("Gym"));
        assert_eq!(here.folder_of(&pin("VLboth")), None);
    }
}
