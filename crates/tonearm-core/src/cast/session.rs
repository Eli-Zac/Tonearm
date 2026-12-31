//! One cast: opens the receiver app on the device, has it play our
//! stream, and keeps the two in step until it ends.
//!
//! Devices get Tonearm's own receiver (the page in `receiver/`) when the
//! build has its id in `TONEARM_CAST_APP`, and are told the song playing:
//! a screen shows it, and the media status carries it to a smart clock's
//! display, the Google Home app and phone notifications. Speaker groups,
//! and any device that won't open ours, get Google's Default Media
//! Receiver.
//!
//! Pause and play follow the engine, through the pipe. Volume goes to the
//! device, apart from TVs known to ignore it (LG's), where it scales the
//! stream instead. When someone pauses or changes the volume on the device
//! itself (its remote, or the Google Home app), the app hears of it.

use super::channel::{Channel, Message, CONNECTION, HEARTBEAT, MEDIA, PLATFORM, RECEIVER};
use super::stream::{Pipe, Server};
use super::Device;
use crate::lyrics::Syllable;
use serde_json::{json, Value};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Google's Default Media Receiver. It needs no registration.
const DEFAULT_APP: &str = "CC1AD845";
/// Tonearm's own receiver, when the build has its id.
const TONEARM_APP: Option<&str> = match option_env!("TONEARM_CAST_APP") {
    Some(id) if !id.is_empty() => Some(id),
    _ => None,
};
/// Where Tonearm's receiver hears about the song playing.
const TONEARM: &str = "urn:x-cast:app.tonearm";
/// A song's position this far from where the receiver's own clock puts
/// it is a seek, and the receiver is told.
const DRIFT: f32 = 1.5;
const PING_EVERY: Duration = Duration::from_secs(5);
/// No word at all from the device for this long: it has gone.
const SILENT: Duration = Duration::from_secs(20);
/// How often to ask how far the device has played.
const STATUS_EVERY: Duration = Duration::from_secs(1);
/// How long a device has to take up a volume change before the cast
/// scales the stream instead.
const VOLUME_IGNORED: Duration = Duration::from_millis(1500);
/// Device reports this soon after a volume change here are taken as echoes
/// of it, not as someone else's change.
const VOLUME_ECHO: Duration = Duration::from_millis(2000);
/// A device's word that it plays or pauses this soon after it was told to is
/// from before it did: a cast begun paused starts playing by itself first.
const PAUSE_ECHO: Duration = Duration::from_millis(2000);
/// A device that has not fetched the stream this long after being told
/// the link never will: something between is turning it away.
const UNREACHED: Duration = Duration::from_secs(12);
/// A device still holding an earlier cast of the same app answers our launch
/// with that session, then replaces it with a new one. Within this long of
/// the song being sent, and before the device has played anything, a new
/// session is that swap, and the cast moves to it.
const SWAP_WINDOW: Duration = Duration::from_secs(10);

/// How long a device has to open a receiver before it is asked again. A TV
/// waking up takes a while, and asking it anything sooner cancels the
/// receiver it is busy opening.
const SLOW: Duration = Duration::from_secs(15);
/// A device that still runs no receiver by now never will.
const NO_PLAYER: Duration = Duration::from_secs(50);

/// What happens to a cast, for the app.
#[derive(Debug)]
pub enum Event {
    /// The device has started playing the stream.
    Playing,
    /// The device's volume, from 0 to 1, as it stands now.
    Volume(f32),
    /// Paused or played on the device itself.
    Paused(bool),
    /// Skip forward or back a song, asked for on the device or a phone
    /// following the cast. Only Tonearm's own receiver passes these on.
    Next,
    Previous,
    /// The cast is over. With a reason when it did not end at our asking.
    Ended(Option<String>),
}

/// The song playing, for a receiver with a screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    /// Tells songs apart. Its video id.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The cover's link.
    pub cover: String,
    /// Seconds. Zero when unknown.
    pub duration: f32,
    /// Seconds into the song, as heard on the device.
    pub position: f32,
    pub paused: bool,
}

/// The receiver to open on a device: ours, apart from speaker groups,
/// which play Google's.
fn app_for(device: &Device) -> &'static str {
    match TONEARM_APP {
        Some(app) if !device.group => app,
        _ => DEFAULT_APP,
    }
}

/// Whether the device's volume is no use, so the cast scales the stream
/// instead. LG's TVs say their volume can be set, and even report the new
/// level back, but play on as loud as before. They don't say who made
/// them: their model is a sales code like "86UT8050PSB.AAUFLJD", where the
/// dot is LG's.
fn ignores_its_volume(device: &Device) -> bool {
    let model = device.model.to_ascii_lowercase();
    device.screen && !device.group && (model.starts_with("lg") || model.contains("webos") || model.contains('.'))
}

/// A line of synced lyrics, for a receiver with a screen.
#[derive(Clone, Debug, Default)]
pub struct LyricLine {
    /// Milliseconds into the song.
    pub start: u32,
    pub end: u32,
    pub text: String,
    /// Backing vocals sung with it.
    pub background: String,
    /// The translation on show under it, if any.
    pub translation: String,
    /// The line's own timing of each syllable, when the lyrics have it.
    /// A syllable that ends a word ends with a space.
    pub syllables: Vec<Syllable>,
    /// The same for the backing vocals.
    pub background_syllables: Vec<Syllable>,
    /// Where the singer's lines sit: 0 left, 1 right, 2 centred.
    pub align: u8,
}

/// Names a song's lyrics as they stand, translations and all, so they go
/// to the device again whenever a translation comes, goes or changes
/// language.
pub fn lyrics_key(id: &str, found: &crate::lyrics::Lyrics) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for line in &found.lines {
        line.translation.hash(&mut hasher);
    }
    format!("{id}/{}/{:x}", found.lines.len(), hasher.finish())
}

/// Cast messages stop at 64 KB. Lyrics larger than this lose their
/// syllable timing, then their translations, then their backing vocals,
/// then don't go at all.
const LYRICS_MAX: usize = 56 * 1024;

/// Syllables, small: `[start, end, text]` each.
fn timed(syllables: &[Syllable]) -> Value {
    Value::Array(syllables.iter().map(|s| json!([s.start, s.end, s.text])).collect())
}

/// The message that gives the receiver a song's lyrics.
fn lyrics_message(id: &str, lines: &[LyricLine]) -> Option<Value> {
    let none = || Value::Array(Vec::new());
    for (syllables, translations, backing) in [(true, true, true), (false, true, true), (false, false, true), (false, false, false)] {
        let lines: Vec<Value> = lines
            .iter()
            .map(|l| {
                json!({
                    "start": l.start,
                    "end": l.end,
                    "text": l.text,
                    "align": l.align,
                    "syllables": if syllables { timed(&l.syllables) } else { none() },
                    "background": if backing { l.background.as_str() } else { "" },
                    "backgroundSyllables": if syllables && backing { timed(&l.background_syllables) } else { none() },
                    "translation": if translations { l.translation.as_str() } else { "" },
                })
            })
            .collect();
        let message = json!({"type": "LYRICS", "id": id, "lines": lines});
        if message.to_string().len() <= LYRICS_MAX {
            return Some(message);
        }
    }
    None
}

/// Which parts of the receiver's screen show. A part left out of the
/// message shows, so all true is the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenParts {
    pub lyrics: bool,
    pub cover: bool,
    pub titles: bool,
    pub queue: bool,
    pub qr: bool,
    pub members: bool,
}

