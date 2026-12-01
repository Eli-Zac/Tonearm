//! Read-only recon for Library > New > Mix. Signs in with the saved session
//! (never rotated or saved). Only reads: browse, next, search.
//!
//! `mix_recon dump <endpoint> <json|@file> <outfile>` (WEB_REMIX)
//! `mix_recon as-dump <origin> <name> <version> <endpoint> <json|@file> <outfile>`

use serde_json::Value;

fn main() {
    let client = tonearm_core::innertube::Client::new();
    match tonearm_core::store::load("session") {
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
    let endpoint = |e: &str| {
        assert!(
            !e.contains("create") && !e.contains("edit") && !e.contains("delete") && !e.contains("like") && !e.contains("subscription") && !e.contains("feedback"),
            "read-only recon"
        );
    };
    match arg(0) {
        "dump" => {
            endpoint(arg(1));
            let body: Value = serde_json::from_str(arg(2)).expect("json body");
            match client.post(arg(1), body) {
                Ok(a) => {
                    std::fs::write(arg(3), serde_json::to_string_pretty(&a).unwrap()).unwrap();
                    println!("saved {}", arg(3));
                }
                Err(e) => println!("error: {e}"),
            }
        }
        "as-dump" => {
            endpoint(arg(4));
            let body: Value = serde_json::from_str(arg(5)).expect("json body");
            match client.post_as(arg(1), arg(2), arg(3), arg(4), body) {
                Ok(a) => {
                    std::fs::write(arg(6), serde_json::to_string_pretty(&a).unwrap()).unwrap();
                    println!("saved {}", arg(6));
                }
                Err(e) => println!("error: {e}"),
            }
        }
        // android <endpoint> <json body> <file> [clientName] [version]: as the phone app
        // (full Android context), signed in with the session. Read-only endpoints only.
        "android" => {
            endpoint(arg(1));
            let mut body: Value = serde_json::from_str(arg(2)).expect("json body");
            let name = if arg(4).is_empty() { "ANDROID_MUSIC" } else { arg(4) };
            let version = if arg(5).is_empty() { "7.27.52" } else { arg(5) };
            body["context"] = if name.starts_with("ANDROID") {
                serde_json::json!({"client": {
                    "clientName": name, "clientVersion": version, "androidSdkVersion": 34,
                    "hl": "en", "gl": "US", "osName": "Android", "osVersion": "14", "platform": "MOBILE"
                }})
            } else {
                serde_json::json!({"client": {
                    "clientName": name, "clientVersion": version,
                    "hl": "en", "gl": "US", "deviceMake": "Apple", "deviceModel": "iPhone16,2", "osName": "iPhone", "osVersion": "18.1.0.22B83", "platform": "MOBILE"
                }})
            };
            let cookie = tonearm_core::store::load("session").expect("session");
            let value = |key: &str| {
                cookie.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
            };
            let sapisid = value("__Secure-3PAPISID").or_else(|| value("SAPISID")).expect("sapisid");
            use sha1::Digest;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            let origin = "https://music.youtube.com";
            let hex: String = sha1::Sha1::digest(format!("{now} {sapisid} {origin}")).iter().map(|b| format!("{b:02x}")).collect();
            let url = format!("{origin}/youtubei/v1/{}?prettyPrint=false", arg(1));
            let agent = ureq::AgentBuilder::new()
                .tls_connector(std::sync::Arc::new(native_tls::TlsConnector::new().unwrap()))
                .build();
            let result = agent
                .post(&url)
                .set("User-Agent", "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14) gzip")
                .set("Origin", origin)
                .set("X-Origin", origin)
                .set("Cookie", &cookie)
                .set("Authorization", &format!("SAPISIDHASH {now}_{hex}"))
                .set("X-Goog-AuthUser", "0")
                .send_json(body);
            match result {
                Ok(r) => {
                    let v: Value = r.into_json().unwrap();
                    std::fs::write(arg(3), serde_json::to_string_pretty(&v).unwrap()).unwrap();
                    println!("saved {}", arg(3));
                }
                Err(ureq::Error::Status(code, r)) => println!("error {code}: {}", r.into_string().unwrap_or_default().chars().take(600).collect::<String>()),
                Err(e) => println!("error: {e}"),
            }
        }
        // Parsers below, on a saved answer: parse-builder <file> | parse-tuning <file>
        // raw <endpoint> <content-type> <body file> <outfile>: a body already
        // encoded (protobuf or json+protobuf), signed in as the web player.
        "raw" => {
            endpoint(arg(1));
            let body = std::fs::read(&args[3]).expect("body file");
            match client.post_raw(arg(1), arg(2), &body) {
                Ok((status, kind, bytes)) => {
                    std::fs::write(arg(4), &bytes).unwrap();
                    println!("HTTP {status} {kind} {} bytes -> {}", bytes.len(), arg(4));
                }
                Err(e) => println!("error: {e}"),
            }
        }
        "parse-builder" => {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(arg(1)).unwrap()).unwrap();
            println!("{:#?}", mix_artists(&v));
        }
        "parse-tuning" => {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(arg(1)).unwrap()).unwrap();
            println!("{:#?}", mix_tuning(&v));
        }
        _ => println!("android <endpoint> <json> <file> | dump <endpoint> <json> <file> | as-dump <origin> <name> <version> <endpoint> <json> <file>"),
    }
}

