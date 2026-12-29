//! What you listen to and open, kept on this computer to tailor search.
//!
//! Every song, artist, album and playlist carries an affinity score. Each
//! listen or visit adds to it and the score halves every few weeks, so
//! what you play now counts for more than what you played last year.
//! Artists also get a score from the songs of theirs you play. What the
//! Tonearm account's other devices play and open counts too ([`elsewhere`]).
//!
//! The file is encrypted with your Windows account, like the sign in.

use crate::innertube::model::{Item, Kind, Page, Shelf};
use crate::search_results::Search;
use crate::store::Reading;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Days for a score to fall to half.
const HALF_LIFE_DAYS: f64 = 21.0;
/// And for how much a page is played lately, which moves on within days.
const LATELY_HALF_LIFE_DAYS: f64 = 3.0;
/// What opening a page adds to that, where a song played from it adds 1:
/// what is only looked at is seldom what is wanted next.
const OPENED: f64 = 0.25;
/// The most it comes to, so one long party doesn't stay ahead for a week.
const PLENTY: f64 = 20.0;
/// Below this a page isn't used lately at all: opened a week ago, or a song
/// of it played two weeks ago.
const FORGOTTEN: f64 = 0.05;
/// What a song played from a page adds to the page's score.
const PLAYED_FROM: f64 = 0.1;
/// Entries kept. The weakest go first.
const LIMIT: usize = 1500;
const FILE: &str = "history";

/// Kind labels and play counts YouTube Music mixes into subtitles.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A score as it stands at `now`, after decay since `at`.
fn decayed(score: f64, at: u64, now: u64) -> f64 {
    faded(score, at, now, HALF_LIFE_DAYS)
}

fn faded(score: f64, at: u64, now: u64, half_life: f64) -> f64 {
    let days = now.saturating_sub(at) as f64 / 86_400.0;
    score * 0.5f64.powf(days / half_life)
}

/// Adds `weight` from `when`, which may be before the score's own time.
fn bump(score: &mut f64, at: &mut u64, weight: f64, when: u64) {
    let latest = when.max(*at);
    *score = decayed(*score, *at, latest) + decayed(weight, when, latest);
    *at = latest;
}

/// An item as it was kept, with a cover that is still there. One kept as a
/// file goes when its download is removed, and a Tonearm mix's is drawn
/// anew each day and the old one dropped.
fn with_cover(mut item: Item) -> Item {
    if let Some(id) = item.browse_id.as_deref().filter(|id| crate::dj::is_dj(id)) {
        let (thumb, subtitle) = crate::dj::card(id);
        item.thumb = thumb;
        item.subtitle = subtitle.unwrap_or(item.subtitle);
    } else if let Some(file) = item.thumb.strip_prefix("file:") {
        if !std::path::Path::new(file).exists() {
            item.thumb = match &item.video_id {
                Some(id) => format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"),
                None => String::new(),
            };
        }
    }
    item
}

pub fn fold(s: &str) -> String {
    s.to_lowercase()
}

/// Who made an item. For an artist, its own name.
pub fn artist_of(item: &Item) -> String {
    crate::item_line::Parts::of(item).by
}

/// The id that names an item, whatever kind it is.
pub fn key_of(item: &Item) -> Option<String> {
    item.video_id
        .clone()
        .or_else(|| item.browse_id.clone())
        .or_else(|| item.playlist_id.clone())
        .filter(|key| !is_prompt(key))
}

/// Cards that only ask you to sign in or connect something, and YouTube
/// Music's own pages, as Charts: opening one is not something to jump back
/// in to.
fn is_prompt(key: &str) -> bool {
    matches!(key, "tonearm:ytm-sign-in" | crate::spotify::CONNECT) || key.starts_with("FEmusic_")
}

/// How much a page is played lately, and at which times of day, on one device.
#[derive(Clone, Debug, Default, PartialEq)]
struct Use {
    much: f64,
    /// The same by part of the day, fading in weeks: a habit.
    parts: [f64; 4],
    at: u64,
}

/// Morning, afternoon, evening or night, where the listener is.
fn part_of_day(when: u64) -> usize {
    use chrono::{Local, TimeZone, Timelike};
    match Local.timestamp_opt(when as i64, 0).earliest().map_or(12, |t| t.hour()) {
        5..12 => 0,
        12..17 => 1,
        17..22 => 2,
        _ => 3,
    }
}

impl Use {
    fn at(&self, now: u64) -> Use {
        Use { much: faded(self.much, self.at, now, LATELY_HALF_LIFE_DAYS), parts: self.parts.map(|p| decayed(p, self.at, now)), at: now }
    }

    fn add(&mut self, weight: f64, when: u64) {
        *self = self.at(when.max(self.at));
        self.much += faded(weight, when, self.at, LATELY_HALF_LIFE_DAYS) * (1.0 - self.much / PLENTY).max(0.0);
        self.parts[part_of_day(when)] += decayed(weight, when, self.at);
    }

    /// Up to twice as much at a time of day it is usually played. A few plays
    /// are no habit yet.
    fn worth(&self, now: u64) -> f64 {
        self.much * (1.0 + self.parts[part_of_day(now)] / (self.parts.iter().sum::<f64>() + 5.0))
    }

