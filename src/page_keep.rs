//! Pages as last shown, so one opened again is there at once.
//!
//! The kept copy shows first and the page is asked for again behind it. When
//! that differs, it takes the copy's place, but only while the page sits
//! untouched at its top; otherwise it is there the next time.

use crate::{spotify, App, Route};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use slint::Model;
use tonearm_core::innertube::model::Page;

/// A page asked for this recently isn't asked for again.
const FRESH: Duration = Duration::from_secs(15);
/// Nor are search results for this long: they'd only change order.
const SEARCH_FRESH: Duration = Duration::from_secs(10 * 60);
/// As many pages as are kept, the oldest going first.
const MOST: usize = 60;

#[derive(Clone)]
struct Kept {
    page: Page,
    /// A Spotify playlist's songs, to match the ones not matched yet.
    tracks: Vec<spotify::Track>,
    at: Instant,
    /// Something in the app may have changed it: asked for again however
    /// recent it is.
    stale: bool,
}

thread_local! {
    static PAGES: RefCell<HashMap<String, Kept>> = RefCell::new(HashMap::new());
    /// Goes up with each change made in the app. A page asked for before
    /// one isn't kept, as it may be without it.
    static CHANGES: Cell<u64> = const { Cell::new(0) };
}

/// Where a page is kept. None for those that are kept elsewhere or made here.
fn key(route: &Route) -> Option<String> {
    match route {
        Route::Explore => Some("explore".into()),
        Route::Browse { id, .. } if id == "FEmusic_home" => None,
        Route::Browse { id, params } => Some(format!("page|{id}|{}", params.as_deref().unwrap_or_default())),
        Route::Search(query, tab) => Some(format!("search|{tab}|{query}")),
        Route::Home | Route::Library | Route::Downloads | Route::Cover(_) => None,
    }
}

/// What a page shows, without the links and tokens that differ each time it
/// is asked for. A Spotify page's matches are left out too, as they come in
/// while it is open.
fn looks(page: &Page, matches: bool) -> String {
    let mut out = String::new();
    if let Some(h) = &page.header {
        out += &format!("{:?}", (&h.title, &h.byline, &h.meta, &h.about, h.liked, h.subscribed, h.members.len()));
    }
    for shelf in &page.shelves {
        out += &format!("\n{:?}", shelf.title);
        for i in &shelf.items {
            out += &format!("{:?}", (&i.title, &i.set_video_id, &i.browse_id));
            if matches {
                out += &format!("{:?}", (&i.subtitle, &i.video_id));
            }
        }
    }
    out
}

/// What asking for a page began with, for `App::page_came`.
pub(crate) struct Asked {
    route: Route,
    generation: u64,
    changes: u64,
    /// The kept copy is on screen already.
    pub(crate) behind: bool,
}

/// Forgets every page: another account, or signed out.
pub(crate) fn forget_all() {
    CHANGES.set(CHANGES.get() + 1);
    PAGES.with_borrow_mut(HashMap::clear);
}

/// Something changed in the app that other pages may show: they are asked
/// for again when next opened, behind their kept copy.
pub(crate) fn changed() {
    CHANGES.set(CHANGES.get() + 1);
    PAGES.with_borrow_mut(|pages| pages.values_mut().for_each(|kept| kept.stale = true));
}

pub(crate) fn forget(route: &Route) {
    if let Some(key) = key(route) {
        PAGES.with_borrow_mut(|pages| pages.remove(&key));
    }
}

/// Where each page of the history was scrolled to when it was left, by its
/// place there: the row at its top, and how far into it. Back and Forward find
/// it as it was, as on the phone.
#[derive(Default)]
pub(crate) struct Spots {
    left: RefCell<HashMap<usize, (i32, f32)>>,
    /// The place in the history of the page on screen.
    pub(crate) on: Cell<usize>,
    /// Back or Forward was pressed: the next page opened is one left before.
    pub(crate) returning: Cell<bool>,
}

impl Spots {
    /// Leaves the page on screen at `spot`, or at its top.
    fn leave(&self, spot: Option<(i32, f32)>) {
        let mut left = self.left.borrow_mut();
        match spot {
            Some(spot) => left.insert(self.on.get(), spot),
            None => left.remove(&self.on.get()),
        };
    }

    /// Where the page now on screen was left, if it is one gone back to. A
    /// new page takes the place of all that were after the one it is from.
    fn found(&self, returning: bool) -> Option<(i32, f32)> {
        let on = self.on.get();
        let mut left = self.left.borrow_mut();
        if !returning {
            left.retain(|place, _| *place < on);
        }
        left.get(&on).copied()
    }
}

impl App {
    /// Opens a page: at its top, or where it was left on going back to it
    /// while it is still kept. One that has to load again starts at its top.
    pub(crate) fn open(self: &Rc<Self>, route: Route, push: bool) {
        let returning = self.spots.returning.take();
        let scrolled = self.ui.get_ro_scroll() < 0.0;
        self.spots.leave(scrolled.then(|| (self.ui.get_page_row(), self.ui.get_page_past())));
        let before = self.page.borrow().generation;
        self.open_page(route, push);
        if self.page.borrow().generation == before {
            return;
        }
        let Some((row, past)) = self.spots.found(returning) else { return };
        let rows = self.page.borrow().rows.row_count() as i32;
        if rows > 0 && !self.ui.get_loading() {
            self.scroll_to(row.min(rows - 1), past);
        }
    }

    /// Forgets the page open now, which just changed, and has the others
    /// asked for again.
    pub(crate) fn forget_open_page(&self) {
        changed();
        if let Some(route) = self.history.borrow().last() {
            forget(route);
        }
    }

