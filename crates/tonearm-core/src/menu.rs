//! What an item's menu offers: a right click on the desktop, a long press
//! on the phone. Both apps list these lines in this order, and add their
//! own after them (the desktop's Pin, Sync and copy lines).
//!
//! Also the fetching a line leads to that isn't one call: an album's or
//! playlist's songs, and an artist's shuffle or radio.

use crate::dj::live;
use crate::innertube::model::{Item, Kind, Page};
use crate::innertube::Client;
use crate::party_list::Pick;
use crate::{karaoke, offline, spotify};

/// What the app knows that the lines depend on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Context {
    pub signed_in: bool,
    /// The item is the song playing.
    pub playing: bool,
    /// The song playing is liked, as its heart shows.
    pub liked: bool,
    /// The menu is on the library or one of its lists, where the artists
    /// listed are followed. Their menus offer Unfollow.
    pub in_library: bool,
    /// The app keeps downloads, so offers to download.
    pub downloads: bool,
    /// The song playing mixes into the next, or just mixed in from the
    /// last: its menu offers Share transition.
    pub mix: bool,
    /// A mix Tonearm made was heard (`mix_report::last`): the song playing's
    /// menu offers Report last mix.
    pub last_mix: bool,
    /// A computer can enhance songs' vocals for this device (developers).
    pub enhances: bool,
    /// A Party's guest may play a song at once for everyone.
    pub party_now: bool,
}

/// A line's icon, which each app draws from its own set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Shuffle,
    PlayNext,
    AddQueue,
    Artist,
    Album,
    Radio,
    Download,
    Trash,
    Heart,
    Open,
    Library,
    /// Reporting a mix: each app's warning circle.
    Report,
    /// Sharing a link.
    Link,
    /// A song's vocals: each app's lyrics microphone.
    Vocals,
}

/// What a line does, to the item its menu is for unless it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    PlayNext,
    AddToQueue,
    /// Plays the song at once in the Party, for everyone.
    PlayForAll,
    /// Opens a page: an artist's, an album's, the item's own.
    Browse(String),
    /// Opens the album of a song that came without one (Home's cards,
    /// search rows, music videos), found first by
    /// `song_version::album_of`.
    FindAlbum,
    /// The song, then its radio.
    SongRadio,
    /// An artist's radio, by their page's id.
    ArtistRadio(String),
    /// An artist's shuffle, by their page's id.
    ArtistShuffle(String),
    /// Downloads the song, or deletes its download.
    ToggleDownload,
    /// Saves the song as an audio file where the user picks.
    SaveToFile,
    /// Has the song's Enhanced vocals made next (docs/tonearm-lab.md).
    Enhance,
    /// Likes a song that isn't the one playing.
    Like,
    /// Likes or unlikes the song playing, as its heart does.
    LikePlaying,
    /// Lists the user's playlists, to put the song in one.
    AddToPlaylist,
    /// Fetches an album's or playlist's songs and plays them.
    Play,
    Shuffle,
    DownloadAll,
    /// Lets go of the downloaded list with this page id (`offline::lists`).
    RemoveDownloads(String),
    /// Saves an album or playlist to the library, or takes it out.
    Library { playlist: String, save: bool },
    /// Follows an artist's channel, or stops.
    Follow { channel: String, follow: bool },
    /// Shares the mix into or out of the song playing as a link
    /// (docs/transition-share.md).
    ShareTransition,
    /// Reports the last mix heard as sounding off (docs/mix-reports.md).
    ReportMix,
    /// Shares this link to the playlist, on YouTube Music or Spotify.
    Share(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    pub icon: Icon,
    pub action: Action,
}

/// An album or playlist that can be fetched for its songs from YouTube
/// Music. A Spotify playlist cannot: its songs are matched as its page
/// opens, so its menu offers Open instead.
pub fn is_collection(item: &Item) -> bool {
    // Tonearm DJ has no list either.
    let no_songs = item.browse_id.as_deref().is_some_and(|id| id.starts_with(spotify::PREFIX) || id == live::ID);
    item.video_id.is_none()
        && !no_songs
        && (matches!(item.kind, Kind::Album | Kind::Playlist)
            || item.browse_id.as_deref().is_some_and(|id| {
                id.starts_with("MPREb_") || id.starts_with("VL") || id.starts_with("OLAK")
            }))
}

/// A page whose artists are all followed: the library or one of its
/// lists, by its browse id.
pub fn is_library_page(id: &str) -> bool {
    id.starts_with("FEmusic_library") || id.starts_with("FEmusic_liked")
}

