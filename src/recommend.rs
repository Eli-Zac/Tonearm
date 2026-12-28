//! "Recommended" under a playlist of the user's own: songs like the ones in
//! it, each with a button that adds it. Refresh shows ten more.

//! The picking is the core's (`tonearm_core::recommend`), shared with the
//! phone; this draws the section.

use crate::innertube::model::{Item, PageKind};
use crate::{on_ui, App, Place, RowData, Target};
use slint::Model;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

/// The section on the open page.
#[derive(Default)]
pub struct Recommend {
    /// The section's first row: its heading. The section runs to the end.
    first_row: usize,
    /// Page item ids of the songs shown, to retire on refresh.
    ids: Vec<usize>,
    /// Every song shown so far, so a refresh brings new ones.
    shown: HashSet<String>,
    /// Counts up each fetch, so only the latest shows.
    token: u64,
    /// Rows of songs being added, by page item id, to go into the track
    /// list once YouTube Music has them.
    adding: Vec<(usize, RowData)>,
    /// The playlist had no songs when the section came: its songs are like
    /// what was played lately, and it is called Add songs.
    empty: bool,
}

/// Songs whose sound is being fetched to work out tempo and key.
fn fetching() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static FETCHING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    FETCHING.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the song's sound is on its way to the analyzer.
pub fn is_fetching(video_id: &str) -> bool {
    fetching().contains(video_id)
}

impl App {
    /// Starts the section once the whole of a playlist of the user's own is
    /// in. Does nothing if the page has it already.
    pub fn offer_recommended(self: &Rc<Self>) {
        {
            let page = self.page.borrow();
            let own = page
                .header
                .as_ref()
                .is_some_and(|h| h.kind == PageKind::Playlist && h.editable && h.playlist_id.is_some());
            // Still more to come: a next chunk waiting, or already asked for.
            // Asking takes the token off the page, so a list sorted while it
            // loads looks complete for a moment, and a section made then
            // would sit in the middle with the rest of the songs after it.
            if !own || page.continuation.is_some() || page.loading_more || page.recommend.is_some() {
                return;
            }
        }
        // Nothing in it yet: says so, as the phone does, with songs like
        // what was played lately to add under it.
        let empty = self.page_songs().is_empty();
        if empty {
            self.page.borrow().rows.push(RowData {
                kind: 15,
                title: "Let\u{2019}s find something for your playlist".into(),
                subtitle: "Add songs from below, or from any song\u{2019}s menu with Add to playlist.".into(),
                ..RowData::default()
            });
        }
        let first_row = self.page.borrow().rows.row_count();
        self.page.borrow_mut().recommend = Some(Recommend {
            first_row,
            empty,
            ..Recommend::default()
        });
        self.refresh_recommended();
    }

    /// Fetches songs for the section, other than those in the playlist or
    /// shown before.
    pub fn refresh_recommended(self: &Rc<Self>) {
        let mut songs: Vec<String> = self.page_songs().into_iter().filter_map(|(_, s)| s.video_id).collect();
        // An empty playlist: songs like what was played lately instead.
        if songs.is_empty() {
            songs = self.taste.borrow().recent(true, 8).into_iter().filter_map(|i| i.video_id).collect();
        }
        let (generation, token, shown) = {
            let mut page = self.page.borrow_mut();
            let generation = page.generation;
            let Some(rec) = page.recommend.as_mut() else {
                return;
            };
            rec.token += 1;
            (generation, rec.token, rec.shown.clone())
        };
        self.show_recommended(Vec::new(), true);
        let client = self.client.clone();
        self.api.run(move || {
            let picks = tonearm_core::recommend::pick(&client, &songs, &shown);
            on_ui(move |app| {
                let current = {
                    let page = app.page.borrow();
                    page.generation == generation && page.recommend.as_ref().is_some_and(|r| r.token == token)
                };
                if current {
                    app.show_recommended(picks, false);
                }
            });
        });
    }

