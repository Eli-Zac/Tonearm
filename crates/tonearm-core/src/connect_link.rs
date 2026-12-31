//! Tonearm Connect as both apps use it: the live link ([`Connect`]) plus
//! everything about it that isn't one app's player or screens. Which device
//! is active, when this one becomes a remote for it and stops being one,
//! what it shows as a remote, the Devices panel's lines, moves, and the
//! commands a remote sends and a playing device carries out.
//!
//! It works as Spotify's does: one device is active (see
//! [`connect::active`]) and every other is a remote for it. A device that
//! plays and finds another started later pauses and becomes its remote.
//!
//! An app owns one [`Link`] while signed in with Tonearm Connect on, and
//! each beat (a few times a second) it calls [`Link::events`] and carries
//! out what comes back, then [`Link::step`] with what it plays itself.
//!
//! A Party belongs to the account, not to one device: the hub keeps the
//! account's seat in it (its ticket), and every device joins with that
//! seat ([`Todo::Party`]), so the Party carries on whichever device plays.
//! A hosted Party is played by one device at a time, the one that plays
//! for the account (see [`Link::holds_party`]); the others are remotes for
//! it, as without a Party. In a Party as a guest, every device shows the
//! host's songs, so none is a remote for another.

use crate::connect::{self, Connect, Device, Event, HandOff};
use crate::innertube::model::Item;
use crate::karaoke::{self, Vocals};
use crate::party_mode::Mode;
use crate::party::{self, Clock, Pacer, Ticket};
use crate::party_turns::Turns;
use crate::party_votes::Vote;
use crate::playing_from::PlayingFrom;
use crate::session::{fitting, Repeat, Session};
use crate::transition::Settings;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

/// Something for the app to do, from the hub.
#[derive(Debug)]
pub enum Todo {
    /// Another device asks this one, as its own buttons would.
    Command(Command),
    /// Playback is about to move here: the app gets this song's stream, so
    /// it has it by the [`Todo::TakeOver`].
    GetReady(String),
    /// Playback moves to another device: the app pauses and answers with
    /// [`Link::give_up`].
    GiveUp { to_name: String },
    /// Play this, moved here: the queue in place of this device's own,
    /// paused or playing as it was. Then [`Link::took_over`].
    TakeOver(HandOff),
    /// A move to here was called off before it started.
    TakeOverCancelled,
    /// What this device played moved away: stop.
    Released,
    /// A move away fell through; `play` again if it played before.
    CarryOn { play: bool },
    /// The hub refused something, with why, for a toast.
    Refused(String),
    /// Signed out or removed: the app drops the link.
    SignedOut,
    /// For Friends (docs/friends.md): a friend's song, a request, an invite or ask.
    Friends(crate::friends::Update),
    /// The account is in this Party now (another device started or joined
    /// it, or it was already when this one came online): the app joins it
    /// with this ticket, as the account. None: the account left it, so the
    /// app leaves too, without telling the Party (the other device did).
    Party(Option<Ticket>),
    /// Stealth mode is on or off for the account (another device turned it,
    /// or it already was when this one came online): the app follows, as
    /// [`crate::stealth::follow`].
    Stealth(bool),
    /// Another device changed synced settings (Quick access, mixes and the
    /// rest): the app syncs now rather than at its next turn.
    SyncSettings,
    /// Another device began making Tonearm Mixes: Home shows the card.
    DjMaking,
    /// The account wants Enhanced vocals of this song, from this computer. It
    /// may come more than once before [`Link::enhanced`] answers it.
    Enhance(Item),
    /// A song this device wanted with Enhanced vocals has them, or can't, with
    /// what to tell the user.
    Enhanced(String),
    /// An AI assistant's tool call through the cloud, for the desktop to
    /// carry out and answer with [`Link::assistant_reply`].
    AssistantCall { id: String, tool: String, arguments: Value },
}

/// The account's seat in a Party, as the hub keeps it.
#[derive(Clone, Debug, PartialEq)]
struct Seat {
    ticket: Ticket,
    /// The device that plays a hosted Party: the one that plays for the
    /// account, else the one that last did.
    device: String,
}

fn seat_json(seat: &Seat) -> Value {
    let t = &seat.ticket;
    json!({
        "code": t.code, "name": t.name, "member_id": t.member_id, "token": t.token,
        "host": t.host, "device": seat.device,
    })
}

fn seat_from(v: &Value) -> Option<Seat> {
    let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
    let ticket = Ticket {
        code: text("code"),
        name: text("name"),
        member_id: text("member_id"),
        token: text("token"),
        host: v["host"].as_bool().unwrap_or(false),
    };
    (!ticket.code.is_empty() && !ticket.token.is_empty()).then(|| Seat { ticket, device: text("device") })
}

/// How long the device that plays a hosted Party may be gone before an idle
/// one takes over: a phone changing networks is back well within it.
const SEAT_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The device that plays a hosted Party that `device` last played, with
/// `devices` online, as device `you` sees it: that device, or once it has
/// been `gone` for [`SEAT_WAIT`], the online device that can play with the
/// lowest id, so at most one does. None while it is waited for. With no
/// `device` known there is none to wait for.
fn holder<'a>(device: &'a str, you: &str, devices: &'a [Device], gone: std::time::Duration) -> Option<&'a str> {
    if device == you || devices.iter().any(|d| d.id == device) {
        return Some(device);
    }
    if !device.is_empty() && gone < SEAT_WAIT {
        return None;
    }
    devices.iter().filter(|d| d.can_play).map(|d| d.id.as_str()).min()
}

/// How long a guest's add is kept in case the device that plays the Party
/// missed it: the minute or so before the hub notices it gone, and
/// [`SEAT_WAIT`] until another takes over.
const KEEP_ADDS: std::time::Duration = std::time::Duration::from_secs(150);
/// The most of them kept, well under the hub's 50 messages in 10 s.
const MOST_ADDS: usize = 30;

/// What guests added to a hosted Party, as a device that doesn't play it
/// heard them. Once the one that does has been gone, they go to it when it is
/// back, or to whichever took over.
#[derive(Default)]
struct KeptAdds {
    /// Each with when it was heard, as [`Command::PartyAdd`] travels.
    adds: VecDeque<(std::time::Instant, Value)>,
    /// The device playing the Party has been gone, so may have missed them.
    missed: bool,
}

impl KeptAdds {
    fn keep(&mut self, add: Value) {
        if self.adds.len() == MOST_ADDS {
            self.adds.pop_front();
        }
        self.adds.push_back((std::time::Instant::now(), add));
    }

    /// Lets go of the old ones, and of those whose songs the device playing
    /// the Party has, by its `state`.
    fn settle(&mut self, state: Option<&Value>) {
        self.adds.retain(|(at, _)| at.elapsed() < KEEP_ADDS);
        if self.adds.is_empty() {
            return;
        }
        let there: HashSet<String> = state.map(party::state_songs).unwrap_or_default().into_iter().filter_map(|(item, _)| item.video_id).collect();
        let has = |item: &Item| item.video_id.as_ref().is_some_and(|id| there.contains(id));
        self.adds.retain(|(_, add)| !crate::party_list::added(&add["args"]).iter().all(has));
    }

    /// The adds to hand over now, with the device that plays the Party `gone`,
    /// and this one playing it instead (`here`) or not. One it has already is
    /// passed over as any add is.
    fn due(&mut self, gone: bool, here: bool) -> Vec<Value> {
        self.missed |= gone;
        if !self.missed || (gone && !here) {
            return Vec::new();
        }
        self.missed = false;
        self.adds.drain(..).map(|(_, add)| add).collect()
    }
}

/// Whether two seats are the same place in the same Party.
fn same_party(a: Option<&Seat>, b: Option<&Seat>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.ticket.code == b.ticket.code && a.ticket.token == b.ticket.token,
        (None, None) => true,
        _ => false,
    }
}

/// A command between devices, read from its name and arguments.
#[derive(Clone, Debug)]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    /// The song before, however far into this one: a swipe back. Sent as
    /// `previous` with `song: true`, so a device too old to know it does
    /// Previous instead.
    Back,
    Seek(u64),
    /// 0 to 1.
    Volume(f32),
    Shuffle(bool),
    Repeat(Repeat),
    /// A song picked; `index` is its place among the next songs when it was
    /// picked from the queue.
    PlayItem { item: Item, index: Option<usize> },
    /// A song picked from a list: the list in place of the queue, playing
    /// from `index`. With `start_ms` the song starts that far in and the
    /// list keeps its order (a transition's play button); with `mix` it plays
    /// mixed, as a playlist with mix mode on. With `transition`, a mix
    /// editor's preview: the picked song runs into the one after it with
    /// these choices, saved or not, as the editor that sent it shows. With
    /// `preview` the list is only a preview: the device sets its own queue
    /// aside for it, to put back on [`Command::EndPreview`] (a device too old
    /// to read it takes the list as its queue, as before). `from` is where the
    /// list came from, empty from a device too old to say.
    PlayList { items: Vec<Item>, index: usize, start_ms: Option<u64>, mix: bool, transition: Option<Settings>, preview: bool, from: PlayingFrom },
    /// The editor that sent a preview closed: the queue set aside for it
    /// comes back.
    EndPreview,
    Add { item: Item, next: bool },
    /// Remove from queue: the song at `index` among the next songs, taken
    /// out when it is still that song there.
    Remove { item: Item, index: usize },
    /// A remote dragged a song in the queue: the song at `from` among the
    /// next songs goes to `to`, when it is still that song there.
    Move { item: Item, from: usize, to: usize },
    /// Switch to video, or to audio: the playing song swapped for its other
    /// version from where it is, found by the device playing it.
    SwitchVersion,
    /// The host's Party settings, changed on a device that isn't the one
    /// playing the Party.
    Party(PartySetting),
    /// The host's own vote in their Party, from such a device.
    PartyVote(Vote),
    /// The songs this person queued go too, the host said on such a device as
    /// they removed them from the Party.
    PartyTakeOut(crate::party::Adder),
    /// A guest's `add`, with who sent it, that the device playing the Party
    /// may have missed (see [`Link::keep_party_add`]).
    PartyAdd { from: String, from_name: String, args: Value },
}

/// A setting of the Party this account hosts, kept by the device playing it.
#[derive(Clone, Debug, PartialEq)]
pub enum PartySetting {
    Mode(Mode),
    SharedPause(bool),
    Turns(Turns),
}

