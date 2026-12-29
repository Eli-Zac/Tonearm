//! Tonearm Connect: the devices signed in to one Tonearm account see what
//! each other plays, control it, and move playback between them. The plan is
//! `docs/tonearm-connect.md`; the server's side is `server/src/connect.ts`.
//!
//! Each signed-in device keeps a live connection ([`Connect`]) to its
//! account's hub on the server. The hub passes each one's state to the
//! others, and commands to the device they are for. As on Spotify, one
//! device is active (see [`active`]) and the others are remotes for it.

use crate::account;
use crate::innertube::model::Item;
use crate::live::{Incoming, Options, Socket};
use crate::playing_from::PlayingFrom;
use crate::session::Session;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// One of the account's devices that is online now.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// The account server's id for it.
    pub id: String,
    pub name: String,
    /// "phone", "tablet" or "computer".
    pub kind: String,
    pub model: String,
    /// The app's version.
    pub version: String,
    /// False for a device that is only ever a remote.
    pub can_play: bool,
    /// It makes Enhanced vocals (docs/tonearm-lab.md).
    pub enhances: bool,
    /// A computer's lossless library on the home network: its address
    /// there, the key it asks for, and how many songs it has.
    pub library: Option<(String, String, u64)>,
}

/// Playback handed over in a move: the queue, the song and the place.
#[derive(Debug)]
pub struct HandOff {
    /// The device it came from.
    pub from: String,
    pub from_name: String,
    pub session: Session,
    pub playing: bool,
    /// Where the song was when it was handed over.
    pub position_ms: u64,
    /// When that was, by the server's clock, if the old device knew it.
    pub at_srv: Option<u64>,
    /// How loud its vocals were. None from a device too old to say.
    pub vocals: Option<f32>,
    /// Where its queue came from, as its Now playing says.
    pub line: PlayingFrom,
}

impl HandOff {
    /// Where to start: the place handed over, plus the time the move took
    /// while it played (capped at 30 s, for a clock that is off).
    pub fn start_ms(&self, server_now: Option<u64>) -> u64 {
        match (self.playing, self.at_srv, server_now) {
            (true, Some(at), Some(now)) => self.position_ms + now.saturating_sub(at).min(30_000),
            _ => self.position_ms,
        }
    }
}

/// Something that happened, from the hub.
#[derive(Debug)]
pub enum Event {
    /// Connected (again): this device's id, who is online, what each
    /// device that reported one plays (device id, state), and the Party
    /// the account is in (null for none; see [`Event::Party`]), and
    /// whether stealth mode is on for the account.
    /// whether stealth mode is on for the account, and how another device
    /// making Tonearm Mixes is getting on.
    Welcome { you: String, devices: Vec<Device>, states: Vec<(String, Value)>, party: Value, stealth: bool, dj: Option<(u8, u32, u32)> },
    /// Another device turned stealth mode on or off for the account.
    Stealth(bool),
    /// A device of the account changed synced settings (`from`, its id).
    Settings { from: String },
    /// Another device making Tonearm Mixes: the part it's on, how many
    /// done of how many; None once it's done.
    Dj(Option<(u8, u32, u32)>),
    /// Another device changed the Party the account is in: its seat, as
    /// [`Connect::send_party`] sends it, or null when it left.
    Party(Value),
    /// Who is online changed.
    Devices(Vec<Device>),
    /// What a device (`from`) plays now. `state` is null once it plays
    /// nothing, or went offline.
    State { from: String, state: Value },
    /// For this device to carry out, as its own buttons would: "play",
    /// "pause", "next", "previous", "seek" (`ms`), "volume" (`level`, 0 to
    /// 1), "shuffle" (`on`), "repeat" (`mode`), "play_item" (`item`) or
    /// "add" (`item`, `next`).
    Command { from: String, from_name: String, command: String, args: Value },
    /// Playback is about to move here: this song will be wanted.
    GetReady { video_id: String },
    /// Playback is moving to another device: pause, and answer with
    /// [`Connect::hand_off`].
    GiveUp { to: String, to_name: String },
    /// Play this: a move to this device.
    TakeOver(HandOff),
    /// A move to this device was called off before it started playing.
    TakeOverCancelled,
    /// Another device plays now: stop, and be a remote for it.
    Released { to: String },
    /// A move away from this device fell through: carry on as before.
    CarryOn,
    /// The hub refused something this device sent.
    Refused(String),
    /// Friends: a friend's song, a request, an invite or ask (docs/friends.md).
    Friends(crate::friends::Update),
    /// An AI assistant's tool call, through the cloud (docs/assistants-cloud.md),
    /// for a device that said it runs them. Answered with
    /// [`Connect::assistant_reply`] and the same `id`.
    AssistantCall { id: String, tool: String, arguments: Value },
    /// The account wants Enhanced vocals of this song, made by this computer.
    /// Answered with [`Connect::send_enhanced`]. Sent again on reconnecting
    /// until then.
    Enhance(Item),
    /// What came of a song this device wanted with Enhanced vocals: an empty
    /// `problem` once it has them.
    Enhanced { id: String, title: String, problem: String },
    /// The connection dropped; it is being made again.
    Reconnecting,
    /// This device is signed out or was removed. The connection stops.
    SignedOut,
}

