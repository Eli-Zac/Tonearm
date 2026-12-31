//! The copy of Tonearm the Stream Deck app runs as its plugin, with no
//! window. It talks to the Stream Deck app over a web socket
//! (docs.elgato.com/streamdeck/sdk) and to the open Tonearm over a
//! `LocalLink` (`stream_deck`), and draws the keys itself
//! (`stream_deck_keys`).

use crate::local_link::LocalLink;
use crate::stream_deck::{is_on, APP, COPY_OF, ID, LINK};
use crate::stream_deck_keys::{self as keys, Cover, Face, Moving, SIZE};
use crate::{images, store};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tonearm_core::dj::live;
use tungstenite::{Message, WebSocket};

/// How long a key is down before it counts as held.
const HOLD: Duration = Duration::from_millis(500);
/// How far a held Next or Previous jumps, each `HOLD`, in seconds.
const JUMP: f64 = 10.0;
/// How far a volume key goes, in percent, and how often while held.
const LOUDER: i32 = 5;
const GOING_ON: Duration = Duration::from_millis(150);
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
    Dj,
    Coming,
    Vocals,
    Louder,
    Quieter,
    Shuffle,
    Repeat,
    Device,
    Sleep,
    Show,
}

impl Action {
    /// Whether what it does is chosen for each key, on a page of its own.
    pub fn has_choice(self) -> bool {
        matches!(self, Action::List | Action::Device | Action::Sleep | Action::Show)
    }

    /// Whether holding it does something of its own.
    fn has_hold(self) -> bool {
        matches!(self, Action::Now | Action::Next | Action::Previous | Action::List | Action::Dj | Action::Louder | Action::Quieter)
    }

    /// How often it does it again while held on.
    fn goes_on(self) -> Option<Duration> {
        match self {
            Action::Next | Action::Previous => Some(HOLD),
            Action::Louder | Action::Quieter => Some(GOING_ON),
            _ => None,
        }
    }
}

/// How long a Sleep timer key sets, by the name in its settings: minutes, or
/// where it stops. The first is a new key's.
const LENGTHS: [(&str, &str); 7] =
    [("30", "30 min"), ("15", "15 min"), ("45", "45 min"), ("60", "1 hour"), ("90", "1 h 30 min"), ("song", "End of song"), ("queue", "End of queue")];

/// What a Show key opens, as `assistant_window` names it. The first is a new
/// key's.
const VIEWS: [(&str, &str, char); 8] = [
    ("lyrics", "Lyrics", keys::LYRICS),
    ("queue", "Queue", keys::QUEUE),
    ("full_screen", "Full screen", keys::EXPAND),
    ("expanded", "Expanded view", keys::EXPAND),
    ("mini_player", "Mini player", keys::GRID),
    ("now_playing", "Now playing", keys::NOW_PLAYING),
    ("devices", "Devices", keys::DEVICE),
    ("friend_activity", "Friends", keys::FRIENDS),
];

/// Every key: its id after the plugin's, its name and its tooltip.
pub const ACTIONS: [(Action, &str, &str, &str); 15] = [
    (Action::Now, "now", "Now playing", "Shows the song, and plays or pauses it. Hold to open Tonearm."),
    (Action::Next, "next", "Next", "Skips to the next song. Hold to jump ahead 10 seconds."),
    (Action::Previous, "previous", "Previous", "Goes to the previous song. Hold to jump back 10 seconds."),
    (Action::Like, "like", "Like", "Likes the song, or takes the like back."),
    (Action::List, "list", "Play this", "Plays a playlist or Tonearm Mix. Hold to shuffle it."),
    (Action::Dj, "dj", "Tonearm DJ", "Starts Tonearm DJ in your last style. Hold to pick another."),
    (Action::Coming, "coming", "Up next", "Shows the next song and how long until it comes in. Press to go to it now."),
    (Action::Vocals, "vocals", "Vocals", "Turns the singing off, and back on."),
    (Action::Louder, "louder", "Volume up", "Turns Tonearm up. Hold to keep going."),
    (Action::Quieter, "quieter", "Volume down", "Turns Tonearm down. Hold to keep going."),
    (Action::Shuffle, "shuffle", "Shuffle", "Goes from off to shuffle to smart shuffle."),
    (Action::Repeat, "repeat", "Repeat", "Goes from off to repeating the queue to repeating the song."),
    (Action::Device, "device", "Device", "Moves the music to one of your devices, and back here."),
    (Action::Sleep, "sleep", "Sleep timer", "Starts a sleep timer, and turns it off."),
    (Action::Show, "show", "Show", "Opens and closes one of Tonearm's views."),
];

