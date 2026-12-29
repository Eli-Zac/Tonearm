//! Tonearm Connect on the phone (docs/tonearm-connect.md). Who is active,
//! remote mode's bookkeeping, the Devices lines, moves and commands are the
//! core's `connect_link::Link`, shared with the desktop; this is the
//! phone's side: its player, and what the Devices sheet and Settings read.
//!
//! As a remote, the phone's own queue waits, paused, and `queue`,
//! `now_playing` and `playback` give the active device's (see `remote_view`
//! in lib.rs), as for a Party guest; the buttons go to the active device.
//! The link runs on its own thread while signed in and on.

use crate::party::{note, Remote};
use crate::{resume, song, PlayState, Song, Tonearm};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tonearm_core::connect::HandOff;
use tonearm_core::connect_link::{self, Command, Link, Role, Row, Todo};
use tonearm_core::innertube::model::Item;
use tonearm_core::karaoke::Vocals;
use tonearm_core::queue::Added;
use tonearm_core::{account, offline, settings};

/// One of the account's other devices in the Devices sheet, or this phone
/// ("Move playback here") while another device plays.
#[derive(uniffi::Record, Clone)]
pub struct ConnectLine {
    pub name: String,
    /// What it plays.
    pub line: String,
    /// "phone", "tablet" or "computer"; empty for this phone.
    pub kind: String,
    pub here: bool,
}

/// Tonearm Connect as the Devices sheet and Settings show it.
#[derive(uniffi::Record, Clone)]
pub struct ConnectView {
    /// The switch in Settings.
    pub on: bool,
    pub signed_in: bool,
    /// Connected to the account's other devices now.
    pub live: bool,
    /// The device playing, while this phone is its remote; empty otherwise.
    pub remote: String,
    pub remote_kind: String,
    pub devices: Vec<ConnectLine>,
    /// One of the account's computers shares its songs over the home
    /// network, which Android 17 asks the user about.
    pub library: bool,
}

static LINK: Mutex<Option<Link>> = Mutex::new(None);

/// This phone turned stealth mode on or off: the account's other devices follow.
pub(crate) fn send_stealth(on: bool) {
    if let Some(link) = LINK.lock().unwrap().as_mut() {
        link.set_stealth(on);
    }
}

/// Whether another of the account's devices plays now.
pub(crate) fn others_playing() -> bool {
    LINK.lock().unwrap().as_ref().is_some_and(Link::others_playing)
}
/// The link's thread should stop.
static STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
/// The Devices lines as last shown, and a count bumped when they change.
static ROWS: Mutex<Vec<Row>> = Mutex::new(Vec::new());
static VERSION: AtomicU64 = AtomicU64::new(0);
/// How long after the engine's place this phone's sound is heard, as the
/// app measured it (`connect_heard_latency`), for the remotes' lyrics.
static HEARD_MS: AtomicU64 = AtomicU64::new(0);
/// The core, for starting the link from where only `&self` is at hand.
static ME: OnceLock<Weak<Tonearm>> = OnceLock::new();

/// Songs an AI assistant queued by id alone, for `look_up_and_add`'s worker.
static LOOK_UPS: Mutex<Option<std::sync::mpsc::Sender<(Item, bool)>>> = Mutex::new(None);

/// Looks up the title, artist and cover of a song sent by its id alone, then
/// queues it. One worker keeps the songs in the order they came.
fn look_up_and_add(item: Item, next: bool) {
    let mut sender = LOOK_UPS.lock().unwrap();
    let send = sender.get_or_insert_with(|| {
        let (send, receive) = std::sync::mpsc::channel::<(Item, bool)>();
        std::thread::spawn(move || {
            for (item, next) in receive {
                let Some(me) = ME.get().and_then(Weak::upgrade) else { continue };
                let Some(id) = item.video_id.clone() else { continue };
                let found = me.client.song(&id);
                // Not found: queued as it came, its title filled in as it plays.
                me.add_item(found.unwrap_or(item), next);
            }
        });
        send
    });
    let _ = send.send((item, next));
}