    fn to_json(&self) -> Value {
        let short = |n: f64| (n * 1000.0).round() / 1000.0;
        json!([short(self.much), self.at, self.parts.map(short)])
    }

    fn from_json(v: &Value) -> Option<Use> {
        let parts = std::array::from_fn(|i| v[2][i].as_f64().unwrap_or(0.0));
        Some(Use { much: v[0].as_f64()?, at: v[1].as_u64()?, parts })
    }

    fn once(at: u64) -> Use {
        let mut used = Use::default();
        used.add(OPENED, at);
        used
    }
}

struct Entry {
    item: Item,
    score: f64,
    at: u64,
    /// A page's, here and on the account's other devices, by device id.
    used: Use,
    elsewhere: HashMap<String, Use>,
    /// The name, cover and song count came from the page itself this run
    /// (`freshen`): a card recorded after keeps them, as it may be older.
    from_page: bool,
}

impl Entry {
    fn lately(&self, now: u64) -> f64 {
        let mut all = self.used.at(now);
        for theirs in self.elsewhere.values().map(|used| used.at(now)) {
            all.much += theirs.much;
            (0..all.parts.len()).for_each(|i| all.parts[i] += theirs.parts[i]);
        }
        all.worth(now)
    }
}

/// In the account's settings, `opened/<device id>` holds the pages a device
/// opened last, newest first, as JSON.
pub(crate) const SYNCED: &str = "opened/";
/// The other devices', and how far each is taken in.
const PAGES: &str = "opened-elsewhere";
/// How many pages a device tells of.
const TOLD: usize = 12;
/// The server takes 16 KB a setting.
const TOLD_BYTES: usize = 15_000;

/// What the account's other devices played and opened, not yet taken in.
pub struct Elsewhere {
    /// One of them cleared the history then.
    cleared: Option<u64>,
    plays: Vec<(Item, u64)>,
    pages: Vec<Opened>,
}

/// A page another device played or opened last at `at`.
struct Opened {
    item: Item,
    at: u64,
    device: String,
    used: Use,
}

/// Each comes once, so what this gives has to be kept (`History::take_in`,
/// then saved). None when there is nothing. Blocks.
pub fn elsewhere() -> Option<Elsewhere> {
    crate::account::current()?;
    let (cleared, plays) = crate::listening::news();
    let mut pages = Vec::new();
    told(|devices| {
        for (device, theirs) in devices {
            let taken = theirs["taken"].as_u64().unwrap_or(0);
            let new: Vec<Opened> = pages_from(device, &theirs["pages"]).into_iter().filter(|page| page.at > taken).collect();
            if let Some(last) = new.iter().map(|page| page.at).max() {
                theirs["taken"] = json!(last);
            }
            // Another Google account's playlists may be private to it.
            let shared = crate::youtube_account::shared_with(device);
            pages.extend(new.into_iter().filter(|page| shared || !page.item.browse_id.as_deref().is_some_and(|id| id.starts_with("VL"))));
        }
    });
    let any = cleared.is_some() || !plays.is_empty() || !pages.is_empty();
    any.then_some(Elsewhere { cleared, plays, pages })
}

/// Runs `work` on what the other devices told, by device id, saving what it
/// changes.
fn told<T>(work: impl FnOnce(&mut serde_json::Map<String, Value>) -> T) -> T {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let kept: Option<Value> = crate::store::load(PAGES).and_then(|text| serde_json::from_str(&text).ok());
    let mut devices = kept.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    let before = devices.clone();
    let out = work(&mut devices);
    if devices != before {
        crate::store::save_soon(PAGES, &Value::Object(devices).to_string());
    }
    out
}

fn pages_from(device: &str, list: &Value) -> Vec<Opened> {
    let page = |page: &Value| {
        let at = page[1].as_u64()?;
        // Earlier versions tell only when.
        let used = Use::from_json(&page[2]).unwrap_or_else(|| Use::once(at));
        Some(Opened { item: Item::from_json(&page[0]), at, device: device.to_string(), used })
    };
    list.as_array().into_iter().flatten().filter_map(page).collect()
}

/// The other devices', as the account's settings hold them.
pub(crate) fn synced() -> Vec<(String, String)> {
    told(|devices| devices.iter().map(|(id, theirs)| (format!("{SYNCED}{id}"), theirs["pages"].to_string())).collect())
}

/// How what [`synced`] and [`opened_here`] give reads.
pub(crate) fn reading() -> [Reading; 2] {
    [crate::store::reading(PAGES), crate::store::reading(FILE)]
}

/// Takes another device's from the account's settings.
pub(crate) fn take_synced(device: &str, value: Option<&str>) {
    if crate::account::current().is_some_and(|account| account.device_id == device) {
        return;
    }
    let pages = value.and_then(|v| serde_json::from_str::<Value>(v).ok());
    told(|devices| match pages {
        Some(pages) => {
            let taken = devices.get(device).map_or(Value::Null, |theirs| theirs["taken"].clone());
            devices.insert(device.to_string(), json!({ "pages": pages, "taken": taken }));
        }
        None => {
            devices.remove(device);
        }
    });
}