/// How the Stream Deck app starts a plugin.
#[derive(Debug, PartialEq)]
pub struct Launch {
    port: u16,
    id: String,
    register: String,
    /// How many keys the Stream Deck app knows, when it says.
    keys: Option<u64>,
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
            keys: after("-info").and_then(|info| keys_known(info)),
        })
    }
}

/// How many keys the Stream Deck app has read from the manifest: the last
/// part of the version it says the plugin is (stream_deck.rs's `files`).
fn keys_known(info: &str) -> Option<u64> {
    let info: Value = serde_json::from_str(info).ok()?;
    info["plugin"]["version"].as_str()?.rsplit('.').next()?.parse().ok()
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
    /// What was chosen for it: its `id` and `title`, a list's `cover` and a
    /// device's `kind`.
    chosen: Value,
    /// Since when it is down, or was last counted as held.
    down: Option<Instant>,
    held: bool,
    face: Option<Face>,
    /// While something on it moves, and the picture its title came with.
    moving: Option<Moving>,
    since: u32,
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
    /// The settings page waiting for what there is to choose: its key's
    /// action and context.
    choosing: Option<(String, String)>,
    listed: Option<Instant>,
    /// How many pictures the moving keys have shown, and when the last came.
    frame: (u32, Instant),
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
    let known = launch.keys;
    std::thread::spawn(move || stay_connected(&to_app, known));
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
        frame: (0, Instant::now()),
    };
    plugin.say(json!({ "event": launch.register, "uuid": launch.id }));
    while plugin.turn() {}
}

