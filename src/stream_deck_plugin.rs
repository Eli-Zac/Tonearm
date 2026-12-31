//! The copy of Tonearm the Stream Deck app runs as its plugin, with no
//! window. It talks to the Stream Deck app over a web socket
//! (docs.elgato.com/streamdeck/sdk) and to the open Tonearm over a
//! `LocalLink` (`stream_deck`), and draws the keys itself
//! (`stream_deck_keys`).

use crate::local_link::LocalLink;
use crate::stream_deck::{is_on, APP, COPY_OF, ID, LINK};
use crate::stream_deck_keys::{self as keys, Cover, Face, SIZE};
use crate::{images, store};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// How long a key is down before it counts as held.
const HOLD: Duration = Duration::from_millis(500);
/// How far a held Next or Previous jumps, each `HOLD`, in seconds.
const JUMP: f64 = 10.0;
/// How long the Stream Deck app is listened to before looking at the rest.
const READ_WAIT: Duration = Duration::from_millis(40);
/// How often to look for Tonearm while it isn't open.
const LOOK: Duration = Duration::from_millis(1500);
/// A press that opened Tonearm still counts this long.
const OPENING: Duration = Duration::from_secs(60);
/// How often Play this keys ask for their list's cover today.
const LISTS: Duration = Duration::from_secs(60 * 60);
const MOST_COVERS: usize = 100;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Now,
    Next,
    Previous,
    Like,
    List,
}

/// Every key: its id after the plugin's, its name and its tooltip.
pub const ACTIONS: [(Action, &str, &str, &str); 5] = [
    (Action::Now, "now", "Now playing", "Shows the song, and plays or pauses it. Hold to open Tonearm."),
    (Action::Next, "next", "Next", "Skips to the next song. Hold to jump ahead 10 seconds."),
    (Action::Previous, "previous", "Previous", "Goes to the previous song. Hold to jump back 10 seconds."),
    (Action::Like, "like", "Like", "Likes the song, or takes the like back."),
    (Action::List, "list", "Play this", "Plays a playlist or Tonearm Mix. Hold to shuffle it."),
];

/// How the Stream Deck app starts a plugin.
#[derive(Debug, PartialEq)]
pub struct Launch {
    port: u16,
    id: String,
    register: String,
}

impl Launch {
    /// What this copy was started with, when it was the Stream Deck app that
    /// started it.
    pub fn asked() -> Option<Launch> {
        Launch::from(&std::env::args().collect::<Vec<_>>())
    }

    fn from(args: &[String]) -> Option<Launch> {
        let after = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1));
        Some(Launch {
            port: after("-port")?.parse().ok()?,
            id: after("-pluginUUID")?.clone(),
            register: after("-registerEvent")?.clone(),
        })
    }
}

/// What the other threads bring in.
enum Event {
    Connected(TcpStream),
    Lost,
    Said(Value),
    Cover(String, Cover),
}

/// A key on the deck.
struct Key {
    action: Action,
    /// What a Play this key plays: its `id`, `title` and `cover`.
    chosen: Value,
    /// Since when it is down, or was last counted as held.
    down: Option<Instant>,
    held: bool,
    face: Option<Face>,
}

struct Plugin {
    deck: WebSocket<TcpStream>,
    events: mpsc::Receiver<Event>,
    send: mpsc::Sender<Event>,
    http: ureq::Agent,
    /// The open Tonearm.
    app: Option<TcpStream>,
    /// What it plays.
    now: Value,
    /// By the context the Stream Deck app gives each.
    keys: HashMap<String, Key>,
    /// By link. None while one is fetched, and Some(None) when there is no
    /// getting it.
    covers: HashMap<String, Option<Cover>>,
    /// What a press asked for that is waiting for Tonearm to open.
    waiting: Option<(Instant, Value)>,
    /// The settings page waiting for the lists: its key's action and context.
    choosing: Option<(String, String)>,
    listed: Option<Instant>,
}