impl PartySetting {
    /// Goes as a `volume`, as the Vocals level does (see [`vocals_from`]).
    fn to_args(&self) -> Value {
        match self {
            PartySetting::Mode(mode) => json!({ "party_mode": mode.id() }),
            PartySetting::SharedPause(on) => json!({ "party_shared_pause": on }),
            PartySetting::Turns(turns) => json!({ "party_turns": turns.to_json() }),
        }
    }

    fn from_args(args: &Value) -> Option<PartySetting> {
        let mode = args["party_mode"].as_str().and_then(Mode::from_id).map(PartySetting::Mode);
        mode.or_else(|| args["party_shared_pause"].as_bool().map(PartySetting::SharedPause))
            .or_else(|| Turns::from_json(&args["party_turns"]).map(PartySetting::Turns))
    }
}

impl Command {
    /// A command from one of the account's own devices. Only they may send
    /// a list to take the queue's place, so a Party reads with `parse`.
    fn from_device(name: &str, args: &Value) -> Option<Command> {
        if name == "switch_version" {
            return Some(Command::SwitchVersion);
        }
        if let Some(setting) = PartySetting::from_args(args).filter(|_| name == "volume") {
            return Some(Command::Party(setting));
        }
        if let Some(vote) = Vote::from_args(&args["party_vote"]).filter(|_| name == "volume") {
            return Some(Command::PartyVote(vote));
        }
        if let Some(who) = crate::party::Adder::of(&args["party_take_out"]).filter(|_| name == "volume") {
            return Some(Command::PartyTakeOut(who));
        }
        if let Some(add) = Command::party_add(&args["party_add"]).filter(|_| name == "volume") {
            return Some(add);
        }
        if name == "play_item" {
            if let Some(list) = list_from(args) {
                return Some(list);
            }
        }
        Command::parse(name, args)
    }

    fn party_add(add: &Value) -> Option<Command> {
        Some(Command::PartyAdd {
            from: add["from"].as_str()?.to_string(),
            from_name: add["from_name"].as_str()?.to_string(),
            args: add["args"].clone(),
        })
    }

    pub fn parse(name: &str, args: &Value) -> Option<Command> {
        Some(match name {
            "play" => Command::Play,
            "pause" => Command::Pause,
            "next" => Command::Next,
            "previous" if args["song"].as_bool() == Some(true) => Command::Back,
            "previous" => Command::Previous,
            "seek" => Command::Seek(args["ms"].as_f64()?.max(0.0) as u64),
            "volume" => Command::Volume(args["level"].as_f64()?.clamp(0.0, 1.0) as f32),
            "shuffle" => Command::Shuffle(args["on"].as_bool()?),
            "repeat" => Command::Repeat(Repeat::from_number(args["mode"].as_i64()?)),
            "play_item" => Command::PlayItem {
                item: party::song_from(&args["item"])?,
                index: args["index"].as_u64().map(|i| i as usize),
            },
            "end_preview" => Command::EndPreview,
            "add" => Command::Add { item: party::song_from(&args["item"])?, next: args["next"].as_bool().unwrap_or(false) },
            "remove" => Command::Remove { item: party::song_from(&args["item"])?, index: args["index"].as_u64()? as usize },
            "move" => Command::Move {
                item: party::song_from(&args["item"])?,
                from: args["from"].as_u64()? as usize,
                to: args["to"].as_u64()? as usize,
            },
            _ => return None,
        })
    }
}

/// The level a `volume {vocals}` command sets, which only the account's own
/// devices may send. It goes as a `volume` so that a device or hub too old for
/// it leaves it be.
fn vocals_from(name: &str, args: &Value) -> Option<f32> {
    (name == "volume").then(|| args["vocals"].as_f64())?.map(|level| level.clamp(0.0, 1.0) as f32)
}

/// The list sent with a picked song, when it holds that song at `at`. A
/// device too old to read it plays the song alone.
fn list_from(args: &Value) -> Option<Command> {
    let picked = party::song_from(&args["item"])?;
    let items: Vec<Item> = args["list"].as_array()?.iter().filter_map(party::song_from).collect();
    let at = args["at"].as_u64()? as usize;
    let start_ms = args["start_ms"].as_u64();
    let mix = args["mix"].as_bool().unwrap_or(false);
    let transition = args["transition"].as_str().and_then(Settings::from_json);
    let preview = args["preview"].as_bool().unwrap_or(false);
    let from = PlayingFrom::from_json(&args["from"]);
    (items.get(at)?.video_id == picked.video_id).then_some(Command::PlayList { items, index: at, start_ms, mix, transition, preview, from })
}

/// The most of a list that is sent: the hub takes messages up to 64 KB.
const MAX_LIST_BYTES: usize = 56 * 1024;

/// The part of `items` around `index` that fits one message: a few songs
/// before, as many after as fit, then more before with any room left. Also
/// the picked song's place in it.
fn list_window(items: &[Item], index: usize) -> (Vec<Value>, usize) {
    let songs: Vec<Value> = items.iter().map(party::song_json).collect();
    let sizes: Vec<usize> = songs.iter().map(|s| s.to_string().len() + 1).collect();
    let fits = fitting(&sizes, index, MAX_LIST_BYTES);
    let at = index - fits.start;
    (songs[fits].to_vec(), at)
}

/// What a device plays, as it tells the others: the song, playing or not,
/// the place, the next songs (up to 30), volume, shuffle and repeat. Null
/// with nothing in the queue. `since` is added by [`Link::step`]. `volume`
/// is None for a device whose volume can't be set from elsewhere (a phone):
/// its remotes then grey their volume out. `heard_ms` is how long after
/// `position_ms` the sound is heard (a phone's speaker or Bluetooth), so a
/// remote's lyrics keep to what is heard, not to the engine. `before` is
/// the song Back goes to, so a remote shows it beside the song (a swipe
/// back) and knows a move to it is a step back.
#[allow(clippy::too_many_arguments)]
pub fn state(
    song: Option<&Item>,
    before: Option<&Item>,
    next: &[Item],
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
    volume: Option<f32>,
    shuffle: bool,
    repeat: Repeat,
    heard_ms: u64,
) -> Value {
    let Some(song) = song else { return Value::Null };
    json!({
        "song": party::song_json(song),
        "before": before.map(party::song_json),
        "playing": playing,
        "position_ms": position_ms,
        "duration_ms": duration_ms,
        "next": next.iter().take(30).map(party::song_json).collect::<Vec<_>>(),
        "volume": volume,
        "shuffle": shuffle,
        "repeat": repeat.number(),
        "heard_ms": heard_ms.min(MAX_HEARD_MS),
        "last_mix": crate::mix_report::shared(),
        "stream": crate::play_status::shared(song.video_id.as_deref()),
        "vocals": karaoke::vocals(song.video_id.as_deref()).map(|v| json!({
            "level": v.level, "trouble": v.trouble, "badge": v.badge, "enhanced": v.enhanced,
            "own": Some(karaoke::own_level()).filter(|own| *own != v.level),
        })),
    })
}

/// The slider's own level on the device whose `state` this is, which it says
/// apart while somebody in a Party sings the song playing.
pub(crate) fn own_vocals(state: &Value) -> Option<f32> {
    let vocals = &state["vocals"];
    vocals["own"].as_f64().or_else(|| vocals["level"].as_f64()).map(|level| level as f32)
}

/// The most of a device's `heard_ms` that is believed.
const MAX_HEARD_MS: u64 = 800;

/// The active device, while this one is its remote: what the player shows.
#[derive(Clone, Debug)]
pub struct Remote {
    pub id: String,
    pub name: String,
    /// "phone", "tablet" or "computer".
    pub kind: String,
    pub state: Value,
    /// Its place, run on from its state. None while its song can't be shown.
    pub clock: Option<Clock>,
    /// Its song, then the next ones.
    pub songs: Vec<Item>,
    /// The song before its song, where Back goes. None from a device too
    /// old to send it, or at the top of its queue.
    pub before: Option<Item>,
    /// The state as the device sent it, before any skip or removal shown
    /// here: what a new state is compared with.
    seen: Value,
    /// The songs before `before`, nearest last, as seen go by from here:
    /// a back shown at once then still has a song before it, so the
    /// player's pages don't lose one and redraw.
    earlier: Vec<Item>,
}

impl Remote {
    /// Whether the active device is mixing now, as its own state times it:
    /// out of its song (from `mix_ms` to `mix_end_ms`) or into it
    /// (`mix_in_ms` long, `mix_in_elapsed_ms` in when it said), run on by
    /// this device's clock. It shows Mixing from that, so the active device
    /// needn't send a state as each mix starts and ends.
    pub fn mixing(&self) -> bool {
        let Some(clock) = &self.clock else { return false };
        let at = clock.position_ms();
        let out = match (self.state["mix_ms"].as_u64(), self.state["mix_end_ms"].as_u64()) {
            (Some(from), Some(to)) => at >= from && at < to,
            _ => false,
        };
        let length = self.state["mix_in_ms"].as_u64().unwrap_or(0);
        let said = self.state["mix_in_elapsed_ms"].as_u64().unwrap_or(0);
        let since = self.state["position_ms"].as_u64().map_or(0, |p| at.saturating_sub(p));
        out || (length > 0 && said + since < length)
    }
}

/// The list a remote last sent to the active device, so the play button it
/// came from knows when it is heard there and pauses it after. Works from the
/// songs alone, as an older device doesn't say where its queue came from.
pub struct Asked {
    key: String,
    songs: HashSet<String>,
    /// The device's song when last looked at.
    song: Option<String>,
    on: bool,
}

impl Asked {
    /// `key` is the card or page the list came from, `song` what the device
    /// played as it was sent.
    pub fn new(key: &str, items: &[Item], song: Option<String>) -> Self {
        let songs: HashSet<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
        let on = song.as_ref().is_some_and(|s| songs.contains(s));
        Asked { key: key.to_string(), songs, song, on }
    }

    /// The device's song now. False once it has gone on to something else.
    pub fn plays(&mut self, song: Option<&str>) -> bool {
        if self.song.as_deref() == song {
            return true;
        }
        self.song = song.map(str::to_string);
        // The first song after asking is the list's, even under another id
        // (a video played as its song).
        let was_on = std::mem::replace(&mut self.on, true);
        !was_on || song.is_some_and(|s| self.songs.contains(s))
    }

