//! A song dragged from any row or card in the window, and what it does where
//! it is dropped: a place in the queue or on a playlist's page, a playlist in
//! Quick access, or the Mix studio. The window draws and follows the drag
//! (`SongDrag` in ui/dragging.slint); which song it is is kept here, as the page
//! it came from may be gone by the time it is dropped.

use crate::{on_ui, same_song, App, AppWindow, Pointer, Shown, SongDrag, ToastIcon};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, DataTransfer, LogicalPosition, Model, Timer};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tonearm_core::innertube::model::Item;
use tonearm_core::innertube::SaveTarget;
use tonearm_core::queue::Added;
use tonearm_core::spotify;

/// The lists whose rows are places to drop in, as `SongDrag.list` has them.
const PAGE: i32 = 0;
const QUEUE: i32 = 1;
/// How long the answer to which playlists take songs is good for.
const FRESH: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(crate) struct SongDrags {
    held: Option<Held>,
    /// The playlists songs can be added to, once asked for, and when.
    takers: HashSet<String>,
    asked: Option<Instant>,
}

struct Held {
    item: Item,
    /// The list it is a row of, and which row.
    from: Option<(i32, usize)>,
}

fn bare(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

pub(crate) fn install(app: &Rc<App>) {
    let ui = app.ui.global::<SongDrag>();
    let mut data = DataTransfer::default();
    data.set_plain_text("song".into());
    ui.set_data(data);
    let of = |app: &Rc<App>| Rc::downgrade(app);

    let weak = of(app);
    ui.on_picked(move |source, id| {
        if let Some(app) = weak.upgrade() {
            app.song_picked(source, id.max(0) as usize);
        }
    });
    let weak = of(app);
    ui.on_page_takes(move || weak.upgrade().is_some_and(|app| app.page_takes_songs()));
    let weak = of(app);
    ui.on_into_queue(move |gap| dropped(&weak, move |app, held| app.song_into_queue(held, usize::try_from(gap).ok())));
    let weak = of(app);
    ui.on_into_page(move |gap| dropped(&weak, move |app, held| app.song_into_page(held, gap.max(0) as usize)));
    let weak = of(app);
    ui.on_into_pin(move |slot| dropped(&weak, move |app, held| app.song_into_pin(held, slot.max(0) as usize)));
    let weak = of(app);
    ui.on_into_studio(move |side| dropped(&weak, move |app, held| app.studio_put(side.clamp(0, 1) as usize, held.item)));
    let weak = of(app);
    ui.on_hold_pin(move |slot| {
        let weak = weak.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(app) = weak.upgrade() {
                app.song_held_over_pin(slot.max(0) as usize);
            }
        });
    });
    // What is under the still mouse changed: it hears of the mouse again.
    let weak = app.ui.as_weak();
    ui.on_scrolled(move || {
        let weak = weak.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade() {
                let at = ui.global::<Pointer>();
                let position = LogicalPosition::new(at.get_x(), at.get_y());
                ui.window().dispatch_event(WindowEvent::PointerMoved { position });
            }
        });
    });
}

/// Acts on a drop once its event is over: what it changes may take away the
/// row the event is in.
fn dropped(weak: &std::rc::Weak<App>, act: impl FnOnce(&Rc<App>, Held) + 'static) {
    let Some(app) = weak.upgrade() else { return };
    let Some(held) = app.song_drag.borrow_mut().held.take() else { return };
    Timer::single_shot(Duration::ZERO, move || act(&app, held));
}

fn end(ui: &AppWindow) {
    let drag = ui.global::<SongDrag>();
    drag.set_on(false);
    drag.set_list(-1);
    drag.set_row(-1);
}

/// The mouse button was let go. The drop itself is yet to be heard of.
pub(crate) fn let_go(weak: slint::Weak<AppWindow>) {
    Timer::single_shot(Duration::ZERO, move || {
        if let Some(ui) = weak.upgrade() {
            end(&ui);
        }
    });
}

/// Gives the drag up, dropping the song nowhere.
pub(crate) fn cancel(ui: &AppWindow) {
    if ui.global::<SongDrag>().get_on() {
        ui.window().dispatch_event(WindowEvent::PointerExited);
        end(ui);
    }
}

impl App {
    fn song_picked(self: &Rc<Self>, source: i32, id: usize) {
        let Some(item) = self.item_at(source, id).filter(|item| item.video_id.is_some()) else { return };
        let from = match source {
            0 => self.own_row(id).map(|row| (PAGE, row)),
            1 => self.player.borrow().up_next_row(id).map(|row| (QUEUE, row)),
            _ => None,
        };
        let ui = self.ui.global::<SongDrag>();
        let artist = item.artist_line();
        ui.set_title(if artist.is_empty() { item.title.clone() } else { format!("{} • {artist}", item.title) }.into());
        let (list, row) = from.map_or((-1, -1), |(list, row)| (list, row as i32));
        ui.set_list(list);
        ui.set_row(row);
        ui.set_queue_places(list == QUEUE || !(self.party_guest() || self.connect_showing()));
        ui.set_on(true);
        self.ask_takers(&item);
        self.song_drag.borrow_mut().held = Some(Held { item, from });
    }

