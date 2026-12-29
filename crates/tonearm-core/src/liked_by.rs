//! An artist's songs among the listener's likes, on YouTube Music and
//! Spotify together, each song once: for an artist page's way to them and
//! the page it opens, in both apps. Spotify's likes play as the YouTube Music
//! songs Spotify syncing matched them to (`spotify::known`, `spotify::find`).

use crate::innertube::model::{Header, Item, Page, PageKind, Shelf};
use crate::innertube::{known_picture, Client};
use crate::spotify::{self, Track};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long the liked songs read are trusted.
const FRESH: Duration = Duration::from_secs(30 * 60);

/// The listener's liked songs on YouTube Music, and on Spotify when it is
/// linked.
#[derive(Default)]
struct Liked {
    youtube: Vec<Item>,
    spotify: Vec<Track>,
}

/// The liked songs as last read, for one artist page after another.
#[derive(Default)]
struct Kept {
    liked: Option<Arc<Liked>>,
    /// When they were read. None once a song was liked since.
    read: Option<Instant>,
    /// Counts the accounts they were dropped for, so that a read under way
    /// meanwhile isn't kept.
    dropped: u64,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);
/// Held through a read, so two pages asking at once share it.
static READING: Mutex<()> = Mutex::new(());

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The id of a page of the liked songs by one artist, then the artist's name
/// and channel, tab between.
pub const PREFIX: &str = "tonearm:liked-by:";

pub fn page_id(name: &str, channel: Option<&str>) -> String {
    format!("{PREFIX}{name}\t{}", channel.unwrap_or_default())
}

fn artist_of(page_id: &str) -> Option<(&str, Option<&str>)> {
    let (name, channel) = page_id.strip_prefix(PREFIX)?.split_once('\t')?;
    Some((name, Some(channel).filter(|c| !c.is_empty())))
}

/// Whether the liked songs were read lately, with none liked since.
pub fn fresh() -> bool {
    kept().read.is_some_and(|at| at.elapsed() < FRESH)
}

/// Reads Liked Music, and Spotify's Liked Songs when it is linked, unless
/// that is fresh. Blocks.
pub fn read(client: &Client) -> Result<(), String> {
    let _reading = READING.lock().unwrap_or_else(PoisonError::into_inner);
    if fresh() {
        return Ok(());
    }
    let dropped = kept().dropped;
    let began = Instant::now();
    let cookie = crate::services::Settings::load().spotify_cookie;
    let http = crate::innertube::agent(Duration::from_secs(20));
    let spotify = if cookie.is_empty() { Vec::new() } else { spotify::liked(&http, &cookie).unwrap_or_default() };
    let youtube = client.liked_songs()?;
    let mut kept = kept();
    if kept.dropped == dropped {
        kept.liked = Some(Arc::new(Liked { youtube, spotify }));
        kept.read = Some(began);
    }
    Ok(())
}

/// The liked songs last read on YouTube Music, the newest like first.
pub(crate) fn liked_songs() -> Vec<Item> {
    kept().liked.as_ref().map(|liked| liked.youtube.clone()).unwrap_or_default()
}

/// Reads them in the background, unless that is fresh. What it returns hears
/// when they are read.
pub fn read_ahead(client: &Client) -> Option<Receiver<()>> {
    if fresh() {
        return None;
    }
    let client = client.clone();
    let (done, reading) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = read(&client);
        let _ = done.send(());
    });
    Some(reading)
}

/// As `read_ahead`, where none were read yet: before the first artist page
/// asks for them, which waits only briefly.
pub fn read_first(client: &Client) {
    if client.signed_in() && kept().liked.is_none() {
        read_ahead(client);
    }
}

/// How many of the liked songs last read are by the artist of the page
/// `page_id`. None before any were read.
pub fn counted(page_id: &str) -> Option<usize> {
    let (name, channel) = artist_of(page_id)?;
    let liked = kept().liked.clone()?;
    Some(count(&liked.youtube, &liked.spotify, name, channel))
}

/// Looks for the YouTube Music songs of the artist's Spotify likes not
/// looked for yet, so the page `page_id` can play them. Blocks. Whether it
/// looked.
pub fn find(client: &Client, page_id: &str) -> bool {
    let Some((name, channel)) = artist_of(page_id) else { return false };
    let Some(liked) = kept().liked.clone() else { return false };
    find_missing(client, &liked.youtube, &liked.spotify, name, channel)
}