    /// The key, once the list is what the device plays.
    pub fn key(&self) -> Option<&str> {
        self.on.then_some(self.key.as_str())
    }
}

fn same_song(a: Option<&Item>, b: Option<&Item>) -> bool {
    a.and_then(|s| s.video_id.as_deref()).is_some_and(|id| b.and_then(|s| s.video_id.as_deref()) == Some(id))
}

/// The songs before a new state's `before`, from what was known before it:
/// kept while it's the same song, one more after a move on, one fewer after
/// a move back, and none after a jump.
fn earlier_from(old: &Remote, before: Option<&Item>) -> Vec<Item> {
    let mut earlier = old.earlier.clone();
    if same_song(before, old.before.as_ref()) {
        earlier
    } else if same_song(before, old.songs.first()) {
        earlier.extend(old.before.clone());
        if earlier.len() > 50 {
            earlier.remove(0);
        }
        earlier
    } else if same_song(before, earlier.last()) {
        earlier.pop();
        earlier
    } else {
        Vec::new()
    }
}

impl Remote {
    /// Shows a skip at once, before the active device answers: its song
    /// becomes `songs[0]`, from the top. The video id to wait for.
    fn show_step(&mut self, songs: Vec<Item>, before: Option<Item>) -> Option<String> {
        let want = songs.first()?.video_id.clone()?;
        let mut state = self.state.clone();
        state["song"] = party::song_json(&songs[0]);
        state["next"] = songs[1..].iter().take(30).map(party::song_json).collect::<Vec<_>>().into();
        state["before"] = before.as_ref().map(party::song_json).into();
        state["position_ms"] = 0.into();
        // Its length comes with the active device's answer.
        state["duration_ms"] = 0.into();
        self.clock = Some(Clock::of(&state, false));
        self.state = state;
        self.songs = songs;
        self.before = before;
        Some(want)
    }

    /// Next, shown at once (the next button moves on under repeat one too).
    /// None at the end of what was sent, where the device decides.
    fn show_next(&mut self) -> Option<String> {
        if self.songs.len() < 2 {
            return None;
        }
        let before = self.songs.first().cloned();
        self.earlier = earlier_from(self, before.as_ref());
        self.show_step(self.songs[1..].to_vec(), before)
    }

    /// Back, shown at once, when the song before is known. The one before
    /// that is the last seen go by, until the device says.
    fn show_back(&mut self) -> Option<String> {
        let before = self.before.clone()?;
        let earlier = self.earlier.last().cloned();
        self.earlier = earlier_from(self, earlier.as_ref());
        let songs: Vec<Item> = std::iter::once(before).chain(self.songs.iter().take(30).cloned()).collect();
        self.show_step(songs, earlier)
    }

    pub fn shuffle(&self) -> bool {
        self.state["shuffle"].as_bool().unwrap_or(false)
    }

    pub fn repeat(&self) -> Repeat {
        Repeat::from_number(self.state["repeat"].as_i64().unwrap_or(0))
    }

    /// Where in its song the active device is heard, in milliseconds: its
    /// engine's place less its output's delay. For the lyrics.
    pub fn heard_ms(&self) -> Option<u64> {
        let delay = self.state["heard_ms"].as_u64().unwrap_or(0).min(MAX_HEARD_MS);
        self.clock.as_ref().map(|c| c.position_ms().saturating_sub(delay))
    }

    /// Where its queue came from, as its own Now playing says. Empty from a
    /// device too old to say.
    pub fn from(&self) -> PlayingFrom {
        PlayingFrom::from_json(&self.state["from"])
    }

    /// None while the active device's volume can't be set from here.
    pub fn volume(&self) -> Option<f32> {
        self.state["volume"].as_f64().map(|v| v as f32)
    }

    /// The Vocals slider as the active device has it. None where it has none,
    /// casts, or is too old to say.
    pub fn vocals(&self) -> Option<Vocals> {
        let said = &self.state["vocals"];
        let text = |key: &str| said[key].as_str().unwrap_or_default().chars().take(120).collect();
        Some(Vocals {
            level: said["level"].as_f64()?.clamp(0.0, 1.0) as f32,
            trouble: text("trouble"),
            badge: text("badge"),
            enhanced: said["enhanced"].as_bool().unwrap_or(false),
        })
    }

    pub fn playing(&self) -> bool {
        self.clock.as_ref().is_some_and(|c| c.playing)
    }

    /// The Status line page's line about where the active device has its song
    /// from; empty from one that doesn't say.
    pub fn stream_details(&self) -> String {
        let loading = self.state["status"] == "Buffering";
        crate::play_status::remote_details(&self.state["stream"], loading, crate::settings::dev_status)
    }

    /// Under the song: the device's name alone, playing or paused.
    pub fn line(&self) -> String {
        self.name.clone()
    }
}

/// How this device stands after a [`Link::step`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    /// It plays its own (or nothing, with no other device playing).
    Own,
    /// It just became a remote: the app pauses its own playback and puts
    /// [`Link::remote`] in the player.
    BecameRemote,
    /// Still a remote; `changed` when what the active device plays changed.
    Remote { changed: bool },
    /// No other device plays any more: the app puts its own playback back.
    LeftRemote,
}

/// A line in the Devices panel's Tonearm Connect section: another device
/// to move playback to, or this one ("Move playback here") while a remote.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// None for this device.
    pub id: Option<String>,
    /// Empty for this device: the app names it ("This computer").
    pub name: String,
    /// What it plays, or "Move playback here".
    pub line: String,
    /// "phone", "tablet", "computer", or "" for this device.
    pub kind: String,
}

/// What a device plays, for its line in the Devices panel.
pub fn playing_line(state: Option<&Value>) -> String {
    let Some((state, song)) = state.and_then(|s| Some((s, party::playing_song(s)?))) else { return "Not playing".into() };
    if state["playing"].as_bool().unwrap_or(false) {
        song
    } else {
        format!("Paused • {song}")
    }
}

/// What both apps say once a song's vocals are enhanced, or `problem` when
/// they can't be.
pub fn enhanced_line(title: &str, problem: &str) -> String {
    match problem {
        "" => format!("{title} has Enhanced vocals"),
        why => format!("Couldn't enhance {title}: {why}"),
    }
}

/// The live link and what it knows. See the module's notes.
pub struct Link {
    live: Connect,
    you: String,
    devices: Vec<Device>,
    /// What each other device plays, by id. Those that play nothing are left out.
    states: HashMap<String, Value>,
    /// The hub's welcome has come since (re)connecting.
    live_now: bool,
    pacer: Pacer,
    /// When this device last started playing, by the server's clock.
    since: Option<u64>,
    /// When this device stopped playing, by the server's clock: it holds
    /// playback for [`connect::HOLD_MS`] after.
    paused_at: Option<u64>,
    /// When the hold was last saved, so the app closing or being swept away
    /// mid song keeps it for when it opens again.
    held_saved: Option<std::time::Instant>,
    /// The saved hold has been looked at since the app opened.
    held_restored: bool,
    was_playing: bool,
    /// This device plays nothing of its own (its last state was null).
    idle: bool,
    remote: Option<Remote>,
    /// A move away is under way: whether it played when asked.
    giving_up: Option<bool>,
    /// What was handed over, to send again with fewer songs if the server
    /// finds it too long.
    handed: Option<(Session, PlayingFrom, bool, u64)>,
    /// The Party the account is in, as far as this device knows.
    party: Option<Seat>,
    /// The seat's device while it is offline, and since when.
    seat_gone: Option<(String, std::time::Instant)>,
    kept_adds: KeptAdds,
    /// This device changed the Party while the hub couldn't hear it: it is
    /// sent once welcomed, in place of what the hub kept.
    party_unsent: bool,
    /// When the Party was last sent. A connection lost soon after may have
    /// lost it too, so it is sent again.
    party_sent_at: Option<std::time::Instant>,
    /// Since when the hub can't be reached.
    lost_at: Option<std::time::Instant>,
    /// What to tell the user, given with the next [`Link::events`].
    told: Vec<Todo>,
    /// Stealth mode as this device last heard or set it, and whether it was
    /// set while the hub couldn't hear (sent once welcomed, as the Party).
    stealth: bool,
    stealth_unsent: bool,
    /// The hub was told this computer makes Enhanced vocals.
    enhances: bool,
    /// This device's making of Tonearm Mixes as last sent, and when.
    dj_sent: Option<(u8, u32, u32)>,
    dj_sent_at: std::time::Instant,
    /// A skip sent as a remote and shown at once: the song it went to, and
    /// until when the active device's states that don't show it yet are
    /// passed over (they came before it heard). Two quick skips then go
    /// two songs on, without the first one's answer pulling the view back.
    shown_skip: Option<(String, std::time::Instant)>,
    /// A song removed from the queue as a remote: kept out of the view until
    /// the active device's state has dropped it too, or the wait runs out.
    shown_removed: Option<(String, std::time::Instant)>,
    volume_set: LevelSet,
    vocals_set: LevelSet,
}

/// A slider of the active device's set here as a remote.
struct LevelSet {
    /// Where the level is in a device's state.
    at: &'static str,
    /// The argument of the `volume` command that sets it.
    arg: &'static str,
    /// Shown at once, and until when over what the active device's states say.
    shown: Option<(f32, std::time::Instant)>,
    /// Not sent yet: a drag moves the slider more often than the hub takes
    /// messages.
    waiting: Option<f32>,
    sent_at: Option<std::time::Instant>,
}

impl LevelSet {
    fn volume() -> LevelSet {
        LevelSet { at: "/volume", arg: "level", shown: None, waiting: None, sent_at: None }
    }

    fn vocals() -> LevelSet {
        LevelSet { at: "/vocals/level", arg: "vocals", shown: None, waiting: None, sent_at: None }
    }

    /// Puts the level set here in `state`, over what the device last said.
    fn show_in(&self, state: &mut Value) {
        if let (Some((level, _)), Some(said)) = (self.shown, state.pointer_mut(self.at)) {
            *said = json!(level);
        }
    }

    fn set(&mut self, level: f32) {
        self.shown = Some((level, std::time::Instant::now() + SKIP_WAIT));
        self.waiting = Some(level);
    }

    /// The level to send now, if one is waiting and the last went long enough ago.
    fn due(&mut self) -> Option<f32> {
        if self.sent_at.is_some_and(|at| at.elapsed() < LEVEL_GAP) {
            return None;
        }
        let level = self.waiting.take()?;
        self.sent_at = Some(std::time::Instant::now());
        Some(level)
    }