// ---- Proposed core code (for crates/tonearm-core/src/mix.rs). In the core,
// drop these two helpers and use `crate::innertube::parse::{find, text}`.

fn text(v: &Value) -> String {
    v.get("runs")
        .and_then(Value::as_array)
        .map(|runs| runs.iter().filter_map(|r| r.get("text")?.as_str()).collect())
        .unwrap_or_default()
}

fn find<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => map.get(key).or_else(|| map.values().find_map(|c| find(c, key))),
        Value::Array(list) => list.iter().find_map(|c| find(c, key)),
        _ => None,
    }
}

/// One chip of the style dialog: its words and the token that goes in
/// `formData.selectedValues` (kept for the form's own bookkeeping).
#[derive(Clone, Debug, PartialEq)]
pub struct MixChoice {
    pub label: String,
    /// The mix's own playlist id when only this chip is on: "RDAT" + a code
    /// for the chip + the artist's code. Plays through `next`.
    pub playlist_id: String,
}

/// An entity key is base64 of a tiny protobuf: field 2 (0x12), a length, then
/// the text ("RDATiYa07c0jEz"), then a trailer. Gives the text.
fn token_in_key(key: &str) -> Option<String> {
    let mut bits = 0u32;
    let mut have = 0;
    let mut bytes = Vec::new();
    for c in key.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        bits = bits << 6 | v;
        have += 6;
        if have >= 8 {
            have -= 8;
            bytes.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    let (&tag, rest) = bytes.split_first()?;
    let (&len, rest) = rest.split_first()?;
    (tag == 0x12 && rest.len() >= len as usize)
        .then(|| String::from_utf8(rest[..len as usize].to_vec()).ok())
        .flatten()
        .filter(|t| t.starts_with("RDAT"))
}

/// An artist the Mix builder offers, with the styles that can be put on its mix.
#[derive(Clone, Debug, PartialEq)]
pub struct MixArtist {
    pub name: String,
    pub thumbnail: String,
    /// Chips in groups, as the dialog shows them (Discover/Familiar, then
    /// Popular/Deep Cuts/Latest, ...). One chip per group may be on.
    pub groups: Vec<Vec<MixChoice>>,
}

/// "FEmusic_radio_builder" as the answer of `browse`: the artists offered.
/// A chip's playlist id lives in a separate entity the page points at.
pub fn mix_artists(answer: &Value) -> Vec<MixArtist> {
    // entity key (with %3D unescaped) -> opaque token
    let mut tokens = std::collections::HashMap::new();
    let mutations = answer
        .pointer("/frameworkUpdates/entityBatchUpdate/mutations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for m in &mutations {
        let key = m["entityKey"].as_str().unwrap_or("").replace("%3D", "=");
        if let Some(token) = m.pointer("/payload/musicFormBooleanChoice/opaqueToken").and_then(Value::as_str) {
            tokens.insert(key, token.to_string());
        }
    }
    let mut artists = Vec::new();
    let mut stack = vec![answer];
    // Every musicRadioBuilderItemRenderer, wherever the page puts them.
    let mut items = Vec::new();
    while let Some(v) = stack.pop() {
        match v {
            Value::Object(map) => {
                if let Some(item) = map.get("musicRadioBuilderItemRenderer") {
                    items.push(item);
                }
                stack.extend(map.values());
            }
            Value::Array(list) => stack.extend(list.iter()),
            _ => {}
        }
    }
    items.reverse();
    for item in items {
        let dialog = &item["onTap"]["openPopupAction"]["popup"]["musicRadioBuilderDialogRenderer"];
        let groups = dialog["selectionGroup"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| {
                        g["chipCloudRenderer"]["chips"]
                            .as_array()
                            .map(|chips| {
                                chips
                                    .iter()
                                    .filter_map(|c| {
                                        let chip = &c["chipCloudChipRenderer"];
                                        let key = chip
                                            .pointer("/navigationEndpoint/musicCheckboxFormItemMutatedCommand/formItemEntityKey")?
                                            .as_str()?
                                            .replace("%3D", "=");
                                        // The shown card's own chips have no entity in the
                                        // answer; their key is the token itself.
                                        let id = tokens.get(&key).cloned().or_else(|| token_in_key(&key))?;
                                        Some(MixChoice { label: text(&chip["text"]), playlist_id: id })
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    })
                    .filter(|g| !g.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let thumbnail = find(&item["thumbnail"], "thumbnails")
            .and_then(Value::as_array)
            .and_then(|l| l.last())
            .and_then(|t| t["url"].as_str())
            .unwrap_or("")
            .to_string();
        artists.push(MixArtist { name: text(&item["title"]), thumbnail, groups });
    }
    artists
}

/// What a mix's queue answer (`next` with the mix's playlist id) says
/// about the mix: its name ("The Beatles Mix • Familiar") and the chips under
/// the queue that re-tune it (All, Popular, 1970s, Classic rock...), each
/// with the playlist id to ask `next` for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixTuning {
    pub title: String,
    pub chips: Vec<MixChoice>,
    /// The queue holds a mix that can be saved to the library ("Save").
    pub can_save: bool,
}

pub fn mix_tuning(answer: &Value) -> MixTuning {
    let header = find(answer, "musicQueueHeaderRenderer");
    let title = header.map(|h| text(&h["subtitle"])).unwrap_or_default();
    let can_save = header.is_some_and(|h| h.to_string().contains("saveQueueToPlaylistCommand"));
    let chips = find(answer, "subHeaderChipCloud")
        .and_then(|c| c["chipCloudRenderer"]["chips"].as_array())
        .map(|chips| {
            chips
                .iter()
                .filter_map(|c| {
                    let chip = &c["chipCloudChipRenderer"];
                    let id = find(&chip["navigationEndpoint"], "playlistId")?.as_str()?;
                    Some(MixChoice { label: text(&chip["text"]), playlist_id: id.to_string() })
                })
                .collect()
        })
        .unwrap_or_default();
    MixTuning { title, chips, can_save }
}

// In the core this is `impl Client { pub fn mix_artists(&self) -> Result<Vec<MixArtist>, String> }`.
#[allow(dead_code)]
fn client_mix_artists(client: &tonearm_core::innertube::Client) -> Result<Vec<MixArtist>, String> {
    Ok(mix_artists(&client.post("browse", serde_json::json!({"browseId": "FEmusic_radio_builder"}))?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chip(text: &str, group: &str, entity: &str) -> Value {
        json!({"chipCloudChipRenderer": {"text": {"runs": [{"text": text}]},
            "navigationEndpoint": {"musicCheckboxFormItemMutatedCommand": {"formGroupKey": group, "formItemEntityKey": entity}}}})
    }

    #[test]
    fn reads_the_builder_page() {
        let answer = json!({
            "contents": {"musicRadioBuilderRenderer": {"items": [{"musicRadioBuilderItemRenderer": {
                "title": {"runs": [{"text": "The Beatles"}]},
                "thumbnail": {"musicArtistThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://x/w60", "width": 60}]}}},
                "onTap": {"openPopupAction": {"popup": {"musicRadioBuilderDialogRenderer": {"selectionGroup": [
                    {"chipCloudRenderer": {"chips": [chip("Discover", "g1", "Eg5SREFUaVhh%3D"), chip("Familiar", "g1", "Eg5SREFUaVlh")]}},
                    {"chipCloudRenderer": {"chips": [chip("Popular", "g2", "Eg5SREFUcFlh")]}}
                ]}}}}}}]}},
            "frameworkUpdates": {"entityBatchUpdate": {"mutations": [
                {"entityKey": "Eg5SREFUaVhh=", "payload": {"musicFormBooleanChoice": {"opaqueToken": "RDATiXa07c0jEz"}}},
                {"entityKey": "Eg5SREFUaVlh", "payload": {"musicFormBooleanChoice": {"opaqueToken": "RDATiYa07c0jEz"}}},
                {"entityKey": "Eg5SREFUcFlh", "payload": {"musicFormBooleanChoice": {"opaqueToken": "RDATpYa07c0jEz"}}},
                {"entityKey": "EgxSREFU", "payload": {"musicForm": {"id": "EgxSREFU"}}}
            ]}}
        });
        let artists = mix_artists(&answer);
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].name, "The Beatles");
        assert_eq!(artists[0].thumbnail, "https://x/w60");
        let labels: Vec<Vec<(&str, &str)>> = artists[0]
            .groups
            .iter()
            .map(|g| g.iter().map(|c| (c.label.as_str(), c.playlist_id.as_str())).collect())
            .collect();
        assert_eq!(
            labels,
            vec![vec![("Discover", "RDATiXa07c0jEz"), ("Familiar", "RDATiYa07c0jEz")], vec![("Popular", "RDATpYa07c0jEz")]]
        );
    }

    #[test]
    fn reads_a_mixes_tuning() {
        let queue_chip = |label: &str, id: &str| {
            json!({"chipCloudChipRenderer": {"text": {"runs": [{"text": label}]}, "navigationEndpoint": {"queueUpdateCommand": {
                "fetchContentsCommand": {"watchEndpoint": {"playlistId": id, "params": "kgQj"}}}}}})
        };
        let answer = json!({"contents": {"musicQueueRenderer": {
            "header": {"musicQueueHeaderRenderer": {
                "buttons": [{"chipCloudChipRenderer": {"navigationEndpoint": {"saveQueueToPlaylistCommand": {}}}}],
                "subtitle": {"runs": [{"text": "The Beatles Mix • Familiar"}]}}},
            "subHeaderChipCloud": {"chipCloudRenderer": {"chips": [
                queue_chip("All", "RDATiYa07c0jEz"), queue_chip("Popular", "RDATpYiYa07c0jE"), queue_chip("1970s", "RDATdyiYa07c0jE")]}}}}});
        let tuning = mix_tuning(&answer);
        assert_eq!(tuning.title, "The Beatles Mix • Familiar");
        assert!(tuning.can_save);
        assert_eq!(tuning.chips.len(), 3);
        assert_eq!(tuning.chips[1], MixChoice { label: "Popular".into(), playlist_id: "RDATpYiYa07c0jE".into() });
    }
}
