//! Tonearm DJ on Windows (docs/tonearm-dj.md): its picker, and keeping the
//! queue one pick ahead. What to pick, and what counts as a skip, is
//! `tonearm_core::dj::live`; its calls run off the event loop.

use crate::{innertube, on_ui, App, DjGenre, ItemData, PlayingFrom};
use slint::{Image, Model, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use tonearm_core::connect_link::PartySetting;
use tonearm_core::dj::live::{self, Answered, Ask, Choice, Desk, Discover, Style};
use tonearm_core::dj_cover;
use tonearm_core::party_mode::Mode;
use tonearm_core::queue::Repeat;

type Item = innertube::model::Item;

#[derive(Default)]
pub(crate) struct LiveDj {
    desk: Desk,
    /// The genres the picker offers, (tag, name), once found.
    genres: Vec<(String, String)>,
    /// Follows the songs being gathered while the picker waits on them.
    gathering: Timer,
    /// The queue panel's row while it plays, in place of its picks.
    row: Option<ItemData>,
    /// Where the queue came from before Party DJ took over.
    before: Option<PlayingFrom>,
}

thread_local! {
    static DJ: RefCell<LiveDj> = RefCell::default();
}

impl App {
    /// The picker: genres and how much is new, or signing in first.
    pub(crate) fn dj_show(self: &Rc<Self>) {
        if self.dj_elsewhere() {
            return;
        }
        let style = live::last_style();
        self.ui.set_dj_discover(Discover::ALL.iter().position(|d| *d == style.discover).unwrap_or(0) as i32);
        self.dj_show_genres(&style.genres);
        self.ui.set_dj_open(true);
        if !live::open() {
            return;
        }
        self.ui.set_dj_loading(self.ui.get_dj_genres().row_count() == 0);
        self.ui.set_dj_wait(if live::songs_kept() { "" } else { live::GETTING_READY }.into());
        self.dj_follow_gathering();
        let client = self.client.clone();
        self.api.run(move || {
            let genres = live::genres(&client);
            on_ui(move |app| {
                let new = DJ.with_borrow_mut(|dj| std::mem::replace(&mut dj.genres, genres.clone()) != genres);
                if new {
                    let picked = app.dj_picked_genres();
                    app.dj_show_genres(if picked.is_empty() { &style.genres } else { &picked });
                }
                app.ui.set_dj_wait(if genres.is_empty() { live::NO_GENRES } else { "" }.into());
                app.ui.set_dj_loading(false);
            });
        });
    }

    /// Fills the picker's bar as the songs are gathered, until the genres
    /// are in or it is closed.
    fn dj_follow_gathering(&self) {
        self.ui.set_dj_gathered(-1.0);
        DJ.with_borrow(|dj| {
            dj.gathering.start(TimerMode::Repeated, Duration::from_millis(250), || {
                on_ui(|app| {
                    if app.ui.get_dj_open() && app.ui.get_dj_loading() {
                        app.ui.set_dj_gathered(live::gathering().unwrap_or(-1.0));
                    } else {
                        DJ.with_borrow(|dj| dj.gathering.stop());
                    }
                });
            });
        });
    }

    fn dj_show_genres(&self, on: &[String]) {
        let genres: Vec<DjGenre> = DJ.with_borrow(|dj| {
            dj.genres.iter().map(|(tag, name)| DjGenre { name: name.as_str().into(), on: on.contains(tag) }).collect()
        });
        self.ui.set_dj_genres(ModelRc::new(VecModel::from(genres)));
    }

    pub(crate) fn dj_toggle_genre(&self, index: usize) {
        let genres = self.ui.get_dj_genres();
        if let Some(genre) = genres.row_data(index) {
            genres.set_row_data(index, DjGenre { on: !genre.on, ..genre });
        }
    }

    fn dj_picked_genres(&self) -> Vec<String> {
        let shown = self.ui.get_dj_genres();
        DJ.with_borrow(|dj| dj.genres.iter().zip(shown.iter()).filter(|(_, g)| g.on).map(|((tag, _), _)| tag.clone()).collect())
    }

    /// The picker's Start.
    pub(crate) fn dj_start_picked(self: &Rc<Self>) {
        let discover = Discover::ALL.get(self.ui.get_dj_discover() as usize).copied().unwrap_or_default();
        self.dj_start(Style { genres: self.dj_picked_genres(), discover }, false);
    }

    /// Starts a set. The card shows it starting until its first song is
    /// found; anything else played meanwhile wins. `for_party` as Party DJ
    /// comes on with nothing playing: only if it is still on by then.
    pub(crate) fn dj_start(self: &Rc<Self>, style: Style, for_party: bool) {
        if self.dj_elsewhere() {
            return;
        }
        if self.player.borrow().queue.party_dj() {
            return self.dj_restyle(style);
        }
        self.set_starting(live::ID);
        let before = self.playing_from.borrow().clone();
        let client = self.client.clone();
        self.api.run(move || {
            if !live::songs_kept() {
                on_ui(|app| app.toast(live::GETTING_READY));
            }
            let first = live::begin(&client, style);
            on_ui(move |app| {
                app.set_starting("");
                let wanted = !for_party || app.party_mode_here() == Mode::Dj && app.player.borrow().queue.items().is_empty();
                match first {
                    Ok(pick) if wanted && *app.playing_from.borrow() == before => {
                        app.set_queue_from(vec![pick.item], 0, PlayingFrom::page(live::ID, live::NAME));
                    }
                    Ok(_) => {}
                    Err(why) => app.toast_problem(why),
                }
            });
        });
    }

    /// A set started while Party DJ plays keeps the songs people queued: the
    /// one playing takes the style, and moves on.
    fn dj_restyle(self: &Rc<Self>, style: Style) {
        self.set_starting(live::ID);
        let client = self.client.clone();
        self.api.run(move || {
            let done = live::restyle(&client, style);
            on_ui(move |app| {
                app.set_starting("");
                match done {
                    Ok(()) => {
                        DJ.with_borrow_mut(|dj| {
                            if let Some(row) = &mut dj.row {
                                row.subtitle = live::last_style().line().into();
                            }
                        });
                        app.dj_switch();
                    }
                    Err(why) => app.toast_problem(why),
                }
            });
        });
    }

    /// Starts or ends Party DJ, as the Party this computer hosts and plays
    /// has it, and keeps its picks coming. Each beat of the Party's timer,
    /// and with `picked` as the host picks it.
    pub(crate) fn dj_for_party(self: &Rc<Self>, picked: bool) {
        // An editor's preview plays its pair alone.
        if self.held.borrow().is_some() {
            return;
        }
        let hosted = self.party_mode_here() == Mode::Dj;
        let (on, dj, empty) = {
            let queue = &self.player.borrow().queue;
            (queue.party_dj(), queue.dj(), queue.items().is_empty())
        };
        if on && hosted {
            if !self.connect_showing() && self.dj_check() {
                self.prefetch_next();
            }
            return;
        }
        if on {
            let before = DJ.with_borrow_mut(|dj| {
                dj.desk.end_party();
                dj.before.take()
            });
            let (stopped, repeat) = {
                let queue = &mut self.player.borrow_mut().queue;
                (queue.end_party_dj(|a, b| a.video_id == b.video_id), queue.repeat)
            };
            if stopped {
                self.keep_playing_from(before.unwrap_or_default());
                self.ui.set_repeat(repeat.number());
                self.show_now();
            }
            self.dj_show_switching();
        } else if hosted && !self.connect_showing() && self.connect_holds_party() {
            if picked && !live::songs_kept() {
                self.toast(live::GETTING_READY);
            }
            if empty {
                if picked {
                    self.dj_start(live::last_style(), true);
                }
                return;
            }
            self.player.borrow_mut().queue.start_party_dj(!picked);
            if !dj {
                let from = self.playing_from.borrow().clone();
                DJ.with_borrow_mut(|dj| dj.before = Some(from));
                self.keep_playing_from(PlayingFrom::page(live::ID, live::NAME));
                self.dj_took_over();
                self.show_now();
            }
            let player = self.player.borrow();
            DJ.with_borrow_mut(|dj| dj.desk.start_party(&player.queue));
        } else {
            return;
        }
        self.rebuild_queue_model();
        self.extend_with_radio();
        self.prefetch_next();
    }

    /// Where the queue comes from as a session keeps it (`Queue::lent`).
    pub(crate) fn kept_from(&self) -> PlayingFrom {
        if self.player.borrow().queue.lent() {
            return DJ.with_borrow(|dj| dj.before.clone()).unwrap_or_default();
        }
        self.playing_from.borrow().clone()
    }

    /// Says why it can't start here, when another device or a Party's host
    /// has the queue.
    fn dj_elsewhere(self: &Rc<Self>) -> bool {
        let why = if self.party_guest() {
            "The Party's host picks what plays"
        } else if self.connect_showing() {
            "Move playback to this computer to use Tonearm DJ here"
        } else {
            return false;
        };
        self.toast(why);
        true
    }

    /// The queue just filled is the DJ's: a new set's, or one put back.
    pub(crate) fn dj_took_over(&self) {
        self.player.borrow_mut().queue.start_dj();
        self.ui.set_repeat(Repeat::Off.number());
        DJ.with_borrow_mut(|dj| {
            dj.desk.start();
            let art = Image::load_from_path(std::path::Path::new(dj_cover::live().trim_start_matches("file:"))).ok();
            dj.row = Some(ItemData {
                title: live::PICKING.into(),
                subtitle: live::last_style().line().into(),
                has_art: art.is_some(),
                art: art.unwrap_or_default(),
                ..Default::default()
            });
        });
    }

    /// The row standing for its picks in the queue panel.
    pub(crate) fn dj_row(&self) -> ItemData {
        DJ.with_borrow(|dj| dj.row.clone()).unwrap_or_default()
    }

    /// Asks for the next pick if the queue wants one. Called whenever what
    /// follows the playing song may have changed. Whether a pick was taken
    /// out, as it no longer fits.
    pub(crate) fn dj_check(self: &Rc<Self>) -> bool {
        let (ask, taken) = {
            let mut player = self.player.borrow_mut();
            let before = player.queue.items().len();
            let ask = DJ.with_borrow_mut(|dj| dj.desk.ask(&mut player.queue, |item| self.party_owner(item)));
            (ask, player.queue.items().len() != before)
        };
        if taken {
            self.rebuild_queue_model();
        }
        let Some(ask) = ask else { return taken };
        let client = self.client.clone();
        self.api.run(move || {
            let pick = live::next(&client, &ask).and_then(|choice| choice.song(|pick| Ok(pick.item)));
            on_ui(move |app| app.dj_picked(ask, pick));
        });
        taken
    }

    fn dj_picked(self: &Rc<Self>, ask: Ask, mut pick: Result<Choice<Item>, String>) {
        // The song picked by hand is on its way in, by its place.
        if ask.leads() && self.hand_fade.borrow().is_some() {
            pick = Ok(Choice::Straight);
        }
        let answered = {
            let mut player = self.player.borrow_mut();
            DJ.with_borrow_mut(|dj| dj.desk.answer(&mut player.queue, ask, pick))
        };
        match answered {
            Answered::Play { song, go } => {
                self.extend_queue(vec![song], false);
                if go {
                    self.change_by("Tonearm DJ's pick came in").next();
                }
            }
            Answered::Led => {
                self.rebuild_queue_model();
                self.prefetch_next();
            }
            Answered::Late => {}
            Answered::Over(why) => {
                self.toast(why);
                if self.party_mode_here() == Mode::Dj {
                    self.party_setting(PartySetting::Mode(Mode::Normal));
                }
                self.sync_up_next();
                self.extend_with_radio();
            }
        }
        self.dj_show_switching();
        self.dj_check();
    }

    fn dj_show_switching(&self) {
        self.ui.set_dj_switching(DJ.with_borrow(|dj| dj.desk.switching()));
    }

    /// "Switch it up": another vibe, and on to it once it is picked.
    pub(crate) fn dj_switch(self: &Rc<Self>) {
        let on = {
            let mut player = self.player.borrow_mut();
            DJ.with_borrow_mut(|dj| dj.desk.switch(&mut player.queue))
        };
        if on {
            self.dj_show_switching();
            self.rebuild_queue_model();
            self.dj_check();
        }
    }

    /// Next was asked for before the pick was in: on to it once it is.
    pub(crate) fn dj_hurry(&self) {
        let player = self.player.borrow();
        DJ.with_borrow_mut(|dj| dj.desk.hurry(&player.queue));
    }

    /// A song in the queue plays as another version of it.
    pub(crate) fn dj_swapped(&self, old: &str, new: &str) {
        DJ.with_borrow_mut(|dj| dj.desk.swapped(old, new));
    }

    /// The song playing is over, `heard` seconds into its `length`.
    pub(crate) fn dj_over(&self, heard: f32, length: f32) {
        let player = self.player.borrow();
        if let Some(song) = player.queue.current().filter(|_| player.queue.dj()) {
            DJ.with_borrow_mut(|dj| dj.desk.over(song, heard, length));
        }
    }
}
