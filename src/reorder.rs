//! Edit order: the user's own playlist with its songs dragged into a new
//! order, on its own page. The song rows get handles and a bar floats over
//! the list; nothing changes on YouTube Music until Save, which sends only
//! the songs that have to move. Undo takes back the last drag; Discard puts
//! the rows back as they were.
//!
//! After each drag the song rows take their new order in the page's model:
//! each song's row data moves to its new place, while what belongs to the
//! place (where it sits down the page, the transition gap under it) stays.
//! Leaving the page with songs moved keeps the drags, and Edit order on the
//! same playlist picks them up again.

use std::rc::Rc;

use slint::Model;
use tonearm_core::reorder;
use tonearm_core::undo::History;

use crate::{on_ui, App, Place, RowData};

/// Edit order while it is open.
pub(crate) struct Edit {
    /// The page it is on, as `page_key` gives it, and its playlist.
    key: String,
    playlist_id: String,
    /// The page rows the songs sit in, top to bottom.
    slots: Vec<usize>,
    /// Each song's page item and row, in the playlist's order when editing
    /// began.
    songs: Vec<(usize, RowData)>,
    /// Each song's place in the playlist (`setVideoId`), in that order.
    places: Vec<String>,
    drags: Vec<(usize, usize)>,
    history: History<Vec<(usize, usize)>>,
}

/// Drags not saved when the page was left, to pick up again: the page,
/// the songs' places, the drags.
#[derive(Default)]
pub(crate) struct Left(Option<(String, Vec<String>, Vec<(usize, usize)>)>);

impl App {
    /// Opens Edit order on the playlist on the page.
    pub(crate) fn reorder_open(self: &Rc<Self>) {
        if self.reorder.borrow().is_some() {
            return;
        }
        let Some(header) = self.page.borrow().header.clone() else { return };
        let Some(playlist_id) = header.playlist_id.clone() else { return };
        // The order is of all the songs, so all of them show, in the list's
        // own order: sorted by a column, the rows are not the order YouTube
        // Music has, and the moves sent would be worked out from the wrong one.
        self.clear_find();
        if self.page.borrow().sort != (0, false) {
            self.set_sort((0, false));
        }
        if self.page.borrow().continuation.is_some() {
            self.toast("The rest of the playlist is still loading. Try again in a moment.");
            return;
        }
        let Some(songs) = self.own_songs() else {
            self.toast("Some songs here can't be moved, so the order can't be changed.");
            return;
        };
        let mut slots = Vec::new();
        let mut rows = Vec::new();
        let mut places = Vec::new();
        for (id, row, place) in songs {
            let Some(data) = self.page.borrow().rows.row_data(row) else { return };
            slots.push(row);
            rows.push((id, data));
            places.push(place);
        }
        if rows.len() < 2 {
            self.toast("There's nothing to put in order here.");
            return;
        }
        // Drags left unsaved on this playlist, if its songs are the same.
        let key = self.page_key();
        let count = rows.len();
        let drags = match self.reorder_left.borrow_mut().0.take() {
            Some((k, p, d)) if k == key && p == places => d,
            _ => Vec::new(),
        };
        let resumed = !drags.is_empty();
        *self.reorder.borrow_mut() = Some(Edit { key, playlist_id, slots, songs: rows, places, drags, history: History::default() });
        self.ui.set_ro_count(count as i32);
        self.ui.set_ro_saving(false);
        self.reorder_refresh();
        self.ui.set_ro_open(true);
        if resumed {
            self.toast("Picked up where you left off");
        }
    }

    /// The playlist's own songs on the page (style 2), not the recommended
    /// ones under them: each one's page item, row and place in the playlist.
    /// None when one has no place, so none can be moved.
    pub(crate) fn own_songs(&self) -> Option<Vec<(usize, usize, String)>> {
        let songs = self.page_songs();
        let page = self.page.borrow();
        let mut own = Vec::new();
        for (id, item) in songs {
            let Some(Place::Row(row)) = page.places.get(id) else { return None };
            if page.rows.row_data(*row).is_some_and(|r| r.style == 2) {
                own.push((id, *row, item.set_video_id?));
            }
        }
        Some(own)
    }

    /// The song in row `from` was dropped above row `gap`, or under the last:
    /// Edit order opens with it moved there. Rows count the playlist's order,
    /// which moves picked up from before may have changed.
    pub(crate) fn reorder_drop(self: &Rc<Self>, from: usize, gap: usize) {
        self.reorder_open();
        let places = {
            let reorder = self.reorder.borrow();
            let Some(edit) = reorder.as_ref() else { return };
            let order = reorder::after_drags(edit.songs.len(), &edit.drags).order;
            let place = |song: usize| order.iter().position(|&s| s == song);
            place(from).zip(if gap < order.len() { place(gap) } else { Some(order.len()) })
        };
        let Some((from, gap)) = places else { return };
        let to = if gap > from { gap - 1 } else { gap };
        if to != from {
            self.reorder_dragged(from, to);
        }
    }

