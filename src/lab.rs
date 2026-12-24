//! Tonearm Lab, a page for developers: the work this computer does on songs for
//! everyone, started by hand or by itself while nobody uses it
//! (`tonearm_core::lab`, docs/tonearm-lab.md).

use crate::{full_screen, local_files, on_ui, App, Target, LabSong, LabStage};
use slint::{Image, Model, ModelRc, TimerMode, VecModel};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonearm_core::account::sentence;
use tonearm_core::lastfm_stats::plays_text;
use tonearm_core::karaoke;
use tonearm_core::innertube::model::Item;
use tonearm_core::lab::{self, vocals, Candidate, Doing, Task, Wait, Work};
use tonearm_core::store;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

/// The page among the window's (`nav`).
pub(crate) const NAV: i32 = 9;
/// The lists, in the order a batch goes through them: the most played songs
/// without a full analysis, then those without a better voice map that listeners
/// used, and that were played most.
const BEATS: usize = 0;
const USED: usize = 1;
const MINE: usize = 2;
/// The ticked songs, kept so a batch goes on where it stopped.
const TICKED: &str = "voice-batch";
/// Whether batches start by themselves ("1") while nobody uses the computer.
const AUTOMATIC: &str = "voice-automatic";
/// Untouched this long, nobody is using the computer.
const AWAY: Duration = Duration::from_secs(5 * 60);
/// How many songs one button ticks.
const TOP: usize = 50;
/// Start takes Stop's place, and a double click on Stop isn't meant for it.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct LabPage {
    /// Counts up each time the lists are built, so art for older ones is
    /// dropped.
    generation: u64,
    /// What each row of the lists stands for, one list after the other.
    tasks: Vec<Task>,
    /// The songs of those rows, beside `tasks`.
    songs_shown: Vec<Item>,
    lists: [Rc<VecModel<LabSong>>; 3],
    /// Stops the batch under way.
    batch: Option<Arc<AtomicBool>>,
    /// The places of its songs. None is the test.
    songs: Vec<usize>,
    /// It started by itself.
    automatic: bool,
    /// What the last one that did left undone, for Continue.
    more: Vec<usize>,
    /// It leaves the computer alone for now.
    waiting: bool,
    /// The id of its song, if the singing card asked for it.
    asked: Option<String>,
    /// What failed, which no batch starts on by itself.
    failed: HashSet<Task>,
    stopped: Option<Instant>,
    /// Ticked songs that couldn't be listed this time, kept for the next.
    unlisted: Vec<Task>,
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
    /// The seconds left once `done` of `all` the work is, by what each song
    /// takes (`Work::takes`), after enough of it to tell.
    fn left(&mut self, now: Instant, done: f32, all: f32) -> Option<u64> {
        if let Some(last) = self.last.replace(now) {
            self.worked += now - last;
        }
        (done >= 1.0).then(|| (self.worked.as_secs_f32() / done * (all - done)) as u64)
    }

    fn wait(&mut self) {
        self.last = None;
    }
}

impl App {
    /// The page, with its lists fetched again unless a batch is going
    /// through them, or could go on.
    pub(crate) fn lab_open(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        self.ui.set_nav(NAV);
        self.studio_show();
        let settled = self.lab.borrow().batch.is_none() && self.lab.borrow().more.is_empty();
        if settled {
            self.lab_load(|_| ());
        }
    }

    /// Fetches the lists again, then goes on to `then`.
    fn lab_load(self: &Rc<Self>, then: impl FnOnce(&Rc<App>) + Send + 'static) {
        self.ui.set_lab_loading(true);
        self.lab_note("", "");
        let client = self.client.clone();
        std::thread::spawn(move || {
            let played = lab::played();
            let (beats, used, mine) = std::thread::scope(|scope| {
                let beats = scope.spawn(|| lab::beats::most_played(&played));
                let used = scope.spawn(|| vocals::used(&client));
                let mine = vocals::most_played(&played);
                (beats.join().unwrap_or_default(), used.join().unwrap_or_else(|_| Err("something went wrong".into())), mine)
            });
            on_ui(move |app| {
                app.ui.set_lab_loading(false);
                if app.lab.borrow().batch.is_some() {
                    return;
                }
                let failed = used.as_ref().err().or(mine.as_ref().err());
                app.ui.set_lab_failed(failed.is_some());
                if let Some(e) = failed {
                    app.lab_note("Couldn't fetch the songs", e);
                }
                let failed = failed.is_some();
                app.lab_show(beats, used.unwrap_or_default(), mine.unwrap_or_default(), failed);
                then(app);
            });
        });
    }

