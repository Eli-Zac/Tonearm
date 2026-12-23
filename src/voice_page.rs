//! Voice maps, a page for developers: songs whose singing is found again with
//! the better model on this computer's graphics card, a batch at a time, for
//! everyone (`tonearm_core::voice_batch`, docs/voice-maps.md).

use crate::{full_screen, local_files, on_ui, App, Target, VoiceSong, VoiceStage};
use slint::{Image, Model, ModelRc, VecModel};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonearm_core::account::sentence;
use tonearm_core::lastfm_stats::plays_text;
use tonearm_core::store;
use tonearm_core::voice_batch::{self, Candidate, Doing, Wait};

/// The page among the window's (`nav`).
pub(crate) const NAV: i32 = 9;
/// The ids of the ticked songs, kept so a batch goes on where it stopped.
const TICKED: &str = "voice-batch";
/// How many of the most played songs one button ticks.
const TOP: usize = 50;
/// Start takes Stop's place, and a double click on Stop isn't meant for it.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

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
    /// How many songs it has. None is the test.
    songs: usize,
    stopped: Option<Instant>,
    /// Ticked songs that couldn't be listed this time, kept for the next.
    unlisted: Vec<String>,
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
        self.voice_note("", "");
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
                let failed = used.as_ref().err().or(mine.as_ref().err());
                app.ui.set_voice_failed(failed.is_some());
                if let Some(e) = failed {
                    app.voice_note("Couldn't fetch the songs", e);
                }
                let failed = failed.is_some();
                app.voice_show(used.unwrap_or_default(), mine.unwrap_or_default(), failed);
            });
        });
    }

    fn voice_show(self: &Rc<Self>, used: Vec<Candidate>, mut mine: Vec<Candidate>, failed: bool) {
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
                    let plays = song.plays.map(|plays| plays_text(plays.into())).unwrap_or_default().into();
                    let item = self.list_data(&song.item, place, Target::VoiceCover { generation, id: place });
                    VoiceSong { item, on, plays, ..VoiceSong::default() }
                })
                .collect();
            Rc::new(VecModel::from(rows))
        });
        self.ui.set_voice_used(ModelRc::from(lists[0].clone()));
        self.ui.set_voice_mine(ModelRc::from(lists[1].clone()));
        let unlisted = if failed { ticked.into_iter().filter(|id| !ids.contains(id)).collect() } else { Vec::new() };
        *self.voice.borrow_mut() = VoicePage { generation, ids, lists, unlisted, ..VoicePage::default() };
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
        let page = self.voice.borrow();
        let used = ticked.iter().filter(|place| **place < page.lists[0].row_count()).count();
        self.ui.set_voice_used_ticked(used as i32);
        self.ui.set_voice_mine_ticked((ticked.len() - used) as i32);
        let ids: Vec<&str> = ticked.iter().map(|place| &page.ids[*place]).chain(&page.unlisted).map(String::as_str).collect();
        store::save_soon(TICKED, &ids.join("\n"));
    }

    pub(crate) fn voice_tick(&self, place: usize) {
        if self.voice.borrow().batch.is_none() {
            self.voice_row(place, |song| song.on = !song.on);
            self.voice_note("", "");
            self.voice_count();
        }
    }

    /// Ticks what listeners used (`list` 0) or the most played songs (1), or
    /// clears that list's ticks.
    pub(crate) fn voice_tick_list(&self, list: usize, on: bool) {
        let (used, all) = {
            let page = self.voice.borrow();
            (page.lists[0].row_count(), page.ids.len())
        };
        let places = match (list, on) {
            (0, _) => 0..used,
            (_, true) => used..all.min(used + TOP),
            (_, false) => used..all,
        };
        places.for_each(|place| self.voice_row(place, |song| song.on = on && song.stage != VoiceStage::Done));
        self.voice_note("", "");
        self.voice_count();
    }

    /// Work starts: a batch of `songs`, or the test (0). True in what comes
    /// back stops it, and nothing it says after that is shown.
    fn voice_begin(&self, songs: usize) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut page = self.voice.borrow_mut();
            page.batch = Some(stop.clone());
            page.songs = songs;
            page.pace = Pace::default();
        }
        self.ui.set_voice_running(true);
        self.voice_say("Getting ready", "", -1.0);
        stop
    }

    /// The work is over, with how it went.
    fn voice_over(&self, title: &str, detail: &str) {
        self.voice.borrow_mut().batch = None;
        self.ui.set_voice_running(false);
        self.voice_note(title, detail);
    }

    /// Tests whether this computer is up to a batch.
    pub(crate) fn voice_test(&self) {
        if self.voice.borrow().batch.is_some() {
            return;
        }
        let stop = self.voice_begin(0);
        std::thread::spawn(move || {
            let busy = full_screen::Watch::default().taken();
            let went = voice_batch::test(&stop, busy, |doing| unless(&stop, move |app| app.voice_doing(doing, &[])));
            let (title, detail) = match went {
                Ok(Some(speed)) => speed.says(),
                Ok(None) => return,
                Err(e) => ("Couldn't test", e),
            };
            unless(&stop, move |app| app.voice_over(title, &detail));
        });
    }

    /// Starts on the ticked songs, or stops the batch under way.
    pub(crate) fn voice_start(self: &Rc<Self>) {
        if self.voice.borrow().batch.is_some() {
            self.voice_stop();
            return;
        }
        if self.voice.borrow().stopped.is_some_and(|at| at.elapsed() < DOUBLE_CLICK) {
            return;
        }
        let places = self.voice_ticked();
        let Some(resolver) = self.resolver.clone().filter(|_| !places.is_empty()) else { return };
        let stop = self.voice_begin(places.len());
        for place in &places {
            self.voice_row(*place, |song| {
                song.stage = VoiceStage::Queued;
                song.problem = "".into();
            });
        }
        let songs: Vec<String> = places.iter().map(|place| self.voice.borrow().ids[*place].clone()).collect();
        std::thread::spawn(move || {
            let screen = full_screen::Watch::default();
            let of_doing = places.clone();
            let ended = voice_batch::run(
                &songs,
                resolver.as_ref(),
                &stop,
                || screen.taken().then_some(Wait::FullScreen),
                |doing| {
                    let places = of_doing.clone();
                    unless(&stop, move |app| app.voice_doing(doing, &places));
                },
                |at, went| {
                    let place = places[at];
                    unless(&stop, move |app| app.voice_made(place, went));
                },
            );
            unless(&stop, move |app| match ended {
                Ok(()) => app.voice_ended("Finished", ""),
                Err(e) => app.voice_ended("Stopped", &format!(": {e}")),
            });
        });
    }

    /// Stops at once. The graphics card is done with the few seconds of music
    /// it is on a moment later.
    pub(crate) fn voice_stop(&self) {
        let songs = {
            let mut page = self.voice.borrow_mut();
            let Some(stop) = &page.batch else { return };
            stop.store(true, Ordering::SeqCst);
            page.stopped = Some(Instant::now());
            page.songs
        };
        match songs {
            0 => self.voice_over("Test stopped", ""),
            _ => self.voice_ended("Stopped", ""),
        }
    }

    fn voice_note(&self, title: &str, detail: &str) {
        self.ui.set_voice_title(title.into());
        self.ui.set_voice_detail(sentence(detail).into());
    }

    fn voice_say(&self, title: &str, detail: &str, value: f32) {
        self.voice_note(title, detail);
        self.ui.set_voice_value(value);
    }

    fn voice_doing(&self, doing: Doing, places: &[usize]) {
        match doing {
            Doing::Model(part) => self.voice_say("Getting the better model", &format!("{:.0}% of 464 MB. This happens once.", part * 100.0), part),
            Doing::Testing(part) => self.voice_say("Testing the graphics card", "This takes a minute or two", part),
            Doing::Waiting(wait) => {
                self.voice.borrow_mut().pace.wait();
                let until = match wait {
                    Wait::FullScreen => "It goes on once nothing is full screen",
                    Wait::Memory => "It goes on once other apps need less of the graphics card's memory",
                };
                self.voice_say("Paused", until, self.ui.get_voice_value().max(0.0));
            }
            Doing::Song(at, part) => {
                let done = at as f32 + part;
                let left = self.voice.borrow_mut().pace.left(Instant::now(), done, places.len());
                let left = left.map(|seconds| format!(" • {}", local_files::time_left(seconds))).unwrap_or_default();
                let mut name = Default::default();
                self.voice_row(places[at], |song| {
                    song.stage = VoiceStage::Making;
                    song.progress = part;
                    name = song.item.title.clone();
                });
                self.voice_say(&format!("Song {} of {}", at + 1, places.len()), &format!("{name}{left}"), done / places.len() as f32);
            }
        }
    }

    fn voice_made(&self, place: usize, went: Result<(), String>) {
        self.voice_row(place, |song| match went {
            Ok(()) => {
                song.on = false;
                song.stage = VoiceStage::Done;
            }
            Err(e) => {
                song.stage = VoiceStage::Failed;
                song.problem = sentence(&e).into();
            }
        });
        self.voice_count();
    }

    /// A batch is over: `title`, and `why` after how many were made.
    fn voice_ended(&self, title: &str, why: &str) {
        let (left, all) = (self.voice_ticked(), self.voice.borrow().songs);
        // One stopped halfway starts over.
        for place in &left {
            self.voice_row(*place, |song| {
                if song.stage != VoiceStage::Failed {
                    song.stage = VoiceStage::Idle;
                }
            });
        }
        let made = all - left.len().min(all);
        self.voice_over(title, &format!("{made} of {all} made{why}"));
    }
}

/// Runs `show` on the window's thread, unless `stop` came first.
#[track_caller]
fn unless(stop: &Arc<AtomicBool>, show: impl FnOnce(&Rc<App>) + Send + 'static) {
    let stop = stop.clone();
    on_ui(move |app| {
        if !stop.load(Ordering::SeqCst) {
            show(app);
        }
    });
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
