//! Tries a Party that belongs to an account (connect_link's seat) from a
//! terminal: each run is one device, in a profile folder of its own signed
//! in with the account example. Against a test server: set
//! TONEARM_ACCOUNT_SERVER (for example http://127.0.0.1:8787 for `npx
//! wrangler dev` in server/).
//!
//!   cargo run -p tonearm-core --example party_account -- <profile|-> <name> [<seconds>:<command> ...]
//!
//! Each command runs that many seconds after starting; the run ends 5 s
//! after the last. A profile of `-` is a guest with no account (no Tonearm
//! Connect). Commands: `start`, `join <code>`, `end`, `play <video id>`,
//! `pause`, `stop`, `add <video id>`, `movehere`, `wait`, `quit`. It prints what the hub says
//! about the account's Party, whether this device plays it, and the
//! guests' requests it carries out.

use serde_json::json;
use std::time::{Duration, Instant};
use tonearm_core::connect_link::{self, Link, Role, Todo};
use tonearm_core::innertube::model::Item;
use tonearm_core::party::{self, Event, Live, Ticket};
use tonearm_core::session::{Repeat, Session};
use tonearm_core::store;

struct Here {
    ticket: Ticket,
    live: Live,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();
    let say = |what: String| println!("[{:5.1}] {what}", started.elapsed().as_secs_f32());
    let profile = args.first().cloned().unwrap_or_default();
    let name = args.get(1).cloned().unwrap_or_else(|| "Test".into());
    let mut plan: Vec<(f32, String)> = args
        .iter()
        .skip(2)
        .filter_map(|a| {
            let (at, command) = a.split_once(':')?;
            Some((at.parse().ok()?, command.to_string()))
        })
        .collect();
    plan.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end_at = plan.last().map_or(5.0, |p| p.0 + 5.0);

    let mut link = if profile == "-" {
        None
    } else {
        store::set_home(std::path::PathBuf::from(&profile));
        match Link::start("party-account-test", "") {
            Some(link) => Some(link),
            None => {
                println!("{profile} isn't signed in");
                return;
            }
        }
    };
    let mut here: Option<Here> = None;
    let mut song: Option<Item> = None;
    let mut playing = false;
    let mut holds = None;
    let mut last_role = None;
    let mut last_state = Instant::now() - Duration::from_secs(10);