    /// Shows the kept copy of a page, if there is one. None when that is
    /// recent enough to leave it at that.
    pub(crate) fn show_kept(self: &Rc<Self>, generation: u64, route: &Route) -> Option<Asked> {
        let kept = key(route).and_then(|key| PAGES.with_borrow(|pages| pages.get(&key).cloned()));
        let mut asked = Asked { route: route.clone(), generation, changes: CHANGES.get(), behind: false };
        let Some(mut kept) = kept else { return Some(asked) };
        asked.behind = true;
        if !kept.tracks.is_empty() {
            // Songs matched since it was kept play from it too.
            spotify::match_known(&mut kept.page, &kept.tracks);
        }
        self.show(generation, Ok(kept.page));
        if let (Route::Browse { id, .. }, false) = (route, kept.tracks.is_empty()) {
            self.spotify_shown(generation, id.clone(), kept.tracks);
        }
        let fresh = if matches!(route, Route::Search(..)) { SEARCH_FRESH } else { FRESH };
        (kept.stale || kept.at.elapsed() >= fresh).then_some(asked)
    }

    /// A page that was asked for: kept, and shown unless the copy on screen
    /// says the same.
    pub(crate) fn page_came(self: &Rc<Self>, asked: Asked, result: Result<(Page, Vec<spotify::Track>), String>) {
        let Asked { route, generation, changes, behind } = asked;
        let (page, tracks) = match result {
            Ok(came) => came,
            // The kept copy stays when there is no reaching the new one.
            Err(_) if behind => return,
            Err(message) => return self.show(generation, Err(message)),
        };
        let matches = !matches!(&route, Route::Browse { id, .. } if id.starts_with(spotify::PREFIX));
        let mut differs = true;
        if let (Some(key), true) = (key(&route), changes == CHANGES.get()) {
            PAGES.with_borrow_mut(|pages| {
                let before = pages.remove(&key);
                differs = before.is_none_or(|b| looks(&b.page, matches) != looks(&page, matches));
                // One with nothing on it is asked for afresh each time.
                if page.shelves.iter().any(|s| !s.items.is_empty()) {
                    if pages.len() >= MOST {
                        if let Some(oldest) = pages.iter().min_by_key(|(_, k)| k.at).map(|(key, _)| key.clone()) {
                            pages.remove(&oldest);
                        }
                    }
                    let kept = Kept { page: page.clone(), tracks: tracks.clone(), at: Instant::now(), stale: false };
                    pages.insert(key, kept);
                }
            });
        } else if behind {
            return;
        }
        if behind {
            if differs && self.page_untouched(generation) {
                self.open(route, false);
            }
            return;
        }
        self.show(generation, Ok(page));
        if let (Route::Browse { id, .. }, false) = (&route, matches) {
            self.spotify_shown(generation, id.clone(), tracks);
        }
    }

    /// Whether the page can be swapped for a newer one without anybody
    /// losing their place: it is the one in view, at its top, in its own
    /// order, with nothing being edited.
    pub(crate) fn page_untouched(&self, generation: u64) -> bool {
        let page = self.page.borrow();
        page.generation == generation
            && page.sort == (0, false)
            && self.ui.get_page_at_top()
            && self.reorder.borrow().is_none()
            && !crate::covers_page(self.ui.get_nav())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonearm_core::innertube::model::{Item, Shelf};

    fn page(title: &str, video: Option<&str>) -> Page {
        let item = Item { title: title.into(), video_id: video.map(Into::into), ..Item::default() };
        Page { shelves: vec![Shelf { items: vec![item], ..Shelf::default() }], ..Page::default() }
    }

    #[test]
    fn a_new_token_is_no_change_but_a_new_song_is() {
        let before = page("Everlong", Some("a"));
        let token = Page { continuation: Some("next".into()), ..before.clone() };
        assert_eq!(looks(&before, true), looks(&token, true));
        assert_ne!(looks(&before, true), looks(&page("Tour", Some("a")), true));
    }

    #[test]
    fn a_spotify_song_being_matched_is_no_change() {
        let (before, matched) = (page("Everlong", None), page("Everlong", Some("a")));
        assert_eq!(looks(&before, false), looks(&matched, false));
        assert_ne!(looks(&before, true), looks(&matched, true));
    }

    #[test]
    fn a_page_gone_back_to_is_where_it_was_left() {
        let spots = Spots::default();
        let go = |from: Option<(i32, f32)>, to: usize, returning: bool| {
            spots.leave(from);
            spots.on.set(to);
            spots.found(returning)
        };
        assert_eq!(go(Some((9, 4.0)), 1, false), None);
        assert_eq!(go(Some((3, 0.0)), 0, true), Some((9, 4.0)));
        assert_eq!(go(Some((9, 4.0)), 1, true), Some((3, 0.0)));
        // Left at its top, and another page opened where one was before.
        assert_eq!(go(None, 0, true), Some((9, 4.0)));
        assert_eq!(go(None, 1, false), None);
        assert_eq!(go(None, 0, true), None);
    }

    #[test]
    fn each_tab_and_page_is_kept_apart() {
        let browse = |id: &str, params: Option<&str>| key(&Route::Browse { id: id.into(), params: params.map(Into::into) });
        assert_ne!(key(&Route::Search("you".into(), 0)), key(&Route::Search("you".into(), 1)));
        assert_ne!(browse("UC1", None), browse("UC1", Some("albums")));
        assert_eq!(browse("FEmusic_home", None), None);
    }
}