/// The page `page_id`, if it can be shown as it will stay: its songs read
/// and its artist's picture known.
pub fn ready(page_id: &str) -> Option<Page> {
    let (_, channel) = artist_of(page_id)?;
    page(page_id).filter(|_| channel.is_none_or(|channel| known_picture(channel).is_some()))
}

/// The page `page_id`, from the liked songs last read, with the artist's
/// picture, or the first song's cover until that is known. None before any
/// were read.
pub fn page(page_id: &str) -> Option<Page> {
    let (name, channel) = artist_of(page_id)?;
    let liked = kept().liked.clone()?;
    let items = songs(&liked.youtube, &liked.spotify, name, channel);
    let title = format!("Liked songs by {name}");
    let header = Header {
        kind: PageKind::Playlist,
        title: title.clone(),
        meta: format!("{} {}", items.len(), if items.len() == 1 { "song" } else { "songs" }),
        thumb: channel.and_then(known_picture).or_else(|| items.first().map(|song| song.thumb.clone())).unwrap_or_default(),
        ..Header::default()
    };
    Some(Page { title, shelves: vec![Shelf { items, ..Shelf::default() }], header: Some(header), ..Page::default() })
}

/// The page `page_id`, its songs and its artist's picture read and found
/// first where they aren't yet. Blocks.
pub fn open(client: &Client, page_id: &str) -> Result<Page, String> {
    let read = std::thread::scope(|scope| {
        if let Some((_, Some(channel))) = artist_of(page_id) {
            scope.spawn(move || client.artist_picture(channel));
        }
        let read = read(client);
        find(client, page_id);
        read
    });
    page(page_id).ok_or_else(|| read.err().unwrap_or_else(|| "Your liked songs haven't been read yet.".into()))
}

/// A song was liked, or its like taken back, here.
pub(crate) fn changed(video_id: &str, like: bool) {
    let mut kept = kept();
    if like {
        kept.read = None;
    } else if let Some(liked) = &kept.liked {
        let youtube = liked.youtube.iter().filter(|song| song.video_id.as_deref() != Some(video_id)).cloned().collect();
        kept.liked = Some(Arc::new(Liked { youtube, spotify: liked.spotify.clone() }));
    }
}

/// Drops them, when another account signs in or this one leaves.
pub(crate) fn forget() {
    let mut kept = kept();
    *kept = Kept { dropped: kept.dropped + 1, ..Kept::default() };
}

