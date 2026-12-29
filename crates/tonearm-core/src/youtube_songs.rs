//! Songs found through YouTube's own search, for when YouTube Music's
//! leaves one out. A song released in the last day or so plays, and shows
//! in your history, before YouTube Music's search knows it or its album
//! page opens; YouTube's search has it already, as the artist's
//! auto-generated upload ("Provided to YouTube by ...").
//!
//! Only those uploads count, never other videos: each is the very song
//! YouTube Music plays, under the same video id.

use crate::innertube::model::{Item, Kind, Layout, Page, Shelf};
use crate::innertube::{kind_label, Client};
use crate::library_search::title_words as words;
use crate::search_results::{answers, asks_for, bare_copy, is_variant, popularity, TOP};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the auto-generated uploads' descriptions start with.
const PROVIDED: &str = "Provided to YouTube by";

/// The songs YouTube's search finds for `query`, in its order.
pub fn search(client: &Client, query: &str) -> Result<Vec<Item>, String> {
    let answer = client.post_youtube("search", serde_json::json!({ "query": query }))?;
    let mut found = Vec::new();
    collect(&answer, &mut found);
    Ok(found)
}

fn collect(v: &Value, found: &mut Vec<Item>) {
    match v {
        Value::Object(map) => {
            if let Some(item) = map.get("videoRenderer").and_then(song) {
                found.push(item);
            }
            for child in map.values() {
                collect(child, found);
            }
        }
        Value::Array(list) => list.iter().for_each(|child| collect(child, found)),
        _ => {}
    }
}

fn runs(v: &Value) -> String {
    match v.get("runs").and_then(Value::as_array) {
        Some(runs) => runs.iter().filter_map(|r| r["text"].as_str()).collect(),
        None => v["simpleText"].as_str().unwrap_or("").to_string(),
    }
}

/// A search result as a song, when it is an artist's auto-generated
/// upload.
fn song(v: &Value) -> Option<Item> {
    let video_id = v["videoId"].as_str()?;
    let snippet = v["detailedMetadataSnippets"].as_array().and_then(|s| s.first()).map(|s| runs(&s["snippetText"]));
    let label = v["channelThumbnailSupportedRenderers"]["channelThumbnailWithLinkRenderer"]["accessibility"]
        ["accessibilityData"]["label"]
        .as_str()
        .unwrap_or("");
    let topic = label.ends_with(" - Topic");
    let provided = snippet.as_deref().is_some_and(|s| s.trim_start().starts_with(PROVIDED));
    if !topic && !provided {
        return None;
    }
    let title = runs(&v["title"]);
    let owner = runs(&v["ownerText"]);
    let artist = owner.strip_suffix(" - Topic").unwrap_or(&owner).trim().to_string();
    let length = runs(&v["lengthText"]);
    if title.is_empty() || artist.is_empty() {
        return None;
    }
    let album = snippet.as_deref().and_then(|s| album_in(s, &title, &artist));
    let thumb = v["thumbnail"]["thumbnails"]
        .as_array()
        .and_then(|t| t.last())
        .and_then(|t| t["url"].as_str())
        .map(|u| u.split('?').next().unwrap_or(u).to_string())
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));
    // As YouTube Music writes a song: "Artist • 1.2M plays • Album • 3:07".
    // Its views are its plays, as YouTube Music counts them: "1.2M views".
    let plays = runs(&v["shortViewCountText"]).trim().strip_suffix(" views").map(|n| format!("{n} plays"));
    let subtitle = [Some(artist.as_str()), plays.as_deref(), album.as_deref(), Some(length.as_str()).filter(|l| !l.is_empty())]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" • ");
    Some(Item {
        kind: Kind::Song,
        title,
        subtitle,
        thumb,
        duration: length,
        video_id: Some(video_id.to_string()),
        artists: vec![(artist, owner_channel(v))],
        ..Item::default()
    })
}

/// The channel that uploaded result `v`: an artist's "- Topic" channel is
/// their page on YouTube Music, so the artist's name links to it.
fn owner_channel(v: &Value) -> Option<String> {
    v["ownerText"]["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"]
        .as_str()
        .filter(|id| id.starts_with("UC"))
        .map(str::to_string)
}

/// The Videos tab of a channel's YouTube page.
const VIDEOS_TAB: &str = "EgZ2aWRlb3PyBgQKAjoA";

/// A channel's newest videos from its YouTube page, as YouTube Music writes
/// a video ("Video • Artist • 2.7K views • 1:54"), with their wide covers.
/// For artists YouTube Music shows no videos for: a YouTuber's channel has
/// only "Fans might also like" there. Blocks.
pub fn channel_videos(client: &Client, channel_id: &str, artist: &str) -> Result<Vec<Item>, String> {
    let answer = client.post_youtube("browse", serde_json::json!({ "browseId": channel_id, "params": VIDEOS_TAB }))?;
    let mut lockups = Vec::new();
    find_all(&answer, "lockupViewModel", &mut lockups);
    let mut seen = HashSet::new();
    Ok(lockups
        .into_iter()
        .filter(|l| l["contentType"].as_str() == Some("LOCKUP_CONTENT_TYPE_VIDEO"))
        .filter_map(|l| channel_video(l, channel_id, artist))
        .filter(|i| seen.insert(i.video_id.clone()))
        .take(20)
        .collect())
}