/// Drops those of devices no longer in the account.
pub(crate) fn keep_devices(ids: &[&str]) {
    told(|devices| devices.retain(|id, _| ids.contains(&id.as_str())));
}

/// This device left the Tonearm account.
pub(crate) fn forget_devices() {
    crate::store::clear(PAGES);
}

/// This device's own, for the account's settings.
pub(crate) fn opened_here() -> Option<(String, String)> {
    let device = crate::account::current()?.device_id;
    Some((format!("{SYNCED}{device}"), History::load().told()?))
}

#[derive(Default)]
pub struct History {
    entries: HashMap<String, Entry>,
    /// Folded artist name to (score, at).
    artists: HashMap<String, (f64, u64)>,
}

impl History {
    pub fn load() -> Self {
        let mut history = History::default();
        let Some(text) = crate::store::load(FILE) else {
            return history;
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            return history;
        };
        for e in v["entries"].as_array().into_iter().flatten() {
            let item = Item::from_json(e);
            if let Some(key) = key_of(&item) {
                let score = e["score"].as_f64().unwrap_or(0.0);
                let at = e["at"].as_u64().unwrap_or(0);
                // Kept from before it was counted: as if opened then.
                let used = Use::from_json(&e["used"]).unwrap_or_else(|| Use::once(at));
                let theirs = e["elsewhere"].as_object().into_iter().flatten();
                let elsewhere = theirs.filter_map(|(device, used)| Some((device.clone(), Use::from_json(used)?))).collect();
                history.entries.insert(key, Entry { item, score, at, used, elsewhere, from_page: false });
            }
        }
        if let Some(map) = v["artists"].as_object() {
            for (name, a) in map {
                let score = a[0].as_f64().unwrap_or(0.0);
                let at = a[1].as_u64().unwrap_or(0);
                history.artists.insert(name.clone(), (score, at));
            }
        }
        history
    }

    /// The history as text for `store::save`.
    pub fn serialize(&self) -> String {
        let entries: Vec<Value> = self
            .entries
            .values()
            .map(|e| {
                let mut v = e.item.to_json();
                v["score"] = json!(e.score);
                v["at"] = json!(e.at);
                if e.item.video_id.is_none() {
                    v["used"] = e.used.to_json();
                    v["elsewhere"] = e.elsewhere.iter().map(|(device, used)| (device.clone(), used.to_json())).collect();
                }
                v
            })
            .collect();
        let artists: serde_json::Map<String, Value> = self
            .artists
            .iter()
            .map(|(name, (score, at))| (name.clone(), json!([score, at])))
            .collect();
        json!({"entries": entries, "artists": artists}).to_string()
    }

    pub fn save(text: String) {
        let _ = crate::store::save(FILE, &text);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.artists.clear();
    }

    /// Deletes the saved file. Run it on the same thread as `save`, so a
    /// save still waiting cannot bring the history back.
    pub fn delete_file() {
        crate::store::clear(FILE);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds `weight` to an item and to its artist. A listen is worth 1, the
    /// start of a song a little, opening a page a little more.
    pub fn record(&mut self, item: &Item, weight: f64) {
        self.add(item, weight, now());
        self.opened(item, now());
        self.prune(now());
    }

    fn opened(&mut self, item: &Item, when: u64) {
        if let Some(page) = key_of(item).and_then(|key| self.entries.get_mut(&key)) {
            page.used.add(OPENED, when);
        }
    }

    /// A song was played from the page `key` (`PlayingFrom::key`), which
    /// counts for the page too. Not one from the radio after its end.
    pub fn played_from(&mut self, key: &str) {
        self.played_from_at(key, now());
    }

    fn played_from_at(&mut self, key: &str, when: u64) {
        if key.is_empty() {
            return;
        }
        // Most are kept under the key itself; an album or a playlist may
        // play under its playlist's id.
        let same = |id: &Option<String>| id.as_deref().is_some_and(|id| crate::quick_access::same_page(id, key));
        let kept = if self.entries.contains_key(key) {
            Some(key.to_string())
        } else {
            self.entries.iter().find(|(_, e)| same(&e.item.browse_id) || same(&e.item.playlist_id)).map(|(kept, _)| kept.clone())
        };
        if let Some(page) = kept.and_then(|kept| self.entries.get_mut(&kept)).filter(|e| e.item.video_id.is_none()) {
            page.used.add(1.0, when);
            bump(&mut page.score, &mut page.at, PLAYED_FROM, when);
        }
    }

    /// Takes in what the account's other devices played and opened.
    pub fn take_in(&mut self, news: Elsewhere) {
        if let Some(cleared) = news.cleared {
            self.entries.retain(|_, e| e.at > cleared);
            self.artists.retain(|_, (_, at)| *at > cleared);
        }
        for (item, at) in &news.plays {
            self.add(item, 1.0, *at);
        }
        for Opened { item, at, device, used } in news.pages {
            let Some(key) = key_of(&item) else { continue };
            // A page this device opened since, or took in before.
            if self.entries.get(&key).is_none_or(|e| e.at < at) {
                self.add(&item, 0.5, at);
            }
            // All of that device's, so in the place of what it told before.
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.elsewhere.insert(device, used);
            }
        }
        self.prune(now());
    }