impl Default for ScreenParts {
    fn default() -> Self {
        ScreenParts {
            lyrics: true,
            cover: true,
            titles: true,
            queue: true,
            qr: true,
            members: true,
        }
    }
}

impl ScreenParts {
    /// The four parts Settings has switches for, as saved. The QR and the
    /// members are left on.
    pub fn from_settings() -> ScreenParts {
        use crate::settings::cast_part;
        ScreenParts {
            lyrics: cast_part("cast-lyrics"),
            cover: cast_part("cast-cover"),
            titles: cast_part("cast-titles"),
            queue: cast_part("cast-queue"),
            ..ScreenParts::default()
        }
    }
}

/// What the host of a Party picked in the Party menu for the TV: the join
/// QR code, the members and the queue. All on for each new Party, and kept
/// in memory only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TvToggles {
    pub qr: bool,
    pub members: bool,
    pub queue: bool,
}

impl Default for TvToggles {
    fn default() -> Self {
        TvToggles { qr: true, members: true, queue: true }
    }
}

impl ScreenParts {
    /// The parts to show: Settings' lyrics, cover and titles always. While
    /// hosting a Party (`party` is the host's toggles), the QR, members and
    /// queue are the Party menu's; otherwise the queue is Settings' and
    /// the rest are on (nothing shows of a Party that isn't there).
    pub fn decide(settings: ScreenParts, party: Option<TvToggles>) -> ScreenParts {
        match party {
            Some(tv) => ScreenParts { qr: tv.qr, members: tv.members, queue: tv.queue, ..settings },
            None => ScreenParts { qr: true, members: true, ..settings },
        }
    }
}

/// A song waiting in the queue, for the receiver's screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueSong {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub cover: String,
    /// The Party member who added it, when one did.
    pub added_by: Option<String>,
    pub added_by_avatar: Option<String>,
}

/// Someone in the Party, for the receiver's screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartyMember {
    pub name: String,
    pub avatar: Option<String>,
    pub host: bool,
}

/// The Party for the receiver's screen: its name, join code and QR, and who
/// is in it. The host goes first.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyScreen {
    pub name: String,
    pub code: String,
    pub link: String,
    pub qr: Option<crate::account::Qr>,
    pub members: Vec<PartyMember>,
}

impl PartyScreen {
    /// A Party by its code: the link and QR are made from it.
    pub fn new(name: &str, code: &str, members: Vec<PartyMember>) -> PartyScreen {
        PartyScreen {
            name: name.to_string(),
            code: code.trim().to_string(),
            link: crate::party::link(code),
            qr: crate::party::qr(code),
            members,
        }
    }
}

/// The receiver shows this many of the queue's next songs at most, and
/// this many members.
const QUEUE_MAX: usize = 10;
const MEMBERS_MAX: usize = 16;

fn screen_message(parts: &ScreenParts) -> Value {
    json!({"type": "SCREEN", "show": {
        "lyrics": parts.lyrics,
        "cover": parts.cover,
        "titles": parts.titles,
        "queue": parts.queue,
        "qr": parts.qr,
        "members": parts.members,
    }})
}

/// The next songs, as many as the cast message has room for.
fn queue_message(songs: &[QueueSong]) -> Value {
    let mut count = songs.len().min(QUEUE_MAX);
    loop {
        let list: Vec<Value> = songs[..count]
            .iter()
            .map(|s| {
                let mut song = json!({"id": s.id, "title": s.title, "artist": s.artist, "cover": s.cover});
                if let Some(name) = s.added_by.as_ref().filter(|n| !n.is_empty()) {
                    song["added_by"] = json!(name);
                }
                if let Some(avatar) = s.added_by_avatar.as_ref().filter(|a| !a.is_empty()) {
                    song["added_by_avatar"] = json!(avatar);
                }
                song
            })
            .collect();
        let message = json!({"type": "QUEUE", "songs": list});
        if count == 0 || message.to_string().len() <= LYRICS_MAX {
            return message;
        }
        count -= 1;
    }
}

/// The Party, or `null` for none. The QR is its size and its modules as
/// "1" and "0" characters, row by row.
fn party_message(party: Option<&PartyScreen>) -> Value {
    let Some(party) = party else {
        return json!({"type": "PARTY", "party": null});
    };
    let members: Vec<Value> = party
        .members
        .iter()
        .take(MEMBERS_MAX)
        .map(|m| {
            let mut member = json!({"name": m.name, "host": m.host});
            if let Some(avatar) = m.avatar.as_ref().filter(|a| !a.is_empty()) {
                member["avatar"] = json!(avatar);
            }
            member
        })
        .collect();
    let mut message = json!({"type": "PARTY", "party": {
        "name": party.name,
        "code": party.code,
        "link": party.link,
        "members": members,
    }});
    if let Some(qr) = party.qr.as_ref() {
        message["party"]["qr"] = json!({
            "size": qr.size,
            "dark": qr.dark.iter().map(|&d| if d { '1' } else { '0' }).collect::<String>(),
        });
    }
    message
}

/// The latest of each screen message, kept for sending again whenever the
/// receiver comes up (or comes up again, after a relaunch).
#[derive(Default)]
struct Held {
    screen: Option<Value>,
    queue: Option<Value>,
    party: Option<Value>,
}

enum Command {
    Volume(f32),
    Now(NowPlaying),
    Lyrics(Value),
    /// A screen, queue or party message, already built.
    Screen(Value),
    Stop,
}

/// A cast in progress. Dropping it ends the cast.
pub struct Session {
    tx: Sender<Command>,
    /// Closes when the cast thread is done.
    done: Receiver<()>,
    pub device: Device,
    /// Set once Tonearm's own receiver is up, which shows the song.
    shows_songs: Arc<AtomicBool>,
    held: Arc<Mutex<Held>>,
}

impl Session {
    /// Starts casting to `device`. The engine should route to `pipe`
    /// straight after. `title` and `subtitle` are what the device shows.
    pub fn start(
        device: Device,
        pipe: Arc<Pipe>,
        title: String,
        subtitle: String,
        events: impl Fn(Event) + Send + 'static,
    ) -> Session {
        let (tx, rx) = mpsc::channel();
        let (finished, done) = mpsc::channel::<()>();
        let target = device.clone();
        let shows_songs = Arc::new(AtomicBool::new(false));
        let shows = shows_songs.clone();
        let held = Arc::new(Mutex::new(Held::default()));
        let held_by_cast = held.clone();
        std::thread::Builder::new()
            .name("cast".into())
            .spawn(move || {
                let _finished = finished;
                let mut cast = Cast {
                    app: app_for(&target),
                    shows_songs: shows,
                    held: held_by_cast,
                    device: target,
                    pipe: pipe.clone(),
                    events: Box::new(events),
                    request: 0,
                };
                let result = cast.run(&rx, &title, &subtitle);
                pipe.close();
                (cast.events)(Event::Ended(result.err()));
            })
            .expect("cannot start the cast thread");
        Session {
            tx,
            done,
            device,
            shows_songs,
            held,
        }
    }

    /// Which parts of the receiver's screen show. Kept, and sent again when
    /// the receiver (re)starts, so it can be set before the cast is up.
    pub fn show(&self, parts: ScreenParts) {
        let message = screen_message(&parts);
        self.held.lock().unwrap().screen = Some(message.clone());
        self.send_screen(message);
    }