/// YouTube's search filtered to channels.
const CHANNELS_ONLY: &str = "EgIQAg==";

/// The YouTube channel of an artist whose YouTube Music page is a separate
/// channel, as Jeff Guo's: the channel search's result with the very name
/// and subscriber count ("2.78K subscribers") the artist page shows, so a
/// namesake's channel is never taken. None when no result matches both.
pub fn own_channel(client: &Client, artist: &str, subscribers: &str, skip: &str) -> Option<String> {
    if artist.is_empty() || subscribers.is_empty() {
        return None;
    }
    let answer = client
        .post_youtube("search", serde_json::json!({ "query": artist, "params": CHANNELS_ONLY }))
        .ok()?;
    let mut channels = Vec::new();
    find_all(&answer, "channelRenderer", &mut channels);
    channels.into_iter().find_map(|c| {
        let id = c["channelId"].as_str()?;
        let named = runs(&c["title"]).trim().eq_ignore_ascii_case(artist.trim());
        let counted = [&c["subscriberCountText"], &c["videoCountText"]]
            .iter()
            .any(|t| runs(t).trim().eq_ignore_ascii_case(subscribers));
        (id != skip && named && counted).then(|| id.to_string())
    })
}

fn find_all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                out.push(found);
            }
            for child in map.values() {
                find_all(child, key, out);
            }
        }
        Value::Array(list) => list.iter().for_each(|child| find_all(child, key, out)),
        _ => {}
    }
}

fn channel_video(l: &Value, channel_id: &str, artist: &str) -> Option<Item> {
    let video_id = l["contentId"].as_str()?.to_string();
    let meta = &l["metadata"]["lockupMetadataViewModel"];
    let title = meta["title"]["content"].as_str()?.to_string();
    // "2.7K views", "2 months ago": the views only, as YouTube Music has.
    let mut parts = Vec::new();
    find_all(&meta["metadata"], "content", &mut parts);
    let views = parts.iter().filter_map(|p| p.as_str()).find(|p| p.ends_with(" views") || p.ends_with(" view"));
    let image = &l["contentImage"]["thumbnailViewModel"];
    let thumb = image["image"]["sources"]
        .as_array()
        .and_then(|s| s.last())
        .and_then(|s| s["url"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));
    // The length is the badge on the cover: "1:54".
    let mut badges = Vec::new();
    find_all(&image["overlays"], "thumbnailBadgeViewModel", &mut badges);
    let length = badges
        .iter()
        .filter_map(|b| b["text"].as_str())
        .find(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == ':'))
        .unwrap_or("")
        .to_string();
    let subtitle = [Some("Video"), Some(artist), views, Some(length.as_str()).filter(|l| !l.is_empty())]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" • ");
    Some(Item {
        kind: Kind::Song,
        title,
        subtitle,
        thumb,
        duration: length,
        video_id: Some(video_id),
        artists: vec![(artist.to_string(), Some(channel_id.to_string()))],
        ..Item::default()
    })
}

/// The album in an auto-generated upload's description, as search shows
/// it with its lines run together: "Provided to YouTube by Label Title ·
/// Artist Album ℗ ...".
fn album_in(snippet: &str, title: &str, artist: &str) -> Option<String> {
    let after_title = snippet.split_once(&format!("{title} · "))?.1;
    let before_p = after_title.split('℗').next()?;
    // The credited artists run on with " · " between them.
    let last = before_p.rsplit(" · ").next()?.trim();
    let album = last.strip_prefix(artist)?.trim();
    (!album.is_empty() && album.len() < 120 && !album.contains("...")).then(|| album.to_string())
}

/// Whether `query` names the song: every word of its title is in it, and
/// the title has a word at all. "2 much $ don toliver" names "2 MUCH $".
pub fn names(query: &str, item: &Item) -> bool {
    let asked: HashSet<String> = words(query).into_iter().collect();
    let title = words(&item.title);
    !title.is_empty() && title.iter().all(|w| asked.contains(w))
}

