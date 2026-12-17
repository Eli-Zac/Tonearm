//! A list page's own tools, at the right end of its header's actions: the
//! search in the page, which leaves out the songs that don't match, and the
//! sorts and views. Also the header's chips on a playlist of the user's own,
//! and an artist page's column of the listener's own.

use crate::innertube::model::{Item, PageKind};
use crate::{on_ui, App, ArtistAside, PageState, Place};
use slint::{ComponentHandle, Model};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The sorts a list offers, in its menu's order: the column, as
/// `PageState.sort` numbers them, and its name. The list's own order (0)
/// is named for the page, by `own_order_name`.
pub(crate) const SORTS: [(i32, &str); 5] = [(0, ""), (1, "Title"), (6, "Artist"), (2, "Album"), (5, "Duration")];

/// How long the liked songs read for an artist's column are trusted.
const LIKED_FRESH: Duration = Duration::from_secs(30 * 60);

/// Pages of Liked Music read at most, a hundred songs each.
const LIKED_PAGES: usize = 50;

thread_local! {
    /// The user's liked songs, as last read for an artist's column, and when.
    static LIKED: RefCell<Option<(Instant, Rc<Vec<Item>>)>> = const { RefCell::new(None) };
    /// A read of them is under way.
    static LIKED_READING: Cell<bool> = const { Cell::new(false) };
}

/// An item on the page, to the search in the page.
#[derive(Default)]
pub(crate) struct Found {
    /// Its words, lowercase, once a search has read them.
    text: Option<String>,
    hidden: bool,
}

impl App {
    /// Whether the list on the page mixes: it plays in the mix's order, so
    /// it can't be sorted.
    pub(crate) fn sort_locked(&self) -> bool {
        self.ui.get_header().mixing
    }