/// A device that runs every AI assistant tool (the desktop).
pub const ASSISTANT_FULL: &str = "full";
/// A device that takes the basic controls an assistant sends as commands
/// (the phone).
pub const ASSISTANT_BASIC: &str = "basic";

/// How long a device keeps playback after it stops playing (paused, or the
/// app quit): long enough for a call or a cup of tea, after which nothing
/// owns playback and whichever device plays first takes it.
pub const HOLD_MS: u64 = 10 * 60 * 1000;

/// Whether a device's state still holds playback at server time `now`: it
/// plays, or stopped (`paused_at`, the server's time it did) less than
/// [`HOLD_MS`] ago. A device that opened and hasn't played holds nothing,
/// so opening an app never takes playback from another device. A state from
/// an older version without `paused_at` counts from when it started playing.
pub fn holds(state: &Value, now: u64) -> bool {
    if state["playing"].as_bool() == Some(true) {
        return true;
    }
    match state["paused_at"].as_u64().or_else(|| state["since"].as_u64()) {
        Some(at) if at > 0 => now.saturating_sub(at) < HOLD_MS,
        _ => false,
    }
}

/// The account's active device, as Spotify has one: among the devices whose
/// state still holds playback ([`holds`] at server time `now`), the one that
/// started playing last, by `since` (the server's time it did, in its
/// state), then by id so every device picks the same one. None when no
/// device holds it: each is on its own until one plays. `states` are
/// (device id, state), this device's own among them.
///
/// Every other device is a remote for it. A device that plays and finds
/// another active pauses and becomes a remote.
pub fn active<'a>(states: impl IntoIterator<Item = (&'a str, &'a Value)>, now: u64) -> Option<&'a str> {
    states
        .into_iter()
        .filter(|(_, state)| state.is_object() && holds(state, now))
        .max_by(|a, b| (a.1["since"].as_u64().unwrap_or(0), a.0).cmp(&(b.1["since"].as_u64().unwrap_or(0), b.0)))
        .map(|(id, _)| id)
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn states(v: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = v
        .as_object()
        .map(|map| map.iter().map(|(id, kept)| (id.clone(), kept["state"].clone())).filter(|(_, s)| !s.is_null()).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn devices(v: &Value) -> Vec<Device> {
    v.as_array()
        .map(|list| {
            list.iter()
                .map(|d| Device {
                    id: text(d, "id"),
                    name: text(d, "name"),
                    kind: text(d, "kind"),
                    model: text(d, "model"),
                    version: text(d, "version"),
                    can_play: d["can_play"].as_bool().unwrap_or(true),
                    enhances: d["enhances"].as_bool().unwrap_or(false),
                    library: d["library"]["url"].as_str().filter(|u| !u.is_empty()).map(|u| (u.to_string(), text(&d["library"], "key"), d["library"]["count"].as_u64().unwrap_or(0))),
                })
                .filter(|d| !d.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Tonearm Mixes' making as the hub sends it: part, done, of. None for null.
fn making(v: &Value) -> Option<(u8, u32, u32)> {
    Some((v["part"].as_u64()? as u8, v["done"].as_u64()? as u32, v["of"].as_u64()? as u32))
}

/// A message from the hub as an event. None for anything unknown.
fn event(v: &Value) -> Option<Event> {
    Some(match v["type"].as_str()? {
        "welcome" => Event::Welcome {
            you: text(v, "you"),
            devices: devices(&v["devices"]),
            states: states(&v["states"]),
            party: v["party"].clone(),
            stealth: v["stealth"].as_bool().unwrap_or(false),
            dj: making(&v["dj"]),
        },
        "dj" => Event::Dj(making(&v["making"])),
        "party" => Event::Party(v["party"].clone()),
        "stealth" => Event::Stealth(v["on"].as_bool()?),
        "settings" => Event::Settings { from: text(v, "from") },
        "devices" => Event::Devices(devices(&v["devices"])),
        "state" => Event::State { from: text(v, "from"), state: v["state"].clone() },
        "command" => Event::Command {
            from: text(v, "from"),
            from_name: text(v, "from_name"),
            command: text(v, "command"),
            args: v["args"].clone(),
        },
        "get_ready" => Event::GetReady { video_id: v["video_id"].as_str()?.to_string() },
        "give_up" => Event::GiveUp { to: text(v, "to"), to_name: text(v, "to_name") },
        "take_over" => Event::TakeOver(HandOff {
            from: text(v, "from"),
            from_name: text(v, "from_name"),
            // From a device that went quiet, the hub sends its last state
            // in place of a session it could not hand off.
            session: Session::parse(&v["session"].to_string()).or_else(|| session_from_state(&v["state"]))?,
            playing: v["playing"].as_bool().unwrap_or(false),
            position_ms: v["position_ms"].as_u64().unwrap_or(0),
            at_srv: v["at_srv"].as_u64(),
            vocals: v["session"]["vocals"].as_f64().map(|level| level as f32).or_else(|| crate::connect_link::own_vocals(&v["state"])),
            line: PlayingFrom::from_json(v["session"].get("line").unwrap_or(&v["state"]["from"])),
        }),
        "take_over_cancelled" => Event::TakeOverCancelled,
        "released" => Event::Released { to: text(v, "to") },
        "carry_on" => Event::CarryOn,
        "error" => Event::Refused(text(v, "error")),
        "removed" => Event::SignedOut,
        "enhance" => Event::Enhance(crate::party::song_from(&v["song"])?),
        "enhanced" => Event::Enhanced { id: text(v, "id"), title: text(v, "title"), problem: text(v, "problem") },
        "assistant_call" => Event::AssistantCall { id: text(v, "id"), tool: text(v, "tool"), arguments: v["arguments"].clone() },
        _ => Event::Friends(crate::friends::update_from(v)?),
    })
}

/// A session from a device's last state, for a move from a device the hub
/// could no longer hear: the song it played first, then the songs after it.
/// None when the state has no song.
fn session_from_state(state: &Value) -> Option<Session> {
    let queue: Vec<_> = crate::party::state_songs(state).into_iter().map(|(item, _)| item).collect();
    if queue.is_empty() {
        return None;
    }
    Some(Session {
        queue,
        index: 0,
        position: 0.0,
        volume: state["volume"].as_f64().map_or(1.0, |v| v.clamp(0.0, 1.0) as f32),
        shuffle: state["shuffle"].as_bool().unwrap_or(false),
        repeat: crate::session::Repeat::from_number(state["repeat"].as_i64().unwrap_or(0)),
        ..Default::default()
    })
}

fn connect_event(incoming: Incoming) -> Option<Event> {
    match incoming {
        Incoming::Message(v) => event(&v),
        Incoming::Reconnecting => Some(Event::Reconnecting),
        Incoming::Refused(_) | Incoming::Removed => Some(Event::SignedOut),
    }
}

/// The live connection to the account's hub. It reconnects by itself until
/// this device is signed out or it is dropped. This device's latest `state`
/// is sent again on reconnecting.
pub struct Connect {
    socket: Socket,
}

impl Connect {
    /// Connects as this device. None when it isn't signed in.
    /// `version` is the app's; `can_play` false for a remote-only device.
    /// `assistant` is the AI assistant calls it runs through the cloud:
    /// [`ASSISTANT_FULL`], [`ASSISTANT_BASIC`] or "" for none.
    pub fn start(version: &str, can_play: bool, assistant: &str) -> Option<Connect> {
        let token = account::token()?;
        Some(Connect::with_token(token, version, can_play, assistant))
    }

    /// As [`Connect::start`], with a device token given.
    pub fn with_token(token: String, version: &str, can_play: bool, assistant: &str) -> Connect {
        let mut hello = json!({ "type": "hello", "version": version, "can_play": can_play });
        if !assistant.is_empty() {
            hello["assistant"] = json!(assistant);
        }
        let socket = Socket::open(Options {
            path: "/v1/connect".into(),
            token,
            name: "connect",
            hello: Some(hello),
            resend: &["state", "library", "enhances"],
            ends: &["removed"],
        });
        Connect { socket }
    }

    /// The server's time now in milliseconds, as best this device knows it.
    pub fn server_now(&self) -> Option<u64> {
        self.socket.server_now()
    }

    /// Whether a song plays here or on another device: only then is the
    /// server's clock checked often (see `live::Socket::set_clock_needed`).
    pub fn clock_needed(&self, needed: bool) {
        self.socket.set_clock_needed(needed);
    }

    /// What this device plays now (null: nothing), for the others. Stamped with the server's time (`at_srv`) when known, so
    /// remotes can tell how old the place in it is. The state is the same
    /// shape as a Party host's (`song`, `playing`, `position_ms`,
    /// `duration_ms`, `next`), plus `volume`, `shuffle` and `repeat`.
    pub fn send_state(&self, mut state: Value) {
        if let (Some(now), Some(map)) = (self.server_now(), state.as_object_mut()) {
            map.insert("at_srv".into(), json!(now));
        }
        self.socket.send(json!({ "type": "state", "state": state }));
    }

    /// This computer's lossless library on the home network, for the other
    /// devices (null: none). Sent again on reconnecting.
    pub fn send_library(&self, library: Value) {
        self.socket.send(json!({ "type": "library", "library": library }));
    }

    /// Whether this computer makes Enhanced vocals for the account. Sent again
    /// on reconnecting.
    pub fn send_enhances(&self, on: bool) {
        self.socket.send(json!({ "type": "enhances", "on": on }));
    }

    /// Asks for Enhanced vocals of `song`, made by a computer of the account.
    pub fn enhance(&self, song: &Item) {
        self.socket.send(json!({ "type": "enhance", "song": crate::party::song_json(song) }));
    }

    /// The answer to [`Event::Enhance`]: made, or why it can't be.
    pub fn send_enhanced(&self, id: &str, problem: &str) {
        self.socket.send(json!({ "type": "enhanced", "id": id, "problem": problem }));
    }

    /// The answer to [`Event::AssistantCall`]: `Ok` with the text the
    /// assistant reads and the card (null for none), or `Err` with why not.
    pub fn assistant_reply(&self, id: &str, reply: Result<(String, Value), String>) {
        let message = match reply {
            Ok((text, card)) if card.is_null() => json!({ "type": "assistant_reply", "id": id, "ok": text }),
            Ok((text, card)) => json!({ "type": "assistant_reply", "id": id, "ok": text, "card": card }),
            Err(error) => json!({ "type": "assistant_reply", "id": id, "error": error }),
        };
        self.socket.send(message);
    }

    /// Asks device `to` to do something: see [`Event::Command`] for the
    /// commands and their `args`.
    pub fn command(&self, to: &str, command: &str, args: Value) {
        self.socket.send(json!({ "type": "command", "to": to, "command": command, "args": args }));
    }

    /// The Party the account is in, for all its devices (null: none). The
    /// hub keeps it for devices that come online later.
    pub fn send_party(&self, seat: Value) {
        self.socket.send(json!({ "type": "party", "party": seat }));
    }

    /// Stealth mode on or off, for all the account's devices. The hub
    /// keeps it while any of them is online.
    pub fn send_stealth(&self, on: bool) {
        self.socket.send(json!({ "type": "stealth", "on": on }));
    }

    /// How this device's making of Tonearm Mixes is getting on, for
    /// the others to show; None once done.
    pub fn send_dj(&self, making: Option<(u8, u32, u32)>) {
        let making = making.map(|(part, done, of)| json!({ "part": part, "done": done, "of": of }));
        self.socket.send(json!({ "type": "dj", "making": making }));
    }

    /// Moves what device `from` plays to device `to`; `from` stops once
    /// `to` plays. Either may be this device.
    pub fn transfer(&self, from: &str, to: &str) {
        self.socket.send(json!({ "type": "transfer", "from": from, "to": to }));
    }

    /// The answer to [`Event::GiveUp`]: what was playing, handed to the new
    /// device. `position_ms` is the place in the song as the device paused.
    pub fn hand_off(&self, session: &Session, line: &PlayingFrom, playing: bool, position_ms: u64) {
        let mut session: Value = serde_json::from_str(&session.serialize()).unwrap_or(Value::Null);
        // Beside what the session saves: the level is only kept until
        // Tonearm closes, but goes with a move.
        if session.is_object() {
            session["vocals"] = json!(crate::karaoke::own_level());
            session["line"] = line.to_json();
        }
        let mut message =
            json!({ "type": "hand_off", "session": session, "playing": playing, "position_ms": position_ms });
        if let Some(now) = self.server_now() {
            message["at_srv"] = json!(now);
        }
        self.socket.send(message);
    }

    /// See [`Socket::on_incoming`].
    pub fn on_event(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.socket.on_incoming(wake);
    }

    /// Events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.socket.incoming().into_iter().filter_map(connect_event).collect()
    }

    /// Waits up to `wait` for the next event.
    pub fn next_event(&self, wait: Duration) -> Option<Event> {
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if let Some(event) = connect_event(self.socket.next(left)?) {
                return Some(event);
            }
            if left.is_zero() {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hubs_messages_become_events() {
        let welcome = json!({
            "type": "welcome", "you": "d1",
            "states": {"d2": {"state": {"playing": true}, "at": 1}, "d1": {"state": null, "at": 1}},
            "devices": [
                {"id": "d1", "name": "Laptop", "kind": "computer", "model": "", "version": "0.17.0", "can_play": true},
                {"id": "d2", "name": "S22 Ultra", "kind": "phone"},
                {"name": "no id"}
            ]
        });
        let Some(Event::Welcome { you, devices, states, party, .. }) = event(&welcome) else { panic!() };
        assert!(party.is_null());
        assert_eq!(you, "d1");
        assert_eq!(states.len(), 1);
        assert_eq!((states[0].0.as_str(), &states[0].1["playing"]), ("d2", &json!(true)));
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].kind, "phone");
        assert!(devices[1].can_play);

        let none = json!({"type": "devices", "devices": []});
        assert!(matches!(event(&none), Some(Event::Devices(d)) if d.is_empty()));
        let command = json!({"type": "command", "from": "d1", "from_name": "Laptop", "command": "seek", "args": {"ms": 5000}});
        let Some(Event::Command { command, args, .. }) = event(&command) else { panic!() };
        assert_eq!((command.as_str(), args["ms"].as_u64()), ("seek", Some(5000)));
        assert!(matches!(event(&json!({"type": "give_up", "to": "d2"})), Some(Event::GiveUp { .. })));
        assert!(matches!(event(&json!({"type": "carry_on"})), Some(Event::CarryOn)));
        assert!(matches!(event(&json!({"type": "removed"})), Some(Event::SignedOut)));
        assert!(event(&json!({"type": "something new"})).is_none());
        let enhance = json!({"type": "enhance", "song": {"video_id": "a", "title": "Song"}});
        assert!(matches!(event(&enhance), Some(Event::Enhance(song)) if song.video_id.as_deref() == Some("a")));
        assert!(event(&json!({"type": "enhance", "song": {}})).is_none());
    }

    #[test]
    fn the_device_that_started_last_is_active() {
        let now = 1_000_000;
        let laptop = json!({"playing": true, "since": 100});
        let phone = json!({"playing": false, "since": 200, "paused_at": now - 60_000});
        let fresh = json!({"playing": false});
        let none = Value::Null;
        // The phone started later, so it is active though paused a minute.
        assert_eq!(active([("laptop", &laptop), ("phone", &phone)], now), Some("phone"));
        // Nothing reported: no active device.
        assert_eq!(active([("laptop", &none), ("phone", &none)], now), None);
        // One that only opened holds nothing: opening an app never takes over.
        assert_eq!(active([("laptop", &none), ("phone", &fresh)], now), None);
        assert_eq!(active([("b", &fresh), ("a", &fresh)], now), None);
        // One that plays beats one that only opened.
        assert_eq!(active([("z", &fresh), ("a", &laptop)], now), Some("a"));
        // Two the same: the same one for everyone, by id.
        assert_eq!(active([("b", &laptop), ("a", &laptop)], now), Some("b"));
        assert_eq!(active([("a", &laptop), ("b", &laptop)], now), Some("b"));
    }

    #[test]
    fn a_device_lets_go_of_playback_after_a_while_paused() {
        let now = 50_000_000;
        let paused = |ago: u64| json!({"playing": false, "since": 1, "paused_at": now - ago});
        assert!(holds(&paused(HOLD_MS - 1000), now));
        assert!(!holds(&paused(HOLD_MS + 1000), now));
        // Paused long ago on the laptop, the phone opened again: nobody
        // holds it, so the laptop doesn't take over the phone.
        let laptop = paused(3 * HOLD_MS);
        let phone = json!({"playing": false});
        assert_eq!(active([("laptop", &laptop), ("phone", &phone)], now), None);
        // A state from an older version counts from when it started playing.
        assert!(holds(&json!({"playing": false, "since": now - 1000}), now));
        assert!(!holds(&json!({"playing": false, "since": now - HOLD_MS - 1}), now));
    }

    #[test]
    fn a_hand_off_carries_the_queue_and_starts_where_it_should() {
        let item = |id: &str| crate::innertube::model::Item {
            title: format!("Song {id}"),
            video_id: Some(id.into()),
            ..Default::default()
        };
        let session = Session { queue: vec![item("a"), item("b")], index: 1, position: 61.0, volume: 0.5, ..Default::default() };
        let mut sent: Value = serde_json::from_str(&session.serialize()).unwrap();
        sent["vocals"] = json!(0.25);
        let line = PlayingFrom::page("VLPL1", "Chill mix");
        sent["line"] = line.to_json();
        let message = json!({
            "type": "take_over", "from": "d1", "from_name": "Laptop",
            "session": sent, "playing": true, "position_ms": 61_000, "at_srv": 100_000
        });
        let Some(Event::TakeOver(hand)) = event(&message) else { panic!() };
        assert_eq!(hand.session.queue.len(), 2);
        assert_eq!(hand.session.index, 1);
        assert_eq!(hand.session.queue[1].video_id.as_deref(), Some("b"));
        assert_eq!(hand.vocals, Some(0.25));
        assert_eq!(hand.line, line);
        // The move took 400 ms while it played.
        assert_eq!(hand.start_ms(Some(100_400)), 61_400);
        // Without the clock, the place as handed over.
        assert_eq!(hand.start_ms(None), 61_000);
        // A clock far off doesn't send it miles on.
        assert_eq!(hand.start_ms(Some(10_000_000)), 91_000);
        // Paused: the place as it was.
        let paused = HandOff { playing: false, ..hand };
        assert_eq!(paused.start_ms(Some(200_000)), 61_000);

        // A session that can't be read isn't a move.
        assert!(event(&json!({"type": "take_over", "session": {"queue": []}})).is_none());
    }

    #[test]
    fn a_move_from_a_quiet_device_takes_over_from_its_last_state() {
        let song = |id: &str| json!({"video_id": id, "title": format!("Song {id}"), "artists": ["Wisp"]});
        let message = json!({
            "type": "take_over", "from": "phone", "from_name": "Phone", "session": null,
            "state": {"song": song("a"), "next": [song("b"), song("c")], "playing": false,
                      "position_ms": 42_000, "repeat": 1, "shuffle": true, "volume": 0.4,
                      "vocals": {"level": 0.5}},
            "playing": false, "position_ms": 42_000, "at_srv": 100_000
        });
        let Some(Event::TakeOver(hand)) = event(&message) else { panic!() };
        let ids: Vec<_> = hand.session.queue.iter().filter_map(|i| i.video_id.clone()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(hand.session.index, 0);
        assert!(hand.session.shuffle);
        assert_eq!(hand.session.repeat, crate::session::Repeat::All);
        assert_eq!(hand.vocals, Some(0.5));
        assert_eq!(hand.start_ms(Some(500_000)), 42_000);
        // The song somebody in a Party sang is not how the rest are to sound.
        let mut sung = message.clone();
        sung["state"]["vocals"] = json!({"level": 0.0, "own": 1.0});
        let Some(Event::TakeOver(hand)) = event(&sung) else { panic!() };
        assert_eq!(hand.vocals, Some(1.0));
        // A state with no song is nothing to take over.
        assert!(event(&json!({"type": "take_over", "session": null, "state": {"playing": false}})).is_none());
    }
}