    fn lab_show(self: &Rc<Self>, beats: Vec<Candidate>, used: Vec<Candidate>, mut mine: Vec<Candidate>, failed: bool) {
        let ticked: HashSet<Task> = kept_ticks().collect();
        mine.retain(|song| !used.iter().any(|other| other.id() == song.id()));
        let generation = self.lab.borrow().generation + 1;
        let (mut tasks, mut songs_shown) = (Vec::new(), Vec::new());
        let lists = [(Work::Beats, beats), (Work::Vocals, used), (Work::Vocals, mine)].map(|(work, songs)| {
            let rows: Vec<LabSong> = songs
                .iter()
                .map(|song| {
                    let (task, place) = (Task { work, song: song.id().to_string() }, tasks.len());
                    let on = ticked.contains(&task);
                    tasks.push(task);
                    songs_shown.push(song.item.clone());
                    let plays = song.plays.map(|plays| plays_text(plays.into())).unwrap_or_default().into();
                    let item = self.list_data(&song.item, place, Target::LabCover { generation, id: place });
                    LabSong { item, on, plays, ..LabSong::default() }
                })
                .collect();
            Rc::new(VecModel::from(rows))
        });
        self.ui.set_lab_beats(ModelRc::from(lists[BEATS].clone()));
        self.ui.set_lab_used(ModelRc::from(lists[USED].clone()));
        self.ui.set_lab_mine(ModelRc::from(lists[MINE].clone()));
        let unlisted = if failed { ticked.into_iter().filter(|task| !tasks.contains(task)).collect() } else { Vec::new() };
        let failed = std::mem::take(&mut self.lab.borrow_mut().failed);
        *self.lab.borrow_mut() = LabPage { generation, tasks, songs_shown, lists, unlisted, failed, ..LabPage::default() };
        self.lab_more(Vec::new());
        self.lab_count();
    }

    /// The places of a list's songs among all of them.
    fn lab_places(&self, list: usize) -> Range<usize> {
        let page = self.lab.borrow();
        let first = page.lists[..list].iter().map(|list| list.row_count()).sum();
        first..first + page.lists[list].row_count()
    }

    /// Changes the row of the song at `place` among all of them.
    fn lab_row(&self, place: usize, change: impl FnOnce(&mut LabSong)) {
        let Some((list, places)) = (0..3).map(|list| (list, self.lab_places(list))).find(|(_, places)| places.contains(&place)) else { return };
        let (list, row) = (self.lab.borrow().lists[list].clone(), place - places.start);
        if let Some(mut song) = list.row_data(row) {
            change(&mut song);
            list.set_row_data(row, song);
        }
    }

    pub(crate) fn lab_cover(&self, generation: u64, place: usize, image: Image) {
        if self.lab.borrow().generation == generation {
            self.lab_row(place, |song| {
                song.item.art = image;
                song.item.has_art = true;
            });
        }
    }

    /// The places of the ticked songs, in the order they are made.
    fn lab_ticked(&self) -> Vec<usize> {
        let page = self.lab.borrow();
        let songs = page.lists.iter().flat_map(|list| list.iter());
        songs.enumerate().filter(|(_, song)| song.on).map(|(place, _)| place).collect()
    }

    /// Shows how many are ticked, and keeps which.
    fn lab_count(&self) {
        let ticked = self.lab_ticked();
        let of = |list| ticked.iter().filter(|place| self.lab_places(list).contains(place)).count() as i32;
        self.ui.set_lab_beats_ticked(of(BEATS));
        self.ui.set_lab_used_ticked(of(USED));
        self.ui.set_lab_mine_ticked(of(MINE));
        let page = self.lab.borrow();
        let tasks: Vec<String> = ticked.iter().map(|place| &page.tasks[*place]).chain(&page.unlisted).map(Task::to_string).collect();
        store::save_soon(TICKED, &tasks.join("\n"));
    }

    pub(crate) fn lab_item(&self, place: usize) -> Option<Item> {
        self.lab.borrow().songs_shown.get(place).cloned()
    }

    pub(crate) fn lab_tick(&self, place: usize) {
        if self.lab.borrow().batch.is_none() {
            self.lab_row(place, |song| song.on = !song.on && song.stage != LabStage::Done);
            self.lab_note("", "");
            self.lab_more(Vec::new());
            self.lab_count();
        }
    }