    /// The next songs, for the receiver's queue. Up to ten are sent. An
    /// empty list hides the queue there.
    pub fn queue(&self, songs: &[QueueSong]) {
        let message = queue_message(songs);
        self.held.lock().unwrap().queue = Some(message.clone());
        self.send_screen(message);
    }

    /// The Party the cast is in, or `None` when it is in none.
    pub fn party(&self, party: Option<&PartyScreen>) {
        let message = party_message(party);
        self.held.lock().unwrap().party = Some(message.clone());
        self.send_screen(message);
    }

    fn send_screen(&self, message: Value) {
        if self.shows_songs() {
            let _ = self.tx.send(Command::Screen(message));
        }
    }

    pub fn volume(&self, level: f32) {
        let _ = self.tx.send(Command::Volume(level));
    }

    /// A song's synced lyrics, by the id its `NowPlaying` has. The receiver
    /// keeps them for when that song shows. Send them again after a cast
    /// starts playing: ones sent while it was starting can be lost.
    pub fn lyrics(&self, id: &str, lines: &[LyricLine]) {
        if self.shows_songs() {
            if let Some(message) = lyrics_message(id, lines) {
                let _ = self.tx.send(Command::Lyrics(message));
            }
        }
    }

    /// Whether the device shows the song playing, so wants `now_playing`.
    pub fn shows_songs(&self) -> bool {
        self.shows_songs.load(Ordering::Relaxed)
    }

    /// The song playing now. Cheap, so call it as often as the playhead
    /// moves: the device is told only of changes.
    pub fn now_playing(&self, now: NowPlaying) {
        if self.shows_songs() {
            let _ = self.tx.send(Command::Now(now));
        }
    }

    /// Ends the cast and waits a moment for the device to be told, as
    /// when Tonearm quits.
    pub fn finish(self) {
        let _ = self.tx.send(Command::Stop);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
    }
}

/// Asking a device to open a receiver, again when it refuses or says
/// nothing: ours first, then Google's in its place.
struct Launch {
    app: &'static str,
    /// The requests that asked for `app`, the latest last.
    asked: Vec<u64>,
    asked_at: Instant,
    /// When to ask next, after a refusal.
    again_at: Option<Instant>,
    refused: u32,
    silent: u32,
}

impl Launch {
    fn new(app: &'static str, request: u64, now: Instant) -> Launch {
        Launch { app, asked: vec![request], asked_at: now, again_at: None, refused: 0, silent: 0 }
    }

    /// Whether `app` is to be asked for now, which `sent` then notes.
    fn due(&mut self, now: Instant) -> bool {
        if let Some(at) = self.again_at {
            return now >= at;
        }
        if now.duration_since(self.asked_at) < SLOW {
            return false;
        }
        self.silent += 1;
        if self.silent >= 2 {
            self.stand_in();
        }
        true
    }

    fn sent(&mut self, request: u64, now: Instant) {
        self.asked.push(request);
        self.asked_at = now;
        self.again_at = None;
    }

    /// The device refused `request`. False when it has refused them all.
    fn refused(&mut self, request: Option<u64>, now: Instant) -> bool {
        // An earlier request, cancelled by the one after it.
        if request.is_some_and(|id| id != 0 && Some(&id) != self.asked.last()) {
            return true;
        }
        self.refused += 1;
        if self.refused < 3 {
            self.again_at = Some(now + Duration::from_millis(1500));
            return true;
        }
        self.again_at = Some(now);
        self.stand_in()
    }

    /// Google's receiver from here on. False when it already was.
    fn stand_in(&mut self) -> bool {
        if self.app == DEFAULT_APP {
            return false;
        }
        self.app = DEFAULT_APP;
        self.asked.clear();
        self.refused = 0;
        self.silent = 0;
        true
    }
}

struct Cast {
    /// The receiver app opened on the device.
    app: &'static str,
    shows_songs: Arc<AtomicBool>,
    held: Arc<Mutex<Held>>,
    device: Device,
    pipe: Arc<Pipe>,
    events: Box<dyn Fn(Event) + Send>,
    request: u64,
}

impl Cast {
    fn next_request(&mut self) -> u64 {
        self.request += 1;
        self.request
    }

