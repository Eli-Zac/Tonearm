//! Tries Friends from a terminal, each account in a profile folder of its own
//! (signed in with the account example) so the real sign in is left alone. A
//! test server: set TONEARM_ACCOUNT_SERVER (for example http://127.0.0.1:8787
//! for `npx wrangler dev` in server/).
//!
//!   cargo run -p tonearm-core --example friends -- <profile> <command> [args]
//!
//! Commands:
//!   me | create <username> <display name> | name <display name> | username <new>
//!   picture <file.jpg|file.webp> | nopicture | sharing on|off | private <minutes>|off
//!   user <username> | search <start> | list | add <username> | remove <account id>
//!   invite <account id> | ask <account id> | yes <ask id> | no <ask id>
//!   watch   connects to Tonearm Connect and prints Friends updates as they
//!           come; while watching, type any command above, or `play <video
//!           id> <title> [by <artist>]`, `stop`, `party` (start one and host
//!           it), `endparty` and `quit`.

use serde_json::json;
use std::io::BufRead;
use std::time::Duration;
use tonearm_core::connect::{Connect, Event};
use tonearm_core::{friends, party, store};

fn show_me(me: &friends::Me) {
    println!(
        "@{} \"{}\" ({}) sharing={} private_until={:?} picture={:?}\n  link {}",
        me.profile.username, me.profile.display_name, me.profile.account_id, me.sharing, me.private_until, me.profile.picture, me.link
    );
}

fn show_list(list: &friends::List) {
    let now = party::now_ms();
    println!("friends ({}):", list.friends.len());
    for f in &list.friends {
        let what = match &f.activity {
            Some(a) => format!("{} - {} ({})", a.song.title, a.song.artists.join(", "), friends::ago(a, now)),
            None => "-".into(),
        };
        let hosting = f.party.as_ref().map(|p| format!("  [hosting {} {}]", p.name, p.code)).unwrap_or_default();
        println!("  @{} {} ({}): {what}{hosting}", f.profile.username, f.profile.display_name, f.profile.account_id);
    }
    for p in &list.incoming {
        println!("  request from @{} ({})", p.username, p.account_id);
    }
    for p in &list.outgoing {
        println!("  request to @{} ({})", p.username, p.account_id);
    }
    for a in &list.asks {
        println!("  {:?} {} from @{} for {} ({})", a.kind, a.id, a.from.username, a.party.name, a.party.code);
    }
}