/// Adds the songs YouTube found that the query names and YouTube Music's
/// results leave out. On All (`tab` 0) one becomes the top result only
/// when YouTube Music found nothing called that and the query names its
/// artist as well; the rest follow YouTube Music's own songs. A short
/// search names many little-known songs ("blinding" names one called
/// "Blinding"), which took the top from the song meant. On Songs (`tab`
/// 1) those with everything searched for lead the list; the others, called
/// by only a word or two of it, as of a line of lyrics, end it.
pub fn join(page: &mut Page, found: Vec<Item>, query: &str, tab: usize) {
    // A song YouTube Music lists without its plays (as under its top
    // result) takes them from YouTube's copy of the same upload.
    for item in page.shelves.iter_mut().flat_map(|s| &mut s.items) {
        if item.subtitle.contains(" plays") || item.subtitle.contains(" views") {
            continue;
        }
        let plays = found
            .iter()
            .filter(|f| f.video_id.is_some() && f.video_id == item.video_id)
            .find_map(|f| f.subtitle.split(" • ").find(|p| p.ends_with(" plays")));
        if let Some(plays) = plays {
            item.subtitle = [item.subtitle.trim(), plays].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" • ");
        }
    }
    let present: HashSet<String> =
        page.shelves.iter().flat_map(|s| &s.items).filter_map(|i| i.video_id.clone()).collect();
    // Listed already from another upload, as the song on its album.
    let song = |i: &Item| (i.title.trim().to_lowercase(), i.artists.first().map(|a| a.0.trim().to_lowercase()));
    let listed: HashSet<_> = page.shelves.iter().flat_map(|s| &s.items).filter(|i| i.video_id.is_some()).map(song).collect();
    let mut seen = HashSet::new();
    let missing: Vec<Item> = found
        .into_iter()
        .filter(|i| (names(query, i) || asks_for(query, i)) && !listed.contains(&song(i)))
        .filter(|i| i.video_id.as_ref().is_some_and(|id| !present.contains(id) && seen.insert(id.clone())))
        .take(3)
        .collect();
    if missing.is_empty() {
        return;
    }
    match tab {
        0 => {
            let shelf = |title: &str, items: Vec<Item>| Shelf {
                title: title.to_string(),
                carousel: false,
                layout: Layout::default(),
                items,
                more: None,
            };
            let mut missing = missing;
            let found_here = page.shelves.iter().flat_map(|s| &s.items).any(|i| i.video_id.is_some() && names(query, i));
            let lead = if found_here { None } else { missing.iter().position(|i| asks_for(query, i)) };
            if !missing.is_empty() {
                let rest: Vec<Item> = missing.iter().enumerate().filter(|(n, _)| Some(*n) != lead).map(|(_, i)| i.clone()).collect();
                if !rest.is_empty() {
                    page.shelves.push(shelf("Songs", rest));
                }
            }
            if let Some(n) = lead {
                page.shelves.insert(0, shelf(TOP, vec![missing.remove(n)]));
            }
        }
        _ => match page.shelves.iter_mut().find(|s| !s.carousel) {
            Some(list) => {
                let (mut items, mut others): (Vec<Item>, Vec<Item>) = missing.into_iter().partition(|i| answers(query, i));
                items.iter_mut().chain(&mut others).for_each(as_listed);
                items.append(&mut list.items);
                items.append(&mut others);
                list.items = items;
            }
            None => {
                let mut items = missing;
                items.iter_mut().for_each(as_listed);
                page.shelves.insert(0, Shelf { title: String::new(), carousel: false, layout: Layout::default(), items, more: None });
            }
        },
    }
}

/// The page of the artist YouTube Music lists by exactly `name`, for a name
/// a song credits without a link. None when there is no such artist.
pub fn artist_named(client: &Client, name: &str) -> Result<Option<String>, String> {
    Ok(artists_named(client, name)?.into_iter().next().map(|(id, _)| id))
}

/// The picture of the artist called `name`: the one whose page is `id` where
/// that is known, as artists can share a name, else the first of that name.
pub fn artist_picture(client: &Client, name: &str, id: Option<&str>) -> Option<String> {
    artists_named(client, name).ok()?.into_iter().find(|(page, _)| id.is_none_or(|id| id == page)).map(|(_, thumb)| thumb)
}

/// The page and picture of each artist of exactly that name on the Artists
/// tab, in its order.
fn artists_named(client: &Client, name: &str) -> Result<Vec<(String, String)>, String> {
    type Found = Vec<(String, String)>;
    static KNOWN: std::sync::Mutex<Vec<(String, Found)>> = std::sync::Mutex::new(Vec::new());
    let key = name.trim().to_lowercase();
    if let Some((_, found)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return Ok(found.clone());
    }
    // A search that failed says nothing about the name, so it is not kept.
    let page = client.search_in(name, 4)?;
    let found: Found = page
        .shelves
        .iter()
        .flat_map(|s| &s.items)
        .filter(|i| i.kind == Kind::Artist && i.title.trim().eq_ignore_ascii_case(name.trim()))
        .filter_map(|i| Some((i.browse_id.clone()?, i.thumb.clone())))
        .collect();
    if let Ok(mut known) = KNOWN.lock() {
        known.truncate(199);
        known.push((key, found.clone()));
    }
    Ok(found)
}

/// The songs a search finds, for picking one.
pub fn songs(client: &Client, query: &str) -> Result<Vec<Item>, String> {
    let page = search_in(client, query, 1)?;
    Ok(page.shelves.into_iter().flat_map(|shelf| shelf.items).filter(|item| item.video_id.is_some()).collect())
}

