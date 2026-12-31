//! AI assistants, such as Claude, controlling Tonearm through MCP, the
//! Model Context Protocol (modelcontextprotocol.io).
//!
//! The assistant starts `tonearm-mcp.exe --mcp`, a copy of Tonearm with no
//! window, and speaks MCP to it over stdin and stdout (`serve_stdio`). That
//! copy answers what it can itself and hands each tool call to the open
//! Tonearm over a local connection (`Link`), which carries it out.
//!
//! It is a copy because the assistant keeps it running: an exe in use can't
//! be replaced, so running tonearm.exe itself would block every update.
//!
//! The connection only exists while the setting is on. It listens on this
//! computer alone, and every call carries a random key kept with the other
//! secrets, encrypted for this Windows account. No tool deletes songs or
//! playlists, and a transition the user made is only replaced if asked for.

use crate::innertube::model::{Item, Kind};
use crate::innertube::Client;
use crate::transition::{self, Preset, Settings};
use crate::assistant_devices as devices;
use crate::assistant_playback as playback;
use crate::{analysis, library, on_ui, store, App, PlayingFrom, ToastIcon};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tonearm_core::mix_editor;

/// Where the open Tonearm listens, and the key to it.
const LINK: &str = "mcp-link";
/// The longest call taken, in bytes.
const LONGEST: u64 = 1 << 20;
/// The page a chat app shows a tool's answer on (MCP Apps), and where in
/// the answer what it shows is.
const CARD_PAGE: &str = "ui://tonearm/card.html";
const CARD_TYPE: &str = "text/html;profile=mcp-app";
const CARD: &str = "tonearm/card";
/// The tools whose answers have a card. Looking things up shows none, so
/// making a playlist isn't a row of cards; `show_songs` is for showing.
const WITH_CARD: [&str; 8] =
    ["now_playing", "song_info", "get_queue", "show_songs", "play", "create_playlist", "set_transition", "card_player"];
/// Where covers come from: the only places the page may load from.
const COVER_HOSTS: [&str; 8] = [
    "https://lh3.googleusercontent.com",
    "https://yt3.googleusercontent.com",
    "https://yt3.ggpht.com",
    "https://i.ytimg.com",
    "https://music.youtube.com",
    "https://www.gstatic.com",
    "https://i.scdn.co",
    "https://mosaic.scdn.co",
];
/// The MCP versions spoken, newest first. They don't differ in what is
/// used here.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// What the assistant is told about Tonearm as it connects.
const INSTRUCTIONS: &str = "Controls Tonearm, the user's music player for YouTube Music. Search first to get ids, then play, queue or add them to a playlist. Tonearm measures each song's tempo and key itself, so for those use now_playing or song_info, not the web; songs in lists have them too once analysed. Show music you recommend with show_songs. To make a mix between two songs, use get_transition, set_transition, then preview_transition. To play on another device, such as the user's phone, a speaker or a TV, use list_devices then play_on; the other tools then control it there.";
/// The most songs one call plays or adds.
const MOST_SONGS: usize = 500;
/// The most songs one call puts in order.
const MOST_ORDERED: usize = 100;
/// How long a call waits for songs to be analysed. Assistants give up on a
/// call after a minute.
const ANALYSIS_WAIT: Duration = Duration::from_secs(40);

/// The account's switch signed in, this computer's own signed out.
pub fn is_on() -> bool {
    tonearm_core::settings::assistants_on()
}

// ------------------------------------------------------------------ tools