/// Runs until the Stream Deck app closes the connection.
pub fn run(launch: Launch) {
    store::always_read_fresh();
    let Ok(stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, launch.port)) else { return };
    let _ = stream.set_nodelay(true);
    let Ok((deck, _)) = tungstenite::client(format!("ws://127.0.0.1:{}", launch.port), stream) else { return };
    let _ = deck.get_ref().set_read_timeout(Some(READ_WAIT));
    let (send, events) = mpsc::channel();
    let to_app = send.clone();
    std::thread::spawn(move || stay_connected(&to_app));
    let mut plugin = Plugin {
        deck,
        events,
        send,
        http: crate::innertube::agent(Duration::from_secs(6)),
        app: None,
        now: Value::Null,
        keys: HashMap::new(),
        covers: HashMap::new(),
        waiting: None,
        choosing: None,
        listed: None,
    };
    plugin.say(json!({ "event": launch.register, "uuid": launch.id }));
    while plugin.turn() {}
}

/// Connects to Tonearm whenever it is open, and passes on what it says.
fn stay_connected(send: &mpsc::Sender<Event>) {
    let folder = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf()));
    // Read now, as the files may be a newer copy's later on.
    let copy_of = folder.and_then(|folder| std::fs::read_to_string(folder.join(COPY_OF)).ok());
    loop {
        if let Some((stream, key)) = LocalLink::connect(LINK) {
            let hello = json!({ "key": key, "copy_of": copy_of });
            if let (Ok(mut out), Ok(_)) = (stream.try_clone(), writeln!(&stream, "{hello}")) {
                let _ = out.flush();
                if send.send(Event::Connected(out)).is_err() {
                    return;
                }
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let Ok(said) = serde_json::from_str(&line) else { continue };
                    let _ = send.send(Event::Said(said));
                }
                let _ = send.send(Event::Lost);
            }
        }
        std::thread::sleep(LOOK);
    }
}

