//! Tonearm DJ on the phone (docs/tonearm-dj.md): its picker, and keeping the
//! queue one pick ahead. What to pick, and what counts as a skip, is
//! `tonearm_core::dj::live`.

use crate::{resume, song, Song, Tonearm, TonearmError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tonearm_core::connect_link::PartySetting;
use tonearm_core::dj::live::{self, Answered, Ask, Choice, Discover, Queued, Style};
use tonearm_core::dj_cover;
use tonearm_core::innertube::model::Item;
use tonearm_core::party_mode::Mode;

/// Where the queue came from before Party DJ took over: its playlist,
/// whether it mixed, and its line.
type Before = (Option<String>, bool, Option<crate::playing_from::PlayingFrom>);
static BEFORE: Mutex<Option<Before>> = Mutex::new(None);
/// The host has just picked Party DJ, rather than it carrying on.
static PICKED: AtomicBool = AtomicBool::new(false);

/// The playlist the queue came from before, and whether it mixed.
pub(crate) fn before() -> (Option<String>, bool) {
    BEFORE.lock().unwrap().as_ref().map(|(origin, mix, _)| (origin.clone(), *mix)).unwrap_or_default()
}

pub(crate) fn party_dj_picked() {
    PICKED.store(true, Ordering::SeqCst);
}

impl Queued for Song {
    fn item(&self) -> Item {
        resume::to_saved(self)
    }
}

/// A genre the picker offers.
#[derive(uniffi::Record, Clone)]
pub struct DjGenre {
    pub tag: String,
    pub name: String,
}

/// What the picker opens on.
#[derive(uniffi::Record)]
pub struct DjChoices {
    /// Signed in to a Tonearm account, which it needs.
    pub open: bool,
    /// The genres picked last, by tag.
    pub genres: Vec<String>,
    /// How much new music, and the one picked last.
    pub levels: Vec<String>,
    pub level: u32,
}

/// The queue's row standing for its picks.
#[derive(uniffi::Record)]
pub struct DjRow {
    pub title: String,
    pub line: String,
    pub cover: String,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Eq)]
pub enum DjState {
    Off,
    Playing,
    /// Playing, with the next song not in yet: Next has nothing to go to.
    Picking,
    /// "Switch it up" was pressed, and its song isn't in yet.
    Switching,
}

#[uniffi::export]
impl Tonearm {
    pub fn dj_choices(&self) -> DjChoices {
        let style = live::last_style();
        DjChoices {
            open: live::open(),
            genres: style.genres,
            levels: Discover::ALL.iter().map(|d| d.name().to_string()).collect(),
            level: Discover::ALL.iter().position(|d| *d == style.discover).unwrap_or(0) as u32,
        }
    }

    /// What to say while a set starts, when that will take a while.
    pub fn dj_getting_ready(&self) -> Option<String> {
        (live::open() && !live::songs_kept()).then(|| live::GETTING_READY.to_string())
    }

    /// How far that has got, 0 to 1, or below 0 when it can't be told.
    pub fn dj_gathering(&self) -> f32 {
        live::gathering().unwrap_or(-1.0)
    }

    /// What to say when there are no genres to pick from.
    pub fn dj_no_genres(&self) -> String {
        live::NO_GENRES.into()
    }

    /// The genres to pick from. Blocks, a minute the first time.
    pub fn dj_genres(&self) -> Vec<DjGenre> {
        live::genres(&self.client).into_iter().map(|(tag, name)| DjGenre { tag, name }).collect()
    }

    /// The picker's Start. Blocks until the first song is found.
    pub fn dj_start(&self, genres: Vec<String>, level: u32) -> Result<(), TonearmError> {
        self.dj_begin(Style { genres, discover: Discover::ALL.get(level as usize).copied().unwrap_or_default() }, false)
    }

    /// Off too while another device or a Party's host has the queue.
    pub fn dj_state(&self) -> DjState {
        let (dj, picking) = {
            let queue = self.queue.lock().unwrap();
            (queue.dj(), queue.picking())
        };
        if self.remote_view().is_some() || !dj {
            DjState::Off
        } else if self.desk.lock().unwrap().switching() {
            DjState::Switching
        } else if picking {
            DjState::Picking
        } else {
            DjState::Playing
        }
    }

