//! A music video played as its song, when the video wouldn't show anyway.
//!
//! The song has the album's cover and the album's details, so when
//! Settings > Music videos keep the video from showing (Off, or Wi-Fi only
//! on a metered connection), both apps play the song in the video's place.
//! YouTube Music doesn't send Tonearm its own song/video pairing, so the
//! song is found by search, and taken only when it is surely the same
//! recording: the same title once "Official Video" and the like are gone,
//! the same artist, and a length within a few seconds. Anything less sure
//! plays the video as it is.
//!
//! An upload YouTube no longer has is played as another of the same song,
//! found the same way.

use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::settings;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// How far apart, in seconds, the video's and the song's lengths may be.
pub const LENGTH_SLACK: f32 = 3.0;

/// Whether two lengths, in seconds, are one recording's: both known, and
/// within `LENGTH_SLACK`.
pub fn same_length(a: f32, b: f32) -> bool {
    a > 0.0 && b > 0.0 && (a - b).abs() <= LENGTH_SLACK
}

/// Whether the connection is paid by the amount, as the app last said.
static METERED: AtomicBool = AtomicBool::new(false);

/// What each video was found to be: Some(song), or None for a video with
/// no sure song. Only answers that came back are kept.
fn cache() -> &'static Mutex<HashMap<String, Option<Item>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Item>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The app says whether its connection is metered: a phone's mobile data,
/// or a Wi-Fi Windows marks as metered.
pub fn set_metered(metered: bool) {
    METERED.store(metered, Ordering::SeqCst);
}

/// Whether the connection is metered, as the app last said.
pub fn metered() -> bool {
    METERED.load(Ordering::SeqCst)
}

/// Whether a music video would show now, as Settings say on this
/// connection.
pub fn videos_show() -> bool {
    settings::videos_now(settings::videos(), METERED.load(Ordering::SeqCst))
}

/// The song to play in place of `item` when it is a music video that
/// wouldn't show now. None to play it as it is. Blocks on the network the
/// first time a video is asked about.
pub fn instead_of(client: &Client, item: &Item) -> Option<Item> {
    let id = item.video_id.as_deref()?;
    if !crate::innertube::is_video(item) || videos_show() {
        return None;
    }
    if let Some(known) = known(id) {
        return known;
    }
    // A failed lookup counts as no song, so it isn't tried over and over.
    let found = client.song_version(item).unwrap_or(None);
    cache().lock().unwrap().insert(id.to_string(), found.clone());
    found
}

/// The uploads YouTube no longer has, and the one to play for each: None
/// for no sure one.
fn gone() -> &'static Mutex<HashMap<String, Option<Item>>> {
    static GONE: OnceLock<Mutex<HashMap<String, Option<Item>>>> = OnceLock::new();
    GONE.get_or_init(Default::default)
}

/// The upload to play in place of `item`, whose stream was refused with
/// `message`: another of the same song when that one is gone. Never one
/// found gone itself. Blocks on the network the first time.
pub fn in_place_of_gone(client: &Client, item: &Item, message: &str) -> Option<Item> {
    let id = item.video_id.as_deref()?;
    if !crate::innertube::player::is_gone(message) {
        return None;
    }
    let asked = gone().lock().unwrap().get(id).cloned();
    let found = asked.unwrap_or_else(|| client.song_version(item).unwrap_or(None));
    let mut gone = gone().lock().unwrap();
    gone.insert(id.to_string(), found.clone());
    let found = found.filter(|f| f.video_id.as_ref().is_some_and(|other| !gone.contains_key(other)));
    eprintln!("song {id} is gone: {}", found.as_ref().and_then(|f| f.video_id.as_deref()).unwrap_or("no other upload"));
    found
}

/// How far apart, in seconds, a song's and its music video's lengths may be
/// for the Song/Video switch: a video can open or end with a scene.
pub const VIDEO_SLACK: f32 = 75.0;

/// What each song's music video was found to be, as `cache` for videos.
fn videos() -> &'static Mutex<HashMap<String, Option<Item>>> {
    static VIDEOS: OnceLock<Mutex<HashMap<String, Option<Item>>>> = OnceLock::new();
    VIDEOS.get_or_init(Default::default)
}

