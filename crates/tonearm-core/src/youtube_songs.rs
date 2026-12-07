//! Songs found through YouTube's own search, for when YouTube Music's
//! leaves one out. A song released in the last day or so plays, and shows
//! in your history, before YouTube Music's search knows it or its album
//! page opens; YouTube's search has it already, as the artist's
//! auto-generated upload ("Provided to YouTube by ...").
//!
//! Only those uploads count, never other videos: each is the very song
//! YouTube Music plays, under the same video id.

use crate::innertube::model::{Item, Kind, Layout, Page, Shelf};
use crate::innertube::Client;
use crate::search_results::TOP;
use serde_json::Value;
use std::collections::HashSet;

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
    // As YouTube Music's Songs tab writes a song: "Artist • Album • 3:07".
    let subtitle = [Some(artist.as_str()), album.as_deref(), Some(length.as_str()).filter(|l| !l.is_empty())]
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
        artists: vec![(artist, None)],
        ..Item::default()
    })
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

/// A word list for comparing: lowercase letters and digits only, with any
/// bracketed part of a title left off.
fn words(s: &str) -> Vec<String> {
    let bare: String = {
        let mut depth = 0;
        s.chars()
            .filter(|&c| {
                match c {
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth = (depth - 1).max(0),
                    _ => return depth == 0,
                }
                false
            })
            .collect()
    };
    bare.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `query` names the song: every word of its title is in it, and
/// the title has a word at all. "2 much $ don toliver" names "2 MUCH $".
pub fn names(query: &str, item: &Item) -> bool {
    let asked: HashSet<String> = words(query).into_iter().collect();
    let title = words(&item.title);
    !title.is_empty() && title.iter().all(|w| asked.contains(w))
}

/// Adds the songs YouTube found that the query names and YouTube Music's
/// results leave out: on All (`tab` 0) the first of them becomes the top
/// result, on Songs (`tab` 1) they lead the list.
pub fn join(page: &mut Page, found: Vec<Item>, query: &str, tab: usize) {
    let present: HashSet<String> =
        page.shelves.iter().flat_map(|s| &s.items).filter_map(|i| i.video_id.clone()).collect();
    let mut seen = HashSet::new();
    let missing: Vec<Item> = found
        .into_iter()
        .filter(|i| names(query, i))
        .filter(|i| i.video_id.as_ref().is_some_and(|id| !present.contains(id) && seen.insert(id.clone())))
        .take(3)
        .collect();
    if missing.is_empty() {
        return;
    }
    match tab {
        0 => {
            let mut missing = missing.into_iter();
            let top = missing.next().into_iter().collect();
            let shelf = |title: &str, items: Vec<Item>| Shelf {
                title: title.to_string(),
                carousel: false,
                layout: Layout::default(),
                items,
                more: None,
            };
            let rest: Vec<Item> = missing.collect();
            if !rest.is_empty() {
                page.shelves.insert(0, shelf("Songs", rest));
            }
            page.shelves.insert(0, shelf(TOP, top));
        }
        _ => match page.shelves.iter_mut().find(|s| !s.carousel) {
            Some(list) => {
                let mut items = missing;
                items.append(&mut list.items);
                list.items = items;
            }
            None => page.shelves.insert(
                0,
                Shelf { title: String::new(), carousel: false, layout: Layout::default(), items: missing, more: None },
            ),
        },
    }
}

/// One tab of search results, as `Client::search_in` gives it, with the
/// songs YouTube's own search finds that YouTube Music's leaves out, on
/// All and Songs. The two searches run at once; YouTube's failing leaves
/// YouTube Music's results as they are.
pub fn search_in(client: &Client, query: &str, tab: usize) -> Result<Page, String> {
    if tab > 1 {
        return client.search_in(query, tab);
    }
    let (page, found) = std::thread::scope(|scope| {
        let found = scope.spawn(|| search(client, query));
        let page = client.search_in(query, tab);
        (page, found.join().ok().and_then(Result::ok))
    });
    let mut page = page?;
    if let Some(found) = found {
        join(&mut page, found, query, tab);
    }
    Ok(page)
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
        join(&mut page, vec![item("2 MUCH $"), item("2TONE")], "2 much $ don toliver", 0);
        assert_eq!(page.shelves[0].title, TOP);
        assert_eq!(page.shelves[0].items[0].title, "2 MUCH $");
        // Already there: not added twice.
        assert_eq!(page.shelves.iter().flat_map(|s| &s.items).filter(|i| i.title == "2TONE").count(), 1);
    }
}
