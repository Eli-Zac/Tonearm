//! An artist's next album before it is out, as Apple Music shows one: a
//! card on the artist's page, and a page of its own with the day it comes
//! out, a countdown, and its songs, those already out as singles playing
//! from YouTube Music and the rest waiting for release day.
//!
//! YouTube Music only counts down to the few releases an artist sets up a
//! countdown for, and not to its web player, which Tonearm speaks as.
//! Apple's public catalogue lists every release ahead of its day, with its
//! date, cover and songs, and says which songs are out already. Nothing
//! about the user is sent: only the artist's name, or a release's id.
//!
//! An artist's answer is kept for a few hours, so their page opens at once
//! the next time; once the day comes the card goes and YouTube Music's own
//! album takes over.

use crate::innertube::model::{Header, Item, Kind, Layout, Page, PageKind, Shelf};
use crate::innertube::Client;
use crate::youtube_songs::{aside, wait, EXTRAS};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What an upcoming release's browse id starts with; the rest is Apple's
/// id for it, then the artist's YouTube Music page after a `|`.
pub const PREFIX: &str = "upcoming:";

const SEARCH: &str = "https://itunes.apple.com/search";
const LOOKUP: &str = "https://itunes.apple.com/lookup";
/// Apple's US catalogue: releases are listed there first, and widest.
const COUNTRY: &str = "us";
/// How long an artist's answer is kept, found or not.
const KEEP: Duration = Duration::from_secs(6 * 3600);

/// A release not out yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Upcoming {
    /// Apple's id for it.
    pub id: String,
    pub title: String,
    pub artist: String,
    /// "Album" or "EP".
    pub kind: &'static str,
    /// The day it comes out, "2027-01-08".
    pub date: String,
    /// When that day starts here, in milliseconds since 1970.
    pub release_ms: i64,
    /// Its cover, large.
    pub art: String,
    pub songs: u32,
}

/// One of its songs.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub seconds: f32,
    /// Out already, as a single.
    pub out: bool,
}

fn http() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| crate::innertube::agent(Duration::from_secs(6)))
}

fn get(url: &str, query: &[(&str, &str)]) -> Option<Value> {
    let mut request = http().get(url).set("User-Agent", "Tonearm");
    for (key, value) in query {
        request = request.query(key, value);
    }
    request.call().ok()?.into_json().ok()
}

