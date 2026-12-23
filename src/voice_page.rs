//! Voice maps, a page for developers: songs whose singing is found again with
//! the better model on this computer's graphics card, a batch at a time, for
//! everyone (`tonearm_core::voice_batch`, docs/voice-maps.md).

use crate::{full_screen, local_files, on_ui, App, Target, VoiceSong};
use slint::{Image, Model, ModelRc, VecModel};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonearm_core::store;
use tonearm_core::voice_batch::{self, Candidate, Doing};

/// The page among the window's (`nav`).
pub(crate) const NAV: i32 = 9;
/// The ids of the ticked songs, kept so a batch goes on where it stopped.
const TICKED: &str = "voice-batch";
/// How many of the most played songs one button ticks.
const TOP: usize = 50;

#[derive(Default)]
pub(crate) struct VoicePage {
    /// Counts up each time the lists are built, so art for older ones is
    /// dropped.
    generation: u64,
    /// The ids of both lists' songs, one list after the other.
    ids: Vec<String>,
    /// What listeners used, then this account's most played.
    lists: [Rc<VecModel<VoiceSong>>; 2],
    /// Stops the batch under way.
    batch: Option<Arc<AtomicBool>>,
    pace: Pace,
}

/// How fast a batch goes, without the time it waits.
#[derive(Default)]
struct Pace {
    worked: Duration,
    /// When it was last heard of, while at work.
    last: Option<Instant>,
}

impl Pace {
    /// The seconds left once `done` of `all` songs are made, after enough of
    /// the first to tell.
    fn left(&mut self, now: Instant, done: f32, all: usize) -> Option<u64> {
        if let Some(last) = self.last.replace(now) {
            self.worked += now - last;
        }
        (done > 0.2).then(|| (self.worked.as_secs_f32() / done * (all as f32 - done)) as u64)
    }

    fn wait(&mut self) {
        self.last = None;
    }
}

impl App {
    /// The page, with both lists fetched again unless a batch is going
    /// through them.
    pub(crate) fn voice_open(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        self.ui.set_nav(NAV);
        if self.voice.borrow().batch.is_some() {
            return;
        }
        self.ui.set_voice_loading(true);
        self.ui.set_voice_line("".into());
        let client = self.client.clone();
        std::thread::spawn(move || {
            let (used, mine) = std::thread::scope(|scope| {
                let used = scope.spawn(|| voice_batch::used(&client));
                let mine = voice_batch::most_played();
                (used.join().unwrap_or_else(|_| Err("something went wrong".into())), mine)
            });
            on_ui(move |app| {
                app.ui.set_voice_loading(false);
                if app.voice.borrow().batch.is_some() {
                    return;
                }
                if let Some(e) = used.as_ref().err().or(mine.as_ref().err()) {
                    app.ui.set_voice_line(format!("Couldn't fetch the songs: {e}").into());
                }
                app.voice_show(used.unwrap_or_default(), mine.unwrap_or_default());
            });
        });
    }

    fn voice_show(self: &Rc<Self>, used: Vec<Candidate>, mut mine: Vec<Candidate>) {
        let ticked: HashSet<String> = store::load(TICKED).unwrap_or_default().lines().map(str::to_string).collect();
        let id_of = |song: &Candidate| song.item.video_id.clone().unwrap_or_default();
        let listed: HashSet<String> = used.iter().map(id_of).collect();
        mine.retain(|song| !listed.contains(&id_of(song)));
        let generation = self.voice.borrow().generation + 1;
        let mut ids = Vec::new();
        let lists = [used, mine].map(|songs| {
            let rows: Vec<VoiceSong> = songs
                .iter()
                .map(|song| {
                    let (id, place) = (id_of(song), ids.len());
                    let on = ticked.contains(&id);
                    ids.push(id);
                    let state = match song.plays {
                        Some(1) => "1 play".into(),
                        Some(plays) => format!("{plays} plays").into(),
                        None => "".into(),
                    };
                    VoiceSong { item: self.list_data(&song.item, place, Target::VoiceCover { generation, id: place }), on, state, problem: "".into() }
                })
                .collect();
            Rc::new(VecModel::from(rows))
        });
        self.ui.set_voice_used(ModelRc::from(lists[0].clone()));
        self.ui.set_voice_mine(ModelRc::from(lists[1].clone()));
        *self.voice.borrow_mut() = VoicePage { generation, ids, lists, ..VoicePage::default() };
        self.voice_count();
    }