impl Plugin {
    /// Listens a moment, then does what is due. False once the Stream Deck
    /// app is gone, or a newer copy is to take over.
    fn turn(&mut self) -> bool {
        match self.deck.read() {
            Ok(Message::Text(text)) => {
                if let Ok(told) = serde_json::from_str(&text) {
                    self.heard(&told);
                }
            }
            Ok(Message::Close(_)) => return false,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return false,
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Connected(app) => {
                    self.app = Some(app);
                    self.listed = None;
                    if let Some((_, asked)) = self.waiting.take().filter(|(since, _)| since.elapsed() < OPENING) {
                        self.ask(&asked);
                    }
                }
                Event::Lost => {
                    self.app = None;
                    self.now = Value::Null;
                }
                Event::Said(said) if said["restart"] == true => return false,
                Event::Said(mut said) => {
                    if !said["now"].is_null() {
                        self.now = said["now"].take();
                    } else if said["lists"].is_array() {
                        self.lists_came(&said["lists"]);
                    }
                }
                Event::Cover(link, cover) => {
                    self.covers.insert(link, Some(cover));
                }
            }
        }
        self.holds();
        let lists_due = self.listed.is_none_or(|at| at.elapsed() > LISTS);
        if lists_due && self.app.is_some() && self.keys.values().any(|key| key.chosen["id"].is_string()) {
            self.ask_lists();
        }
        self.draw();
        true
    }

    fn say(&mut self, message: Value) {
        // One that didn't go shows as the next read failing.
        let _ = self.deck.send(Message::text(message.to_string()));
    }

    /// Asks Tonearm for something. False when it isn't open.
    fn ask(&mut self, asked: &Value) -> bool {
        self.app.as_mut().is_some_and(|app| writeln!(app, "{asked}").is_ok())
    }

    fn ask_lists(&mut self) {
        self.listed = Some(Instant::now());
        self.ask(&json!({ "do": "lists" }));
    }

    /// What the Stream Deck app says.
    fn heard(&mut self, told: &Value) {
        let context = told["context"].as_str().unwrap_or_default().to_string();
        match told["event"].as_str().unwrap_or_default() {
            "willAppear" => {
                let id = told["action"].as_str().and_then(|id| id.strip_prefix(ID)?.strip_prefix('.'));
                if let Some((action, ..)) = ACTIONS.iter().find(|(_, own, ..)| id == Some(own)) {
                    let key = Key { action: *action, chosen: told["payload"]["settings"].clone(), down: None, held: false, face: None };
                    self.keys.insert(context, key);
                }
            }
            "willDisappear" => {
                self.keys.remove(&context);
            }
            "didReceiveSettings" => {
                if let Some(key) = self.keys.get_mut(&context) {
                    key.chosen = told["payload"]["settings"].clone();
                }
            }
            "keyDown" => {
                let Some(key) = self.keys.get_mut(&context) else { return };
                if key.action == Action::Like {
                    // It has no hold, so there is nothing to wait for.
                    self.press(&context);
                } else {
                    (key.down, key.held) = (Some(Instant::now()), false);
                }
            }
            "keyUp" => {
                let Some(key) = self.keys.get_mut(&context) else { return };
                if key.down.take().is_some() && !key.held {
                    self.press(&context);
                }
            }
            // The page to choose a list on opened, and asks for them.
            "sendToPlugin" => {
                if self.app.is_some() {
                    self.choosing = Some((told["action"].as_str().unwrap_or_default().to_string(), context));
                    self.ask_lists();
                } else {
                    self.say(json!({ "event": "sendToPropertyInspector", "action": told["action"], "context": context, "payload": { "closed": true } }));
                }
            }
            // The deck may have come back with its keys blank.
            "deviceDidConnect" | "systemDidWakeUp" => self.keys.values_mut().for_each(|key| key.face = None),
            _ => {}
        }
    }

    /// The lists there are to play: for the page they are chosen on, and for
    /// the keys, whose list may have another name or cover today.
    fn lists_came(&mut self, lists: &Value) {
        if let Some((action, context)) = self.choosing.take() {
            self.say(json!({ "event": "sendToPropertyInspector", "action": action, "context": context, "payload": { "groups": lists } }));
        }
        let all: Vec<&Value> = lists.as_array().into_iter().flatten().filter_map(|group| group["lists"].as_array()).flatten().collect();
        let mut changed = Vec::new();
        for (context, key) in &mut self.keys {
            let Some(list) = all.iter().find(|list| key.chosen["id"].is_string() && list["id"] == key.chosen["id"]) else { continue };
            if key.chosen != **list {
                key.chosen = (*list).clone();
                changed.push((context.clone(), key.chosen.clone()));
            }
        }
        for (context, chosen) in changed {
            self.say(json!({ "event": "setSettings", "context": context, "payload": chosen }));
        }
    }

    /// Does what is due for keys held down.
    fn holds(&mut self) {
        let mut due = Vec::new();
        for (context, key) in &mut self.keys {
            if !key.down.is_some_and(|since| since.elapsed() >= HOLD) {
                continue;
            }
            // Next and Previous go on jumping; the rest act once.
            if matches!(key.action, Action::Next | Action::Previous) {
                key.down = Some(Instant::now());
            } else if key.held {
                continue;
            }
            key.held = true;
            due.push((context.clone(), key.action, key.chosen.clone()));
        }
        for (context, action, chosen) in due {
            let asked = match action {
                Action::Now => json!({ "do": "show" }),
                Action::Next => json!({ "do": "jump", "seconds": JUMP }),
                Action::Previous => json!({ "do": "jump", "seconds": -JUMP }),
                Action::List => play(&chosen, true),
                Action::Like => continue,
            };
            self.carry_out(&context, &asked);
        }
    }

    fn press(&mut self, context: &str) {
        let Some(key) = self.keys.get(context) else { return };
        let asked = match key.action {
            Action::Now => json!({ "do": "toggle" }),
            Action::Next => json!({ "do": "next" }),
            Action::Previous => json!({ "do": "previous" }),
            Action::Like => json!({ "do": "like" }),
            Action::List => play(&key.chosen, false),
        };
        self.carry_out(context, &asked);
    }

    /// Asks Tonearm for what a key does, opening it when it is closed. The
    /// key shows a warning sign when it can't.
    fn carry_out(&mut self, context: &str, asked: &Value) {
        let doing = asked["do"].as_str().unwrap_or_default();
        let done = if asked.is_null() {
            false
        } else if self.app.is_some() {
            let needs_song = !matches!(doing, "show" | "play");
            (!needs_song || self.now["song"].is_string()) && self.ask(asked)
        } else {
            // Opened with the window in front, so there is nothing to show.
            // A skip or a like was for a song that isn't there.
            if matches!(doing, "toggle" | "play") {
                self.waiting = Some((Instant::now(), asked.clone()));
            }
            is_on() && open_tonearm()
        };
        if !done {
            self.say(json!({ "event": "showAlert", "context": context }));
        }
    }

    /// Draws the keys that look different now.
    fn draw(&mut self) {
        let covers = ["cover", "next", "previous"].map(|name| self.now[name].as_str().unwrap_or_default().to_string());
        if self.covers.len() > MOST_COVERS {
            self.covers.clear();
        }
        let [cover, next, previous] = covers.map(|link| self.cover(&link));
        let song = self.now["song"].as_str().map(str::to_string);
        let mut drawn = Vec::new();
        for context in self.keys.keys().cloned().collect::<Vec<_>>() {
            let (action, chosen) = (self.keys[&context].action, self.keys[&context].chosen.clone());
            // While a cover is on its way the key stays as it was.
            let face = match (action, &song) {
                (Action::Now, None) => Some(Face::Logo),
                (Action::Now, Some(title)) => cover.clone().map(|cover| Face::Now {
                    cover,
                    title: title.clone(),
                    place: self.now["place"].as_u64().unwrap_or(0) as u8,
                    playing: self.now["playing"] == true,
                }),
                (Action::Next, _) => next.clone().map(|cover| Face::Skip { forward: true, cover, faded: song.is_none() }),
                (Action::Previous, _) => previous.clone().map(|cover| Face::Skip { forward: false, cover, faded: song.is_none() }),
                (Action::Like, _) => Some(Face::Like { liked: self.now["liked"] == true, faded: song.is_none() }),
                (Action::List, _) => match chosen["id"].as_str() {
                    None => Some(Face::Choose),
                    Some(id) => self.cover(chosen["cover"].as_str().unwrap_or_default()).map(|cover| Face::List {
                        cover,
                        title: chosen["title"].as_str().unwrap_or_default().to_string(),
                        playing: self.now["playing"] == true && self.now["from"] == id,
                    }),
                },
            };
            let Some(key) = self.keys.get_mut(&context) else { continue };
            if face.is_some() && key.face != face {
                drawn.extend(face.as_ref().and_then(Face::draw).map(|png| (context, png)));
                key.face = face;
            }
        }
        for (context, png) in drawn {
            self.say(json!({ "event": "setImage", "context": context, "payload": { "image": keys::link_to(&png), "target": 0 } }));
        }
    }

    /// A cover, fetched the first time it is asked for. None until it comes;
    /// Some(None) when there is none.
    fn cover(&mut self, link: &str) -> Option<Cover> {
        if link.is_empty() {
            return Some(None);
        }
        if let Some(known) = self.covers.get(link) {
            return known.clone();
        }
        self.covers.insert(link.to_string(), None);
        let (http, link, send) = (self.http.clone(), link.to_string(), self.send.clone());
        std::thread::spawn(move || {
            let cover = images::fetch(&http, &link, SIZE).and_then(|pixels| keys::cover(&pixels));
            let _ = send.send(Event::Cover(link, cover));
        });
        None
    }
}