/// The other version of `item`, for the Song/Video switch on Now playing,
/// as YouTube Music's app has it: a music video's song, or a song's music
/// video, each taken only when surely the same recording. None when there
/// is none that sure. Blocks on the network the first time an item is
/// asked about; each pair found is kept both ways, so switching back finds
/// the first again.
pub fn counterpart(client: &Client, item: &Item) -> Option<Item> {
    let id = item.video_id.as_deref()?;
    if let Some(known) = known_counterpart(item) {
        return known;
    }
    let video = crate::innertube::wide_art(item);
    // A failed lookup counts as none, so it isn't tried over and over.
    let found = if video { client.song_version(item) } else { client.video_version(item) }.unwrap_or(None);
    let (mine, theirs) = if video { (cache(), videos()) } else { (videos(), cache()) };
    mine.lock().unwrap().insert(id.to_string(), found.clone());
    if let Some(other) = found.as_ref().and_then(|f| f.video_id.clone()) {
        theirs.lock().unwrap().insert(other, Some(item.clone()));
    }
    found
}

/// The other version of `item`, if it has been asked about: Some(other) or
/// None. No network.
pub fn known_counterpart(item: &Item) -> Option<Option<Item>> {
    let id = item.video_id.as_deref()?;
    let kept = if crate::innertube::wide_art(item) { cache() } else { videos() };
    kept.lock().unwrap().get(id).cloned()
}

/// What a video was found to be, if it has been asked about: Some(song) or
/// None. No network.
pub fn known(video_id: &str) -> Option<Option<Item>> {
    cache().lock().unwrap().get(video_id).cloned()
}

/// The albums found for songs that came without one, by video id: None
/// for one that has no album to find. Only answers that came back are kept.
fn albums() -> &'static Mutex<HashMap<String, Option<(String, String)>>> {
    static ALBUMS: OnceLock<Mutex<HashMap<String, Option<(String, String)>>>> = OnceLock::new();
    ALBUMS.get_or_init(Default::default)
}

/// The album `album_of` found for `item`, if it has been asked: None before
/// that. No network.
pub fn known_album(item: &Item) -> Option<Option<(String, String)>> {
    match &item.album {
        Some(album) => Some(Some(album.clone())),
        None => albums().lock().unwrap().get(item.video_id.as_deref()?).cloned(),
    }
}

/// The album (name, browse id) of a song that came without one. Search
/// rows and Home's cards name no album ("Song • Wisp • 3:48"), but the
/// up-next list YouTube Music gives for a song has it, the song first
/// ("Wisp • If Not Winter • 2025"). A music video has none of its own, so
/// its song is found as `instead_of` finds it, and that song's album
/// taken. Blocks on the network the first time a song is asked about.
pub fn album_of(client: &Client, item: &Item) -> Option<(String, String)> {
    if item.album.is_some() {
        return item.album.clone();
    }
    let id = item.video_id.as_deref()?;
    if let Some(known) = albums().lock().unwrap().get(id) {
        return known.clone();
    }
    let in_up_next = |id: &str| -> Result<Option<(String, String)>, String> {
        let (items, _) = client.queue(Some(id), None)?;
        Ok(items.into_iter().find(|i| i.video_id.as_deref() == Some(id)).and_then(|i| i.album))
    };
    let mut found = in_up_next(id);
    if matches!(found, Ok(None)) && crate::innertube::is_video(item) {
        let song = match known(id) {
            Some(song) => Ok(song),
            None => client.song_version(item).inspect(|song| {
                cache().lock().unwrap().insert(id.to_string(), song.clone());
            }),
        };
        found = song.and_then(|song| match song {
            Some(song) if song.album.is_some() => Ok(song.album),
            Some(Item { video_id: Some(song_id), .. }) => in_up_next(&song_id),
            _ => Ok(None),
        });
    }
    // A failed lookup is tried again next time; an answer is kept.
    let found = found.ok()?;
    albums().lock().unwrap().insert(id.to_string(), found.clone());
    found
}

/// Words in brackets that only describe the upload, not the recording.
const NOISE: [&str; 13] = [
    "official", "video", "lyric", "audio", "visualizer", "visualiser", "hd", "4k", "mv", "m/v", "clip", "hq", "explicit",
];

/// Whether an upload's title says it is the song over a still picture
/// ("Audio", "Lyric Video", "Visualizer"), not a music video.
pub fn is_still_upload(title: &str) -> bool {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "audio" | "lyric" | "lyrics" | "visualizer" | "visualiser"))
}