fn results(v: &Value) -> &[Value] {
    v["results"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Letters and digits only, lower case, for comparing names.
fn fold(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// When `date` ("2027-01-08") starts here, in milliseconds.
fn local_midnight(date: &str) -> Option<i64> {
    use chrono::{Local, NaiveDate, TimeZone};
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let start = Local.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest()?;
    Some(start.timestamp_millis())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A release from Apple's answer, if it is an album or EP not out yet.
fn release(v: &Value, now: i64) -> Option<Upcoming> {
    collection(v).filter(|u| u.release_ms > now)
}

/// A release from Apple's answer, out or not.
fn collection(v: &Value) -> Option<Upcoming> {
    let name = v["collectionName"].as_str()?;
    let date = v["releaseDate"].as_str()?.get(..10)?.to_string();
    let release_ms = local_midnight(&date)?;
    let (title, kind) = if let Some(t) = name.strip_suffix(" - Single") {
        // A single counts down too only when it is all there is; see
        // `for_artist`.
        (t, "Single")
    } else if let Some(t) = name.strip_suffix(" - EP") {
        (t, "EP")
    } else {
        (name, "Album")
    };
    let art = v["artworkUrl100"].as_str().unwrap_or("").replace("100x100bb", "1000x1000bb");
    Some(Upcoming {
        id: v["collectionId"].as_u64()?.to_string(),
        title: title.to_string(),
        artist: v["artistName"].as_str().unwrap_or("").to_string(),
        kind,
        date,
        release_ms,
        art,
        songs: v["trackCount"].as_u64().unwrap_or(0) as u32,
    })
}

fn kept() -> &'static Mutex<HashMap<String, (Instant, Option<Upcoming>)>> {
    static KEPT: OnceLock<Mutex<HashMap<String, (Instant, Option<Upcoming>)>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// The artist named `name`'s next album or EP, if Apple lists one not out
/// yet. Blocks on the network the first time in a while.
pub fn for_artist(name: &str) -> Option<Upcoming> {
    let key = fold(name);
    if key.is_empty() {
        return None;
    }
    if let Some((at, found)) = kept().lock().unwrap().get(&key) {
        if at.elapsed() < KEEP {
            return found.clone().filter(|u| u.release_ms > now_ms());
        }
    }
    let found = look_up(name, &key);
    // A failed request is kept too, so the page doesn't wait on it again.
    kept().lock().unwrap().insert(key, (Instant::now(), found.clone()));
    found
}

fn look_up(name: &str, key: &str) -> Option<Upcoming> {
    let artists = get(SEARCH, &[("term", name), ("entity", "musicArtist"), ("limit", "5"), ("country", COUNTRY)])?;
    let artist = results(&artists).iter().find(|a| a["artistName"].as_str().is_some_and(|n| fold(n) == key))?;
    let id = artist["artistId"].as_u64()?.to_string();
    let albums = get(LOOKUP, &[("id", &id), ("entity", "album"), ("sort", "recent"), ("limit", "20"), ("country", COUNTRY)])?;
    let now = now_ms();
    let mut coming: Vec<Upcoming> = results(&albums)
        .iter()
        .filter(|v| v["wrapperType"] == "collection")
        .filter_map(|v| release(v, now))
        // Their own, not a compilation they are on.
        .filter(|u| fold(&u.artist).contains(key))
        .collect();
    coming.sort_by_key(|u| u.release_ms);
    // An album or EP first; a single only when nothing bigger is coming.
    coming.iter().find(|u| u.kind != "Single").cloned()
}

/// An upcoming release's songs, in order. Blocks.
pub fn tracks(id: &str) -> Vec<Track> {
    let Some(v) = get(LOOKUP, &[("id", id), ("entity", "song"), ("country", COUNTRY)]) else { return Vec::new() };
    let mut songs: Vec<(u64, Track)> = results(&v)
        .iter()
        .filter(|t| t["wrapperType"] == "track")
        .filter_map(|t| {
            Some((
                t["discNumber"].as_u64().unwrap_or(1) * 1000 + t["trackNumber"].as_u64().unwrap_or(0),
                Track {
                    title: t["trackName"].as_str()?.to_string(),
                    seconds: t["trackTimeMillis"].as_f64().unwrap_or(0.0) as f32 / 1000.0,
                    out: t["isStreamable"].as_bool().unwrap_or(false),
                },
            ))
        })
        .collect();
    songs.sort_by_key(|(n, _)| *n);
    songs.into_iter().map(|(_, t)| t).collect()
}

/// "Fri 8 Jan", for the card.
fn short_day(u: &Upcoming) -> String {
    chrono::DateTime::from_timestamp_millis(u.release_ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%a %-d %b").to_string())
        .unwrap_or_else(|| u.date.clone())
}

/// The countdown to `release_ms` from `now_ms`: "35 days 04:12:08", or
/// "04:12:08" on the last day, and "Out now" once it is out.
pub fn countdown(release_ms: i64, now_ms: i64) -> String {
    let left = (release_ms - now_ms) / 1000;
    if left <= 0 {
        return "Out now".into();
    }
    let (days, rest) = (left / 86_400, left % 86_400);
    let clock = format!("{:02}:{:02}:{:02}", rest / 3600, rest % 3600 / 60, rest % 60);
    match days {
        0 => clock,
        1 => format!("1 day {clock}"),
        d => format!("{d} days {clock}"),
    }
}

/// The countdown to `release_ms` from now.
pub fn countdown_now(release_ms: i64) -> String {
    countdown(release_ms, now_ms())
}

/// The time left to `release_ms` from now as days, hours, minutes and
/// seconds, for the countdown's tiles. All zero once it is out.
pub fn countdown_parts(release_ms: i64) -> [i64; 4] {
    let left = ((release_ms - now_ms()) / 1000).max(0);
    [left / 86_400, left % 86_400 / 3600, left % 3600 / 60, left % 60]
}

/// "OUT FRIDAY 8 JANUARY 2027", over the countdown.
pub fn countdown_day(release_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(release_ms)
        .map(|t| format!("Out {}", t.with_timezone(&chrono::Local).format("%A %-d %B %Y")).to_uppercase())
        .unwrap_or_default()
}

fn browse_id(u: &Upcoming, artist_page: &str) -> String {
    format!("{PREFIX}{}|{artist_page}", u.id)
}

/// The card for the artist's page.
pub fn card(u: &Upcoming, artist_page: &str) -> Item {
    Item {
        kind: Kind::Album,
        title: u.title.clone(),
        subtitle: format!("{} • Out {}", u.kind, short_day(u)),
        thumb: u.art.replace("1000x1000bb", "544x544bb"),
        browse_id: Some(browse_id(u, artist_page)),
        ..Item::default()
    }
}

/// An artist's page with their next release on it, first, when one is
/// coming. Blocks on the network the first time in a while.
pub fn add_to_artist(page: &mut Page, artist_page: &str) {
    let Some(header) = page.header.as_ref().filter(|h| h.kind == PageKind::Artist) else { return };
    let Some(u) = for_artist(&header.title) else { return };
    page.shelves.insert(
        0,
        Shelf {
            title: "Upcoming".into(),
            carousel: true,
            layout: Layout::Cards,
            items: vec![card(&u, artist_page)],
            more: None,
        },
    );
}

/// An artist page YouTube Music shows no videos on (a YouTuber's channel
/// has only "Fans might also like" there) gets the channel's newest videos
/// from YouTube, as a row of wide cards before the other artists.
fn add_channel_videos(client: &Client, page: &mut Page, id: &str) {
    let Some(header) = page.header.as_ref().filter(|h| h.kind == PageKind::Artist) else { return };
    if !id.starts_with("UC") {
        return;
    }
    let has_videos = page
        .shelves
        .iter()
        .any(|s| s.layout == Layout::Wide || s.items.iter().any(crate::innertube::is_video));
    if has_videos {
        return;
    }
    let artist = header.title.clone();
    let mut videos = crate::youtube_songs::channel_videos(client, id, &artist).unwrap_or_default();
    if videos.is_empty() {
        // YouTube Music's artist channel can be apart from the artist's own
        // YouTube channel, which has the videos.
        let subscribers = [&header.meta, &header.byline, &header.label]
            .iter()
            .flat_map(|s| crate::item_line::pieces(s))
            .find(|p| p.ends_with(" subscribers"))
            .unwrap_or("")
            .to_string();
        if let Some(own) = crate::youtube_songs::own_channel(client, &artist, &subscribers, id) {
            videos = crate::youtube_songs::channel_videos(client, &own, &artist).unwrap_or_default();
        }
    }
    if videos.is_empty() {
        return;
    }
    let at = page
        .shelves
        .iter()
        .position(|s| s.title.eq_ignore_ascii_case("Fans might also like"))
        .unwrap_or(page.shelves.len());
    page.shelves.insert(
        at,
        Shelf { title: "Videos".into(), carousel: true, layout: Layout::Wide, items: videos, more: None },
    );
}

fn page_cache() -> &'static Mutex<HashMap<String, Page>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Page>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// An upcoming release's own page, from its browse id: its cover, the day
/// it comes out (`Header::release_at`, which the apps count down to), and
/// its songs. Those out already are YouTube Music's, to play; the rest are
/// listed without a song to play until the day. Blocks.
pub fn page(client: &Client, browse_id: &str) -> Result<Page, String> {
    if let Some(kept) = page_cache().lock().unwrap().get(browse_id) {
        if kept.header.as_ref().and_then(|h| h.release_at).is_some_and(|at| at > now_ms()) {
            return Ok(kept.clone());
        }
    }
    let rest = browse_id.strip_prefix(PREFIX).ok_or("Not an upcoming release")?;
    let (id, artist_page) = rest.split_once('|').unwrap_or((rest, ""));
    let v = get(LOOKUP, &[("id", id), ("country", COUNTRY)]).ok_or("Apple's catalogue didn't answer")?;
    let first = results(&v).first().ok_or("That release isn't listed any more")?;
    let Some(u) = release(first, now_ms()) else {
        // Out now: YouTube Music's own album once it has it; until then,
        // Apple's list with what plays found.
        let u = collection(first).ok_or("That release isn't listed any more")?;
        if let Some(own) = named_album(browse_id, &u.title, &u.artist) {
            return Ok(own);
        }
        return Ok(built(client, &u, artist_page, false));
    };
    let page = built(client, &u, artist_page, true);
    page_cache().lock().unwrap().insert(browse_id.to_string(), page.clone());
    Ok(page)
}

/// A release's page from Apple's list: its cover, its songs, those found
/// on YouTube Music (or YouTube) playable, and when `upcoming` the day it
/// comes out to count down to. Blocks.
fn built(client: &Client, u: &Upcoming, artist_page: &str, upcoming: bool) -> Page {
    let u = u.clone();
    let mut songs = tracks(&u.id);
    if !upcoming {
        // Out: every song is, whatever Apple says of each.
        for t in &mut songs {
            t.out = true;
        }
    }
    let matched = match_out(client, &u, &songs);
    let items: Vec<Item> = songs
        .iter()
        .zip(matched)
        .map(|(t, found)| match found {
            Some(mut item) => {
                // Apple's name for it, as the rest of the list, and no
                // album in its line, as on any album's page.
                item.title = t.title.clone();
                let album = item.album.as_ref().map(|a| a.0.clone()).unwrap_or_else(|| u.title.clone());
                item.subtitle = crate::item_line::said(&item).filter(|p| *p != album).collect::<Vec<_>>().join(" • ");
                item
            }
            None => Item {
                kind: Kind::Song,
                title: t.title.clone(),
                subtitle: if t.out { format!("{} • Not on YouTube Music yet", u.artist) } else { format!("{} • Out {}", u.artist, short_day(&u)) },
                duration: crate::words::clock((t.seconds * 1000.0) as i64),
                unreleased: !t.out,
                ..Item::default()
            },
        })
        .collect();
    // Short, so it stays on one line: the day is on the countdown.
    let out = songs.iter().filter(|t| t.out).count();
    let count = if u.songs > 0 { u.songs as usize } else { songs.len() };
    let mut meta = format!("{count} songs");
    if !upcoming {
        let year = u.date.get(..4).unwrap_or_default();
        meta = format!("{year} • {meta} • Not on YouTube Music yet");
    } else if out > 0 {
        meta.push_str(&format!(" • {out} out now"));
    }
    Page {
        title: u.title.clone(),
        thumb: u.art.clone(),
        shelves: vec![Shelf { title: String::new(), carousel: false, items, ..Shelf::default() }],
        header: Some(Header {
            kind: PageKind::Album,
            label: if upcoming { format!("Upcoming {}", u.kind.to_lowercase()) } else { u.kind.to_string() },
            title: u.title.clone(),
            byline: u.artist.clone(),
            byline_browse_id: (!artist_page.is_empty()).then(|| artist_page.to_string()),
            meta,
            thumb: u.art.clone(),
            release_at: upcoming.then_some(u.release_ms),
            ..Header::default()
        }),
        ..Page::default()
    }
}

/// Albums seen in up-next lists, by their YouTube Music id: its name, and
/// its artist's name and page. YouTube can have an album's songs days
/// before YouTube Music shows the album, whose page then comes back empty.
fn noted() -> &'static Mutex<HashMap<String, (String, String, Option<String>)>> {
    static NOTED: OnceLock<Mutex<HashMap<String, (String, String, Option<String>)>>> = OnceLock::new();
    NOTED.get_or_init(Default::default)
}

/// Keeps whose album `id` is, from a song on it.
pub fn note_album(id: &str, name: &str, artist: &str, artist_page: Option<&str>) {
    let mut noted = noted().lock().unwrap();
    if noted.len() > 2000 {
        noted.clear();
    }
    noted.entry(id.to_string()).or_insert_with(|| (name.to_string(), artist.to_string(), artist_page.map(str::to_string)));
}

/// `ask` again a moment later when it fails: YouTube Music turns some
/// requests away when many come at once.
fn patient<T>(ask: impl Fn() -> Result<T, String>) -> Result<T, String> {
    let mut answer = ask();
    for wait in [400, 1500] {
        if answer.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(wait));
        answer = ask();
    }
    answer
}

/// Whether a search's album is `artist`'s `name`.
fn is_album(item: &Item, name: &str, artist: &str) -> bool {
    let key = fold(artist);
    item.browse_id.as_deref().is_some_and(|b| b.starts_with("MPREb"))
        && fold(&item.title) == fold(name)
        && !key.is_empty()
        && crate::item_line::said(item).any(|part| fold(part).contains(&key))
}

/// An album's page as everyone gets it, signed out, when it has its songs.
fn public_album(id: &str) -> Option<Page> {
    let page = patient(|| Client::public().browse(id, None)).ok()?;
    (page.header.is_some() && !crate::menu::songs_of(&page).is_empty()).then_some(page)
}

/// The page of `artist`'s album `name` with its songs on it, other than
/// `id`: YouTube Music can list an album twice, one of them empty.
fn named_album(id: &str, name: &str, artist: &str) -> Option<Page> {
    let found = patient(|| Client::public().search_in(&format!("{name} {artist}"), 3)).ok()?;
    found
        .shelves
        .iter()
        .flat_map(|s| &s.items)
        .filter(|i| i.browse_id.as_deref() != Some(id) && is_album(i, name, artist))
        .take(3)
        .find_map(|i| public_album(i.browse_id.as_deref()?))
}

/// Puts the releases on `everyones` copy of a page that `page`, the
/// account's, leaves out where they are there: YouTube Music hides some
/// from accounts, on an artist's page and its Show all.
fn add_hidden(page: &mut Page, everyones: Page) {
    let release = |i: &Item| i.browse_id.as_deref().is_some_and(|b| b.starts_with("MPREb"));
    let key = |i: &Item| (fold(&i.title), fold(&i.subtitle));
    let mut listed: Vec<_> = page.shelves.iter().flat_map(|s| &s.items).filter(|i| release(i)).map(|i| (i.browse_id.clone(), key(i))).collect();
    for (place, theirs) in everyones.shelves.into_iter().enumerate() {
        if theirs.items.is_empty() || !theirs.items.iter().all(release) {
            continue;
        }
        let at = page.shelves.iter().position(|s| s.title == theirs.title);
        let mut hidden = Vec::new();
        for (n, item) in theirs.items.iter().enumerate() {
            if !listed.iter().any(|(id, k)| *id == item.browse_id || *k == key(item)) {
                listed.push((item.browse_id.clone(), key(item)));
                hidden.push((n, item.clone()));
            }
        }
        match at {
            Some(at) => {
                let mine = &mut page.shelves[at].items;
                for (n, item) in hidden {
                    mine.insert(n.min(mine.len()), item);
                }
            }
            None if !hidden.is_empty() => {
                let items = hidden.into_iter().map(|(_, item)| item).collect();
                page.shelves.insert(place.min(page.shelves.len()), Shelf { items, ..theirs });
            }
            None => {}
        }
    }
}

/// An album YouTube Music gives an empty page for: the page everyone else
/// gets, as it hides some albums from accounts, its other copy of it, or one
/// built from Apple's list as an upcoming one's: the cover, the songs, and
/// those found playable. None when nobody has it.
fn stand_in(client: &Client, id: &str) -> Option<Page> {
    if let Some(page) = public_album(id) {
        return Some(page);
    }
    let (name, artist, artist_page) = noted().lock().unwrap().get(id).cloned()?;
    if let Some(own) = named_album(id, &name, &artist) {
        return Some(own);
    }
    let key = fold(&artist);
    // By the artist's own list, newest first: Apple's search is days
    // behind on new releases.
    let artists = get(SEARCH, &[("term", &artist), ("entity", "musicArtist"), ("limit", "5"), ("country", COUNTRY)])?;
    let found = results(&artists).iter().find(|a| a["artistName"].as_str().is_some_and(|n| fold(n) == key))?;
    let artist_id = found["artistId"].as_u64()?.to_string();
    let found = get(LOOKUP, &[("id", &artist_id), ("entity", "album"), ("sort", "recent"), ("limit", "50"), ("country", COUNTRY)])?;
    // The edition with the most songs, when there are several (a deluxe),
    // and not the clean one, whose titles are starred out.
    let (u, _) = results(&found)
        .iter()
        .filter_map(|v| Some((collection(v)?, v["collectionExplicitness"] != "cleaned")))
        .filter(|(u, _)| fold(&u.title) == fold(&name) && fold(&u.artist).contains(&key))
        .max_by_key(|(u, whole)| (u.songs, *whole))?;
    Some(built(client, &u, artist_page.as_deref().unwrap_or(""), u.release_ms > now_ms()))
}

/// Songs found for these pages, by artist and title, so opening one again
/// looks only for what is still missing.
fn found_songs() -> &'static Mutex<HashMap<String, Item>> {
    static FOUND: OnceLock<Mutex<HashMap<String, Item>>> = OnceLock::new();
    FOUND.get_or_init(Default::default)
}

/// The YouTube Music song for each song out already, a few at a time: a
/// whole album asked for at once has some of its searches turned away.
fn match_out(client: &Client, u: &Upcoming, songs: &[Track]) -> Vec<Option<Item>> {
    const AT_ONCE: usize = 4;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found: Mutex<Vec<Option<Item>>> = Mutex::new(vec![None; songs.len()]);
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| {
                while let Some((n, t)) = {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    songs.get(n).map(|t| (n, t))
                } {
                    let song = if t.out { match_one(client, u, t) } else { None };
                    found.lock().unwrap()[n] = song;
                }
            });
        }
    });
    found.into_inner().unwrap()
}

