//! Tonearm Connect on the desktop (docs/tonearm-connect.md): the live link
//! to the other devices signed in to the same Tonearm account, the Devices
//! panel's section for them, and the player as a remote for the active one.
//!
//! It works as Spotify's does. One device is active: the one that started
//! playing last (`connect::active`). Every other device shows its playback
//! and controls it. A device that plays and finds another started later
//! pauses and becomes a remote. Picking a device in the Devices panel moves
//! playback there. Turned off in Settings, this computer plays on its own.
//!
//! As a remote, the player shows the active device's songs in place of this
//! computer's own, as a Party guest's shows the host's: the own queue is put
//! aside (stopped, with its place) and comes back when no other device
//! plays. Every button sends a command.

use crate::party::Own;
use crate::{App, ConnectDevice};
use serde_json::{json, Value};
use slint::{ModelRc, TimerMode, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tonearm_core::audio;
use tonearm_core::connect::{self, Connect, Device, Event};
use tonearm_core::innertube::model::Item;
use tonearm_core::party::{self, Clock, Pacer};
use tonearm_core::session::Repeat;
use tonearm_core::{account, settings};

/// The live link while signed in and on.
pub(crate) struct Linked {
    live: Connect,
    /// This device's id, from the hub's welcome.
    you: String,
    devices: Vec<Device>,
    /// What each other device plays, by id. Those that play nothing are left out.
    states: HashMap<String, Value>,
    /// Whether the hub's welcome has come since (re)connecting.
    live_now: bool,
    /// When this computer's state is sent.
    pacer: Pacer,
    /// When this computer last started playing, by the server's clock: the
    /// later start is the active device.
    since: Option<u64>,
    was_playing: bool,
    /// The device this computer is a remote for.
    remote: Option<Remote>,
    /// A move away from here is under way: whether it played when asked.
    giving_up: Option<bool>,
    /// The Devices panel's rows, by device id; None for this computer.
    rows: Vec<Option<String>>,
    shown: Vec<(String, String, i32)>,
}

/// Another device this computer is a remote for.
struct Remote {
    id: String,
    state: Value,
    clock: Option<Clock>,
    own: Own,
    /// This computer's own volume, while the slider shows the other's.
    volume: f32,
}

/// A device's icon in CastLine: 3 a computer, 4 a phone or tablet.
fn kind_of(device: &Device) -> i32 {
    if device.kind == "computer" {
        3
    } else {
        4
    }
}

/// What a device plays, for its line in the Devices panel.
fn playing_line(state: Option<&Value>) -> String {
    let Some(state) = state else { return "Not playing".into() };
    let song = &state["song"];
    let title = song["title"].as_str().unwrap_or_default();
    if title.is_empty() {
        return "Not playing".into();
    }
    let by = song["subtitle"].as_str().unwrap_or_default();
    let what = if by.is_empty() { title.to_string() } else { format!("{title} · {by}") };
    if state["playing"].as_bool().unwrap_or(false) {
        what
    } else {
        format!("Paused · {what}")
    }
}

impl App {
    /// Connects to the account's other devices when signed in to a Tonearm
    /// account and Tonearm Connect is on here. Does nothing otherwise or
    /// when already connected.
    pub(crate) fn connect_begin(self: &Rc<Self>) {
        if self.connect.borrow().is_some() || !settings::connect_on() || account::current().is_none() {
            return;
        }
        let Some(live) = Connect::start(crate::update::VERSION, true) else { return };
        *self.connect.borrow_mut() = Some(Linked {
            live,
            you: String::new(),
            devices: Vec::new(),
            states: HashMap::new(),
            live_now: false,
            pacer: Pacer::default(),
            since: None,
            was_playing: false,
            remote: None,
            giving_up: None,
            rows: Vec::new(),
            shown: Vec::new(),
        });
        self.ui.set_connect_live(false);
        let weak = Rc::downgrade(self);
        self.connect_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if let Some(app) = weak.upgrade() {
                app.connect_tick();
            }
        });
    }

    /// Disconnects, on signing out or turning Tonearm Connect off. A remote
    /// gets its own queue back.
    pub(crate) fn connect_end(self: &Rc<Self>) {
        self.connect_timer.stop();
        let linked = self.connect.borrow_mut().take();
        if let Some(remote) = linked.and_then(|l| l.remote) {
            self.connect_own_back(remote);
        }
        self.ui.set_connect_live(false);
        self.ui.set_connect_devices(ModelRc::default());
        self.ui.set_connect_remote("".into());
        self.ui.set_connect_line("".into());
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

    /// What this computer plays, for the other devices: a Party host's
    /// state, plus volume, shuffle, repeat and `since`. Null with nothing
    /// queued.
    fn connect_state(&self, since: Option<u64>) -> Value {
        let player = self.player.borrow();
        let Some(item) = player.queue.get(player.index) else { return Value::Null };
        let next: Vec<Value> = player.queue.iter().skip(player.index + 1).take(30).map(party::song_json).collect();
        let status = &self.audio.status;
        let ours = status.generation.load(Ordering::SeqCst) == player.generation;
        let playing = ours && status.state.load(Ordering::SeqCst) == audio::PLAYING;
        let position = match &player.resume_at {
            Some((at, seconds)) if item.video_id.as_ref() == Some(at) => (*seconds * 1000.0) as u64,
            // Just after a seek, the place picked, as the player bar shows it
            // (a paused engine only moves once it plays).
            _ if ours => self.seek_hold.apply(status.position_now_ms(), playing),
            _ => 0,
        };
        let mut state = json!({
            "song": party::song_json(item),
            "playing": playing,
            "position_ms": position,
            "duration_ms": (player.duration * 1000.0) as u64,
            "next": next,
            "volume": self.local_volume(),
            "shuffle": player.shuffle,
            "repeat": player.repeat.number(),
        });
        if let Some(since) = since {
            state["since"] = json!(since);
        }
        state
    }

    fn connect_tick(self: &Rc<Self>) {
        let events = match self.connect.borrow().as_ref() {
            Some(linked) => linked.live.events(),
            None => return,
        };
        for event in events {
            self.connect_event(event);
            if self.connect.borrow().is_none() {
                return;
            }
        }
        self.connect_roles();
        self.connect_send_state();
        self.connect_show_devices();
    }

    fn connect_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Welcome { you, devices, states } => {
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.states = states.into_iter().filter(|(id, _)| *id != you).collect();
                    linked.you = you;
                    linked.devices = devices;
                    linked.live_now = true;
                    linked.pacer.reset();
                }
                self.ui.set_connect_live(true);
            }
            Event::Devices(devices) => {
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.states.retain(|id, _| devices.iter().any(|d| &d.id == id));
                    linked.devices = devices;
                }
            }
            Event::State { from, state } => {
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    if from == linked.you {
                        return;
                    }
                    if state.is_object() {
                        linked.states.insert(from, state);
                    } else {
                        linked.states.remove(&from);
                    }
                }
            }
            Event::Command { command, args, .. } => self.connect_command(&command, &args),
            Event::GiveUp { to_name, .. } => self.connect_give_up(&to_name),
            Event::TakeOver(hand) => self.connect_take_over(hand),
            Event::TakeOverCancelled => self.toast("The move to this computer was called off"),
            Event::Released { .. } => {
                // Another device plays it now: stop here. The next look at
                // who is active makes this computer its remote.
                self.play_hold.set(false);
                self.audio.pause();
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.giving_up = None;
                    linked.since = None;
                    linked.was_playing = false;
                }
            }
            Event::CarryOn => {
                let played = self.connect.borrow_mut().as_mut().and_then(|l| l.giving_up.take());
                if played == Some(true) && self.audio.status.state.load(Ordering::SeqCst) != audio::PLAYING {
                    self.toggle_play();
                }
                self.toast("The move fell through, so it plays on here");
            }
            Event::Refused(message) => {
                let mut letters = message.chars();
                self.toast(letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or(message));
            }
            Event::Reconnecting => {
                if let Some(linked) = self.connect.borrow_mut().as_mut() {
                    linked.live_now = false;
                }
                self.ui.set_connect_live(false);
            }
            Event::SignedOut => {
                self.connect_end();
                self.show_tonearm_account();
            }
        }
    }

    /// Who is active, and this computer's part: plays on, or becomes (or
    /// stays, or stops being) a remote for the active device.
    fn connect_roles(self: &Rc<Self>) {
        // A Party has the player to itself.
        if self.party.borrow().is_some() {
            return;
        }
        let (active, state) = {
            let linked = self.connect.borrow();
            let Some(linked) = linked.as_ref().filter(|l| l.live_now) else { return };
            // While a remote this computer plays nothing; else what it plays.
            let mine = if linked.remote.is_some() { Value::Null } else { self.connect_state(linked.since) };
            let all = linked.states.iter().map(|(id, s)| (id.as_str(), s)).chain([(linked.you.as_str(), &mine)]);
            let active = connect::active(all).filter(|id| *id != linked.you).map(str::to_string);
            let state = active.as_ref().and_then(|id| linked.states.get(id)).cloned();
            (active, state)
        };
        let remote_id = self.connect.borrow().as_ref().and_then(|l| l.remote.as_ref().map(|r| r.id.clone()));
        match (active, state) {
            (Some(id), Some(state)) => {
                if remote_id.is_none() {
                    // Another device started later: this one stops and is its remote.
                    let own = self.take_own();
                    let volume = self.local_volume();
                    if let Some(linked) = self.connect.borrow_mut().as_mut() {
                        linked.remote = Some(Remote { id: id.clone(), state: Value::Null, clock: None, own, volume });
                        linked.since = None;
                        linked.was_playing = false;
                    }
                }
                let changed = self.connect.borrow().as_ref().and_then(|l| l.remote.as_ref()).is_some_and(|r| r.id != id || r.state != state);
                if changed {
                    self.connect_show_remote(id, state);
                }
            }
            _ => {
                // No other device plays: this computer's own queue again.
                let remote = self.connect.borrow_mut().as_mut().and_then(|l| l.remote.take());
                if let Some(remote) = remote {
                    self.connect_own_back(remote);
                }
            }
        }
    }

    /// Sends this computer's state when it changed, or now and then. Marks
    /// when it starts playing.
    fn connect_send_state(&self) {
        let mut linked = self.connect.borrow_mut();
        let Some(linked) = linked.as_mut().filter(|l| l.live_now) else { return };
        let state = if linked.remote.is_some() {
            Value::Null
        } else {
            let status = &self.audio.status;
            let playing = status.state.load(Ordering::SeqCst) == audio::PLAYING
                && status.generation.load(Ordering::SeqCst) == self.player.borrow().generation;
            if playing && !linked.was_playing {
                linked.since = Some(linked.live.server_now().unwrap_or_else(party::now_ms));
            }
            linked.was_playing = playing;
            let state = self.connect_state(linked.since);
            if state.is_null() {
                linked.since = None;
            }
            state
        };
        if linked.pacer.due(&state) {
            linked.live.send_state(state);
        }
    }

    /// The Devices panel: the device whose playback shows, and the others
    /// to move it to.
    fn connect_show_devices(&self) {
        let mut linked = self.connect.borrow_mut();
        let Some(linked) = linked.as_mut() else { return };
        let remote = linked.remote.as_ref().map(|r| r.id.clone());
        let mut rows: Vec<(Option<String>, (String, String, i32))> = Vec::new();
        if remote.is_some() {
            rows.push((None, ("This computer".into(), "Move playback here".into(), 3)));
        }
        for device in linked.devices.iter().filter(|d| d.id != linked.you && Some(&d.id) != remote.as_ref()) {
            let line = if device.can_play { playing_line(linked.states.get(&device.id)) } else { "Remote only".into() };
            rows.push((Some(device.id.clone()), (device.name.clone(), line, kind_of(device))));
        }
        let shown: Vec<(String, String, i32)> = rows.iter().map(|(_, r)| r.clone()).collect();
        if shown == linked.shown {
            return;
        }
        linked.rows = rows.into_iter().map(|(id, _)| id).collect();
        linked.shown = shown.clone();
        let model: Vec<ConnectDevice> = shown
            .into_iter()
            .map(|(name, subtitle, kind)| ConnectDevice { name: name.into(), subtitle: subtitle.into(), kind })
            .collect();
        self.ui.set_connect_devices(ModelRc::new(VecModel::from(model)));
    }

    /// The active device's state in the player: its songs in place of this
    /// computer's, its clock, and "Playing on <device>".
    fn connect_show_remote(self: &Rc<Self>, id: String, state: Value) {
        let (name, kind) = {
            let linked = self.connect.borrow();
            let device = linked.as_ref().and_then(|l| l.devices.iter().find(|d| d.id == id));
            device.map(|d| (d.name.clone(), kind_of(d))).unwrap_or_else(|| ("Another device".into(), 4))
        };
        let server_now = self.connect.borrow().as_ref().and_then(|l| l.live.server_now());
        let songs = party::state_songs(&state);
        let clock = (state["song"].is_object() && !songs.is_empty()).then(|| Clock::of_at(&state, false, server_now));
        let ui = &self.ui;
        ui.set_shuffle(state["shuffle"].as_bool().unwrap_or(false));
        ui.set_smart_shuffle(false);
        ui.set_repeat(Repeat::from_number(state["repeat"].as_i64().unwrap_or(0)).number());
        if let Some(volume) = state["volume"].as_f64() {
            ui.set_volume(volume as f32);
        }
        {
            let mut linked = self.connect.borrow_mut();
            let Some(remote) = linked.as_mut().and_then(|l| l.remote.as_mut()) else { return };
            remote.id = id;
            remote.state = state;
            remote.clock = clock;
        }
        ui.set_connect_remote(name.clone().into());
        ui.set_connect_remote_kind(kind);
        ui.set_connect_line(format!("Playing on {name}").into());
        let items: Vec<Item> = songs.into_iter().map(|(item, _)| item).collect();
        let (same_song, same_list) = {
            let player = self.player.borrow();
            let id = |i: &Item| i.video_id.clone();
            (
                player.queue.first().map(id) == items.first().map(id),
                player.queue.iter().map(id).eq(items.iter().map(id)),
            )
        };
        if same_list {
            return;
        }
        {
            let mut player = self.player.borrow_mut();
            player.queue = items;
            player.index = 0;
            player.unshuffled = None;
            player.resume_at = None;
        }
        self.rebuild_queue_model();
        if !same_song && !self.player.borrow().queue.is_empty() {
            self.show_track(0);
        }
    }

    /// This computer's own queue back, paused where it was, and its own
    /// volume, shuffle and repeat on the player.
    fn connect_own_back(self: &Rc<Self>, remote: Remote) {
        let ui = &self.ui;
        ui.set_connect_remote("".into());
        ui.set_connect_line("".into());
        ui.set_volume(remote.volume);
        self.party_own_back(remote.own);
        let player = self.player.borrow();
        ui.set_shuffle(player.shuffle);
        ui.set_smart_shuffle(player.smart);
        ui.set_repeat(player.repeat.number());
    }

    /// Whether the player shows another device's songs.
    pub(crate) fn connect_showing(&self) -> bool {
        self.connect.borrow().as_ref().is_some_and(|l| l.remote.is_some())
    }

    /// The player bar from the active device's clock, each tick, while a
    /// remote. The time into the song in milliseconds, for the lyrics.
    pub(crate) fn connect_tick_clock(&self) -> Option<u64> {
        let clock = self.connect.borrow().as_ref()?.remote.as_ref()?.clock.clone()?;
        Some(self.run_remote_clock(&clock, clock.playing))
    }

    /// While a remote, sends `command` to the active device instead of doing
    /// it here. Play, pause and seek show at once. False unless a remote.
    pub(crate) fn connect_remote(&self, command: &str, args: Value) -> bool {
        let mut linked = self.connect.borrow_mut();
        let Some(linked) = linked.as_mut() else { return false };
        let Some(remote) = linked.remote.as_mut() else { return false };
        if let Some(clock) = remote.clock.as_mut() {
            match command {
                "play" => clock.expect(None, Some(true)),
                "pause" => clock.expect(None, Some(false)),
                "seek" => clock.expect(args["ms"].as_u64(), None),
                _ => {}
            }
        }
        if command == "volume" {
            if let Some(level) = args["level"].as_f64() {
                self.ui.set_volume(level as f32);
            }
        }
        linked.live.command(&remote.id, command, args);
        true
    }

    /// A remote's play or pause: the opposite of what the active device's clock says.
    pub(crate) fn connect_remote_toggle(&self) -> bool {
        let playing = match self.connect.borrow().as_ref().and_then(|l| l.remote.as_ref()) {
            Some(remote) => remote.clock.as_ref().is_some_and(|c| c.playing),
            None => return false,
        };
        self.connect_remote(if playing { "pause" } else { "play" }, json!({}))
    }

    /// A remote's shuffle button: the active device's shuffle turned over.
    pub(crate) fn connect_remote_shuffle(&self) -> bool {
        let on = match self.connect.borrow().as_ref().and_then(|l| l.remote.as_ref()) {
            Some(remote) => !remote.state["shuffle"].as_bool().unwrap_or(false),
            None => return false,
        };
        self.ui.set_shuffle(on);
        self.connect_remote("shuffle", json!({ "on": on }))
    }

    /// A remote's repeat button: the active device's next repeat mode.
    pub(crate) fn connect_remote_repeat(&self) -> bool {
        let mode = match self.connect.borrow().as_ref().and_then(|l| l.remote.as_ref()) {
            Some(remote) => Repeat::from_number(remote.state["repeat"].as_i64().unwrap_or(0)).next().number(),
            None => return false,
        };
        self.ui.set_repeat(mode);
        self.connect_remote("repeat", json!({ "mode": mode }))
    }

    /// A song picked in the queue while a remote, by its place (0 is the one
    /// playing): it plays on the active device.
    pub(crate) fn connect_remote_pick(&self, index: usize) -> bool {
        if !self.connect_showing() {
            return false;
        }
        let item = self.player.borrow().queue.get(index).cloned();
        if let Some(item) = item.filter(|_| index > 0) {
            self.connect_remote("play_item", json!({ "item": party::song_json(&item), "index": index - 1 }));
        }
        true
    }

    /// A song picked to play anywhere in the app while a remote: it plays
    /// on the active device. False unless a remote.
    pub(crate) fn connect_play(self: &Rc<Self>, item: &Item) -> bool {
        self.connect_remote("play_item", json!({ "item": party::song_json(item) }))
    }

    /// Play next or Add to queue while a remote: into the active device's
    /// queue. False unless a remote.
    pub(crate) fn connect_add(self: &Rc<Self>, item: &Item, next: bool) -> bool {
        if !self.connect_remote("add", json!({ "item": party::song_json(item), "next": next })) {
            return false;
        }
        let name = self.ui.get_connect_remote();
        self.toast(if next {
            format!("{} plays next on {name}", item.title)
        } else {
            format!("Added {} to the queue on {name}", item.title)
        });
        true
    }

    /// A command from another device, carried out as this computer's own
    /// buttons would.
    fn connect_command(self: &Rc<Self>, command: &str, args: &Value) {
        if self.connect_showing() {
            return;
        }
        match command {
            "volume" => {
                if let Some(level) = args["level"].as_f64() {
                    self.set_volume(level as f32);
                }
            }
            "shuffle" => {
                let on = args["on"].as_bool().unwrap_or(false);
                // The button goes off, shuffle, smart shuffle, off.
                for _ in 0..2 {
                    let (shuffle, smart) = {
                        let player = self.player.borrow();
                        (player.shuffle, player.smart)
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
            "repeat" => {
                let mode = Repeat::from_number(args["mode"].as_i64().unwrap_or(0));
                for _ in 0..3 {
                    if self.player.borrow().repeat == mode {
                        break;
                    }
                    self.cycle_repeat();
                }
            }
            "add" => {
                let Some(item) = party::song_from(&args["item"]) else { return };
                if args["next"].as_bool().unwrap_or(false) {
                    self.play_next(item);
                } else {
                    self.add_to_queue(item);
                }
            }
            _ => self.carry_out(command, args),
        }
    }

    /// A move away from this computer: pause, and hand the queue and the
    /// place to the hub for the new device.
    fn connect_give_up(self: &Rc<Self>, to_name: &str) {
        let playing = self.audio.status.state.load(Ordering::SeqCst) == audio::PLAYING;
        let session = self.current_session().unwrap_or_default();
        let position_ms = (session.position * 1000.0) as u64;
        if playing {
            self.toggle_play();
        }
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.giving_up = Some(playing);
            linked.live.hand_off(&session, playing, position_ms);
        }
        if !to_name.is_empty() {
            self.toast(format!("Moving to {to_name}…"));
        }
    }

    /// A move to this computer: the queue and the place handed over, played
    /// here if it played there.
    fn connect_take_over(self: &Rc<Self>, hand: connect::HandOff) {
        let server_now = self.connect.borrow().as_ref().and_then(|l| l.live.server_now());
        let start_ms = hand.start_ms(server_now);
        // The remote's own queue makes way for the one handed over.
        let remote = self.connect.borrow_mut().as_mut().and_then(|l| l.remote.take());
        let volume = remote.as_ref().map_or_else(|| self.local_volume(), |r| r.volume);
        self.ui.set_connect_remote("".into());
        self.ui.set_connect_line("".into());
        if remote.is_none() {
            self.play_hold.set(false);
            self.audio.stop();
            self.player.borrow_mut().generation += 1;
        }
        let mut session = hand.session;
        session.position = start_ms as f32 / 1000.0;
        session.volume = volume;
        let index = session.index;
        self.apply_session(session);
        if let Some(linked) = self.connect.borrow_mut().as_mut() {
            linked.since = Some(server_now.unwrap_or_else(party::now_ms));
            linked.was_playing = hand.playing;
            linked.pacer.reset();
        }
        if hand.playing {
            self.play_index(index);
        }
        if !hand.from_name.is_empty() {
            self.toast(format!("Moved here from {}", hand.from_name));
        }
    }

    /// A device picked in the Devices panel's Tonearm Connect section:
    /// playback moves there, or here for "This computer".
    pub(crate) fn connect_picked(self: &Rc<Self>, index: usize) {
        let (from, to, name) = {
            let linked = self.connect.borrow();
            let Some(linked) = linked.as_ref() else { return };
            let Some(row) = linked.rows.get(index) else { return };
            let from = linked.remote.as_ref().map_or_else(|| linked.you.clone(), |r| r.id.clone());
            let to = row.clone().unwrap_or_else(|| linked.you.clone());
            let name = linked.shown.get(index).map(|s| s.0.clone()).unwrap_or_default();
            (from, to, name)
        };
        if !self.connect_showing() && self.player.borrow().queue.is_empty() {
            self.toast("Nothing is playing to move");
            return;
        }
        if let Some(linked) = self.connect.borrow().as_ref() {
            linked.live.transfer(&from, &to);
        }
        self.toast(if to == from { "That plays there already".to_string() } else { format!("Moving to {name}…") });
    }
}