    fn run(&mut self, rx: &Receiver<Command>, title: &str, subtitle: &str) -> Result<(), String> {
        let name = self.device.name.clone();
        let mut channel = Channel::connect(self.device.addr).map_err(|e| {
            eprintln!("cast: {name}: {e}");
            format!("{name} is offline or can't be reached")
        })?;
        let server = Server::start(channel.local_ip, self.pipe.clone())?;
        channel.send(PLATFORM, CONNECTION, &json!({"type": "CONNECT"}))?;
        let request = self.next_request();
        channel.send(PLATFORM, RECEIVER, &json!({"type": "LAUNCH", "appId": self.app, "requestId": request}))?;
        // LG's TVs refuse ours now and then (NOT_FOUND) or take their time
        // over it, then open it.
        let mut launch = Launch::new(self.app, request, Instant::now());

        // Wait for the receiver app to come up and say where to reach it.
        // Only once the device has answered our launch: until then a status
        // can still name the session of an earlier cast, which the launch
        // is about to replace.
        let started = Instant::now();
        // The device's volume as it last reported it, to tell its own
        // changes from ours.
        let mut volume: Option<f32> = None;
        // The volume is the stream's scale, not the device's. It starts
        // full, which is how loud the device's own remote has it.
        let mut scaled = ignores_its_volume(&self.device);
        let mut answered = false;
        let (mut transport, mut session) = loop {
            if started.elapsed() > NO_PLAYER {
                return Err(format!("{name} didn't start the player"));
            }
            if let Ok(Command::Stop) = rx.try_recv() {
                return Ok(());
            }
            if launch.due(Instant::now()) {
                self.app = launch.app;
                eprintln!("cast: asking {name} for {} again after {:.1} s", self.app, started.elapsed().as_secs_f32());
                let request = self.next_request();
                channel.send(PLATFORM, RECEIVER, &json!({"type": "LAUNCH", "appId": self.app, "requestId": request}))?;
                launch.sent(request, Instant::now());
            }
            let Some(message) = channel.poll()? else { continue };
            self.ping_back(&mut channel, &message)?;
            let p = &message.payload;
            if std::env::var_os("TONEARM_CAST_DEBUG").is_some() {
                eprintln!("cast launch: {} {p}", message.namespace);
            }
            match p["type"].as_str() {
                Some("RECEIVER_STATUS") => {
                    // The slider shows the device's volume from the start.
                    if let Some(level) = p["status"]["volume"]["level"].as_f64() {
                        if volume.is_none() {
                            (self.events)(Event::Volume(if scaled { 1.0 } else { level as f32 }));
                        }
                        volume = Some(level as f32);
                    }
                    answered |= p["requestId"].as_u64().is_some_and(|id| launch.asked.contains(&id));
                    if let Some(app) = our_app(p, self.app).filter(|_| answered) {
                        break app;
                    }
                }
                Some("LAUNCH_ERROR") => {
                    let reason = p["reason"].as_str().unwrap_or("no reason");
                    eprintln!("cast: {name} refused request {} ({reason})", p["requestId"]);
                    if !launch.refused(p["requestId"].as_u64(), Instant::now()) {
                        return Err(format!("{name} couldn't start the player ({reason})"));
                    }
                }
                _ => {}
            }
        };
        channel.send(&transport, CONNECTION, &json!({"type": "CONNECT"}))?;
        self.shows_songs.store(self.app != DEFAULT_APP, Ordering::Relaxed);
        // The message that has the device play our stream, for a session.
        let load_message = |request: u64, session: &str| {
            json!({
                "type": "LOAD",
                "requestId": request,
                "sessionId": session,
                "media": {
                    "contentId": server.url,
                    "contentUrl": server.url,
                    "contentType": "audio/wav",
                    "streamType": "LIVE",
                    "metadata": {"metadataType": 3, "title": title, "artist": subtitle},
                },
                "autoplay": true,
            })
        };
        let load = self.next_request();
        channel.send(&transport, MEDIA, &load_message(load, &session))?;
        self.send_held(&mut channel, &transport)?;

        let mut media: Option<u64> = None;
        let mut playing = false;
        // The pause state the device was last told, to notice the engine's.
        let mut told_paused = false;
        let mut told_at: Option<Instant> = None;
        let mut wanted_volume: Option<f32> = None;
        let mut volume_sent = Instant::now() - Duration::from_secs(1);
        // A device that doesn't take up a level by this long after it was
        // sent moves the cast to scaling the stream.
        let mut volume_check: Option<(f32, Instant)> = None;
        // The level last asked for here.
        let mut sent_volume: Option<f32> = None;
        // When the level was last asked for here, to tell echoes from the
        // device's own changes.
        let mut asked_volume: Option<Instant> = None;
        let mut heard = Instant::now();
        let mut pinged = Instant::now();
        let mut asked = Instant::now();
        let mut loaded = Instant::now();
        // Until the device plays, the song isn't moving there.
        let mut screen = Screen {
            held: true,
            ..Screen::default()
        };
        loop {
            if !self.pipe.reached() && loaded.elapsed() > UNREACHED {
                return Err(format!(
                    "{name} couldn't reach this computer. Allow Tonearm through Windows Firewall, \
                     or set this network to private in Windows settings"
                ));
            }
            // Everything waiting is taken at once, so a dragged slider's
            // levels never queue up behind the loop's pace.
            loop {
            match rx.try_recv() {
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => {
                    let id = self.next_request();
                    let _ = channel.send(PLATFORM, RECEIVER, &json!({"type": "STOP", "sessionId": session, "requestId": id}));
                    return Ok(());
                }
                Ok(Command::Volume(level)) => {
                    let level = level.clamp(0.0, 1.0);
                    if scaled {
                        self.pipe.set_gain(gain_for(level));
                    }
                    wanted_volume = Some(level);
                    asked_volume = Some(Instant::now());
                }
                Ok(Command::Now(now)) => {
                    let lead = self.pipe.lead();
                    screen.anchor = Some((now.id.clone(), now.position + lead.as_secs_f32(), self.pipe.stream_seconds()));
                    screen.update(now, lead)
                }
                Ok(Command::Lyrics(message)) | Ok(Command::Screen(message)) => channel.send(&transport, TONEARM, &message)?,
                Err(TryRecvError::Empty) => break,
            }
            }
            if let Some(now) = screen.due() {
                let mut message = json!({
                    "type": "NOW",
                    "id": now.id,
                    "title": now.title,
                    "artist": now.artist,
                    "album": now.album,
                    "cover": now.cover,
                    "duration": now.duration,
                    "position": now.position,
                    "paused": now.paused,
                });
                if let Some((_, engine, stream)) = screen.anchor.as_ref().filter(|(id, ..)| *id == now.id) {
                    message["engine"] = json!(engine);
                    message["stream"] = json!(stream);
                }
                channel.send(&transport, TONEARM, &message)?;
            }
            // A slider dragged sends a stream of levels. The device gets
            // one every tenth of a second.
            if volume_check.is_some_and(|(_, at)| at.elapsed() > VOLUME_IGNORED) {
                let (level, _) = volume_check.take().unwrap();
                eprintln!("cast: {name} ignored a volume change, scaling the stream instead");
                scaled = true;
                self.pipe.set_gain(gain_for(level));
            }
            // The device is told the level even when it ignores it, so a
            // phone following the cast shows the same as the slider.
            if let Some(level) = wanted_volume {
                if volume_sent.elapsed() >= Duration::from_millis(100) {
                    let id = self.next_request();
                    channel.send(PLATFORM, RECEIVER, &json!({"type": "SET_VOLUME", "volume": {"level": level}, "requestId": id}))?;
                    if !scaled {
                        volume_check.get_or_insert((level, Instant::now())).0 = level;
                        volume = Some(level);
                    }
                    // A device that ignores its volume reports its own level
                    // on, unchanged: `volume` stays that, and ours is kept
                    // apart, so neither report reads as someone else's change.
                    sent_volume = Some(level);
                    wanted_volume = None;
                    volume_sent = Instant::now();
                }
            }
            if let Some(media) = media {
                let paused = self.pipe.paused();
                if paused != told_paused {
                    told_paused = paused;
                    told_at = Some(Instant::now());
                    let id = self.next_request();
                    let kind = if paused { "PAUSE" } else { "PLAY" };
                    channel.send(&transport, MEDIA, &json!({"type": kind, "mediaSessionId": media, "requestId": id}))?;
                }
                if asked.elapsed() >= STATUS_EVERY {
                    asked = Instant::now();
                    if std::env::var_os("TONEARM_CAST_DEBUG").is_some() {
                        // How far the device trails what has been made, and
                        // the stream's own clock, to see where a delay is.
                        eprintln!(
                            "cast lag: {:.2}s behind, stream at {:.1}s, paused {}",
                            self.pipe.lead().as_secs_f32(),
                            self.pipe.stream_seconds(),
                            self.pipe.paused()
                        );
                    }
                    let id = self.next_request();
                    channel.send(&transport, MEDIA, &json!({"type": "GET_STATUS", "mediaSessionId": media, "requestId": id}))?;
                }
            }
            if pinged.elapsed() >= PING_EVERY {
                pinged = Instant::now();
                channel.send(PLATFORM, HEARTBEAT, &json!({"type": "PING"}))?;
            }
            if heard.elapsed() >= SILENT {
                return Err(format!("Lost the connection to {name}"));
            }

            let Some(message) = channel.poll()? else { continue };
            heard = Instant::now();
            self.ping_back(&mut channel, &message)?;
            let p = &message.payload;
            match (message.namespace.as_str(), p["type"].as_str()) {
                (CONNECTION, Some("CLOSE")) if message.source == transport => {
                    return Err(format!("{name} stopped playing"));
                }
                (RECEIVER, Some("RECEIVER_STATUS")) => {
                    match our_app(p, self.app) {
                        Some((_, s)) if s == session => {}
                        // The device swapped the earlier cast's session for a
                        // new one as ours started. Carry on in the new one:
                        // the song goes to it again.
                        Some((new_transport, new_session)) if !playing && loaded.elapsed() < SWAP_WINDOW => {
                            eprintln!("cast: {name} replaced the session as we started, moving to the new one");
                            transport = new_transport;
                            session = new_session;
                            media = None;
                            channel.send(&transport, CONNECTION, &json!({"type": "CONNECT"}))?;
                            let load = self.next_request();
                            channel.send(&transport, MEDIA, &load_message(load, &session))?;
                            self.send_held(&mut channel, &transport)?;
                            loaded = Instant::now();
                        }
                        _ => return Err(format!("{name} is playing something else now")),
                    }
                    if let Some(level) = p["status"]["volume"]["level"].as_f64() {
                        let level = level as f32;
                        if volume_check.is_some_and(|(want, _)| (want - level).abs() < 0.02) {
                            volume_check = None;
                        }
                        // Ours coming back changes nothing. Anyone else's,
                        // such as a phone's slider, moves ours, and with a
                        // device that ignores its volume, the stream's.
                        // Reports trail what was sent by a moment, so ones
                        // soon after our own change are echoes of older
                        // levels, not anyone else's change.
                        let echo = asked_volume.is_some_and(|at| at.elapsed() < VOLUME_ECHO);
                        let theirs = !echo
                            && volume.is_none_or(|v| (v - level).abs() > 0.01)
                            && sent_volume.is_none_or(|v| (v - level).abs() > 0.01);
                        if scaled && !theirs {
                            volume = Some(level);
                        }
                        if wanted_volume.is_none() && volume_check.is_none() && theirs {
                            volume = Some(level);
                            if scaled {
                                self.pipe.set_gain(gain_for(level));
                            }
                            (self.events)(Event::Volume(level));
                        }
                    }
                }
                (MEDIA, Some("MEDIA_STATUS")) => {
                    let Some(status) = p["status"].as_array().and_then(|s| s.first()) else {
                        // An empty status: the media has gone.
                        if playing {
                            return Err(format!("{name} stopped playing"));
                        }
                        continue;
                    };
                    if let Some(id) = status["mediaSessionId"].as_u64() {
                        media = Some(id);
                    }
                    let state = status["playerState"].as_str().unwrap_or("");
                    if let Some(seconds) = status["currentTime"].as_f64() {
                        self.pipe.heard(seconds, state == "PLAYING");
                        // Taken here, before the next song is read, so the
                        // anchor moved is one stamped on the old count.
                        if let Some(dropped) = self.pipe.take_rebase() {
                            screen.rebase(dropped);
                        }
                    }
                    match state {
                        "PLAYING" if !playing => {
                            playing = true;
                            screen.held = false;
                            (self.events)(Event::Playing);
                        }
                        // Loaded but held paused, though the song plays here
                        // and the load asked for autoplay: some devices wait
                        // for a play. Nothing else sends one, as the pause
                        // state here hasn't changed, so a song already
                        // playing as the cast began needed pause and play.
                        "PAUSED" if !playing && !self.pipe.paused() => {
                            if let Some(media) = media {
                                let id = self.next_request();
                                channel.send(&transport, MEDIA, &json!({"type": "PLAY", "mediaSessionId": media, "requestId": id}))?;
                            }
                        }
                        // Idle with no reason before it plays is the player
                        // starting up.
                        // The earlier cast's media being cancelled as the
                        // device swaps sessions, before anything of ours
                        // plays, is not the end of this one.
                        "IDLE"
                            if (playing || status["idleReason"].is_string())
                                && !(!playing
                                    && loaded.elapsed() < SWAP_WINDOW
                                    && matches!(status["idleReason"].as_str(), Some("INTERRUPTED" | "CANCELLED"))) =>
                        {
                            let reason = status["idleReason"].as_str().unwrap_or("");
                            return Err(match reason {
                                "ERROR" if !self.pipe.reached() => format!(
                                    "{name} couldn't reach this computer. Allow Tonearm through Windows \
                                     Firewall, or set this network to private in Windows settings"
                                ),
                                "ERROR" => format!("{name} couldn't play the stream"),
                                "INTERRUPTED" | "CANCELLED" => format!("{name} is playing something else now"),
                                _ => format!("{name} stopped playing"),
                            });
                        }
                        _ => {}
                    }
                    // Paused or played on the device, not at our asking:
                    // only those come with no request id.
                    let ours = p["requestId"].as_u64().unwrap_or(0) != 0;
                    let echo = told_at.is_some_and(|at| at.elapsed() < PAUSE_ECHO);
                    if !ours && !echo && playing && (state == "PAUSED" || state == "PLAYING") {
                        let paused = state == "PAUSED";
                        if paused != told_paused {
                            told_paused = paused;
                            (self.events)(Event::Paused(paused));
                        }
                    }
                }
                (TONEARM, Some("NEXT")) => (self.events)(Event::Next),
                (TONEARM, Some("PREVIOUS")) => (self.events)(Event::Previous),
                (MEDIA, Some("LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST")) => {
                    return Err(format!("{name} couldn't play the stream ({})", p["type"].as_str().unwrap_or("")));
                }
                _ => {}
            }
        }
    }

