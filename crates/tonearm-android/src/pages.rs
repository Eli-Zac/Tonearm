//! YouTube Music's pages as the Android app draws them: Home, Library,
//! search, and the page of an album, artist or playlist. Each is shelves of
//! items, as on the desktop. The core's own types, with what Kotlin needs.

use tonearm_core::innertube::{self, model};
use tonearm_core::item_line::{self, List, Place};

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum ItemKind {
    Song,
    Album,
    Artist,
    Playlist,
    Other,
}

/// Anything on a page: a song, an album, an artist, a playlist, a mix.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    /// The art's link, sized for a card.
    pub thumb: String,
    /// "3:12" for a song. Empty when unknown.
    pub duration: String,
    pub video_id: Option<String>,
    pub browse_id: Option<String>,
    pub playlist_id: Option<String>,
    pub params: Option<String>,
    /// Its artists, joined with commas, for a song.
    pub artist: String,
    pub album: String,
    pub explicit: bool,
    /// Each credited artist, with their page where YouTube Music links it,
    /// for a song's "Go to artist".
    pub artists: Vec<Link>,
    /// The album's page, for "Go to album".
    pub album_id: Option<String>,
    /// An album or playlist that can be saved to the library: the playlist
    /// behind it, and whether it is saved already.
    pub library_playlist: Option<String>,
    pub saved: bool,
    /// A mood or genre's colour (0xAARRGGBB); None for everything else.
    pub color: Option<u32>,
    /// On a chart, how the song's place moved since the last one.
    pub trend: Trend,
    /// A song on a playlist page: which copy in the playlist it is, to
    /// take that one out.
    #[uniffi(default = None)]
    pub set_video_id: Option<String>,
    /// A video in search results: its row shows the thumbnail 16:9, as
    /// the video is, rather than a square cut of it.
    #[uniffi(default = false)]
    pub wide: bool,
    /// On a collaborative playlist: who added the song (their avatars'
    /// links), and its vote while voting is on.
    #[uniffi(default = [])]
    pub added_by: Vec<String>,
    /// Their names, in the same order.
    #[uniffi(default = [])]
    pub added_by_names: Vec<String>,
    /// What each did, as the service words it ("Listened to this
    /// artist" in a Spotify Blend); empty where it didn't say.
    #[uniffi(default = [])]
    pub added_by_notes: Vec<String>,
    #[uniffi(default = None)]
    pub vote: Option<crate::collab::SongVote>,
    /// A song on an upcoming release not out yet: greyed, nothing to play.
    #[uniffi(default = false)]
    pub unreleased: bool,
    /// REMIX, LIVE or COVER, a badge beside the E. Empty for the usual
    /// recording.
    #[uniffi(default = "")]
    pub version: String,
    /// Why it was picked for you: "Sounds like Rendezvous by Don Toliver"
    /// under a daily discover card. Empty when there is nothing to say.
    #[uniffi(default = "")]
    pub because: String,
    /// A playlist with mix mode on, on the account or as a Tonearm mix:
    /// its row shows the mixed mark before its line.
    #[uniffi(default = false)]
    pub mixed: bool,
    /// The line under its title on a card, worded the same for every card
    /// (the core's `item_line`).
    #[uniffi(default = "")]
    pub card_line: String,
    /// The same in a row of a list, as that list words it.
    #[uniffi(default = "")]
    pub row_line: String,
    /// The same among an artist's own top songs.
    #[uniffi(default = "")]
    pub top_song_line: String,
    /// A podcast episode on its show's page, drawn as Spotify draws one.
    #[uniffi(default = None)]
    pub episode: Option<Episode>,
}

/// What an episode's row shows under its title.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Episode {
    /// Its description, cut to two lines by the row.
    pub about: String,
    /// "1.9K views • Aug 31, 2019 • 44 min".
    pub line: String,
}

/// A chart song's move, marked beside its rank.
#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum Trend {
    /// Not on a chart.
    None,
    Up,
    Down,
    Same,
}

/// A name and, where there is one, the page it opens.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Link {
    pub name: String,
    pub id: Option<String>,
}