fn match_one(client: &Client, u: &Upcoming, t: &Track) -> Option<Item> {
    let key = format!("{}|{}|{}", fold(&u.artist), t.title.to_lowercase(), t.seconds.round());
    if let Some(song) = found_songs().lock().unwrap().get(&key) {
        return Some(song.clone());
    }
    let song = patient(|| client.find_song(&t.title, &u.artist, t.seconds)).ok().flatten().or_else(|| {
        // Out today: YouTube's own search has it first.
        let query = format!("{} {}", t.title, u.artist);
        patient(|| crate::youtube_songs::search(client, &query))
            .ok()?
            .into_iter()
            .find(|i| crate::youtube_songs::names(&t.title, i) && (i.duration_secs() - t.seconds).abs() <= 5.0)
    })?;
    let mut found = found_songs().lock().unwrap();
    if found.len() > 2000 {
        found.clear();
    }
    found.insert(key, song.clone());
    Some(song)
}

/// What `browse` says of a playlist deleted or private.
pub const GONE: &str = "This playlist doesn't exist, or it's private";

/// Any page by its browse id, as `Client::browse` gives it, with what this
/// module adds: an upcoming release's own page, and an artist's next
/// release on their page.
pub fn browse(client: &Client, id: &str, params: Option<&str>) -> Result<Page, String> {
    if id.starts_with(PREFIX) {
        return page(client, id);
    }
    // An artist's page and all their albums, as everyone gets them too.
    let everyones = (client.signed_in() && (id.starts_with("UC") || id.starts_with("MPAD"))).then(|| {
        let (id, params) = (id.to_string(), params.map(str::to_string));
        aside(move || Client::public().browse(&id, params.as_deref()).ok())
    });
    let mut page = client.browse(id, params)?;
    if let Some(everyones) = everyones.and_then(|e| wait(&e, Instant::now() + EXTRAS).flatten()) {
        add_hidden(&mut page, everyones);
    }
    // A playlist made a moment ago comes back as nothing at all for a few
    // seconds (issue #11): asked again until it has its header.
    if id.starts_with("VL") {
        for _ in 0..4 {
            if page.header.is_some() || !page.shelves.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1500));
            page = client.browse(id, params)?;
        }
    }
    // A playlist deleted or private: YouTube Music answers with other music.
    if id.starts_with("VL") && page.header.is_none() && crate::menu::songs_of(&page).is_empty() {
        return Err(GONE.into());
    }
    // An album YouTube Music has a link to but nothing on yet.
    if page.header.is_none() && page.shelves.is_empty() && id.starts_with("MPREb") {
        return stand_in(client, id).ok_or_else(|| "This album isn't on YouTube Music yet".to_string());
    }
    if params.is_none() {
        add_to_artist(&mut page, id);
        add_channel_videos(client, &mut page, id);
        crate::liked_by::prefer_liked(client, &mut page, id);
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link to a playlist that isn't there says so, and doesn't open as
    /// other music. Run by hand: it goes to YouTube Music.
    #[test]
    #[ignore]
    fn a_deleted_playlist_says_so() {
        let answer = browse(&Client::new(), "VLPLnotarealplaylist000", None);
        if let Ok(page) = &answer {
            println!("{:?}", page.header);
            page.shelves.iter().for_each(|s| println!("{} {} {}", s.title, s.carousel, s.items.len()));
        }
        assert_eq!(answer.err().as_deref(), Some(GONE));
    }

    /// An empty copy of an album opens as the one with the songs, and the
    /// list built from Apple's finds every song. Run by hand: it goes to
    /// YouTube Music and Apple.
    #[test]
    #[ignore]
    fn an_empty_album_opens_whole() {
        let client = Client::new();
        note_album("MPREb_empty", "Hurry Up Tomorrow", "The Weeknd", None);
        let page = stand_in(&client, "MPREb_empty").unwrap();
        assert_eq!(crate::menu::songs_of(&page).iter().filter(|i| i.video_id.is_some()).count(), 22);
        // Hidden from accounts, and whole for everyone else.
        assert!(stand_in(&client, "MPREb_YWjvGjCFaW6").is_some());
        let songs = tracks("1793654348");
        let v = get(LOOKUP, &[("id", "1793654348"), ("country", COUNTRY)]).unwrap();
        let page = built(&client, &collection(&results(&v)[0]).unwrap(), "", false);
        page.shelves[0].items.iter().for_each(|i| println!("{} | {} | {:?}", i.title, i.subtitle, i.video_id));
        // All but the one Apple stars out: "I Can't F*****g Sing".
        assert!(page.shelves[0].items.iter().filter(|i| i.video_id.is_some()).count() + 1 >= songs.len());
    }

    #[test]
    fn hidden_albums_come_back_in_their_place() {
        let shelf = |title: &str, names: &[&str]| Shelf {
            title: title.into(),
            items: names.iter().map(|n| Item { title: n.to_string(), browse_id: Some(format!("MPREb_{n}")), ..Item::default() }).collect(),
            ..Shelf::default()
        };
        let mut mine = Page { shelves: vec![shelf("Albums", &["b", "c"]), shelf("Videos", &[])], ..Page::default() };
        add_hidden(&mut mine, Page { shelves: vec![shelf("Albums", &["a", "b", "c", "d"]), shelf("Singles", &["e", "a"])], ..Page::default() });
        let names: Vec<(String, String)> =
            mine.shelves.iter().map(|s| (s.title.clone(), s.items.iter().map(|i| i.title.as_str()).collect())).collect();
        let want = [("Albums", "abcd"), ("Singles", "e"), ("Videos", "")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(names, want);
    }

    #[test]
    fn an_album_is_the_artists_own() {
        let item = |title: &str, subtitle: &str, id: &str| Item {
            title: title.into(),
            subtitle: subtitle.into(),
            browse_id: Some(id.into()),
            ..Item::default()
        };
        let is = |i: Item| is_album(&i, "Hurry Up Tomorrow", "The Weeknd");
        assert!(is(item("Hurry Up Tomorrow", "Album • The Weeknd • 2025", "MPREb_a")));
        assert!(!is(item("Hurry Up Tomorrow", "EP • Jinko • 2025", "MPREb_b")));
        assert!(!is(item("After Hours", "Album • The Weeknd • 2020", "MPREb_c")));
        assert!(!is(item("Hurry Up Tomorrow", "The Weeknd", "UCa")));
    }

    fn album(name: &str, date: &str) -> Value {
        serde_json::json!({
            "wrapperType": "collection", "collectionId": 1, "collectionName": name,
            "artistName": "DIAMANTE", "releaseDate": format!("{date}T08:00:00Z"), "trackCount": 14,
            "artworkUrl100": "https://x/100x100bb.jpg",
        })
    }

    #[test]
    fn only_releases_not_out_count() {
        let now = local_midnight("2026-12-04").unwrap();
        let u = release(&album("SUPERNOVA", "2027-01-08"), now).unwrap();
        assert_eq!((u.title.as_str(), u.kind, u.date.as_str()), ("SUPERNOVA", "Album", "2027-01-08"));
        assert_eq!(u.art, "https://x/1000x1000bb.jpg");
        assert!(release(&album("Cry Wolf - Single", "2026-11-12"), now).is_none());
        assert_eq!(release(&album("Soon - EP", "2027-02-01"), now).unwrap().kind, "EP");
    }

    #[test]
    fn the_countdown_reads_as_days_and_a_clock() {
        let day = 86_400_000;
        assert_eq!(countdown(35 * day + 4 * 3_600_000 + 12 * 60_000 + 8_000, 0), "35 days 04:12:08");
        assert_eq!(countdown(day + 1000, 0), "1 day 00:00:01");
        assert_eq!(countdown(59_000, 0), "00:00:59");
        assert_eq!(countdown(0, 5), "Out now");
    }

    #[test]
    fn an_upcoming_id_carries_the_artist_page() {
        let now = local_midnight("2026-12-04").unwrap();
        let u = release(&album("SUPERNOVA", "2027-01-08"), now).unwrap();
        let card = card(&u, "UCartist");
        assert_eq!(card.browse_id.as_deref(), Some("upcoming:1|UCartist"));
        assert!(card.subtitle.starts_with("Album • Out "));
    }
}