    /// Tells Tonearm's receiver the screen, queue and Party as last set,
    /// for a receiver that has just come up. The default receiver has no
    /// use for them.
    fn send_held(&self, channel: &mut Channel, transport: &str) -> Result<(), String> {
        if self.app == DEFAULT_APP {
            return Ok(());
        }
        let held = self.held.lock().unwrap();
        for message in [&held.screen, &held.queue, &held.party].into_iter().flatten() {
            channel.send(transport, TONEARM, message)?;
        }
        Ok(())
    }

    /// Answers the device's heartbeat, which it sends every few seconds.
    fn ping_back(&self, channel: &mut Channel, message: &Message) -> Result<(), String> {
        if message.namespace == HEARTBEAT && message.payload["type"] == "PING" {
            channel.send(&message.source, HEARTBEAT, &json!({"type": "PONG"}))?;
        }
        Ok(())
    }
}

/// What the receiver's screen was last told, and what it is to be told.
#[derive(Default)]
struct Screen {
    /// Last sent, and when.
    shown: Option<(NowPlaying, Instant)>,
    /// A new song, held back until the device plays it.
    next: Option<(NowPlaying, Instant)>,
    /// A change to the song shown, to send now.
    change: Option<NowPlaying>,
    /// Shown as paused whatever the app says: the device hasn't started.
    held: bool,
    /// The song (by id) the engine is at, how far in it is, and the
    /// device's own clock for the stream at that same moment. With it the
    /// receiver reads the song's place straight off its audio element,
    /// with no guess at how far the device trails or how long a message
    /// took.
    anchor: Option<(String, f32, f64)>,
}

impl Screen {
    /// `lead` is how far the device trails the engine. A new song waits
    /// that long, so the screen changes with the sound.
    fn update(&mut self, mut now: NowPlaying, lead: Duration) {
        now.paused |= self.held;
        match (&mut self.next, &self.shown) {
            (Some((next, _)), _) if next.id == now.id => *next = now,
            (_, Some((shown, at))) if shown.id == now.id => {
                self.next = None;
                let expected = if shown.paused {
                    shown.position
                } else {
                    shown.position + at.elapsed().as_secs_f32()
                };
                if now.paused != shown.paused || (now.position - expected).abs() > DRIFT {
                    self.change = Some(now);
                }
            }
            (_, None) => self.change = Some(now),
            _ => self.next = Some((now, Instant::now() + lead)),
        }
    }

