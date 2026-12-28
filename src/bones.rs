//! What stands in for a page while it loads: the page's own rows, made by the
//! code that makes the real ones (`App::shelf_rows`) out of made up songs and
//! cards, and drawn by the same components, which show only the room their
//! words take. So it can't come to look unlike the page.

use super::*;
use tonearm_core::explore;

/// The page title's stand-in, for a page whose name isn't known yet.
pub(crate) const TITLE: &str = "Some page's title";

/// A made up song or card, its words as long as such words are.
pub(crate) fn item(seed: usize) -> Item {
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
pub(crate) fn shelf(title: &str, layout: Option<Layout>, count: usize) -> Shelf {
    Shelf {
        title: title.into(),
        carousel: layout.is_some(),
        layout: layout.unwrap_or_default(),
        items: (0..count).map(item).collect(),
        more: None,
    }
}

fn kind_of(guess: i32) -> Option<PageKind> {
    Some(match guess {
        1 => PageKind::Artist,
        2 => PageKind::Album,
        3 => PageKind::Playlist,
        5 => PageKind::Podcast,
        _ => return None,
    })
}

/// The hero of a page on its way, of the kind its link says.
pub(crate) fn header(route: &Route, guess: i32, signed_in: bool) -> PageHeader {
    let Some(kind) = kind_of(guess) else { return PageHeader::default() };
    let liked = matches!(kind, PageKind::Album | PageKind::Playlist).then_some(false);
    let made_up = Header {
        kind,
        label: "Playlist".into(),
        title: "Some page's title".into(),
        meta: "What there is on the page".into(),
        banner: kind == PageKind::Artist,
        liked,
        playlist_id: liked.map(|_| String::new()),
        ..Header::default()
    };
    PageHeader {
        bones: true,
        can_play: true,
        can_shuffle: kind != PageKind::Podcast,
        has_list: liked.is_some(),
        slim: matches!(route, Route::Browse { id, .. } if id.starts_with(liked_by::PREFIX)),
        ..detail::header_data(&made_up, signed_in)
    }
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

/// Marks rows as stand-ins: no pictures, and nothing to play or open.
fn blank(rows: Vec<RowData>) -> Vec<RowData> {
    let item = |item: ItemData| ItemData {
        bones: true,
        has_art: false,
        art: Image::default(),
        song: false,
        pending: false,
        key: SharedString::default(),
        ..item
    };
    rows.into_iter()
        .map(|row| RowData {
            bones: true,
            item: item(row.item),
            cards: ModelRc::new(VecModel::from(row.cards.iter().map(item).collect::<Vec<_>>())),
            backdrop: Image::default(),
            // Tonearm Mixes' card, as the strip it nearly always is.
            style: if row.kind == 18 { 3 } else { row.style },
            ..row
        })
        .collect()
}

/// Takes the stand-ins off the page; whether there were any.
pub(crate) fn clear(rows: &VecModel<RowData>) -> bool {
    let before = rows.row_count();
    for row in (0..before).rev() {
        if rows.row_data(row).is_some_and(|r| r.bones) {
            rows.remove(row);
        }
    }
    rows.row_count() < before
}

impl App {
    /// A shelf's stand-in rows, on a page of this kind.
    pub(crate) fn blank_shelf(self: &Rc<Self>, shelf: Shelf, kind: Option<PageKind>) -> Vec<RowData> {
        // On an album its artist is named once, in the hero.
        let byline = "Its artist".to_string();
        let how = ShelfKind { kind, byline, wrap: false, first: true, searching: false, blank: true };
        let mut made = Made::default();
        self.shelf_rows(shelf, 0, &how, &mut made);
        blank(made.rows)
    }

    /// Fills the page just opened with what stands in for it. On Home its
    /// top, and any chips held up, are there already.
    pub(crate) fn stand_in_rows(self: &Rc<Self>, route: &Route, guess: i32) {
        let rows = self.page.borrow().rows.clone();
        let kind = kind_of(guess);
        const CARDS: Option<Layout> = Some(Layout::Cards);
        // Its songs have up and down marks.
        self.ui.set_chart(matches!(route, Route::Explore));
        let shelves = match (route, kind) {
            // There at once.
            (Route::Downloads, _) => return,
            (Route::Browse { id, .. }, _) if id == syncing::ALL => return,
            (Route::Home, _) => {
                self.blank_chips(&rows);
                return self.home_sections();
            }
            (Route::Browse { id, .. }, _) if id == "FEmusic_home" => {
                self.blank_chips(&rows);
                (0..3).map(|_| shelf(TITLE, CARDS, 12)).collect()
            }
            (_, Some(PageKind::Artist)) => {
                vec![songs(innertube::POPULAR, 5, true, true), shelf("Albums", CARDS, 12), shelf("Singles & EPs", CARDS, 12)]
            }
            (_, Some(PageKind::Podcast)) => {
                let mut episodes = shelf("", None, 4);
                for episode in &mut episodes.items {
                    episode.episode = true;
                    episode.about = "What the episode is about, in a line or two of the words its show gives it.".into();
                }
                vec![episodes]
            }
            (_, Some(kind)) => vec![songs("", 14, kind == PageKind::Album, kind == PageKind::Playlist)],
            (Route::Search(_, tab), _) => {
                let mut found = shelf("Songs", None, 14);
                if *tab > 0 {
                    found.title.clear();
                }
                for song in &mut found.items {
                    song.duration.clear();
                }
                let top = (*tab == 0).then(|| shelf(search_results::TOP, None, 1));
                top.into_iter().chain([found]).collect()
            }
            (Route::Explore, _) => {
                // Its own pages lead it, the same three each time.
                let mut tiles = shelf("", CARDS, 3);
                for (tile, name) in tiles.items.iter_mut().zip(["New releases", "Charts", "Moods & genres"]) {
                    *tile = Item { title: name.into(), ..Item::default() };
                }
                vec![tiles, shelf(explore::CHART_TITLE, None, explore::CHART_ROWS), shelf(TITLE, CARDS, 12)]
            }
            (Route::Library, _) => {
                let spotify = match self.settings.borrow().spotify_cookie.is_empty() {
                    true => spotify::connect_shelf(),
                    false => shelf("Spotify", CARDS, 12),
                };
                let youtube = match self.client.signed_in() {
                    true => vec![shelf("YouTube Music", CARDS, 12), shelf("Artists", CARDS, 12)],
                    false => vec![ytm_sign_in_shelf()],
                };
                std::iter::once(spotify).chain(youtube).collect()
            }
            _ => (0..3).map(|_| shelf(TITLE, CARDS, 12)).collect(),
        };
        let mut made: Vec<RowData> = kind.map(|kind| head_rows(kind, true)).unwrap_or_default();
        for shelf in shelves {
            made.extend(self.blank_shelf(shelf, kind));
        }
        // The chart's songs are videos.
        for row in made.iter_mut().filter(|r| matches!(route, Route::Explore) && r.kind == 1) {
            row.item.wide = true;
        }
        // Numbered down the page, as its songs will be.
        for (number, row) in made.iter_mut().filter(|r| r.kind == 1 && r.number > 0).enumerate() {
            row.number = number as i32 + 1;
        }
        self.ui.set_list_dense(self.ui.get_header().has_list && tonearm_core::settings::list_compact());
        rows.extend(blank(made));
    }

    /// Home's mood chips on their way, where none are held up.
    fn blank_chips(&self, rows: &VecModel<RowData>) {
        if rows.iter().any(|row| row.kind == 12) {
            return;
        }
        let words = ["Podcasts", "Energise", "Feel good", "Relax", "Workout", "Commute", "Romance", "Party", "Sad", "Focus", "Sleep"];
        let chips: Vec<_> =
            words.iter().map(|title| innertube::model::Chip { title: title.to_string(), ..Default::default() }).collect();
        rows.extend(blank(vec![chip_row(&chips)]));
    }
}