/// The lines of `item`'s menu: a song's, an artist's, an album's or
/// playlist's, or Open for anything else with a page.
pub fn lines(item: &Item, context: &Context) -> Vec<Line> {
    let mut out = Vec::new();
    let mut line = |label: &str, icon: Icon, action: Action| {
        out.push(Line {
            label: label.to_string(),
            icon,
            action,
        })
    };
    // Each linked artist, with their page.
    let linked: Vec<(&str, &str)> = item
        .artists
        .iter()
        .filter_map(|(name, id)| Some((name.as_str(), id.as_deref()?)))
        .collect();
    let several = linked.len() > 1;
    if let Some(video_id) = &item.video_id {
        if !context.playing {
            line("Play next", Icon::PlayNext, Action::PlayNext);
            line("Add to queue", Icon::AddQueue, Action::AddToQueue);
            if context.party_now {
                line(&Pick::Now.label("", 1), Icon::Play, Action::PlayForAll);
            }
        }
        for (name, id) in &linked {
            let label = if several { format!("Go to {name}") } else { "Go to artist".into() };
            line(&label, Icon::Artist, Action::Browse(id.to_string()));
        }
        if let Some((_, id)) = &item.album {
            line("Go to album", Icon::Album, Action::Browse(id.clone()));
        } else if !item.subtitle.split(" • ").any(|p| p == "Episode") {
            // An episode has a show, not an album.
            line("Go to album", Icon::Album, Action::FindAlbum);
        }
        line("Song radio", Icon::Radio, Action::SongRadio);
        if context.playing && context.mix {
            line("Share transition", Icon::Open, Action::ShareTransition);
        }
        if context.playing && context.last_mix {
            line("Report last mix", Icon::Report, Action::ReportMix);
        }
        // Each linked artist's own radio, as Spotify offers.
        for (name, id) in &linked {
            let label = if several { format!("{name} radio") } else { "Artist radio".into() };
            line(&label, Icon::Radio, Action::ArtistRadio(id.to_string()));
        }
        if context.downloads {
            if offline::is_downloaded(video_id) {
                line("Remove download", Icon::Trash, Action::ToggleDownload);
            } else if !offline::is_downloading(video_id) {
                line("Download", Icon::Download, Action::ToggleDownload);
            }
            line("Save to file…", Icon::Download, Action::SaveToFile);
        }
        if context.enhances && karaoke::kept_better(video_id).is_none() {
            line("Enhance vocals", Icon::Vocals, Action::Enhance);
        }
        if context.signed_in {
            if context.playing {
                let label = if context.liked { "Unlike" } else { "Like" };
                line(label, Icon::Heart, Action::LikePlaying);
            } else {
                line("Like", Icon::Heart, Action::Like);
            }
            line("Add to playlist", Icon::AddQueue, Action::AddToPlaylist);
        }
    } else if item.kind == Kind::Artist {
        // No Open: tapping the artist opens them.
        if let Some(id) = &item.browse_id {
            line("Shuffle", Icon::Shuffle, Action::ArtistShuffle(id.clone()));
            line("Start radio", Icon::Radio, Action::ArtistRadio(id.clone()));
            // An artist's page id is their channel. The menu does not say
            // whether they are followed, but the library only lists
            // artists that are.
            if context.signed_in && id.starts_with("UC") {
                let follow = !context.in_library;
                let label = if follow { "Follow" } else { "Unfollow" };
                line(
                    label,
                    Icon::Artist,
                    Action::Follow {
                        channel: id.clone(),
                        follow,
                    },
                );
            }
        }
    } else if is_collection(item) {
        line("Play", Icon::Play, Action::Play);
        line("Shuffle", Icon::Shuffle, Action::Shuffle);
        let kept = offline::lists::id_of(item).filter(|id| offline::lists::is_kept(id));
        match kept.filter(|_| context.downloads) {
            Some(id) if id == offline::smart::ID => line("Turn off smart downloads", Icon::Trash, Action::RemoveDownloads(id)),
            Some(id) => line("Remove downloads", Icon::Trash, Action::RemoveDownloads(id)),
            None if context.downloads => line("Download all", Icon::Download, Action::DownloadAll),
            None => {}
        }
        // An album's artists. A playlist's "artist" is only whoever made
        // it, so it offers none.
        let playlist = item.kind == Kind::Playlist
            || item.browse_id.as_deref().is_some_and(|id| id.starts_with("VL"));
        for (name, id) in linked.iter().filter(|_| !playlist) {
            let label = if several { format!("Go to {name}") } else { "Go to artist".into() };
            line(&label, Icon::Artist, Action::Browse(id.to_string()));
        }
        // No Open: tapping it opens it. The user's own playlists add Edit
        // playlist instead, where the app knows them to be theirs.
        if let Some((playlist, saved)) = item.library.clone().filter(|_| context.signed_in) {
            let (label, icon) = if saved {
                ("Remove from library", Icon::Trash)
            } else {
                ("Save to library", Icon::Library)
            };
            line(label, icon, Action::Library { playlist, save: !saved });
        }
    } else if let Some(id) = &item.browse_id {
        line("Open", Icon::Open, Action::Browse(id.clone()));
    }
    if let Some(link) = share_link(item) {
        line("Share", Icon::Link, Action::Share(link));
    }
    out
}