    /// Puts the section's rows at the end of the page: its heading, `songs`,
    /// and the Refresh button, which waits while `loading`.
    fn show_recommended(self: &Rc<Self>, songs: Vec<Item>, loading: bool) {
        let (rows, generation, first_row, mut next_id, empty) = {
            let mut page = self.page.borrow_mut();
            let next_id = page.items.len();
            let Some(rec) = page.recommend.as_mut() else {
                return;
            };
            let old = std::mem::take(&mut rec.ids);
            let first_row = rec.first_row;
            let empty = rec.empty;
            // The old songs' rows go. Their art may still arrive.
            for id in old {
                page.places[id] = Place::Gone;
            }
            (page.rows.clone(), page.generation, first_row, next_id, empty)
        };
        while rows.row_count() > first_row {
            rows.remove(rows.row_count() - 1);
        }
        rows.push(RowData {
            kind: 8,
            title: if empty { "Add songs" } else { "Recommended" }.into(),
            subtitle: if empty {
                "Based on what you\u{2019}ve played lately"
            } else {
                "Based on what\u{2019}s in this playlist"
            }
            .into(),
            ..RowData::default()
        });
        let mut ids = Vec::new();
        let mut places = Vec::new();
        for item in &songs {
            let data = self.list_data(item, next_id, Target::Page { generation, id: next_id });
            places.push(Place::Extra(rows.row_count()));
            rows.push(RowData {
                kind: 1,
                style: 3,
                item: data,
                ..RowData::default()
            });
            ids.push(next_id);
            next_id += 1;
        }
        // On their way: a placeholder row for each song to come, so the
        // section is its full height at once and nothing moves as they land.
        if loading && songs.is_empty() {
            for seed in 0..tonearm_core::recommend::SHOWN {
                rows.push(RowData {
                    kind: 16,
                    number: seed as i32,
                    ..RowData::default()
                });
            }
        }
        if !loading && songs.is_empty() {
            rows.push(RowData {
                kind: 5,
                title: "No suggestions right now. Try Refresh.".into(),
                ..RowData::default()
            });
        }
        rows.push(RowData {
            kind: 9,
            more: loading,
            ..RowData::default()
        });
        {
            let mut page = self.page.borrow_mut();
            if let Some(rec) = page.recommend.as_mut() {
                rec.shown.extend(songs.iter().filter_map(|s| s.video_id.clone()));
                rec.ids = ids;
            }
            page.items.extend(songs);
            page.places.extend(places);
        }
        self.show_mix_rows();
        // Add songs was clicked before they were here.
        if self.page.borrow().add_asked {
            self.add_songs();
        }
    }

    /// The Add button on a suggestion: into the playlist, and out of the
    /// section.
    pub fn add_recommended(self: &Rc<Self>, id: usize) {
        let (item, playlist) = {
            let page = self.page.borrow();
            let Some(item) = page.items.get(id).cloned() else { return };
            let playlist = page.header.as_ref().filter(|h| h.editable).and_then(|h| h.playlist_id.clone());
            (item, playlist)
        };
        let (Some(_), Some(playlist)) = (item.video_id.as_ref(), playlist) else {
            return;
        };
        // Out at once, so it cannot be added twice.
        {
            let mut page = self.page.borrow_mut();
            if let Some(Place::Extra(row)) = page.places.get(id) {
                let row = *row;
                if let (Some(data), Some(rec)) = (page.rows.row_data(row), page.recommend.as_mut()) {
                    rec.adding.push((id, data));
                }
                page.rows.remove(row);
                page.places[id] = Place::Gone;
                // Rows under it move up one.
                for place in page.places.iter_mut() {
                    if let Place::Extra(r) = place {
                        if *r > row {
                            *r -= 1;
                        }
                    }
                }
                if let Some(rec) = page.recommend.as_mut() {
                    rec.ids.retain(|i| *i != id);
                }
            }
        }
        self.tally_rows();
        let client = self.client.clone();
        let generation = self.page.borrow().generation;
        self.api.run(move || {
            let result = client.add_song_placed(&playlist, &item);
            on_ui(move |app| match result {
                Ok(set_video_id) => {
                    app.list_added(generation, id, set_video_id);
                    app.toast_icon(crate::ToastIcon::Playlist, format!("Added {} to this playlist", item.title));
                }
                Err(message) => {
                    app.forget_adding(generation, id);
                    app.toast(message)
                }
            });
        });
    }

    /// A song added from Recommended, into the track list at its end as
    /// the playlist has it now, while the page is still open. Not when the
    /// list has more to load (its end is not shown yet, and the song comes
    /// with it) or already shows the song.
    fn list_added(self: &Rc<Self>, generation: u64, id: usize, set_video_id: Option<String>) {
        if let Some(data) = self.forget_adding(generation, id) {
            self.insert_track(id, data, set_video_id);
        }
    }

    /// A song added to `playlist` from anywhere else (a song menu), into
    /// its track list when that playlist is the page open, as `list_added`.
    pub fn added_to_playlist(self: &Rc<Self>, playlist: &str, mut item: Item, set_video_id: Option<String>) {
        let bare = |id: &str| id.strip_prefix("VL").unwrap_or(id).to_string();
        let (id, generation) = {
            let mut page = self.page.borrow_mut();
            let open = page.header.as_ref().and_then(|h| h.playlist_id.as_deref()).map(bare);
            if open.as_deref() != Some(bare(playlist).as_str()) {
                return;
            }
            // Its place in this playlist, not in wherever it was picked.
            item.set_video_id = None;
            page.items.push(item.clone());
            page.places.push(Place::Gone);
            (page.items.len() - 1, page.generation)
        };
        let data = RowData {
            kind: 1,
            item: self.list_data(&item, id, Target::Page { generation, id }),
            ..RowData::default()
        };
        self.insert_track(id, data, set_video_id);
    }