/// Runs one command; false for one it doesn't know.
fn run(words: &[&str], asks: &[friends::Ask]) -> bool {
    let rest = |from: usize| words.get(from..).map(|w| w.join(" ")).unwrap_or_default();
    let arg = |i: usize| words.get(i).copied().unwrap_or("");
    let print_me = |r: Result<friends::Me, String>| match r {
        Ok(me) => show_me(&me),
        Err(e) => println!("error: {e}"),
    };
    let done = |r: Result<(), String>| println!("{}", r.map(|_| "ok".to_string()).unwrap_or_else(|e| format!("error: {e}")));
    match arg(0) {
        "me" => match friends::me() {
            Ok(Some(me)) => show_me(&me),
            Ok(None) => println!("no username yet"),
            Err(e) => println!("error: {e}"),
        },
        "create" => print_me(friends::create(arg(1), &rest(2))),
        "name" => print_me(friends::change(json!({ "display_name": rest(1) }))),
        "username" => print_me(friends::change(json!({ "username": arg(1) }))),
        "sharing" => print_me(friends::change(json!({ "sharing": arg(1) == "on" }))),
        "private" => {
            let until = arg(1).parse::<u64>().ok().map(|m| party::now_ms() + m * 60_000);
            print_me(friends::change(json!({ "private_until": until })))
        }
        "picture" => match std::fs::read(arg(1)) {
            Ok(bytes) => print_me(friends::set_picture(&bytes)),
            Err(e) => println!("error: {e}"),
        },
        "nopicture" => print_me(friends::clear_picture()),
        "user" => match friends::user(arg(1)) {
            Ok(u) => println!("@{} \"{}\" ({}) {:?} you={}", u.profile.username, u.profile.display_name, u.profile.account_id, u.standing, u.you),
            Err(e) => println!("error: {e}"),
        },
        "search" => match friends::search(arg(1)) {
            Ok(users) => users.iter().for_each(|u| println!("  @{} \"{}\" {:?}", u.profile.username, u.profile.display_name, u.standing)),
            Err(e) => println!("error: {e}"),
        },
        "list" => match friends::list() {
            Ok(list) => show_list(&list),
            Err(e) => println!("error: {e}"),
        },
        "add" => println!("{:?}", friends::add(arg(1))),
        "remove" => done(friends::remove(arg(1))),
        "invite" => done(friends::invite(arg(1))),
        "ask" => done(friends::ask_to_join(arg(1))),
        "yes" | "no" => {
            // The ask as listed or pushed; fetched again when not seen yet.
            let listed = friends::list().map(|l| l.asks).unwrap_or_default();
            match asks.iter().chain(listed.iter()).find(|a| a.id == arg(1)) {
                Some(ask) => done(friends::answer(ask, arg(0) == "yes")),
                None => println!("error: no such ask"),
            }
        }
        _ => return false,
    }
    true
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(profile) = args.first() else {
        eprintln!("usage: friends <profile> <command> [args]");
        return;
    };
    store::set_home(std::path::PathBuf::from(profile));
    let words: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    if words.first() != Some(&"watch") {
        if !run(&words, &[]) {
            eprintln!("unknown command; see the top of examples/friends.rs");
        }
        return;
    }

    let Some(connect) = Connect::start("friends-example", true, "") else {
        eprintln!("this profile isn't signed in");
        return;
    };
    let (tx, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut asks: Vec<friends::Ask> = Vec::new();
    let mut hosting: Option<party::Live> = None;
    let mut ticket_held: Option<party::Ticket> = None;
    let mut since = 0u64;
    println!("watching; type a command, or quit");
    loop {
        while let Some(event) = connect.next_event(Duration::from_millis(200)) {
            match event {
                Event::Friends(update) => {
                    if let friends::Update::Invite(a) | friends::Update::JoinAsk(a) = &update {
                        asks.push(a.clone());
                    }
                    println!("friends: {update:?}");
                }
                Event::Welcome { you, .. } => println!("connected as device {you}"),
                Event::Refused(message) => println!("refused: {message}"),
                Event::SignedOut => {
                    println!("signed out");
                    return;
                }
                _ => {}
            }
        }
        if let Some(live) = &hosting {
            for event in live.events() {
                println!("party: {event:?}");
            }
        }
        while let Ok(line) = lines.try_recv() {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.first().copied().unwrap_or("") {
                "quit" => return,
                "play" => {
                    if since == 0 {
                        since = connect.server_now().unwrap_or_else(party::now_ms);
                    }
                    let title = words.get(2..).map(|w| w.join(" ")).unwrap_or_default();
                    let (title, artist) = title.split_once(" by ").unwrap_or((&title, "Pretend artist"));
                    connect.send_state(json!({
                        "song": { "video_id": words.get(1).copied().unwrap_or("dQw4w9WgXcQ"), "title": title, "artists": [artist], "art": "" },
                        "playing": true, "position_ms": 0, "duration_ms": 200_000, "since": since,
                    }));
                }
                "stop" => {
                    since = 0;
                    connect.send_state(serde_json::Value::Null);
                }
                "party" => match party::start("Example") {
                    Ok(ticket) => {
                        println!("hosting {} {}", ticket.code, party::link(&ticket.code));
                        hosting = Some(party::Live::connect(&ticket));
                        ticket_held = Some(ticket);
                    }
                    Err(e) => println!("error: {e}"),
                },
                "endparty" => match ticket_held.take() {
                    Some(ticket) => {
                        println!("{:?}", party::end(&ticket));
                        hosting = None;
                    }
                    None => println!("not hosting"),
                },
                _ => {
                    if !words.is_empty() && !run(&words, &asks) {
                        println!("unknown command");
                    }
                }
            }
        }
    }
}