    /// Whether the active device's `state` is to be shown as it is again: it
    /// has the level set here, has no slider, or the wait ran out.
    fn settled(&mut self, state: &Value) -> bool {
        let Some((level, until)) = self.shown else { return false };
        let there = state.pointer(self.at).and_then(Value::as_f64).is_none_or(|l| (l as f32 - level).abs() < 0.005);
        let settled = there || std::time::Instant::now() >= until;
        if settled {
            self.shown = None;
        }
        settled
    }
}

/// The least time between a slider's levels sent: the hub takes 50 messages in 10 s.
const LEVEL_GAP: std::time::Duration = std::time::Duration::from_millis(300);

/// How long a skip shown at once waits for the active device to agree.
const SKIP_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

impl Link {
    /// Connects as this device. None when it isn't signed in. `assistant`
    /// as [`Connect::start`] takes it.
    pub fn start(version: &str, assistant: &str) -> Option<Link> {
        Some(Link::with(Connect::start(version, true, assistant)?))
    }

    fn with(live: Connect) -> Link {
        Link {
            live,
            you: String::new(),
            devices: Vec::new(),
            states: HashMap::new(),
            live_now: false,
            pacer: Pacer::default(),
            since: None,
            paused_at: None,
            held_saved: None,
            held_restored: false,
            was_playing: false,
            idle: true,
            remote: None,
            giving_up: None,
            handed: None,
            party: None,
            seat_gone: None,
            kept_adds: KeptAdds::default(),
            party_unsent: false,
            party_sent_at: None,
            lost_at: None,
            told: Vec::new(),
            stealth: false,
            stealth_unsent: false,
            enhances: false,
            dj_sent: None,
            dj_sent_at: std::time::Instant::now(),
            shown_skip: None,
            shown_removed: None,
            volume_set: LevelSet::volume(),
            vocals_set: LevelSet::vocals(),
        }
    }

    /// This device started, joined, left or ended a Party (or was removed,
    /// or found it over): the account's other devices follow.
    /// This computer's lossless library on the home network, for the other
    /// devices (`library_share::advert`).
    pub fn send_library(&self, library: Value) {
        self.live.send_library(library);
    }

    /// Calls `wake` from another thread when [`Link::events`] has something
    /// new, for the app to beat then rather than at its next turn.
    pub fn on_event(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.live.on_event(wake);
    }

    /// See [`Connect::assistant_reply`].
    pub fn assistant_reply(&self, id: &str, reply: Result<(String, Value), String>) {
        self.live.assistant_reply(id, reply);
    }

    pub fn set_party(&mut self, ticket: Option<&Ticket>) {
        let seat = ticket.map(|t| Seat { ticket: t.clone(), device: self.you.clone() });
        if self.party == seat {
            return;
        }
        self.party = seat;
        self.kept_adds = KeptAdds::default();
        if self.live_now {
            self.send_party();
        } else {
            self.party_unsent = true;
        }
    }

    /// This device turned stealth mode on or off: the account's other
    /// devices follow.
    pub fn set_stealth(&mut self, on: bool) {
        if self.stealth == on && !self.stealth_unsent {
            return;
        }
        self.stealth = on;
        if self.live_now {
            self.stealth_unsent = false;
            self.live.send_stealth(on);
        } else {
            self.stealth_unsent = true;
        }
    }

    fn stealth_from_hub(&mut self, on: bool, todo: &mut Vec<Todo>) {
        if self.stealth != on {
            self.stealth = on;
            todo.push(Todo::Stealth(on));
        }
    }

    /// Another device's making of Tonearm Mixes, unless this one is
    /// making them itself.
    fn dj_from_hub(&mut self, making: Option<(u8, u32, u32)>, todo: &mut Vec<Todo>) {
        if crate::dj::own_progress().is_some() {
            return;
        }
        if crate::dj::set_remote(making) {
            todo.push(Todo::DjMaking);
        }
    }

    /// This device's making of Tonearm Mixes, told to the others: each
    /// new part at once, counts at most once a second, and the end.
    fn send_dj(&mut self) {
        if !self.live_now {
            return;
        }
        let own = crate::dj::own_progress();
        if own == self.dj_sent {
            return;
        }
        let new_part = own.map(|p| p.0) != self.dj_sent.map(|p| p.0);
        if new_part || self.dj_sent_at.elapsed() >= std::time::Duration::from_secs(1) {
            self.live.send_dj(own);
            self.dj_sent = own;
            self.dj_sent_at = std::time::Instant::now();
        }
    }

    /// Whether another of the account's devices plays now, so stealth mode
    /// counts the account as playing (it turns off only when all are quiet).
    pub fn others_playing(&self) -> bool {
        self.states.values().any(|state| state["playing"].as_bool() == Some(true))
    }

    fn send_party(&mut self) {
        self.party_unsent = false;
        self.party_sent_at = Some(std::time::Instant::now());
        self.live.send_party(self.party.as_ref().map_or(Value::Null, seat_json));
    }

    /// Whether this device does the host's part of the account's Party:
    /// sends what plays and carries out the guests' requests. Only one
    /// device does: the one that plays for the account (it is no remote),
    /// or, while none does, the one that last did (another only once that
    /// one has been gone for [`SEAT_WAIT`]). True outside a hosted Party,
    /// and before the hub has said anything.
    pub fn holds_party(&self) -> bool {
        if self.remote.is_some() {
            return false;
        }
        match &self.party {
            Some(seat) if seat.ticket.host && self.live_now => self.party_holder(seat) == Some(self.you.as_str()),
            _ => true,
        }
    }

    fn party_holder<'a>(&'a self, seat: &'a Seat) -> Option<&'a str> {
        let since = self.seat_gone.as_ref().filter(|(id, _)| *id == seat.device);
        let gone = since.map_or(std::time::Duration::ZERO, |(_, at)| at.elapsed());
        holder(&seat.device, &self.you, &self.devices, gone)
    }

    /// Asks the device playing the hosted Party to change `setting`. False
    /// when this is that device: the app then changes it itself.
    pub fn set_party_setting(&mut self, setting: &PartySetting) -> bool {
        self.tell_party_device(setting.to_args())
    }

    /// Gives the host's `vote` to the device playing the hosted Party. False
    /// when this is that device: the app then counts it itself.
    pub fn party_vote(&mut self, vote: &Vote) -> bool {
        self.tell_party_device(json!({ "party_vote": vote.to_args() }))
    }

    /// Has the device playing the hosted Party take out the songs `who`
    /// queued. False when this is that device: the app then does it itself.
    pub fn party_take_out(&mut self, who: &crate::party::Adder) -> bool {
        self.tell_party_device(json!({ "party_take_out": { "added_by": who.name, "added_by_id": who.id } }))
    }

    fn tell_party_device(&mut self, args: Value) -> bool {
        if self.holds_party() {
            return false;
        }
        let playing = self.remote.as_ref().map(|r| r.id.as_str());
        if let Some(device) = playing.or_else(|| self.party_holder(self.party.as_ref()?)) {
            self.live.command(device, "volume", args);
        }
        true
    }

    /// The account's Party, from the hub: the app follows when it changed.
    fn party_from_hub(&mut self, seat: Option<Seat>, todo: &mut Vec<Todo>) {
        if same_party(self.party.as_ref(), seat.as_ref()) {
            // Only which device plays it may have changed.
            self.party = seat;
            return;
        }
        todo.push(Todo::Party(seat.as_ref().map(|s| s.ticket.clone())));
        self.party = seat;
        self.kept_adds = KeptAdds::default();
    }

    /// A guest's `add` in the hosted Party, heard while another device plays
    /// it: kept a while in case that one is offline and misses it.
    pub fn keep_party_add(&mut self, from: &str, from_name: &str, args: &Value) {
        self.kept_adds.keep(json!({ "from": from, "from_name": from_name, "args": args }));
    }

    /// Hands over the adds kept, once the device they were for is back or
    /// another plays the Party: this one, as commands of its own.
    fn give_kept_adds(&mut self, todo: &mut Vec<Todo>) {
        let Some(device) = self.party.as_ref().filter(|s| s.ticket.host && self.live_now).map(|s| s.device.clone()) else { return };
        self.kept_adds.settle(self.states.get(&device));
        let here = self.holds_party();
        for add in self.kept_adds.due(self.seat_gone.is_some(), here) {
            if here {
                todo.extend(Command::party_add(&add).map(Todo::Command));
            } else {
                self.live.command(&device, "volume", json!({ "party_add": add }));
            }
        }
    }

    /// Keeps `seat_gone` true to who is online.
    fn watch_seat(&mut self) {
        let device = self.party.as_ref().map(|s| s.device.clone()).unwrap_or_default();
        if self.devices.iter().any(|d| d.id == device) {
            self.seat_gone = None;
        } else if self.seat_gone.as_ref().is_none_or(|(id, _)| *id != device) {
            self.seat_gone = Some((device, std::time::Instant::now()));
        }
    }

    /// Connected and welcomed.
    pub fn is_live(&self) -> bool {
        self.live_now
    }

    pub fn server_now(&self) -> u64 {
        self.live.server_now().unwrap_or_else(party::now_ms)
    }