    /// Puts page item `id`'s row at the end of the track list.
    fn insert_track(self: &Rc<Self>, id: usize, mut data: RowData, set_video_id: Option<String>) {
        {
            let mut page = self.page.borrow_mut();
            if page.continuation.is_some() || id >= page.items.len() {
                return;
            }
            let video_id = page.items[id].video_id.clone();
            let listed = page
                .items
                .iter()
                .zip(&page.places)
                .any(|(item, place)| matches!(place, Place::Row(_)) && item.video_id == video_id);
            if listed {
                return;
            }
            let rows = page.rows.clone();
            let count = rows.row_count();
            let head = match (0..count).position(|i| rows.row_data(i).is_some_and(|r| r.kind == 6)) {
                Some(head) => head,
                // The playlist's first song: the "nothing in it yet" row
                // gives way to the column titles, in its place, so no row
                // after it moves.
                None => {
                    let Some(empty) = (0..count).position(|i| rows.row_data(i).is_some_and(|r| r.kind == 15)) else {
                        return;
                    };
                    rows.set_row_data(
                        empty,
                        RowData {
                            kind: 6,
                            style: 2,
                            ..RowData::default()
                        },
                    );
                    if let Some(rec) = page.recommend.as_mut() {
                        rec.empty = false;
                    }
                    empty
                }
            };
            let mut end = head + 1;
            while end < count && rows.row_data(end).is_some_and(|r| r.kind == 1 && r.style != 3) {
                end += 1;
            }
            // Looks as the rows above it do.
            if let Some(above) = rows.row_data(end - 1).filter(|r| r.kind == 1 || r.kind == 6) {
                data.style = above.style;
            }
            page.numbered += 1;
            data.number = page.numbered as i32;
            for place in page.places.iter_mut() {
                if let Place::Row(r) | Place::Extra(r) = place {
                    if *r >= end {
                        *r += 1;
                    }
                }
            }
            if let Some(rec) = page.recommend.as_mut() {
                if rec.first_row >= end {
                    rec.first_row += 1;
                }
            }
            page.places[id] = Place::Row(end);
            if set_video_id.is_some() {
                page.items[id].set_video_id = set_video_id;
            }
            rows.insert(end, data);
        }
        self.apply_sort();
        self.show_mix_rows();
    }

    /// Takes the kept row of a song being added, if the page is the same.
    fn forget_adding(&self, generation: u64, id: usize) -> Option<RowData> {
        let mut page = self.page.borrow_mut();
        if page.generation != generation {
            return None;
        }
        let rec = page.recommend.as_mut()?;
        let at = rec.adding.iter().position(|(i, _)| *i == id)?;
        Some(rec.adding.remove(at).1)
    }

    /// Fetches one song's sound at once, for the analyzer to take before
    /// anything else waiting.
    pub fn analyze_now(&self, video_id: String) {
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        if crate::library::has_analysis(&video_id) {
            return;
        }
        fetching().insert(video_id.clone());
        let _ = std::thread::Builder::new().name("analyse-now".into()).spawn(move || {
            let bytes = resolver
                .resolve(&video_id)
                .and_then(|stream| crate::audio::fetch_all(&stream.url, &stream.headers));
            match bytes {
                Ok(bytes) => crate::analysis::submit_at(&video_id, &bytes, crate::analysis::Priority::Now),
                Err(message) => {
                    eprintln!("analyse now {video_id}: {message}");
                    let id = video_id.clone();
                    on_ui(move |app| app.editor_song_failed(&id, &message));
                }
            }
            fetching().remove(&video_id);
            on_ui(|app| app.refresh_mix_rows());
        });
    }

    /// Fetches the sound of suggestions with no tempo and key yet, one at a
    /// time, for the analyzer. Suggestions are not on this computer, so
    /// without this they would have none until played.
    pub fn analyze_recommended(&self, video_ids: Vec<String>) {
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        let wanted: Vec<String> = {
            let mut busy = fetching();
            video_ids
                .into_iter()
                .filter(|id| !crate::library::has_analysis(id) && busy.insert(id.clone()))
                .collect()
        };
        if wanted.is_empty() {
            return;
        }
        let _ = std::thread::Builder::new().name("recommend".into()).spawn(move || {
            for id in wanted {
                let bytes = resolver
                    .resolve(&id)
                    .and_then(|stream| crate::audio::fetch_all(&stream.url, &stream.headers));
                match bytes {
                    Ok(bytes) => crate::analysis::submit(&id, &bytes),
                    Err(message) => eprintln!("recommended {id}: {message}"),
                }
                fetching().remove(&id);
                // Waiting turns to queued, or to the analysis itself.
                on_ui(|app| app.refresh_mix_rows());
            }
        });
    }
}