/// The link anyone can open to a playlist with this page id: Spotify's for
/// a Spotify playlist, YouTube Music's for one of its own ("VL…"). None
/// for Liked Music and the like, which only their owner can open.
pub fn playlist_link(browse_id: &str) -> Option<String> {
    if let Some(id) = spotify::playlist_id_of(browse_id) {
        return Some(format!("https://open.spotify.com/playlist/{id}"));
    }
    let list = browse_id.strip_prefix("VL")?;
    if matches!(list, "LM" | "SE") || list.is_empty() {
        return None;
    }
    Some(format!("https://music.youtube.com/playlist?list={list}"))
}

/// A playlist's link to share, for its menu. Not a song's or an album's.
fn share_link(item: &Item) -> Option<String> {
    if item.video_id.is_some() {
        return None;
    }
    let by_page = item.browse_id.as_deref().and_then(playlist_link);
    by_page.or_else(|| {
        let list = item.playlist_id.as_deref().filter(|_| item.kind == Kind::Playlist)?;
        playlist_link(&format!("VL{list}"))
    })
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn playlists_share_their_own_service_link() {
        assert_eq!(
            playlist_link("VLPLabc").as_deref(),
            Some("https://music.youtube.com/playlist?list=PLabc")
        );
        assert_eq!(
            playlist_link("spotify:playlist:37i9").as_deref(),
            Some("https://open.spotify.com/playlist/37i9")
        );
        assert_eq!(playlist_link("VLLM"), None);
        assert_eq!(playlist_link("MPREb_album"), None);
    }
}

/// What a page lists down it, not in its carousels: an album's tracks, a
/// playlist's songs, an artist's top songs.
pub fn songs_of(page: &Page) -> Vec<Item> {
    page.shelves
        .iter()
        .filter(|s| !s.carousel)
        .flat_map(|s| s.items.iter())
        .filter(|i| i.video_id.is_some())
        .cloned()
        .collect()
}