/// One tab of search results, as `Client::search_in` gives it, with the
/// songs YouTube's own search finds that YouTube Music's leaves out, on
/// All and Songs. The searches run at once. Once YouTube Music's results are
/// here the rest has `EXTRAS` to add to them, and is done without when late.
pub fn search_in(client: &Client, query: &str, tab: usize) -> Result<Page, String> {
    if tab == 3 && client.signed_in() && !public_refused() {
        // YouTube Music hides some albums from accounts (`upcoming::browse`).
        let public = {
            let query = query.to_string();
            aside(move || public_search(&query, tab))
        };
        let own = client.search_in(query, tab)?;
        return Ok(match wait(&public, Instant::now() + EXTRAS).flatten() {
            Some(public) => with_own(public, own),
            None => own,
        });
    }
    if tab > 1 {
        return client.search_in(query, tab);
    }
    let ask = |tab| {
        let (client, query) = (client.clone(), query.to_string());
        aside(move || client.search_in(&query, tab).ok())
    };
    let found = {
        let (client, query) = (client.clone(), query.to_string());
        aside(move || search(&client, &query).ok())
    };
    let public = (client.signed_in() && !public_refused()).then(|| {
        let query = query.to_string();
        aside(move || public_search(&query, tab))
    });
    let all = (tab == 1).then(|| ask(0));
    let own = client.search_in(query, tab);
    let by = Instant::now() + EXTRAS;
    let public = public.and_then(|p| if own.is_ok() { wait(&p, by) } else { p.recv().ok() }).flatten();
    let page = match public {
        Some(public) => Ok(with_own(public, own.unwrap_or_default())),
        None => own,
    };
    let mut page = page?;
    let found = wait(&found, by).flatten();
    let all = all.and_then(|a| wait(&a, by)).flatten();
    // Each found song's uploader, its artist's link only where YouTube
    // Music's own copy gives none (`own_details`).
    let mut uploaders = std::collections::HashMap::new();
    if let Some(mut found) = found {
        for item in &mut found {
            if let (Some(id), Some(channel)) = (item.video_id.clone(), item.artists.first_mut().and_then(|a| a.1.take())) {
                uploaders.insert(id, channel);
            }
        }
        join(&mut page, found, query, tab);
    }
    match &all {
        Some(all) => own_details(&mut page, all),
        None => {
            let listed = page.clone();
            own_details(&mut page, &listed);
        }
    }
    for item in page.shelves.iter_mut().flat_map(|s| &mut s.items) {
        let channel = item.video_id.as_ref().and_then(|id| uploaders.get(id));
        if let (Some(channel), [(_, link @ None)]) = (channel, item.artists.as_mut_slice()) {
            *link = Some(channel.clone());
        }
    }
    let id = searched_artist(query, [Some(&page), all.as_ref()].into_iter().flatten());
    let song = id.and_then(|id| {
        // Their page has only their best known songs: any other is on Songs.
        let theirs = {
            let (client, query) = (client.clone(), query.to_string());
            aside(move || {
                artist_song(&client, &query, &id).or_else(|| match tab {
                    0 => client.search_in(&query, 1).ok().and_then(|songs| song_asked(&songs, &query)),
                    _ => None,
                })
            })
        };
        wait(&theirs, by).flatten().or_else(|| (tab == 1).then(|| song_asked(&page, query)).flatten())
    });
    if let Some(song) = song {
        lead_with(&mut page, song, tab);
    }
    if tab == 0 {
        let (client, mut full) = (client.clone(), page.clone());
        let full = aside(move || {
            full_copies(&client, &mut full);
            full
        });
        page = wait(&full, by).unwrap_or(page);
    }
    Ok(page)
}

/// How long what only adds to a search's results may keep them waiting.
pub(crate) const EXTRAS: Duration = Duration::from_millis(1200);

/// Does `work` on a thread of its own, which nobody has to wait for.
pub(crate) fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (done, answer) = channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    answer
}

/// Its answer, when it is there by `by`.
pub(crate) fn wait<T>(answer: &Receiver<T>, by: Instant) -> Option<T> {
    answer.recv_timeout(by.saturating_duration_since(Instant::now())).ok()
}

/// When Google last refused a signed out search. It takes a network that
/// searches a lot for a robot, and holds each search many seconds first.
static REFUSED: Mutex<Option<Instant>> = Mutex::new(None);
/// How long signed out searches are left out after that.
const REFUSED_FOR: Duration = Duration::from_secs(15 * 60);

fn public_refused() -> bool {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() < REFUSED_FOR)
}

fn is_refusal(error: &str) -> bool {
    error.ends_with("HTTP 403") || error.ends_with("HTTP 429")
}

/// The search as everyone gets it, signed out.
fn public_search(query: &str, tab: usize) -> Option<Page> {
    let answer = Client::public().search_in(query, tab);
    if answer.as_ref().is_err_and(|e| is_refusal(e)) {
        *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
    answer.ok()
}

/// The results everyone gets, with what only the account's `own` have after
/// them. An account's can come without plays and without the best known
/// recording, leaving nothing to tell a song from its covers by.
fn with_own(mut public: Page, own: Page) -> Page {
    if public.shelves.iter().all(|s| s.items.is_empty()) {
        return own;
    }
    let key = |i: &Item| i.video_id.clone().or_else(|| i.browse_id.clone()).or_else(|| i.playlist_id.clone());
    let mut listed: HashSet<_> = public.shelves.iter().flat_map(|s| &s.items).map(key).collect();
    for mut shelf in own.shelves {
        shelf.items.retain(|i| listed.insert(key(i)));
        if shelf.items.is_empty() {
            continue;
        }
        // The account's top result is one more result here.
        if shelf.title == TOP {
            shelf.title = String::new();
        }
        match public.shelves.iter_mut().find(|s| s.title == shelf.title && s.carousel == shelf.carousel) {
            Some(same) => same.items.append(&mut shelf.items),
            None => public.shelves.push(shelf),
        }
    }
    public
}

/// The page of the artist a search names in full, with words left over for
/// a song ("shooting stars bag raiders"), from the artists the results link.
fn searched_artist<'a>(query: &str, pages: impl Iterator<Item = &'a Page>) -> Option<String> {
    let asked: HashSet<String> = words(query).into_iter().collect();
    let mut best: Option<(usize, String)> = None;
    for item in pages.flat_map(|p| &p.shelves).flat_map(|s| &s.items) {
        let linked = item.artists.iter().filter_map(|(name, id)| Some((name.as_str(), id.clone()?)));
        let page = (item.kind == Kind::Artist).then(|| item.browse_id.clone()).flatten().map(|id| (item.title.as_str(), id));
        for (name, id) in linked.chain(page) {
            let name = words(name);
            let named = !name.is_empty() && name.iter().all(|w| asked.contains(w)) && name.len() < asked.len();
            if named && best.as_ref().is_none_or(|b| name.len() > b.0) {
                best = Some((name.len(), id));
            }
        }
    }
    best.map(|b| b.1)
}