fn bump() {
    VERSION.fetch_add(1, Ordering::SeqCst);
}

/// Keeps the core for `begin`. Called once it is made.
pub(crate) fn remember(me: Weak<Tonearm>) {
    let _ = ME.set(me);
}

/// The core, for work on a thread of its own.
pub(crate) fn core() -> Option<Arc<Tonearm>> {
    ME.get().and_then(Weak::upgrade)
}

/// Connects when signed in to a Tonearm account and Tonearm Connect is on.
pub(crate) fn begin() {
    if LINK.lock().unwrap().is_some() || !settings::connect_on() || account::current().is_none() {
        return;
    }
    let Some(mut link) = Link::start(env!("CARGO_PKG_VERSION"), tonearm_core::connect::ASSISTANT_BASIC) else { return };
    // A Party joined before connecting becomes the account's.
    if let Some(ticket) = crate::party::ticket() {
        link.set_party(Some(&ticket));
    }
    *LINK.lock().unwrap() = Some(link);
    let stop = Arc::new(AtomicBool::new(false));
    *STOP.lock().unwrap() = Some(stop.clone());
    let me = ME.get().cloned().unwrap_or_default();
    std::thread::Builder::new()
        .name("connect-phone".into())
        .spawn(move || {
            let beat = std::thread::current();
            if let Some(link) = LINK.lock().unwrap().as_ref() {
                link.on_event(move || beat.unpark());
            }
            while !stop.load(Ordering::SeqCst) {
                std::thread::park_timeout(Duration::from_millis(250));
                let Some(tonearm) = me.upgrade() else { return };
                tonearm.connect_beat();
            }
        })
        .ok();
    bump();
}

/// Runs `f` on the link while a remote; false otherwise, for the phone to do
/// it itself.
pub(crate) fn with_remote(f: impl FnOnce(&mut Link) -> bool) -> bool {
    LINK.lock().unwrap().as_mut().filter(|link| link.remote().is_some()).is_some_and(f)
}

/// While a remote, the active device's Vocals slider: None inside when it has
/// none.
pub(crate) fn remote_vocals() -> Option<Option<Vocals>> {
    Some(LINK.lock().unwrap().as_ref()?.remote()?.vocals())
}

/// This phone started, joined or left a Party: the account's other devices follow.
pub(crate) fn set_party(ticket: Option<&tonearm_core::party::Ticket>) {
    if let Some(link) = LINK.lock().unwrap().as_mut() {
        link.set_party(ticket);
    }
}

/// Has the account's device that plays the hosted Party change a setting.
/// False when that is this phone.
pub(crate) fn set_party_setting(setting: &tonearm_core::connect_link::PartySetting) -> bool {
    LINK.lock().unwrap().as_mut().is_some_and(|link| link.set_party_setting(setting))
}

/// Gives the host's vote to the account's device that plays the hosted Party.
/// False when that is this phone.
pub(crate) fn party_vote(vote: &tonearm_core::party_votes::Vote) -> bool {
    LINK.lock().unwrap().as_mut().is_some_and(|link| link.party_vote(vote))
}

/// Has the account's device that plays the hosted Party take out the songs
/// `who` queued. False when that is this phone.
pub(crate) fn party_take_out(who: &tonearm_core::party::Adder) -> bool {
    LINK.lock().unwrap().as_mut().is_some_and(|link| link.party_take_out(who))
}

/// Keeps a guest's add, in case the account's device that plays the Party is
/// offline and misses it.
pub(crate) fn keep_party_add(from: &str, from_name: &str, args: &Value) {
    if let Some(link) = LINK.lock().unwrap().as_mut() {
        link.keep_party_add(from, from_name, args);
    }
}

/// Whether this phone does the host's part of a Party: always, unless
/// another of the account's devices plays it.
pub(crate) fn holds_party() -> bool {
    LINK.lock().unwrap().as_ref().is_none_or(Link::holds_party)
}

/// Connected to the account's hub now, so Friends' updates come live.
pub(crate) fn live() -> bool {
    LINK.lock().unwrap().as_ref().is_some_and(Link::is_live)
}