/// The tools, as `tools/list` gives them.
fn tools() -> Value {
    let tool = |name: &str, title: &str, about: &str, reads: bool, properties: Value, required: &[&str]| {
        let mut tool = json!({
            "name": name,
            "title": title,
            "description": about,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
            "annotations": { "readOnlyHint": reads, "destructiveHint": name == "set_transition" },
        });
        if name == "card_player" {
            // The card's own buttons, kept from the assistant.
            tool["_meta"] = json!({ "ui": { "visibility": ["app"] } });
        } else if WITH_CARD.contains(&name) {
            tool["_meta"] = json!({ "ui": { "resourceUri": CARD_PAGE } });
        }
        tool
    };
    let ids = |about: &str| json!({ "type": "array", "items": { "type": "string" }, "minItems": 1, "description": about });
    fn names<T>(choices: &[(T, &str)], about: &str) -> Value {
        json!({ "type": "string", "enum": choices.iter().map(|(_, name)| *name).collect::<Vec<_>>(), "description": about })
    }
    let pair = |more: Value| {
        let mut out = json!({
            "from_id": { "type": "string", "description": "The song going out." },
            "to_id": { "type": "string", "description": "The song coming in." },
        });
        if let (Some(out), Value::Object(more)) = (out.as_object_mut(), more) {
            out.extend(more);
        }
        out
    };
    json!([
        tool("now_playing", "Now playing", "The song playing with its tempo (bpm) and key, where it is up to, what comes next, the device it plays on, the volume, shuffle, repeat, the sleep timer, how loud the vocals are, and whether it is liked. The tempo and key are missing until Tonearm has analysed the song; song_info waits for them.", true, json!({}), &[]),
        tool("song_info", "About a song", "Everything Tonearm knows about a song: its tempo (bpm), key and Camelot key, sections and where it is sung, measured from its sound, and its credits (writers, producers). Times are in seconds. A song not analysed yet is analysed now, which can take half a minute.", true, json!({
            "id": { "type": "string", "description": "Default the song playing." },
        }), &[]),
        tool("get_queue", "Get the queue", "The song playing and the ones after it.", true, json!({}), &[]),
        tool("search", "Search", "Searches YouTube Music. Every result has an id the other tools take.", true, json!({
            "query": { "type": "string" },
            "type": { "type": "string", "enum": ["all", "songs", "videos", "albums", "artists", "playlists"], "description": "Default all." },
        }), &["query"]),
        tool("show_songs", "Show songs", "Shows songs, albums, artists or playlists to the user as a card with their covers, each playing with a click. Use it when you recommend music or the user asks to see some, once you have picked what to show; don't list them again in text.", true, json!({
            "title": { "type": "string", "description": "A short heading, such as Songs for a rainy day." },
            "ids": ids("Ids from the other tools, in order. At most 50."),
        }), &["title", "ids"]),
        tool("list_songs", "List songs", "The songs of an album, playlist or artist, by its id.", true, json!({
            "id": { "type": "string" },
            "limit": { "type": "integer", "minimum": 1, "maximum": MOST_SONGS, "description": "Default 100." },
        }), &["id"]),
        tool("list_playlists", "List playlists", "The playlists in the user's library.", true, json!({}), &[]),
        tool("listening_history", "Listening history", "Songs the user played lately and the artists they play most.", true, json!({}), &[]),
        tool("play", "Play", "Plays songs, an album, a playlist or an artist, in place of the queue: what plays now stops. Several ids play in the order given. One song goes on with similar songs after it. To mix from the song playing into another, use add_to_queue with next and mix instead, which keeps it playing.", false, json!({
            "ids": ids("Ids from the other tools."),
            "shuffle": { "type": "boolean", "description": "Plays them in a random order. Default false." },
            "mix": { "type": "boolean", "description": "Mixes each song into the next like a DJ, through their transitions. Default false, but a playlist with mix mode on always mixes." },
        }), &["ids"]),
        tool("add_to_queue", "Add to queue", "Adds songs to the queue without stopping what plays. With next and mix, the song playing mixes into the first one added, like a DJ, through their transition (set_transition changes it).", false, json!({
            "ids": ids("Song ids, in order. At most 50."),
            "next": { "type": "boolean", "description": "Right after the song playing, rather than after others queued by hand. Default false." },
            "mix": { "type": "boolean", "description": "Mixes each song into the next from here on, as play's mix does, without restarting the song playing. Default false." },
        }), &["ids"]),
        tool("remove_from_queue", "Remove from the queue", "Takes songs after the one playing out of the queue. Each id takes out the next time it comes up.", false, json!({
            "ids": ids("Song ids from get_queue. At most 50."),
        }), &["ids"]),
        tool("control", "Control playback", "Plays, pauses or skips.", false, json!({
            "action": { "type": "string", "enum": ["play", "pause", "next", "previous"] },
        }), &["action"]),
        tool("seek", "Seek", "Moves to a place in the song playing.", false, json!({
            "seconds": { "type": "number", "minimum": 0 },
        }), &["seconds"]),
        tool("set_volume", "Set the volume", "Sets Tonearm's volume.", false, json!({
            "percent": { "type": "number", "minimum": 0, "maximum": 100 },
        }), &["percent"]),
        tool("play_order", "Shuffle and repeat", "Sets shuffle, repeat or both. Smart shuffle also mixes in suggested songs.", false, json!({
            "shuffle": { "type": "string", "enum": playback::SHUFFLES },
            "repeat": { "type": "string", "enum": playback::REPEATS.map(|(name, _)| name), "description": "All repeats the queue, one the song playing." },
        }), &[]),
        tool("sleep_timer", "Sleep timer", "Fades the music out and pauses it after some minutes, or stops it where the song or the queue ends. Give one of the two.", false, json!({
            "minutes": { "type": "integer", "minimum": 0, "maximum": 720, "description": "0 turns the timer off." },
            "end_of": { "type": "string", "enum": playback::ENDS.map(|(name, _)| name) },
        }), &[]),
        tool("set_vocals", "Set the vocals", "Turns the singing down, for karaoke, or back up. It stays for the songs after too, until changed or Tonearm closes.", false, json!({
            "percent": { "type": "number", "minimum": 0, "maximum": 100, "description": "100 is as recorded, 0 no singing." },
        }), &["percent"]),
        tool("list_devices", "List devices", "Where the music can play: the user's devices with Tonearm open and what each plays, and the Google Cast speakers and TVs on the computer's network, each with its kind.", true, json!({}), &[]),
        tool("play_on", "Play on another device", "Moves what's playing to another device, picking up at the same point with the same queue. Name it as list_devices does, or by kind, such as \"phone\" or \"TV\". To bring it back, name the computer.", false, json!({
            "device": { "type": "string", "description": "The device's name, or its kind." },
        }), &["device"]),
        tool("control_window", "Control Tonearm's window", "Opens or closes what Tonearm shows on the computer: the song or its music video in full screen, the expanded Now playing with big lyrics, the mini player, the side menu's names, or a side panel. One side panel shows at a time; closing one goes back to Now playing.", false, json!({
            "view": { "type": "string", "enum": crate::assistant_window::names() },
            "open": { "type": "boolean", "description": "False closes it. Default true." },
        }), &["view"]),
        tool("like_song", "Like a song", "Likes a song, or takes the like back.", false, json!({
            "id": { "type": "string", "description": "Default the song playing." },
            "liked": { "type": "boolean", "description": "False takes the like back. Default true." },
        }), &[]),
        tool("create_playlist", "Create a playlist", "Makes a private playlist in the user's library.", false, json!({
            "title": { "type": "string" },
            "description": { "type": "string" },
            "ids": ids("Song ids, in order."),
        }), &["title"]),
        tool("add_to_playlist", "Add to a playlist", "Adds songs to one of the user's playlists. Songs already in it are skipped.", false, json!({
            "playlist_id": { "type": "string" },
            "ids": ids("Song ids, in order."),
        }), &["playlist_id", "ids"]),
        tool("set_mix_mode", "Set mix mode", "Turns mix mode on or off for a playlist. With it on, the playlist's songs mix into each other like a DJ set, through their transitions.", false, json!({
            "playlist_id": { "type": "string" },
            "on": { "type": "boolean" },
        }), &["playlist_id", "on"]),
        tool("order_to_mix", "Order songs to mix well", "Puts songs in an order where each mixes well into the next, by tempo, key and energy. Changes nothing itself: play them with mix true, or make a playlist of them. Songs Tonearm hasn't analysed yet come back apart and are analysed now; ask again in a minute or two to place them.", true, json!({
            "ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": MOST_ORDERED, "description": "Song ids, or one playlist's or album's id. The first song starts." },
            "build_up": { "type": "boolean", "description": "Starts with the calmest song and builds. Default false." },
        }), &["ids"]),
        tool("get_transition", "Get a transition", "How one song mixes into another: each song's tempo, key, sections and where it is sung, then the transition between them as it would play. Read it before set_transition. All times are in seconds.", true, pair(json!({})), &["from_id", "to_id"]),
        tool("set_transition", "Make a transition", "Makes or changes the transition from one song into another and saves it. It plays when the two songs follow each other in a playlist with mix mode on, or when played with mix true. What is left out stays as it is; a style starts over from that style. You can't hear the result, so play it to the user with preview_transition and change it by what they say.", false, pair(json!({
            "style": { "type": "string", "enum": Preset::OFFERED.map(|p| p.name()), "description": "Auto is Tonearm's own choice for the two songs. Blend swaps the bass halfway. Sweep does too under filters, for keys that clash. Rise thins the old song out. Fade is a plain crossfade, for songs that don't beat match. Cut swaps on the downbeat." },
            "bars": { "type": "integer", "enum": transition::LENGTH_CHOICES.map(|(bars, _)| bars), "description": "How long it lasts. 0 is automatic. A longer one starts earlier and ends in the same place, unless starts_at is given too." },
            "volume": names(&transition::VOLUME_CHOICES, "How the volumes cross."),
            "eq": names(&transition::EQ_CHOICES, "What the bass, mids and highs do."),
            "filter": names(&transition::FILTER_CHOICES, "A filter sweep. In is the new song, out the old one."),
            "effect": names(&transition::EFFECT_CHOICES, "An effect on the old song as it goes."),
            "loop": names(&transition::LOOP_CHOICES, "Loops the old song's last beats through the mix."),
            "vocals": names(&transition::VOCAL_CHOICES, "Takes the singing out of a song during the mix. Hand over swaps from the old singer to the new one halfway. Only for songs with Enhanced vocals."),
            "beat_match": { "type": "boolean", "description": "Lines the beats up, changing the new song's speed." },
            "key_lock": { "type": "boolean", "description": "Keeps the new song's pitch as its speed changes." },
            "starts_at": { "type": "number", "minimum": 0, "description": "Where in the old song the mix starts. Lands on the nearest beat; a section's start suits best." },
            "new_song_from": { "type": "number", "minimum": 0, "description": "Where in the new song it comes in. Lands on the nearest beat." },
            "replace": { "type": "boolean", "description": "Needed to change a transition the user made by hand. Only with their say so." },
        })), &["from_id", "to_id"]),
        tool("preview_transition", "Preview a transition", "Plays the transition between two songs, from a few seconds before it. It stops what is playing; the queue goes on after the two songs.", false, pair(json!({
            "auto": { "type": "boolean", "description": "Plays the mix Tonearm makes on its own for the two, whatever is saved for them, which stays as it is." },
        })), &["from_id", "to_id"]),
        tool("card_player", "Player buttons", "Only for the buttons on Tonearm's card in the chat. Assistants use control and seek.", false, json!({
            "action": { "type": "string", "enum": ["toggle", "next", "previous", "seek", "jump"] },
            "seconds": { "type": "number", "minimum": 0 },
            "id": { "type": "string" },
            "shown": { "type": "object", "description": "The answer a card is for: its tool, arguments and text." },
        }), &[]),
    ])
}

// ---------------------------------------------- the copy the assistant runs

/// Speaks MCP over stdin and stdout until the assistant closes them.
pub fn serve_stdio() {
    store::always_read_fresh();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = answer(&line, call_app) {
            if writeln!(out, "{answer}").and_then(|_| out.flush()).is_err() {
                return;
            }
        }
    }
}

/// A tool's answer: what the assistant reads, and what the card shows (null
/// for none).
struct Reply {
    text: String,
    card: Value,
}

/// The answer to one message, or None for a notification. `call` carries
/// out a tool.
fn answer(line: &str, call: impl Fn(&str, &Value) -> Result<Reply, String>) -> Option<Value> {
    let failed = |id: Value, code: i32, message: &str| {
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))
    };
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return failed(Value::Null, -32700, "Not JSON");
    };
    let id = message.get("id").filter(|id| !id.is_null())?.clone();
    // An answer to something we asked; we ask nothing.
    let method = message.get("method")?.as_str().unwrap_or_default();
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            json!({
                "protocolVersion": VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]),
                "capabilities": { "tools": {}, "resources": {} },
                "serverInfo": { "name": "tonearm", "title": "Tonearm", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "resources/list" => json!({ "resources": [{ "uri": CARD_PAGE, "name": "Tonearm card", "mimeType": CARD_TYPE }] }),
        "resources/templates/list" => json!({ "resourceTemplates": [] }),
        "resources/read" if params["uri"] == CARD_PAGE => json!({ "contents": [{
            "uri": CARD_PAGE,
            "mimeType": CARD_TYPE,
            "text": include_str!("assistant_card.html"),
            // The card draws its own edge.
            "_meta": { "ui": { "csp": { "resourceDomains": COVER_HOSTS }, "prefersBorder": false } },
        }] }),
        "resources/read" => return failed(id, -32002, "No such resource"),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools().as_array().is_some_and(|all| all.iter().any(|t| t["name"] == name)) {
                return failed(id, -32602, "No such tool");
            }
            let (reply, wrong) = match call(name, &params["arguments"]) {
                Ok(reply) => (reply, false),
                Err(text) => (Reply { text, card: Value::Null }, true),
            };
            let mut result = json!({ "content": [{ "type": "text", "text": reply.text }], "isError": wrong });
            if !reply.card.is_null() {
                // In _meta, which the card gets and the assistant doesn't.
                result["_meta"] = json!({ CARD: reply.card });
            }
            result
        }
        _ => return failed(id, -32601, "Method not found"),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Has the open Tonearm carry out a tool.
