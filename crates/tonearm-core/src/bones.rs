//! What stands in for a page while it loads: a page of the same shape, made
//! of made up songs and cards. Both apps draw it with the components that
//! draw the real one, showing only the room its words take, so what a page
//! looks like while it loads can't come to differ from the page.

use crate::innertube::model::{Header, Item, Kind, Layout, Page, PageKind, Shelf};
use crate::{explore, innertube, search_results};

/// A title's stand-in, where it isn't known yet.
pub const TITLE: &str = "Some page's title";

const CARDS: Option<Layout> = Some(Layout::Cards);

/// The kinds of page there are to stand in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    /// Rows of cards: a mood, a genre, a library list.
    Shelves,
    Explore,
    /// Search results, of all kinds or one.
    Search { all: bool },
    Artist,
    Album,
    Playlist,
    Podcast,
}

/// A made up song or card, its words as long as such words are.
pub fn item(seed: usize) -> Item {
    const TITLES: [&str; 5] =
        ["A song with quite a long name", "A shorter song", "Something in between", "One song", "Its name is this"];
    const LINES: [&str; 3] = ["Some artist", "Two artists & somebody", "Artist"];
    Item {
        kind: Kind::Playlist,
        title: TITLES[seed * 3 % TITLES.len()].into(),
        subtitle: LINES[seed % LINES.len()].into(),
        duration: "3:21".into(),
        ..Item::default()
    }
}

/// A made up shelf of `count` in this layout, or a list of songs.
pub fn shelf(title: &str, layout: Option<Layout>, count: usize) -> Shelf {
    Shelf {
        title: title.into(),
        carousel: layout.is_some(),
        layout: layout.unwrap_or_default(),
        items: (0..count).map(item).collect(),
        more: None,
    }
}

/// With a way to all of it, by its title.
fn whole(shelf: Shelf) -> Shelf {
    Shelf { more: Some((String::new(), None)), ..shelf }
}

/// A made up list of songs: `plays` and `albums`, those columns filled.
fn songs(title: &str, count: usize, plays: bool, albums: bool) -> Shelf {
    let mut list = shelf(title, None, count);
    for song in &mut list.items {
        if plays {
            song.subtitle += " \u{2022} 12M plays";
        }
        song.album = albums.then(|| ("Some album".to_string(), String::new()));
    }
    list
}

/// The page that stands in for one of this kind.
pub fn page(of: Of) -> Page {
    let shelves = match of {
        Of::Shelves => (0..4).map(|_| shelf(TITLE, CARDS, 12)).collect(),
        Of::Explore => {
            // Its own pages lead it, the same three each time.
            let mut tiles = shelf("", CARDS, 3);
            for (tile, name) in tiles.items.iter_mut().zip(["New releases", "Charts", "Moods & genres"]) {
                *tile = Item { title: name.into(), ..Item::default() };
            }
            let chart = shelf(explore::CHART_TITLE, None, explore::CHART_ROWS);
            vec![tiles, whole(shelf("New albums & singles", CARDS, 12)), whole(chart), shelf(TITLE, CARDS, 12), shelf(TITLE, CARDS, 12)]
        }
        Of::Search { all } => {
            let mut found = shelf(if all { "Songs" } else { "" }, None, 14);
            for song in &mut found.items {
                song.duration.clear();
            }
            let top = all.then(|| shelf(search_results::TOP, None, 1));
            top.into_iter().chain([found]).collect()
        }
        Of::Artist => {
            vec![whole(songs(innertube::POPULAR, 5, true, true)), shelf("Albums", CARDS, 12), shelf("Singles & EPs", CARDS, 12)]
        }
        Of::Album => vec![songs("", 14, true, false)],
        Of::Playlist => vec![songs("", 14, false, true)],
        Of::Podcast => {
            let mut episodes = shelf("", None, 4);
            for episode in &mut episodes.items {
                episode.episode = true;
                episode.about = "What the episode is about, in a line or two of the words its show gives it.".into();
            }
            vec![episodes]
        }
    };
    Page { header: header(of), shelves, ..Page::default() }
}

/// The top of a page of an artist or a list.
fn header(of: Of) -> Option<Header> {
    let kind = match of {
        Of::Artist => PageKind::Artist,
        Of::Album => PageKind::Album,
        Of::Playlist => PageKind::Playlist,
        Of::Podcast => PageKind::Podcast,
        _ => return None,
    };
    let liked = matches!(of, Of::Album | Of::Playlist).then_some(false);
    Some(Header {
        kind,
        label: "Playlist".into(),
        title: TITLE.into(),
        meta: "What there is on the page".into(),
        banner: kind == PageKind::Artist,
        liked,
        playlist_id: liked.map(|_| String::new()),
        ..Header::default()
    })
}