/// The song the search names among the artist's top songs, as the artist's
/// page lists it: the copy with the most plays, its links and cover, which
/// search can leave out for a video or a lesser upload.
fn artist_song(client: &Client, query: &str, artist: &str) -> Option<Item> {
    song_asked(&client.browse(artist, None).ok()?, query)
}

/// The most played song of a page that has everything searched for in its
/// title and artists, its whole title among it: one spelt as typed before
/// any other, and no remake unless the search names one.
fn song_asked(page: &Page, query: &str) -> Option<Item> {
    page.shelves
        .iter()
        .filter(|s| !s.carousel)
        .flat_map(|s| &s.items)
        .filter(|i| i.video_id.is_some() && !crate::innertube::is_video(i) && !is_variant(&i.title, query))
        .filter(|i| names(query, i) && answers(query, i) || asks_for(query, i))
        .max_by_key(|i| (names(query, i), popularity(i)))
        .cloned()
}

/// Puts the artist's own copy of the song first: the top result on All (what
/// was there joins its group), the first row on Songs; other songs of the
/// same title by the same artist go, a video of it stays.
fn lead_with(page: &mut Page, song: Item, tab: usize) {
    let key = |i: &Item| (i.title.trim().to_lowercase(), i.artists.first().map(|a| a.0.trim().to_lowercase()));
    let same = key(&song);
    for shelf in page.shelves.iter_mut().filter(|s| tab != 0 || s.title != TOP) {
        shelf.items.retain(|i| i.video_id.is_none() || crate::innertube::is_video(i) || key(i) != same);
    }
    match tab {
        0 => match page.shelves.iter_mut().find(|s| s.title == TOP) {
            Some(top) => {
                top.items.retain(|i| crate::innertube::is_video(i) || key(i) != same);
                top.items.insert(0, song);
            }
            None => page.shelves.insert(0, Shelf { title: TOP.into(), items: vec![song], ..Shelf::default() }),
        },
        _ => {
            let mut song = song;
            as_listed(&mut song);
            match page.shelves.iter_mut().find(|s| !s.carousel) {
                Some(list) => list.items.insert(0, song),
                None => page.shelves.insert(0, Shelf { items: vec![song], ..Shelf::default() }),
            }
        }
    }
}

/// Songs found on YouTube, which link no artist, given YouTube Music's own
/// links and cover where `all` (its All results, which sometimes list a
/// song its Songs tab leaves out) has the same song: the same upload, or
/// the same title by the same artist. Else their artists' links, from
/// another song there by the same artist.
fn own_details(page: &mut Page, all: &Page) {
    let key = |i: &Item| (i.title.trim().to_lowercase(), i.artists.first().map(|a| a.0.trim().to_lowercase()));
    let own: Vec<&Item> = all.shelves.iter().flat_map(|s| &s.items).filter(|i| i.artists.iter().any(|a| a.1.is_some())).collect();
    for item in page.shelves.iter_mut().flat_map(|s| &mut s.items) {
        if item.video_id.is_none() || item.artists.iter().any(|a| a.1.is_some()) {
            continue;
        }
        let same = own.iter().find(|o| o.video_id == item.video_id).or_else(|| own.iter().find(|o| key(o) == key(item)));
        if let Some(own) = same {
            item.artists = own.artists.clone();
            if own.album.is_some() {
                item.album = own.album.clone();
            }
            if !own.thumb.is_empty() && !own.thumb.contains("i.ytimg.com/vi") {
                item.thumb = own.thumb.clone();
            }
            continue;
        }
        // Another song by the artist links them: "A Milli (Album Version
        // (Edited))" takes Lil Wayne's page from A Milli.
        for (name, id) in item.artists.iter_mut().filter(|a| a.1.is_none()) {
            let named = |a: &&(String, Option<String>)| a.1.is_some() && a.0.trim().eq_ignore_ascii_case(name.trim());
            *id = own.iter().flat_map(|o| &o.artists).find(named).and_then(|a| a.1.clone());
        }
    }
}

