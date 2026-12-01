//! Looks for how YouTube Music's Taste match works, signed in as the desktop
//! is (its saved sign in, never rotated or saved from here). Read-only: it
//! only posts reads (browse, next, get_panel, get_add_to_playlist, ...).
//!
//! `... taste_recon -- dump <endpoint> <json body or @file> <file>` saves an answer.
//! `... find <key> <endpoint> <json body>` prints the path to every value under `key`.
//! `... text <needle> <endpoint> <json body>` prints the path of every string containing `needle` (case-insensitive).
//! `... as-text <origin> <name> <version> <needle> <endpoint> <json body>` the same, as another client.
//! `... as-dump <origin> <name> <version> <endpoint> <json body> <file>`.

use serde_json::Value;

fn walk(v: &Value, at: &str, f: &mut dyn FnMut(&str, &str, &Value)) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let here = format!("{at}.{k}");
                f(&here, k, child);
                walk(child, &here, f);
            }
        }
        Value::Array(list) => {
            for (i, child) in list.iter().enumerate() {
                walk(child, &format!("{at}[{i}]"), f);
            }
        }
        _ => {}
    }
}

fn text_hits(answer: &Value, needle: &str) {
    let needle = needle.to_lowercase();
    let mut n = 0;
    walk(answer, "", &mut |path, key, child| {
        if let Some(s) = child.as_str() {
            if s.to_lowercase().contains(&needle) || key.to_lowercase().contains(&needle) {
                n += 1;
                println!("{path}\n    {}", s.chars().take(300).collect::<String>());
            }
        } else if key.to_lowercase().contains(&needle) {
            n += 1;
            println!("{path}\n    {}", child.to_string().chars().take(300).collect::<String>());
        }
    });
    println!("{n} hits");
}

/// Never write to the collab test playlist the user keeps.
fn guard(id: &str) {
    assert!(!id.is_empty() && id != "PLafl8j5u1AVQ", "refusing {id:?}");
}

/// The Collaborate panel's params: `{138: {1: playlist id}}`, base64.
fn panel_params(id: &str) -> String {
    let mut bytes = vec![0xd2, 0x08, 2 + id.len() as u8, 0x0a, id.len() as u8];
    bytes.extend(id.as_bytes());
    tonearm_core::services::base64(&bytes).trim_end_matches('=').to_string()
}