/// Disconnects, on signing out or turning it off. A remote's own queue is
/// back in the player, paused.
pub(crate) fn end() {
    if let Some(stop) = STOP.lock().unwrap().take() {
        stop.store(true, Ordering::SeqCst);
    }
    let was_remote = LINK.lock().unwrap().take().is_some_and(|l| l.remote().is_some());
    ROWS.lock().unwrap().clear();
    if was_remote {
        if let Some(tonearm) = ME.get().and_then(Weak::upgrade) {
            tonearm.changed();
        }
    }
    bump();
}

#[uniffi::export]
impl Tonearm {
    /// Tonearm Connect for the Devices sheet and Settings.
    pub fn connect_view(&self) -> ConnectView {
        let link = LINK.lock().unwrap();
        let remote = link.as_ref().and_then(|l| l.remote());
        ConnectView {
            on: settings::connect_on(),
            signed_in: account::current().is_some(),
            live: link.as_ref().is_some_and(Link::is_live),
            remote: remote.map(|r| r.name.clone()).unwrap_or_default(),
            remote_kind: remote.map(|r| r.kind.clone()).unwrap_or_default(),
            devices: ROWS
                .lock()
                .unwrap()
                .iter()
                .map(|row| ConnectLine {
                    name: row.name.clone(),
                    line: row.line.clone(),
                    kind: row.kind.clone(),
                    here: row.id.is_none(),
                })
                .collect(),
            library: tonearm_core::library_share::offered(),
        }
    }

    /// The active device's volume, 0 to 1, while this phone is its remote
    /// and it lets others set it (a computer does, a phone doesn't). The
    /// media session then hands the volume keys, the volume slider and a
    /// watch's controls to it, as while casting.
    pub fn connect_remote_volume(&self) -> Option<f32> {
        LINK.lock().unwrap().as_ref().and_then(|l| l.remote()).and_then(|r| r.volume())
    }

    /// Sets the active device's volume, while its remote.
    pub fn connect_volume(&self, level: f32) {
        self.connect_remote("volume", json!({ "level": level.clamp(0.0, 1.0) }));
    }

    /// How long after the engine's place this phone's sound is heard (its
    /// speaker's or Bluetooth's delay, or a car's), the same delay its own
    /// lyrics take off. Sent with its state, so a computer that is its
    /// remote shows the lyrics in step with what is heard.
    pub fn connect_heard_latency(&self, ms: u32) {
        HEARD_MS.store(ms as u64, Ordering::Relaxed);
    }

    /// Bumped whenever `connect_view` would say something new.
    pub fn connect_version(&self) -> u64 {
        VERSION.load(Ordering::SeqCst)
    }

    /// Moves playback to the device at `index` in `connect_view().devices`.
    /// What to tell the user.
    pub fn connect_pick(&self, index: u32) -> String {
        let Some(row) = ROWS.lock().unwrap().get(index as usize).cloned() else { return String::new() };
        LINK.lock().unwrap().as_ref().map(|l| l.move_to(&row)).unwrap_or_default()
    }

    /// Asks a computer of the account to make a song's Enhanced vocals next.
    /// What to tell the user.
    pub fn enhance_vocals(&self, item: crate::pages::Item) -> String {
        let link = LINK.lock().unwrap();
        link.as_ref().map_or_else(|| "Turn on Tonearm Connect to have your computer do it".into(), |l| l.enhance(&crate::pages::core_item(&item)))
    }

    /// The switch in Settings: off, this phone plays on its own.
    pub fn set_connect_on(&self, on: bool) {
        settings::set_connect_on(on);
        if on {
            begin();
        } else {
            end();
        }
    }
}

