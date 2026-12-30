//! Tonearm Connect on the desktop (docs/tonearm-connect.md). Who is active,
//! remote mode's bookkeeping, the Devices panel's lines and moves are the
//! core's `connect_link::Link`, shared with the phone; this is the desktop's
//! side of it: the player, the Devices panel and the switch.
//!
//! As a remote, the player shows the active device's songs in place of this
//! computer's own, as a Party guest's shows the host's: the own queue is put
//! aside (stopped, with its place) and comes back when no other device
//! plays. Every button sends a command.

use crate::party::Own;
use crate::{on_ui, App, ConnectDevice};
use serde_json::Value;
use slint::{ModelRc, TimerMode, VecModel};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tonearm_core::audio;
use tonearm_core::connect::HandOff;
use tonearm_core::connect_link::{self, Asked, Command, Link, Role, Row, Todo};
use tonearm_core::innertube::model::Item;
use tonearm_core::play_status::{self, Now, Viewer};
use tonearm_core::playing_from::PlayingFrom;
use tonearm_core::{account, settings};

/// The link while signed in and on, with what the desktop keeps beside it.
pub(crate) struct Linked {
    pub(crate) link: Link,
    /// This computer's own queue and volume, while a remote.
    own: Option<(Own, f32)>,
    /// The list last sent from here to the device this one controls.
    asked: Option<Asked>,
    /// The Devices panel's lines as shown.
    rows: Vec<Row>,
}

/// What a list sent from a remote plays "from" when it is to mix: not a
/// page, but mix mode counts it as a playlist with mix on. Mix mode isn't
/// synced, so the remote says so with the list.
pub(crate) const CONNECT_MIX_KEY: &str = "connect:mix";

/// A device's icon in CastLine: 3 a computer, 4 a phone or tablet.
fn kind_of(kind: &str) -> i32 {
    if kind == "computer" {
        3
    } else {
        4
    }
}

