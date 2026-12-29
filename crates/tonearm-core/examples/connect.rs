//! Tries Tonearm Connect from a terminal, each device in a profile folder of
//! its own so the real sign in is left alone. A test server: set
//! TONEARM_ACCOUNT_SERVER (for example http://127.0.0.1:8787 for
//! `npx wrangler dev` in server/).
//!
//!   cargo run -p tonearm-core --example connect -- <profile>
//!       connects as this device (the profile must be signed in) and prints
//!       what happens. It pretends to be a player: a command from another
//!       device (play, pause, seek) changes its place, and a move to it or
//!       from it takes or hands over the queue.
//!       Typing `play <video id> <title>` plays a song here, `pause` and
//!       `resume` stop and start it, `state` sends its state, `to <device
//!       id> <command> [json args]` asks that device, `move <from id> <to
//!       id>` moves what one device plays to another, and `quit` leaves.
//!       As in the apps, the device that started playing last is active:
//!       this one pauses when another starts later (`connect::active`).

use serde_json::{json, Value};
use std::io::BufRead;
use std::time::{Duration, Instant};
use tonearm_core::connect::{self, Connect, Device, Event};
use tonearm_core::innertube::model::Item;
use tonearm_core::session::Session;
use tonearm_core::store;

/// The pretend player: what it plays, and where in it.
struct Player {
    title: String,
    video_id: String,
    /// When it last started playing, by the server's clock.
    started: Option<u64>,
    playing: bool,
    /// The place in the song when `since` was taken.
    base_ms: u64,
    since: Instant,
}

impl Player {
    fn position_ms(&self) -> u64 {
        if self.playing {
            self.base_ms + self.since.elapsed().as_millis() as u64
        } else {
            self.base_ms
        }
    }

    /// Sets the song, the place in it and whether it plays.
    fn set(&mut self, title: Option<String>, position_ms: u64, playing: bool) {
        if let Some(title) = title {
            self.title = title;
        }
        self.base_ms = position_ms;
        self.since = Instant::now();
        self.playing = playing;
    }

    fn set_playing(&mut self, playing: bool) {
        let position = self.position_ms();
        self.set(None, position, playing);
    }

    fn state(&self) -> Value {
        if self.video_id.is_empty() {
            return Value::Null;
        }
        let mut state = json!({
            "song": { "title": self.title, "subtitle": "Pretend device", "video_id": self.video_id },
            "playing": self.playing,
            "position_ms": self.position_ms(),
            "duration_ms": 300000,
            "next": [],
            "volume": 1.0,
            "shuffle": false,
            "repeat": 0,
        });
        if let Some(started) = self.started {
            state["since"] = json!(started);
        }
        state
    }
}

/// "Name (kind), Name (kind)" for a list of devices.
fn names(devices: &[Device]) -> String {
    let list: Vec<String> = devices.iter().map(|d| format!("{} ({})", d.name, d.kind)).collect();
    format!("[{}]", list.join(", "))
}