    /// The device's clock started again, `dropped` seconds back, as a
    /// reloaded receiver page's does. The anchor moves onto the new count,
    /// and the song shown goes again at once: the receiver still holds the
    /// old one, and its lyrics would stand still until the next change.
    fn rebase(&mut self, dropped: f64) {
        if let Some((_, _, stream)) = self.anchor.as_mut() {
            *stream -= dropped;
        }
        if self.change.is_none() {
            if let Some((shown, at)) = &self.shown {
                let mut now = shown.clone();
                if !now.paused {
                    now.position += at.elapsed().as_secs_f32();
                }
                self.change = Some(now);
            }
        }
    }

    /// What to send now, if anything.
    fn due(&mut self) -> Option<NowPlaying> {
        let now = match self.change.take() {
            Some(now) => now,
            None if self.next.as_ref().is_some_and(|(_, at)| Instant::now() >= *at) => self.next.take()?.0,
            None => return None,
        };
        self.shown = Some((now.clone(), Instant::now()));
        Some(now)
    }
}

/// The stream's scale for a slider level, on the same curve as this
/// computer's volume.
fn gain_for(level: f32) -> f32 {
    level * level
}

/// Our receiver app's transport id and session id, from a receiver status.
fn our_app(payload: &Value, app: &str) -> Option<(String, String)> {
    payload["status"]["applications"]
        .as_array()?
        .iter()
        .find(|a| a["appId"] == app)
        .and_then(|a| Some((a["transportId"].as_str()?.to_string(), a["sessionId"].as_str()?.to_string())))
}