fn call_app(name: &str, arguments: &Value) -> Result<Reply, String> {
    if !is_on() {
        return Err("AI assistants are turned off in Tonearm. The user can turn them on in Settings, Connections, AI assistants.".into());
    }
    let closed = || "Tonearm isn't open. Ask the user to open it, then try again.".to_string();
    let link: Value = store::load(LINK).and_then(|text| serde_json::from_str(&text).ok()).ok_or_else(closed)?;
    let port = link["port"].as_u64().and_then(|p| u16::try_from(p).ok()).ok_or_else(closed)?;
    let address = (Ipv4Addr::LOCALHOST, port).into();
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|_| closed())?;
    // A long playlist takes a while to read.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let lost = |_| "Tonearm didn't answer.".to_string();
    writeln!(stream, "{}", json!({ "key": link["key"], "tool": name, "arguments": arguments })).map_err(lost)?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).map_err(lost)?;
    let mut reply: Value = serde_json::from_str(&reply).map_err(|_| closed())?;
    let card = reply["card"].take();
    match (reply["ok"].as_str(), reply["error"].as_str()) {
        (Some(text), _) => Ok(Reply { text: text.to_string(), card }),
        (_, error) => Err(error.unwrap_or("Tonearm didn't answer.").to_string()),
    }
}

// --------------------------------------------------------- the open Tonearm

/// The open Tonearm's end of the connection. Dropping it closes it.
pub struct Link {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Link {
    fn open(client: Arc<Client>) -> Result<Link, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let key = random_key();
        store::save(LINK, &json!({ "port": port, "key": key }).to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let tools = shared_tools(&client);
        std::thread::Builder::new()
            .name("assistants".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(stream) = stream else { continue };
                    let (tools, key) = (tools.clone(), key.clone());
                    let _ = std::thread::Builder::new()
                        .name("assistant-call".into())
                        .spawn(move || take_call(stream, &key, |tool, arguments| run_call(&tools, tool, arguments, false)));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Link { port, stop })
    }
}

/// The one set of tools for the local server and calls through the cloud,
/// so both know what was listed to the assistant.
fn shared_tools(client: &Arc<Client>) -> Arc<Tools> {
    static TOOLS: std::sync::OnceLock<Arc<Tools>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| Arc::new(Tools { client: client.clone(), seen: Mutex::default() })).clone()
}

/// The tools whose card is the player, which polls: calls through the cloud
/// go without it (docs/assistants-cloud.md, "Cards").
const PLAYER_CARDS: [&str; 3] = ["now_playing", "play", "card_player"];

/// Carries out one tool call, from the local server or (`cloud`) the cloud,
/// and makes its card.
fn run_call(tools: &Tools, tool: &str, arguments: &Value, cloud: bool) -> Result<Reply, String> {
    let text = tools.run(tool, arguments)?;
    // Claude keeps an answer's _meta from the card, which then asks for
    // what it shows.
    let shown = &arguments["shown"];
    let (asked, arguments, said) = match shown["tool"].as_str().filter(|_| tool == "card_player") {
        Some(asked) => (asked, &shown["arguments"], shown["text"].as_str().unwrap_or_default()),
        None => (tool, arguments, text.as_str()),
    };
    let card = match cloud && PLAYER_CARDS.contains(&asked) {
        true => None,
        false => tools.card(asked, arguments, said),
    };
    Ok(Reply { text, card: card.unwrap_or_default() })
}

/// What the cloud server answers protocol messages with: the tools (the
/// player card left out), the instructions, the MCP versions and where the
/// card may load covers from. Kept in `server/src/assistant-tools.json`,
/// which a test keeps the same as this.
#[cfg(test)]
fn cloud_description() -> Value {
    let mut tools = tools();
    for tool in tools.as_array_mut().into_iter().flatten() {
        if PLAYER_CARDS[..2].iter().any(|name| tool["name"] == *name) {
            if let Some(tool) = tool.as_object_mut() {
                tool.remove("_meta");
            }
        }
    }
    json!({
        "tools": tools,
        "instructions": INSTRUCTIONS,
        "versions": VERSIONS,
        "cover_hosts": COVER_HOSTS,
        "card_page": CARD_PAGE,
        "card_type": CARD_TYPE,
        "card_key": CARD,
    })
}

impl App {
    /// A tool call from an AI assistant through the cloud, sent down the
    /// Tonearm Connect link: carried out off the UI thread, as the tools
    /// wait on it, then answered on the same link.
    pub(crate) fn assistant_call_from_cloud(self: &Rc<Self>, id: String, tool: String, arguments: Value) {
        let tools = shared_tools(&self.client);
        let _ = std::thread::Builder::new().name("assistant-cloud".into()).spawn(move || {
            let reply = run_call(&tools, &tool, &arguments, true).map(|r| (r.text, r.card));
            on_ui(move |app| {
                if let Some(linked) = app.connect.borrow().as_ref() {
                    linked.link.assistant_reply(&id, reply);
                }
            });
        });
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        store::clear(LINK);
        // Wakes the listener, which then sees it is over.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_millis(200));
    }
}

/// Reads one call, carries it out if it has the key, and answers.
fn take_call(stream: TcpStream, key: &str, run: impl Fn(&str, &Value) -> Result<Reply, String>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(mut out) = stream.try_clone() else { return };
    let mut line = String::new();
    if BufReader::new(stream.take(LONGEST)).read_line(&mut line).is_err() {
        return;
    }
    let Ok(call) = serde_json::from_str::<Value>(&line) else { return };
    // Anyone without the key hears nothing.
    if call["key"].as_str() != Some(key) {
        return;
    }
    let reply = match run(call["tool"].as_str().unwrap_or_default(), &call["arguments"]) {
        Ok(Reply { text, card }) if card.is_null() => json!({ "ok": text }),
        Ok(Reply { text, card }) => json!({ "ok": text, "card": card }),
        Err(text) => json!({ "error": text }),
    };
    let _ = writeln!(out, "{reply}");
}

/// 256 random bits, from the keys Rust has the system make for its hashers.
fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|_| {
            // A thread of its own each time, as one thread's keys only count up.
            let part = std::thread::spawn(|| std::collections::hash_map::RandomState::new().build_hasher().finish());
            format!("{:016x}", part.join().unwrap_or_default())
        })
        .collect()
}

/// Runs `f` on the UI thread and gives back what it returns.
pub(crate) fn ask<T: Send + 'static>(f: impl FnOnce(&Rc<App>) -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    on_ui(move |app| {
        let _ = tx.send(f(app));
    });
    rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "Tonearm is busy. Try again.".into())
}

/// The id an assistant knows an item by.
fn id_of(item: &Item) -> Option<&String> {
    item.video_id.as_ref().or(item.browse_id.as_ref()).or(item.playlist_id.as_ref())
}

fn described(item: &Item) -> Value {
    let mut out = Map::new();
    let kind = match item.kind {
        _ if item.video_id.is_some() && crate::innertube::is_video(item) => "video",
        _ if item.video_id.is_some() => "song",
        Kind::Song => "song",
        Kind::Album => "album",
        Kind::Artist => "artist",
        Kind::Playlist => "playlist",
        Kind::Other => "other",
    };
    out.insert("type".into(), json!(kind));
    out.insert("title".into(), json!(item.title));
    for (name, value) in [("about", &item.subtitle), ("length", &item.duration)] {
        if !value.is_empty() {
            out.insert(name.into(), json!(value));
        }
    }
    out.insert("id".into(), json!(id_of(item)));
    Value::Object(out)
}

fn ids_in(arguments: &Value) -> Vec<String> {
    let ids = arguments["ids"].as_array().into_iter().flatten();
    ids.filter_map(|id| id.as_str()).map(|id| id.trim().to_string()).filter(|id| !id.is_empty()).collect()
}