/// Connects to Tonearm whenever it is open, and passes on what it says.
fn stay_connected(send: &mpsc::Sender<Event>, keys: Option<u64>) {
    let folder = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf()));
    // Read now, as the files may be a newer copy's later on.
    let copy_of = folder.and_then(|folder| std::fs::read_to_string(folder.join(COPY_OF)).ok());
    loop {
        if let Some((stream, key)) = LocalLink::connect(LINK) {
            let hello = json!({ "key": key, "copy_of": copy_of, "keys": keys });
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
                    } else if said["devices"].is_array() {
                        self.offer(&said["devices"]);
                    } else if let Some(context) = said["failed"].as_str() {
                        self.say(json!({ "event": "showAlert", "context": context }));
                    }
                }
                Event::Cover(link, cover) => {
                    self.covers.insert(link, Some(cover));
                }
            }
        }
        self.holds();
        let lists_due = self.listed.is_none_or(|at| at.elapsed() > LISTS);
        if lists_due && self.app.is_some() && self.keys.values().any(|key| key.action == Action::List && key.chosen["id"].is_string()) {
            self.ask_lists();
        }
        self.draw();
        self.move_on();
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
                    let key = Key { action: *action, chosen: told["payload"]["settings"].clone(), down: None, held: false, face: None, moving: None, since: 0 };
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
                if !key.action.has_hold() {
                    // Nothing to wait for.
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
            // A key's page opened, and asks what there is to choose.
            "sendToPlugin" => {
                self.choosing = Some((told["action"].as_str().unwrap_or_default().to_string(), context.clone()));
                let action = self.keys.get(&context).map(|key| key.action);
                let choices = |all: &mut dyn Iterator<Item = (&str, &str)>| json!([{ "name": "", "lists": all.map(|(id, title)| json!({ "id": id, "title": title })).collect::<Vec<_>>() }]);
                if action == Some(Action::Sleep) {
                    self.offer(&choices(&mut LENGTHS.into_iter()));
                } else if action == Some(Action::Show) {
                    self.offer(&choices(&mut VIEWS.into_iter().map(|(id, title, _)| (id, title))));
                } else if self.app.is_some() && action == Some(Action::Device) {
                    self.ask(&json!({ "do": "devices" }));
                } else if self.app.is_some() {
                    self.ask_lists();
                } else {
                    self.choosing = None;
                    self.say(json!({ "event": "sendToPropertyInspector", "action": told["action"], "context": context, "payload": { "closed": true } }));
                }
            }
            // The deck may have come back with its keys blank.
            "deviceDidConnect" | "systemDidWakeUp" => self.keys.values_mut().for_each(|key| key.face = None),
            _ => {}
        }
    }

    /// Sends what there is to choose to the page that asked.
    fn offer(&mut self, groups: &Value) {
        if let Some((action, context)) = self.choosing.take() {
            self.say(json!({ "event": "sendToPropertyInspector", "action": action, "context": context, "payload": { "groups": groups } }));
        }
    }

    /// The lists there are to play: for the page they are chosen on, and for
    /// the keys, whose list may have another name or cover today.
    fn lists_came(&mut self, lists: &Value) {
        self.offer(lists);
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
            // Some go on, as Next goes on jumping; the rest act once.
            match key.action.goes_on() {
                // So it counts as held again that long from now.
                Some(again) => key.down = Instant::now().checked_sub(HOLD.saturating_sub(again)),
                None if key.held => continue,
                None => {}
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
                Action::Dj => json!({ "do": "dj" }),
                Action::Louder | Action::Quieter => volume(action),
                _ => continue,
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
            Action::Dj => json!({ "do": "play", "id": live::ID, "title": live::NAME }),
            Action::Coming => json!({ "do": "next" }),
            Action::Vocals => json!({ "do": "vocals" }),
            Action::Louder | Action::Quieter => volume(key.action),
            Action::Shuffle => json!({ "do": "shuffle" }),
            Action::Repeat => json!({ "do": "repeat" }),
            Action::Device if key.chosen["title"].is_string() => json!({ "do": "device", "name": key.chosen["title"] }),
            Action::Device => Value::Null,
            Action::Sleep => json!({ "do": "sleep", "id": of(&key.chosen, &LENGTHS.map(|(id, _)| id)) }),
            Action::Show => json!({ "do": "view", "id": of(&key.chosen, &VIEWS.map(|(id, ..)| id)) }),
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
            let needs_song = matches!(doing, "toggle" | "next" | "previous" | "like" | "jump" | "vocals" | "device");
            let mut asked = asked.clone();
            // For an answer that it couldn't.
            asked["key"] = json!(context);
            (!needs_song || self.now["song"].is_string()) && self.ask(&asked)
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
            let sign = |glyph: char, word: &str, lit: bool| Some(Face::Sign { glyph, word: word.to_string(), lit });
            let told = |name: &str| self.now[name].as_str().unwrap_or_default().to_string();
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
                (Action::Dj, _) => {
                    // Its whole name would cover the record.
                    let playing = self.now["playing"] == true && self.now["from"] == live::ID;
                    self.cover(&tonearm_core::dj_cover::live()).map(|cover| Face::List { cover, title: "DJ".into(), playing })
                }
                (Action::Coming, _) => match self.now["coming"].as_str() {
                    None => sign(keys::QUEUE, if song.is_some() { "Last song" } else { "Up next" }, false),
                    Some(title) => next.clone().map(|cover| Face::Coming { cover, title: title.to_string(), left: told("left"), playing: self.now["playing"] == true }),
                },
                (Action::Vocals, _) => match self.now["vocals"].as_u64() {
                    None | Some(100) => sign(keys::VOCALS, "Vocals", false),
                    Some(0) => sign(keys::VOCALS, "No vocals", true),
                    Some(percent) => sign(keys::VOCALS, &format!("{percent}%"), true),
                },
                (Action::Louder | Action::Quieter, _) => {
                    // Tonearm closed looks as a volume that can't change.
                    Some(Face::Volume { louder: action == Action::Louder, level: self.now["volume"].as_u64().map(|level| level.min(100) as u8) })
                }
                (Action::Shuffle, _) => match told("shuffle").as_str() {
                    "on" => sign(keys::SHUFFLE, "On", true),
                    "smart" => sign(keys::SHUFFLE, "Smart", true),
                    _ => sign(keys::SHUFFLE, "Shuffle", false),
                },
                (Action::Repeat, _) => match told("repeat").as_str() {
                    "all" => sign(keys::REPEAT, "All", true),
                    "one" => sign(keys::REPEAT_ONE, "One", true),
                    _ => sign(keys::REPEAT, "Repeat", false),
                },
                (Action::Device, _) => {
                    let glyph = match chosen["kind"].as_str().unwrap_or_default() {
                        "phone" => keys::PHONE,
                        "computer" => keys::COMPUTER,
                        "TV" => keys::TV,
                        _ => keys::DEVICE,
                    };
                    let name = chosen["title"].as_str();
                    sign(glyph, name.unwrap_or("Choose"), name.is_some() && song.is_some() && self.now["on"].as_str() == name)
                }
                (Action::Sleep, _) => {
                    let id = of(&chosen, &LENGTHS.map(|(id, _)| id));
                    let length = LENGTHS.iter().find(|(own, _)| *own == id).map_or("", |(_, title)| title);
                    match told("sleep").trim_end_matches(" left") {
                        "" => sign(keys::MOON, length, false),
                        left => sign(keys::MOON, left, true),
                    }
                }
                (Action::Show, _) => {
                    let id = of(&chosen, &VIEWS.map(|(id, ..)| id));
                    let open = self.now["views"].as_array().is_some_and(|all| all.iter().any(|view| view == id));
                    VIEWS.iter().find(|(own, ..)| *own == id).and_then(|(_, title, glyph)| sign(*glyph, title, open))
                }
            };
            let Some(key) = self.keys.get_mut(&context) else { continue };
            if face.is_some() && key.face != face {
                let same = |face: &Option<Face>, was: &Option<Face>| face.as_ref().and_then(Face::title) == was.as_ref().and_then(Face::title);
                if key.moving.is_none() || !same(&face, &key.face) {
                    key.since = self.frame.0;
                }
                key.moving = face.as_ref().and_then(Face::moving);
                let png = key.moving.as_ref().map_or_else(|| face.as_ref().and_then(Face::draw), |moving| moving.frame(self.frame.0, self.frame.0.wrapping_sub(key.since)));
                drawn.extend(png.map(|png| (context, png)));
                key.face = face;
            }
        }
        self.show(drawn);
    }

    fn show(&mut self, drawn: Vec<(String, Vec<u8>)>) {
        for (context, png) in drawn {
            self.say(json!({ "event": "setImage", "context": context, "payload": { "image": keys::link_to(&png), "target": 0 } }));
        }
    }

    /// The bars and long titles, one picture on when it is time.
    fn move_on(&mut self) {
        if self.frame.1.elapsed() < keys::FRAME || self.keys.values().all(|key| key.moving.is_none()) {
            return;
        }
        self.frame = (self.frame.0.wrapping_add(1), Instant::now());
        let at = self.frame.0;
        let drawn = self.keys.iter().filter_map(|(context, key)| Some((context.clone(), key.moving.as_ref()?.frame(at, at.wrapping_sub(key.since))?))).collect();
        self.show(drawn);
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

fn volume(action: Action) -> Value {
    json!({ "do": "volume", "by": if action == Action::Louder { LOUDER } else { -LOUDER } })
}

/// The one of `all` chosen, or the first for a key nothing was chosen for.
fn of<'a>(chosen: &Value, all: &[&'a str]) -> &'a str {
    all.iter().find(|id| chosen["id"] == **id).or(all.first()).copied().unwrap_or_default()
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
        assert_eq!(launch, Some(Launch { port: 28196, id: "ABC".into(), register: "registerPlugin".into(), keys: None }));
        assert_eq!(Launch::from(&args("tonearm.exe tonearm://party/K7Q-M4P")), None);
    }

    #[test]
    fn the_keys_known_are_in_the_version() {
        assert_eq!(keys_known(r#"{"plugin":{"uuid":"app.tonearm.deck","version":"0.36.1.0"}}"#), Some(0));
        assert_eq!(keys_known(r#"{"plugin":{"version":"0.37.0.15"}}"#), Some(15));
        assert_eq!(keys_known("{}"), None);
    }

    #[test]
    fn a_new_key_has_the_first_choice() {
        let ids = VIEWS.map(|(id, ..)| id);
        assert_eq!(of(&json!({}), &ids), "lyrics");
        assert_eq!(of(&json!({ "id": "queue" }), &ids), "queue");
        // Every view is one Tonearm can open.
        assert!(ids.iter().all(|id| crate::assistant_window::names().contains(id)));
    }

    #[test]
    fn plays_only_what_is_chosen() {
        assert!(play(&json!({}), false).is_null());
        assert_eq!(play(&json!({ "id": "VLLM", "title": "Liked Music" }), true)["shuffle"], true);
    }
}
