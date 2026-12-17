//! Add to playlist, as a picker: every playlist the song can be saved to,
//! with a tick on the ones it is in already, a box to find one by name and
//! New playlist at the top. Ticks are changed freely and saved together on
//! Done; Cancel leaves everything as it was. Liked Music stands for the
//! song's like, so ticking it likes the song.

use crate::{on_ui, App, SaveRow, Target};
use slint::{Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use tonearm_core::innertube::model::Item;
use tonearm_core::innertube::SaveTarget;

/// YouTube Music's id for Liked Music in its list.
const LIKED: &str = "LM";

struct Picker {
    item: Item,
    targets: Vec<SaveTarget>,
    /// Ticked now, beside `targets`.
    on: Vec<bool>,
    query: String,
    /// Counts up each time the picker opens, so a late answer or picture
    /// for an earlier one is dropped.
    generation: u64,
}

thread_local! {
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
    static OPENED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl App {
    /// Opens the picker for `item` above the point given, in the window.
    pub(crate) fn save_to_open(self: &Rc<Self>, item: Item) {
        let generation = OPENED.with(|g| {
            g.set(g.get() + 1);
            g.get()
        });
        let asked = item.clone();
        PICKER.with(|p| {
            *p.borrow_mut() = Some(Picker { item, targets: Vec::new(), on: Vec::new(), query: String::new(), generation })
        });
        self.ui.set_save_rows(ModelRc::default());
        self.ui.set_save_query("".into());
        self.ui.set_save_loading(true);
        self.ui.set_save_open(true);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.save_choices(&asked);
            // Spotify doesn't say which playlists have a song: each is read,
            // and ticked as it turns out to.
            let spotify = |t: &SaveTarget| tonearm_core::spotify::playlist_id_of(&t.id).is_some();
            let look = result.as_ref().is_ok_and(|targets| targets.iter().any(spotify));
            // YouTube can't see a music-only track, so none ticked may only
            // mean that: the playlists are read for it too.
            let youtube = result
                .as_ref()
                .ok()
                .filter(|targets| !targets.iter().any(|t| t.contains && t.id != LIKED && !spotify(t)))
                .cloned()
                .zip(asked.video_id.clone());
            on_ui(move |app| {
                let fresh = PICKER.with(|p| {
                    let mut p = p.borrow_mut();
                    let Some(picker) = p.as_mut().filter(|p| p.generation == generation) else { return false };
                    if let Ok(targets) = &result {
                        picker.on = targets.iter().map(|t| t.contains).collect();
                        picker.targets = targets.clone();
                    }
                    true
                });
                if !fresh {
                    return;
                }
                app.ui.set_save_loading(false);
                if let Err(message) = result {
                    app.ui.set_save_open(false);
                    app.toast_problem(message);
                    return;
                }
                app.save_to_draw(generation);
            });
            if look {
                let asked = asked.clone();
                std::thread::spawn(move || {
                    let _ = tonearm_core::spotify::playlists_with(&asked, |id| {
                        on_ui(move |app| app.save_to_found(generation, &id));
                    });
                });
            }
            if let Some((targets, video_id)) = youtube {
                std::thread::spawn(move || {
                    client.youtube_playlists_with(&video_id, &targets, |id| {
                        on_ui(move |app| app.save_to_found(generation, &id));
                    });
                });
            }
        });
    }

    /// The song turned out to be in this playlist already: its tick comes on.
    fn save_to_found(self: &Rc<Self>, generation: u64, id: &str) {
        let shown = PICKER.with(|p| {
            let mut p = p.borrow_mut();
            let picker = p.as_mut().filter(|p| p.generation == generation)?;
            let i = picker.targets.iter().position(|t| t.id == id)?;
            picker.targets[i].contains = true;
            picker.on[i] = true;
            Some(())
        });
        if shown.is_some() {
            self.save_to_draw(generation);
        }
    }

    /// Draws the list, narrowed to what was typed; again as pictures come.
    pub(crate) fn save_to_draw(self: &Rc<Self>, generation: u64) {
        let rows = PICKER.with(|p| {
            let p = p.borrow();
            let picker = p.as_ref().filter(|p| p.generation == generation)?;
            let query = picker.query.to_lowercase();
            Some(
                picker
                    .targets
                    .iter()
                    .zip(&picker.on)
                    .filter(|(t, _)| query.is_empty() || t.title.to_lowercase().contains(&query))
                    .map(|(t, &on)| (t.clone(), on))
                    .collect::<Vec<_>>(),
            )
        });
        let Some(rows) = rows else { return };
        let rows: Vec<SaveRow> = rows
            .into_iter()
            .map(|(t, on)| {
                let art = self.thumb(&t.art, 44, Target::SaveTo { generation });
                SaveRow {
                    spotify: tonearm_core::spotify::playlist_id_of(&t.id).is_some(),
                    id: t.id.into(),
                    title: t.title.into(),
                    line: t.line.into(),
                    has_art: art.is_some(),
                    art: art.unwrap_or_else(Image::default),
                    on,
                }
            })
            .collect();
        self.ui.set_save_rows(ModelRc::new(VecModel::from(rows)));
    }

    /// A playlist's tick was flipped. Saved only on Done.
    pub(crate) fn save_to_toggle(self: &Rc<Self>, id: String) {
        let generation = PICKER.with(|p| {
            let mut p = p.borrow_mut();
            let picker = p.as_mut()?;
            let i = picker.targets.iter().position(|t| t.id == id)?;
            picker.on[i] = !picker.on[i];
            Some(picker.generation)
        });
        if let Some(generation) = generation {
            self.save_to_draw(generation);
        }
    }

    pub(crate) fn save_to_search(self: &Rc<Self>, query: String) {
        let generation = PICKER.with(|p| {
            let mut p = p.borrow_mut();
            let picker = p.as_mut()?;
            picker.query = query.trim().to_string();
            Some(picker.generation)
        });
        if let Some(generation) = generation {
            self.save_to_draw(generation);
        }
    }

    /// New playlist, starting with the song.
    pub(crate) fn save_to_new(self: &Rc<Self>) {
        let item = PICKER.with(|p| p.borrow_mut().take()).map(|p| p.item);
        self.ui.set_save_open(false);
        self.ask_new_playlist(item);
    }

    /// Closed with Cancel, Escape or a click off it: nothing changes.
    pub(crate) fn save_to_cancel(&self) {
        PICKER.with(|p| p.borrow_mut().take());
        self.ui.set_save_open(false);
    }

    /// Done: adds the song to each newly ticked playlist and takes it out
    /// of each unticked one, then says what changed.
    pub(crate) fn save_to_done(self: &Rc<Self>) {
        self.ui.set_save_open(false);
        let Some(picker) = PICKER.with(|p| p.borrow_mut().take()) else { return };
        let item = picker.item.clone();
        let video_id = item.video_id.clone().unwrap_or_default();
        // The player's tick follows what was picked for the song playing.
        let listed = picker.targets.iter().zip(&picker.on).any(|(t, on)| *on && t.id != LIKED);
        if self.player.borrow().queue.current().and_then(|i| i.video_id.as_deref()) == Some(video_id.as_str()) {
            self.ui.set_in_playlist(listed);
        }
        let changes: Vec<(SaveTarget, bool)> = picker
            .targets
            .into_iter()
            .zip(picker.on)
            .filter(|(t, on)| t.contains != *on)
            .map(|(t, on)| (t, on))
            .collect();
        if changes.is_empty() {
            return;
        }
        // Liked Music is the like itself, as the heart sets it.
        let mut playlists = Vec::new();
        for (target, on) in changes {
            if target.id == LIKED {
                let playing = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
                if playing.as_deref() == Some(video_id.as_str()) {
                    if on != self.ui.get_liked() {
                        self.toggle_like();
                    }
                } else {
                    self.lastfm_love_song(&picker.item, on);
                    let (client, id) = (self.client.clone(), video_id.clone());
                    self.api.run(move || {
                        let result = client.rate(&id, on);
                        on_ui(move |app| match result {
                            Ok(()) => app.sync_soon(tonearm_core::syncing::LIKED_MUSIC),
                            Err(message) => app.toast_problem(message),
                        });
                    });
                }
            } else {
                playlists.push((target, on));
            }
        }
        if playlists.is_empty() {
            return;
        }
        let client = self.client.clone();
        self.api.run(move || {
            // Each playlist added to: its id, title and the song's place there.
            let mut added = Vec::new();
            let mut emptied = Vec::new();
            let mut problem = None;
            for (target, on) in playlists {
                // Either service's playlist.
                if on {
                    match client.add_song_placed(&target.id, &item) {
                        Ok(place) => added.push((target.id, target.title, place)),
                        Err(message) => problem = Some(message),
                    }
                } else {
                    match client.take_out_of_playlist(&target.id, &item) {
                        Ok(()) => emptied.push(target.id),
                        Err(message) => problem = Some(message),
                    }
                }
            }
            on_ui(move |app| {
                for id in &emptied {
                    app.forget_page(id);
                    app.sync_soon(id);
                }
                // Shows at once on a playlist's page, if it is open.
                for (id, _, place) in &added {
                    app.sync_soon(id);
                    app.added_to_playlist(id, item.clone(), place.clone());
                }
                let removed = emptied.len();
                let added: Vec<String> = added.into_iter().map(|(_, title, _)| title).collect();
                if let Some(message) = problem {
                    app.toast_problem(message);
                    return;
                }
                let words = match (added.as_slice(), removed) {
                    ([one], 0) => format!("Added to {one}"),
                    ([], 1) => "Removed from 1 playlist".to_string(),
                    ([], n) => format!("Removed from {n} playlists"),
                    (many, 0) => format!("Added to {} playlists", many.len()),
                    (many, n) => format!("Added to {}, removed from {n}", many.len()),
                };
                app.toast_icon(crate::ToastIcon::Playlist, words);
                tonearm_core::my_playlists::forget();
                crate::forget_library_page();
                crate::page_keep::changed();
            });
        });
    }
}