    /// Which row of the user's own playlist page item `id` is, in its order.
    fn own_row(&self, id: usize) -> Option<usize> {
        if !self.page_takes_songs() {
            return None;
        }
        self.own_songs()?.iter().position(|(song, ..)| *song == id)
    }

    /// Whether the page is a playlist of the user's own, all of it there and
    /// in its own order, so that a place on it is a place in the playlist.
    fn page_takes_songs(&self) -> bool {
        let page = self.page.borrow();
        self.ui.get_ro_can_lift()
            && page.sort == (0, false)
            && page.find.is_empty()
            && page.continuation.is_none()
            && !page.loading_more
            && page.header.as_ref().and_then(|h| h.playlist_id.as_deref()).is_some_and(|id| id != spotify::LIKED)
    }

    // ------------------------------------------------------ Quick access

    /// Whether a dragged song can go into this pin.
    pub(crate) fn takes_songs(&self, pin: &Item) -> bool {
        self.song_drag.borrow().taker(pin).is_some()
    }

    /// Asks which playlists take songs, unless that was asked lately.
    fn ask_takers(self: &Rc<Self>, item: &Item) {
        {
            let mut drags = self.song_drag.borrow_mut();
            if drags.asked.is_some_and(|at| at.elapsed() < FRESH) {
                return;
            }
            drags.asked = Some(Instant::now());
        }
        let (client, item) = (self.client.clone(), item.clone());
        self.api.run(move || {
            let lists = client.save_choices(&item);
            on_ui(move |app| match lists {
                Ok(lists) => {
                    app.song_drag.borrow_mut().takers = lists.into_iter().map(|list| list.id).collect();
                    app.show_takers();
                }
                Err(_) => app.song_drag.borrow_mut().asked = None,
            });
        });
    }

    fn show_takers(&self) {
        let rows = self.pinned_rows.borrow();
        for (row, mut kind) in rows.kinds.iter().enumerate() {
            // A row's data has the pin's place in the list as its id.
            let Some(id) = rows.model.row_data(row).map(|data| data.id as usize).filter(|_| !kind.folder) else { continue };
            kind.takes = self.quick_access.borrow().items().get(id).is_some_and(|pin| self.takes_songs(pin));
            rows.kinds.set_row_data(row, kind);
        }
        self.ui.global::<SongDrag>().set_pins_known(true);
    }

    fn song_into_pin(self: &Rc<Self>, held: Held, slot: usize) {
        let Some(pin) = self.item_at(4, slot) else {
            // A folder opens, to pick from what is in it.
            self.song_held_over_pin(slot);
            return;
        };
        let Some(id) = self.song_drag.borrow().taker(&pin) else { return };
        let liked = id == crate::save_to::LIKED;
        let target = SaveTarget { id, title: pin.title.clone(), ..SaveTarget::default() };
        if liked {
            self.toast_icon(ToastIcon::Playlist, format!("Added to {}", pin.title));
        } else {
            self.tick_player_for(&held.item);
        }
        self.save_changes(held.item, vec![(target, true)]);
    }

    /// Held over it a moment: a playlist's page opens, or a folder.
    fn song_held_over_pin(self: &Rc<Self>, slot: usize) {
        match self.pinned_row(slot) {
            Some(Shown::Folder(name)) if self.pinned_rows.borrow().open.contains(&name) => return,
            Some(Shown::Folder(_)) => {}
            Some(Shown::Pin(_)) => {
                let Some(pin) = self.item_at(4, slot).filter(|pin| self.takes_songs(pin)) else { return };
                let open = self.page.borrow().header.as_ref().and_then(|h| h.playlist_id.clone());
                if open.as_deref().map(bare) == pin.browse_id.as_deref().map(bare) {
                    return;
                }
                // The page it is a row of goes.
                self.forget_page_row();
            }
            None => return,
        }
        self.open_pinned(slot);
    }

    fn forget_page_row(&self) {
        if let Some(held) = self.song_drag.borrow_mut().held.as_mut() {
            held.from = held.from.filter(|(list, _)| *list != PAGE);
        }
        let ui = self.ui.global::<SongDrag>();
        if ui.get_list() == PAGE {
            ui.set_list(-1);
            ui.set_row(-1);
        }
    }

    // ------------------------------------------------------------- queue

