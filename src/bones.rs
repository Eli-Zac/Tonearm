//! What stands in for a page while it loads: the page's own rows, made by the
//! code that makes the real ones (`App::shelf_rows`) out of made up songs and
//! cards, and drawn by the same components, which show only the room their
//! words take. So it can't come to look unlike the page.

use super::*;
use tonearm_core::bones::{page, shelf, Of};

/// What a page of the kind guessed from its link is made of.
fn kind_of(guess: i32) -> Option<Of> {
    Some(match guess {
        1 => Of::Artist,
        2 => Of::Album,
        3 => Of::Playlist,
        5 => Of::Podcast,
        _ => return None,
    })
}

/// The hero of a page on its way, of the kind its link says.
pub(crate) fn header(route: &Route, guess: i32, signed_in: bool) -> PageHeader {
    let Some(made_up) = kind_of(guess).and_then(|of| page(of).header) else { return PageHeader::default() };
    PageHeader {
        bones: true,
        can_play: true,
        can_shuffle: made_up.kind != PageKind::Podcast,
        has_list: made_up.liked.is_some(),
        can_follow: signed_in && made_up.kind == PageKind::Artist,
        links_coming: made_up.kind == PageKind::Artist,
        slim: matches!(route, Route::Browse { id, .. } if id.starts_with(liked_by::PREFIX)),
        ..detail::header_data(&made_up, signed_in)
    }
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
    /// The page's own rows are about to take over from their stand-ins:
    /// they fade in, but on a page that was there at once.
    pub(crate) fn arrive(&self) {
        const SEEN: Duration = Duration::from_millis(50);
        if self.stood_in.get().is_none_or(|since| since.elapsed() < SEEN) {
            return;
        }
        self.fade_in();
    }

    /// What is made in the next moment fades in.
    pub(crate) fn fade_in(&self) {
        self.ui.global::<Arriving>().set_now(true);
        // Long enough for the rows to be made, in the next frame or two.
        let ui = self.ui.as_weak();
        self.arriving.start(slint::TimerMode::SingleShot, Duration::from_millis(150), move || {
            if let Some(ui) = ui.upgrade() {
                ui.global::<Arriving>().set_now(false);
            }
        });
    }

    /// A shelf's stand-in rows, the first going at `at`, on a page of this kind.
    pub(crate) fn blank_shelf(self: &Rc<Self>, shelf: Shelf, at: usize, kind: Option<PageKind>) -> Vec<RowData> {
        // On an album its artist is named once, in the hero.
        let byline = "Its artist".to_string();
        let how = ShelfKind { kind, byline, wrap: false, first: true, searching: false };
        let mut made = Made::default();
        self.shelf_rows(shelf, at, &how, &mut made);
        blank(made.rows)
    }

    /// Fills the page just opened with what stands in for it. On Home its
    /// top, and any chips held up, are there already.
    pub(crate) fn stand_in_rows(self: &Rc<Self>, route: &Route, guess: i32) {
        self.stood_in.set(Some(Instant::now()));
        let rows = self.page.borrow().rows.clone();
        // Its songs have up and down marks.
        self.ui.set_chart(matches!(route, Route::Explore));
        let of = match (route, kind_of(guess)) {
            // There at once.
            (Route::Downloads, _) => return,
            (Route::Browse { id, .. }, _) if id == syncing::ALL => return,
            (Route::Home, _) => {
                self.blank_chips(&rows);
                return self.home_sections();
            }
            (_, Some(of)) => of,
            (Route::Search(_, tab), _) => Of::Search { all: *tab == 0 },
            (Route::Explore, _) => Of::Explore,
            _ => Of::Shelves,
        };
        let made_up = page(of);
        let kind = made_up.header.map(|h| h.kind);
        let mut shelves = made_up.shelves;
        match route {
            Route::Browse { id, .. } if id == "FEmusic_home" => self.blank_chips(&rows),
            Route::Library => {
                let cards = |title| shelf(title, Some(Layout::Cards), 12);
                let spotify = match self.settings.borrow().spotify_cookie.is_empty() {
                    true => spotify::connect_shelf(),
                    false => cards("Spotify"),
                };
                shelves = match self.client.signed_in() {
                    true => vec![spotify, cards("YouTube Music"), cards("Artists")],
                    false => vec![spotify, ytm_sign_in_shelf()],
                };
            }
            _ => {}
        }
        let mut made: Vec<RowData> = kind.map(|kind| head_rows(kind, true)).unwrap_or_default();
        for shelf in shelves {
            made.extend(self.blank_shelf(shelf, rows.row_count() + made.len(), kind));
        }
        if of == Of::Artist {
            self.blank_artist_column(route);
        }
        // A list in Mix mode: its songs' tempos and keys, and the room
        // between them for their transitions.
        if self.ui.get_header().mixing {
            for row in made.iter_mut().filter(|r| r.kind == 1) {
                (row.bpm, row.camelot, row.mix) = ("120".into(), "8A".into(), "Auto".into());
            }
        }
        // The chart's songs are videos.
        for row in made.iter_mut().filter(|r| matches!(route, Route::Explore) && r.kind == 1) {
            row.item.wide = true;
            // Signed in, Explore sends it without the songs' lengths.
            if self.client.signed_in() {
                row.item.duration = SharedString::default();
            }
        }
        // Numbered down the page, as its songs will be.
        for (number, row) in made.iter_mut().filter(|r| r.kind == 1 && r.number > 0).enumerate() {
            row.number = number as i32 + 1;
        }
        self.ui.set_list_dense(self.ui.get_header().has_list && tonearm_core::settings::list_compact());
        rows.extend(blank(made));
    }

    /// The column beside an artist's Popular, on its way.
    fn blank_artist_column(&self, route: &Route) {
        use tonearm_core::liked_by;
        // None of theirs is liked, as far as is known: no room kept for it.
        let none = match route {
            Route::Browse { id, .. } => {
                let page = match id.strip_prefix(detail::BY_NAME) {
                    Some(name) => liked_by::page_id(name, None, None),
                    None => liked_by::page_id("", Some(id), None),
                };
                liked_by::counted(&page) == Some(0)
            }
            _ => false,
        };
        let songs = self.client.signed_in() && !none;
        self.ui.set_artist_aside(ArtistAside {
            songs: if songs { "12 songs" } else { "" }.into(),
            songs_line: "Liked, by their name".into(),
            songs_bones: songs,
            latest: ItemData { id: -1, bones: true, title: "Its name".into(), card_line: "Album".into(), ..ItemData::default() },
            has_latest: true,
            latest_new: false,
        });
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