/// The artist's liked songs: YouTube Music's, then each of Spotify's that
/// isn't one of those already, once its YouTube Music song is known.
fn songs(youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> Vec<Item> {
    let mut songs: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    for track in spotify_only(&songs, liked_on_spotify, name, channel) {
        let Some(Some(found)) = spotify::known(track) else { continue };
        if !songs.iter().any(|song| song.video_id.is_some() && song.video_id == found.video_id) {
            songs.push(spotify::song_item(track, Some(&found)));
        }
    }
    songs
}

/// How many songs `songs` will have once every Spotify like is matched:
/// the count to show while some are still being looked for.
fn count(youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> usize {
    let youtube: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    youtube.len() + spotify_only(&youtube, liked_on_spotify, name, channel).into_iter().filter(|track| spotify::known(track) != Some(None)).count()
}

/// Looks for the YouTube Music songs of the artist's Spotify likes not
/// looked for yet, and keeps what it finds. Blocks. Whether it looked.
fn find_missing(client: &Client, youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> bool {
    let youtube: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    let missing: Vec<&Track> = spotify_only(&youtube, liked_on_spotify, name, channel).into_iter().filter(|track| spotify::known(track).is_none()).collect();
    for track in &missing {
        spotify::find(client, track);
    }
    if !missing.is_empty() {
        spotify::save_matches();
    }
    !missing.is_empty()
}

/// By their channel, as two artists can share a name, and by name only where
/// a channel isn't known.
fn by_artist(item: &Item, name: &str, channel: Option<&str>) -> bool {
    item.artists.iter().any(|(artist, id)| match (id.as_deref(), channel) {
        (Some(id), Some(channel)) => id == channel,
        _ => same_name(artist, name),
    })
}

/// Whether the song is by another artist of the same name.
fn by_namesake(item: &Item, name: &str, channel: Option<&str>) -> bool {
    !by_artist(item, name, channel) && item.artists.iter().any(|(artist, _)| same_name(artist, name))
}

/// The artist's Spotify likes that aren't among `youtube`, the same song
/// as Spotify syncing judges it. Spotify's have only a name to go by, until
/// their YouTube Music song says which artist of that name it is.
fn spotify_only<'t>(youtube: &[Item], liked_on_spotify: &'t [Track], name: &str, channel: Option<&str>) -> Vec<&'t Track> {
    liked_on_spotify
        .iter()
        .filter(|track| {
            track.artists.iter().any(|artist| same_name(artist, name))
                && !youtube.iter().any(|item| spotify::same_song_in(std::slice::from_ref(*track), item).is_some())
                && !spotify::known(track).flatten().is_some_and(|found| by_namesake(&found, name, channel))
        })
        .collect()
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, video: &str) -> Item {
        Item {
            title: title.into(),
            subtitle: format!("{artist} • Album • 3:20"),
            artists: vec![(artist.into(), Some(format!("UC-{artist}")))],
            video_id: Some(video.into()),
            duration: "3:20".into(),
            ..Item::default()
        }
    }

    fn track(title: &str, artist: &str) -> Track {
        Track { id: format!("sp-{title}"), title: title.into(), artists: vec![artist.into()], album: "Album".into(), duration_ms: 200_000, ..Track::default() }
    }

    #[test]
    fn a_song_liked_on_both_counts_once() {
        let youtube = [song("Switch Up", "Dice SoHo", "a"), song("Other", "Someone Else", "b")];
        let spotify = [track("Switch Up", "Dice SoHo"), track("Really Matter", "Dice SoHo"), track("Elsewhere", "Someone Else")];
        // Switch Up once, and Really Matter, not looked for yet, counted.
        assert_eq!(count(&youtube, &spotify, "Dice SoHo", Some("UC-Dice SoHo")), 2);
        // Only songs that can play are listed until Really Matter is found.
        let listed = songs(&youtube, &spotify, "Dice SoHo", Some("UC-Dice SoHo"));
        assert_eq!(listed.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Switch Up"]);
    }

    #[test]
    fn a_namesakes_songs_are_not_theirs() {
        let by = |id: Option<&str>| Item { artists: vec![("Shelly".into(), id.map(Into::into))], ..song("Cross Your Mind", "Shelly", "a") };
        assert!(by_artist(&by(Some("UC-band")), "Shelly", Some("UC-band")));
        assert!(!by_artist(&by(Some("UC-band")), "Shelly", Some("UC-other")));
        assert!(by_namesake(&by(Some("UC-band")), "Shelly", Some("UC-other")));
        // The name alone, where either channel isn't known.
        assert!(by_artist(&by(None), "shelly", Some("UC-other")));
        assert!(by_artist(&by(Some("UC-band")), "Shelly", None));
    }

    /// One test, as they share what is kept.
    #[test]
    fn what_is_kept_follows_likes_and_accounts() {
        let id = page_id("Dice SoHo", Some("UC-Dice SoHo"));
        assert_eq!(artist_of(&id), Some(("Dice SoHo", Some("UC-Dice SoHo"))));
        assert_eq!(artist_of(&page_id("Dice SoHo", None)), Some(("Dice SoHo", None)));
        assert_eq!(counted(&id), None, "nothing read yet");

        let youtube = vec![song("Switch Up", "Dice SoHo", "a"), song("Giraffe", "Dice SoHo", "b")];
        *kept() = Kept { liked: Some(Arc::new(Liked { youtube, spotify: Vec::new() })), read: Some(Instant::now()), dropped: 0 };
        assert_eq!((counted(&id), fresh()), (Some(2), true));
        let page = page(&id).unwrap();
        assert_eq!((page.title.as_str(), page.header.unwrap().meta.as_str()), ("Liked songs by Dice SoHo", "2 songs"));
        assert!(ready(&id).is_none(), "the artist's picture isn't known");
        assert!(ready(&page_id("Dice SoHo", None)).is_some(), "there is none to wait for");

        changed("a", false);
        assert_eq!((counted(&id), fresh()), (Some(1), true), "a like taken back goes at once");
        changed("c", true);
        assert_eq!((counted(&id), fresh()), (Some(1), false), "a new like has them read again");

        forget();
        assert_eq!((counted(&id), fresh(), kept().dropped), (None, false, 1));
    }
}