/// What a device says about itself, without changing anything on it: the
/// app it is running and its volume. For `--probe cast`.
pub fn status(device: &Device) -> Result<Value, String> {
    let mut channel = Channel::connect(device.addr)?;
    channel.send(PLATFORM, CONNECTION, &json!({"type": "CONNECT"}))?;
    channel.send(PLATFORM, RECEIVER, &json!({"type": "GET_STATUS", "requestId": 1}))?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(5) {
        if let Some(message) = channel.poll()? {
            if message.payload["type"] == "RECEIVER_STATUS" {
                let _ = channel.send(PLATFORM, CONNECTION, &json!({"type": "CLOSE"}));
                return Ok(message.payload["status"].clone());
            }
        }
    }
    Err("no answer".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, position: f32, paused: bool) -> NowPlaying {
        NowPlaying {
            id: id.into(),
            title: id.into(),
            position,
            paused,
            ..NowPlaying::default()
        }
    }

    #[test]
    fn the_screen_hears_only_of_changes() {
        let mut screen = Screen::default();
        screen.update(song("a", 0.0, false), Duration::ZERO);
        assert_eq!(screen.due().map(|n| n.id), Some("a".into()));
        // Playing on as expected: nothing to say.
        screen.update(song("a", 0.1, false), Duration::ZERO);
        assert!(screen.due().is_none());
        // Paused, then a seek.
        screen.update(song("a", 0.1, true), Duration::ZERO);
        assert!(screen.due().is_some_and(|n| n.paused));
        screen.update(song("a", 60.0, true), Duration::ZERO);
        assert!(screen.due().is_some_and(|n| n.position == 60.0));
    }

    #[test]
    fn a_restarted_clock_moves_the_anchor_and_resends() {
        let mut screen = Screen::default();
        screen.anchor = Some(("a".into(), 30.0, 120.0));
        // Nothing shown yet: the anchor moves, and goes with the first send.
        screen.rebase(100.0);
        assert!(screen.due().is_none());
        assert_eq!(screen.anchor.as_ref().map(|a| a.2), Some(20.0));
        screen.update(song("a", 30.0, true), Duration::ZERO);
        assert!(screen.due().is_some());
        assert!(screen.due().is_none());
        // Shown and unchanged: it goes again on the new count.
        screen.rebase(20.0);
        assert_eq!(screen.anchor.as_ref().map(|a| a.2), Some(0.0));
        assert!(screen.due().is_some_and(|n| n.id == "a" && n.paused && n.position == 30.0));
        assert!(screen.due().is_none());
    }

    #[test]
    fn a_slow_device_is_asked_again_before_googles_stands_in() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut launch = Launch::new("ours", 1, start);
        assert!(!launch.due(at(14)));
        assert!(launch.due(at(15)));
        assert_eq!(launch.app, "ours");
        launch.sent(2, at(15));
        // Asking again cancels the first, which is no refusal.
        assert!(launch.refused(Some(1), at(15)));
        assert!(!launch.due(at(20)));
        // A late answer to either still counts.
        assert_eq!(launch.asked, [1, 2]);
        assert!(launch.due(at(30)));
        assert_eq!(launch.app, DEFAULT_APP);
        launch.sent(3, at(30));
        assert!(launch.refused(Some(2), at(31)));
        assert!(!launch.due(at(40)));
    }

    #[test]
    fn a_refused_receiver_is_asked_for_three_times_then_googles() {
        let now = Instant::now();
        let later = now + Duration::from_secs(2);
        let mut launch = Launch::new("ours", 1, now);
        for request in 1..=5 {
            assert!(launch.refused(Some(request), now), "{request}");
            assert_eq!(launch.app, if request < 3 { "ours" } else { DEFAULT_APP });
            assert!(launch.due(later));
            launch.sent(request + 1, now);
        }
        assert!(!launch.refused(Some(6), now));
    }

    #[test]
    fn lg_tvs_get_the_streams_volume() {
        let device = |model: &str, screen: bool| Device {
            id: String::new(),
            name: String::new(),
            model: model.into(),
            addr: "127.0.0.1:8009".parse().unwrap(),
            group: false,
            screen,
        };
        // The user's own devices, as they name themselves.
        assert!(ignores_its_volume(&device("86UT8050PSB.AAUFLJD", true)));
        assert!(!ignores_its_volume(&device("HK Citation One", false)));
        assert!(!ignores_its_volume(&device("Lenovo Smart Clock", false)));
        assert!(!ignores_its_volume(&device("Chromecast", true)));
        assert!(!ignores_its_volume(&device("Google TV Streamer", true)));
        assert!(ignores_its_volume(&device("LG webOS TV", true)));
        assert_eq!(gain_for(0.5), 0.25);
    }

    #[test]
    fn lyrics_too_big_lose_their_syllables_first() {
        let line = |syllables: usize| LyricLine {
            start: 1000,
            end: 4000,
            text: "a line of lyrics about this long, give or take".into(),
            translation: "una línea".into(),
            syllables: (0..syllables)
                .map(|n| Syllable {
                    start: 1000 + n as u32 * 100,
                    end: 1100 + n as u32 * 100,
                    text: "syl ".into(),
                })
                .collect(),
            align: 1,
            ..LyricLine::default()
        };
        let small = lyrics_message("a", &vec![line(8); 40]).unwrap();
        assert_eq!(small["lines"][0]["syllables"][1], json!([1100, 1200, "syl "]));
        assert_eq!(small["lines"][0]["align"], 1);

        let big = lyrics_message("a", &vec![line(60); 200]).unwrap();
        assert!(big.to_string().len() <= LYRICS_MAX);
        assert_eq!(big["lines"][0]["syllables"], json!([]));
        assert_eq!(big["lines"][0]["translation"], "una línea");
    }

    #[test]
    fn the_screen_message_has_every_part() {
        let mut parts = ScreenParts::default();
        parts.lyrics = false;
        let message = screen_message(&parts);
        assert_eq!(message["type"], "SCREEN");
        assert_eq!(message["show"]["lyrics"], false);
        for key in ["cover", "titles", "queue", "qr", "members"] {
            assert_eq!(message["show"][key], true, "{key}");
        }
    }

    #[test]
    fn hosting_hands_the_queue_qr_and_members_to_the_party_menu() {
        let settings = ScreenParts { lyrics: false, cover: false, titles: true, queue: false, qr: false, members: false };
        // No Party: Settings' queue, QR and members on.
        let none = ScreenParts::decide(settings, None);
        assert_eq!(none, ScreenParts { lyrics: false, cover: false, titles: true, queue: false, qr: true, members: true });
        // Hosting: the Party's three decide, Settings keeps the other three.
        let tv = TvToggles { qr: false, members: true, queue: true };
        let host = ScreenParts::decide(settings, Some(tv));
        assert_eq!(host, ScreenParts { lyrics: false, cover: false, titles: true, queue: true, qr: false, members: true });
        assert_eq!(TvToggles::default(), TvToggles { qr: true, members: true, queue: true });
    }

    #[test]
    fn the_queue_message_has_up_to_ten_songs() {
        let song = |n: usize| QueueSong {
            id: format!("id{n}"),
            title: format!("Song {n}"),
            artist: "Artist".into(),
            cover: "https://example.com/c.jpg".into(),
            added_by: (n == 0).then(|| "Sam".into()),
            added_by_avatar: None,
        };
        let songs: Vec<QueueSong> = (0..14).map(song).collect();
        let message = queue_message(&songs);
        assert_eq!(message["type"], "QUEUE");
        assert_eq!(message["songs"].as_array().unwrap().len(), 10);
        assert_eq!(message["songs"][0]["added_by"], "Sam");
        assert!(message["songs"][0].get("added_by_avatar").is_none());
        assert!(message["songs"][1].get("added_by").is_none());
        assert_eq!(queue_message(&[])["songs"], json!([]));
    }

    #[test]
    fn a_huge_queue_is_trimmed_to_fit() {
        let song = |n: usize| QueueSong {
            id: format!("id{n}"),
            title: "t".repeat(20_000),
            ..QueueSong::default()
        };
        let songs: Vec<QueueSong> = (0..10).map(song).collect();
        let message = queue_message(&songs);
        assert!(message.to_string().len() <= LYRICS_MAX);
        assert_eq!(message["songs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_party_message_carries_a_qr_as_a_string() {
        assert_eq!(party_message(None), json!({"type": "PARTY", "party": null}));
        let party = PartyScreen::new(
            "Eli's Party",
            "K7Q-M4P",
            vec![
                PartyMember { name: "Eli".into(), avatar: Some("https://example.com/a.png".into()), host: true },
                PartyMember { name: "Sam".into(), avatar: None, host: false },
            ],
        );
        let message = party_message(Some(&party));
        let p = &message["party"];
        assert_eq!(p["link"], "https://tonearm.eli-zac.dev/party/K7Q-M4P");
        assert_eq!(p["code"], "K7Q-M4P");
        let size = p["qr"]["size"].as_u64().unwrap() as usize;
        let dark = p["qr"]["dark"].as_str().unwrap();
        assert_eq!(dark.len(), size * size);
        assert!(dark.chars().all(|c| c == '0' || c == '1'));
        assert!(dark.contains('1') && dark.contains('0'));
        assert_eq!(p["members"][0]["host"], true);
        assert_eq!(p["members"][0]["avatar"], "https://example.com/a.png");
        assert!(p["members"][1].get("avatar").is_none());
    }

    /// Prints a Party message as sent, for receiver/fake-cast/preview.js:
    /// `cargo test -p tonearm-core print_a_party_message -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_a_party_message() {
        let party = PartyScreen::new("Eli's Party", "K7Q-M4P", Vec::new());
        println!("{}", party_message(Some(&party))["party"]["qr"]);
    }

    #[test]
    fn a_new_song_waits_for_the_sound() {
        let mut screen = Screen::default();
        screen.update(song("a", 0.0, false), Duration::ZERO);
        screen.due();
        screen.update(song("b", 0.0, false), Duration::from_secs(60));
        assert!(screen.due().is_none());
        // A later word on the same new song keeps its place in line.
        screen.update(song("b", 0.5, false), Duration::ZERO);
        assert!(screen.due().is_none());

        screen.update(song("c", 0.0, false), Duration::ZERO);
        assert_eq!(screen.due().map(|n| n.id), Some("c".into()));
    }

    /// Live and silent: a cast begun paused isn't started by the device's
    /// word that it plays the stream. As `cast_to_a_real_device`.
    #[test]
    #[ignore]
    fn a_paused_cast_stays_paused_on_a_real_device() {
        let addr = std::env::var("TONEARM_CAST_TEST").expect("TONEARM_CAST_TEST=ip:port");
        let device = Device {
            id: "test".into(),
            name: "test device".into(),
            model: String::new(),
            addr: addr.parse().expect("an ip:port"),
            group: false,
            screen: false,
        };
        let pipe = Pipe::new();
        pipe.set_rate(48_000);
        pipe.set_paused(true);
        let (tx, rx) = mpsc::channel();
        let _session = Session::start(device, pipe, "Tonearm".into(), "cast test".into(), move |event| {
            let _ = tx.send(event);
        });
        let (mut started, begun) = (None, Instant::now());
        while started.map_or(begun.elapsed() < Duration::from_secs(40), |at: Instant| at.elapsed() < Duration::from_secs(8)) {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::Playing) => started = Some(Instant::now()),
                Ok(Event::Paused(paused)) => panic!("told it was {} on the device", if paused { "paused" } else { "played" }),
                Ok(Event::Ended(reason)) => panic!("the cast ended: {reason:?}"),
                _ => {}
            }
        }
        assert!(started.is_some(), "the device never started");
    }

    /// Casts silence to a real device and checks that Tonearm's receiver
    /// opened, heard the song and put it in the media status. Needs a
    /// build with TONEARM_CAST_APP and TONEARM_CAST_TEST=ip:port, so it
    /// is ignored by default:
    /// `cargo test -p tonearm-core cast_to_a_real_device -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cast_to_a_real_device() {
        let addr = std::env::var("TONEARM_CAST_TEST").expect("TONEARM_CAST_TEST=ip:port");
        let device = Device {
            id: "test".into(),
            name: "test device".into(),
            model: String::new(),
            addr: addr.parse().expect("an ip:port"),
            group: false,
            screen: true,
        };
        let pipe = Pipe::new();
        pipe.set_rate(48_000);
        let (tx, rx) = mpsc::channel();
        let session = Session::start(device.clone(), pipe, "Tonearm".into(), "cast test".into(), move |event| {
            let _ = tx.send(event);
        });
        let started = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_secs(40)).expect("no word from the device") {
                Event::Playing => break,
                Event::Ended(reason) => panic!("the cast ended: {reason:?}"),
                other => println!("event {other:?}"),
            }
        }
        println!("playing after {:?}", started.elapsed());
        assert!(session.shows_songs(), "the device fell back to the default receiver");

        let title = "Tonearm receiver test";
        for position in [0.0f32, 1.0, 2.0] {
            session.now_playing(NowPlaying {
                id: "test".into(),
                title: title.into(),
                artist: "Claude".into(),
                album: "Cast check".into(),
                cover: "https://picsum.photos/seed/tonearm/720/720".into(),
                duration: 200.0,
                position,
                paused: false,
            });
            std::thread::sleep(Duration::from_secs(1));
        }
        std::thread::sleep(Duration::from_secs(3));

        // A second connection, as the Google Home app would see it.
        let mut channel = Channel::connect(device.addr).unwrap();
        channel.send(PLATFORM, CONNECTION, &json!({"type": "CONNECT"})).unwrap();
        channel.send(PLATFORM, RECEIVER, &json!({"type": "GET_STATUS", "requestId": 1})).unwrap();
        let mut transport = None;
        let mut shown = None;
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(10) && shown.is_none() {
            let Some(message) = channel.poll().unwrap() else { continue };
            let p = &message.payload;
            match p["type"].as_str() {
                Some("RECEIVER_STATUS") if transport.is_none() => {
                    let (id, _) = our_app(p, APP_UNDER_TEST).expect("Tonearm's receiver is not running");
                    println!("receiver running: {}", p["status"]["applications"][0]["displayName"]);
                    channel.send(&id, CONNECTION, &json!({"type": "CONNECT"})).unwrap();
                    channel.send(&id, MEDIA, &json!({"type": "GET_STATUS", "requestId": 2})).unwrap();
                    transport = Some(id);
                }
                Some("MEDIA_STATUS") => {
                    let meta = &p["status"][0]["media"]["metadata"];
                    println!("media status metadata: {meta}");
                    shown = meta["title"].as_str().map(str::to_string);
                }
                _ => {}
            }
        }
        session.finish();
        assert_eq!(shown.as_deref(), Some(title), "the receiver didn't announce the song");
    }

    const APP_UNDER_TEST: &str = match TONEARM_APP {
        Some(app) => app,
        None => DEFAULT_APP,
    };

    /// Plays a real song to a real device through the engine, the way the
    /// app casts, and keeps the receiver told of it. For a look at the
    /// receiver on a TV. `TONEARM_CAST_SONG` is what to search for and
    /// `TONEARM_CAST_SECONDS` how long to play (default 120):
    /// `cargo test -p tonearm-core cast_a_song_to_a_real_device -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cast_a_song_to_a_real_device() {
        use crate::audio::{Audio, Input, PLAYING};
        use crate::innertube::model::Kind;
        let addr = std::env::var("TONEARM_CAST_TEST").expect("TONEARM_CAST_TEST=ip:port");
        let query = std::env::var("TONEARM_CAST_SONG").unwrap_or_else(|_| "Party with the Boys Don Toliver".into());
        let seconds: u64 = std::env::var("TONEARM_CAST_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);

        let client = crate::innertube::Client::new();
        let page = client.search(&query).expect("search");
        let item = page
            .shelves
            .iter()
            .flat_map(|s| s.items.iter())
            .find(|i| i.kind == Kind::Song && i.video_id.is_some())
            .expect("no song found")
            .clone();
        let video_id = item.video_id.clone().unwrap();
        println!("song: {} / {} ({video_id})", item.title, item.subtitle);
        let input = match crate::offline::local_file(&video_id) {
            Some(path) => Input::File(path),
            None => {
                let resolver = crate::resolver::default().expect("no resolver");
                let resolving = Instant::now();
                let stream = resolver.resolve(&video_id).expect("resolve");
                println!("resolved the link in {:?}", resolving.elapsed());
                Input::Http {
                    url: stream.url,
                    headers: stream.headers,
                    cache_as: None,
                }
            }
        };

        let audio = Audio::new();
        let status = audio.status.clone();
        audio.load(input, 1);
        let started = Instant::now();
        while status.state.load(Ordering::SeqCst) != PLAYING {
            assert!(started.elapsed() < Duration::from_secs(30), "the song never started");
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("song playing locally after {:?}", started.elapsed());
        let device = Device {
            id: "test".into(),
            name: "test device".into(),
            model: String::new(),
            addr: addr.parse().expect("an ip:port"),
            group: false,
            screen: true,
        };
        let pipe = Pipe::new();
        let (tx, rx) = mpsc::channel();
        let session = Session::start(device, pipe.clone(), "Tonearm".into(), "cast test".into(), move |event| {
            let _ = tx.send(event);
        });
        audio.route(Some(pipe));
        let routed = Instant::now();

        let artist = crate::item_line::credit(&item);
        let cover = crate::innertube::sized(&item.thumb, 720);
        let cover = if cover.starts_with("//") { format!("https:{cover}") } else { cover };
        let until = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < until {
            while let Ok(event) = rx.try_recv() {
                println!("event {event:?} {:?} after the cast began", routed.elapsed());
                if let Event::Ended(reason) = event {
                    panic!("the cast ended: {reason:?}");
                }
            }
            let shown = status.position_ms.load(Ordering::SeqCst).saturating_sub(status.lag_ms.load(Ordering::SeqCst));
            session.now_playing(NowPlaying {
                id: video_id.clone(),
                title: item.title.clone(),
                artist: artist.clone(),
                album: item.album.as_ref().map(|(n, _)| n.clone()).unwrap_or_default(),
                cover: cover.clone(),
                duration: status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0,
                position: shown as f32 / 1000.0,
                paused: status.state.load(Ordering::SeqCst) != PLAYING,
            });
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("shows songs: {}", session.shows_songs());
        session.finish();
    }

    /// Asks a real device to open Tonearm's receiver and nothing else: no
    /// fallback, no sound. Closes it again if it opens. For checking when a
    /// newly published receiver has reached a device:
    /// `cargo test -p tonearm-core receiver_opens_on_a_real_device -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn receiver_opens_on_a_real_device() {
        let addr = std::env::var("TONEARM_CAST_TEST").expect("TONEARM_CAST_TEST=ip:port");
        let app = TONEARM_APP.expect("a build with TONEARM_CAST_APP");
        let mut channel = Channel::connect(addr.parse().expect("an ip:port")).unwrap();
        channel.send(PLATFORM, CONNECTION, &json!({"type": "CONNECT"})).unwrap();
        channel.send(PLATFORM, RECEIVER, &json!({"type": "LAUNCH", "appId": app, "requestId": 1})).unwrap();
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(20) {
            let Some(message) = channel.poll().unwrap() else { continue };
            let p = &message.payload;
            match p["type"].as_str() {
                Some("LAUNCH_ERROR") => panic!("the device won't open it: {}", p["reason"]),
                Some("RECEIVER_STATUS") => {
                    if let Some((_, session)) = our_app(p, app) {
                        println!("opened: {}", p["status"]["applications"][0]["displayName"]);
                        let _ = channel.send(PLATFORM, RECEIVER, &json!({"type": "STOP", "sessionId": session, "requestId": 2}));
                        std::thread::sleep(Duration::from_millis(300));
                        return;
                    }
                }
                _ => {}
            }
        }
        panic!("no answer from the device");
    }

    /// Prints a real device's receiver status: what it runs and how its
    /// volume can be set. `cargo test -p tonearm-core device_status -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn device_status() {
        let addr = std::env::var("TONEARM_CAST_TEST").expect("TONEARM_CAST_TEST=ip:port");
        let device = Device {
            id: "test".into(),
            name: "test device".into(),
            model: String::new(),
            addr: addr.parse().expect("an ip:port"),
            group: false,
            screen: false,
        };
        let status = status(&device).unwrap();
        println!("volume: {}", status["volume"]);
        for app in status["applications"].as_array().into_iter().flatten() {
            println!("app: {} {} {}", app["appId"], app["displayName"], app["statusText"]);
        }
    }
}