impl Tonearm {
    /// What this phone plays, for the other devices, and whether it plays.
    fn connect_state(&self) -> (Value, bool) {
        let playback = self.playback();
        let playing = matches!(playback.state, PlayState::Playing);
        let (items, before, shuffle, repeat) = {
            let queue = self.queue.lock().unwrap();
            let items: Vec<_> = queue.items().iter().skip(queue.index()).take(31).map(resume::to_saved).collect();
            // Where Back goes, so a remote can show it.
            let before = match queue.previous(0) {
                tonearm_core::queue::Step::Play(at) if at != queue.index() => queue.items().get(at).map(resume::to_saved),
                _ => None,
            };
            (items, before, queue.shuffle(), queue.repeat)
        };
        let position = playback.position_ms + if playing { self.audio.status.position_age_ms() } else { 0 };
        let next = items.get(1..).unwrap_or_default();
        let heard = HEARD_MS.load(Ordering::Relaxed);
        let status = if items.is_empty() { String::new() } else { self.status_line(tonearm_core::play_status::Viewer::Connect) };
        let mut state = connect_link::state(
            items.first(),
            before.as_ref(),
            next,
            playing,
            position,
            playback.duration_ms,
            None,
            shuffle,
            repeat,
            heard,
        );
        if !state.is_null() && !status.is_empty() {
            state["status"] = status.into();
        }
        if let Some(from) = self.own_playing_from().filter(|_| !state.is_null()) {
            state["from"] = crate::playing_from::line(from).to_json();
        }
        // A Cast device plays the song as it is.
        if !state.is_null() && crate::cast::is_casting() {
            state["vocals"] = Value::Null;
        }
        // The user's Last.fm play count, for a remote's Now playing.
        let plays = self.lastfm_plays();
        if !state.is_null() && plays >= 0 {
            state["lastfm_plays"] = plays.into();
        }
        // Where the mix into the next song starts, for a remote's shine.
        if let [from, to] = self.mix_span_ms()[..] {
            if !state.is_null() {
                state["mix_ms"] = from.into();
                state["mix_end_ms"] = to.into();
            }
        }
        // A mix into this song under way, as the phone's mix animation shows
        // it, so a remote plays the animation too.
        let mix = self.mix_under_way(true);
        if !state.is_null() && mix.length_ms > 0 {
            state["mix_in_ms"] = mix.length_ms.into();
            state["mix_in_elapsed_ms"] = mix.elapsed_ms.into();
        }
        (state, playing)
    }

    /// One beat of the link's thread: what came from the hub, then who is active.
    fn connect_beat(self: &Arc<Self>) {
        let todo = match LINK.lock().unwrap().as_mut() {
            Some(link) => link.events(),
            None => return,
        };
        for todo in todo {
            self.connect_todo(todo);
        }
        // Read before taking the link: as a remote, `playback` asks it.
        let (mine, playing) = self.connect_state();
        // A guest's player shows the host. A host's account plays the Party
        // on whichever device plays, and the rest are its remotes.
        let free = self.party().is_none_or(|p| p.host);
        let (role, rows) = {
            let mut link = LINK.lock().unwrap();
            let Some(link) = link.as_mut() else { return };
            (link.step(mine, playing, free), link.rows())
        };
        match role {
            Role::Own | Role::Remote { changed: false } => {}
            // Another device started later: this phone stops and is its remote.
            Role::BecameRemote => {
                self.stand_down();
                // The speaker cast to is let go too, or it would keep the volume keys.
                self.end_cast(None, false, true);
                self.changed();
                bump();
            }
            Role::Remote { changed: true } | Role::LeftRemote => {
                self.changed();
                bump();
            }
        }
        let mut shown = ROWS.lock().unwrap();
        if *shown != rows {
            *shown = rows;
            bump();
        }
    }

