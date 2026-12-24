//! An artist's songs among the listener's likes, on YouTube Music and
//! Spotify together, each song once: for an artist page's "Liked, by"
//! column and the page it opens. Spotify's likes play as the YouTube Music
//! songs Spotify syncing matched them to (`spotify::known`, `spotify::find`).

use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::spotify::{self, Track};

/// The artist's liked songs: YouTube Music's, then each of Spotify's that
/// isn't one of those already, once its YouTube Music song is known.
pub fn songs(youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> Vec<Item> {
    let mut songs: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    for track in spotify_only(&songs, liked_on_spotify, name) {
        let Some(Some(found)) = spotify::known(track) else { continue };
        if !songs.iter().any(|song| song.video_id.is_some() && song.video_id == found.video_id) {
            songs.push(spotify::song_item(track, Some(&found)));
        }
    }
    songs
}

/// How many songs `songs` will have once every Spotify like is matched:
/// the count to show while some are still being looked for.
pub fn count(youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> usize {
    let youtube: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    youtube.len() + spotify_only(&youtube, liked_on_spotify, name).into_iter().filter(|track| spotify::known(track) != Some(None)).count()
}

/// Looks for the YouTube Music songs of the artist's Spotify likes not
/// looked for yet, and keeps what it finds. Blocks. Whether it looked.
pub fn find_missing(client: &Client, youtube: &[Item], liked_on_spotify: &[Track], name: &str, channel: Option<&str>) -> bool {
    let youtube: Vec<Item> = youtube.iter().filter(|item| by_artist(item, name, channel)).cloned().collect();
    let missing: Vec<&Track> = spotify_only(&youtube, liked_on_spotify, name).into_iter().filter(|track| spotify::known(track).is_none()).collect();
    for track in &missing {
        spotify::find(client, track);
    }
    if !missing.is_empty() {
        spotify::save_matches();
    }
    !missing.is_empty()
}

fn by_artist(item: &Item, name: &str, channel: Option<&str>) -> bool {
    item.artists.iter().any(|(artist, id)| (id.is_some() && id.as_deref() == channel) || same_name(artist, name))
}

/// The artist's Spotify likes that aren't among `youtube`, the same song
/// as Spotify syncing judges it.
fn spotify_only<'t>(youtube: &[Item], liked_on_spotify: &'t [Track], name: &str) -> Vec<&'t Track> {
    liked_on_spotify
        .iter()
        .filter(|track| {
            track.artists.iter().any(|artist| same_name(artist, name))
                && !youtube.iter().any(|item| spotify::same_song_in(std::slice::from_ref(*track), item).is_some())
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
}