/// The songs a card's play button plays: its playlist's queue, which plays
/// albums, playlists and mixes alike, or the songs listed on its page
/// (an artist's). Blocks.
///
/// An upcoming album with a song or two already out has a playlist that
/// YouTube Music won't queue until the album is out (it answers 400), but
/// its page lists the songs already out, so those play instead.
pub fn card_songs(client: &Client, item: &Item) -> Result<Vec<Item>, String> {
    // Through `upcoming`, which knows the pages of releases not out yet:
    // YouTube Music answers 400 to their ids.
    let page_songs = |browse: &str| offline::lists::browse(client, browse, item.params.as_deref()).map(|page| songs_of(&page));
    match (&item.playlist_id, &item.browse_id) {
        (Some(playlist), browse) => match client.queue(None, Some(playlist)) {
            Ok((items, _)) if !items.is_empty() => Ok(items),
            queued => match browse {
                Some(browse) => match page_songs(browse) {
                    Ok(songs) if !songs.is_empty() => Ok(songs),
                    listed => queued.map(|(items, _)| items).or_else(|e| listed.map_err(|_| e)),
                },
                None => queued.map(|(items, _)| items),
            },
        },
        (None, Some(browse)) => page_songs(browse),
        (None, None) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;

    /// Plays the upcoming release of the artist in TONEARM_ARTIST from its
    /// card, as the play button does: the songs already out. Run by hand:
    /// it goes to Apple's catalogue and YouTube Music.
    #[test]
    #[ignore]
    fn plays_an_upcoming_card() {
        let name = std::env::var("TONEARM_ARTIST").expect("TONEARM_ARTIST");
        let client = Client::new();
        let artist = client.search(&name).expect("search").shelves[0].items[0].browse_id.clone().expect("an artist");
        let next = crate::upcoming::for_artist(&name).expect("an upcoming release");
        let card = crate::upcoming::card(&next, &artist);
        println!("{} | {:?}", card.title, card.browse_id);
        let songs = card_songs(&client, &card).expect("songs");
        for s in &songs {
            println!("  {}", s.title);
        }
        assert!(!songs.is_empty());
    }
}

/// The songs of an album or playlist, every page of them, for Play and
/// Shuffle. Blocks.
pub fn collection_songs(client: &Client, item: &Item) -> Result<Vec<Item>, String> {
    if let Some(id) = &item.browse_id {
        every_song(client, &offline::lists::browse(client, id, item.params.as_deref())?)
    } else if let Some(list) = &item.playlist_id {
        Ok(client.queue(None, Some(list))?.0)
    } else {
        Err("Nothing to play".into())
    }
}

/// The songs of a page and of those it runs on into, as a long playlist
/// comes in several: all of them, within reason. Blocks.
pub fn every_song(client: &Client, page: &Page) -> Result<Vec<Item>, String> {
    let mut songs = songs_of(page);
    let mut token = page.continuation.clone();
    for _ in 0..40 {
        let Some(t) = token.take() else { break };
        let more = client.more(&t)?;
        songs.extend(songs_of(&more));
        token = more.continuation;
    }
    Ok(songs)
}

/// An artist's shuffle or radio, as their page offers it, or the songs on
/// their page when it has neither. Blocks.
pub fn artist_songs(client: &Client, id: &str, shuffle: bool) -> Result<Vec<Item>, String> {
    let page = client.browse(id, None)?;
    let header = page.header.clone().unwrap_or_default();
    let endpoint = if shuffle { header.shuffle } else { header.radio };
    match endpoint {
        Some(e) => client
            .queue_with(e.video_id.as_deref(), e.playlist_id.as_deref(), e.params.as_deref())
            .map(|(items, _)| items),
        None => Ok(songs_of(&page)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(item: &Item, context: &Context) -> Vec<String> {
        lines(item, context).into_iter().map(|l| l.label).collect()
    }

    #[test]
    fn a_song_offers_its_artists_and_album() {
        let song = Item {
            kind: Kind::Song,
            video_id: Some("v".into()),
            artists: vec![("A".into(), Some("UCa".into())), ("B".into(), None)],
            album: Some(("Album".into(), "MPREb_1".into())),
            ..Item::default()
        };
        let signed_in = Context { signed_in: true, ..Context::default() };
        assert_eq!(
            labels(&song, &signed_in),
            ["Play next", "Add to queue", "Go to artist", "Go to album", "Song radio", "Artist radio", "Like", "Add to playlist"]
        );
        // The song playing is liked or not, as its heart says.
        let playing = Context { playing: true, liked: true, ..signed_in };
        // In a Party, one more for a guest who may change what's playing.
        let guest = lines(&song, &Context { party_now: true, ..signed_in });
        assert_eq!((guest[2].label.as_str(), &guest[2].action), ("Play now for everyone", &Action::PlayForAll));
        assert!(!lines(&song, &Context { party_now: true, ..playing }).iter().any(|l| l.action == Action::PlayForAll));
        assert_eq!(labels(&song, &playing), ["Go to artist", "Go to album", "Song radio", "Artist radio", "Unlike", "Add to playlist"]);
    }

    #[test]
    fn an_artist_offers_follow_outside_the_library() {
        let artist = Item {
            kind: Kind::Artist,
            browse_id: Some("UCx".into()),
            ..Item::default()
        };
        let context = Context { signed_in: true, ..Context::default() };
        assert_eq!(labels(&artist, &context), ["Shuffle", "Start radio", "Follow"]);
        let library = Context { in_library: true, ..context };
        assert_eq!(labels(&artist, &library).last().unwrap(), "Unfollow");
        assert_eq!(labels(&artist, &Context::default()), ["Shuffle", "Start radio"]);
    }

    #[test]
    fn an_album_offers_play_and_saving() {
        let album = Item {
            kind: Kind::Album,
            browse_id: Some("MPREb_1".into()),
            artists: vec![("A".into(), Some("UCa".into())), ("B".into(), Some("UCb".into()))],
            library: Some(("OLAK1".into(), true)),
            ..Item::default()
        };
        let context = Context { signed_in: true, ..Context::default() };
        assert_eq!(labels(&album, &context), ["Play", "Shuffle", "Go to A", "Go to B", "Remove from library"]);
        let downloads = Context { downloads: true, ..context };
        assert_eq!(labels(&album, &downloads)[2], "Download all");
    }

    #[test]
    fn a_playlist_offers_no_artist() {
        let playlist = Item {
            kind: Kind::Playlist,
            browse_id: Some("VLPL1".into()),
            artists: vec![("Someone".into(), Some("UCa".into()))],
            ..Item::default()
        };
        assert_eq!(labels(&playlist, &Context::default()), ["Play", "Shuffle", "Share"]);
        assert_eq!(labels(&live::card(), &Context::default()), ["Open"]);
    }
}