    while started.elapsed().as_secs_f32() < end_at {
        // Commands now due.
        while plan.first().is_some_and(|p| p.0 <= started.elapsed().as_secs_f32()) {
            let (_, line) = plan.remove(0);
            say(format!("> {line}"));
            let mut words = line.split_whitespace();
            match (words.next().unwrap_or(""), words.next().unwrap_or("")) {
                ("start", _) => match party::start(&name) {
                    Ok(ticket) => {
                        say(format!("started {} ({})", ticket.name, ticket.code));
                        if let Some(link) = link.as_mut() {
                            link.set_party(Some(&ticket));
                        }
                        here = Some(Here { live: Live::connect(&ticket), ticket });
                    }
                    Err(e) => say(format!("start failed: {e}")),
                },
                ("join", code) => match party::join(code, &name) {
                    Ok(ticket) => {
                        say(format!("joined {} as guest", ticket.name));
                        if let Some(link) = link.as_mut() {
                            link.set_party(Some(&ticket));
                        }
                        here = Some(Here { live: Live::connect(&ticket), ticket });
                    }
                    Err(e) => say(format!("join failed: {e}")),
                },
                ("end", _) => {
                    if let Some(h) = here.take() {
                        if h.ticket.host {
                            let _ = party::end(&h.ticket);
                        } else {
                            h.live.send(json!({ "type": "leave" }));
                            std::thread::sleep(Duration::from_millis(500));
                        }
                    }
                    if let Some(link) = link.as_mut() {
                        link.set_party(None);
                    }
                }
                ("play", id) => {
                    song = Some(Item { video_id: Some(id.into()), title: format!("Song {id}"), ..Default::default() });
                    playing = true;
                }
                ("pause", _) => playing = false,
                ("stop", _) => {
                    song = None;
                    playing = false;
                }
                ("add", id) => {
                    if let Some(h) = here.as_ref() {
                        let item = json!({ "video_id": id, "title": format!("Song {id}") });
                        h.live.send(json!({ "type": "add", "item": item, "next": false }));
                    }
                }
                // Moves playback to this device, as the Devices panel does.
                ("movehere", _) => {
                    if let Some(l) = link.as_ref() {
                        match l.rows().into_iter().find(|r| r.id.is_none()) {
                            Some(row) => say(l.move_to(&row)),
                            None => say("nothing to move here".into()),
                        }
                    }
                }
                ("wait", _) => {}
                ("quit", _) => return,
                _ => say("unknown command".into()),
            }
        }

        // The hub.
        if let Some(l) = link.as_mut() {
            for todo in l.events() {
                match todo {
                    Todo::Party(Some(ticket)) => {
                        say(format!("account is in {} ({}) as {}", ticket.name, ticket.code, if ticket.host { "host" } else { "guest" }));
                        if here.as_ref().is_none_or(|h| h.ticket.code != ticket.code) {
                            here = Some(Here { live: Live::connect(&ticket), ticket });
                        }
                    }
                    Todo::Party(None) => {
                        say("account left the Party".into());
                        here = None;
                    }
                    Todo::Command(c) => say(format!("connect command: {c:?}")),
                    Todo::Released => {
                        say("released: another device plays".into());
                        playing = false;
                    }
                    Todo::GiveUp { to_name } => {
                        say(format!("moving to {to_name}"));
                        let session = Session { queue: song.iter().cloned().collect(), ..Default::default() };
                        l.give_up(&session, &Default::default(), playing, 0);
                        playing = false;
                    }
                    Todo::TakeOver(hand) => {
                        song = hand.session.queue.get(hand.session.index).cloned();
                        playing = hand.playing;
                        say(format!("took over from {}: {}", hand.from_name, song.as_ref().map_or("", |s| s.title.as_str())));
                        l.took_over(playing);
                    }
                    other => say(format!("hub: {other:?}")),
                }
            }
            let mine = connect_link::state(song.as_ref(), None, &[], playing, 0, 200_000, Some(1.0), false, Repeat::Off, 0);
            let free = here.as_ref().is_none_or(|h| h.ticket.host);
            let role = l.step(mine, playing, free);
            let role = match role {
                Role::Remote { .. } | Role::BecameRemote => "remote",
                Role::Own | Role::LeftRemote => "own",
            };
            if last_role != Some(role) {
                say(format!("role: {role}{}", l.remote().map(|r| format!(" of {}", r.name)).unwrap_or_default()));
                if role == "remote" {
                    playing = false;
                }
                last_role = Some(role);
            }
        }
        let now_holds = here.as_ref().filter(|h| h.ticket.host).map(|_| link.as_ref().is_none_or(Link::holds_party));
        if now_holds != holds {
            say(format!("plays the Party: {now_holds:?}"));
            holds = now_holds;
        }

        // The Party.
        let mut over = false;
        if let Some(h) = here.as_ref() {
            for event in h.live.events() {
                match event {
                    Event::Welcome { members, .. } | Event::Members(members) => {
                        let names: Vec<String> = members.iter().map(|m| format!("{}{}", m.name, if m.online { "" } else { " (away)" })).collect();
                        say(format!("members: {}", names.join(", ")));
                    }
                    Event::State(state) => say(format!("party state: {}", state["song"]["title"].as_str().unwrap_or("nothing"))),
                    Event::Command { from_name, command, .. } if h.ticket.host => {
                        let doing = if holds == Some(true) { "carried out" } else { "left to the device that plays it" };
                        say(format!("request from {from_name}: {command} ({doing})"));
                        if holds == Some(true) && command == "add" {
                            h.live.send(json!({ "type": "added", "member": "" }));
                        }
                    }
                    Event::Ended(reason) => {
                        say(format!("party ended: {reason}"));
                        over = true;
                    }
                    Event::Removed => {
                        say("removed".into());
                        over = true;
                    }
                    _ => {}
                }
            }
            if h.ticket.host && holds == Some(true) && last_state.elapsed() >= Duration::from_secs(2) {
                last_state = Instant::now();
                let song = song.as_ref().map(party::song_json);
                h.live.send_state(json!({ "song": song, "playing": playing, "position_ms": 0, "duration_ms": 200_000, "next": [] }));
            }
        }
        if over {
            here = None;
            if let Some(link) = link.as_mut() {
                link.set_party(None);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    say("done".into());
}