impl App {
    /// Connects to the account's other devices when signed in to a Tonearm
    /// account and Tonearm Connect is on here.
    pub(crate) fn connect_begin(self: &Rc<Self>) {
        if self.connect.borrow().is_some() || !settings::connect_on() || account::current().is_none() {
            return;
        }
        let Some(mut link) = Link::start(crate::update::VERSION, tonearm_core::connect::ASSISTANT_FULL) else { return };
        // A Party joined before connecting becomes the account's.
        if let Some(here) = self.party.borrow().as_ref() {
            link.set_party(Some(here.ticket()));
        }
        link.on_event(|| on_ui(|app| app.connect_tick()));
        *self.connect.borrow_mut() = Some(Linked { link, own: None, asked: None, rows: Vec::new() });
        self.ui.set_connect_live(false);
        self.connect_enhances();
        let weak = Rc::downgrade(self);
        self.connect_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if let Some(app) = weak.upgrade() {
                crate::ui_timing::event_over();
                crate::ui_timing::time("connect", || app.connect_tick());
            }
        });
    }

    /// Tells the account's other devices about this computer's lossless
    /// library on the home network. False when not connected.
    pub(crate) fn connect_send_library(&self, library: serde_json::Value) -> bool {
        match self.connect.borrow().as_ref() {
            Some(linked) => {
                linked.link.send_library(library);
                true
            }
            None => false,
        }
    }

    /// Disconnects, on signing out or turning Tonearm Connect off. A remote
    /// gets its own queue back.
    pub(crate) fn connect_end(self: &Rc<Self>) {
        self.connect_timer.stop();
        let own = self.connect.borrow_mut().take().and_then(|l| l.own);
        if let Some(own) = own {
            self.connect_own_back(own);
        }
        self.ui.set_connect_live(false);
        self.ui.set_connect_devices(ModelRc::default());
    }

    /// Settings' switch.
    pub(crate) fn connect_set_on(self: &Rc<Self>, on: bool) {
        settings::set_connect_on(on);
        self.ui.set_connect_choice(i32::from(!on));
        if on {
            self.connect_begin();
        } else {
            self.connect_end();
        }
    }

    /// What this computer plays, for the other devices.
    fn connect_state(&self) -> (Value, bool) {
        // Where the mix into the next song starts, for a remote's seek bar
        // shine. Worked out before the player is held: planning reads it.
        let mix = {
            let duration = self.player.borrow().duration;
            let position = self.audio.status.position_now_ms() as f32 / 1000.0;
            self.mixing().is_mix().then(|| self.mix_span(duration, position)).flatten()
        };
        let player = self.player.borrow();
        let status = &self.audio.status;
        let ours = status.generation.load(Ordering::SeqCst) == player.generation;
        let playing = ours && status.state.load(Ordering::SeqCst) == audio::PLAYING;
        let song = player.queue.current();
        let position = match (&player.resume_at, song) {
            (Some((at, seconds)), Some(song)) if song.video_id.as_ref() == Some(at) => (*seconds * 1000.0) as u64,
            // Just after a seek, the place picked, as the player bar shows
            // it (a paused engine only moves once it plays).
            _ if ours => self.seek_hold.apply(status.position_now_ms(), playing),
            _ => 0,
        };
        let next = player.queue.items().get(player.queue.index() + 1..).unwrap_or_default();
        // Where Back goes, so a remote can show it.
        let before = match player.queue.previous(0) {
            tonearm_core::queue::Step::Play(at) if at != player.queue.index() => player.queue.items().get(at),
            _ => None,
        };
        let state = connect_link::state(
            song,
            before,
            next,
            playing,
            position,
            (player.duration * 1000.0) as u64,
            // The volume heard: while casting, the device's.
            Some(self.ui.get_volume()),
            player.queue.shuffle(),
            player.queue.repeat,
            // As its own lyrics and video are held back. A cast's delay
            // wavers, and each new one would send the state again.
            if self.is_casting() { 0 } else { status.lag_ms.load(Ordering::SeqCst) },
        );
        let mut state = state;
        if !state.is_null() {
            let status = self.connect_status(song.and_then(|s| s.video_id.as_deref()), Viewer::Connect);
            if !status.is_empty() {
                state["status"] = status.into();
            }
            // A video on screen in the cover's place, for a remote to show
            // too: the song's entry alone doesn't say (a song picked by hand
            // plays as its video in full screen).
            state["video"] = self.ui.get_track_video().into();
            // The user's Last.fm play count, for a remote's Now playing.
            if let Some(plays) = song.and_then(|s| tonearm_core::services::lastfm_plays(&s.title)) {
                state["lastfm_plays"] = plays.into();
            }
            if self.queue_is_own() {
                state["from"] = self.said_from().to_json();
            }
            if let Some((from, to)) = mix {
                state["mix_ms"] = ((from * 1000.0) as u64).into();
                state["mix_end_ms"] = ((to * 1000.0) as u64).into();
            }
            // A mix into this song under way, as this computer's mix
            // animation shows it: how long it runs and how far in it is, so
            // a remote plays the animation too as the song changes over.
            if let Some(o) = self.outgoing.borrow().as_ref().filter(|o| o.mix && std::time::Instant::now() < o.until) {
                state["mix_in_ms"] = (o.until.duration_since(o.started).as_millis() as u64).into();
                state["mix_in_elapsed_ms"] = (o.started.elapsed().as_millis() as u64).into();
            }
        }
        (state, playing)
    }

    /// The line under the seek bar for the song playing here, for `viewer`'s
    /// screen.
    pub(crate) fn connect_status(&self, video_id: Option<&str>, viewer: Viewer) -> String {
        let Some(id) = video_id else { return String::new() };
        // A mix or Automix crossfade the engine is playing, or has been
        // handed and starts on the old song's next downbeat. Paused, it
        // stays Mixing.
        let status = &self.audio.status;
        let (length, elapsed) = (status.mix_length_ms.load(Ordering::SeqCst), status.mix_elapsed_ms.load(Ordering::SeqCst));
        let counts = |mix: bool| mix || self.mixing().is_mix();
        let handed = self.outgoing.borrow().as_ref().is_some_and(|o| counts(o.mix) && o.started.elapsed() < std::time::Duration::from_millis(2500));
        let shown = self.outgoing.borrow().as_ref().is_some_and(|o| counts(o.mix));
        let under_way = shown && ((length > 0 && elapsed < length) || (length == 0 && handed) || status.mix_settling());
        let player = self.player.borrow();
        let next = player.queue.follows().and_then(|i| player.queue.items().get(i)?.video_id.as_deref());
        let song = |id: &&str| !player.queue.items().iter().any(|i| i.video_id.as_deref() == Some(*id) && tonearm_core::innertube::is_video(i));
        let waits = next.filter(|_| self.mixing().is_mix()).map(|next| (Some(id).filter(song), Some(next).filter(song)));
        // Before the song has loaded (just after opening the app, say) the
        // player has no length yet: the queue's for the song then, or the
        // download's quality couldn't be worked out and the mark showed bare.
        let listed = player.queue.current().map_or(0.0, |i| i.duration_secs());
        let seconds = if player.duration > 0.0 { player.duration } else { listed };
        play_status::line(&Now {
            video_id: id,
            loading: self.ui.get_buffering(),
            mixing: under_way,
            waits,
            duration_ms: (seconds * 1000.0) as u64,
            viewer,
        })
    }

    fn connect_tick(self: &Rc<Self>) {
        let todo = match self.connect.borrow_mut().as_mut() {
            Some(linked) => linked.link.events(),
            None => return,
        };
        for todo in todo {
            self.connect_todo(todo);
            if self.connect.borrow().is_none() {
                return;
            }
        }
        let (mine, playing) = self.connect_state();
        // A guest's player shows the host. A host's account plays the Party
        // on whichever device plays, and the rest are its remotes.
        let free = self.party.borrow().as_ref().is_none_or(|h| h.ticket().host);
        let role = match self.connect.borrow_mut().as_mut() {
            Some(linked) => linked.link.step(mine, playing, free),
            None => return,
        };
        match role {
            Role::Own | Role::Remote { changed: false } => {}
            Role::BecameRemote => {
                // Another device started later: this one stops and is its remote.
                let own = self.take_own();
                let volume = self.local_volume();
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.own = Some((own, volume));
                    linked.asked = None;
                }
                self.connect_show_remote();
            }
            Role::Remote { changed: true } => self.connect_show_remote(),
            Role::LeftRemote => {
                let own = self.connect.borrow_mut().as_mut().and_then(|l| l.own.take());
                if let Some(own) = own {
                    self.connect_own_back(own);
                }
            }
        }
        let live = self.connect.borrow().as_ref().is_some_and(|l| l.link.is_live());
        self.ui.set_connect_live(live);
        self.connect_show_devices();
    }

    fn connect_todo(self: &Rc<Self>, todo: Todo) {
        match todo {
            Todo::Command(command) => self.carry_out_command(command),
            Todo::GetReady(video_id) => self.warm_link(video_id),
            Todo::GiveUp { to_name } => {
                let opening = self.ui.get_buffering();
                let playing = opening || self.audio.status.state.load(Ordering::SeqCst) == audio::PLAYING;
                if opening {
                    self.stop_opening();
                }
                let session = self.current_session().unwrap_or_default();
                let line = self.said_from();
                if playing && !opening {
                    self.toggle_play();
                }
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.link.give_up(&session, &line, playing, (session.position * 1000.0) as u64);
                }
                if !to_name.is_empty() {
                    self.toast(format!("Moving to {to_name}…"));
                }
            }
            Todo::TakeOver(hand) => self.connect_take_over(hand),
            Todo::TakeOverCancelled => self.toast("The move to this computer was called off"),
            // Another device plays it now: stop here. The next step makes
            // this computer its remote.
            Todo::Released => {
                self.play_hold.set(false);
                self.audio.pause();
            }
            Todo::CarryOn { play } => {
                if play && self.audio.status.state.load(Ordering::SeqCst) != audio::PLAYING {
                    self.toggle_play();
                }
                self.toast("The move fell through, so it plays on here");
            }
            Todo::Refused(message) => self.toast(message),
            Todo::SignedOut => {
                self.connect_end();
                self.party_signed_out();
                self.show_tonearm_account();
                self.friends_clear();
            }
            Todo::Friends(update) => self.friends_update(update),
            Todo::Party(ticket) => self.party_from_account(ticket),
            Todo::Stealth(on) => self.stealth_follow(on),
            Todo::SyncSettings => self.sync_settings_soon(),
            Todo::DjMaking => self.mixes_begun_elsewhere(),
            Todo::Enhance(song) => self.enhance(song, true),
            Todo::Enhanced(told) => self.toast(told),
            Todo::AssistantCall { id, tool, arguments } => self.assistant_call_from_cloud(id, tool, arguments),
        }
    }

    /// Tells the account's other devices whether this computer makes Enhanced
    /// vocals for them.
    pub(crate) fn connect_enhances(&self) {
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.link.set_enhances(self.enhances_here());
        }
    }

    /// Asks another computer of the account for a song's Enhanced vocals.
    pub(crate) fn connect_enhance(self: &Rc<Self>, song: &Item) {
        let told = self.connect.borrow().as_ref().map(|linked| linked.link.enhance(song));
        self.toast(told.unwrap_or_else(|| "Turn on Tonearm Connect to have another computer do it".into()));
    }

    /// The answer to [`Todo::Enhance`].
    pub(crate) fn connect_enhanced(&self, id: &str, problem: &str) {
        if let Some(linked) = self.connect.borrow().as_ref() {
            linked.link.enhanced(id, problem);
        }
    }

    /// This computer turned stealth mode on or off: the account's other
    /// devices follow.
    pub(crate) fn connect_set_stealth(&self, on: bool) {
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.link.set_stealth(on);
        }
    }

    /// Whether another of the account's devices plays now.
    pub(crate) fn connect_others_playing(&self) -> bool {
        self.connect.borrow().as_ref().is_some_and(|linked| linked.link.others_playing())
    }

    /// This computer started, joined or left a Party: the account's other
    /// devices follow.
    pub(crate) fn connect_set_party(&self, ticket: Option<&tonearm_core::party::Ticket>) {
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.link.set_party(ticket);
        }
    }

    /// Whether this computer does the host's part of a Party: always,
    /// unless another of the account's devices plays it.
    pub(crate) fn connect_holds_party(&self) -> bool {
        self.connect.borrow().as_ref().is_none_or(|l| l.link.holds_party())
    }

    /// A command from another device (or a Party guest), carried out with
    /// the functions this computer's own buttons call.
    pub(crate) fn carry_out_command(self: &Rc<Self>, command: Command) {
        let playing = self.audio.status.state.load(Ordering::SeqCst) == audio::PLAYING;
        if matches!(command, Command::Next | Command::Previous | Command::Back | Command::PlayList { .. } | Command::PlayItem { .. }) {
            self.change_by("another device or a Party guest");
        }
        match command {
            Command::Play if !playing => self.toggle_play(),
            Command::Pause if playing => self.toggle_play(),
            Command::Play | Command::Pause => {}
            Command::Next => self.next(),
            Command::Previous => self.previous(),
            // A swipe back on a remote: the song before, however far in.
            Command::Back => {
                let step = self.player.borrow().queue.previous(0);
                match step {
                    tonearm_core::queue::Step::Restart => self.audio.seek(0.0),
                    step => self.take_step(step),
                }
            }
            Command::Seek(ms) => self.seek_to(ms as f32 / 1000.0),
            Command::Volume(level) => self.set_volume(level),
            Command::Shuffle(on) => {
                // The button goes off, shuffle, smart shuffle, off.
                for _ in 0..2 {
                    let (shuffle, smart) = {
                        let player = self.player.borrow();
                        (player.queue.shuffle(), player.queue.smart())
                    };
                    if shuffle == on && !(on && smart) {
                        break;
                    }
                    self.toggle_shuffle();
                    if on {
                        break;
                    }
                }
            }
            Command::Repeat(mode) => {
                for _ in 0..3 {
                    if self.player.borrow().queue.repeat == mode {
                        break;
                    }
                    self.cycle_repeat();
                }
            }
            Command::SwitchVersion => self.switch_version(),
            Command::Party(setting) => self.party_setting(setting),
            Command::PartyVote(vote) => self.party_own_vote(&vote),
            Command::PartyTakeOut(who) => self.party_take_out_all(&who),
            Command::PartyAdd { from, from_name, args } => self.party_command(&from, &from_name, "add", &args),
            // The device that asked says so: nothing pops up here.
            Command::Add { item, next: true } if !self.party_by_votes() => {
                self.put_next(item);
            }
            Command::Add { item, .. } => {
                self.put_in_queue(item);
            }
            // Remove from queue on a remote: still that song at that place.
            Command::Remove { item, index } => {
                let removed = {
                    let mut player = self.player.borrow_mut();
                    let at = player.queue.index() + 1 + index;
                    let same = player.queue.items().get(at).is_some_and(|i| i.video_id.is_some() && i.video_id == item.video_id);
                    same && player.queue.remove(at, |a, b| a.video_id.is_some() && a.video_id == b.video_id)
                };
                if removed {
                    self.rebuild_queue_model();
                    self.prefetch_next();
                }
            }
            // A drag on a remote: still that song at that place.
            Command::Move { item, from, to } => {
                let moved = {
                    let mut player = self.player.borrow_mut();
                    let (at, to) = (player.queue.index() + 1 + from, player.queue.index() + 1 + to);
                    let same = player.queue.items().get(at).is_some_and(|i| i.video_id.is_some() && i.video_id == item.video_id);
                    let fits = to < player.queue.items().len();
                    if same && fits {
                        player.queue.move_item(at, to);
                    }
                    same && fits
                };
                if moved {
                    self.rebuild_queue_model();
                    self.prefetch_next();
                }
            }
            // A place to start from keeps the list in order, as a
            // transition's play button does here.
            Command::PlayList { items, index, start_ms, mix, transition, preview, from } => {
                tonearm_core::queue_log::note("Tonearm Connect command", items.len(), items.get(index).map_or("", |i| i.title.as_str()));
                // The phone leaves out a playlist page's "VL", which the cards
                // here have.
                let key = crate::page_of_key(&from.key).unwrap_or_default();
                let from = from.with_key(&key);
                // It mixes here as it did there, whether or not this
                // computer knows its playlist for a mixed one.
                let mixes = self.mixed_playlists.borrow().contains(&from.key);
                let from = if (mix || transition.is_some()) && !mixes { from.with_key(CONNECT_MIX_KEY) } else { from };
                // A remote's mix editor previews: its choices, saved or not,
                // for this pair, until a song outside it comes on.
                let pair = items.get(index).and_then(|i| i.video_id.clone()).zip(items.get(index + 1).and_then(|i| i.video_id.clone()));
                *self.previewing.borrow_mut() = transition.zip(pair).map(|(s, (a, b))| (a, b, s));
                self.forget_plan();
                self.preview_start.set(preview);
                self.start_queue(items, index, from, start_ms.is_none(), start_ms.map(|ms| ms as f32 / 1000.0));
            }
            // The editor that sent a preview closed.
            Command::EndPreview => self.end_preview(),
            // A song picked on another device: `index` is its place among
            // the next songs, when it came from there. From anywhere else
            // (or when the queue moved meanwhile) it plays next, then now.
            Command::PlayItem { item, index } => {
                let (at, playing_now) = {
                    let player = self.player.borrow();
                    let same = |i: &Item| i.video_id.is_some() && i.video_id == item.video_id;
                    let at = index.map(|i| player.queue.index() + 1 + i).filter(|&at| player.queue.items().get(at).is_some_and(same));
                    (at, player.queue.current().is_some_and(same))
                };
                match at {
                    Some(at) => {
                        let at = self.party_bring(at);
                        self.play_index(at);
                    }
                    None if playing_now => {}
                    None if self.player.borrow().queue.items().is_empty() => self.set_queue(vec![item], 0),
                    None => {
                        self.put_next(item);
                        self.next();
                    }
                }
            }
        }
    }

    /// The Devices panel's Tonearm Connect lines, when they changed.
    fn connect_show_devices(&self) {
        let mut linked = self.connect.borrow_mut();
        let Some(linked) = linked.as_mut() else { return };
        let rows = linked.link.rows();
        if rows == linked.rows {
            return;
        }
        let model: Vec<ConnectDevice> = rows
            .iter()
            .map(|row| ConnectDevice {
                name: if row.id.is_none() { "This computer".into() } else { row.name.clone().into() },
                subtitle: row.line.clone().into(),
                kind: if row.id.is_none() { 3 } else { kind_of(&row.kind) },
            })
            .collect();
        crate::on_ui(|app| app.tonearm_devices_changed());
        linked.rows = rows;
        self.ui.set_connect_devices(ModelRc::new(VecModel::from(model)));
    }

    /// The active device in the player: its songs in place of this
    /// computer's, "Playing on <device>", its shuffle, repeat and volume.
    fn connect_show_remote(self: &Rc<Self>) {
        let Some(remote) = self.connect.borrow().as_ref().and_then(|l| l.link.remote().cloned()) else { return };
        let ui = &self.ui;
        ui.set_shuffle(remote.shuffle());
        ui.set_smart_shuffle(false);
        ui.set_repeat(remote.repeat().number());
        if let Some(volume) = remote.volume() {
            ui.set_volume(volume);
        }
        // A phone's volume is set on the phone, as on Spotify: greyed out here.
        ui.set_connect_volume(remote.volume().is_some());
        ui.set_connect_remote(remote.name.clone().into());
        ui.set_connect_remote_kind(kind_of(&remote.kind));
        ui.set_connect_line(remote.line().into());
        let items = remote.songs;
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            let song = items.first().and_then(|i| i.video_id.as_deref());
            if linked.asked.as_mut().is_some_and(|a| !a.plays(song)) {
                linked.asked = None;
            }
        }
        let (songs, same_list) = {
            let player = self.player.borrow();
            let id = |i: &Item| i.video_id.clone();
            ([player.queue.items(), &items].map(|list| list.first().and_then(id)), player.queue.items().iter().map(id).eq(items.iter().map(id)))
        };
        if same_list {
            self.show_now();
            return;
        }
        {
            let mut player = self.player.borrow_mut();
            // The controlled device's queue in its order.
            player.queue.replace(items, 0);
            player.resume_at = None;
        }
        self.party_count_queued();
        self.rebuild_queue_model();
        self.show_now();
        if songs[0] != songs[1] && !self.player.borrow().queue.items().is_empty() {
            // Come in by a mix on the other device: the mix animation, as it
            // shows it, for what of the mix is left. (Short ones aren't
            // animated there either.)
            let length = remote.state["mix_in_ms"].as_u64().unwrap_or(0);
            let elapsed = remote.state["mix_in_elapsed_ms"].as_u64().unwrap_or(0);
            let left = (length >= 2000 && elapsed + 500 < length).then(|| (length - elapsed) as f32 / 1000.0);
            self.show_remote_song("showing another device's song", songs, left);
        }
    }

    /// Shows the first of another device's songs, `why` for the log: mixed
    /// into from the one on show for `left` more seconds, if it came in by a
    /// mix there. `songs` are the two's ids.
    pub(crate) fn show_remote_song(self: &Rc<Self>, why: &'static str, songs: [Option<String>; 2], left: Option<f32>) {
        let show = || {
            self.change_by(why).show_track(0);
        };
        match left {
            Some(seconds) => self.fade_out_under(songs.map(Option::unwrap_or_default), seconds, true, show),
            None => show(),
        }
    }

    /// This computer's own queue back, paused where it was, with its own
    /// volume, shuffle and repeat.
    fn connect_own_back(self: &Rc<Self>, (own, volume): (Own, f32)) {
        let ui = &self.ui;
        ui.set_connect_remote("".into());
        ui.set_connect_line("".into());
        ui.set_connect_volume(true);
        ui.set_volume(volume);
        self.party_own_back(own);
        self.show_now();
        let player = self.player.borrow();
        ui.set_shuffle(player.queue.shuffle());
        ui.set_smart_shuffle(player.queue.smart());
        ui.set_repeat(player.queue.repeat.number());
    }

    /// Lets go of a song still being opened, so it doesn't start here after
    /// playback has moved away. It waits at the place it was to start.
    pub(crate) fn stop_opening(&self) {
        let seconds = self.seek_hold.apply(0, false) as f32 / 1000.0;
        self.play_hold.set(false);
        self.audio.stop();
        self.show_loading(false);
        let id = {
            let mut player = self.player.borrow_mut();
            player.generation += 1;
            player.queue.current().and_then(|i| i.video_id.clone())
        };
        if let Some(id) = id {
            self.show_resume_point(id, seconds);
        }
    }

    /// A move to this computer: the queue and the place handed over, played
    /// here if it played there.
    fn connect_take_over(self: &Rc<Self>, hand: HandOff) {
        let server_now = self.connect.borrow().as_ref().map(|l| l.link.server_now());
        let start_ms = hand.start_ms(server_now);
        let first = hand.session.queue.get(hand.session.index).map_or("", |i| i.title.as_str());
        tonearm_core::queue_log::note(&format!("moved here from {}", hand.from_name), hand.session.queue.len(), first);
        // A remote's own queue makes way for the one handed over.
        let own = self.connect.borrow_mut().as_mut().and_then(|l| l.own.take());
        let volume = own.as_ref().map_or_else(|| self.local_volume(), |(_, v)| *v);
        self.ui.set_connect_remote("".into());
        self.ui.set_connect_line("".into());
        self.ui.set_connect_volume(true);
        if own.is_none() {
            self.play_hold.set(false);
            self.audio.stop();
            self.player.borrow_mut().generation += 1;
        }
        let mut session = hand.session;
        session.position = start_ms as f32 / 1000.0;
        session.volume = volume;
        let index = session.index;
        self.put_back.borrow_mut().forget();
        let line = hand.line.with_key(&session.from);
        self.apply_session(session, line);
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.link.took_over(hand.playing);
        }
        if hand.playing {
            self.change_by("moved here").play_index(index);
        }
        if !hand.from_name.is_empty() {
            self.toast(format!("Moved here from {}", hand.from_name));
        }
    }

    /// A device picked in the Devices panel: playback moves there.
    pub(crate) fn connect_picked(self: &Rc<Self>, index: usize) {
        let told = {
            let linked = self.connect.borrow();
            let Some(linked) = linked.as_ref() else { return };
            let Some(row) = linked.rows.get(index) else { return };
            linked.link.move_to(row)
        };
        // A move on its way shows in the strip under the player bar; only
        // one that can't start says so.
        if !told.starts_with("Moving") {
            self.ui.set_moving_to("".into());
            self.toast(told);
        }
    }

    /// The status line of the device this one controls and the Status line page's
    /// part of it, as its state says (empty from a device too old to send
    /// them). None unless a remote.
    pub(crate) fn connect_remote_status(&self) -> Option<(String, String)> {
        let connect = self.connect.borrow();
        let remote = connect.as_ref()?.link.remote()?;
        let line = if remote.mixing() { "Mixing" } else { remote.state["status"].as_str().unwrap_or("") };
        Some((line.to_string(), remote.stream_details()))
    }

    /// While a remote, the active device's Vocals slider: None inside when it
    /// has none.
    pub(crate) fn connect_remote_vocals(&self) -> Option<Option<tonearm_core::karaoke::Vocals>> {
        Some(self.connect.borrow().as_ref()?.link.remote()?.vocals())
    }

    /// While a remote, the user's Last.fm play count for the active device's
    /// song, as its state says; None when it doesn't say.
    pub(crate) fn connect_remote_plays(&self) -> Option<u32> {
        let connect = self.connect.borrow();
        let remote = connect.as_ref()?.link.remote()?;
        remote.state["lastfm_plays"].as_u64().map(|n| n.min(u32::MAX as u64) as u32)
    }

    /// While a remote, where the active device will start mixing into the
    /// next song and where that ends, as shares of the song (1 for none or
    /// an older device).
    pub(crate) fn connect_remote_mix(&self) -> Option<(f32, f32)> {
        let connect = self.connect.borrow();
        let remote = connect.as_ref()?.link.remote()?;
        let duration = remote.state["duration_ms"].as_u64().filter(|d| *d > 0)? as f32;
        let Some(from) = remote.state["mix_ms"].as_u64() else { return Some((1.0, 1.0)) };
        // A device that sends only the start: a mark of the least width.
        let to = remote.state["mix_end_ms"].as_u64().unwrap_or(from);
        Some(((from as f32 / duration).clamp(0.0, 1.0), (to as f32 / duration).clamp(0.0, 1.0)))
    }

    /// The song the device this one controls plays, and the one after it.
    pub(crate) fn connect_remote_pair(&self) -> Option<(Item, Item)> {
        let connect = self.connect.borrow();
        let songs = &connect.as_ref()?.link.remote()?.songs;
        songs.first().cloned().zip(songs.get(1).cloned())
    }

    /// While a remote, where the active device's queue came from: as it says,
    /// under the key of what was sent from here, which is known sooner.
    pub(crate) fn connect_from(&self) -> Option<PlayingFrom> {
        let connect = self.connect.borrow();
        let linked = connect.as_ref().filter(|l| l.own.is_some())?;
        let from = linked.link.remote().map(|r| r.from()).unwrap_or_default();
        // The phone leaves out a playlist page's "VL", which the cards here have.
        let key = match linked.asked.as_ref().and_then(Asked::key) {
            Some(asked) => asked.to_string(),
            None => crate::page_of_key(&from.key).unwrap_or_default(),
        };
        Some(from.with_key(&key))
    }

    /// Where this computer's own queue came from, as another device shows it.
    fn said_from(&self) -> PlayingFrom {
        let from = self.playing_from.borrow().clone();
        if self.player.borrow().queue.past_list() { from.based_on() } else { from }
    }

    /// Whether the player shows another device's songs.
    pub(crate) fn connect_showing(&self) -> bool {
        self.connect.borrow().as_ref().is_some_and(|l| l.own.is_some())
    }

    /// Runs `f` on this computer's own queue while it is set aside, for the
    /// device this one controls or for a Party. False when it isn't.
    pub(crate) fn with_own_aside(&self, f: impl FnOnce(&mut Own)) -> bool {
        if !self.connect_showing() {
            return self.with_party_own(f);
        }
        let mut linked = self.connect.borrow_mut();
        linked.as_mut().and_then(|l| l.own.as_mut()).map(|(own, _)| f(own)).is_some()
    }

    /// The player bar from the active device's clock, each tick, while a
    /// remote. The time into the song in milliseconds, for the lyrics.
    /// The lyrics keep to what is heard there, past its output's delay.
    pub(crate) fn connect_tick_clock(&self) -> Option<u64> {
        let (clock, heard) = {
            let connect = self.connect.borrow();
            let remote = connect.as_ref()?.link.remote()?;
            (remote.clock.clone()?, remote.heard_ms()?)
        };
        let shown = self.run_remote_clock(&clock, clock.playing);
        Some(heard.min(shown))
    }

    /// Runs `f` on the link while a remote; false otherwise, for the app to
    /// do it here.
    pub(crate) fn with_remote(&self, f: impl FnOnce(&mut Link) -> bool) -> bool {
        let mut linked = self.connect.borrow_mut();
        let Some(linked) = linked.as_mut().filter(|l| l.own.is_some()) else { return false };
        f(&mut linked.link)
    }

    /// While a remote, sends `command` to the active device instead of
    /// doing it here (`volume` moves the slider at once).
    pub(crate) fn connect_remote(&self, command: &str, args: Value) -> bool {
        if command == "volume" && self.connect_showing() && self.ui.get_connect_volume() {
            if let Some(level) = args["level"].as_f64() {
                self.ui.set_volume(level as f32);
            }
        }
        self.with_remote(|link| link.remote_command(command, args))
    }

    pub(crate) fn connect_remote_toggle(&self) -> bool {
        self.with_remote(Link::remote_toggle)
    }

    pub(crate) fn connect_remote_shuffle(&self) -> bool {
        let sent = self.with_remote(Link::remote_shuffle);
        if let Some(remote) = self.connect.borrow().as_ref().and_then(|l| l.link.remote()).filter(|_| sent) {
            self.ui.set_shuffle(remote.shuffle());
        }
        sent
    }

    pub(crate) fn connect_remote_repeat(&self) -> bool {
        let sent = self.with_remote(Link::remote_repeat);
        if let Some(remote) = self.connect.borrow().as_ref().and_then(|l| l.link.remote()).filter(|_| sent) {
            self.ui.set_repeat(remote.repeat().number());
        }
        sent
    }

    /// A song picked in the queue while a remote, by its place.
    pub(crate) fn connect_remote_pick(&self, index: usize) -> bool {
        let Some(item) = self.player.borrow().queue.items().get(index).cloned() else { return self.connect_showing() };
        self.with_remote(|link| link.remote_play(&item, Some(index)))
    }

    /// A song picked from a list while a remote: the list goes with it,
    /// with `start` seconds into the song to start at and whether it mixes.
    /// `from` is the card or page it came from, if any.
    pub(crate) fn connect_play_list(self: &Rc<Self>, items: &[Item], index: usize, from: &PlayingFrom, start: Option<f32>, mix: bool, preview: bool) -> bool {
        let playable = |i: &&Item| i.video_id.is_some();
        let at = items.iter().take(index).filter(playable).count();
        let songs: Vec<Item> = items.iter().filter(playable).cloned().collect();
        let start_ms = start.map(|s| (s.max(0.0) * 1000.0) as u64);
        // A preview from the mix editor here: its choices, saved or not, so
        // the device plays the mix the editor shows.
        let transition = {
            let previewing = self.previewing.borrow();
            let next = songs.get(at + 1).and_then(|i| i.video_id.clone());
            previewing
                .as_ref()
                .filter(|(a, b, _)| songs.get(at).and_then(|i| i.video_id.as_ref()) == Some(a) && next.as_ref() == Some(b))
                .map(|(_, _, s)| *s)
        };
        // The mix key is this app's own, no list there.
        let told = if from.key == CONNECT_MIX_KEY { from.clone().with_key("") } else { from.clone() };
        let sent = self.with_remote(|link| link.remote_play_list(&songs, at, start_ms, mix, transition.as_ref(), preview, &told));
        if sent && preview {
            self.preview_on_remote.set(true);
        }
        if sent {
            let song = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
            let asked = (!from.key.is_empty() && !preview).then(|| Asked::new(&from.key, &songs, song));
            if let Some(linked) = self.connect.borrow_mut().as_mut() {
                linked.asked = asked;
            }
            self.show_now();
        }
        sent
    }

    /// The editor closed while its preview plays on the device this one
    /// controls: that device puts its queue back.
    pub(crate) fn connect_end_preview(&self) {
        if self.preview_on_remote.take() {
            self.with_remote(|link| link.remote_end_preview());
        }
    }

    /// Play next or Add to queue while a remote: into the active device's queue.
    /// Remove from queue while a remote: asks the active device to take out
    /// the song at `index` in its songs, which the player shows in order.
    /// Whether this computer is a remote.
    pub(crate) fn connect_remove(&self, index: usize) -> bool {
        self.with_remote(|link| link.remote_remove(index))
    }

    /// Undoes `connect_remove`. Whether this computer is a remote.
    pub(crate) fn connect_put_back(&self, item: Item, index: usize) -> bool {
        self.with_remote(|link| link.remote_put_back(item, index))
    }

    /// A drag in the queue while a remote: asks the active device to move
    /// the song too. Whether this computer is a remote.
    pub(crate) fn connect_move(&self, from: usize, to: usize) -> bool {
        self.with_remote(|link| link.remote_move(from, to))
    }

    pub(crate) fn connect_add(self: &Rc<Self>, item: &Item, next: bool) -> bool {
        let mut told = None;
        let sent = self.with_remote(|link| {
            told = link.remote_add(item, next);
            told.is_some()
        });
        if let Some(told) = told {
            self.toast(told);
        }
        sent
    }
}