    fn add(&mut self, item: &Item, weight: f64, now: u64) {
        let Some(key) = key_of(item) else { return };
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            item: item.clone(),
            score: 0.0,
            at: now,
            used: Use::default(),
            elsewhere: HashMap::new(),
            from_page: false,
        });
        let latest = now >= entry.at;
        bump(&mut entry.score, &mut entry.at, weight, now);
        let artist = fold(&artist_of(item));
        // Who made a playlist isn't an artist listened to.
        if !artist.is_empty() && item.kind != Kind::Playlist {
            let (score, at) = self.artists.entry(artist).or_insert((0.0, now));
            bump(score, at, weight, now);
        }
        if !latest {
            return;
        }
        // Keep the freshest details, but never lose art we had: what the
        // page itself showed beats a card's.
        let kept = std::mem::take(&mut entry.item);
        entry.item = item.clone();
        if entry.from_page {
            entry.item.title = kept.title;
            entry.item.subtitle = kept.subtitle;
            entry.item.thumb = kept.thumb;
        } else if entry.item.thumb.is_empty() {
            entry.item.thumb = kept.thumb;
        }
    }

    /// Forgets a page that is gone, as a playlist deleted. `id` may be the
    /// page's browse id or its playlist id. True when anything went.
    pub fn forget(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|key, e| {
            e.item.video_id.is_some()
                || !(crate::quick_access::same_page(key, id)
                    || e.item.playlist_id.as_deref().is_some_and(|p| crate::quick_access::same_page(p, id)))
        });
        self.entries.len() != before
    }

    /// The name of the page or card with this key, once visited.
    pub fn title(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(|entry| entry.item.title.as_str())
    }

    /// A page was opened: its entry takes the name, cover and song count
    /// the page shows now, without counting as another visit. True when
    /// anything changed, so the history is saved.
    pub fn freshen(&mut self, id: &str, header: &crate::innertube::model::Header) -> bool {
        let Some(entry) = self.entries.get_mut(id).filter(|e| e.item.video_id.is_none()) else {
            return false;
        };
        entry.from_page = true;
        match crate::quick_access::freshen(&entry.item, header) {
            Some(fresh) => {
                entry.item = fresh;
                true
            }
            None => false,
        }
    }

    fn prune(&mut self, now: u64) {
        if self.entries.len() > LIMIT {
            let mut scores: Vec<(String, f64)> = self
                .entries
                .iter()
                .map(|(k, e)| (k.clone(), decayed(e.score, e.at, now)))
                .collect();
            scores.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (key, _) in scores.into_iter().take(self.entries.len() - LIMIT) {
                self.entries.remove(&key);
            }
        }
        if self.artists.len() > LIMIT {
            let mut scores: Vec<(String, f64)> = self
                .artists
                .iter()
                .map(|(k, (s, at))| (k.clone(), decayed(*s, *at, now)))
                .collect();
            scores.sort_by(|a, b| a.1.total_cmp(&b.1));
            for (key, _) in scores.into_iter().take(self.artists.len() - LIMIT) {
                self.artists.remove(&key);
            }
        }
    }

    fn artist_score(&self, name: &str, now: u64) -> f64 {
        self.artists
            .get(&fold(name))
            .map(|(s, at)| decayed(*s, *at, now))
            .unwrap_or(0.0)
    }

    /// What was played or opened last, newest first. Songs when `songs`
    /// is true, otherwise albums, playlists and artists.
    pub fn recent(&self, songs: bool, limit: usize) -> Vec<Item> {
        let mut entries: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.item.video_id.is_some() == songs)
            .filter(|e| songs || e.item.browse_id.is_some())
            .collect();
        entries.sort_by(|a, b| b.at.cmp(&a.at));
        entries.into_iter().take(limit).map(|e| with_cover(e.item.clone())).collect()
    }

    /// The playlists, albums, artists and mixes played most these last days,
    /// more so at this time of day, most first: what is likely played next.
    /// Never of all time, which would hardly change.
    pub fn lately(&self) -> Vec<Item> {
        self.lately_at(now())
    }

    fn lately_at(&self, now: u64) -> Vec<Item> {
        let mut pages: Vec<(&Entry, f64)> = self
            .entries
            .values()
            .filter(|e| e.item.video_id.is_none() && e.item.browse_id.is_some())
            .map(|e| (e, e.lately(now)))
            .filter(|(_, worth)| *worth >= FORGOTTEN)
            .collect();
        pages.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.at.cmp(&a.0.at)));
        pages.into_iter().map(|(e, _)| with_cover(crate::item_line::kept(&e.item))).collect()
    }

    /// The pages opened last, as another device takes them. Not those only
    /// this one has, or that need a service linked. None without any.
    fn told(&self) -> Option<String> {
        let mut pages: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.item.video_id.is_none() && e.item.browse_id.as_deref().is_some_and(|id| !id.contains(':')))
            .collect();
        pages.sort_by(|a, b| b.at.cmp(&a.at));
        let mut pages: Vec<Value> = pages
            .into_iter()
            .take(TOLD)
            .map(|e| {
                let mut item = e.item.clone();
                if item.thumb.starts_with("file:") {
                    item.thumb.clear();
                }
                json!([crate::listening::slim(&item.to_json().to_string()), e.at, e.used.to_json()])
            })
            .collect();
        while Value::from(pages.clone()).to_string().len() > TOLD_BYTES {
            pages.pop();
        }
        (!pages.is_empty()).then(|| Value::from(pages).to_string())
    }

    /// Each playlist, album and artist page's id, and when it was last
    /// played or opened.
    pub fn pages_at(&self) -> Vec<(String, u64)> {
        self.entries
            .values()
            .filter(|e| e.item.video_id.is_none())
            .filter_map(|e| Some((e.item.browse_id.clone().or_else(|| e.item.playlist_id.clone())?, e.at)))
            .collect()
    }

    /// Songs played in the last `days`, newest first.
    pub fn songs_since(&self, days: u64) -> Vec<Item> {
        let from = now().saturating_sub(days * 86_400);
        let mut entries: Vec<&Entry> = self.entries.values().filter(|e| e.item.video_id.is_some() && e.at >= from).collect();
        entries.sort_by(|a, b| b.at.cmp(&a.at));
        entries.into_iter().map(|e| with_cover(e.item.clone())).collect()
    }

    /// Songs played and pages opened together, newest first, as YouTube
    /// Music's speed dial mixes them.
    pub fn recent_all(&self, limit: usize) -> Vec<Item> {
        let mut entries: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.item.video_id.is_some() || e.item.browse_id.is_some())
            .collect();
        entries.sort_by(|a, b| b.at.cmp(&a.at));
        entries.into_iter().take(limit).map(|e| with_cover(crate::item_line::kept(&e.item))).collect()
    }

    /// The artists you play most, best first, as folded names.
    pub fn top_artists(&self, limit: usize) -> Vec<String> {
        let now = now();
        let mut artists: Vec<(&String, f64)> = self
            .artists
            .iter()
            // Counted from playlists by earlier versions.
            .filter(|(name, _)| !matches!(name.as_str(), "mixed playlist" | "youtube music"))
            .map(|(name, (score, at))| (name, decayed(*score, *at, now)))
            .collect();
        artists.sort_by(|a, b| b.1.total_cmp(&a.1));
        artists.into_iter().take(limit).map(|(name, _)| name.clone()).collect()
    }

    /// The artists you play most, best first, as they are written on the
    /// songs and pages they came from rather than folded.
    pub fn top_artist_names(&self, limit: usize) -> Vec<String> {
        let mut written: HashMap<String, String> = HashMap::new();
        for entry in self.entries.values() {
            let name = artist_of(&entry.item);
            if !name.is_empty() {
                written.entry(fold(&name)).or_insert(name);
            }
        }
        self.top_artists(limit)
            .into_iter()
            .map(|folded| written.remove(&folded).unwrap_or(folded))
            .collect()
    }

    /// The page of an artist named as `top_artist_names` writes them: an
    /// artist page that was opened, else a song or album crediting them
    /// with a link. None when nothing in the history links them.
    pub fn artist_id(&self, name: &str) -> Option<String> {
        let folded = fold(name);
        let opened = self.entries.values().find_map(|e| {
            (e.item.kind == Kind::Artist && fold(&e.item.title) == folded)
                .then(|| e.item.browse_id.clone())
                .flatten()
        });
        opened.or_else(|| {
            self.entries.values().find_map(|e| {
                e.item
                    .artists
                    .iter()
                    .find(|(n, id)| id.is_some() && fold(n) == folded)
                    .and_then(|(_, id)| id.clone())
            })
        })
    }

    /// How many songs, artists, and albums and playlists the history holds.
    pub fn counts(&self) -> (usize, usize, usize) {
        let songs = self.entries.values().filter(|e| e.item.video_id.is_some()).count();
        let pages = self.entries.values().filter(|e| e.item.video_id.is_none() && e.item.kind != Kind::Artist).count();
        (songs, self.artists.len(), pages)
    }

    /// How many listens of a song still count: each fades with time, and one
    /// left early is a quarter of one.
    pub fn listens(&self, song: &Item) -> f64 {
        self.own(song, now())
    }

    fn own(&self, item: &Item, now: u64) -> f64 {
        key_of(item).and_then(|k| self.entries.get(&k)).map_or(0.0, |e| decayed(e.score, e.at, now))
    }

    /// How much an item from YouTube Music matches your taste: its own
    /// score if you have played or opened it, plus part of its artist's.
    pub fn affinity(&self, item: &Item) -> f64 {
        let now = now();
        let own = self.own(item, now);
        let artist = artist_of(item);
        let by = if artist.is_empty() {
            0.0
        } else {
            self.artist_score(&artist, now)
        };
        // For an artist the artist score is its own score.
        if item.kind == Kind::Artist {
            own.max(by)
        } else {
            own + by * 0.35
        }
    }

    /// Items from your history that match what was typed, best first, with
    /// a rank that mixes how well they match and how much you play them.
    pub fn matches(&self, query: &str, limit: usize) -> Vec<(Item, f64)> {
        let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let now = now();
        let mut found: Vec<(Item, f64)> = self
            .entries
            .values()
            .filter_map(|e| {
                let quality = match_quality(&words, &e.item)?;
                let score = decayed(e.score, e.at, now);
                (score >= 0.2).then(|| (e.item.clone(), quality + (1.0 + score).ln() * 1.5))
            })
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found.truncate(limit);
        found
    }
}

