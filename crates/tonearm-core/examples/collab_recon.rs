//! Looks for where YouTube Music keeps what collaborative playlists need,
//! signed in as the desktop is (its saved sign in, never rotated or saved
//! from here). Read-only unless a command below says otherwise.
//!
//! `cargo run -p tonearm-core --example collab_recon -- find <key> <endpoint> <json body>`
//! prints the path to every value under `key` in the endpoint's answer.
//! `... dump <endpoint> <json body> <file>` saves the whole answer.

use serde_json::Value;

fn paths(v: &Value, key: &str, at: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let here = format!("{at}.{k}");
                if k == key {
                    let text = child.to_string();
                    out.push((here.clone(), text.chars().take(400).collect()));
                }
                paths(child, key, &here, out);
            }
        }
        Value::Array(list) => {
            for (i, child) in list.iter().enumerate() {
                paths(child, key, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

fn main() {
    let client = tonearm_core::innertube::Client::new();
    // SIGNED_OUT=1 asks as a visitor who isn't signed in.
    match tonearm_core::store::load("session").filter(|_| std::env::var_os("SIGNED_OUT").is_none()) {
        Some(cookie) => println!("signed in: {}", client.set_session(Some(&cookie), false)),
        None => println!("not signed in"),
    }
    // A body given as @file is read from the file, to spare shell quoting.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .map(|a| match a.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).expect("body file"),
            None => a,
        })
        .collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
    match arg(0) {
        "find" => {
            let body: Value = serde_json::from_str(arg(3)).expect("json body");
            let answer = client.post(arg(2), body).unwrap_or_else(|e| panic!("{e}"));
            let mut found = Vec::new();
            paths(&answer, arg(1), "", &mut found);
            println!("{} found", found.len());
            for (path, value) in found {
                println!("{path}\n    {value}");
            }
        }
        "dump" => {
            let body: Value = serde_json::from_str(arg(2)).expect("json body");
            let answer = client.post(arg(1), body).unwrap_or_else(|e| panic!("{e}"));
            std::fs::write(arg(3), serde_json::to_string_pretty(&answer).unwrap()).unwrap();
            println!("saved {}", arg(3));
        }
        // As `dump`, asked of www.youtube.com.
        "yt-dump" => {
            let body: Value = serde_json::from_str(arg(2)).expect("json body");
            let answer = client.post_youtube(arg(1), body).unwrap_or_else(|e| panic!("{e}"));
            std::fs::write(arg(3), serde_json::to_string_pretty(&answer).unwrap()).unwrap();
            println!("saved {}", arg(3));
        }
        // As `dump`, as another client: as-dump <origin> <name> <version> <endpoint> <json> <file>
        "as-dump" => {
            let body: Value = serde_json::from_str(arg(5)).expect("json body");
            match client.post_as(arg(1), arg(2), arg(3), arg(4), body) {
                Ok(answer) => {
                    std::fs::write(arg(6), serde_json::to_string_pretty(&answer).unwrap()).unwrap();
                    println!("saved {}", arg(6));
                }
                Err(e) => println!("error: {e}"),
            }
        }
        // The core's own calls, as the apps make them.
        "panel" => match client.collab_panel(arg(1)) {
            Ok(p) => {
                println!("collaborate {} | allow new {} | link {}", p.collaborate.on, p.allow_new.on, p.invite_link.is_some());
                for m in &p.members {
                    println!("  member {} ({}) actions {:?}", m.name, m.role, m.actions.iter().map(|a| &a.title).collect::<Vec<_>>());
                }
                println!("  turn off asks: {:?}", p.turn_off.map(|c| c.title));
            }
            Err(e) => println!("error: {e}"),
        },
        "page" => {
            let page = client.browse(&format!("VL{}", arg(1)), None).unwrap_or_else(|e| panic!("{e}"));
            let h = page.header.unwrap_or_default();
            println!("members {} | vote permission {:?} | settings {} | editable {}", h.members.len(), h.vote_permission, h.collaboration_settings, h.editable);
            for item in page.shelves.iter().flat_map(|s| &s.items) {
                println!("  {} | added by {} | vote {:?}", item.title, item.added_by.len(), item.vote.as_ref().map(|v| (v.votes, v.mine)));
            }
        }
        "vote-permission" => {
            client.set_vote_permission(arg(1), arg(2).parse().unwrap()).unwrap_or_else(|e| panic!("{e}"));
            println!("set");
        }
        // Votes the first song up (or takes it back).
        "vote" => {
            let page = client.browse(&format!("VL{}", arg(1)), None).unwrap_or_else(|e| panic!("{e}"));
            let vote = page.shelves.iter().flat_map(|s| &s.items).find_map(|i| i.vote.clone()).expect("a vote");
            println!("before {:?}", (vote.votes, vote.mine));
            let after = client.vote(&vote, true).unwrap_or_else(|e| panic!("{e}"));
            println!("after (shown) {:?}", (after.votes, after.mine));
        }
        // Sends the first song's upvote token and prints the raw answer.
        "vote-raw" => {
            let page = client.browse(&format!("VL{}", arg(1)), None).unwrap_or_else(|e| panic!("{e}"));
            let vote = page.shelves.iter().flat_map(|s| &s.items).find_map(|i| i.vote.clone()).expect("a vote");
            let token = if arg(2) == "undo" { vote.up_undo.clone() } else { vote.up.clone() };
            let answer = client.post("feedback", serde_json::json!({"feedbackTokens": [token]}));
            let text = answer.map(|v| v.to_string()).unwrap_or_else(|e| e);
            println!("{}", text.chars().take(600).collect::<String>());
        }
        // Runs a panel switch's own command: switch <id> collaborate|allow on|off
        "switch" => {
            let panel = client.collab_panel(arg(1)).unwrap_or_else(|e| panic!("{e}"));
            let s = if arg(2) == "allow" { &panel.allow_new } else { &panel.collaborate };
            let command = if arg(3) == "on" { &s.on_command } else { &s.off_command };
            let ran = client.run(command.as_ref().expect("a command")).unwrap_or_else(|e| panic!("{e}"));
            println!("ran: new link {} | needs channel {}", ran.invite_link.is_some(), ran.needs_channel);
            let after = client.collab_panel(arg(1)).unwrap_or_else(|e| panic!("{e}"));
            println!("now: collaborate {} | allow new {} | link {}", after.collaborate.on, after.allow_new.on, after.invite_link.is_some());
        }
        "invite" => match client.open_invite(arg(1)) {
            Ok((invite, browse, _)) => println!("browse {browse}\n{invite:#?}"),
            Err(e) => println!("error: {e}"),
        },
        // Writes: a test playlist, Unlisted, collaborative, and taking it away.
        "create-test" => {
            let body = serde_json::json!({
                "title": arg(1),
                "privacyStatus": "UNLISTED",
                "params": "KAE%3D",
            });
            let answer = client.post("playlist/create", body).unwrap_or_else(|e| panic!("{e}"));
            println!("playlistId {}", answer["playlistId"]);
        }
        "delete-test" => {
            client.post("playlist/delete", serde_json::json!({"playlistId": arg(1)})).unwrap_or_else(|e| panic!("{e}"));
            println!("deleted {}", arg(1));
        }
        _ => println!("find <key> <endpoint> <json> | dump <endpoint> <json> <file> | create-test <title> | delete-test <id>"),
    }
}