/// YouTube's song ids are 11 letters long; everything else's are longer, or
/// start with a word of their own (Liked Music is LM).
fn is_song_id(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The page of an album, playlist or artist: a bare playlist id's starts
/// with VL.
fn page_id(id: &str) -> String {
    let bare = id == "LM" || ["PL", "RD", "OLAK"].iter().any(|p| id.starts_with(p));
    if bare { format!("VL{id}") } else { id.to_string() }
}

/// To a hundredth of a second.
fn hundredths(t: f64) -> f64 {
    (t * 100.0).round() / 100.0
}

/// Two songs, with what is known of how they sound.
struct Pair {
    from: Item,
    to: Item,
    /// Their video ids.
    ids: [String; 2],
    out: analysis::Analysis,
    inn: analysis::Analysis,
    /// About how long mixes last.
    seconds: f64,
    voices: transition::Voices,
}

impl Pair {
    fn plan(&self, settings: Settings) -> tonearm_core::mix::Transition {
        transition::plan_with(settings, Some(&self.out), self.out.length as f64, Some(&self.inn), self.seconds, Some(&self.voices))
    }

    fn auto(&self) -> Settings {
        Settings::auto(Some(&self.out), Some(&self.inn), true)
    }

    /// Why the songs can't beat match, or None when they can.
    fn unmatched(&self, settings: &Settings) -> Option<String> {
        let length = self.out.length as f64;
        transition::why_unmatched_riding(Some(&self.out), length, Some(&self.inn), self.seconds, settings.bars, settings.ride)
    }

    /// `base` with what an assistant asked for changed.
    fn changed(&self, base: Settings, arguments: &Value) -> Result<Settings, String> {
        let (out, inn, length) = (Some(&self.out), Some(&self.inn), self.out.length as f64);
        let mut settings = base;
        if let Some(style) = arguments["style"].as_str() {
            let index = Preset::OFFERED.iter().position(|p| p.name() == style).ok_or_else(|| format!("No style called {style}."))?;
            settings = mix_editor::pick_preset(settings, index, out, inn)?;
            // A style starts over, its length too.
            settings.bars = 0;
        }
        if let Some(bars) = arguments["bars"].as_u64() {
            let index = transition::LENGTH_CHOICES.iter().position(|(b, _)| *b as u64 == bars).ok_or("The bars are 0, 2, 4, 8 or 16.")?;
            // Auto at its own length is still Auto.
            if transition::LENGTH_CHOICES[index].0 != settings.bars {
                settings = mix_editor::pick_choice(settings, mix_editor::CHOICE_LENGTH, index)?;
            }
        }
        fn place_of<T>(choices: &[(T, &str)], name: &str) -> Option<usize> {
            choices.iter().position(|(_, n)| *n == name)
        }
        for (argument, part) in [
            ("volume", mix_editor::CHOICE_VOLUME),
            ("eq", mix_editor::CHOICE_EQ),
            ("filter", mix_editor::CHOICE_FILTER),
            ("effect", mix_editor::CHOICE_EFFECT),
            ("loop", mix_editor::CHOICE_LOOP),
        ] {
            let Some(name) = arguments[argument].as_str() else { continue };
            let index = match argument {
                "volume" => place_of(&transition::VOLUME_CHOICES, name),
                "eq" => place_of(&transition::EQ_CHOICES, name),
                "filter" => place_of(&transition::FILTER_CHOICES, name),
                "effect" => place_of(&transition::EFFECT_CHOICES, name),
                _ => place_of(&transition::LOOP_CHOICES, name),
            };
            let index = index.ok_or_else(|| format!("No {argument} called {name}."))?;
            settings = mix_editor::pick_choice(settings, part, index)?;
        }
        if let Some(name) = arguments["vocals"].as_str() {
            let index = place_of(&transition::VOCAL_CHOICES, name).ok_or_else(|| format!("No vocals called {name}."))?;
            let mapped = transition::Voices::mapped(&self.ids[0], &self.ids[1]);
            if !mix_editor::can_lose(transition::VOCAL_CHOICES[index].0, &mapped) {
                return Err("That needs Enhanced vocals, which these songs don't both have.".into());
            }
            settings = mix_editor::pick_choice(settings, mix_editor::CHOICE_VOCALS, index)?;
        }
        let can = self.unmatched(&settings).is_none();
        if arguments["beat_match"].as_bool().is_some_and(|on| on != settings.beatmatch) {
            settings = mix_editor::toggle_beatmatch(settings, can);
        }
        if arguments["key_lock"].as_bool().is_some_and(|on| on != settings.key_lock) {
            settings = mix_editor::toggle_key_lock(settings, can);
        }
        let (at, from) = (arguments["starts_at"].as_f64(), arguments["new_song_from"].as_f64());
        if at.is_some_and(|t| !(0.0..length).contains(&t)) || from.is_some_and(|t| !(0.0..self.inn.length as f64).contains(&t)) {
            return Err("That is past the end of the song.".into());
        }
        mix_editor::place(settings, at, from, out, length, inn, self.seconds, Some(&self.voices))
    }

    fn about(&self, settings: Settings) -> Value {
        fn named<T: PartialEq>(choices: &[(T, &'static str)], value: T) -> &'static str {
            choices.iter().find(|(v, _)| *v == value).map_or("None", |(_, name)| name)
        }
        let plan = self.plan(settings);
        let unmatched = self.unmatched(&settings);
        json!({
            "made_by": match settings.preset {
                Preset::Auto => "Tonearm, automatically",
                _ if settings.assistant => "an assistant",
                _ => "the user",
            },
            "style": settings.preset.name(),
            "bars": settings.bars,
            "volume": named(&transition::VOLUME_CHOICES, settings.volume),
            "eq": named(&transition::EQ_CHOICES, settings.eq),
            "filter": named(&transition::FILTER_CHOICES, settings.filter),
            "effect": named(&transition::EFFECT_CHOICES, settings.effect),
            "loop": named(&transition::LOOP_CHOICES, settings.looping),
            "vocals": transition::VOCAL_CHOICES[transition::vocal_choice(settings.vocals)].1,
            "beat_matched": settings.beatmatch && unmatched.is_none(),
            "why_not_beat_matched": unmatched,
            "key_lock": settings.key_lock,
            "starts_at": hundredths(plan.out_at.unwrap_or(self.out.length as f64 - plan.length)),
            "seconds_long": hundredths(plan.length),
            "new_song_from": hundredths(plan.in_from),
            "new_song_speed": (mix_editor::incoming_speed(&plan) * 1000.0).round() / 1000.0,
        })
    }
}

/// A song's tempo and key as they are told, the key only when Tonearm is
/// sure enough of it to show it in the app.
fn tell_sound(out: &mut Map<String, Value>, bpm: f32, key: Option<u8>, sure: f32) {
    if bpm > 0.0 {
        out.insert("bpm".into(), json!(bpm.round()));
    }
    if let Some(key) = key.filter(|_| sure >= 0.4) {
        out.insert("key".into(), json!(analysis::key_name(key)));
        out.insert("camelot".into(), json!(tonearm_core::analysis::camelot(key)));
    }
}

/// What is playing, as `now_playing` tells it.
fn now_playing(app: &Rc<App>) -> Value {
    let ui = &app.ui;
    if !ui.get_has_track() {
        return json!({ "playing": false, "song": null });
    }
    let id = app.playing_id();
    let mut song = Map::new();
    song.insert("title".into(), json!(ui.get_track_title().as_str()));
    song.insert("artist".into(), json!(ui.get_track_artist().as_str()));
    song.insert("album".into(), json!(ui.get_track_album().as_str()));
    if let Some(a) = id.as_deref().and_then(|id| app.analysis_of(id)) {
        tell_sound(&mut song, a.bpm, a.key, a.key_confidence);
    }
    song.insert("id".into(), json!(id));
    let next = {
        let player = app.player.borrow();
        player.queue.follows().and_then(|n| player.queue.items().get(n)).map(described)
    };
    let mut told = json!({
        "playing": ui.get_playing(),
        "playing_on": app.playing_on(),
        "song": song,
        "next": next,
        "position": ui.get_position_text().as_str(),
        "length": ui.get_duration_text().as_str(),
        "liked": ui.get_liked(),
        "volume_percent": (ui.get_volume() * 100.0).round(),
    });
    if let (Some(told), Value::Object(more)) = (told.as_object_mut(), playback::said(app)) {
        told.extend(more);
    }
    told
}

/// What a mix goes by in a song.
fn sound_of(item: &Item, id: &str, a: &analysis::Analysis) -> Value {
    // Its beats as mixes go by them.
    let straight = a.straightened();
    let a = straight.as_ref().unwrap_or(a);
    let edges = tonearm_core::structure::edges(a);
    let sections = tonearm_core::structure::boundaries(a);
    json!({
        "title": item.title,
        "length": hundredths(a.length as f64),
        "bpm": hundredths(a.bpm as f64),
        "steady_beat": a.steady(),
        "key": a.key_name(),
        "camelot": a.camelot(),
        "music_starts": hundredths(edges.start),
        "fades_out_from": edges.tail.map(hundredths),
        "sections_start": sections.iter().map(|b| hundredths(b.time)).collect::<Vec<_>>(),
        // Null when its lyrics aren't timed, or not in yet.
        "sung": tonearm_core::vocals::sung(id).map(|s| s.iter().map(|&(a, b)| [hundredths(a), hundredths(b)]).collect::<Vec<_>>()),
    })
}

/// Has songs with no analysis analysed. One on this computer is read from
/// there; any other has its sound fetched first.
fn analyse(ids: &[String], now: bool) -> Result<(), String> {
    let waiting = |id: &String| crate::recommend::is_fetching(id) || !matches!(analysis::progress(id), analysis::Progress::Idle);
    let (saved, away): (Vec<String>, Vec<String>) = ids
        .iter()
        .filter(|id| !library::has_analysis(id) && !waiting(id))
        .cloned()
        .partition(|id| crate::offline::saved_file(id).is_some());
    for id in &saved {
        analysis::request_at(id, if now { analysis::Priority::Now } else { analysis::Priority::Later });
    }
    if away.is_empty() {
        return Ok(());
    }
    ask(move |app| {
        if now {
            away.into_iter().for_each(|id| app.analyze_now(id));
        } else {
            app.analyze_recommended(away);
        }
    })
}

struct Tools {
    client: Arc<Client>,
    /// What was listed to the assistant, by id, so playing it has its title
    /// and cover without asking again.
    seen: Mutex<HashMap<String, Item>>,
}

impl Tools {
    fn list(&self, items: &[Item]) -> Vec<Value> {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() > 10_000 {
            seen.clear();
        }
        let known = items.iter().filter_map(|i| Some((id_of(i)?.clone(), i.clone())));
        seen.extend(known);
        drop(seen);
        let ids: Vec<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
        let sounds = library::summaries(&ids);
        let tell = |item: &Item| {
            let mut told = described(item);
            let sound = item.video_id.as_ref().and_then(|id| sounds.get(id));
            if let (Value::Object(out), Some(s)) = (&mut told, sound) {
                tell_sound(out, s.bpm, s.key, s.key_confidence);
            }
            told
        };
        items.iter().filter(|i| id_of(i).is_some()).map(tell).collect()
    }

    fn known(&self, id: &str) -> Option<Item> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    fn song(&self, id: &str) -> Result<Item, String> {
        if let Some(item) = self.known(id).filter(|i| i.video_id.is_some()) {
            return Ok(item);
        }
        if !is_song_id(id) {
            return Err(format!("{id} isn't a song's id. Search for the song first."));
        }
        // A song's radio starts with the song itself.
        let (items, _) = self.client.queue(Some(id), None)?;
        let item = items.into_iter().find(|i| i.video_id.as_deref() == Some(id)).ok_or_else(|| format!("No song with the id {id}."))?;
        self.list(std::slice::from_ref(&item));
        Ok(item)
    }

    /// What the card shows for a tool's answer.
    fn card(&self, tool: &str, arguments: &Value, text: &str) -> Option<Value> {
        if !WITH_CARD.contains(&tool) {
            return None;
        }
        let said: Value = serde_json::from_str(text).unwrap_or_default();
        let ids = |list: &Value| -> Vec<String> {
            list.as_array().into_iter().flatten().filter_map(|i| i["id"].as_str().map(str::to_string)).collect()
        };
        // Those listed before, with their covers.
        let rows = |ids: &[String]| -> Vec<Value> {
            let items: Vec<Item> = ids.iter().filter_map(|id| self.known(id)).filter(|i| id_of(i).is_some()).take(50).collect();
            let mut rows = self.list(&items);
            for (row, item) in rows.iter_mut().zip(&items) {
                row["cover"] = json!(crate::innertube::sized(&item.thumb, 160));
            }
            rows
        };
        Some(match tool {
            "now_playing" | "card_player" | "play" => {
                // A song just started is loading: the card waits a little
                // for it, then shows it playing all the same.
                let since = Instant::now();
                while tool == "play" && since.elapsed() < Duration::from_secs(4) && !ask(|app| app.ui.get_playing()).ok()? {
                    std::thread::sleep(Duration::from_millis(200));
                }
                let (mut now, thumb, loading) = ask(|app| {
                    let thumb = app.player.borrow().queue.current().map(|i| i.thumb.clone());
                    (now_playing(app), thumb.unwrap_or_default(), app.ui.get_buffering())
                })
                .ok()?;
                if loading {
                    now["playing"] = json!(true);
                }
                if !now["song"].is_null() {
                    now["song"]["cover"] = json!(crate::innertube::sized(&thumb, 320));
                }
                let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
                now["at"] = json!(at.as_millis() as u64);
                now["kind"] = json!("player");
                now
            }
            "song_info" => {
                let mut song = rows(&ids(&json!([said["song"]]))).pop()?;
                song["sound"] = said["sound"].clone();
                json!({ "kind": "song", "song": song })
            }
            "get_queue" => {
                let mut all = ids(&json!([said["current"]]));
                all.extend(ids(&said["next"]));
                json!({ "kind": "queue", "title": "Queue", "rows": rows(&all) })
            }
            "show_songs" | "create_playlist" => {
                let rows = rows(&ids_in(arguments));
                if rows.is_empty() {
                    return None;
                }
                json!({ "kind": "list", "title": arguments["title"], "rows": rows })
            }
            "set_transition" => {
                let side = |name: &str| rows(&[arguments[name].as_str()?.trim().to_string()]).pop();
                json!({ "kind": "mix", "from": side("from_id")?, "to": side("to_id")?, "mix": said["saved"] })
            }
            _ => return None,
        })
    }

    fn songs(&self, ids: &[String]) -> Result<Vec<Item>, String> {
        if ids.is_empty() {
            return Err("No ids given.".into());
        }
        ids.iter().take(MOST_SONGS).map(|id| self.song(id)).collect()
    }

    /// The songs of an album, playlist or artist.
    fn inside(&self, id: &str) -> Result<Vec<Item>, String> {
        if tonearm_core::dj::is_dj(id) {
            return tonearm_core::dj::page(id).map(|page| crate::songs_of(&page));
        }
        let item = self.known(id).unwrap_or_else(|| Item { browse_id: Some(page_id(id)), ..Item::default() });
        if item.kind == Kind::Artist || id.starts_with("UC") {
            return tonearm_core::menu::artist_songs(&self.client, id, true);
        }
        tonearm_core::menu::collection_songs(&self.client, &item)
    }

    /// The two songs a transition tool is about, once both are analysed.
    fn pair(&self, arguments: &Value) -> Result<Pair, String> {
        let one = |name: &str| self.song(arguments[name].as_str().unwrap_or_default().trim());
        let (from, to) = (one("from_id")?, one("to_id")?);
        let id = |item: &Item| item.video_id.clone().unwrap_or_default();
        let ids = [id(&from), id(&to)];
        if ids[0] == ids[1] {
            return Err("That is the same song twice.".into());
        }
        if let Some(video) = [&from, &to].into_iter().find(|i| crate::innertube::is_video(i)) {
            return Err(format!("{} is a music video, which can't be mixed. Use the song.", video.title));
        }
        for (item, id) in [(&from, &ids[0]), (&to, &ids[1])] {
            let (artist, seconds) = crate::credits(item);
            tonearm_core::vocals::prefetch(&self.client, id, &item.title, &artist, seconds);
        }
        analyse(&ids, true)?;
        let since = Instant::now();
        let (out, inn) = loop {
            if let (Some(out), Some(inn)) = (library::analysis(&ids[0]), library::analysis(&ids[1])) {
                break (out, inn);
            }
            if since.elapsed() > ANALYSIS_WAIT {
                return Err("Tonearm is still analysing the songs. Try again in a minute.".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        // Their lyrics say where they are sung, but a mix does without.
        while ids.iter().any(|id| tonearm_core::vocals::sung(id).is_none()) && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(250));
        }
        for id in &ids {
            tonearm_core::karaoke::singing::find(id);
        }
        let seconds = ask(|app| app.mix_length())?;
        let voices = transition::Voices::of(&ids[0], &ids[1]);
        Ok(Pair { from, to, ids, out, inn, seconds, voices })
    }

    fn signed_in(&self) -> Result<(), String> {
        match self.client.signed_in() {
            true => Ok(()),
            false => Err("The user isn't signed in to YouTube Music in Tonearm.".into()),
        }
    }

    fn run(&self, tool: &str, arguments: &Value) -> Result<String, String> {
        let text = |name: &str| arguments[name].as_str().map(str::trim).filter(|t| !t.is_empty());
        let flag = |name: &str, otherwise: bool| arguments[name].as_bool().unwrap_or(otherwise);
        match tool {
            "now_playing" => ask(|app| now_playing(app).to_string()),
            "card_player" => {
                let action = text("action").unwrap_or_default().to_string();
                let (seconds, id) = (arguments["seconds"].as_f64(), text("id").map(str::to_string));
                ask(move |app| {
                    if !app.ui.get_has_track() {
                        return;
                    }
                    match action.as_str() {
                        "toggle" => app.toggle_play(),
                        "next" => app.change_by("assistant").next(),
                        "previous" => app.change_by("assistant").previous(),
                        "seek" => app.seek_to(seconds.unwrap_or_default().max(0.0) as f32),
                        "jump" => {
                            // The next time the song comes up, as the card
                            // lists what is ahead.
                            let found = {
                                let player = app.player.borrow();
                                let at = player.queue.index();
                                let here = |i: &Item| i.video_id.is_some() && i.video_id == id;
                                player.queue.items().iter().skip(at).position(here).map(|ahead| at + ahead)
                            };
                            if let Some(index) = found {
                                app.ui.invoke_queue_activated(index as i32);
                            }
                        }
                        _ => {}
                    }
                })?;
                // So the card that comes back shows it done.
                if text("action").is_some() {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Ok("Done.".into())
            }
            "show_songs" => {
                let ids = ids_in(arguments);
                if ids.is_empty() || ids.len() > 50 {
                    return Err("Give 1 to 50 ids.".into());
                }
                let items = ids.iter().map(|id| match self.known(id) {
                    Some(item) => Ok(item),
                    None if is_song_id(id) => self.song(id),
                    None => Err(format!("{id} hasn't come up yet. Search for it first.")),
                });
                let items = items.collect::<Result<Vec<Item>, String>>()?;
                Ok(json!({ "shown": self.list(&items) }).to_string())
            }
            "song_info" => {
                let id = match text("id") {
                    Some(id) => id.to_string(),
                    None => ask(|app| app.playing_id())?.ok_or("Nothing is playing.")?,
                };
                let item = match ask({
                    let id = id.clone();
                    move |app| app.player.borrow().queue.current().filter(|i| i.video_id.as_ref() == Some(&id)).cloned()
                })? {
                    Some(playing) => playing,
                    None => self.song(&id)?,
                };
                let (artist, seconds) = crate::credits(&item);
                tonearm_core::vocals::prefetch(&self.client, &id, &item.title, &artist, seconds);
                analyse(std::slice::from_ref(&id), true)?;
                let credits = self.client.credits(&id).unwrap_or_default();
                let since = Instant::now();
                let mut found = library::analysis(&id);
                while found.is_none() && since.elapsed() < ANALYSIS_WAIT {
                    std::thread::sleep(Duration::from_millis(500));
                    found = library::analysis(&id);
                }
                // Its lyrics say where it is sung.
                while tonearm_core::vocals::sung(&id).is_none() && since.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Ok(json!({
                    "song": self.list(std::slice::from_ref(&item)).pop(),
                    "sound": found.as_ref().map(|a| sound_of(&item, &id, a)),
                    "sound_missing_because": found.is_none().then_some("Tonearm hasn't finished analysing it. Try again in a minute."),
                    "credits": credits.into_iter().map(|(role, names)| (role, json!(names))).collect::<Map<_, _>>(),
                })
                .to_string())
            }
            "get_queue" => {
                let (items, more) = ask(|app| {
                    let player = app.player.borrow();
                    let ahead = player.queue.items().iter().skip(player.queue.index());
                    let count = ahead.clone().count();
                    (ahead.take(50).cloned().collect::<Vec<Item>>(), count.saturating_sub(50))
                })?;
                let mut songs = self.list(&items);
                let now = if songs.is_empty() { Value::Null } else { songs.remove(0) };
                Ok(json!({ "current": now, "next": songs, "more_after_these": more }).to_string())
            }
            "search" => {
                let query = text("query").ok_or("Nothing to search for.")?;
                let tab = match text("type") {
                    Some("songs") => 1,
                    Some("videos") => 2,
                    Some("albums") => 3,
                    Some("artists") => 4,
                    Some("playlists") => 5,
                    _ => 0,
                };
                let page = self.client.search_in(query, tab)?;
                let items: Vec<Item> = page.shelves.into_iter().flat_map(|s| s.items).take(25).collect();
                Ok(json!({ "results": self.list(&items) }).to_string())
            }
            "list_songs" => {
                let id = text("id").ok_or("No id given.")?;
                let songs = self.inside(id)?;
                let limit = arguments["limit"].as_u64().unwrap_or(100).clamp(1, MOST_SONGS as u64) as usize;
                let shown = &songs[..songs.len().min(limit)];
                Ok(json!({ "count": songs.len(), "songs": self.list(shown) }).to_string())
            }
            "list_playlists" => {
                self.signed_in()?;
                let mut lists = vec![json!({ "title": "Liked Music", "id": "LM" })];
                lists.extend(self.client.my_playlists()?.into_iter().map(|(title, id)| json!({ "title": title, "id": id })));
                Ok(json!({ "playlists": lists }).to_string())
            }
            "listening_history" => {
                let (songs, artists) = ask(|app| {
                    let taste = app.taste.borrow();
                    (taste.recent(true, 50), taste.top_artist_names(20))
                })?;
                Ok(json!({ "recent_songs": self.list(&songs), "top_artists": artists }).to_string())
            }
            "play" => {
                let ids = ids_in(arguments);
                let mut songs = Vec::new();
                for id in &ids {
                    if is_song_id(id) || self.known(id).is_some_and(|i| i.video_id.is_some()) {
                        songs.push(self.song(id)?);
                    } else {
                        songs.extend(self.inside(id)?);
                    }
                    if songs.len() >= MOST_SONGS {
                        break;
                    }
                }
                songs.retain(|s| s.video_id.is_some() && !s.unreleased);
                if songs.is_empty() {
                    return Err("Nothing to play there.".into());
                }
                if flag("shuffle", false) {
                    songs = tonearm_core::queue::shuffled(songs);
                }
                let first = &songs[0];
                let by = first.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ");
                let song = if by.is_empty() { first.title.clone() } else { format!("{} by {by}", first.title) };
                let count = songs.len();
                // One album or playlist shows as what is playing, as its own
                // play button has it.
                let mix = flag("mix", false);
                let from = match ids.as_slice() {
                    [id] if is_song_id(id) => PlayingFrom::item(first),
                    [id] => self.known(id).as_ref().map(PlayingFrom::item).unwrap_or_else(|| PlayingFrom::keyed(&page_id(id))),
                    _ => PlayingFrom::default(),
                };
                let played = ask(move |app| {
                    let played = app.party_played(&songs[0], count);
                    let mixes = app.mixed_playlists.borrow().contains(&from.key);
                    let from = if mix && !mixes { from.with_key(crate::tonearm_connect::CONNECT_MIX_KEY) } else { from };
                    app.change_by("assistant").start_queue(songs, 0, from, false, None);
                    played
                })?;
                Ok(played.told(&song, count))
            }
            "add_to_queue" => {
                let ids = ids_in(arguments);
                if ids.len() > 50 {
                    return Err("At most 50 songs at a time.".into());
                }
                let mut songs = self.songs(&ids)?;
                let (count, next, mix) = (songs.len(), flag("next", false), flag("mix", false));
                ask(move |app| {
                    // The queue mixes from here on, the song playing too,
                    // as if it had been played with mix.
                    if mix && !app.mix_mode() {
                        let from = app.playing_from.borrow().clone();
                        app.keep_playing_from(from.with_key(crate::tonearm_connect::CONNECT_MIX_KEY));
                    }
                    if next {
                        // Each goes right after the song playing, so the last
                        // goes in first.
                        songs.reverse();
                    }
                    for song in songs {
                        if next {
                            app.play_next(song);
                        } else {
                            app.add_to_queue(song);
                        }
                    }
                })?;
                Ok(if mix { format!("Added {count} to the queue, mixing in.") } else { format!("Added {count} to the queue.") })
            }
            "remove_from_queue" => {
                let ids = ids_in(arguments);
                if ids.is_empty() || ids.len() > 50 {
                    return Err("Give 1 to 50 ids.".into());
                }
                if ask(|app| app.party_guest())? {
                    return Err("Only the Party's host can take songs out of the queue.".into());
                }
                let asked = ids.len();
                let gone = ask(move |app| {
                    let mut gone = 0;
                    for id in ids {
                        let found = {
                            let player = app.player.borrow();
                            let ahead = player.queue.items().iter().enumerate().skip(player.queue.index() + 1);
                            ahead.into_iter().find(|(_, i)| i.video_id.as_ref() == Some(&id)).map(|(at, i)| (at, i.clone()))
                        };
                        if let Some((at, item)) = found {
                            app.remove_from_queue(at, &item);
                            gone += 1;
                        }
                    }
                    gone
                })?;
                match gone {
                    0 => Err("None of those come up after the song playing.".into()),
                    n if n < asked => Ok(format!("Removed {n}. The rest don't come up after the song playing.")),
                    n => Ok(format!("Removed {n} from the queue.")),
                }
            }
            "control" => {
                let action = text("action").unwrap_or_default().to_string();
                ask(move |app| {
                    let playing = app.ui.get_playing();
                    match action.as_str() {
                        "next" | "previous" | "play" | "pause" if !app.ui.get_has_track() => return Err("Nothing is in the queue."),
                        "play" if !playing => app.toggle_play(),
                        "pause" if playing => app.toggle_play(),
                        "play" => return Ok("Already playing."),
                        "pause" => return Ok("Already paused."),
                        "next" => app.change_by("assistant").next(),
                        "previous" => app.change_by("assistant").previous(),
                        _ => return Err("The action is play, pause, next or previous."),
                    }
                    Ok("Done.")
                })?
                .map(str::to_string)
                .map_err(str::to_string)
            }
            "seek" => {
                let seconds = arguments["seconds"].as_f64().ok_or("No seconds given.")?.max(0.0) as f32;
                ask(move |app| app.seek_to(seconds))?;
                Ok("Done.".into())
            }
            "set_volume" => {
                let percent = arguments["percent"].as_f64().ok_or("No percent given.")?.clamp(0.0, 100.0) as f32;
                ask(move |app| {
                    if !app.ui.get_connect_volume() {
                        return Err("The device playing keeps its volume to itself.".to_string());
                    }
                    app.set_volume(percent / 100.0);
                    Ok(format!("Volume at {percent:.0}%."))
                })?
            }
            "play_order" => playback::play_order(arguments),
            "sleep_timer" => playback::sleep_timer(arguments),
            "set_vocals" => playback::set_vocals(arguments),
            "list_devices" => devices::list(),
            "play_on" => devices::play_on(text("device").unwrap_or_default()),
            // The hub's own, not among the tools.
            "cast_devices" => devices::cast_devices(),
            "cast_to" => devices::cast_from_hub(text("device")),
            "control_window" => crate::assistant_window::show(text("view").unwrap_or_default(), flag("open", true)),
            "like_song" => {
                self.signed_in()?;
                let liked = flag("liked", true);
                let asked = text("id").map(str::to_string);
                let named = asked.clone();
                // The song playing goes through its own heart button.
                let here = ask(move |app| {
                    let playing = app.player.borrow().queue.current().and_then(|i| i.video_id.clone());
                    let here = playing.is_some() && (named.is_none() || named == playing);
                    if here && app.ui.get_liked() != liked {
                        app.toggle_like();
                    }
                    here
                })?;
                if !here {
                    let id = asked.ok_or("Nothing is playing.")?;
                    let song = self.song(&id)?;
                    self.client.rate(&id, liked)?;
                    ask(move |app| {
                        app.lastfm_love_song(&song, liked);
                        app.sync_soon(crate::syncing::LIKED_MUSIC);
                    })?;
                }
                Ok(if liked { "Liked." } else { "Took the like back." }.into())
            }
            "create_playlist" => {
                self.signed_in()?;
                let title = text("title").ok_or("The playlist needs a title.")?.to_string();
                let ids = ids_in(arguments);
                if let Some(wrong) = ids.iter().find(|id| !is_song_id(id)) {
                    return Err(format!("{wrong} isn't a song's id."));
                }
                let id = self.client.create_described(&title, text("description").unwrap_or_default(), &[])?;
                self.client.add_many(&id, &ids, |_| {}).map_err(|e| format!("Made {title} (id {id}), but adding its songs failed: {e}"))?;
                let told = format!("Made {title} with {} songs. Its id is {id}.", ids.len());
                ask(move |app| {
                    app.toast_icon(ToastIcon::Playlist, format!("Made {title}"));
                    crate::forget_library_page();
                    if app.on_library_page() {
                        app.reload_page();
                    }
                })?;
                Ok(told)
            }
            "add_to_playlist" => {
                self.signed_in()?;
                let list = text("playlist_id").ok_or("No playlist given.")?;
                let list = list.strip_prefix("VL").unwrap_or(list).to_string();
                let ids = ids_in(arguments);
                if let Some(wrong) = ids.iter().find(|id| !is_song_id(id)) {
                    return Err(format!("{wrong} isn't a song's id."));
                }
                if ids.is_empty() {
                    return Err("No ids given.".into());
                }
                if list == "LM" {
                    return Err("Songs go into Liked Music by liking them.".into());
                }
                self.client.add_many(&list, &ids, |_| {})?;
                let count = ids.len();
                ask(move |app| {
                    app.toast_icon(ToastIcon::Playlist, if count == 1 { "Added a song to a playlist".to_string() } else { format!("Added {count} songs to a playlist") });
                    app.sync_soon(&list);
                    crate::page_keep::changed();
                    if app.is_open(&format!("VL{list}")) {
                        app.reload_page();
                    }
                })?;
                Ok(format!("Added {count}."))
            }
            "set_mix_mode" => {
                let key = page_id(text("playlist_id").ok_or("No playlist given.")?);
                let on = arguments["on"].as_bool().ok_or("Say whether it goes on or off.")?;
                if tonearm_core::dj::is_dj(&key) {
                    return Err("Tonearm Mixes always mix.".into());
                }
                if !key.starts_with("VL") {
                    return Err("Only playlists have mix mode.".into());
                }
                ask(move |app| {
                    if app.mixed_playlists.borrow().contains(&key) != on {
                        app.set_playlist_mix(key, on);
                    }
                })?;
                Ok(if on { "Mix mode is on." } else { "Mix mode is off." }.into())
            }
            "order_to_mix" => {
                let ids = ids_in(arguments);
                let mut songs = match ids.as_slice() {
                    [id] if !is_song_id(id) => self.inside(id)?,
                    _ => self.songs(&ids)?,
                };
                songs.retain(|s| s.video_id.is_some() && !s.unreleased);
                let left_out = songs.len().saturating_sub(MOST_ORDERED);
                songs.truncate(MOST_ORDERED);
                let (videos, songs): (Vec<Item>, Vec<Item>) = songs.into_iter().partition(crate::innertube::is_video);
                let (order, unknown) = tonearm_core::dj::order_to_mix(songs, flag("build_up", false));
                let missing: Vec<String> = unknown.iter().filter_map(|i| i.video_id.clone()).collect();
                analyse(&missing, false)?;
                Ok(json!({
                    "in_order": self.list(&order),
                    "not_analysed_yet": self.list(&unknown),
                    "videos_that_cant_mix": self.list(&videos),
                    "left_out_past_the_most": left_out,
                })
                .to_string())
            }
            "get_transition" => {
                let pair = self.pair(arguments)?;
                let settings = library::played_mix(&pair.ids[0], &pair.ids[1]).unwrap_or_else(|| pair.auto());
                Ok(json!({
                    "from": sound_of(&pair.from, &pair.ids[0], &pair.out),
                    "to": sound_of(&pair.to, &pair.ids[1], &pair.inn),
                    "transition": pair.about(settings),
                })
                .to_string())
            }
            "set_transition" => {
                let pair = self.pair(arguments)?;
                let [from, to] = pair.ids.clone();
                let before = library::transition(&from, &to);
                if before.is_some_and(|s| !s.assistant) && !flag("replace", false) {
                    return Err("The user made this transition by hand. Ask them before changing it, then call again with replace true.".into());
                }
                let mut settings = pair.changed(before.unwrap_or_else(|| pair.auto()), arguments)?;
                let auto = settings.preset == Preset::Auto;
                settings.assistant = !auto;
                // Auto is kept as no choice at all, as the editor does.
                ask(move |app| app.keep_assistants_mix(&from, &to, (!auto).then_some(settings)))??;
                Ok(json!({ "saved": pair.about(settings) }).to_string())
            }
            "preview_transition" => {
                let pair = self.pair(arguments)?;
                let told = format!("Playing the transition from {} into {}.", pair.from.title, pair.to.title);
                let auto = arguments["auto"].as_bool().unwrap_or(false);
                ask(move |app| app.hear_mix_as(pair.from, pair.to, auto))?;
                Ok(told)
            }
            _ => Err("This Tonearm doesn't have that tool. Updating it may help.".into()),
        }
    }
}

// --------------------------------------------------------------- setting up

/// The copy assistants run.
fn copy_path() -> Option<PathBuf> {
    Some(store::data_dir()?.join("assistants").join("tonearm-mcp.exe"))
}

/// Makes the copy, or brings it up to date with this Tonearm. One still
/// running is moved aside, and deleted the next time round.
fn refresh_copy() -> Result<PathBuf, String> {
    let path = copy_path().ok_or("No data folder")?;
    let mine = std::env::current_exe().map_err(|e| e.to_string())?;
    let aside = path.with_extension("old");
    let _ = std::fs::remove_file(&aside);
    let stamp = |p: &Path| std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    // Copying keeps a file's date.
    if stamp(&path).is_some() && stamp(&path) == stamp(&mine) {
        return Ok(path);
    }
    std::fs::create_dir_all(path.parent().ok_or("No data folder")?).map_err(|e| e.to_string())?;
    let new = path.with_extension("new");
    std::fs::copy(&mine, &new).map_err(|e| e.to_string())?;
    if path.exists() && std::fs::remove_file(&path).is_err() {
        // Two copies running, one already aside: the old one serves on.
        if std::fs::rename(&path, &aside).is_err() {
            let _ = std::fs::remove_file(&new);
            return Ok(path);
        }
    }
    std::fs::rename(&new, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Tonearm's entry for an assistant's `mcpServers`.
fn entry(path: &Path) -> Value {
    json!({ "command": path.to_string_lossy(), "args": ["--mcp"] })
}

/// Claude Desktop's settings, with Tonearm among its servers and the rest
/// as it was.
fn with_tonearm(config: &str, path: &Path) -> Result<String, String> {
    let broken = || "Claude Desktop's settings file can't be read, so it was left alone.".to_string();
    let text = config.trim_start_matches('\u{feff}').trim();
    let mut config: Value = if text.is_empty() { json!({}) } else { serde_json::from_str(text).map_err(|_| broken())? };
    let servers = config.as_object_mut().ok_or_else(broken)?.entry("mcpServers").or_insert_with(|| json!({}));
    servers.as_object_mut().ok_or_else(broken)?.insert("tonearm".into(), entry(path));
    serde_json::to_string_pretty(&config).map_err(|e| e.to_string())
}

fn add_to_claude_desktop() -> Result<(), String> {
    let path = refresh_copy()?;
    let folder = dirs::config_dir().ok_or("No settings folder")?.join("Claude");
    if !folder.is_dir() {
        return Err("Claude Desktop isn't installed. Install it, open it once, then try again.".into());
    }
    let file = folder.join("claude_desktop_config.json");
    let before = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("Claude Desktop's settings file can't be read: {e}")),
    };
    let after = with_tonearm(&before, &path)?;
    // Written beside it and moved over it, so it is never left half done.
    let partial = file.with_extension("json.tonearm");
    std::fs::write(&partial, after).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, &file).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        e.to_string()
    })
}

impl App {
    /// Opens the connection as the app starts, if the setting is on.
    pub(crate) fn assistants_begin(self: &Rc<Self>) {
        let on = is_on();
        self.ui.set_assistants_on(on);
        if on {
            self.assistants_open();
        }
    }

    fn assistants_open(self: &Rc<Self>) {
        match Link::open(self.client.clone()) {
            Ok(link) => *self.assistants.borrow_mut() = Some(link),
            Err(message) => self.toast_problem(format!("AI assistants can't connect: {message}")),
        }
        self.disk.run(|| {
            if let Err(e) = refresh_copy() {
                eprintln!("copying Tonearm for AI assistants: {e}");
            }
        });
    }

    pub(crate) fn set_assistants(self: &Rc<Self>, on: bool) {
        // Saved at once: the assistant's copy reads it with every call. The
        // account's other devices follow at the next sync.
        tonearm_core::settings::set_assistants_on(on);
        self.sync_settings_soon();
        self.assistants_follow();
    }

    /// The assistants connected to the account through the cloud, for the
    /// page's list. None signed out.
    pub(crate) fn assistants_list(self: &Rc<Self>) {
        if tonearm_core::account::current().is_none() {
            self.show_assistants(Vec::new());
            return;
        }
        self.api.run(|| {
            let list = tonearm_core::account::assistants();
            on_ui(move |app| match list {
                Ok(list) => app.show_assistants(list),
                Err(message) => app.toast_problem(message),
            });
        });
    }

    fn show_assistants(&self, list: Vec<tonearm_core::account::ConnectedAssistant>) {
        use slint::{ModelRc, VecModel};
        use tonearm_core::words::ago;
        *self.assistants_connected.borrow_mut() = list.iter().map(|a| a.id.clone()).collect();
        let rows: Vec<crate::ConnectedAssistant> = list
            .into_iter()
            .map(|a| crate::ConnectedAssistant {
                name: a.name.into(),
                about: format!("Connected {} • last used {}", ago(a.created), ago(a.last_used)).into(),
            })
            .collect();
        self.ui.set_assistants_connected(ModelRc::new(VecModel::from(rows)));
    }

    /// Disconnect: the assistant at `index` in the list has to sign in again.
    pub(crate) fn assistants_disconnect(self: &Rc<Self>, index: usize) {
        let Some(id) = self.assistants_connected.borrow().get(index).cloned() else { return };
        self.api.run(move || {
            let result = tonearm_core::account::disconnect_assistant(&id);
            on_ui(move |app| {
                match result {
                    Ok(()) => app.toast("Disconnected"),
                    Err(message) => app.toast_problem(message),
                }
                app.assistants_list();
            });
        });
    }

    /// The switch changed, here or through a sync: the local connection
    /// opens or closes to match.
    pub(crate) fn assistants_follow(self: &Rc<Self>) {
        let on = is_on();
        self.ui.set_assistants_on(on);
        if on == self.assistants.borrow().is_some() {
            return;
        }
        self.assistants.borrow_mut().take();
        if on {
            self.assistants_open();
        }
    }

    /// The page's buttons: 0 adds Tonearm to Claude Desktop, 1 copies Claude
    /// Code's command, 2 copies the setup other apps take, 3 copies the
    /// cloud connector's address.
    pub(crate) fn assistants_set_up(self: &Rc<Self>, which: i32) {
        self.disk.run(move || {
            let result = match which {
                0 => add_to_claude_desktop().map(|_| (ToastIcon::Done, "Added to Claude Desktop. Quit Claude and open it again to use it.")),
                3 => match crate::party::copy_text(&format!("{}/mcp", tonearm_core::account::server())) {
                    true => Ok((ToastIcon::Link, "Address copied. Add it as a custom connector in Claude.")),
                    false => Err("Could not copy it".into()),
                },
                _ => refresh_copy().and_then(|path| {
                    let text = if which == 1 {
                        format!("claude mcp add --scope user tonearm -- \"{}\" --mcp", path.display())
                    } else {
                        serde_json::to_string_pretty(&json!({ "mcpServers": { "tonearm": entry(&path) } })).unwrap_or_default()
                    };
                    match crate::party::copy_text(&text) {
                        true if which == 1 => Ok((ToastIcon::Link, "Command copied. Paste it into a terminal.")),
                        true => Ok((ToastIcon::Link, "Setup copied. Paste it into the app's MCP settings.")),
                        false => Err("Could not copy it".into()),
                    }
                }),
            };
            on_ui(move |app| match result {
                Ok((icon, message)) => app.toast_icon(icon, message),
                Err(message) => app.toast_problem(message),
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(line: &str) -> Option<Value> {
        answer(line, |name, arguments| match name {
            "seek" => Ok(Reply { text: format!("at {}", arguments["seconds"]), card: Value::Null }),
            "now_playing" => Ok(Reply { text: "a song".into(), card: json!({ "kind": "player" }) }),
            _ => Err("no".into()),
        })
    }

    #[test]
    fn speaks_mcp() {
        let hello = told(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#).unwrap();
        assert_eq!(hello["id"], 0);
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        // A version not known gets the newest that is.
        let newer = told(r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"2099-01-01"}}"#).unwrap();
        assert_eq!(newer["result"]["protocolVersion"], VERSIONS[0]);
        assert!(told(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert_eq!(told(r#"{"jsonrpc":"2.0","id":1,"method":"prompts/list"}"#).unwrap()["error"]["code"], -32601);
        assert_eq!(told("nonsense").unwrap()["error"]["code"], -32700);
    }

    #[test]
    fn calls_tools() {
        let call = |name: &str| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": { "seconds": 5 } } }).to_string();
        let done = told(&call("seek")).unwrap();
        assert_eq!(done["result"]["content"][0]["text"], "at 5");
        assert_eq!(done["result"]["isError"], false);
        assert_eq!(told(&call("play")).unwrap()["result"]["isError"], true);
        assert_eq!(told(&call("delete_everything")).unwrap()["error"]["code"], -32602);
    }

    #[test]
    fn answers_have_cards() {
        let done = told(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"now_playing"}}"#).unwrap();
        assert_eq!(done["result"]["content"][0]["text"], "a song");
        assert_eq!(done["result"]["_meta"][CARD]["kind"], "player");
        let page = told(&json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": { "uri": CARD_PAGE } }).to_string()).unwrap();
        assert_eq!(page["result"]["contents"][0]["mimeType"], CARD_TYPE);
        let tools = tools();
        let named = |name: &str| tools.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap().clone();
        assert!(WITH_CARD.iter().all(|name| named(name)["_meta"]["ui"].is_object()));
        assert_eq!(named("card_player")["_meta"]["ui"]["visibility"], json!(["app"]));
        assert!(named("search")["_meta"].is_null());
    }

    #[test]
    fn only_the_key_gets_an_answer() {
        let try_with = |key: &str| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            writeln!(stream, "{}", json!({ "key": key, "tool": "seek", "arguments": {} })).unwrap();
            take_call(listener.accept().unwrap().0, "right", |tool, _| Ok(Reply { text: tool.to_string(), card: Value::Null }));
            let mut reply = String::new();
            let _ = stream.read_to_string(&mut reply);
            reply
        };
        assert_eq!(try_with("right").trim(), r#"{"ok":"seek"}"#);
        assert_eq!(try_with("wrong"), "");
        assert_ne!(random_key(), random_key());
        assert_eq!(random_key().len(), 64);
    }

    #[test]
    fn claude_desktops_other_settings_stay() {
        let path = Path::new("C:\\a b\\tonearm-mcp.exe");
        let after = with_tonearm(r#"{"theme":"dark","mcpServers":{"files":{"command":"x"}}}"#, path).unwrap();
        let after: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(after["theme"], "dark");
        assert_eq!(after["mcpServers"]["files"]["command"], "x");
        assert_eq!(after["mcpServers"]["tonearm"]["command"], "C:\\a b\\tonearm-mcp.exe");
        assert!(with_tonearm("", path).is_ok());
        assert!(with_tonearm("{ broken", path).is_err());
        assert!(with_tonearm("[]", path).is_err());
    }

    /// The cloud server answers from `server/src/assistant-tools.json`.
    /// `TONEARM_WRITE_TOOLS=1 cargo test` writes it afresh after a change.
    #[test]
    fn cloud_tool_list_is_current() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("server/src/assistant-tools.json");
        let now = serde_json::to_string_pretty(&cloud_description()).unwrap() + "\n";
        if std::env::var("TONEARM_WRITE_TOOLS").is_ok() {
            std::fs::write(&path, &now).unwrap();
        }
        let kept = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(kept == now, "server/src/assistant-tools.json is out of date: run with TONEARM_WRITE_TOOLS=1");
        // The one difference from the local list: no player card.
        let cloud = cloud_description();
        let local = tools();
        let names = |list: &Value| list.as_array().unwrap().iter().map(|t| t["name"].clone()).collect::<Vec<_>>();
        assert_eq!(names(&cloud["tools"]), names(&local));
        for (cloud, local) in cloud["tools"].as_array().unwrap().iter().zip(local.as_array().unwrap()) {
            match cloud["name"].as_str().unwrap() {
                "now_playing" | "play" => {
                    assert!(cloud["_meta"].is_null());
                    let mut local = local.clone();
                    local.as_object_mut().unwrap().remove("_meta");
                    assert_eq!(cloud, &local);
                }
                _ => assert_eq!(cloud, local),
            }
        }
    }

    #[test]
    fn tells_songs_from_lists() {
        assert!(is_song_id("dQw4w9WgXcQ"));
        assert!(!is_song_id("LM"));
        assert!(!is_song_id("MPREb_w9O5IyxSH3V"));
        assert_eq!(page_id("LM"), "VLLM");
        assert_eq!(page_id("PLabc"), "VLPLabc");
        assert_eq!(page_id("VLPLabc"), "VLPLabc");
        assert_eq!(page_id("MPREb_x"), "MPREb_x");
    }
}