    /// Changes the row of the song at `place` among both lists'.
    fn voice_row(&self, place: usize, change: impl FnOnce(&mut VoiceSong)) {
        let page = self.voice.borrow();
        let first = page.lists[0].row_count();
        let (list, row) = if place < first { (&page.lists[0], place) } else { (&page.lists[1], place - first) };
        if let Some(mut song) = list.row_data(row) {
            change(&mut song);
            list.set_row_data(row, song);
        }
    }

    pub(crate) fn voice_cover(&self, generation: u64, place: usize, image: Image) {
        if self.voice.borrow().generation == generation {
            self.voice_row(place, |song| {
                song.item.art = image;
                song.item.has_art = true;
            });
        }
    }

    /// The places of the ticked songs, in the order they are made.
    fn voice_ticked(&self) -> Vec<usize> {
        let page = self.voice.borrow();
        let songs = page.lists.iter().flat_map(|list| list.iter());
        songs.enumerate().filter(|(_, song)| song.on).map(|(place, _)| place).collect()
    }

    /// Shows how many are ticked, and keeps which.
    fn voice_count(&self) {
        let ticked = self.voice_ticked();
        self.ui.set_voice_ticked(ticked.len() as i32);
        let page = self.voice.borrow();
        let ids: Vec<&str> = ticked.iter().map(|place| page.ids[*place].as_str()).collect();
        store::save_soon(TICKED, &ids.join("\n"));
    }

    pub(crate) fn voice_tick(&self, place: usize) {
        if self.voice.borrow().batch.is_none() {
            self.voice_row(place, |song| song.on = !song.on);
            self.voice_count();
        }
    }

    /// Ticks the most played songs, or clears every tick.
    pub(crate) fn voice_tick_top(&self, on: bool) {
        let (first, all) = {
            let page = self.voice.borrow();
            (page.lists[0].row_count(), page.ids.len())
        };
        let places = if on { first..all.min(first + TOP) } else { 0..all };
        places.for_each(|place| self.voice_row(place, |song| song.on = on));
        self.voice_count();
    }