    /// Puts the song rows in the order the drags so far give, and the
    /// count, Undo and Redo to match.
    fn reorder_refresh(&self) {
        let reorder = self.reorder.borrow();
        let Some(edit) = reorder.as_ref() else { return };
        let state = reorder::after_drags(edit.songs.len(), &edit.drags);
        self.reorder_place(edit, &state.order, &state.was);
        self.ui.set_ro_moved(state.moved as i32);
        self.ui.set_ro_can_undo(edit.history.can_undo());
        self.ui.set_ro_can_redo(edit.history.can_redo());
    }

    /// Song `order[k]` into the `k`th song row.
    fn reorder_place(&self, edit: &Edit, order: &[usize], was: &[Option<usize>]) {
        let mut page = self.page.borrow_mut();
        // The rows as they are now, for art that came in since.
        let now: Vec<Option<RowData>> = edit.slots.iter().map(|&s| page.rows.row_data(s)).collect();
        let art_of = |id: i32| now.iter().flatten().find(|r| r.item.id == id).map(|r| r.item.clone());
        for (k, &song) in order.iter().enumerate() {
            let (id, data) = &edit.songs[song];
            // What belongs to the place stays with it.
            let here = &edit.songs[k].1;
            let mut row = data.clone();
            if let Some(item) = art_of(data.item.id) {
                row.item = item;
            }
            row.number = k as i32 + 1;
            row.was = was.get(k).copied().flatten().map_or(0, |w| w as i32 + 1);
            row.mix = here.mix.clone();
            row.mix_verified = here.mix_verified;
            row.top = here.top;
            row.heroes_before = here.heroes_before;
            row.mixed_before = here.mixed_before;
            row.wrapped_cards_before = here.wrapped_cards_before;
            let slot = edit.slots[k];
            page.rows.set_row_data(slot, row);
            if let Some(place) = page.places.get_mut(*id) {
                *place = Place::Row(slot);
            }
        }
    }

    pub(crate) fn reorder_dragged(&self, from: usize, to: usize) {
        if self.ui.get_ro_saving() {
            return;
        }
        if let Some(edit) = self.reorder.borrow_mut().as_mut() {
            edit.history.changed(edit.drags.clone());
            edit.drags.push((from, to));
        }
        self.reorder_refresh();
    }

    pub(crate) fn reorder_undo(&self) {
        if let Some(edit) = self.reorder.borrow_mut().as_mut() {
            if let Some(back) = edit.history.undo(edit.drags.clone()) {
                edit.drags = back;
            }
        }
        self.reorder_refresh();
    }

    pub(crate) fn reorder_redo(&self) {
        if let Some(edit) = self.reorder.borrow_mut().as_mut() {
            if let Some(again) = edit.history.redo(edit.drags.clone()) {
                edit.drags = again;
            }
        }
        self.reorder_refresh();
    }

    /// Discard: the rows as they were.
    pub(crate) fn reorder_discard(&self) {
        if let Some(edit) = self.reorder.borrow_mut().take() {
            let order: Vec<usize> = (0..edit.songs.len()).collect();
            self.reorder_place(&edit, &order, &[]);
        }
        self.ui.set_ro_open(false);
    }

    /// Save: the new order to YouTube Music, then the page again.
    pub(crate) fn reorder_save(self: &Rc<Self>) {
        let (playlist_id, before, after, key) = {
            let reorder = self.reorder.borrow();
            let Some(edit) = reorder.as_ref() else { return };
            let state = reorder::after_drags(edit.songs.len(), &edit.drags);
            let after: Vec<String> = state.order.iter().map(|&s| edit.places[s].clone()).collect();
            (edit.playlist_id.clone(), edit.places.clone(), after, edit.key.clone())
        };
        self.ui.set_ro_saving(true);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.reorder_playlist(&playlist_id, &before, &after);
            on_ui(move |app| {
                app.ui.set_ro_saving(false);
                match result {
                    Ok(_) => {
                        app.reorder.borrow_mut().take();
                        app.ui.set_ro_open(false);
                        app.toast_icon(crate::ToastIcon::Done, "Saved the new order");
                        // The page as YouTube Music has it now, if it's
                        // still the one open.
                        if app.page_key() == key {
                            app.reload_page();
                        }
                        app.sync_soon(&playlist_id);
                    }
                    Err(message) => app.toast_problem(format!("Couldn't save the new order. {message}")),
                }
            });
        });
    }

    /// The page is going: Edit order closes. Moves not saved are kept for
    /// Edit order on the same playlist, and the toast says so.
    pub(crate) fn reorder_leave(self: &Rc<Self>) {
        let Some(edit) = self.reorder.borrow_mut().take() else { return };
        self.ui.set_ro_open(false);
        if reorder::after_drags(edit.songs.len(), &edit.drags).moved == 0 {
            return;
        }
        self.reorder_left.borrow_mut().0 = Some((edit.key, edit.places, edit.drags));
        self.toast("Your new order isn't saved. Open Edit order again to carry on.");
    }
}