    fn connect_todo(self: &Arc<Self>, todo: Todo) {
        match todo {
            Todo::Command(command) => self.carry_out_command(command),
            Todo::GetReady(video_id) => {
                let resolver = self.resolver.clone();
                std::thread::spawn(move || {
                    if !offline::has_local(&video_id) {
                        resolver.prefetch(&video_id);
                    }
                });
            }
            Todo::GiveUp { to_name } => {
                let state = self.audio.status.state.load(Ordering::SeqCst);
                let playing = matches!(self.playback().state, PlayState::Playing | PlayState::Loading);
                let line = self.own_playing_from().map(crate::playing_from::line).unwrap_or_default();
                self.stand_down();
                let session = self.session_now(state).unwrap_or_default();
                if let Some(link) = LINK.lock().unwrap().as_mut() {
                    link.give_up(&session, &line, playing, (session.position * 1000.0) as u64);
                }
                if !to_name.is_empty() {
                    note(format!("Moving to {to_name}…"));
                }
            }
            Todo::TakeOver(hand) => self.connect_take_over(hand),
            Todo::TakeOverCancelled => note("The move to this phone was called off"),
            Todo::Released => self.stand_down(),
            Todo::CarryOn { play } => {
                if play {
                    self.clone().resume();
                }
                note("The move fell through, so it plays on here");
            }
            Todo::Refused(message) => note(tonearm_core::plain::plain(&message)),
            Todo::SignedOut => {
                end();
                self.party_signed_out();
                crate::friends::clear();
            }
            Todo::Friends(update) => crate::friends::update(update),
            Todo::Party(ticket) => self.clone().party_from_account(ticket),
            Todo::Stealth(on) => self.stealth_follow(on),
            Todo::SyncSettings => crate::account::want_sync(),
            // Home looks for it itself (App.kt).
            Todo::DjMaking => {}
            Todo::Enhanced(told) => note(told),
            // The phone never says it makes them.
            Todo::Enhance(_) => {}
            // The hub sends the phone basic controls as commands, never calls.
            Todo::AssistantCall { .. } => {}
        }
    }

    /// A move to this phone: the queue and the place handed over, played
    /// here if it played there.
    fn connect_take_over(self: &Arc<Self>, hand: HandOff) {
        let server_now = LINK.lock().unwrap().as_ref().map(Link::server_now);
        let start_ms = hand.start_ms(server_now);
        let first = hand.session.queue.get(hand.session.index).map_or("", |i| i.title.as_str());
        tonearm_core::queue_log::note(&format!("moved here from {}", hand.from_name), hand.session.queue.len(), first);
        self.audio.stop();
        let mut session = hand.session;
        session.position = start_ms as f32 / 1000.0;
        self.put_back.lock().unwrap().forget();
        self.apply_session(session);
        self.keep_playing_from(crate::playing_from::shown(hand.line));
        if let Some(link) = LINK.lock().unwrap().as_mut() {
            link.took_over(hand.playing);
        }
        self.changed();
        bump();
        if hand.playing {
            self.play_waiting();
        }
        if !hand.from_name.is_empty() {
            note(format!("Moved here from {}", hand.from_name));
        }
    }

    /// Queues a song another device sent, after the one playing or at the end.
    fn add_item(&self, item: Item, next: bool) {
        let Some(song) = song(&item) else { return };
        let added = if next && !crate::party::by_votes() {
            let id = song.video_id.clone();
            let added = self.queue.lock().unwrap().play_next(song, |s| s.video_id == id);
            if matches!(added, Added::Started | Added::Added) {
                self.party_host_added(&id);
            }
            added
        } else {
            let id = song.video_id.clone();
            let added = self.queue_by_hand(song, None, false);
            if added == Added::AlreadyQueued {
                self.party_vote_again(&id, None);
            }
            added
        };
        let _ = self.after_adding(added, String::new(), String::new());
    }