/// A title as both a video and its song would have it: brackets that only
/// describe the upload and any "feat." part gone, a leading "Artist - "
/// gone, in lower case with only letters, digits and single spaces.
pub fn clean_title(title: &str, artist: &str) -> String {
    let mut kept = String::new();
    let mut rest = title;
    // Bracketed parts: dropped when they are noise or a featuring credit.
    while let Some(open) = rest.find(['(', '[']) {
        let close_char = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(close) = rest[open..].find(close_char).map(|c| open + c) else { break };
        kept.push_str(&rest[..open]);
        let inside = rest[open + 1..close].to_lowercase();
        let words: Vec<&str> = inside.split(|c: char| !c.is_alphanumeric() && c != '/').filter(|w| !w.is_empty()).collect();
        let noise = words.iter().any(|w| NOISE.contains(w));
        let featuring = words.first().is_some_and(|w| matches!(*w, "feat" | "ft" | "featuring" | "with"));
        if !noise && !featuring {
            kept.push_str(&rest[open..=close]);
        }
        rest = &rest[close + 1..];
    }
    kept.push_str(rest);
    let mut text = kept.to_lowercase();
    // "Artist - Title", as video uploads name themselves.
    if let Some((before, after)) = text.split_once(" - ") {
        if artist_names(artist).iter().any(|a| normal(before) == *a || normal(before).contains(a.as_str())) {
            text = after.to_string();
        }
    }
    // A featuring credit outside brackets runs to the end.
    for mark in [" feat. ", " ft. ", " feat ", " ft ", " featuring "] {
        if let Some(at) = text.find(mark) {
            text.truncate(at);
        }
    }
    // A " - Official Video" style tail.
    if let Some((before, after)) = text.rsplit_once(" - ") {
        if after.split_whitespace().any(|w| NOISE.contains(&w)) {
            text = before.to_string();
        }
    }
    normal(&text)
}

/// Lower case, letters and digits only, single spaces.
fn normal(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Each name in an artist credit such as "Luis Fonsi & Daddy Yankee".
fn artist_names(credit: &str) -> Vec<String> {
    let mut text = credit.to_lowercase();
    for mark in [" & ", ", ", " x ", " and ", " feat. ", " ft. ", " with ", ";", " / "] {
        text = text.replace(mark, "|");
    }
    text.split('|').map(normal).filter(|n| !n.is_empty()).collect()
}

/// Whether a video's title and a song's title name the same song.
pub fn same_title(video_title: &str, artist: &str, song_title: &str) -> bool {
    let video = clean_title(video_title, artist);
    !video.is_empty() && video == clean_title(song_title, artist)
}

/// Words in brackets that only name an edition of the same recording: a
/// file tagged "Mango Tree" is YouTube Music's "Mango Tree (US Version)".
/// "Live", "acoustic", "remix" and the like aren't here: they're other
/// recordings.
const EDITION: [&str; 16] = [
    "us", "uk", "version", "album", "single", "original", "remaster", "remastered", "deluxe", "edition", "bonus",
    "track", "mono", "stereo", "clean", "expanded",
];

/// A title with its edition-only brackets gone and "&" read as "and", for
/// matching a file's tags to a song.
pub(crate) fn edition_free(title: &str, artist: &str) -> String {
    let mut kept = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close_char = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(close) = rest[open..].find(close_char).map(|c| open + c) else { break };
        kept.push_str(&rest[..open]);
        let inside = rest[open + 1..close].to_lowercase();
        let words: Vec<&str> = inside.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        // A year counts as an edition too: "(2011 Remaster)".
        let edition = !words.is_empty() && words.iter().all(|w| EDITION.contains(w) || (w.len() == 4 && w.chars().all(|c| c.is_ascii_digit())));
        if !edition {
            kept.push_str(&rest[open..=close]);
        }
        rest = &rest[close + 1..];
    }
    kept.push_str(rest);
    // " - 2011 Remaster" style tails.
    if let Some((before, after)) = kept.rsplit_once(" - ") {
        let words: Vec<String> = after.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
        if !words.is_empty() && words.iter().all(|w| EDITION.contains(&w.as_str()) || (w.len() == 4 && w.chars().all(|c| c.is_ascii_digit()))) {
            kept = before.to_string();
        }
    }
    clean_title(&kept.replace('&', " and "), artist)
}

/// Whether a file's title and a song's name the same recording, allowing
/// for edition labels and "&" against "and" (`same_title` and more).
pub fn same_file_title(file_title: &str, artist: &str, song_title: &str) -> bool {
    if same_title(file_title, artist, song_title) {
        return true;
    }
    let file = edition_free(file_title, artist);
    !file.is_empty() && file == edition_free(song_title, artist)
}