    /// Dropped above row `gap` of "Next up" or under its last, or with none on
    /// the queue as a whole.
    fn song_into_queue(self: &Rc<Self>, held: Held, gap: Option<usize>) {
        // Dropped anywhere in a Party's queue the votes order, it is one more.
        let Some(gap) = gap.filter(|_| !self.party_by_votes()) else { return self.add_to_queue(held.item) };
        if let Some((QUEUE, row)) = held.from {
            // The queue may have gone on meanwhile.
            let Some(from) = self.up_next_row_of(&held.item, row) else { return };
            self.move_up_next(from, if gap > from { gap - 1 } else { gap });
            return;
        }
        if gap == 0 {
            return self.play_next(held.item);
        }
        if self.party_guest() || self.connect_showing() {
            return self.add_to_queue(held.item);
        }
        let Some(id) = held.item.video_id.clone() else { return };
        // Above a song it goes in at that song's place; above a heading or
        // under the last, after the song before.
        let at = {
            let player = self.player.borrow();
            let place = |row: usize| player.up_next_at.row_data(row).and_then(|at| usize::try_from(at).ok());
            match place(gap) {
                Some(at) => Some(at),
                None => (0..gap).rev().find_map(place).map(|at| at + 1).filter(|at| *at != player.queue.queued_end()),
            }
        };
        // Under the songs queued by hand, it is one more of them.
        let Some(at) = at else { return self.add_to_queue(held.item) };
        let title = held.item.title.clone();
        // One waiting already only moves: it stays whoever's it was.
        let fresh = !self.party_waiting(&id);
        let added = self.player.borrow_mut().queue.put_at(at, held.item, |song| same_song(song, &id));
        if added == Added::Playing {
            return self.toast("That is playing now");
        }
        if fresh {
            self.party_added(id, None);
        }
        self.rebuild_queue_model();
        self.prefetch_next();
        self.toast_icon(ToastIcon::Queue, format!("Added {title} to the queue"));
    }

    /// The row of "Next up" a song is in now, `row` if it still is.
    fn up_next_row_of(&self, item: &Item, row: usize) -> Option<usize> {
        let player = self.player.borrow();
        let is_it = |row: &usize| {
            let place = player.up_next_at.row_data(*row).and_then(|at| usize::try_from(at).ok());
            place.and_then(|at| player.queue.items().get(at)).is_some_and(|song| song.video_id == item.video_id)
        };
        Some(row).filter(is_it).or_else(|| (0..player.up_next_at.row_count()).find(is_it))
    }

    // -------------------------------------------------- a playlist's page

    fn song_into_page(self: &Rc<Self>, held: Held, gap: usize) {
        if let Some((PAGE, row)) = held.from {
            self.reorder_drop(row, gap);
            return;
        }
        let list = self.page.borrow().header.as_ref().and_then(|h| Some((h.playlist_id.clone()?, h.title.clone())));
        let Some((playlist, title)) = list else { return };
        let Some(songs) = self.own_songs() else {
            return self.toast("Some songs here can't be moved, so none can be added between them.");
        };
        let before: Vec<String> = songs.into_iter().map(|(.., place)| place).collect();
        let (client, item, key) = (self.client.clone(), held.item, self.page_key());
        self.tick_player_for(&item);
        self.api.run(move || {
            let added = client.add_song_placed(&playlist, &item);
            // It joins at the end, and moves from there.
            let moved = match &added {
                Ok(Some(place)) if gap < before.len() => {
                    let mut after = before.clone();
                    after.insert(gap, place.clone());
                    let mut now = before;
                    now.push(place.clone());
                    client.reorder_playlist(&playlist, &now, &after).map(|_| ())
                }
                _ => Ok(()),
            };
            on_ui(move |app| {
                match added {
                    Err(message) => return app.toast_problem(message),
                    Ok(None) => return app.toast_icon(ToastIcon::Playlist, format!("Already in {title}")),
                    Ok(Some(_)) => {}
                }
                app.playlists_changed();
                app.sync_soon(&playlist);
                app.forget_page(&playlist);
                if app.page_key() == key {
                    app.reload_page();
                }
                match moved {
                    Ok(()) => app.toast_icon(ToastIcon::Playlist, format!("Added to {title}")),
                    Err(message) => app.toast_problem(format!("Added to the end of {title}. {message}")),
                }
            });
        });
    }
}

impl SongDrags {
    /// The playlist a pin stands for, if it takes songs, as they are added
    /// to it by.
    fn taker(&self, pin: &Item) -> Option<String> {
        let id = pin.browse_id.as_deref().or(pin.playlist_id.as_deref()).map(bare)?;
        self.takers.contains(id).then(|| id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_takes_songs_when_its_playlist_does() {
        let ours = ["PLours", "LM", "spotify:playlist:abc", spotify::LIKED];
        let drags = SongDrags { takers: ours.into_iter().map(str::to_string).collect(), ..SongDrags::default() };
        let taker = |browse: &str| drags.taker(&Item { browse_id: Some(browse.into()), ..Item::default() });
        // A page's id has "VL" before the playlist's.
        assert_eq!(taker("VLPLours").as_deref(), Some("PLours"));
        assert_eq!(taker("VLLM").as_deref(), Some("LM"));
        assert_eq!(taker("spotify:playlist:abc").as_deref(), Some("spotify:playlist:abc"));
        assert_eq!(taker(spotify::LIKED).as_deref(), Some(spotify::LIKED));
        assert_eq!(taker("VLPLtheirs"), None);
        assert_eq!(taker("MPREalbum"), None);
    }
}