    /// A command from another device (or a Party guest), carried out with
    /// the functions this phone's own buttons call.
    pub(crate) fn carry_out_command(&self, command: Command) {
        let playing = matches!(self.playback().state, PlayState::Playing);
        match command {
            Command::Play if !playing => {
                if let Some(me) = ME.get().and_then(Weak::upgrade) {
                    me.resume();
                }
            }
            Command::Pause if playing => self.pause_here(),
            Command::Play | Command::Pause => {}
            Command::Next => {
                crate::playing::log("song change: Next from another device");
                let _ = self.next();
            }
            Command::Previous => {
                let _ = self.previous();
            }
            Command::Back => {
                let _ = self.back();
            }
            Command::Seek(ms) => self.seek(ms as f32 / 1000.0),
            // The phone keeps its own media volume.
            Command::Volume(_) => {}
            Command::Shuffle(on) => self.set_shuffle(on),
            Command::Repeat(mode) => self.repeat_here(mode),
            // Off this thread: finding the other version may ask the network.
            Command::SwitchVersion => {
                std::thread::spawn(|| {
                    let Some(me) = ME.get().and_then(Weak::upgrade) else { return };
                    if me.has_other_version() {
                        let _ = me.switch_version();
                    }
                });
            }
            // An AI assistant sends a song by its id alone: look it up first,
            // in order, off this thread.
            // The editor that sent a preview closed.
            Command::EndPreview => self.end_mix_preview(),
            Command::Party(setting) => self.party_setting(setting),
            Command::PartyVote(vote) => self.party_own_vote(&vote),
            Command::PartyTakeOut(who) => self.party_take_out_all(&who),
            Command::PartyAdd { from, from_name, args } => self.party_missed_add(&from, &from_name, &args),
            Command::Add { item, next } if item.title.is_empty() && item.video_id.is_some() => look_up_and_add(item, next),
            Command::Add { item, next } => self.add_item(item, next),
            // Remove from queue on a remote: still that song at that place.
            Command::Remove { item, index } => {
                let removed = {
                    let mut queue = self.queue.lock().unwrap();
                    let at = queue.index() + 1 + index;
                    let same = queue.items().get(at).is_some_and(|s| item.video_id.as_deref() == Some(s.video_id.as_str()));
                    same && queue.remove(at, |a, b| a.video_id == b.video_id)
                };
                if removed {
                    self.changed();
                }
            }
            // A drag on a remote: still that song at that place.
            Command::Move { item, from, to } => {
                let moved = {
                    let mut queue = self.queue.lock().unwrap();
                    let (at, to) = (queue.index() + 1 + from, queue.index() + 1 + to);
                    let same = queue.items().get(at).is_some_and(|s| item.video_id.as_deref() == Some(s.video_id.as_str()));
                    let fits = to < queue.items().len();
                    if same && fits {
                        queue.move_item(at, to);
                    }
                    same && fits
                };
                if moved {
                    self.changed();
                }
            }
            Command::PlayList { items, index, start_ms, mix, transition, preview, from } => {
                tonearm_core::queue_log::note("Tonearm Connect command", items.len(), items.get(index).map_or("", |i| i.title.as_str()));
                let picked = items.get(index).and_then(|i| i.video_id.clone());
                let songs: Vec<Song> = items.iter().filter_map(song).collect();
                // By place, as a list can have the song twice.
                let at = items.iter().take(index).filter_map(song).count();
                // A transition's play button: that far in, the list in order.
                if let (Some(ms), Some(id)) = (start_ms, picked) {
                    *self.resume_at.lock().unwrap() = Some((id, ms));
                }
                let pair = (songs.get(at).cloned(), songs.get(at + 1).cloned());
                self.preview_start.store(preview, Ordering::SeqCst);
                self.playing_from_next(crate::playing_from::shown(from));
                let _ = self.start_list(songs, at as u32, None, start_ms.is_some(), mix || transition.is_some());
                // A remote's mix editor previews: its choices, saved or not,
                // for this pair while either plays. The player lets it go
                // once another song comes on.
                if let (Some(settings), (Some(from), Some(to))) = (transition, pair) {
                    *self.preview_mix.lock().unwrap() = Some(crate::PreviewMix {
                        from: from.video_id,
                        to: to.video_id,
                        settings,
                        out_start: 0.0,
                        in_from: 0.0,
                        speed: 1.0,
                        left: 0.0,
                        right: 0.0,
                    });
                    self.plans.lock().unwrap().forget();
                }
            }
            // A song picked on another device: `index` is its place among
            // the next songs, when it came from there. From anywhere else
            // (or when the queue moved meanwhile) it plays next, then now.
            Command::PlayItem { item, index } => {
                let Some(song) = song(&item) else { return };
                let at = {
                    let queue = self.queue.lock().unwrap();
                    index
                        .map(|i| queue.index() + 1 + i)
                        .filter(|&at| queue.items().get(at).is_some_and(|s| s.video_id == song.video_id))
                };
                match at {
                    Some(at) => {
                        let _ = self.skip_to(at as u32);
                    }
                    None => {
                        let id = song.video_id.clone();
                        // Not in the match, which would hold the queue as
                        // the song starts.
                        let added = self.queue.lock().unwrap().play_next(song, |s| s.video_id == id);
                        match added {
                            // It is playing already.
                            Added::Playing => return,
                            // The queue was empty: it starts by being added.
                            added @ Added::Started => {
                                let _ = self.after_adding(added, String::new(), String::new());
                                return;
                            }
                            _ => {}
                        }
                        self.changed();
                        crate::playing::log("song change: a song picked on another device");
                        let _ = self.next();
                    }
                }
            }
        }
    }