    /// The list's own order by name: an album's, or a playlist's own.
    pub(crate) fn own_order_name(&self) -> &'static str {
        match self.page.borrow().header.as_ref().map(|h| h.kind) {
            Some(PageKind::Album | PageKind::Single) => "Album order",
            _ => "Custom order",
        }
    }

    /// Tells the window the list's sort: its column, which way, and its name.
    pub(crate) fn show_sort(&self) {
        let (column, descending) = self.page.borrow().sort;
        let name = SORTS
            .iter()
            .find(|(sort, _)| *sort == column && *sort != 0)
            .map_or(self.own_order_name(), |(_, name)| *name);
        self.ui.set_sort_column(column);
        self.ui.set_sort_descending(descending);
        self.ui.set_sort_name(name.into());
    }

    /// A sort picked from the sort menu, rising.
    pub(crate) fn pick_sort(self: &Rc<Self>, column: i32) {
        if !self.sort_locked() {
            self.set_sort((column, false));
        }
    }

    /// Puts the list in an order and shows it so. Only its own order has
    /// transitions; any other needs all of the list, so loads the rest.
    pub(crate) fn set_sort(self: &Rc<Self>, sort: (i32, bool)) {
        self.page.borrow_mut().sort = sort;
        self.show_sort();
        self.apply_sort();
        self.show_mix_rows();
        if sort != (0, false) {
            self.load_more();
        }
    }

    /// Shows list pages in the Compact view or the List, from now on.
    pub(crate) fn set_list_view(&self, compact: bool) {
        self.disk.run(move || tonearm_core::settings::set_list_compact(compact));
        self.show_list_view(compact);
    }

    /// The page's songs in a view, if it is a list page: any other keeps
    /// its rows as they are.
    pub(crate) fn show_list_view(&self, compact: bool) {
        let dense = compact && self.ui.get_header().has_list;
        if self.ui.get_list_dense() != dense {
            self.ui.set_list_dense(dense);
            self.tally_rows();
        }
    }

    /// The search in the page, as typed: leaves out the list's songs that
    /// don't have every word of it in their title, artists or album. While
    /// it searches, the list shows no transitions and loads all its songs.
    /// Runs on every key typed, so it touches only the songs that change.
    pub(crate) fn find_in_page(self: &Rc<Self>, text: &str) {
        let find = text.trim().to_lowercase();
        if self.page.borrow().find == find {
            return;
        }
        let searching = !find.is_empty();
        self.page.borrow_mut().find = find;
        crate::ui_timing::time("page find", || {
            self.apply_find();
            self.tally_rows();
        });
        if searching {
            self.load_more();
        }
    }

    /// Hides the list's songs the search in the page leaves out, and shows
    /// the rest. Call again as more of the list comes.
    pub(crate) fn apply_find(&self) {
        let mut page = self.page.borrow_mut();
        let PageState { find, found, places, rows, .. } = &mut *page;
        found.resize_with(places.len(), Found::default);
        let words: Vec<&str> = find.split_whitespace().collect();
        for (place, found) in places.iter().zip(found) {
            let Place::Row(row) = place else { continue };
            if found.text.is_none() {
                let Some(data) = rows.row_data(*row).filter(|data| data.kind == 1) else { continue };
                let item = &data.item;
                found.text = Some(format!("{} {} {}", item.title, item.subtitle, item.album).to_lowercase());
            }
            let text = found.text.as_deref().unwrap_or_default();
            let hidden = !words.iter().all(|word| text.contains(word));
            if found.hidden != hidden {
                let Some(mut data) = rows.row_data(*row) else { continue };
                data.hidden = hidden;
                rows.set_row_data(*row, data);
                found.hidden = hidden;
            }
        }
    }

    /// Empties the search in the page, showing all its songs again.
    pub(crate) fn clear_find(self: &Rc<Self>) {
        self.ui.set_page_find("".into());
        self.find_in_page("");
    }

    /// Add songs, on a playlist of the user's own: scrolls to the songs to
    /// add under it.
    pub(crate) fn add_songs(&self) {
        let rows = self.page.borrow().rows.clone();
        // "Recommended", or on an empty playlist the words over its songs.
        // Places in the list drawn, which a search leaves songs out of.
        let shown = || rows.iter().filter(|row| !row.hidden);
        let found = shown().position(|row| row.kind == 8 || row.kind == 15);
        // They come once the whole playlist is in: until then to the end of
        // what is here, and on to them as they come (`show_recommended`).
        self.page.borrow_mut().add_asked = found.is_none();
        let Some(index) = found.or(shown().count().checked_sub(1)) else { return };
        self.ui.set_scroll_row(index as i32);
        // Asked again as the rows it passes are made and measured.
        for wait in [0, 60, 160] {
            let ui = self.ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(wait), move || {
                if let Some(ui) = ui.upgrade() {
                    ui.set_scroll_ask(ui.get_scroll_ask() + 1);
                }
            });
        }
    }

    /// The listener's own songs by the artist on the page: Liked Music,
    /// searched for the artist.
    pub(crate) fn your_songs(self: &Rc<Self>) {
        let Some(name) = self.page.borrow().header.as_ref().map(|h| h.title.clone()) else { return };
        self.open_browse("VLLM");
        self.ui.set_page_find(name.as_str().into());
        self.find_in_page(&name);
    }

    /// Fills an artist page's column. Its latest release, by its browse id
    /// and year, is on the page already; how many of the user's liked songs
    /// are the artist's comes once Liked Music has been read, which is kept
    /// a while for the next artist.
    pub(crate) fn show_artist_column(self: &Rc<Self>, latest: Option<(String, i32)>) {
        let mut aside = ArtistAside::default();
        if let Some((browse_id, year)) = latest {
            let page = self.page.borrow();
            let found = page.items.iter().zip(&page.places).find(|(item, _)| item.browse_id.as_deref() == Some(browse_id.as_str()));
            if let Some((_, Place::Card(model, index))) = found {
                if let Some(data) = model.row_data(*index) {
                    aside.latest = data;
                    aside.has_latest = true;
                    aside.latest_new = crate::innertube::out_this_year(year);
                }
            }
        }
        self.ui.set_artist_aside(aside);
        self.count_your_songs();
    }

    /// Counts the user's liked songs by the artist on the page into its
    /// column, reading Liked Music first if what was read is stale.
    fn count_your_songs(self: &Rc<Self>) {
        if !self.client.signed_in() {
            return;
        }
        let fresh = LIKED.with(|liked| {
            liked.borrow().as_ref().filter(|(at, _)| at.elapsed() < LIKED_FRESH).map(|(_, songs)| songs.clone())
        });
        let Some(songs) = fresh else {
            self.read_liked();
            return;
        };
        let Some(header) = self.page.borrow().header.clone().filter(|h| h.kind == PageKind::Artist) else { return };
        let name = header.title.to_lowercase();
        let theirs = |item: &Item| {
            item.artists.iter().any(|(artist, id)| {
                (id.is_some() && *id == header.channel_id) || artist.trim().to_lowercase() == name
            })
        };
        let count = songs.iter().filter(|item| theirs(item)).count();
        let mut aside = self.ui.get_artist_aside();
        if count > 0 {
            aside.songs = format!("{count} {}", if count == 1 { "song" } else { "songs" }).into();
            aside.songs_line = format!("Liked, by {}", header.title).into();
        } else {
            aside.songs = "".into();
        }
        self.ui.set_artist_aside(aside);
        self.tally_rows();
    }

    /// Reads Liked Music in the background, then counts the artist's songs
    /// in it for the page up by then.
    fn read_liked(self: &Rc<Self>) {
        if LIKED_READING.with(|reading| reading.replace(true)) {
            return;
        }
        let client = self.client.clone();
        self.api.run(move || {
            let mut songs = Vec::new();
            let mut next = client.browse("VLLM", None).map(|page| {
                songs.extend(page.shelves.into_iter().flat_map(|s| s.items));
                page.continuation
            });
            for _ in 1..LIKED_PAGES {
                let Ok(Some(token)) = next else { break };
                next = client.more(&token).map(|page| {
                    songs.extend(page.shelves.into_iter().flat_map(|s| s.items));
                    page.continuation
                });
            }
            let read = next.is_ok();
            on_ui(move |app| {
                LIKED_READING.with(|reading| reading.set(false));
                if read {
                    LIKED.with(|liked| *liked.borrow_mut() = Some((Instant::now(), Rc::new(songs))));
                    app.count_your_songs();
                }
            });
        });
    }
}