/// A typed `<command> [json args]`.
fn parse_command(text: &str) -> Result<(String, Value), String> {
    let text = text.trim();
    let (command, json) = text.split_once(' ').unwrap_or((text, ""));
    if command.is_empty() {
        return Err("no command given".into());
    }
    let args = if json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(json).map_err(|e| format!("bad json: {e}"))?
    };
    Ok((command.to_string(), args))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let profile = args.first().cloned().unwrap_or_default();
    store::set_home(std::path::PathBuf::from(profile));

    let Some(connect) = Connect::start(env!("CARGO_PKG_VERSION"), true, "") else {
        println!("this profile is not signed in");
        return;
    };

    // Typed lines go to the device.
    let (typed, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if typed.send(line).is_err() {
                break;
            }
        }
    });

    let mut player = Player {
        title: "nothing".into(),
        video_id: String::new(),
        started: None,
        playing: false,
        base_ms: 0,
        since: Instant::now(),
    };
    let mut you = String::new();
    // What the other devices play, for who is active.
    let mut others: std::collections::HashMap<String, Value> = Default::default();
    let now = |connect: &Connect| connect.server_now().unwrap_or_default();
    // Whether it was playing when playback was given up, for a carry on.
    let mut playing_before_give_up = false;

    loop {
        if let Some(event) = connect.next_event(Duration::from_millis(200)) {
            match event {
                Event::Welcome { you: me, devices: list, states, .. } => {
                    you = me.clone();
                    others = states.iter().filter(|(id, _)| *id != me).cloned().collect();
                    let you = &me;
                    let playing: Vec<String> = states
                        .iter()
                        .map(|(id, s)| format!("{id}: {}", s["song"]["title"].as_str().unwrap_or("?")))
                        .collect();
                    println!("welcome: you={you} devices={} playing=[{}]", names(&list), playing.join(", "));
                }
                Event::Devices(list) => println!("devices: {}", names(&list)),
                Event::State { from, state } if state.is_null() => {
                    others.remove(&from);
                    println!("state from {from}: stopped");
                }
                Event::State { from, state } => {
                    others.insert(from.clone(), state.clone());
                    let mine = player.state();
                    let all = others.iter().map(|(id, s)| (id.as_str(), s)).chain([(you.as_str(), &mine)]);
                    if player.playing && connect::active(all, connect.server_now().unwrap_or_else(tonearm_core::party::now_ms)).is_some_and(|id| id != you) {
                        // Another device started later: pause, as the apps do.
                        println!("{from} started later: pausing here");
                        player.set_playing(false);
                        connect.send_state(player.state());
                    }
                    let title = state["song"]["title"].as_str().unwrap_or("nothing");
                    let playing = state["playing"].as_bool().unwrap_or(false);
                    let secs = state["position_ms"].as_u64().unwrap_or(0) / 1000;
                    println!(
                        "state from {from}: {} {title} at {secs}s",
                        if playing { "playing" } else { "paused" }
                    );
                }
                Event::Command { from_name, command, args, .. } => {
                    println!("command from {from_name}: {command} {args}");
                    match command.as_str() {
                        "play" => {
                            player.set_playing(true);
                            connect.send_state(player.state());
                        }
                        "play_item" | "add" => {
                            let item = &args["item"];
                            if command == "play_item" || player.video_id.is_empty() {
                                player.title = item["title"].as_str().unwrap_or("?").to_string();
                                player.video_id = item["video_id"].as_str().unwrap_or_default().to_string();
                                player.set(None, 0, true);
                            }
                            connect.send_state(player.state());
                        }
                        "pause" => {
                            player.set_playing(false);
                            connect.send_state(player.state());
                        }
                        "seek" => {
                            let ms = args["ms"].as_u64().unwrap_or(0);
                            let playing = player.playing;
                            player.set(None, ms, playing);
                            connect.send_state(player.state());
                        }
                        _ => {}
                    }
                }
                Event::GiveUp { to_name, .. } => {
                    println!("give up -> {to_name}");
                    let position_ms = player.position_ms();
                    playing_before_give_up = player.playing;
                    player.set_playing(false);
                    let session = Session {
                        queue: vec![Item {
                            title: player.title.clone(),
                            video_id: Some(player.video_id.clone()),
                            ..Default::default()
                        }],
                        index: 0,
                        position: position_ms as f32 / 1000.0,
                        volume: 1.0,
                        ..Default::default()
                    };
                    connect.hand_off(&session, &Default::default(), playing_before_give_up, position_ms);
                }
                Event::Enhance(_) | Event::Enhanced { .. } => {}
                Event::TakeOver(hand) => {
                    let queue = &hand.session.queue;
                    let title = queue.get(hand.session.index).map(|item| item.title.clone());
                    let start_ms = hand.start_ms(connect.server_now());
                    println!(
                        "take over from {}: {} songs, start at {}s, playing={}",
                        hand.from_name,
                        queue.len(),
                        start_ms / 1000,
                        hand.playing
                    );
                    player.video_id = queue
                        .get(hand.session.index)
                        .and_then(|item| item.video_id.clone())
                        .unwrap_or_default();
                    player.started = Some(now(&connect));
                    player.set(title, start_ms, hand.playing);
                    connect.send_state(player.state());
                }
                Event::TakeOverCancelled => println!("take over cancelled"),
                Event::Released { to } => {
                    // Moved away: this device stops and plays nothing.
                    println!("released -> {to}");
                    player.set(Some("nothing".into()), 0, false);
                    player.video_id.clear();
                    player.started = None;
                    connect.send_state(Value::Null);
                }
                Event::CarryOn => {
                    println!("carry on");
                    player.set_playing(playing_before_give_up);
                    connect.send_state(player.state());
                }
                Event::Refused(message) => println!("refused: {message}"),
                Event::Reconnecting => println!("reconnecting"),
                Event::Friends(update) => println!("friends: {update:?}"),
                Event::Party(seat) => println!("party: {seat}"),
                Event::Stealth(on) => println!("stealth: {}", if on { "on" } else { "off" }),
                Event::GetReady { video_id } => println!("get ready: {video_id}"),
                Event::Settings { from } => println!("settings changed by {from}"),
                Event::Dj(progress) => println!("mixes: {progress:?}"),
                Event::AssistantCall { tool, .. } => println!("assistant: {tool}"),
                Event::SignedOut => {
                    println!("signed out");
                    return;
                }
            }
        }

        while let Ok(line) = lines.try_recv() {
            let line = line.trim();
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "play" => {
                    let (id, title) = rest.trim().split_once(' ').unwrap_or((rest.trim(), "A song"));
                    player.video_id = id.to_string();
                    player.started = Some(now(&connect));
                    player.set(Some(title.to_string()), 0, true);
                    connect.send_state(player.state());
                }
                "pause" => {
                    player.set_playing(false);
                    connect.send_state(player.state());
                }
                "resume" => {
                    player.started = Some(now(&connect));
                    player.set_playing(true);
                    connect.send_state(player.state());
                }
                "state" => connect.send_state(player.state()),
                "to" => {
                    let (id, command) = rest.split_once(' ').unwrap_or((rest, ""));
                    match parse_command(command) {
                        Ok((command, args)) => connect.command(id, &command, args),
                        Err(e) => println!("{e}"),
                    }
                }
                "move" => match rest.trim().split_once(' ') {
                    Some((from, to)) => connect.transfer(from.trim(), to.trim()),
                    None => println!("move <from id> <to id>"),
                },
                "quit" => return,
                _ => println!("?"),
            }
        }
    }
}