pub fn links(artists: &[(String, Option<String>)]) -> Vec<Link> {
    artists
        .iter()
        .map(|(name, id)| Link {
            name: name.clone(),
            id: id.clone(),
        })
        .collect()
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum ShelfLayout {
    /// A list of rows, down the page.
    List,
    /// Square cards, side by side.
    Cards,
    /// Rows of songs, four to a column, side by side.
    Grid,
    /// Wide cards, side by side, for videos.
    Wide,
    /// Big cards nearly the width of the screen, the title over the art,
    /// one after the other: "Your daily discover".
    Feature,
    /// The day's Tonearm Mixes: Tonearm DJ, its first item, as a big card,
    /// and the rest rows under it.
    Mixes,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct Shelf {
    pub title: String,
    pub layout: ShelfLayout,
    pub items: Vec<Item>,
    /// The page behind "Show all", if any.
    pub more_id: Option<String>,
    pub more_params: Option<String>,
    /// Its rows carry their rank before the art: Explore's top songs, or a
    /// chart's songs.
    pub ranked: bool,
    /// Only stands in for one on its way (`Blank`).
    #[uniffi(default = false)]
    pub blank: bool,
}

/// The top of an album, artist or playlist page.
#[derive(uniffi::Record, Clone, Debug)]
pub struct Header {
    /// "Album", "EP", "Playlist" and so on.
    pub label: String,
    pub title: String,
    /// The artist or owner.
    pub byline: String,
    pub byline_id: Option<String>,
    /// "2013 • 13 songs • 1 hour".
    pub meta: String,
    pub about: String,
    pub thumb: String,
    /// The thumb is an artist's wide banner, not square art.
    pub banner: bool,
    /// Whether this is a playlist the signed-in user can edit.
    pub editable: bool,
    /// Whether it is a playlist, which mix mode can be turned on for: any
    /// playlist, as on the desktop, the user's own or not (Replay Mix).
    pub can_mix: bool,
    /// A Tonearm mix, which always mixes: its Mix button stays on.
    pub mix_locked: bool,
    /// What the play and shuffle buttons start, for an artist.
    pub shuffle: Option<Item>,
    pub radio: Option<Item>,
    pub playlist_id: Option<String>,
    /// Some when the album or playlist can be saved to the library: whether
    /// it is.
    pub saved: Option<bool>,
    /// On an artist's page, the page of the listener's liked songs by them
    /// (`liked_by::page_id`). None where there are none known, or signed out.
    pub liked_page: Option<String>,
    /// How many are on it.
    pub liked_count: u32,
    /// An artist page's channel, and whether it is followed, when it can be.
    pub channel_id: Option<String>,
    pub followed: Option<bool>,
    /// A collaborative playlist: its members' avatars, in place of the
    /// owner's name. Empty for any other page.
    pub members: Vec<String>,
    /// Who a Blend or Taste match is for: their avatars under the title.
    pub listeners: Vec<String>,
    /// The owner may change who votes: 1 everyone, 2 collaborators only,
    /// 3 no one. None when there is no voting to set.
    pub vote_permission: Option<u8>,
    /// The owner's Collaborate sheet can be opened from this page.
    pub collaboration_settings: bool,
    /// Who can see the user's own playlist: 0 public, 1 unlisted, 2
    /// private. None for any other page. (Its description is `about`.)
    pub privacy: Option<u8>,
    /// A release not out yet: when it comes out, in milliseconds since
    /// 1970, which the page counts down to.
    pub release_at: Option<i64>,
    /// A Tonearm mix's moving art and the line above its title.
    pub dj: Option<DjHeader>,
}

/// A Tonearm mix's header: see `tonearm_core::innertube::model::DjHeader`.
#[derive(uniffi::Record, Clone, Debug)]
pub struct DjHeader {
    /// "TONEARM MIX • BEDROOM POP".
    pub eyebrow: String,
    /// "01", or "Radio".
    pub number: String,
    /// Three `file:` links, each 15% taller than it shows; empty until drawn.
    pub strips: Vec<String>,
    /// "#rrggbb", behind and between the strips.
    pub deep: String,
}

/// One of Home's moods, such as "Relax".
#[derive(uniffi::Record, Clone, Debug)]
pub struct Chip {
    pub title: String,
    pub browse_id: String,
    pub params: Option<String>,
    pub selected: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct Page {
    pub title: String,
    pub header: Option<Header>,
    pub shelves: Vec<Shelf>,
    pub chips: Vec<Chip>,
    /// More shelves come from `more` with this.
    pub continuation: Option<String>,
}

/// A cover already on a row, again at about `px` pixels, for showing it
/// big (a song's people card).
#[uniffi::export]
pub fn frame_bars(url: String, width: u32, height: u32) -> u32 {
    tonearm_core::innertube::frame_bars(&url, width, height)
}

#[uniffi::export]
pub fn art_at(url: String, px: u32) -> String {
    art(&url, px)
}

/// A list page's sorts by name, in their menu's order (the shared core's,
/// as the desktop's): the list's own order first. `adders`: it shows who
/// added each song (`shows_adders`).
#[uniffi::export]
pub fn song_sorts(album: bool, adders: bool) -> Vec<String> {
    tonearm_core::song_sort::sorts(adders, false, false).iter().map(|(column, _)| tonearm_core::song_sort::name(*column, album).to_string()).collect()
}

/// A list's songs in the sort picked from `song_sorts`, as their places in
/// the list's own order. The order that mixes best (`song_sort_is_mix`) reads
/// every song's analysis, so it is asked for off the thread that draws.
#[uniffi::export]
pub fn song_sort_order(songs: Vec<Item>, pick: u32) -> Vec<u32> {
    use tonearm_core::song_sort;
    let column = song_sort::sorts(true, false, false).get(pick as usize).map_or(0, |(column, _)| *column);
    if column == song_sort::MIX {
        let songs: Vec<model::Item> = songs.iter().map(core_item).collect();
        return song_sort::mix_places(&songs).into_iter().map(|place| place as u32).collect();
    }
    let key = |s: &Item| song_sort::key(column, &s.title, &s.artist, &s.album, &s.duration, core_item(s).adders());
    let keys: Vec<String> = songs.iter().map(key).collect();
    song_sort::order(&keys, column, false).into_iter().map(|place| place as u32).collect()
}

/// Whether the sort picked from `song_sorts` is the one that mixes best,
/// which takes a while to work out.
#[uniffi::export]
pub fn song_sort_is_mix(pick: u32) -> bool {
    tonearm_core::song_sort::sorts(true, false, false).get(pick as usize).is_some_and(|(column, _)| *column == tonearm_core::song_sort::MIX)
}

/// A link with its scheme, at about `px` pixels.
fn art(url: &str, px: u32) -> String {
    if url.is_empty() {
        return String::new();
    }
    // A picture on the phone, as a Tonearm Mixes cover: its path, which the
    // image loader reads as it is.
    if let Some(path) = url.strip_prefix("file:") {
        return path.to_string();
    }
    let url = innertube::sized(url, px);
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url
    }
}

pub fn item(i: &model::Item) -> Item {
    let artist = i.artist_line();
    let mixed = tonearm_core::dj::mixed_subtitle(i);
    Item {
        kind: match i.kind {
            model::Kind::Song => ItemKind::Song,
            model::Kind::Album => ItemKind::Album,
            model::Kind::Artist => ItemKind::Artist,
            model::Kind::Playlist => ItemKind::Playlist,
            model::Kind::Other => ItemKind::Other,
        },
        title: i.title.clone(),
        mixed: mixed.is_some(),
        card_line: item_line::of(i),
        row_line: item_line::line(i, Place::ShortRow, List::Songs),
        top_song_line: item_line::line(i, Place::TopSong, List::Songs),
        episode: i.episode.then(|| Episode { about: i.about.clone(), line: i.episode_line() }),
        subtitle: mixed.unwrap_or_else(|| i.subtitle.clone()),
        thumb: art(&i.thumb, 544),
        duration: i.duration.clone(),
        video_id: i.video_id.clone(),
        browse_id: i.browse_id.clone(),
        playlist_id: i.playlist_id.clone(),
        params: i.params.clone(),
        artist,
        album: i.album.as_ref().map(|(name, _)| name.clone()).unwrap_or_default(),
        explicit: tonearm_core::explicit::show(i),
        version: tonearm_core::song_marks::version(i).into(),
        artists: links(&i.artists),
        album_id: i.album.as_ref().map(|(_, id)| id.clone()),
        library_playlist: i.library.as_ref().map(|(playlist, _)| playlist.clone()),
        saved: i.library.as_ref().is_some_and(|(_, saved)| *saved),
        color: i.color,
        trend: match i.trend {
            model::Trend::None => Trend::None,
            model::Trend::Up => Trend::Up,
            model::Trend::Down => Trend::Down,
            model::Trend::Same => Trend::Same,
        },
        set_video_id: i.set_video_id.clone(),
        // A video keeps its 16:9 shape in song rows, as YouTube Music's
        // app draws them (issue #10).
        wide: tonearm_core::innertube::wide_art(i),
        added_by: i.added_by.iter().map(|a| art(a, 88)).collect(),
        added_by_names: i.added_by_names.clone(),
        added_by_notes: i.added_by_notes.clone(),
        vote: i.vote.as_ref().map(crate::collab::song_vote),
        unreleased: i.unreleased,
        because: i.because.clone(),
    }
}

/// Back to the core's item, to play or open it. What the core reads is all
/// here; the rest it doesn't need.
pub fn core_item(i: &Item) -> model::Item {
    model::Item {
        kind: match i.kind {
            ItemKind::Song => model::Kind::Song,
            ItemKind::Album => model::Kind::Album,
            ItemKind::Artist => model::Kind::Artist,
            ItemKind::Playlist => model::Kind::Playlist,
            ItemKind::Other => model::Kind::Other,
        },
        title: i.title.clone(),
        subtitle: i.subtitle.clone(),
        thumb: i.thumb.clone(),
        duration: i.duration.clone(),
        video_id: i.video_id.clone(),
        browse_id: i.browse_id.clone(),
        playlist_id: i.playlist_id.clone(),
        params: i.params.clone(),
        explicit: i.explicit,
        artists: i.artists.iter().map(|a| (a.name.clone(), a.id.clone())).collect(),
        album: i.album_id.clone().map(|id| (i.album.clone(), id)),
        library: i.library_playlist.clone().map(|playlist| (playlist, i.saved)),
        ..model::Item::default()
    }
}

pub(crate) fn shelf(s: &model::Shelf) -> Shelf {
    let list = List::of(s);
    Shelf {
        title: s.title.clone(),
        layout: if !s.carousel {
            ShelfLayout::List
        } else {
            match s.layout {
                model::Layout::Grid => ShelfLayout::Grid,
                model::Layout::Wide => ShelfLayout::Wide,
                model::Layout::Feature => ShelfLayout::Feature,
                model::Layout::Mixes => ShelfLayout::Mixes,
                model::Layout::Cards | model::Layout::Wrapped => ShelfLayout::Cards,
            }
        },
        items: s
            .items
            .iter()
            .map(|i| {
                let mut out = item(i);
                out.row_line = item_line::line(i, Place::ShortRow, list);
                // All of them are mixed playlists, so a row says whose songs.
                if s.layout == model::Layout::Mixes {
                    (out.mixed, out.row_line, out.subtitle) = (false, i.subtitle.clone(), i.subtitle.clone());
                }
                // A big card nearly the screen's width wants sharper art.
                if s.layout == model::Layout::Feature {
                    out.thumb = art(&i.thumb, 1080);
                }
                out
            })
            .collect(),
        more_id: s.more.as_ref().map(|(id, _)| id.clone()),
        more_params: s.more.as_ref().and_then(|(_, params)| params.clone()),
        ranked: tonearm_core::explore::is_ranked(s),
        blank: false,
    }
}

/// Somewhere else an artist is (the core's `artist_links`).
#[derive(uniffi::Record)]
pub struct ArtistLink {
    pub site: ArtistSite,
    pub name: String,
    pub url: String,
}

#[derive(uniffi::Enum)]
pub enum ArtistSite {
    Website,
    Instagram,
    TikTok,
    X,
    Facebook,
    YouTube,
    SoundCloud,
    Spotify,
    AppleMusic,
}

/// An artist's links to other sites, by the channel their page follows
/// (`Header.channel_id`). Empty when none are known. Blocks.
#[uniffi::export]
pub fn artist_links(channel: String) -> Vec<ArtistLink> {
    use tonearm_core::artist_links::{fetch, Site};
    let site = |site| match site {
        Site::Website => ArtistSite::Website,
        Site::Instagram => ArtistSite::Instagram,
        Site::TikTok => ArtistSite::TikTok,
        Site::X => ArtistSite::X,
        Site::Facebook => ArtistSite::Facebook,
        Site::YouTube => ArtistSite::YouTube,
        Site::SoundCloud => ArtistSite::SoundCloud,
        Site::Spotify => ArtistSite::Spotify,
        Site::AppleMusic => ArtistSite::AppleMusic,
    };
    fetch(&channel).into_iter().map(|l| ArtistLink { site: site(l.site), name: l.site.name().into(), url: l.url }).collect()
}

/// The kinds of page there is something to stand in for (the core's `bones`).
#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum Blank {
    Shelves,
    Explore,
    Search,
    /// One kind of search result.
    SearchTab,
    Artist,
    Album,
    Playlist,
    /// A Spotify playlist, which has only play and shuffle.
    Spotify,
}

/// What stands in for a page while it loads: one of the same shape, made up,
/// which the app draws as blanks with the parts that draw the real one.
#[uniffi::export]
pub fn blank_page(kind: Blank, signed_in: bool) -> Page {
    use tonearm_core::bones::{self, Of};
    let made_up = bones::page(match kind {
        Blank::Shelves => Of::Shelves,
        Blank::Explore => Of::Explore,
        Blank::Search => Of::Search { all: true },
        Blank::SearchTab => Of::Search { all: false },
        Blank::Artist => Of::Artist,
        Blank::Album => Of::Album,
        Blank::Playlist | Blank::Spotify => Of::Playlist,
    });
    let mut page = page(&made_up);
    for shelf in &mut page.shelves {
        shelf.blank = true;
        // A chart's numbers leave room for its marks.
        for item in shelf.items.iter_mut().filter(|_| shelf.ranked && kind == Blank::Explore) {
            item.trend = Trend::Same;
            // Signed in, Explore sends it without the songs' lengths.
            if signed_in {
                item.duration.clear();
            }
        }
    }
    if let Some(header) = &mut page.header {
        match kind {
            Blank::Artist => {
                header.label = "Artist".into();
                header.channel_id = signed_in.then(String::new);
                header.followed = signed_in.then_some(false);
            }
            Blank::Album => header.label = "Album".into(),
            _ => {}
        }
        if kind != Blank::Artist {
            header.byline = "Whose it is".into();
        }
        if kind == Blank::Spotify || !signed_in {
            header.saved = None;
        }
    }
    page
}

/// A made up song or card, for a list of the app's own on its way.
#[uniffi::export]
pub fn blank_item(seed: u32) -> Item {
    item(&tonearm_core::bones::item(seed as usize))
}

impl Header {
    /// The way to the listener's liked songs by the artist, of those last read.
    pub(crate) fn know_liked(&mut self, liked: String) {
        self.liked_count = tonearm_core::liked_by::counted(&liked).unwrap_or(0) as u32;
        self.liked_page = Some(liked).filter(|_| self.liked_count > 0);
    }
}

pub fn page(p: &model::Page) -> Page {
    Page {
        title: p.title.clone(),
        header: p.header.as_ref().map(|h| Header {
            label: h.label.clone(),
            title: h.title.clone(),
            byline: h.byline.clone(),
            byline_id: h.byline_browse_id.clone(),
            meta: tonearm_core::words::short_length(&h.meta),
            about: h.about.clone(),
            thumb: art(&h.thumb, 1080),
            banner: h.banner,
            editable: h.editable,
            can_mix: h.kind == model::PageKind::Playlist && h.playlist_id.is_some(),
            mix_locked: h.playlist_id.as_deref().is_some_and(tonearm_core::dj::is_dj),
            shuffle: h.shuffle.as_ref().map(item),
            radio: h.radio.as_ref().map(item),
            playlist_id: h.playlist_id.clone(),
            saved: h.liked,
            liked_page: None,
            liked_count: 0,
            channel_id: h.channel_id.clone(),
            followed: h.subscribed,
            members: h.members.iter().map(|a| art(a, 88)).collect(),
            listeners: h.listeners.iter().map(|a| art(a, 88)).collect(),
            vote_permission: h.vote_permission,
            collaboration_settings: h.collaboration_settings,
            privacy: h.privacy,
            release_at: h.release_at,
            dj: h.dj.as_ref().map(|d| DjHeader {
                eyebrow: d.eyebrow.clone(),
                number: d.number.clone(),
                strips: d.strips.clone(),
                deep: d.deep.clone(),
            }),
        }),
        shelves: {
            // An artist's top songs are numbered like a chart, as the desktop's.
            let artist = p.header.as_ref().is_some_and(|h| h.kind == model::PageKind::Artist);
            p.shelves
                .iter()
                .filter(|s| !s.items.is_empty())
                .map(|s| {
                    let mut out = shelf(s);
                    out.ranked |= artist && !s.carousel && s.title == "Popular";
                    out
                })
                .collect()
        },
        chips: p
            .chips
            .iter()
            .map(|c| Chip {
                title: c.title.clone(),
                browse_id: c.browse_id.clone(),
                params: c.params.clone(),
                selected: c.selected,
            })
            .collect(),
        continuation: p.continuation.clone(),
    }
}
