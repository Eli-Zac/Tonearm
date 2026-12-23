//! Listening stats, opened from the profile: `tonearm_core::listening` as a
//! page, with its covers and what a click on its rows does.

use crate::{on_ui, App, ItemData, ListeningView, StatBar, StatText, Target};
use slint::{Image, Model, ModelRc, VecModel};
use std::rc::Rc;
use tonearm_core::innertube::model::{Item, Kind};
use tonearm_core::lastfm_stats::Period;
use tonearm_core::listening::{self, Row, Shown};

/// The page among the window's (`nav`).
pub(crate) const NAV: i32 = 8;

/// The rows on the page: every list's, one after another, and by those
/// places the rows' ids.
#[derive(Default)]
pub(crate) struct ListeningPage {
    /// Counts up each time the lists are built, so art for older ones is
    /// dropped.
    generation: u64,
    items: Vec<Item>,
    lists: Vec<Rc<VecModel<ItemData>>>,
}

impl App {
    pub(crate) fn listening_open(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        self.ui.set_nav(NAV);
        self.listening_load();
        std::thread::spawn(|| {
            listening::catch_up(|| {
                on_ui(|app| {
                    if app.ui.get_nav() == NAV {
                        app.listening_load();
                    }
                })
            })
        });
    }

    /// Adds the period picked up again; what was showing stays until then.
    pub(crate) fn listening_load(self: &Rc<Self>) {
        let period = self.ui.get_listening_period();
        let client = self.client.clone();
        std::thread::spawn(move || {
            listening::show(&client, Period::from_index(period.max(0) as u32), |shown| {
                on_ui(move |app| {
                    // Not when another was picked meanwhile.
                    if app.ui.get_listening_period() == period {
                        app.listening_show(&shown);
                    }
                });
            });
        });
    }

    fn listening_show(self: &Rc<Self>, shown: &Shown) {
        let mut page = ListeningPage { generation: self.listening.borrow().generation + 1, ..ListeningPage::default() };
        for rows in [&shown.songs, &shown.artists, &shown.albums] {
            let first = page.items.len();
            let list: Vec<ItemData> = rows
                .iter()
                .enumerate()
                .map(|(i, Row { item, plays })| {
                    let id = first + i;
                    let mut data = self.list_data(item, id, Target::Listening { generation: page.generation, id });
                    data.plays = plays.into();
                    data
                })
                .collect();
            page.items.extend(rows.iter().map(|row| row.item.clone()));
            page.lists.push(Rc::new(VecModel::from(list)));
        }
        let list = |i: usize| ModelRc::from(page.lists[i].clone());
        let texts = |texts: Vec<StatText>| ModelRc::new(VecModel::from(texts));
        self.ui.set_listening(ListeningView {
            loaded: true,
            tiles: texts(shown.tiles.iter().map(|t| StatText { value: t.value.as_str().into(), label: t.label.as_str().into() }).collect()),
            bars: ModelRc::new(VecModel::from(
                shown
                    .bars
                    .iter()
                    .map(|b| StatBar { label: b.label.as_str().into(), name: b.name.as_str().into(), time: b.time.as_str().into(), share: b.share })
                    .collect::<Vec<_>>(),
            )),
            average: shown.average.as_str().into(),
            note: shown.note.as_str().into(),
            songs: list(0),
            artists: list(1),
            albums: list(2),
        });
        *self.listening.borrow_mut() = page;
    }

    pub(crate) fn listening_art(&self, generation: u64, id: usize, image: Image) {
        let page = self.listening.borrow();
        if page.generation != generation {
            return;
        }
        let mut row = id;
        for list in &page.lists {
            if let Some(mut data) = list.row_data(row) {
                data.art = image;
                data.has_art = true;
                list.set_row_data(row, data);
                return;
            }
            row -= list.row_count();
        }
    }

    /// The row's item for its right click menu; none for one only Last.fm
    /// knows of, which is not found on YouTube Music until it is clicked.
    pub(crate) fn listening_item(&self, id: usize) -> Option<Item> {
        self.listening.borrow().items.get(id).filter(|item| item.video_id.is_some() || item.browse_id.is_some()).cloned()
    }

    /// Plays a song of the lists, or opens an artist or album.
    pub(crate) fn listening_picked(self: &Rc<Self>, id: usize) {
        let Some(item) = self.listening.borrow().items.get(id).cloned() else { return };
        let client = self.client.clone();
        self.api.run(move || {
            let found = listening::found(&client, &item);
            on_ui(move |app| match found {
                Some(found) => app.open_item(found),
                None => app.toast(&format!("Couldn't find {} on YouTube Music", if item.kind == Kind::Other { "that song" } else { &item.title })),
            });
        });
    }
}