/// Whether the video's artist credit and the song's share their first
/// name: the video's lead artist is among the song's, or the other way.
pub fn same_artist(video_artist: &str, song_artist: &str) -> bool {
    let (video, song) = (artist_names(video_artist), artist_names(song_artist));
    match (video.first(), song.first()) {
        (Some(v), Some(s)) => song.contains(v) || video.contains(s),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "asks YouTube Music"]
    fn a_gone_upload_plays_as_the_one_there_is() {
        const GONE: &str = "This song isn't available on YouTube.";
        let item = Item {
            title: "2 MUCH $ (feat. THE-DREAM)".into(),
            subtitle: "Don Toliver & THE-DREAM".into(),
            duration: "3:06".into(),
            video_id: Some("36eSrl5HO6k".into()),
            ..Item::default()
        };
        let client = Client::new();
        assert!(in_place_of_gone(&client, &item, "Can't reach YouTube. Check your internet connection.").is_none());
        let other = in_place_of_gone(&client, &item, GONE).expect("no other upload");
        assert_eq!(other.video_id.as_deref(), Some("gkAjgpJi1_U"));
        // Were that one gone too, it isn't sent back to the first.
        assert!(in_place_of_gone(&client, &other, GONE).is_none_or(|i| i.video_id.as_deref() != Some("36eSrl5HO6k")));
    }

    #[test]
    fn a_file_matches_its_song_across_edition_labels() {
        let a = "Angus & Julia Stone";
        assert!(same_file_title("Mango Tree", a, "Mango Tree (US Version)"));
        assert!(same_file_title("Johnny and June", a, "Johnny & June"));
        assert!(same_file_title("Heart Full of Wine", a, "Heart Full Of Wine"));
        assert!(same_file_title("Everlong", "Foo Fighters", "Everlong (2011 Remaster)"));
        assert!(same_file_title("Everlong - Remastered", "Foo Fighters", "Everlong"));
        // Another recording stays another recording.
        assert!(!same_file_title("Everlong", "Foo Fighters", "Everlong (Acoustic)"));
        assert!(!same_file_title("Everlong", "Foo Fighters", "Everlong (Live)"));
        assert!(!same_file_title("Johnny and June", a, "Johnny & June (Angus' Version Of Hollywood)"));
        // Tags list artists with semicolons.
        assert!(same_artist("Ariana Grande; Big Sean", "Ariana Grande"));
        assert!(same_artist("Ariana Grande; Big Sean", "Ariana Grande & Big Sean"));
    }

    #[test]
    fn audio_and_lyric_uploads_are_not_music_videos() {
        assert!(is_still_upload("Wisp - Guide Light (Official Audio)"));
        assert!(is_still_upload("Song [Lyric Video]"));
        assert!(is_still_upload("Song (Visualizer)"));
        assert!(!is_still_upload("Wisp - Guide Light (Official Video)"));
        assert!(!is_still_upload("Audioslave"));
    }

    #[test]
    fn titles_lose_what_only_describes_the_upload() {
        let a = "Rick Astley";
        assert_eq!(clean_title("Rick Astley - Never Gonna Give You Up (Official Music Video)", a), "never gonna give you up");
        assert_eq!(clean_title("Never Gonna Give You Up [4K Remaster]", a), "never gonna give you up");
        assert_eq!(clean_title("Despacito ft. Daddy Yankee", "Luis Fonsi"), "despacito");
        assert_eq!(clean_title("Con Calma (feat. Snow)", "Daddy Yankee"), "con calma");
        assert_eq!(clean_title("Song Name - Official Lyric Video", a), "song name");
        // What tells recordings apart stays.
        assert_eq!(clean_title("Everlong (Acoustic)", "Foo Fighters"), "everlong acoustic");
        assert_eq!(clean_title("Tour (Replay Mix)", "Macky Gee"), "tour replay mix");
    }

    #[test]
    fn only_the_same_song_by_the_same_artist_matches() {
        assert!(same_title("Rick Astley - Never Gonna Give You Up (Official Video)", "Rick Astley", "Never Gonna Give You Up"));
        assert!(!same_title("Everlong (Acoustic)", "Foo Fighters", "Everlong"));
        assert!(!same_title("Everlong (Live at Wembley)", "Foo Fighters", "Everlong"));
        assert!(same_artist("Luis Fonsi & Daddy Yankee", "Luis Fonsi, Daddy Yankee"));
        assert!(same_artist("Daddy Yankee", "Daddy Yankee & Snow"));
        assert!(!same_artist("LuisFonsiVEVO", "Luis Fonsi"));
        assert!(!same_artist("", "Luis Fonsi"));
    }
}