    /// The active device, while this one is its remote.
    pub fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }

    /// What came from the hub since the last call, kept here where it is
    /// about who plays what, and the rest for the app to carry out.
    pub fn events(&mut self) -> Vec<Todo> {
        let mut todo = std::mem::take(&mut self.told);
        self.send_dj();
        for event in self.live.events() {
            match event {
                Event::Welcome { you, devices, states, party, stealth, dj } => {
                    // Making here, it's this device's making the others hear.
                    self.dj_sent = None;
                    self.dj_from_hub(dj, &mut todo);
                    self.states = states.into_iter().filter(|(id, _)| *id != you).collect();
                    self.you = you;
                    self.devices = devices;
                    crate::library_share::learn(&self.devices, &self.you);
                    self.live_now = true;
                    self.lost_at = None;
                    self.pacer.reset();
                    if self.party_unsent {
                        // What this device did while away counts over what the hub kept.
                        if let Some(seat) = self.party.as_mut() {
                            seat.device = self.you.clone();
                        }
                        self.send_party();
                    } else {
                        self.party_from_hub(seat_from(&party), &mut todo);
                    }
                    if self.stealth_unsent {
                        self.stealth_unsent = false;
                        self.live.send_stealth(self.stealth);
                    } else if self.stealth && !stealth && self.devices.iter().all(|d| d.id == self.you) {
                        // The server lets go of it with the last device, so a
                        // dropped connection isn't someone turning it off.
                        self.live.send_stealth(true);
                    } else {
                        self.stealth_from_hub(stealth, &mut todo);
                    }
                }
                Event::Party(party) => self.party_from_hub(seat_from(&party), &mut todo),
                Event::Stealth(on) => self.stealth_from_hub(on, &mut todo),
                Event::Settings { from } => {
                    if from != self.you {
                        todo.push(Todo::SyncSettings);
                    }
                }
                Event::Dj(making) => self.dj_from_hub(making, &mut todo),
                Event::Devices(devices) => {
                    self.states.retain(|id, _| devices.iter().any(|d| &d.id == id));
                    self.devices = devices;
                    crate::library_share::learn(&self.devices, &self.you);
                }
                Event::State { from, state } if from != self.you => {
                    if state.is_object() {
                        self.states.insert(from, state);
                    } else {
                        self.states.remove(&from);
                    }
                }
                Event::State { .. } => {}
                Event::Command { command, args, .. } => {
                    // A remote has nothing of its own playing to change.
                    if self.remote.is_some() {
                        continue;
                    }
                    if let Some(level) = vocals_from(&command, &args) {
                        karaoke::set_level(level);
                    } else {
                        todo.extend(Command::from_device(&command, &args).map(Todo::Command));
                    }
                }
                Event::GetReady { video_id } => todo.push(Todo::GetReady(video_id)),
                Event::GiveUp { to_name, .. } => todo.push(Todo::GiveUp { to_name }),
                Event::TakeOver(hand) => {
                    if let Some(level) = hand.vocals {
                        karaoke::set_own_level(level);
                    }
                    todo.push(Todo::TakeOver(hand));
                }
                Event::TakeOverCancelled => todo.push(Todo::TakeOverCancelled),
                Event::Released { .. } => {
                    self.giving_up = None;
                    self.handed = None;
                    self.since = None;
                    self.paused_at = None;
                    clear_hold();
                    self.was_playing = false;
                    todo.push(Todo::Released);
                }
                Event::CarryOn => {
                    self.handed = None;
                    todo.push(Todo::CarryOn { play: self.giving_up.take() == Some(true) });
                }
                // The server's own limits say nothing the user can act on.
                Event::Refused(message) if message == "message too large" && self.handed.is_some() => {
                    if let Some((session, line, playing, position_ms)) = self.handed.take() {
                        self.live.hand_off(&session.fitted(MAX_LIST_BYTES), &line, playing, position_ms);
                    }
                }
                Event::Refused(message) if message == "slow down" || message == "message too large" => {
                    crate::audio::note(&format!("Tonearm Connect refused a message: {message}"));
                }
                Event::Refused(message) => {
                    todo.push(Todo::Refused(crate::account::sentence(&message)));
                }
                Event::Reconnecting => {
                    self.live_now = false;
                    self.lost_at.get_or_insert_with(std::time::Instant::now);
                    self.party_unsent |= self.party_sent_at.is_some_and(|at| at.elapsed() < MAYBE_LOST);
                }
                Event::SignedOut => todo.push(Todo::SignedOut),
                Event::Friends(update) => todo.push(Todo::Friends(update)),
                Event::Enhance(song) => todo.push(Todo::Enhance(song)),
                Event::Enhanced { id, title, problem } => {
                    if problem.is_empty() {
                        crate::karaoke::ask_soon(&id);
                    }
                    todo.push(Todo::Enhanced(enhanced_line(&title, &problem)));
                }
                Event::AssistantCall { id, tool, arguments } => todo.push(Todo::AssistantCall { id, tool, arguments }),
            }
        }
        self.watch_seat();
        self.give_kept_adds(&mut todo);
        todo
    }

    /// Each beat, after [`Link::events`]: what this device plays itself
    /// (from [`state`]; ignored while a remote) and whether it plays now.
    /// Works out who is active, sends this device's state when due, and
    /// says how this device stands. `may_be_remote` false keeps this device
    /// on its own (a Party has its player).
    pub fn step(&mut self, mine: Value, playing: bool, may_be_remote: bool) -> Role {
        if !self.live_now {
            // The other device out of reach for a while, this one is its own
            // again rather than a remote that does nothing.
            if self.remote.is_some() && self.lost_at.is_some_and(|at| at.elapsed() >= REMOTE_WAIT) {
                self.remote = None;
                crate::mix_report::set_remote(None);
                return Role::LeftRemote;
            }
            return if self.remote.is_some() { Role::Remote { changed: false } } else { Role::Own };
        }
        // A guest's devices all show the host: none plays for the account.
        let guest = self.party.as_ref().is_some_and(|s| !s.ticket.host);
        let may_be_remote = may_be_remote && !guest;
        let playing = playing && !guest;
        let mut mine = if self.remote.is_some() || guest { Value::Null } else { mine };
        let now = self.server_now();
        if self.remote.is_none() {
            // Opened again soon after it last played (quit, or swept away
            // mid song): it still holds playback, as it did before.
            if !self.held_restored && !mine.is_null() {
                self.held_restored = true;
                if let Some((since, until)) = load_hold().filter(|_| self.since.is_none() && !playing) {
                    if now.saturating_sub(until) < connect::HOLD_MS {
                        self.since = Some(since);
                        self.paused_at = Some(until);
                    }
                }
            }
            if playing && !self.was_playing {
                self.since = Some(now);
                self.paused_at = None;
                self.save_hold(now, true);
            } else if !playing && self.was_playing {
                self.paused_at = Some(now);
                self.save_hold(now, true);
            } else if playing {
                // Now and then while playing, so a quit mid song counts from about then.
                self.save_hold(now, false);
            }
            self.was_playing = playing;
            if mine.is_null() {
                self.since = None;
                self.paused_at = None;
            }
            if let Some(map) = mine.as_object_mut() {
                if let Some(since) = self.since {
                    map.insert("since".into(), json!(since));
                }
                if let Some(at) = self.paused_at.filter(|_| !playing) {
                    map.insert("paused_at".into(), json!(at));
                }
            }
        }
        self.idle = mine.is_null();
        // The shared clock matters only while a song plays somewhere: here
        // (its `since` and its place's stamp) or on a device shown here.
        let played_elsewhere = self.states.values().any(|s| s["playing"].as_bool() == Some(true));
        self.live.clock_needed(playing || played_elsewhere);
        let top = {
            let all = self.states.iter().map(|(id, s)| (id.as_str(), s)).chain([(self.you.as_str(), &mine)]);
            connect::active(all, now).map(str::to_string)
        };
        // Playing for the account, this device plays its Party too.
        if top.as_deref() == Some(self.you.as_str()) {
            if let Some(seat) = self.party.as_mut().filter(|s| s.ticket.host && s.device != self.you) {
                seat.device = self.you.clone();
                self.send_party();
            }
        }
        let active = top.filter(|id| *id != self.you && may_be_remote);
        let role = match active {
            Some(id) => {
                let state = self.states.get(&id).cloned().unwrap_or(Value::Null);
                let became = self.remote.is_none();
                if self.remote.as_ref().is_none_or(|r| r.id != id) {
                    self.volume_set = LevelSet::volume();
                    self.vocals_set = LevelSet::vocals();
                }
                let mut changed = self.remote.as_ref().is_none_or(|r| r.id != id || r.seen != state);
                changed |= self.volume_set.settled(&state);
                changed |= self.vocals_set.settled(&state);
                // A skip shown at once stays until the device's state has
                // its song (or the wait runs out, or another device plays).
                if let Some((want, until)) = &self.shown_skip {
                    let same = self.remote.as_ref().is_some_and(|r| r.id == id);
                    let there = party::song_from(&state["song"]).and_then(|s| s.video_id).as_deref() == Some(want.as_str());
                    if there || !same || std::time::Instant::now() >= *until {
                        self.shown_skip = None;
                        // The device's own state again, even one unchanged
                        // since the skip (it never heard it).
                        changed = true;
                    } else {
                        changed = false;
                    }
                }
                if changed {
                    let mut remote = self.remote_of(id, state);
                    if let Some(old) = self.remote.as_ref().filter(|r| r.id == remote.id) {
                        remote.earlier = earlier_from(old, remote.before.as_ref());
                    }
                    if let Some((gone, until)) = &self.shown_removed {
                        let at = remote.songs.iter().skip(1).position(|s| s.video_id.as_deref() == Some(gone.as_str()));
                        match at {
                            Some(at) if std::time::Instant::now() < *until => {
                                remote.songs.remove(at + 1);
                                if let Some(next) = remote.state["next"].as_array_mut() {
                                    if at < next.len() {
                                        next.remove(at);
                                    }
                                }
                            }
                            _ => self.shown_removed = None,
                        }
                    }
                    self.volume_set.show_in(&mut remote.state);
                    self.vocals_set.show_in(&mut remote.state);
                    // However playback comes here next, it sounds as it does
                    // there.
                    if let Some(level) = own_vocals(&remote.state) {
                        karaoke::set_own_level(level);
                    }
                    self.remote = Some(remote);
                }
                if let (Some(clock), Some(now)) = (self.remote.as_mut().and_then(|r| r.clock.as_mut()), self.live.server_now()) {
                    changed |= clock.catch_up(now);
                }
                self.send_levels();
                if became {
                    self.since = None;
                    self.paused_at = None;
                    clear_hold();
                    self.was_playing = false;
                    mine = Value::Null;
                    self.idle = true;
                    Role::BecameRemote
                } else {
                    Role::Remote { changed }
                }
            }
            None if self.remote.take().is_some() => Role::LeftRemote,
            None => Role::Own,
        };
        if matches!(role, Role::BecameRemote | Role::Remote { changed: true } | Role::LeftRemote) {
            crate::mix_report::set_remote(self.remote.as_ref().map(|r| &r.state));
        }
        if self.pacer.due(&mine) {
            self.live.send_state(mine);
        }
        role
    }

    fn remote_of(&self, id: String, state: Value) -> Remote {
        let device = self.devices.iter().find(|d| d.id == id);
        let songs: Vec<Item> = party::state_songs(&state).into_iter().map(|(item, _)| item).collect();
        let clock = (!songs.is_empty()).then(|| Clock::of_at(&state, false, self.live.server_now()));
        Remote {
            name: device.map_or_else(|| "Another device".into(), |d| d.name.clone()),
            kind: device.map(|d| d.kind.clone()).unwrap_or_default(),
            id,
            before: party::song_from(&state["before"]),
            seen: state.clone(),
            earlier: Vec::new(),
            state,
            clock,
            songs,
        }
    }

    /// While a remote without a connection, says so: true, and nothing is
    /// shown as done.
    fn out_of_reach(&mut self) -> bool {
        let Some(remote) = self.remote.as_ref().filter(|_| !self.live_now) else { return false };
        let words = format!("Couldn't reach {}. Check your connection.", remote.name);
        if !self.told.iter().any(|t| matches!(t, Todo::Refused(_))) {
            self.told.push(Todo::Refused(words));
        }
        true
    }

    /// While a remote, sends `command` to the active device and shows it
    /// at once (play, pause, seek, shuffle, repeat, volume). False unless a
    /// remote: the app then does it itself.
    pub fn remote_command(&mut self, command: &str, args: Value) -> bool {
        if self.out_of_reach() {
            return true;
        }
        let Some(remote) = self.remote.as_mut() else { return false };
        match command {
            "play" | "pause" | "seek" => {
                if let Some(clock) = remote.clock.as_mut() {
                    match command {
                        "play" => clock.expect(None, Some(true)),
                        "pause" => clock.expect(None, Some(false)),
                        _ => clock.expect(args["ms"].as_u64(), None),
                    }
                }
            }
            "shuffle" => remote.state["shuffle"] = args["on"].clone(),
            "repeat" => remote.state["repeat"] = args["mode"].clone(),
            // A device that keeps its volume to itself gets none sent.
            "volume" if remote.volume().is_none() => return true,
            "volume" => {
                if let Some(level) = args["level"].as_f64() {
                    self.volume_set.set(level as f32);
                    self.volume_set.show_in(&mut remote.state);
                    self.send_levels();
                }
                return true;
            }
            // Skips show at once too, from what the device last said (see
            // `shown_skip`). Previous past the first seconds starts the
            // song again, as the device will.
            "next" => {
                if let Some(want) = remote.show_next() {
                    self.shown_skip = Some((want, std::time::Instant::now() + SKIP_WAIT));
                }
            }
            "previous" => {
                let back = args["song"].as_bool() == Some(true)
                    || remote.clock.as_ref().is_some_and(|c| c.position_ms() <= crate::queue::RESTART_AFTER_MS);
                if !back {
                    if let Some(clock) = remote.clock.as_mut() {
                        clock.expect(Some(0), None);
                    }
                } else if let Some(want) = remote.show_back() {
                    self.shown_skip = Some((want, std::time::Instant::now() + SKIP_WAIT));
                }
            }
            _ => {}
        }
        let remote = self.remote.as_ref().expect("a remote");
        self.live.command(&remote.id, command, args);
        true
    }

    /// The Vocals slider moved while a remote: shown at once, and set on the
    /// active device. False unless a remote.
    pub fn remote_vocals(&mut self, level: f32) -> bool {
        if self.out_of_reach() {
            return true;
        }
        let Some(remote) = self.remote.as_mut() else { return false };
        if remote.vocals().is_some() {
            let level = level.clamp(0.0, 1.0);
            self.vocals_set.set(level);
            self.vocals_set.show_in(&mut remote.state);
            self.send_levels();
        }
        true
    }

    /// Turns the active device's singing off, or back to where it was. False
    /// unless a remote.
    pub fn remote_toggle_vocals(&mut self) -> bool {
        let Some(remote) = self.remote.as_ref() else { return false };
        remote.vocals().is_none_or(|v| self.remote_vocals(karaoke::toggle_from(v.level)))
    }

    fn send_levels(&mut self) {
        let Some(remote) = self.remote.as_ref() else { return };
        for set in [&mut self.volume_set, &mut self.vocals_set] {
            if let Some(level) = set.due() {
                self.live.command(&remote.id, "volume", json!({ set.arg: level }));
            }
        }
    }

    /// Remove from queue while a remote: the song at `index` in
    /// [`Remote::songs`] (never 0, the one playing) goes from the view at
    /// once, and the active device is asked to take it out.
    pub fn remote_remove(&mut self, index: usize) -> bool {
        if self.out_of_reach() {
            return true;
        }
        let Some(remote) = self.remote.as_mut() else { return false };
        if index == 0 || index >= remote.songs.len() {
            return true;
        }
        let item = remote.songs.remove(index);
        if let Some(next) = remote.state["next"].as_array_mut() {
            if index - 1 < next.len() {
                next.remove(index - 1);
            }
        }
        self.remote_command("remove", json!({ "item": party::song_json(&item), "index": index - 1 }))
    }

    /// Undoes [`Link::remote_remove`]: `item` goes back to `index` in the view
    /// at once, and the active device is asked to play it next, then to move
    /// it there, which every version knows.
    pub fn remote_put_back(&mut self, item: Item, index: usize) -> bool {
        if self.out_of_reach() {
            return true;
        }
        let Some(remote) = self.remote.as_mut() else { return false };
        let index = index.clamp(1, remote.songs.len().max(1));
        let song = party::song_json(&item);
        remote.songs.insert(index.min(remote.songs.len()), item);
        if let Some(next) = remote.state["next"].as_array_mut() {
            next.insert((index - 1).min(next.len()), song.clone());
        }
        self.remote_command("add", json!({ "item": song, "next": true }));
        index == 1 || self.remote_command("move", json!({ "item": song, "from": 0, "to": index - 1 }))
    }

    /// A drag in the queue while a remote: the song at `from` in
    /// [`Remote::songs`] goes to `to` (neither 0, the one playing) in the view
    /// at once, and the active device is asked to move it too.
    pub fn remote_move(&mut self, from: usize, to: usize) -> bool {
        if self.out_of_reach() {
            return true;
        }
        let Some(remote) = self.remote.as_mut() else { return false };
        let len = remote.songs.len();
        if from == 0 || to == 0 || from >= len || to >= len || from == to {
            return true;
        }
        let item = remote.songs.remove(from);
        remote.songs.insert(to, item.clone());
        if let Some(next) = remote.state["next"].as_array_mut() {
            if from - 1 < next.len() && to - 1 < next.len() {
                let song = next.remove(from - 1);
                next.insert(to - 1, song);
            }
        }
        self.remote_command("move", json!({ "item": party::song_json(&item), "from": from - 1, "to": to - 1 }))
    }

    /// A remote's play/pause button: the opposite of what the active device does.
    pub fn remote_toggle(&mut self) -> bool {
        let Some(playing) = self.remote.as_ref().map(Remote::playing) else { return false };
        self.remote_command(if playing { "pause" } else { "play" }, json!({}))
    }

    /// A remote's shuffle button: the active device's shuffle turned over.
    pub fn remote_shuffle(&mut self) -> bool {
        let Some(on) = self.remote.as_ref().map(|r| !r.shuffle()) else { return false };
        self.remote_command("shuffle", json!({ "on": on }))
    }

    /// A remote's repeat button: the active device's next repeat mode.
    pub fn remote_repeat(&mut self) -> bool {
        let Some(mode) = self.remote.as_ref().map(|r| r.repeat().next().number()) else { return false };
        self.remote_command("repeat", json!({ "mode": mode }))
    }

    /// A song picked while a remote: from its queue by place (0 is the one
    /// playing), with `index`, or from anywhere else.
    pub fn remote_play(&mut self, item: &Item, index: Option<usize>) -> bool {
        let mut args = json!({ "item": party::song_json(item) });
        if let Some(index) = index {
            if index == 0 {
                return self.remote.is_some();
            }
            args["index"] = json!(index - 1);
        }
        self.remote_command("play_item", args)
    }

    /// A song picked from a list while a remote: the active device plays the
    /// list from it, `start_ms` into the song and mixed with `mix` (see
    /// [`Command::PlayList`]). Every song must have a video id.
    pub fn remote_play_list(
        &mut self,
        items: &[Item],
        index: usize,
        start_ms: Option<u64>,
        mix: bool,
        transition: Option<&Settings>,
        preview: bool,
        from: &PlayingFrom,
    ) -> bool {
        let Some(item) = items.get(index) else { return self.remote.is_some() };
        // With where it came from it is a queue of its own, as a song's radio,
        // in place of the one there; without, it only goes into that one.
        if items.len() == 1 && start_ms.is_none() && !mix && transition.is_none() && *from == PlayingFrom::default() {
            return self.remote_play(item, None);
        }
        let (list, at) = list_window(items, index);
        let mut args = json!({ "item": party::song_json(item), "list": list, "at": at });
        if let Some(ms) = start_ms {
            args["start_ms"] = json!(ms);
        }
        if mix {
            args["mix"] = json!(true);
        }
        if let Some(settings) = transition {
            args["transition"] = json!(settings.to_json());
        }
        if preview {
            args["preview"] = json!(true);
        }
        if *from != PlayingFrom::default() {
            args["from"] = from.to_json();
        }
        self.remote_command("play_item", args)
    }

    /// The editor that started a preview on the active device closed: it puts
    /// its queue back. True when there is a device to tell.
    pub fn remote_end_preview(&mut self) -> bool {
        self.remote_command("end_preview", json!({}))
    }

    /// Play next or Add to queue while a remote: what to tell the user, or
    /// None unless a remote.
    pub fn remote_add(&mut self, item: &Item, next: bool) -> Option<String> {
        let name = self.remote.as_ref()?.name.clone();
        if !self.live_now {
            return Some(format!("Couldn't reach {name}. Check your connection."));
        }
        self.remote_command("add", json!({ "item": party::song_json(item), "next": next }));
        Some(if next {
            format!("{} plays next on {name}", item.title)
        } else {
            format!("Added {} to the queue on {name}", item.title)
        })
    }

    /// Whether this computer makes Enhanced vocals for the account.
    pub fn set_enhances(&mut self, on: bool) {
        if std::mem::replace(&mut self.enhances, on) != on {
            self.live.send_enhances(on);
        }
    }

    /// Asks the account's computers for Enhanced vocals of `song`: what to
    /// tell the user.
    pub fn enhance(&self, song: &Item) -> String {
        if !self.live_now {
            return "Tonearm Connect isn't connected".into();
        }
        self.live.enhance(song);
        match self.devices.iter().find(|d| d.enhances) {
            Some(computer) => format!("Enhancing {} on {}", song.title, computer.name),
            None => format!("{} is enhanced once your computer has Tonearm open", song.title),
        }
    }

    /// The answer to [`Todo::Enhance`]: made, or why it can't be.
    pub fn enhanced(&self, id: &str, problem: &str) {
        self.live.send_enhanced(id, problem);
    }

    /// The Devices panel's lines: this device first while a remote, then
    /// the other online devices but the active one.
    pub fn rows(&self) -> Vec<Row> {
        let remote = self.remote.as_ref().map(|r| r.id.as_str());
        let mut rows = Vec::new();
        if remote.is_some() {
            rows.push(Row { id: None, name: String::new(), line: "Move playback here".into(), kind: String::new() });
        }
        for device in self.devices.iter().filter(|d| d.id != self.you && Some(d.id.as_str()) != remote) {
            let line = if device.can_play { playing_line(self.states.get(&device.id)) } else { "Remote only".into() };
            rows.push(Row { id: Some(device.id.clone()), name: device.name.clone(), line, kind: device.kind.clone() });
        }
        rows
    }

    /// Moves playback to the device of a row from [`Link::rows`]: from the
    /// active device, which is this one unless a remote. What to tell the user.
    pub fn move_to(&self, row: &Row) -> String {
        let from = self.remote.as_ref().map_or(self.you.as_str(), |r| r.id.as_str());
        if self.remote.is_none() && self.idle {
            return "Nothing is playing to move".into();
        }
        if !self.live_now {
            return "Tonearm Connect isn't connected. Check your connection.".into();
        }
        let to = row.id.as_deref().unwrap_or(&self.you);
        self.live.transfer(from, to);
        match row.id {
            None => "Moving here…".into(),
            Some(_) => format!("Moving to {}…", row.name),
        }
    }

    /// The answer to [`Todo::GiveUp`]: what this device played and where it
    /// came from, for the new one.
    pub fn give_up(&mut self, session: &Session, line: &PlayingFrom, playing: bool, position_ms: u64) {
        self.giving_up = Some(playing);
        self.handed = Some((session.clone(), line.clone(), playing, position_ms));
        self.live.hand_off(session, line, playing, position_ms);
    }

    /// After carrying out [`Todo::TakeOver`]: this device is active now.
    pub fn took_over(&mut self, playing: bool) {
        self.remote = None;
        crate::mix_report::set_remote(None);
        let now = self.server_now();
        self.since = Some(now);
        // Moved here paused, it holds playback for a while as if it paused here.
        self.paused_at = (!playing).then_some(now);
        self.save_hold(now, true);
        self.was_playing = playing;
        self.pacer.reset();
    }

    /// Keeps this device's hold for when the app opens again: when it
    /// started playing, and until when it played (now, while it still does).
    /// `force` saves at once; otherwise at most every [`HOLD_SAVE_EVERY`].
    fn save_hold(&mut self, now: u64, force: bool) {
        if !force && self.held_saved.is_some_and(|t| t.elapsed() < HOLD_SAVE_EVERY) {
            return;
        }
        let Some(since) = self.since else { return };
        self.held_saved = Some(std::time::Instant::now());
        let until = self.paused_at.unwrap_or(now);
        crate::store::save_soon(HOLD_KEY, &json!({ "since": since, "until": until }).to_string());
    }
}