fn main() {
    let client = tonearm_core::innertube::Client::new();
    match tonearm_core::store::load("session").filter(|_| std::env::var_os("SIGNED_OUT").is_none()) {
        Some(cookie) => println!("signed in: {}", client.set_session(Some(&cookie), false)),
        None => println!("not signed in"),
    }
    let args: Vec<String> = std::env::args()
        .skip(1)
        .map(|a| match a.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).expect("body file"),
            None => a,
        })
        .collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
    let body = |i: usize| -> Value { serde_json::from_str(arg(i)).expect("json body") };
    match arg(0) {
        "find" => {
            let answer = client.post(arg(2), body(3)).unwrap_or_else(|e| panic!("{e}"));
            let mut n = 0;
            walk(&answer, "", &mut |path, key, child| {
                if key == arg(1) {
                    n += 1;
                    println!("{path}\n    {}", child.to_string().chars().take(400).collect::<String>());
                }
            });
            println!("{n} found");
        }
        "text" => {
            let answer = client.post(arg(2), body(3)).unwrap_or_else(|e| panic!("{e}"));
            text_hits(&answer, arg(1));
        }
        "as-text" => match client.post_as(arg(1), arg(2), arg(3), arg(5), body(6)) {
            Ok(answer) => text_hits(&answer, arg(4)),
            Err(e) => println!("error: {e}"),
        },
        "dump" => {
            let answer = client.post(arg(1), body(2)).unwrap_or_else(|e| panic!("{e}"));
            std::fs::write(arg(3), serde_json::to_string_pretty(&answer).unwrap()).unwrap();
            println!("saved {}", arg(3));
        }
        "as-dump" => match client.post_as(arg(1), arg(2), arg(3), arg(4), body(5)) {
            Ok(answer) => {
                std::fs::write(arg(6), serde_json::to_string_pretty(&answer).unwrap()).unwrap();
                println!("saved {}", arg(6));
            }
            Err(e) => println!("error: {e}"),
        },
        // Writes, only to throwaway "tonearm taste test N" playlists.
        // `create <n> [params]` makes "tonearm taste test <n>", Unlisted.
        "create" => {
            let mut body = serde_json::json!({"title": format!("tonearm taste test {}", arg(1)), "privacyStatus": "UNLISTED"});
            if !arg(2).is_empty() {
                body["params"] = serde_json::json!(arg(2));
            }
            match client.post("playlist/create", body) {
                Ok(answer) => println!("{}", serde_json::to_string_pretty(&answer).unwrap().chars().take(1500).collect::<String>()),
                Err(e) => println!("error: {e}"),
            }
        }
        // As `create`, printing the raw answer (an error's message too).
        "create-raw" => {
            let mut body = serde_json::json!({
                "context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20261101.01.00", "hl": "en"}},
                "title": format!("tonearm taste test {}", arg(1)),
                "privacyStatus": "UNLISTED",
            });
            if !arg(2).is_empty() {
                body["params"] = serde_json::json!(arg(2));
            }
            let (status, _, bytes) = client
                .post_raw("playlist/create", "application/json", body.to_string().as_bytes())
                .unwrap_or_else(|e| panic!("{e}"));
            let text = String::from_utf8_lossy(&bytes);
            println!("HTTP {status}\n{}", text.chars().take(1500).collect::<String>());
        }
        // `create-json <body>`: playlist/create with this body (title only
        // "tonearm taste test ..." or none), the raw answer printed.
        "create-json" => {
            let mut body = body(1);
            let title = body.get("title").and_then(serde_json::Value::as_str).unwrap_or("tonearm taste test");
            assert!(title.starts_with("tonearm taste test"), "refusing title {title:?}");
            body["context"] = serde_json::json!({"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20261101.01.00", "hl": "en"}});
            let (status, _, bytes) = client
                .post_raw("playlist/create", "application/json", body.to_string().as_bytes())
                .unwrap_or_else(|e| panic!("{e}"));
            let text = String::from_utf8_lossy(&bytes);
            let id = text.split("\"browseId\":\"VL").nth(1).and_then(|s| s.split('"').next());
            println!("HTTP {status} playlist {:?}", id);
            if id.is_none() {
                println!("{}", text.chars().take(400).collect::<String>());
            }
        }
        // `edit <id> <action json>`: one browse/edit_playlist action, the answer printed.
        "edit" => {
            guard(arg(1));
            match client.post("browse/edit_playlist", serde_json::json!({"playlistId": arg(1), "actions": [body(2)]})) {
                Ok(answer) => println!("{}", serde_json::to_string_pretty(&answer).unwrap().chars().take(4000).collect::<String>()),
                Err(e) => println!("error: {e}"),
            }
        }
        // `check <id> <dir>`: saves VL<id> and its Collaborate panel, and says what they show.
        "check" => {
            let id = arg(1);
            let page = client.post("browse", serde_json::json!({"browseId": format!("VL{id}")}));
            let panel = client.post(
                "get_panel",
                serde_json::json!({"panelId": "PAplaylist_collaborate", "params": panel_params(id)}),
            );
            for (name, answer) in [("page", page), ("panel", panel)] {
                match answer {
                    Ok(v) => {
                        std::fs::write(format!("{}/{id}-{name}.json", arg(2)), serde_json::to_string_pretty(&v).unwrap()).unwrap();
                        let s = v.to_string();
                        println!(
                            "{name}: TASTE_MATCH {} | COLLABORATION_TYPE {:?} | jct link {} | items {}",
                            s.contains("TASTE_MATCH"),
                            s.match_indices("COLLABORATION_TYPE_").map(|(i, _)| s[i..].chars().take(40).collect::<String>()).collect::<Vec<_>>(),
                            s.contains("jct="),
                            s.matches("\"videoId\"").count(),
                        );
                    }
                    Err(e) => println!("{name}: error {e}"),
                }
            }
        }
        "delete" => {
            guard(arg(1));
            match client.post("playlist/delete", serde_json::json!({"playlistId": arg(1)})) {
                Ok(_) => println!("deleted {}", arg(1)),
                Err(e) => println!("error: {e}"),
            }
        }
        _ => println!("dump | find | text | as-text | as-dump | create | edit | check | delete (see the top of the file)"),
    }
}