    pub fn dj_row(&self) -> DjRow {
        DjRow { title: live::PICKING.into(), line: live::last_style().line(), cover: dj_cover::live() }
    }

    /// "Switch it up": another vibe, and on to it once it is picked.
    pub fn dj_switch(self: Arc<Self>) {
        let on = {
            let mut queue = self.queue.lock().unwrap();
            self.desk.lock().unwrap().switch(&mut queue)
        };
        if on {
            self.changed();
            self.dj_check();
        }
    }
}

impl Tonearm {
    /// Starts a set. Anything else played while its first song is found
    /// wins. `for_party` as Party DJ comes on with nothing playing: only if
    /// it is still on by then.
    pub(crate) fn dj_begin(&self, style: Style, for_party: bool) -> Result<(), TonearmError> {
        if crate::party::guest() {
            return Err("The Party's host picks what plays".to_string().into());
        }
        if self.connect_remote_view().is_some() {
            return Err(format!("Move playback to this phone to use {} here", live::NAME).into());
        }
        // While Party DJ plays, the songs people queued stay: the set takes
        // the style, and moves on.
        if self.queue.lock().unwrap().party_dj() {
            live::restyle(&self.client, style)?;
            let mut queue = self.queue.lock().unwrap();
            self.desk.lock().unwrap().switch(&mut queue);
            drop(queue);
            self.changed();
            return Ok(());
        }
        let before = self.request.load(Ordering::SeqCst);
        let pick = live::begin(&self.client, style)?;
        let wanted = !for_party || crate::party::host_mode() == Mode::Dj && self.queue.lock().unwrap().items().is_empty();
        if !wanted || self.request.load(Ordering::SeqCst) != before {
            return Ok(());
        }
        let first = song(&pick.item).ok_or_else(|| "Nothing to play".to_string())?;
        self.start_list(vec![first], 0, Some(live::ID.into()), false, true)
    }

    /// The queue just filled is the DJ's.
    pub(crate) fn dj_took_over(&self) {
        self.queue.lock().unwrap().start_dj();
        self.desk.lock().unwrap().start();
    }