    fn lab_more(&self, places: Vec<usize>) {
        self.ui.set_lab_more(!places.is_empty());
        self.lab.borrow_mut().more = places;
    }

    /// Ticks a list's songs, only the first of those played most, or clears its
    /// ticks.
    pub(crate) fn lab_tick_list(&self, list: usize, on: bool) {
        let some = if on && list != USED { TOP } else { usize::MAX };
        self.lab_places(list).take(some).for_each(|place| self.lab_row(place, |song| song.on = on && song.stage != LabStage::Done));
        self.lab_note("", "");
        self.lab_more(Vec::new());
        self.lab_count();
    }

    /// Work starts: a batch of the `songs` at these places, or the test
    /// (none). True in what comes back stops it, and nothing it says after that
    /// is shown.
    fn lab_begin(&self, songs: Vec<usize>) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut page = self.lab.borrow_mut();
            page.batch = Some(stop.clone());
            page.songs = songs;
            page.pace = Pace::default();
        }
        self.lab_more(Vec::new());
        self.ui.set_lab_running(true);
        self.lab_say("Getting ready", "", -1.0);
        stop
    }

    /// The work is over, with how it went.
    fn lab_over(&self, title: &str, detail: &str) {
        {
            let mut page = self.lab.borrow_mut();
            page.batch = None;
            page.asked = None;
            page.automatic = false;
            page.waiting = false;
        }
        self.ui.set_lab_running(false);
        self.lab_note(title, detail);
    }

    /// Tests whether this computer is up to a batch.
    pub(crate) fn lab_test(&self) {
        if self.lab.borrow().batch.is_some() {
            return;
        }
        let stop = self.lab_begin(Vec::new());
        std::thread::spawn(move || {
            let busy = full_screen::Watch::default().taken();
            let went = vocals::test(&stop, busy, &|doing| unless(&stop, move |app| app.lab_doing(doing, &[])));
            let (title, detail) = match went {
                Ok(Some(speed)) => speed.says(),
                Ok(None) => return,
                Err(e) => ("Couldn't test", e),
            };
            unless(&stop, move |app| app.lab_over(title, &detail));
        });
    }

    /// What the singing card's badge says while `song` plays, and whether a
    /// click on it has its better map made. On a computer that makes those it
    /// also says when a song has none.
    pub(crate) fn singing_badge(&self, song: Option<&str>) -> (&'static str, bool) {
        let says = karaoke::badge(song);
        if !says.is_empty() || !karaoke::quick(song) || !self.ui.get_developer() || !vocals::has_model() {
            return (says, false);
        }
        let page = self.lab.borrow();
        if page.asked.is_some() && page.asked.as_deref() == song {
            (if page.waiting { "Waiting" } else { "Enhancing" }, false)
        } else if page.batch.is_none() || page.automatic {
            ("Enhance", true)
        } else {
            ("Not enhanced", false)
        }
    }

    /// Makes the better map of the song playing, before any batch that started
    /// by itself.
    pub(crate) fn enhance_singing(self: &Rc<Self>) {
        let Some(song) = self.player.borrow().queue.current().cloned() else { return };
        let Some(id) = song.video_id.clone() else { return };
        if !self.singing_badge(Some(&id)).1 {
            return;
        }
        self.lab_stop();
        let task = Task { work: Work::Vocals, song: id.clone() };
        let known = self.lab.borrow().tasks.iter().position(|other| *other == task);
        let place = known.unwrap_or_else(|| {
            let (generation, place) = (self.lab.borrow().generation, self.lab.borrow().tasks.len());
            let item = self.list_data(&song, place, Target::LabCover { generation, id: place });
            let mut page = self.lab.borrow_mut();
            page.tasks.push(task);
            page.songs_shown.push(song.clone());
            page.lists[MINE].push(LabSong { item, ..LabSong::default() });
            self.ui.set_lab_mine(ModelRc::from(page.lists[MINE].clone()));
            place
        });
        self.lab_run(vec![place], false);
        self.lab.borrow_mut().asked = Some(id);
    }

    /// Says why the song the singing card asked for has no better map.
    fn enhance_refused(self: &Rc<Self>, why: &str) {
        if self.lab.borrow().asked.is_some() {
            self.toast_problem(format!("Couldn't enhance this song: {why}"));
        }
    }

    /// Starts on the ticked songs, or on what the last batch that started by
    /// itself left, or stops the batch under way.
    pub(crate) fn lab_start(self: &Rc<Self>) {
        if self.lab.borrow().batch.is_some() {
            self.lab_stop();
            return;
        }
        if self.lab.borrow().stopped.is_some_and(|at| at.elapsed() < DOUBLE_CLICK) {
            return;
        }
        let ticked = self.lab_ticked();
        let places = if ticked.is_empty() { self.lab.borrow().more.clone() } else { ticked };
        self.lab_run(places, false);
    }

    /// Batches start by themselves while nobody uses the computer, if that is
    /// on.
    pub(crate) fn lab_begin_automatic(self: &Rc<Self>) {
        let on = store::load(AUTOMATIC).as_deref() == Some("1");
        self.ui.set_lab_automatic(on);
        if !on {
            self.lab_timer.stop();
            return;
        }
        let weak = Rc::downgrade(self);
        self.lab_timer.start(TimerMode::SingleShot, lab::until_look(), move || {
            if let Some(app) = weak.upgrade() {
                app.lab_look();
                app.lab_begin_automatic();
            }
        });
    }

    pub(crate) fn lab_set_automatic(self: &Rc<Self>, on: bool) {
        store::save_soon(AUTOMATIC, if on { "1" } else { "0" });
        self.lab_begin_automatic();
    }

    /// Starts on what there is to do, if there is any and nobody is using the
    /// computer.
    fn lab_look(self: &Rc<Self>) {
        let free = |app: &App| app.lab.borrow().batch.is_none() && !app.ui.get_lab_loading();
        if !self.ui.get_developer() || !free(self) || full_screen::unused_for() < AWAY {
            return;
        }
        std::thread::spawn(move || {
            let mut wanted = lab::wanted(kept_ticks());
            on_ui(move |app| {
                wanted.retain(|task| !app.lab.borrow().failed.contains(task));
                if wanted.is_empty() || !free(app) {
                    return;
                }
                app.lab_load(move |app| {
                    let tasks = app.lab.borrow().tasks.clone();
                    let mut places: Vec<usize> = (0..tasks.len()).filter(|place| wanted.contains(&tasks[*place])).collect();
                    let order = lab::own_order();
                    places.sort_by_cached_key(|place| order(&tasks[*place]));
                    app.lab_run(places, true);
                });
            });
        });
    }

    /// Starts on the songs at `places`. A batch that started by itself ends once
    /// the computer is used.
    fn lab_run(self: &Rc<Self>, places: Vec<usize>, automatic: bool) {
        let Some(resolver) = self.resolver.clone().filter(|_| !places.is_empty()) else { return };
        let stop = self.lab_begin(places.clone());
        self.lab.borrow_mut().automatic = automatic;
        for place in &places {
            self.lab_row(*place, |song| {
                song.stage = LabStage::Queued;
                song.problem = "".into();
            });
        }
        let tasks: Vec<Task> = places.iter().map(|place| self.lab.borrow().tasks[*place].clone()).collect();
        std::thread::spawn(move || {
            // SAFETY: a plain call. The computer stays awake until this thread
            // ends.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            let screen = full_screen::Watch::default();
            let busy = || {
                let in_use = || (automatic && full_screen::unused_for() < AWAY).then_some(Wait::InUse);
                screen.taken().then_some(Wait::FullScreen).or_else(in_use)
            };
            let of_doing = places.clone();
            let ended = lab::run(
                &tasks,
                resolver.as_ref(),
                &stop,
                busy,
                |doing| {
                    let places = of_doing.clone();
                    unless(&stop, move |app| app.lab_doing(doing, &places));
                },
                |at, went| {
                    let place = places[at];
                    unless(&stop, move |app| app.lab_made(place, went));
                },
            );
            unless(&stop, move |app| match ended {
                Ok(()) => app.lab_ended("Finished", ""),
                Err(e) => {
                    app.enhance_refused(&e);
                    app.lab_ended("Stopped", &format!(": {e}"));
                }
            });
        });
    }

    /// Stops at once. What the computer is in the middle of ends a moment
    /// later.
    pub(crate) fn lab_stop(&self) {
        let test = {
            let mut page = self.lab.borrow_mut();
            let Some(stop) = &page.batch else { return };
            stop.store(true, Ordering::SeqCst);
            page.stopped = Some(Instant::now());
            page.songs.is_empty()
        };
        if test {
            self.lab_over("Test stopped", "");
        } else {
            self.lab_ended("Stopped", "");
        }
    }

    /// Someone is back at the computer: a batch that started by itself ends, so
    /// the page is theirs. The next one takes what is left.
    fn lab_back(&self) {
        if let Some(stop) = &self.lab.borrow().batch {
            stop.store(true, Ordering::SeqCst);
        }
        self.lab_ended("While you were away", "");
    }

    fn lab_note(&self, title: &str, detail: &str) {
        self.ui.set_lab_title(title.into());
        self.ui.set_lab_detail(sentence(detail).into());
    }

    fn lab_say(&self, title: &str, detail: &str, value: f32) {
        self.lab_note(title, detail);
        self.ui.set_lab_value(value);
    }

    fn lab_doing(&self, doing: Doing, places: &[usize]) {
        self.lab.borrow_mut().waiting = matches!(doing, Doing::Waiting(_));
        match doing {
            Doing::Model(part) => self.lab_say("Getting the better model", &format!("{:.0}% of 464 MB. This happens once.", part * 100.0), part),
            Doing::Testing(part) => self.lab_say("Testing the graphics card", "This takes a minute or two", part),
            Doing::Waiting(Wait::InUse) => self.lab_back(),
            Doing::Waiting(wait) => {
                self.lab.borrow_mut().pace.wait();
                for place in places {
                    self.lab_row(*place, |song| {
                        if song.stage == LabStage::Working {
                            song.stage = LabStage::Waiting;
                        }
                    });
                }
                let until = match wait {
                    Wait::FullScreen => "It goes on once nothing is full screen",
                    _ => "It goes on once other apps need less of the graphics card's memory",
                };
                self.lab_say("Paused", until, self.ui.get_lab_value().max(0.0));
            }
            Doing::Song(at, part) => {
                let takes: Vec<f32> = places.iter().map(|place| self.lab.borrow().tasks[*place].work.takes()).collect();
                let (done, all) = (takes[..at].iter().sum::<f32>() + part * takes[at], takes.iter().sum::<f32>());
                let left = self.lab.borrow_mut().pace.left(Instant::now(), done, all);
                let left = left.map(|seconds| format!(" • {}", local_files::time_left(seconds))).unwrap_or_default();
                let mut name = Default::default();
                self.lab_row(places[at], |song| {
                    song.stage = LabStage::Working;
                    name = song.item.title.clone();
                });
                self.lab_say(&format!("Song {} of {}", at + 1, places.len()), &format!("{name}{left}"), done / all);
            }
        }
    }

    fn lab_made(self: &Rc<Self>, place: usize, went: Result<(), String>) {
        if let Err(e) = &went {
            self.enhance_refused(e);
            let mut page = self.lab.borrow_mut();
            let task = page.tasks[place].clone();
            page.failed.insert(task);
        }
        self.lab_row(place, |song| match went {
            Ok(()) => {
                song.on = false;
                song.stage = LabStage::Done;
            }
            Err(e) => {
                song.stage = LabStage::Failed;
                song.problem = sentence(&e).into();
            }
        });
        self.lab_count();
    }

    /// A batch is over: `title`, and `why` after how many songs are done.
    fn lab_ended(&self, title: &str, why: &str) {
        let (songs, automatic) = (self.lab.borrow().songs.clone(), self.lab.borrow().automatic);
        let (mut made, mut more) = (0, Vec::new());
        for place in &songs {
            self.lab_row(*place, |song| match song.stage {
                LabStage::Done => made += 1,
                LabStage::Failed => {}
                // One stopped halfway starts over.
                _ => {
                    song.stage = LabStage::Idle;
                    more.push(*place);
                }
            });
        }
        if automatic {
            self.lab_more(more);
        }
        self.lab_over(title, &format!("{made} of {} done{why}", songs.len()));
    }
}

fn kept_ticks() -> impl Iterator<Item = Task> {
    store::load(TICKED).unwrap_or_default().lines().map(Task::from).collect::<Vec<_>>().into_iter()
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
        assert_eq!(pace.left(at(0), 0.0, 20.0), None);
        assert_eq!(pace.left(at(30), 1.0, 20.0), Some(570));
        pace.wait();
        assert_eq!(pace.left(at(5000), 1.0, 20.0), Some(570));
        assert_eq!(pace.left(at(5030), 2.0, 20.0), Some(540));
    }
}
