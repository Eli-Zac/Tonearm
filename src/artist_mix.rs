//! Library > New > Mix on the desktop, as YouTube Music's phone app has it:
//! "Pick music", a grid of the artists it suggests; picked ones join the
//! row at the top, and Adjust offers Music discovery and filters. Done makes
//! the mix and plays it. The calls are the core's (`tonearm_core::artist_mix`).

use crate::innertube::model::{Item, Kind};
use crate::{history, on_ui, App, MixArtistRow, MixChip, MixChipLine, MixPick, Route, Target};
use slint::{Image, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use tonearm_core::artist_mix::{MixArtist, DISCOVERY, FILTERS};

/// What the Mix page shows now.
pub struct MixUi {
    /// Bumped each time it opens, so a late answer is dropped.
    pub generation: u64,
    pub artists: Vec<MixArtist>,
    pub rows: Rc<VecModel<MixArtistRow>>,
    /// Indexes of the artists picked, in the order picked.
    pub picked: Vec<usize>,
    /// Music discovery's choice (Blend, the middle one, to start).
    pub discovery: usize,
    /// The filter picked in each group of `FILTERS`, if any.
    pub filters: [Option<usize>; 2],
}

impl Default for MixUi {
    fn default() -> Self {
        MixUi {
            generation: 0,
            artists: Vec::new(),
            rows: Rc::new(VecModel::default()),
            picked: Vec::new(),
            discovery: 1,
            filters: [None, None],
        }
    }
}

/// Which group and filter the flat chip `index` is.
fn filter_at(index: usize) -> Option<(usize, usize)> {
    let mut left = index;
    for (group, styles) in FILTERS.iter().enumerate() {
        if left < styles.len() {
            return Some((group, left));
        }
        left -= styles.len();
    }
    None
}

impl App {
    /// Library's New > Mix.
    pub(crate) fn mix_show(self: &Rc<Self>) {
        let generation = {
            let mut ui = self.artist_mix.borrow_mut();
            *ui = MixUi { generation: ui.generation + 1, ..MixUi::default() };
            ui.generation
        };
        self.ui.set_artist_mix_artists(ModelRc::new(VecModel::<MixArtistRow>::default()));
        self.mix_show_choices();
        self.mix_show_picks();
        self.ui.set_artist_mix_adjusting(false);
        self.ui.set_artist_mix_loading(true);
        self.ui.set_artist_mix_open(true);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.mix_artists();
            on_ui(move |app| {
                if app.artist_mix.borrow().generation != generation {
                    return;
                }
                match result {
                    Ok(artists) => app.mix_fill(generation, artists),
                    Err(message) => {
                        app.ui.set_artist_mix_open(false);
                        app.toast(message);
                    }
                }
            });
        });
    }

    fn mix_fill(self: &Rc<Self>, generation: u64, artists: Vec<MixArtist>) {
        let rows: Vec<MixArtistRow> = artists
            .iter()
            .map(|a| MixArtistRow { name: a.name.as_str().into(), avatar: Image::default(), has_avatar: false, picked: false })
            .collect();
        let model = Rc::new(VecModel::from(rows));
        // Kept before the pictures are asked for: one already loaded is
        // placed at once, into this list.
        let thumbs: Vec<String> = artists.iter().map(|a| a.thumb.clone()).collect();
        {
            let mut ui = self.artist_mix.borrow_mut();
            ui.artists = artists;
            ui.rows = model.clone();
        }
        self.ui.set_artist_mix_artists(model.into());
        for (index, url) in thumbs.iter().enumerate() {
            if let Some(image) = self.thumb(url, 180, Target::MixArtist { generation, index }) {
                self.place_mix_thumb(generation, index, image);
            }
        }
        self.ui.set_artist_mix_loading(false);
    }

    /// An artist's picture, once it has loaded.
    pub(crate) fn place_mix_thumb(&self, generation: u64, index: usize, image: Image) {
        {
            let ui = self.artist_mix.borrow();
            if ui.generation != generation {
                return;
            }
            if let Some(mut row) = ui.rows.row_data(index) {
                row.avatar = image;
                row.has_avatar = true;
                ui.rows.set_row_data(index, row);
            }
        }
        self.mix_show_picks();
    }

    /// An artist picked or put back.
    pub(crate) fn mix_pick(&self, index: usize) {
        {
            let mut ui = self.artist_mix.borrow_mut();
            let Some(mut row) = ui.rows.row_data(index) else { return };
            row.picked = !row.picked;
            ui.rows.set_row_data(index, row.clone());
            if row.picked {
                ui.picked.push(index);
            } else {
                ui.picked.retain(|&i| i != index);
            }
        }
        self.mix_show_picks();
    }

    /// The row of picks at the top, in the order picked.
    fn mix_show_picks(&self) {
        let ui = self.artist_mix.borrow();
        let picks: Vec<MixPick> = ui
            .picked
            .iter()
            .filter_map(|&i| {
                let row = ui.rows.row_data(i)?;
                Some(MixPick { index: i as i32, avatar: row.avatar, has_avatar: row.has_avatar })
            })
            .collect();
        self.ui.set_artist_mix_picks(ModelRc::new(VecModel::from(picks)));
    }

    /// Music discovery: Familiar, Blend or Discover.
    pub(crate) fn mix_discovery(&self, index: usize) {
        if index < DISCOVERY.len() {
            self.artist_mix.borrow_mut().discovery = index;
            self.mix_show_choices();
        }
    }

    /// A filter chip: on, or off again; one per group.
    pub(crate) fn mix_filter(&self, index: usize) {
        let Some((group, style)) = filter_at(index) else { return };
        {
            let mut ui = self.artist_mix.borrow_mut();
            ui.filters[group] = if ui.filters[group] == Some(style) { None } else { Some(style) };
        }
        self.mix_show_choices();
    }

    fn mix_show_choices(&self) {
        let ui = self.artist_mix.borrow();
        self.ui.set_artist_mix_discovery(ui.discovery as i32);
        // A line per group; each chip keeps its place among them all, which
        // is what a click names.
        let mut index = 0;
        let lines: Vec<MixChipLine> = FILTERS
            .iter()
            .enumerate()
            .map(|(group, styles)| {
                let chips: Vec<MixChip> = styles
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        index += 1;
                        MixChip { label: SharedString::from(s.name), on: ui.filters[group] == Some(i), index: index - 1 }
                    })
                    .collect();
                MixChipLine { chips: ModelRc::new(VecModel::from(chips)) }
            })
            .collect();
        self.ui.set_artist_mix_filters(ModelRc::new(VecModel::from(lines)));
    }

    /// Done: the mix of the artists picked, with what Adjust says, playing.
    pub(crate) fn mix_play(self: &Rc<Self>) {
        let (artists, styles) = {
            let ui = self.artist_mix.borrow();
            let artists: Vec<MixArtist> = ui.picked.iter().filter_map(|&i| ui.artists.get(i).cloned()).collect();
            let mut styles = vec![DISCOVERY[ui.discovery].code];
            for (group, pick) in ui.filters.iter().enumerate() {
                if let Some(i) = pick {
                    styles.push(FILTERS[group][*i].code);
                }
            }
            (artists, styles)
        };
        if artists.is_empty() {
            return;
        }
        self.ui.set_artist_mix_making(true);
        let client = self.client.clone();
        let names: Vec<String> = artists.iter().map(|a| a.name.clone()).collect();
        self.api.run(move || {
            let result = client
                .make_mix(&artists, &styles)
                .and_then(|id| client.queue(None, Some(&id)).map(|(items, _)| (id, items)));
            on_ui(move |app| {
                app.ui.set_artist_mix_making(false);
                match result {
                    // It plays, and its page opens in place of the picker,
                    // as the phone app goes to the mix.
                    Ok((id, items)) if !items.is_empty() => {
                        app.ui.set_artist_mix_open(false);
                        let item = Item {
                            kind: Kind::Playlist,
                            title: format!("{} Mix", names.join(", ")),
                            playlist_id: Some(id.clone()),
                            ..Item::default()
                        };
                        let key = history::key_of(&item).unwrap_or_default();
                        app.set_queue_from(items, 0, key);
                        app.open(Route::Browse { id: format!("VL{id}"), params: None }, true);
                    }
                    Ok(_) => app.toast("Nothing to play".to_string()),
                    Err(message) => app.toast_problem(message),
                }
            });
        });
    }
}