    /// The active device's song, place and queue, while this phone is its remote.
    pub(crate) fn connect_remote_view(&self) -> Option<Remote> {
        let link = LINK.lock().unwrap();
        let remote = link.as_ref()?.remote()?;
        Some(Remote {
            songs: remote.songs.iter().filter_map(song).collect(),
            clock: remote.clock.clone()?,
            line: remote.line(),
            muted: false,
            shuffle: remote.shuffle(),
            repeat: remote.repeat(),
            connect: true,
            reach: tonearm_core::party::Reach::ALL,
        })
    }

    /// Where the queue of the device this phone controls came from. None
    /// when it controls none.
    pub(crate) fn connect_remote_from(&self) -> Option<tonearm_core::playing_from::PlayingFrom> {
        Some(LINK.lock().unwrap().as_ref()?.remote()?.from())
    }

    /// Remove from queue while a remote: `index` is the song's place in the
    /// remote's view (0 is the one playing).
    /// Gives the song taken out.
    pub(crate) fn connect_remote_remove(&self, index: usize) -> Option<Item> {
        let mut link = LINK.lock().unwrap();
        let link = link.as_mut()?;
        let item = link.remote()?.songs.get(index).filter(|_| index > 0).cloned();
        link.remote_remove(index);
        item
    }

    pub(crate) fn connect_remote_put_back(&self, item: Item, index: usize) {
        if let Some(link) = LINK.lock().unwrap().as_mut() {
            link.remote_put_back(item, index);
        }
    }

    /// A drag in the queue while a remote: places in the remote's view.
    pub(crate) fn connect_remote_move(&self, from: usize, to: usize) {
        if let Some(link) = LINK.lock().unwrap().as_mut() {
            link.remote_move(from, to);
        }
    }

    /// The active device's line for under the seek bar (Buffering, its
    /// quality), from its state.
    pub(crate) fn connect_remote_status(&self) -> String {
        let link = LINK.lock().unwrap();
        let Some(remote) = link.as_ref().and_then(Link::remote) else { return String::new() };
        if remote.mixing() {
            return "Mixing".into();
        }
        remote.state["status"].as_str().unwrap_or_default().chars().take(60).collect()
    }

    /// The active device's part of the line for the Status line page.
    pub(crate) fn connect_remote_details(&self) -> String {
        let link = LINK.lock().unwrap();
        link.as_ref().and_then(Link::remote).map(tonearm_core::connect_link::Remote::stream_details).unwrap_or_default()
    }

    /// Whether the active device shows a video for its song, as the song's
    /// own entry may not say (a song played as its video in full screen).
    pub(crate) fn connect_remote_video(&self) -> bool {
        let link = LINK.lock().unwrap();
        link.as_ref().and_then(Link::remote).is_some_and(|remote| remote.state["video"].as_bool().unwrap_or(false))
    }

    /// The user's Last.fm play count for the active device's song, from its
    /// state; -1 when it doesn't say.
    pub(crate) fn connect_remote_plays(&self) -> i64 {
        let link = LINK.lock().unwrap();
        let Some(remote) = link.as_ref().and_then(Link::remote) else { return -1 };
        remote.state["lastfm_plays"].as_i64().unwrap_or(-1)
    }