/// What a Play this key asks for. Null with nothing chosen.
fn play(chosen: &Value, shuffle: bool) -> Value {
    if !chosen["id"].is_string() {
        return Value::Null;
    }
    json!({ "do": "play", "id": chosen["id"], "title": chosen["title"], "cover": chosen["cover"], "shuffle": shuffle })
}

/// Opens Tonearm. Through Explorer on Windows, or it would close with the
/// Stream Deck app.
fn open_tonearm() -> bool {
    let Some(app) = store::load(APP).filter(|app| std::path::Path::new(app).is_file()) else { return false };
    let mut open = if cfg!(windows) { std::process::Command::new("explorer.exe") } else { std::process::Command::new(&app) };
    if cfg!(windows) {
        open.arg(&app);
    }
    open.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_stream_deck_app() {
        let args = |text: &str| text.split(' ').map(str::to_string).collect::<Vec<_>>();
        let launch = Launch::from(&args("a.exe -port 28196 -pluginUUID ABC -registerEvent registerPlugin -info {}"));
        assert_eq!(launch, Some(Launch { port: 28196, id: "ABC".into(), register: "registerPlugin".into() }));
        assert_eq!(Launch::from(&args("tonearm.exe tonearm://party/K7Q-M4P")), None);
    }

    #[test]
    fn plays_only_what_is_chosen() {
        assert!(play(&json!({}), false).is_null());
        assert_eq!(play(&json!({ "id": "VLLM", "title": "Liked Music" }), true)["shuffle"], true);
    }
}