    /// Starts or ends Party DJ, as the Party this phone hosts and plays has
    /// it. The queue thread calls it often.
    pub(crate) fn dj_for_party(self: &Arc<Self>) {
        let hosted = crate::party::host_mode() == Mode::Dj;
        let (on, dj, empty) = {
            let queue = self.queue.lock().unwrap();
            (queue.party_dj(), queue.dj(), queue.items().is_empty())
        };
        // An editor's preview plays its pair alone.
        if on == hosted || self.held.lock().unwrap().is_some() {
            return;
        }
        if on {
            self.desk.lock().unwrap().end_party();
            let before = BEFORE.lock().unwrap().take();
            if self.queue.lock().unwrap().end_party_dj(|a, b| a.video_id == b.video_id) {
                let (origin, mix, from) = before.unwrap_or_default();
                *self.playlist_origin.lock().unwrap() = origin;
                self.mix_mode.store(mix, Ordering::SeqCst);
                self.keep_playing_from(from);
            }
        } else {
            if self.connect_remote_view().is_some() || !crate::connect::holds_party() {
                return;
            }
            let picked = PICKED.swap(false, Ordering::SeqCst);
            if picked && !live::songs_kept() {
                crate::party::note(live::GETTING_READY);
            }
            if empty {
                if picked {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        if let Err(why) = me.dj_begin(live::last_style(), true) {
                            crate::party::note(why.to_string());
                        }
                    });
                }
                return;
            }
            self.queue.lock().unwrap().start_party_dj(!picked);
            if !dj {
                self.stop_spotify_filling();
                let origin = self.playlist_origin.lock().unwrap().replace(live::ID.into());
                let mix = self.mix_mode.swap(true, Ordering::SeqCst);
                *BEFORE.lock().unwrap() = Some((origin, mix, self.from.lock().unwrap().clone()));
                self.keep_playing_from(crate::playing_from::playing_from_page(live::ID.into(), live::NAME.into()));
                self.dj_took_over();
            }
            let queue = self.queue.lock().unwrap();
            self.desk.lock().unwrap().start_party(&queue);
        }
        self.plans.lock().unwrap().forget();
        self.analyze_when_needed();
        self.changed();
    }

    /// Asks for the next pick if the queue wants one. The queue thread calls
    /// it often. A set put back waits for play first.
    pub(crate) fn dj_check(self: &Arc<Self>) {
        if !self.queue.lock().unwrap().dj() || (self.waiting().is_some() && !self.desk.lock().unwrap().wanted()) {
            return;
        }
        let owner = crate::party::owners();
        let (ask, taken) = {
            let mut queue = self.queue.lock().unwrap();
            let before = queue.items().len();
            let ask = self.desk.lock().unwrap().ask(&mut queue, owner);
            (ask, queue.items().len() != before)
        };
        if taken {
            self.changed();
        }
        let Some(ask) = ask else { return };
        let me = self.clone();
        std::thread::spawn(move || {
            let pick = live::next(&me.client, &ask)
                .and_then(|choice| choice.song(|pick| song(&pick.item).ok_or_else(|| "Nothing to play".to_string())));
            me.dj_picked(ask, pick);
        });
    }

    fn dj_picked(&self, ask: Ask, pick: Result<Choice<Song>, String>) {
        let mut over = None;
        let from = {
            // Not while the queue moves on to a song by its place.
            let _turn = self.turn.lock().unwrap();
            let mut queue = self.queue.lock().unwrap();
            let answered = self.desk.lock().unwrap().answer(&mut queue, ask, pick);
            match answered {
                Answered::Play { song, go } => {
                    queue.extend([song]);
                    go.then(|| queue.index())
                }
                Answered::Led | Answered::Late => None,
                Answered::Over(why) => {
                    crate::playing::log(&format!("{} stopped: {why}", live::NAME));
                    over = Some(why);
                    None
                }
            }
        };
        if let Some(why) = over.filter(|_| crate::party::host_mode() == Mode::Dj) {
            crate::party::note(why);
            self.party_setting(PartySetting::Mode(Mode::Normal));
        }
        self.changed();
        if let Some(from) = from.filter(|_| self.remote_view().is_none()) {
            crate::playing::log("song change: Tonearm DJ's pick came in");
            // Unless Next was pressed again and has gone on to it already.
            if let Err(e) = self.step(|queue| (queue.index() == from).then(|| queue.next())) {
                eprintln!("tonearm: the DJ's pick didn't start: {e}");
            }
        }
    }

    /// Next was asked for before the pick was in: on to it once it is.
    pub(crate) fn dj_hurry(&self) {
        let queue = self.queue.lock().unwrap();
        self.desk.lock().unwrap().hurry(&queue);
    }

    /// The queue leaves its song for the one at `to`, where the engine is.
    pub(crate) fn dj_leaving(&self, to: usize) {
        if to == self.queue.lock().unwrap().index() {
            return;
        }
        let status = &self.audio.status;
        let seconds = |ms: &std::sync::atomic::AtomicU64| ms.load(Ordering::SeqCst) as f32 / 1000.0;
        // One that never started says nothing: the engine's place is still
        // the last song's.
        let started = self.song_started() && self.waiting().is_none();
        let (heard, length) = if started { (seconds(&status.position_ms), seconds(&status.duration_ms)) } else { (0.0, 0.0) };
        self.dj_over(heard, length);
    }

    /// The song playing is over, `heard` seconds into its `length`.
    pub(crate) fn dj_over(&self, heard: f32, length: f32) {
        let queue = self.queue.lock().unwrap();
        if let Some(song) = queue.current().filter(|_| queue.dj()) {
            self.desk.lock().unwrap().over(song, heard, length);
        }
    }
}