    /// Where the active device will mix into the next song, start and end
    /// in milliseconds, from its state; empty for none or a device too old
    /// to say. One that sends only the start gets a mark of the least width.
    pub(crate) fn connect_remote_mix_ms(&self) -> Vec<i64> {
        let link = LINK.lock().unwrap();
        let Some(remote) = link.as_ref().and_then(Link::remote) else { return Vec::new() };
        let Some(from) = remote.state["mix_ms"].as_i64() else { return Vec::new() };
        vec![from, remote.state["mix_end_ms"].as_i64().unwrap_or(from)]
    }

    /// While a remote, the mix into the active device's song as it shows
    /// it, run on by the time since it said (its place in the song moves on
    /// by as much); a zero length for none. None when not a remote.
    pub(crate) fn connect_remote_mix_in(&self) -> Option<crate::MixState> {
        let link = LINK.lock().unwrap();
        let remote = link.as_ref()?.remote()?;
        let length_ms = remote.state["mix_in_ms"].as_u64().unwrap_or(0);
        let said = remote.state["mix_in_elapsed_ms"].as_u64().unwrap_or(0);
        let since = match (&remote.clock, remote.state["position_ms"].as_u64()) {
            (Some(clock), Some(at)) => clock.position_ms().saturating_sub(at),
            _ => 0,
        };
        let elapsed_ms = said + since;
        Some(if length_ms > 0 && elapsed_ms < length_ms {
            crate::MixState { length_ms, elapsed_ms }
        } else {
            crate::MixState { length_ms: 0, elapsed_ms: 0 }
        })
    }

    /// The song before the active device's, where Back goes there.
    pub(crate) fn connect_remote_before(&self) -> Option<Song> {
        let link = LINK.lock().unwrap();
        link.as_ref()?.remote()?.before.as_ref().and_then(song)
    }

    /// While a remote, sends `command` to the active device instead.
    pub(crate) fn connect_remote(&self, command: &str, args: Value) -> bool {
        with_remote(|link| link.remote_command(command, args))
    }

    pub(crate) fn connect_remote_shuffle(&self, on: bool) -> bool {
        self.connect_remote("shuffle", json!({ "on": on }))
    }

    pub(crate) fn connect_remote_repeat(&self, mode: tonearm_core::session::Repeat) -> bool {
        self.connect_remote("repeat", json!({ "mode": mode.number() }))
    }

    /// The shuffle button while a remote: the active device's turned over.
    pub(crate) fn connect_remote_cycle_shuffle(&self) -> bool {
        with_remote(Link::remote_shuffle)
    }

    /// A song tapped in the queue while a remote, by its place (0 is the one playing).
    pub(crate) fn connect_remote_skip(&self, index: usize) -> bool {
        let item = LINK.lock().unwrap().as_ref().and_then(|l| l.remote()?.songs.get(index).cloned());
        with_remote(|link| item.as_ref().is_none_or(|item| link.remote_play(item, Some(index))))
    }

    /// A song picked from a list while a remote: the list goes with it,
    /// with how far into the song to start and whether it mixes.
    pub(crate) fn connect_play_list(
        &self,
        songs: &[Song],
        index: usize,
        start_ms: Option<u64>,
        mix: bool,
        transition: Option<&tonearm_core::transition::Settings>,
        preview: bool,
    ) -> bool {
        let items: Vec<_> = songs.iter().map(resume::to_saved).collect();
        let from = if preview { Default::default() } else { self.said_next() };
        let sent = with_remote(|link| link.remote_play_list(&items, index, start_ms, mix, transition, preview, &from));
        if sent && preview {
            self.preview_on_remote.store(true, Ordering::SeqCst);
        }
        sent
    }

    /// The editor closed while its preview plays on the device this one
    /// controls: that device puts its queue back.
    pub(crate) fn connect_end_preview(&self) {
        if self.preview_on_remote.swap(false, Ordering::SeqCst) {
            with_remote(|link| link.remote_end_preview());
        }
    }

    /// Play next or Add to queue while a remote: what to tell the user.
    pub(crate) fn connect_add(&self, song: &Song, next: bool) -> Option<String> {
        let item = resume::to_saved(song);
        LINK.lock().unwrap().as_mut()?.remote_add(&item, next)
    }
}