/// How well typed words match an item, or None when some word does not
/// start any word of its title or artist. 3 when the title starts with
/// the whole query, 2 when the title alone matches, 1 through the artist.
fn match_quality(words: &[String], item: &Item) -> Option<f64> {
    let title = fold(&item.title);
    let artist = fold(&artist_of(item));
    let starts = |text: &str, w: &str| text.split_whitespace().any(|t| t.starts_with(w));
    if !words.iter().all(|w| starts(&title, w) || starts(&artist, w)) {
        return None;
    }
    let query = words.join(" ");
    if title.starts_with(&query) {
        Some(3.0)
    } else if words.iter().all(|w| starts(&title, w)) {
        Some(2.0)
    } else {
        Some(1.0)
    }
}

/// Moves items you are likely after up a list, keeping YouTube Music's
/// order otherwise. A step down the list costs about what one recent
/// listen of the artist is worth, so taste only reorders close calls and
/// lifts things you clearly play a lot.
pub fn rerank(history: &History, items: &mut Vec<Item>) {
    if history.is_empty() || items.len() < 2 {
        return;
    }
    let mut scored: Vec<(f64, Item)> = std::mem::take(items)
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let lift = (1.0 + history.affinity(&item)).ln() * 1.6;
            (lift - i as f64 * 0.6, item)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    *items = scored.into_iter().map(|(_, item)| item).collect();
}

