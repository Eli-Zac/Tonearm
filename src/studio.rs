//! The Mix studio, in Tonearm Lab: a place for each of two songs, whose mix
//! opens in the editor to be put right by ear and verified. Once it is, the
//! places empty for the next pair.

use crate::{on_ui, App, Target};
use slint::{Image, Model, ModelRc, TimerMode, VecModel};
use std::rc::Rc;
use std::time::Duration;
use tonearm_core::innertube::model::Item;
use tonearm_core::{lab, youtube_songs};

/// A search waits this long for the typing to stop.
const TYPING: Duration = Duration::from_millis(300);
/// Whose place it is, the song's going out first.
const SIDES: [&str; 2] = ["Song going out", "Song coming in"];

#[derive(Default)]
pub(crate) struct Studio {
    songs: [Option<Item>; 2],
    /// Counts up each time they are shown, so a late cover for the songs
    /// before them is dropped.
    shown: u64,
    /// The place a song is being picked for.
    side: usize,
    /// The songs offered for it.
    found: Vec<Item>,
    /// Counts up each time others are asked for, so a late answer or cover
    /// for older ones is dropped.
    generation: u64,
    verified: i32,
}

impl Studio {
    fn pair(&self) -> Option<(Item, Item)> {
        let [from, to] = &self.songs;
        from.clone().zip(to.clone())
    }
}

impl App {
    pub(crate) fn studio_show(self: &Rc<Self>) {
        let (songs, shown) = {
            let mut studio = self.studio.borrow_mut();
            studio.shown += 1;
            (studio.songs.clone(), studio.shown)
        };
        let place = |side: usize| match &songs[side] {
            Some(song) => self.item_data(song, side, 64, Target::StudioSong { shown, side }),
            None => crate::ItemData { title: SIDES[side].into(), ..Default::default() },
        };
        self.ui.set_studio_from(place(0));
        self.ui.set_studio_to(place(1));
        self.ui.set_studio_has_from(songs[0].is_some());
        self.ui.set_studio_has_to(songs[1].is_some());
    }

    pub(crate) fn studio_pick(self: &Rc<Self>, side: usize) {
        self.studio.borrow_mut().side = side;
        self.ui.set_studio_side(SIDES[side].into());
        self.ui.set_studio_query("".into());
        self.ui.set_studio_open(true);
        self.studio_search("");
    }

    /// Offers the songs `query` finds, or with none the most played.
    pub(crate) fn studio_search(self: &Rc<Self>, query: &str) {
        let generation = {
            let mut studio = self.studio.borrow_mut();
            studio.generation += 1;
            studio.generation
        };
        self.ui.set_studio_loading(true);
        self.ui.set_studio_found(ModelRc::default());
        let query = query.trim().to_string();
        let wait = if query.is_empty() { Duration::ZERO } else { TYPING };
        let weak = Rc::downgrade(self);
        self.studio_timer.start(TimerMode::SingleShot, wait, move || {
            let Some(app) = weak.upgrade() else { return };
            let (client, query) = (app.client.clone(), query.clone());
            app.api.run(move || {
                let found = if query.is_empty() {
                    Ok(lab::played().into_iter().map(|song| song.item).collect())
                } else {
                    youtube_songs::search_in(&client, &query, 1)
                        .map(|page| page.shelves.into_iter().flat_map(|shelf| shelf.items).collect())
                };
                on_ui(move |app| app.studio_offer(generation, found));
            });
        });
    }

    fn studio_offer(self: &Rc<Self>, generation: u64, found: Result<Vec<Item>, String>) {
        let mut studio = self.studio.borrow_mut();
        if studio.generation != generation {
            return;
        }
        self.ui.set_studio_loading(false);
        self.ui.set_studio_note(match &found {
            Ok(_) if self.ui.get_studio_query().trim().is_empty() => "Search for any song on YouTube Music.".into(),
            Ok(_) => "No songs found".into(),
            Err(why) => format!("Couldn't search: {why}").into(),
        });
        let other = studio.songs[1 - studio.side].as_ref().and_then(|song| song.video_id.clone());
        studio.found = found.unwrap_or_default();
        studio.found.retain(|song| song.video_id.is_some() && song.video_id != other);
        let offered = studio.found.clone();
        drop(studio);
        let rows: Vec<_> = offered
            .iter()
            .enumerate()
            .map(|(id, song)| self.list_data(song, id, Target::StudioFound { generation, id }))
            .collect();
        self.ui.set_studio_found(ModelRc::new(VecModel::from(rows)));
    }

    /// Puts a song offered in its place.
    pub(crate) fn studio_choose(self: &Rc<Self>, id: usize) {
        let (side, song) = {
            let studio = self.studio.borrow();
            let Some(song) = studio.found.get(id).cloned() else { return };
            (studio.side, song)
        };
        self.ui.set_studio_open(false);
        self.studio_put(side, song);
    }

    /// Puts a song in a place. With both there, the editor opens.
    pub(crate) fn studio_put(self: &Rc<Self>, side: usize, song: Item) {
        {
            let mut studio = self.studio.borrow_mut();
            if studio.songs[1 - side].as_ref().is_some_and(|other| other.video_id == song.video_id) {
                drop(studio);
                self.toast("A mix needs two different songs");
                return;
            }
            studio.songs[side] = Some(song);
        }
        self.studio_show();
        self.studio_edit();
    }

    pub(crate) fn studio_edit(self: &Rc<Self>) {
        let pair = self.studio.borrow().pair();
        if let Some((from, to)) = pair {
            self.edit_to_verify.set(true);
            self.open_editor(usize::MAX, &from, usize::MAX, &to);
        }
    }

    /// A mix was verified, in the studio or not. The studio's own makes room
    /// for the next pair.
    pub(crate) fn studio_verified(self: &Rc<Self>, from: &str, to: &str) {
        let ours = {
            let mut studio = self.studio.borrow_mut();
            let is = |(a, b): (Item, Item)| a.video_id.as_deref() == Some(from) && b.video_id.as_deref() == Some(to);
            let ours = studio.pair().is_some_and(is);
            if ours {
                studio.songs = [None, None];
                studio.verified += 1;
                self.ui.set_studio_verified(studio.verified);
            }
            ours
        };
        if ours {
            self.studio_show();
        }
    }

    pub(crate) fn studio_song_cover(&self, shown: u64, side: usize, image: Image) {
        if self.studio.borrow().shown != shown {
            return;
        }
        let mut song = if side == 0 { self.ui.get_studio_from() } else { self.ui.get_studio_to() };
        (song.art, song.has_art) = (image, true);
        if side == 0 {
            self.ui.set_studio_from(song);
        } else {
            self.ui.set_studio_to(song);
        }
    }

    pub(crate) fn studio_found_cover(&self, generation: u64, id: usize, image: Image) {
        let rows = self.ui.get_studio_found();
        if let Some(mut song) = rows.row_data(id).filter(|_| self.studio.borrow().generation == generation) {
            (song.art, song.has_art) = (image, true);
            rows.set_row_data(id, song);
        }
    }
}
