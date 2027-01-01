//! Tonearm Lab, a page for developers: the work this computer does on songs for
//! everyone, started by hand or by itself while nobody uses it
//! (`tonearm_core::lab`, docs/tonearm-lab.md).

use crate::{full_screen, local_files, on_ui, App, Target, LabSong, LabStage};
use slint::{Image, Model, ModelRc, TimerMode, VecModel};
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonearm_core::account::sentence;
use tonearm_core::connect_link::enhanced_line;
use tonearm_core::lastfm_stats::plays_text;
use tonearm_core::karaoke::{self, Vocals};
use tonearm_core::innertube::model::Item;
use tonearm_core::lab::{self, vocals, Candidate, Doing, Task, Wait, Work};
use tonearm_core::store;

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
    /// Songs asked for one by one, done before anything else: the first is
    /// the batch under way.
    asked: VecDeque<Asked>,
    /// The places left of the batch they came before.
    set_aside: Vec<usize>,
    /// What failed, which no batch starts on by itself.
    failed: HashSet<Task>,
    stopped: Option<Instant>,
    /// Ticked songs that couldn't be listed this time, kept for the next.
    unlisted: Vec<Task>,
    pace: Pace,
}

/// A song whose Enhanced vocals were asked for from its menu, the singing card
/// or another device.
struct Asked {
    song: Item,
    /// Another device asked, and hears how it went.
    elsewhere: bool,
    /// Why it couldn't be done.
    problem: String,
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
                app.fade_in();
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
            page.automatic = false;
            page.waiting = false;
        }
        self.ui.set_lab_running(false);
        self.lab_note(title, detail);
        // The model may be new here.
        self.connect_enhances();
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
        match page.asked.iter().position(|asked| asked.song.video_id.as_deref() == song) {
            Some(0) if !page.waiting => ("Enhancing", false),
            Some(_) => ("Waiting", false),
            None => ("Enhance", true),
        }
    }

    /// The Vocals button and card for the song playing, as the device playing
    /// it says while this computer is its remote. None for a Party guest who
    /// hears the host's speaker, whose sound isn't made here.
    pub(crate) fn show_singing(&self) {
        let song = self.playing_id();
        let (vocals, can_enhance) = match self.connect_remote_vocals() {
            _ if self.party_heard_elsewhere() => (None, false),
            Some(remote) => (remote, false),
            None => {
                let (badge, can_enhance) = self.singing_badge(song.as_deref());
                (karaoke::vocals(song.as_deref()).map(|v| Vocals { badge: badge.into(), ..v }), can_enhance)
            }
        };
        let ui = &self.ui;
        ui.set_singing_available(vocals.is_some());
        let here = self.connect_remote_vocals().is_none();
        let cuts = here && karaoke::clean::on() && vocals.as_ref().is_some_and(|v| v.trouble.is_empty());
        if self.dims_cuts.replace(cuts) != cuts {
            self.rewrap_lyrics();
        }
        let Some(vocals) = vocals else { return };
        let presets: &[&str] = if here { &karaoke::clean::PRESETS } else { &[] };
        if ui.get_singing_presets().row_count() != presets.len() {
            ui.set_singing_presets(ModelRc::new(VecModel::from_iter(presets.iter().map(|&name| name.into()))));
        }
        ui.set_singing_preset(karaoke::clean::preset().map_or(-1, |i| i as i32));
        let says = if !vocals.trouble.is_empty() || !here || !karaoke::clean::on() { vocals.trouble } else { self.clean_says(song.as_deref()) };
        ui.set_singing_trouble(says.into());
        ui.set_singing_badge(vocals.badge.into());
        ui.set_singing_can_enhance(can_enhance);
        ui.set_singing_enhanced(vocals.enhanced);
        ui.set_singing(vocals.level);
    }

    /// What Clean takes out of the song playing.
    fn clean_says(&self, song: Option<&str>) -> String {
        song.and_then(karaoke::clean::says).unwrap_or_else(|| match self.ui.get_lyrics_state() {
            0 | 1 => "Looking for the lyrics.".into(),
            _ => "No lyrics found, so nothing is taken out.".into(),
        })
    }

    pub(crate) fn pick_singing_preset(self: &Rc<Self>, preset: i32) {
        karaoke::clean::pick(preset.max(0) as usize);
        if karaoke::clean::on() {
            self.load_lyrics();
        }
        self.show_singing();
    }

    pub(crate) fn turn_singing(&self, level: f32) {
        if !self.with_remote(|link| link.remote_vocals(level)) {
            karaoke::set_level(level);
        }
    }

    pub(crate) fn toggle_singing(&self) {
        if !self.with_remote(|link| link.remote_toggle_vocals()) {
            karaoke::toggle();
        }
        self.show_singing();
    }

    /// Whether this computer makes Enhanced vocals.
    pub(crate) fn enhances_here(&self) -> bool {
        self.ui.get_developer() && vocals::has_model()
    }

    /// Whether `song`'s menu offers to enhance it: here, or on another computer.
    pub(crate) fn can_enhance(&self, song: &Item) -> bool {
        let asked = || self.lab.borrow().asked.iter().any(|asked| asked.song.video_id == song.video_id);
        self.ui.get_developer() && !asked()
    }

    /// Enhance vocals in a song's menu.
    pub(crate) fn enhance_picked(self: &Rc<Self>, song: Item) {
        if self.enhances_here() {
            self.toast(format!("Enhancing {}", song.title));
            self.enhance(song, false);
        } else {
            self.connect_enhance(&song);
        }
    }

    /// Makes the better map of `song` before anything else but those asked for
    /// earlier. `elsewhere`: another device asked.
    pub(crate) fn enhance(self: &Rc<Self>, song: Item, elsewhere: bool) {
        {
            let mut page = self.lab.borrow_mut();
            if let Some(asked) = page.asked.iter_mut().find(|asked| asked.song.video_id == song.video_id) {
                asked.elsewhere |= elsewhere;
                return;
            }
            page.asked.push_back(Asked { song, elsewhere, problem: String::new() });
            if page.asked.len() > 1 {
                return;
            }
        }
        self.lab_set_aside();
        self.enhance_first();
    }

    /// Starts on the first song asked for, or with none left goes on with the
    /// batch they came before.
    fn enhance_first(self: &Rc<Self>) {
        let Some(song) = self.lab.borrow().asked.front().map(|asked| asked.song.clone()) else {
            let places = std::mem::take(&mut self.lab.borrow_mut().set_aside);
            self.lab_run(places, false);
            return;
        };
        let task = Task { work: Work::Vocals, song: song.video_id.clone().unwrap_or_default() };
        let known = self.lab.borrow().tasks.iter().position(|other| *other == task);
        let place = known.unwrap_or_else(|| self.lab_add(task, song));
        self.lab_run(vec![place], false);
    }

    /// The first song asked for is over: whoever asked hears how it went, and
    /// the next starts.
    fn enhance_over(self: &Rc<Self>) {
        let Some(asked) = self.lab.borrow_mut().asked.pop_front() else { return };
        let Asked { song, elsewhere, problem } = asked;
        let id = song.video_id.as_deref().unwrap_or_default();
        if elsewhere {
            self.connect_enhanced(id, &problem);
        } else if !problem.is_empty() || self.playing_id().as_deref() != Some(id) {
            self.toast(enhanced_line(&song.title, &problem));
        }
        self.enhance_first();
    }

    /// Puts a song the lists don't have at the end of them: its place.
    fn lab_add(self: &Rc<Self>, task: Task, song: Item) -> usize {
        let (generation, place) = (self.lab.borrow().generation, self.lab.borrow().tasks.len());
        let item = self.list_data(&song, place, Target::LabCover { generation, id: place });
        let mut page = self.lab.borrow_mut();
        page.tasks.push(task);
        page.songs_shown.push(song);
        page.lists[MINE].push(LabSong { item, ..LabSong::default() });
        self.ui.set_lab_mine(ModelRc::from(page.lists[MINE].clone()));
        place
    }

    /// Stops the batch under way to go on with it later, unless it is one that
    /// starts again by itself.
    fn lab_set_aside(&self) {
        let left = {
            let page = self.lab.borrow();
            let rows: Vec<LabSong> = page.lists.iter().flat_map(|list| list.iter()).collect();
            let left = |place: &usize| !matches!(rows[*place].stage, LabStage::Done | LabStage::Failed);
            if page.automatic { Vec::new() } else { page.songs.iter().copied().filter(left).collect() }
        };
        self.lab_halt();
        self.lab.borrow_mut().set_aside = left;
    }

    /// Makes the better map of the song playing.
    pub(crate) fn enhance_singing(self: &Rc<Self>) {
        let song = self.player.borrow().queue.current().cloned();
        if let Some(song) = song.filter(|song| self.singing_badge(song.video_id.as_deref()).1) {
            self.enhance(song, false);
        }
    }

    /// Keeps why the song asked for has no better map, for `enhance_over`.
    fn enhance_refused(&self, why: &str) {
        if let Some(asked) = self.lab.borrow_mut().asked.front_mut() {
            asked.problem = crate::plain(why);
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
            full_screen::stay_awake();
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
            unless(&stop, move |app| {
                match ended {
                    Ok(()) => app.lab_ended("Finished", ""),
                    Err(e) => {
                        app.enhance_refused(&e);
                        app.lab_ended("Stopped", &format!(": {e}"));
                    }
                }
                app.enhance_over();
            });
        });
    }

    /// Stops the work and what was to come after it.
    pub(crate) fn lab_stop(&self) {
        let asked = {
            let mut page = self.lab.borrow_mut();
            page.set_aside.clear();
            std::mem::take(&mut page.asked)
        };
        for asked in asked.iter().filter(|asked| asked.elsewhere) {
            self.connect_enhanced(asked.song.video_id.as_deref().unwrap_or_default(), "it was stopped on the computer");
        }
        self.lab_halt();
    }

    /// Stops at once. What the computer is in the middle of ends a moment
    /// later.
    fn lab_halt(&self) {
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
        self.ui.set_lab_detail(sentence(&crate::plain(detail)).into());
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

    fn lab_made(&self, place: usize, went: Result<(), String>) {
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
                song.problem = sentence(&crate::plain(&e)).into();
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