/// A found song's line as YouTube Music's Songs tab writes its own:
/// "Artist • Album • 41M plays", the length left to the row.
fn as_listed(item: &mut Item) {
    let parts: Vec<&str> = item.subtitle.split(" • ").filter(|p| !p.is_empty() && *p != item.duration).collect();
    let (plays, rest): (Vec<&str>, Vec<&str>) = parts.into_iter().partition(|p| p.ends_with(" plays"));
    item.subtitle = rest.into_iter().chain(plays).collect::<Vec<_>>().join(" • ");
}

/// Songs YouTube Music sent without their plays ("VOGUE" for the
/// listed "VOGUE (feat. Tame Impala & FKA Twigs)"), given them: swapped
/// for the full copy when a search of the song by name finds one, else
/// with the views YouTube's own search gives the same upload. YouTube
/// Music's answers vary from call to call, so both are asked. Four songs
/// at most, all at once.
fn full_copies(client: &Client, page: &mut Page) {
    let bare: Vec<(usize, usize, String)> = page
        .shelves
        .iter()
        .enumerate()
        .flat_map(|(s, shelf)| shelf.items.iter().enumerate().map(move |(n, i)| (s, n, i)))
        .filter_map(|(s, n, i)| {
            let artist = i.artists.first().map(|a| a.0.clone()).or_else(|| {
                i.subtitle.split(" • ").find(|p| !matches!(p.trim(), "" | "Song" | "Video")).map(str::to_string)
            })?;
            (kind_label(i) == "Song" && popularity(i) == 0 && !artist.trim().is_empty())
                .then(|| (s, n, format!("{} {}", i.title, artist.trim())))
        })
        .take(4)
        .collect();
    if bare.is_empty() {
        return;
    }
    let answers: Vec<(Option<Page>, Vec<Item>)> = std::thread::scope(|scope| {
        let runs: Vec<_> = bare
            .iter()
            .map(|(_, _, q)| {
                let music = scope.spawn(move || client.search_in(q, 1).ok());
                let youtube = scope.spawn(move || search(client, q).unwrap_or_default());
                (music, youtube)
            })
            .collect();
        runs.into_iter()
            .map(|(m, y)| (m.join().ok().flatten(), y.join().unwrap_or_default()))
            .collect()
    });
    for ((s, n, _), (music, youtube)) in bare.iter().zip(answers) {
        let item = &mut page.shelves[*s].items[*n];
        // The best known full copy either search found, then YouTube's
        // count for this very upload.
        let full = music
            .into_iter()
            .flat_map(|m| m.shelves)
            .flat_map(|sh| sh.items)
            .chain(youtube.iter().cloned())
            .filter(|f| bare_copy(item, f))
            .max_by_key(popularity);
        if let Some(mut full) = full {
            full.subtitle = full.subtitle.strip_prefix("Song • ").unwrap_or(&full.subtitle).to_string();
            // The square cover YouTube Music gave, not a video frame.
            if !item.thumb.is_empty() {
                full.thumb = std::mem::take(&mut item.thumb);
            }
            *item = full;
            continue;
        }
        let plays = youtube
            .iter()
            .filter(|f| f.video_id.is_some() && f.video_id == item.video_id)
            .find_map(|f| f.subtitle.split(" • ").find(|p| p.ends_with(" plays")).map(str::to_string));
        if let Some(plays) = plays {
            item.subtitle = [item.subtitle.trim(), plays.as_str()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" • ");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str) -> Item {
        Item { title: title.into(), video_id: Some(title.into()), kind: Kind::Song, ..Item::default() }
    }

    /// Live: Jeff Guo's YouTube Music artist page shows his own YouTube
    /// channel's videos. Run with --ignored.
    #[test]
    fn what_only_adds_to_a_search_never_holds_it_up() {
        let from = Instant::now();
        let late = aside(|| std::thread::sleep(Duration::from_secs(5)));
        assert_eq!(wait(&late, from + Duration::from_millis(50)), None);
        assert!(from.elapsed() < Duration::from_secs(2));
        // One already here counts, however late it is asked for.
        let here = aside(|| 7);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(wait(&here, from), Some(7));
        assert!(is_refusal("YouTube Music answered with HTTP 403"));
        assert!(!is_refusal("Network error: timed out"));
    }

    #[test]
    #[ignore]
    fn an_artist_page_finds_the_artists_own_channel() {
        let client = Client::new();
        let page = crate::upcoming::browse(&client, "UC7z3PrZej3PCnpNeNvainbA", None).unwrap();
        let header = page.header.as_ref().unwrap();
        println!("meta {:?} byline {:?} label {:?}", header.meta, header.byline, header.label);
        for s in &page.shelves {
            println!("shelf {} {:?} {}", s.title, s.layout, s.items.len());
        }
        assert!(page.shelves.iter().any(|s| s.title == "Videos" && !s.items.is_empty()));
    }

    #[test]
    fn a_channels_video_reads_as_youtube_music_writes_one() {
        // Cut down from a YouTube channel's Videos tab.
        let lockup = serde_json::json!({
            "contentId": "dojvk4kzhmM",
            "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
            "metadata": {"lockupMetadataViewModel": {
                "title": {"content": "Corporate PTSD x Victory Lap"},
                "metadata": {"contentMetadataViewModel": {"metadataRows": [{"metadataParts": [
                    {"text": {"content": "2.7K views"}}, {"text": {"content": "2 months ago"}}
                ]}]}}
            }},
            "contentImage": {"thumbnailViewModel": {
                "image": {"sources": [{"url": "https://i.ytimg.com/vi/dojvk4kzhmM/hq720.jpg?a", "width": 360},
                                      {"url": "https://i.ytimg.com/vi/dojvk4kzhmM/hq720.jpg?b", "width": 720}]},
                "overlays": [{"thumbnailBottomOverlayViewModel": {"badges": [
                    {"thumbnailBadgeViewModel": {"text": "1:54"}}
                ]}}]
            }}
        });
        let video = channel_video(&lockup, "UCx", "Jeff Guo").unwrap();
        assert_eq!(video.video_id.as_deref(), Some("dojvk4kzhmM"));
        assert_eq!(video.subtitle, "Video • Jeff Guo • 2.7K views • 1:54");
        assert_eq!(video.duration, "1:54");
        assert!(video.thumb.ends_with("?b"));
        assert!(crate::innertube::is_video(&video));
    }

    #[test]
    fn an_accounts_results_follow_everyones() {
        let shelf = |title: &str, items: &[&str]| Shelf { title: title.into(), items: items.iter().map(|t| item(t)).collect(), ..Shelf::default() };
        let page = |shelves: Vec<Shelf>| Page { shelves, ..Page::default() };
        let titles = |p: &Page| p.shelves.iter().map(|s| (s.title.clone(), s.items.iter().map(|i| i.title.clone()).collect::<Vec<_>>())).collect::<Vec<_>>();
        let own = || page(vec![shelf(TOP, &["A cover"]), shelf("Songs", &["The song", "My upload"])]);
        let all = with_own(page(vec![shelf(TOP, &["The song"]), shelf("Songs", &["Another"])]), own());
        assert_eq!(
            titles(&all),
            [
                (TOP.to_string(), vec!["The song".to_string()]),
                ("Songs".into(), vec!["Another".into(), "My upload".into()]),
                (String::new(), vec!["A cover".into()]),
            ]
        );
        assert_eq!(titles(&with_own(Page::default(), own())), titles(&own()));
    }

    #[test]
    fn a_song_is_named_by_every_word_of_its_title() {
        assert!(names("2 much $ don toliver", &item("2 MUCH $")));
        assert!(names("Don Toliver 2 MUCH", &item("2 MUCH $ (Official Audio)")));
        assert!(!names("don toliver", &item("2 MUCH $")));
        assert!(!names("anything", &item("$")));
    }

    #[test]
    fn the_album_comes_from_the_description() {
        let snippet = "Provided to YouTube by CactusJack/Donnway/ATL 2 MUCH $ · Don Toliver NITROUS ℗ Cactus Jack";
        assert_eq!(album_in(snippet, "2 MUCH $", "Don Toliver").as_deref(), Some("NITROUS"));
        let two = "Provided to YouTube by X Song · Yeat · Don Toliver Album Name ℗ 2026";
        assert_eq!(album_in(two, "Song", "Don Toliver").as_deref(), Some("Album Name"));
    }

    #[test]
    fn a_missing_song_becomes_the_top_result() {
        let mut page = Page {
            shelves: vec![Shelf { title: TOP.into(), items: vec![item("2TONE")], ..Shelf::default() }],
            ..Page::default()
        };
        let mut missing = item("2 MUCH $");
        missing.artists = vec![("Don Toliver".into(), None)];
        join(&mut page, vec![missing, item("2TONE")], "2 much $ don toliver", 0);
        assert_eq!(page.shelves[0].title, TOP);
        assert_eq!(page.shelves[0].items[0].title, "2 MUCH $");
        // Already there: not added twice.
        assert_eq!(page.shelves.iter().flat_map(|s| &s.items).filter(|i| i.title == "2TONE").count(), 1);
    }

    #[test]
    fn a_short_search_keeps_youtube_musics_top_result() {
        let mut page = Page {
            shelves: vec![Shelf { title: TOP.into(), items: vec![item("Blinding Lights")], ..Shelf::default() }],
            ..Page::default()
        };
        let mut little_known = item("Blinding");
        little_known.artists = vec![("Someone".into(), None)];
        join(&mut page, vec![little_known], "blinding", 0);
        assert_eq!(page.shelves[0].items[0].title, "Blinding Lights");
        // Listed after YouTube Music's songs instead.
        assert_eq!(page.shelves.last().unwrap().items[0].title, "Blinding");
    }

    #[test]
    fn a_song_named_by_a_word_of_the_lyrics_does_not_lead() {
        for tab in [0, 1] {
            let mut page = Page {
                shelves: vec![Shelf { items: vec![item("Blinding Lights")], ..Shelf::default() }],
                ..Page::default()
            };
            join(&mut page, vec![item("Call")], "ive been trying to call", tab);
            let titles: Vec<&str> = page.shelves.iter().flat_map(|s| &s.items).map(|i| i.title.as_str()).collect();
            assert_eq!(titles, ["Blinding Lights", "Call"]);
        }
    }

    #[test]
    fn the_song_asked_for_is_no_remake_of_it() {
        let by = |title: &str, plays: &str| Item {
            artists: vec![("Beyoncé".into(), None)],
            subtitle: format!("Beyoncé • {plays} plays"),
            ..item(title)
        };
        let songs = Page {
            shelves: vec![Shelf { items: vec![by("Halo (Remix)", "2B"), by("Halo", "900M")], ..Shelf::default() }],
            ..Page::default()
        };
        let asked = |query: &str| song_asked(&songs, query).map(|i| i.title);
        assert_eq!(asked("halo beyonce").as_deref(), Some("Halo"));
        assert_eq!(asked("halo remix beyonce").as_deref(), Some("Halo (Remix)"));
    }

    #[test]
    fn a_found_song_links_its_artist_from_another_of_their_songs() {
        let mut found = item("A Milli (Album Version (Edited))");
        found.artists = vec![("Lil Wayne".into(), None), ("Someone".into(), None)];
        let mut own = item("A Milli");
        own.artists = vec![("Lil Wayne".into(), Some("UCwayne".into()))];
        let mut page = Page { shelves: vec![Shelf { items: vec![found], ..Shelf::default() }], ..Page::default() };
        let all = Page { shelves: vec![Shelf { items: vec![own], ..Shelf::default() }], ..Page::default() };
        own_details(&mut page, &all);
        let artists = &page.shelves[0].items[0].artists;
        assert_eq!(artists[0].1.as_deref(), Some("UCwayne"));
        assert_eq!(artists[1].1, None);
        // Not the same song: its own cover and title stay.
        assert_eq!(page.shelves[0].items[0].title, "A Milli (Album Version (Edited))");
    }

    #[test]
    fn a_search_naming_the_artist_leads_with_their_own_copy() {
        let by = |title: &str, artist: &str, id: Option<&str>| Item {
            artists: vec![(artist.into(), id.map(str::to_string))],
            subtitle: format!("{artist} • 41M plays"),
            ..item(title)
        };
        let mut video = by("Shooting Stars", "Bag Raiders", Some("UCbag"));
        video.subtitle = "Video • Bag Raiders • 1M views".into();
        let found = by("Shooting Stars", "Bag Raiders", None);
        let mut page = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![video], ..Shelf::default() },
                Shelf { title: "Songs".into(), items: vec![found, by("Shooting Stars", "Jack Ingram", None)], ..Shelf::default() },
            ],
            ..Page::default()
        };
        assert_eq!(searched_artist("shooting stars bag raiders", [&page].into_iter()).as_deref(), Some("UCbag"));
        // The artist's name alone leaves no song to look for.
        assert_eq!(searched_artist("bag raiders", [&page].into_iter()), None);
        let mut own = by("Shooting Stars", "Bag Raiders", Some("UCbag"));
        own.subtitle = "Bag Raiders • 288M plays".into();
        lead_with(&mut page, own, 0);
        let top: Vec<&str> = page.shelves[0].items.iter().map(|i| i.subtitle.as_str()).collect();
        assert_eq!(top, ["Bag Raiders • 288M plays", "Video • Bag Raiders • 1M views"]);
        // The lesser copy goes; another artist's song of that name stays.
        let songs: Vec<&str> = page.shelves[1].items.iter().map(|i| i.artists[0].0.as_str()).collect();
        assert_eq!(songs, ["Jack Ingram"]);
    }

    #[test]
    fn a_found_song_on_the_songs_tab_reads_and_looks_as_the_rest() {
        let mut page = Page {
            shelves: vec![Shelf { items: vec![item("Tonight")], ..Shelf::default() }],
            ..Page::default()
        };
        let mut found = item("Shooting Stars");
        found.artists = vec![("Bag Raiders".into(), None)];
        found.subtitle = "Bag Raiders • 41M plays • Shooting Stars • 3:48".into();
        found.duration = "3:48".into();
        found.thumb = "https://i.ytimg.com/vi/feA64wXhbjo/hq720.jpg".into();
        join(&mut page, vec![found], "shooting stars bag raiders", 1);
        let first = &page.shelves[0].items[0];
        assert_eq!(first.subtitle, "Bag Raiders • Shooting Stars • 41M plays");
        assert_eq!(first.duration, "3:48");
        // A square cover, as the songs around it.
        assert!(!crate::innertube::wide_art(first));
        // A video's frame stays wide.
        let video = Item { subtitle: "Bag Raiders".into(), ..first.clone() };
        assert!(crate::innertube::wide_art(&video));
        // All lists the same upload with its links and cover: taken.
        let mut own = first.clone();
        own.artists = vec![("Bag Raiders".into(), Some("UCbag".into()))];
        own.album = Some(("Shooting Stars".into(), "MPREb".into()));
        own.thumb = "https://lh3.googleusercontent.com/cover".into();
        let all = Page { shelves: vec![Shelf { items: vec![own], ..Shelf::default() }], ..Page::default() };
        own_details(&mut page, &all);
        let first = &page.shelves[0].items[0];
        assert_eq!(first.artists[0].1.as_deref(), Some("UCbag"));
        assert_eq!(first.album.as_ref().map(|a| a.1.as_str()), Some("MPREb"));
        assert_eq!(first.thumb, "https://lh3.googleusercontent.com/cover");
        assert_eq!(first.subtitle, "Bag Raiders • Shooting Stars • 41M plays");
    }
}