    /// Work starts: a batch, or the test. True in what comes back stops it.
    fn voice_begin(&self) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut page = self.voice.borrow_mut();
            page.batch = Some(stop.clone());
            page.pace = Pace::default();
        }
        self.ui.set_voice_running(true);
        self.ui.set_voice_stopping(false);
        self.voice_say("Getting ready", 0.0);
        stop
    }

    /// The work is over, with how it went.
    fn voice_over(&self, line: String) {
        self.voice.borrow_mut().batch = None;
        self.ui.set_voice_running(false);
        self.ui.set_voice_stopping(false);
        self.ui.set_voice_line(line.into());
    }

    /// Tests whether this computer is up to a batch.
    pub(crate) fn voice_test(&self) {
        if self.voice.borrow().batch.is_some() {
            return;
        }
        let stop = self.voice_begin();
        std::thread::spawn(move || {
            let busy = full_screen::Watch::default().taken();
            let went = voice_batch::test(&stop, busy, |doing| on_ui(move |app| app.voice_doing(doing, &[])));
            let line = match went {
                Ok(Some(speed)) => speed.says(),
                Ok(None) => "Test stopped".into(),
                Err(e) => format!("Couldn't test: {e}"),
            };
            on_ui(move |app| app.voice_over(line));
        });
    }

    /// Starts on the ticked songs, or stops the batch under way.
    pub(crate) fn voice_start(self: &Rc<Self>) {
        if self.voice.borrow().batch.is_some() {
            self.voice_stop();
            return;
        }
        let places = self.voice_ticked();
        let Some(resolver) = self.resolver.clone().filter(|_| !places.is_empty()) else { return };
        let stop = self.voice_begin();
        let songs: Vec<String> = places.iter().map(|place| self.voice.borrow().ids[*place].clone()).collect();
        std::thread::spawn(move || {
            let screen = full_screen::Watch::default();
            let all = songs.len();
            let of_doing = places.clone();
            let ended = voice_batch::run(
                &songs,
                resolver.as_ref(),
                &stop,
                || screen.taken(),
                move |doing| {
                    let places = of_doing.clone();
                    on_ui(move |app| app.voice_doing(doing, &places));
                },
                move |at, went| {
                    let place = places[at];
                    on_ui(move |app| app.voice_made(place, went));
                },
            );
            let stopped = stop.load(Ordering::SeqCst);
            on_ui(move |app| app.voice_ended(ended, stopped, all));
        });
    }

    /// Stops after the few seconds of music it is on.
    pub(crate) fn voice_stop(&self) {
        if let Some(stop) = &self.voice.borrow().batch {
            stop.store(true, Ordering::SeqCst);
            self.ui.set_voice_stopping(true);
            self.ui.set_voice_line("Stopping".into());
        }
    }

    fn voice_say(&self, line: &str, value: f32) {
        if !self.ui.get_voice_stopping() {
            self.ui.set_voice_line(line.into());
        }
        self.ui.set_voice_value(value);
    }

    fn voice_doing(&self, doing: Doing, places: &[usize]) {
        match doing {
            Doing::Model(part) => self.voice_say(&format!("Getting the better model: {:.0}%", part * 100.0), part),
            Doing::Testing(part) => self.voice_say("Testing the graphics card", part),
            Doing::Waiting => {
                self.voice.borrow_mut().pace.wait();
                self.voice_say("Paused while something is full screen", self.ui.get_voice_value());
            }
            Doing::Song(at, part) => {
                let done = at as f32 + part;
                let left = self.voice.borrow_mut().pace.left(Instant::now(), done, places.len());
                let left = left.map(|seconds| format!(" • {}", local_files::time_left(seconds))).unwrap_or_default();
                self.voice_say(&format!("Song {} of {}{left}", at + 1, places.len()), done / places.len() as f32);
                self.voice_row(places[at], |song| {
                    song.state = format!("{:.0}%", part * 100.0).into();
                    song.problem = "".into();
                });
            }
        }
    }

    fn voice_made(&self, place: usize, went: Result<(), String>) {
        self.voice_row(place, |song| match went {
            Ok(()) => {
                song.on = false;
                song.state = "Done".into();
            }
            Err(e) => {
                song.state = "Failed".into();
                song.problem = e.into();
            }
        });
        self.voice_count();
    }

    fn voice_ended(&self, ended: Result<(), String>, stopped: bool, all: usize) {
        let left = self.voice_ticked();
        // One stopped halfway starts over.
        for place in &left {
            self.voice_row(*place, |song| {
                if song.state.ends_with('%') {
                    song.state = "".into();
                }
            });
        }
        let made = all - left.len().min(all);
        self.voice_over(match ended {
            Err(e) => format!("Stopped: {e}"),
            Ok(()) if stopped => format!("Stopped with {made} of {all} made"),
            Ok(()) => format!("Made {made} of {all}"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_left_leaves_out_the_waiting() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut pace = Pace::default();
        assert_eq!(pace.left(at(0), 0.0, 10), None);
        assert_eq!(pace.left(at(30), 0.5, 10), Some(570));
        pace.wait();
        assert_eq!(pace.left(at(5000), 0.5, 10), Some(570));
        assert_eq!(pace.left(at(5030), 1.0, 10), Some(540));
    }
}