/// How long a remote waits for a lost connection before it is its own again.
const REMOTE_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// How long before a connection was found lost what it sent may not have
/// arrived.
const MAYBE_LOST: std::time::Duration = std::time::Duration::from_secs(60);

/// Where this device's hold on playback is kept between runs of the app.
const HOLD_KEY: &str = "connect-hold";
/// How often the hold is saved while playing.
const HOLD_SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// The hold kept from the last run: when it started playing, and until when.
fn load_hold() -> Option<(u64, u64)> {
    let v: Value = serde_json::from_str(&crate::store::load(HOLD_KEY)?).ok()?;
    Some((v["since"].as_u64()?, v["until"].as_u64()?))
}

/// This device no longer holds playback: another plays, or it moved away.
fn clear_hold() {
    crate::store::clear(HOLD_KEY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::LIST_BEFORE;

    #[test]
    fn commands_are_read_from_their_names_and_arguments() {
        assert!(matches!(Command::parse("seek", &json!({"ms": 5000})), Some(Command::Seek(5000))));
        assert!(matches!(Command::parse("volume", &json!({"level": 2.0})), Some(Command::Volume(v)) if v == 1.0));
        assert!(matches!(Command::parse("repeat", &json!({"mode": 2})), Some(Command::Repeat(Repeat::One))));
        // Only the account's own devices switch the version, not a Party.
        assert!(matches!(Command::from_device("switch_version", &json!({})), Some(Command::SwitchVersion)));
        assert!(Command::parse("switch_version", &json!({})).is_none());
        assert!(Command::parse("shuffle", &json!({})).is_none());
        let item = json!({"item": {"video_id": "abc", "title": "Guide light"}, "index": 2});
        let Some(Command::PlayItem { item, index }) = Command::parse("play_item", &item) else { panic!() };
        assert_eq!((item.video_id.as_deref(), index), (Some("abc"), Some(2)));
        assert!(Command::parse("something new", &json!({})).is_none());
    }

    #[test]
    fn a_long_list_is_cut_to_fit_around_the_picked_song() {
        let items: Vec<Item> = (0..2000)
            .map(|n| Item { video_id: Some(format!("video{n}")), title: "A song title".repeat(4), ..Default::default() })
            .collect();
        let (list, at) = list_window(&items, 900);
        assert_eq!(at, LIST_BEFORE);
        assert_eq!(list[at]["video_id"], "video900");
        assert!(list.len() > 100 && Value::Array(list.clone()).to_string().len() <= MAX_LIST_BYTES + 1);
        // At the end of the list, the room goes to songs before.
        let (end, at) = list_window(&items, 1999);
        assert!(at > LIST_BEFORE && at == end.len() - 1);
        let (all, at) = list_window(&items[..5], 3);
        assert_eq!((all.len(), at), (5, 3));
    }

    #[test]
    fn a_list_sent_is_playing_once_its_song_is() {
        let items: Vec<Item> = ["a", "b"].iter().map(|id| Item { video_id: Some(id.to_string()), ..Item::default() }).collect();
        let asked = |song: &str| Asked::new("list", &items, Some(song.to_string()));
        // The song before it plays on until the device has the list.
        let mut list = asked("old");
        assert!(list.plays(Some("old")) && list.key().is_none());
        assert!(list.plays(Some("a")) && list.key() == Some("list"));
        assert!(list.plays(Some("b")));
        // Something else was picked there.
        assert!(!list.plays(Some("other")));
        // A video the device plays as its song is still the list.
        let mut swapped = asked("old");
        assert!(swapped.plays(Some("a as a song")) && swapped.key() == Some("list"));
        // A song of the list already playing: no song change to wait for.
        assert_eq!(asked("a").key(), Some("list"));
    }

    #[test]
    fn only_a_device_may_send_a_list() {
        let args = json!({"item": {"video_id": "b"}, "list": [{"video_id": "a"}, {"video_id": "b"}], "at": 1});
        let Some(Command::PlayList { items, index, start_ms, mix, transition, preview, from }) = Command::from_device("play_item", &args) else { panic!() };
        assert_eq!((items.len(), index, start_ms, mix, transition, preview), (2, 1, None, false, None, false));
        assert_eq!(from, PlayingFrom::default());
        // Where it came from goes with it.
        let mix = PlayingFrom::page("RDTMAK5uy_x", "Raw Intensity");
        let mut named = args.clone();
        named["from"] = mix.to_json();
        assert!(matches!(Command::from_device("play_item", &named), Some(Command::PlayList { from, .. }) if from == mix));
        // One song with it is a list too: its own radio.
        let alone = json!({"item": {"video_id": "b"}, "list": [{"video_id": "b"}], "at": 0, "from": PlayingFrom::radio("so good").to_json()});
        assert!(matches!(Command::from_device("play_item", &alone), Some(Command::PlayList { items, from, .. }) if items.len() == 1 && from.name == "so good Radio"));
        // A transition's play button: from a place in the song, mixed.
        let mut from_place = args.clone();
        from_place["start_ms"] = json!(184_500);
        from_place["mix"] = json!(true);
        let Some(Command::PlayList { start_ms, mix, .. }) = Command::from_device("play_item", &from_place) else { panic!() };
        assert_eq!((start_ms, mix), (Some(184_500), true));
        // A mix editor's preview: its choices, saved or not, go with it.
        let edited = Settings::preset(crate::transition::Preset::Cut);
        from_place["transition"] = json!(edited.to_json());
        let Some(Command::PlayList { transition, .. }) = Command::from_device("play_item", &from_place) else { panic!() };
        assert_eq!(transition, Some(edited));
        // Marked as only a preview, it says so, and the end of one parses.
        from_place["preview"] = json!(true);
        let Some(Command::PlayList { preview, .. }) = Command::from_device("play_item", &from_place) else { panic!() };
        assert!(preview);
        assert!(matches!(Command::parse("end_preview", &json!({})), Some(Command::EndPreview)));
        assert!(matches!(Command::parse("play_item", &args), Some(Command::PlayItem { .. })));
        // A list that doesn't hold the song where it says is left alone.
        let wrong = json!({"item": {"video_id": "b"}, "list": [{"video_id": "a"}], "at": 0});
        assert!(matches!(Command::from_device("play_item", &wrong), Some(Command::PlayItem { .. })));
    }

    #[test]
    fn a_state_is_null_with_nothing_queued() {
        assert!(state(None, None, &[], false, 0, 0, Some(1.0), false, Repeat::Off, 0).is_null());
        let song = Item { title: "A".into(), video_id: Some("a".into()), ..Default::default() };
        let s = state(Some(&song), None, &[song.clone()], true, 1000, 200_000, Some(0.5), true, Repeat::All, 0);
        assert_eq!((s["playing"].as_bool(), s["repeat"].as_i64(), s["next"].as_array().map(Vec::len)), (Some(true), Some(1), Some(1)));
        // A phone keeps its volume to itself: remotes grey theirs out.
        let s = state(Some(&song), None, &[], true, 0, 200_000, None, false, Repeat::Off, 5000);
        assert!(s["volume"].is_null());
        // A wild delay is not believed.
        assert_eq!(s["heard_ms"].as_u64(), Some(MAX_HEARD_MS));
    }

    #[test]
    fn only_a_device_may_set_the_partys_settings() {
        for setting in [PartySetting::Mode(Mode::Turns), PartySetting::SharedPause(false)] {
            let args = setting.to_args();
            assert!(matches!(Command::from_device("volume", &args), Some(Command::Party(read)) if read == setting));
            // A Party guest's, and a device too old for it, leave it be.
            assert!(Command::parse("volume", &args).is_none());
        }
        let vote = Vote { video_id: "a".into(), skip: false, on: true };
        let args = json!({ "party_vote": vote.to_args() });
        assert!(matches!(Command::from_device("volume", &args), Some(Command::PartyVote(read)) if read == vote));
        assert!(Command::parse("volume", &args).is_none());
        let args = json!({ "party_take_out": { "added_by": "Sam", "added_by_id": "m1" } });
        assert!(matches!(Command::from_device("volume", &args), Some(Command::PartyTakeOut(who)) if who.name == "Sam" && who.id == "m1"));
        assert!(Command::parse("volume", &args).is_none());
        assert!(matches!(Command::from_device("volume", &json!({ "level": 0.5 })), Some(Command::Volume(_))));
    }

    #[test]
    fn only_a_device_may_set_the_partys_turn_order() {
        let setting = PartySetting::Turns(Turns::said_in(&json!({ "turns": ["m2", "h", "m1"] })).unwrap());
        let args = setting.to_args();
        assert_eq!(args, json!({ "party_turns": ["m2", "h", "m1"] }));
        assert!(matches!(Command::from_device("volume", &args), Some(Command::Party(read)) if read == setting));
        assert!(Command::parse("volume", &args).is_none());
        assert!(PartySetting::from_args(&json!({ "party_turns": [] })).is_none());
    }

    #[test]
    fn only_a_device_may_set_the_vocals() {
        let args = json!({"vocals": 0.25});
        assert_eq!(vocals_from("volume", &args), Some(0.25));
        assert_eq!(vocals_from("volume", &json!({"vocals": 7})), Some(1.0));
        assert_eq!(vocals_from("volume", &json!({"level": 0.5})), None);
        assert_eq!(vocals_from("seek", &args), None);
        // A Party guest's commands, and an app too old for it, read nothing.
        assert!(Command::parse("volume", &args).is_none());
    }

    #[test]
    fn vocals_set_from_a_remote_hold_until_the_device_has_them() {
        let said = |level: f32| json!({"vocals": {"level": level}});
        let mut set = LevelSet::vocals();
        assert!(!set.settled(&said(1.0)));
        // The first goes at once; a drag's next ones wait, the last of them kept.
        set.set(0.8);
        assert_eq!(set.due(), Some(0.8));
        set.set(0.6);
        set.set(0.3);
        assert_eq!(set.due(), None);
        set.sent_at = std::time::Instant::now().checked_sub(LEVEL_GAP);
        assert_eq!(set.due(), Some(0.3));
        assert_eq!(set.due(), None);
        // The answer to the first doesn't pull the slider back.
        assert!(!set.settled(&said(0.8)));
        assert!(set.settled(&said(0.3)));
        assert!(set.shown.is_none());
        // A device that never takes it (too slow) shows its own again.
        set.set(0.5);
        set.shown = Some((0.5, std::time::Instant::now()));
        assert!(set.settled(&said(1.0)));
    }

    #[test]
    fn skips_show_at_once() {
        assert!(matches!(Command::parse("previous", &json!({"song": true})), Some(Command::Back)));
        assert!(matches!(Command::parse("previous", &json!({})), Some(Command::Previous)));
        let song = |id: &str| Item { title: id.to_uppercase(), video_id: Some(id.into()), ..Default::default() };
        let (a, b, c) = (song("a"), song("b"), song("c"));
        let state = state(Some(&b), Some(&a), &[c.clone()], true, 90_000, 200_000, Some(1.0), false, Repeat::Off, 0);
        let mut remote = Remote {
            id: "pc".into(),
            name: "PC".into(),
            kind: "computer".into(),
            clock: Some(Clock::of(&state, false)),
            songs: party::state_songs(&state).into_iter().map(|(i, _)| i).collect(),
            before: party::song_from(&state["before"]),
            seen: Value::Null,
            earlier: Vec::new(),
            state,
        };
        assert_eq!(remote.before.as_ref().and_then(|s| s.video_id.as_deref()), Some("a"));
        // The slider as the device has it, and none from one that has none.
        remote.state["vocals"] = json!({"level": 0.4, "badge": "Enhanced", "enhanced": true});
        let shown = Vocals { level: 0.4, badge: "Enhanced".into(), enhanced: true, ..Default::default() };
        assert_eq!(remote.vocals(), Some(shown));
        remote.state["vocals"] = Value::Null;
        assert_eq!(remote.vocals(), None);
        assert_eq!(remote.from(), PlayingFrom::default());
        remote.state["from"] = PlayingFrom::page("VLPL1", "Chill mix").to_json();
        assert_eq!(remote.from().name, "Chill mix");
        // Next: c plays from the top, with b before it.
        assert_eq!(remote.show_next().as_deref(), Some("c"));
        assert_eq!(remote.songs.len(), 1);
        assert_eq!(remote.before.as_ref().and_then(|s| s.video_id.as_deref()), Some("b"));
        assert!(remote.clock.as_ref().is_some_and(|c| c.position_ms() < 1000 && c.playing));
        // Nothing after c: no guess.
        assert!(remote.show_next().is_none());
        // Back to b, with a still before it (seen go by), so the player
        // keeps a page before.
        assert_eq!(remote.show_back().as_deref(), Some("b"));
        assert_eq!(remote.songs.iter().filter_map(|s| s.video_id.as_deref()).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(remote.before.as_ref().and_then(|s| s.video_id.as_deref()), Some("a"));
        // Back to a: what came before it was never seen.
        assert_eq!(remote.show_back().as_deref(), Some("a"));
        assert!(remote.before.is_none());
        assert!(remote.show_back().is_none());
    }

    #[test]
    fn a_seat_goes_through_the_hub_and_back() {
        let ticket = Ticket { code: "K7Q-M4P".into(), name: "Eli's Party".into(), member_id: "m1".into(), token: "t".into(), host: true };
        let seat = Seat { ticket: ticket.clone(), device: "pc".into() };
        assert_eq!(seat_from(&seat_json(&seat)), Some(seat.clone()));
        assert_eq!(seat_from(&Value::Null), None);
        assert_eq!(seat_from(&json!({"code": "K7Q-M4P"})), None);
        // Another device playing it is the same Party; another seat is not.
        let moved = Seat { device: "phone".into(), ..seat.clone() };
        assert!(same_party(Some(&seat), Some(&moved)));
        let other = Seat { ticket: Ticket { token: "u".into(), ..ticket }, device: "pc".into() };
        assert!(!same_party(Some(&seat), Some(&other)));
        assert!(!same_party(Some(&seat), None));
    }

    #[test]
    fn one_device_plays_a_hosted_party() {
        let device = |id: &str, can_play: bool| Device {
            id: id.into(),
            name: id.into(),
            kind: "computer".into(),
            model: String::new(),
            version: String::new(),
            can_play,
            enhances: false,
            library: None,
        };
        let online = [device("b", true), device("c", true), device("a", false)];
        // The one that played it last, while it is online.
        let moment = std::time::Duration::from_secs(1);
        for gone in [moment, SEAT_WAIT] {
            assert_eq!(holder("c", "c", &online, gone), Some("c"));
            assert_eq!(holder("c", "b", &online, gone), Some("c"));
        }
        // Gone a moment: nobody takes over yet.
        assert_eq!(holder("gone", "b", &online, moment), None);
        // Gone for good: the lowest id of those that can play, and every
        // device names the same one, so what they ask of it arrives.
        for you in ["a", "b", "c"] {
            assert_eq!(holder("gone", you, &online, SEAT_WAIT), Some("b"));
        }
        // No device known to have played it: none to wait for.
        assert_eq!(holder("", "c", &online, moment), Some("b"));
    }

    #[test]
    fn adds_the_playing_device_missed_are_handed_over_once() {
        let add = |id: &str| json!({ "from": "m1", "from_name": "Sam", "args": { "item": { "video_id": id }, "next": false } });
        let mut kept = KeptAdds::default();
        // Online all along, the device carried them out itself.
        kept.keep(add("a"));
        assert!(kept.due(false, false).is_empty());
        // Gone: kept until it is back, less what its last state had.
        kept.keep(add("b"));
        kept.settle(Some(&json!({ "song": { "video_id": "x" }, "next": [{ "video_id": "a" }] })));
        assert!(kept.due(true, false).is_empty());
        kept.keep(add("c"));
        assert_eq!(kept.due(false, false), [add("b"), add("c")]);
        assert!(kept.due(false, false).is_empty());
        // This device took over while the other was still away.
        kept.keep(add("d"));
        assert_eq!(kept.due(true, true), [add("d")]);
        // Kept no longer than they can matter, and no more than fit.
        kept.keep(add("e"));
        if let Some(long_ago) = std::time::Instant::now().checked_sub(KEEP_ADDS) {
            kept.adds[0].0 = long_ago;
            kept.settle(None);
            assert!(kept.adds.is_empty());
        }
        for n in 0..MOST_ADDS + 5 {
            kept.keep(add(&n.to_string()));
        }
        assert_eq!((kept.adds.len(), &kept.adds[0].1), (MOST_ADDS, &add("5")));
    }

    #[test]
    fn only_a_device_may_hand_over_an_add() {
        let args = json!({ "party_add": { "from": "m1", "from_name": "Sam", "args": { "item": { "video_id": "a" } } } });
        let Some(Command::PartyAdd { from, from_name, args: add }) = Command::from_device("volume", &args) else { panic!() };
        assert_eq!((from.as_str(), from_name.as_str(), add["item"]["video_id"].as_str()), ("m1", "Sam", Some("a")));
        assert!(Command::parse("volume", &args).is_none());
        assert!(Command::from_device("volume", &json!({ "party_add": {} })).is_none());
    }

    #[test]
    fn lines_say_what_a_device_plays() {
        assert_eq!(playing_line(None), "Not playing");
        let s = json!({"song": {"video_id": "v", "title": "Guide light", "subtitle": "Wisp"}, "playing": false});
        assert_eq!(playing_line(Some(&s)), "Paused • Guide light • Wisp");
    }
}