/// `rerank` among results that fit the search equally well, so what you play
/// never passes a better match. Those that do not answer the search stay
/// where YouTube Music put them: it can know them by their lyrics.
fn rerank_ties(history: &History, search: &Search, items: &mut [Item]) {
    let fits: Vec<_> = items.iter().map(|i| (search.order(i), search.whole(i))).collect();
    for n in 0..items.len() {
        let ((_, fit, ..), _) = fits[n];
        if fit.is_none() || fits[..n].contains(&fits[n]) {
            continue;
        }
        let places: Vec<usize> = (n..items.len()).filter(|&m| fits[m] == fits[n]).collect();
        let mut tied: Vec<Item> = places.iter().map(|&m| items[m].clone()).collect();
        rerank(history, &mut tied);
        for (m, item) in places.into_iter().zip(tied) {
            items[m] = item;
        }
    }
}

/// Tailors a page of search results, the same on the computer and the
/// phone: lists put what you play first among equal matches, and a strong
/// match from your history becomes the top result unless YouTube Music's
/// is a better one. With no query, as for later pages, nothing tells what
/// matches, and lists stay as they came. `first` is the first page of
/// results, the only one with a top result.
pub fn tailor_results(history: &History, query: &str, page: &mut Page, first: bool) {
    if history.is_empty() {
        return;
    }
    let search = Search::new(query, page.shelves.iter().flat_map(|s| &s.items));
    for shelf in &mut page.shelves {
        // The top result's first item is YouTube Music's pick. Keep it
        // there and only reorder what follows it.
        let skip = usize::from(shelf.title == "Top result").min(shelf.items.len());
        rerank_ties(history, &search, &mut shelf.items[skip..]);
    }
    if !first {
        return;
    }
    // Something you play often whose title starts with what you typed.
    // A word further in isn't enough: "you" took the top result for a
    // much-played song with "you" in the middle of its name.
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let Some((best, rank)) = history
        .matches(query, 8)
        .into_iter()
        .find(|(item, _)| match_quality(&words, item) == Some(3.0))
    else {
        return;
    };
    if rank < 4.5 {
        return;
    }
    let standing = |i: &Item| (search.order(i), search.whole(i));
    let theirs = page.shelves.iter().find(|s| s.title == "Top result").and_then(|s| s.items.first());
    if theirs.is_some_and(|t| standing(t) > standing(&best)) {
        return;
    }
    let key = key_of(&best);
    match page.shelves.iter_mut().find(|s| s.title == "Top result") {
        Some(top) => {
            if top.items.first().and_then(key_of) != key {
                top.items.retain(|i| key_of(i) != key);
                top.items.insert(0, best);
            }
        }
        None => page.shelves.insert(
            0,
            Shelf {
                title: "Top result".into(),
                carousel: false,
                items: vec![best],
                more: None,
                ..Default::default()
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artist: &str) -> Item {
        Item {
            kind: Kind::Song,
            title: title.into(),
            subtitle: format!("Song • {artist} • 1.2M plays"),
            video_id: Some(id.into()),
            ..Item::default()
        }
    }

    #[test]
    fn lately_moves_on_from_an_old_favourite() {
        let page = |id: &str| Item { kind: Kind::Playlist, title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let names = |h: &History| h.lately().into_iter().map(|i| i.title).collect::<Vec<_>>();
        let day = 86_400;
        let mut history = History::default();
        let open = |h: &mut History, id: &str, ago: u64| {
            h.add(&page(id), 0.5, now() - ago);
            h.opened(&page(id), now() - ago);
        };
        // Played daily for months, until two weeks ago.
        for ago in (14..100).rev() {
            open(&mut history, "VLold", ago * day);
            (0..9).for_each(|_| history.played_from_at("VLold", now() - ago * day));
        }
        (0..3).for_each(|_| open(&mut history, "VLlooked at", day));
        open(&mut history, "VLplayed", 2 * day);
        (0..9).for_each(|_| history.played_from_at("PL", now()));
        (0..2).for_each(|_| history.played_from_at("played", now() - 2 * day));
        // Looked at three times is less than two songs played, days before.
        assert_eq!(names(&history), ["VLplayed", "VLold", "VLlooked at"]);
        assert!(history.entries["VLold"].score > history.entries["VLplayed"].score);
        assert_eq!(history.entries.len(), 3);
        // Opened once, long ago: not used lately.
        open(&mut history, "VLonce", 10 * day);
        assert_eq!(names(&history).len(), 3);
        // Hundreds of songs in one evening are no more than plenty.
        (0..300).for_each(|_| history.played_from_at("VLonce", now()));
        assert!(history.entries["VLonce"].used.much <= PLENTY);
    }

    #[test]
    fn a_habit_comes_first_at_its_time_of_day() {
        use chrono::{Duration, Local, TimeZone};
        let page = |id: &str| Item { kind: Kind::Playlist, title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let today = Local::now().date_naive();
        let at = |ago: i64, hour: u32| {
            let time = (today - Duration::days(ago)).and_hms_opt(hour, 0, 0).unwrap();
            Local.from_local_datetime(&time).earliest().unwrap().timestamp() as u64
        };
        let mut h = History::default();
        for (id, hour) in [("VLmorning", 8), ("VLevening", 19)] {
            h.add(&page(id), 0.5, at(9, hour));
            (2..9).rev().for_each(|ago| (0..5).for_each(|_| h.played_from_at(id, at(ago, hour))));
        }
        let first = |h: &History, when| h.lately_at(when)[0].title.clone();
        assert_eq!(first(&h, at(1, 8)), "VLmorning");
        assert_eq!(first(&h, at(1, 19)), "VLevening");
        // Kept and read again, and told to another device, it is the same.
        let told = h.told().unwrap();
        let mut other = History::default();
        for _ in 0..2 {
            let pages = pages_from("pc", &serde_json::from_str(&told).unwrap());
            other.take_in(Elsewhere { cleared: None, plays: Vec::new(), pages });
        }
        assert_eq!(first(&other, at(1, 8)), "VLmorning");
        let much = |e: &Entry| e.lately(at(1, 8));
        assert!((much(&other.entries["VLmorning"]) - much(&h.entries["VLmorning"])).abs() < 0.01);
        let kept: Value = serde_json::from_str(&other.serialize()).unwrap();
        let used = |e: &Value| Use::from_json(&e["elsewhere"]["pc"]).unwrap().much;
        assert!(kept["entries"].as_array().unwrap().iter().all(|e| used(e) > 0.0));
    }

    #[test]
    fn artist_skips_labels_and_counts() {
        assert_eq!(artist_of(&song("a", "One", "Daft Punk")), "Daft Punk");
    }

    #[test]
    fn an_album_listed_by_its_year_takes_its_artist_from_its_page() {
        use crate::innertube::model::{Header, PageKind};
        let mut history = History::default();
        history.record(&Item { subtitle: "2025".into(), ..album("MPREa") }, 0.5);
        assert!(history.top_artists(5).is_empty());
        let header = Header { kind: PageKind::Album, label: "Album".into(), byline: "Wisp".into(), ..Header::default() };
        assert!(history.freshen("MPREa", &header));
        assert_eq!(history.recent(false, 5)[0].subtitle, "Album • Wisp");
    }

    #[test]
    fn a_playlist_adds_no_artist() {
        let mut history = History::default();
        for (id, line) in [("VLa", "Mixed playlist • YouTube Music • 40 songs"), ("VLb", "Playlist • Sam")] {
            let list = Item { kind: Kind::Playlist, title: id.into(), subtitle: line.into(), browse_id: Some(id.into()), ..Item::default() };
            history.record(&list, 0.5);
        }
        assert!(history.top_artists(5).is_empty());
        history.record(&song("a", "One", "Daft Punk"), 1.0);
        assert_eq!(history.top_artist_names(5), ["Daft Punk"]);
    }

    fn album(id: &str) -> Item {
        Item { kind: Kind::Album, title: id.into(), browse_id: Some(id.into()), ..Item::default() }
    }

    fn opened_on(id: &str, at: u64) -> Opened {
        Opened { item: album(id), at, device: "pc".into(), used: Use::once(at) }
    }

    #[test]
    fn plays_elsewhere_count_as_if_made_here() {
        let day = 86_400;
        let mut h = History::default();
        h.record(&song("a", "One", "Daft Punk"), 1.0);
        let plays = vec![(song("a", "Older name", "Daft Punk"), now() - 21 * day), (song("b", "Tibet", "Wisp"), now() - day)];
        h.take_in(Elsewhere { cleared: None, plays, pages: Vec::new() });
        // An older play adds what is left of it, and changes nothing else.
        assert!((h.entries["a"].score - 1.5).abs() < 0.01);
        assert_eq!(h.recent(true, 5).iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["One", "Tibet"]);
        assert_eq!(h.top_artists(5), ["daft punk", "wisp"]);
    }

    #[test]
    fn a_page_opened_elsewhere_comes_back_once() {
        let mut h = History::default();
        let mut opened = |at| h.take_in(Elsewhere { cleared: None, plays: Vec::new(), pages: vec![opened_on("MPRE1", at)] });
        opened(100);
        opened(100);
        let before = h.entries["MPRE1"].score;
        assert_eq!((before, h.entries["MPRE1"].at), (0.5, 100));
        // And what this device tells is what another takes.
        let told = h.told().unwrap();
        assert_eq!(pages_from("pc", &serde_json::from_str(&told).unwrap())[0].item.browse_id.as_deref(), Some("MPRE1"));
    }

    #[test]
    fn a_history_cleared_elsewhere_goes_here_up_to_then() {
        let mut h = History::default();
        let pages = vec![opened_on("old", 100), opened_on("new", 300)];
        h.take_in(Elsewhere { cleared: None, plays: Vec::new(), pages });
        h.take_in(Elsewhere { cleared: Some(200), plays: Vec::new(), pages: Vec::new() });
        assert_eq!(h.entries.keys().collect::<Vec<_>>(), ["new"]);
    }

    #[test]
    fn played_songs_match_by_title_or_artist() {
        let mut h = History::default();
        h.record(&song("a", "No Pole", "Don Toliver"), 1.0);
        h.record(&song("b", "Something Else", "Other"), 1.0);
        let hits = h.matches("don", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0.title, "No Pole");
        assert_eq!(h.matches("no p", 5)[0].0.title, "No Pole");
        assert!(h.matches("zzz", 5).is_empty());
    }

    #[test]
    fn rerank_lifts_an_artist_you_play() {
        let mut h = History::default();
        for _ in 0..4 {
            h.record(&song("x", "Hit", "Loved"), 1.0);
        }
        let mut items = vec![song("1", "A", "Stranger"), song("2", "B", "Loved")];
        rerank(&h, &mut items);
        assert_eq!(items[0].title, "B");
    }

    #[test]
    fn only_a_title_starting_with_the_search_takes_the_top_result() {
        let mut h = History::default();
        for _ in 0..30 {
            h.record(&song("a", "if you wanna party", "Fcukers"), 1.0);
        }
        let theirs = song("b", "You", "Don Toliver");
        let page = |h: &History, query: &str| {
            let mut page = Page {
                shelves: vec![Shelf { title: "Top result".into(), items: vec![theirs.clone()], ..Default::default() }],
                ..Default::default()
            };
            tailor_results(h, query, &mut page, true);
            page.shelves[0].items[0].title.clone()
        };
        assert_eq!(page(&h, "you"), "You");
        assert_eq!(page(&h, "if you"), "if you wanna party");
    }

    #[test]
    fn history_only_breaks_ties_between_equal_matches() {
        let mut h = History::default();
        for _ in 0..30 {
            h.record(&song("p", "Party With The Boys", "Don Toliver"), 1.0);
            h.record(&song("t", "Halo Theme", "Loved"), 1.0);
        }
        let tailored = |query: &str, title: &str, items: &[Item]| -> Vec<String> {
            let shelf = Shelf { title: title.into(), items: items.to_vec(), ..Default::default() };
            let mut page = Page { shelves: vec![shelf], ..Default::default() };
            tailor_results(&h, query, &mut page, true);
            page.shelves.iter().filter(|s| s.title == title).flat_map(|s| &s.items).map(|i| i.title.clone()).collect()
        };
        let songs = [song("a", "After Party", "Don Toliver"), song("p", "Party With The Boys", "Don Toliver")];
        assert_eq!(tailored("after party don toliver", "Songs", &songs), ["After Party", "Party With The Boys"]);
        // Both answer the artist's name: the one played goes first.
        assert_eq!(tailored("don toliver", "Songs", &songs), ["Party With The Boys", "After Party"]);
        // Called just what was typed, against a longer name played often.
        assert_eq!(tailored("halo", "Top result", &[song("h", "Halo", "Beyoncé")]), ["Halo"]);
        // A line of lyrics, and a later page, which comes without its query.
        for query in ["i just wanna dance all night", ""] {
            assert_eq!(tailored(query, "Songs", &songs), ["After Party", "Party With The Boys"]);
        }
    }

    #[test]
    fn decay_halves_over_the_half_life() {
        let at = 1_000_000;
        let later = at + (HALF_LIFE_DAYS * 86_400.0) as u64;
        assert!((decayed(2.0, at, later) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn survives_a_round_trip() {
        let mut h = History::default();
        h.record(&song("a", "No Pole", "Don Toliver"), 1.0);
        let text = h.serialize();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), 1);
        assert!(v["artists"]["don toliver"].is_array());
    }
}
