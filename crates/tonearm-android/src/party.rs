//! The Party on the phone (docs/party.md): starting and joining, the live
//! connection, and, as host, carrying out what guests ask for on this
//! phone's own queue. It runs on its own thread, so a Party keeps going
//! while the app is in the background and the music plays.
//!
//! Also who added which song, for the queue's little avatars: only songs a
//! Party member added have one, never ones the radio or autoplay put in.
//!
//! As a guest, the phone is a remote for the host: `playback`, `queue` and
//! `now_playing` give the host's song, place and queue, and the player's
//! buttons go to the host (see `party_remote`). The phone's own queue is
//! left as it was, paused, and is back as soon as the guest leaves.
//!
//! A guest can also listen on this phone: the engine then plays the host's
//! song itself, kept in step with the host's clock (`party_follow`), and the
//! host's phone plays on as well. The buttons still go to the host.

mod swap;

use crate::{pages, song, Item, Song, Tonearm, TonearmError};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tonearm_core::audio::{self, Input};
use tonearm_core::connect_link::PartySetting;
use tonearm_core::party::{self, Adder, Clock, Event, Live, Member, Pacer, Reach, Ticket};
use tonearm_core::party_karaoke::Karaoke;
use tonearm_core::party_list::{self, Asked, Pick};
use tonearm_core::party_mode::Mode;
use tonearm_core::party_people::People;
use tonearm_core::party_swap::{self, Sent, Swap};
use tonearm_core::party_sync::Governor;
use tonearm_core::party_turns::Turns;
use tonearm_core::party_votes::{self, Vote, Votes};
use tonearm_core::queue::{Added, Queue, Repeat};

/// Someone in the Party, for the queue's header and the car.
#[derive(uniffi::Record, Clone)]
pub struct PartyPerson {
    pub id: String,
    pub name: String,
    /// "Host", "Host, away", "Added 3 songs", "Joined" or "Away".
    pub line: String,
    pub host: bool,
    /// Their avatar's, as ARGB.
    pub colour: u32,
}

/// Who in the Party added a song.
#[derive(uniffi::Record, Clone)]
pub struct PartyAdder {
    pub name: String,
    /// Their avatar's, as ARGB.
    pub colour: u32,
}

/// A Party seen from outside, before joining it: what the join sheet shows.
#[derive(uniffi::Record, Clone)]
pub struct PartyLook {
    pub code: String,
    /// The host's name.
    pub host: String,
    /// How many are in it, the host included.
    pub members: u32,
}

/// The Party this phone is in, as the queue shows it.
#[derive(uniffi::Record, Clone)]
pub struct PartyView {
    pub code: String,
    pub name: String,
    pub link: String,
    pub host: bool,
    pub members: Vec<PartyPerson>,
    /// Guests may play, pause and skip, not only add songs.
    pub others_control: bool,
    /// This phone may pick from the queue and reorder it: the host, or a
    /// guest where the host and the mode let them.
    pub can_reorder: bool,
    /// This phone may drag the queue: not while the votes order it.
    pub can_drag: bool,
    /// This phone may drag the members, to set whose turn comes after whose:
    /// the host's, while the mode takes turns.
    pub can_order: bool,
    /// How the queue decides whose song is next: its place among
    /// `party_modes`.
    pub mode: u32,
    /// Its name, for the bar over the queue. Empty for the normal one.
    pub mode_name: String,
    /// Karaoke's: whose turn it is, to this phone's own user. Empty when
    /// there is nothing to say.
    pub turn: String,
    /// "Pause for everyone": a guest's pause pauses the whole Party. Off,
    /// a guest's pause is only their own.
    pub shared_pause: bool,
    /// "Reconnecting…" while the connection is being made again.
    pub note: String,
}

struct Here {
    ticket: Ticket,
    live: Arc<Live>,
    /// By the names `people` has them under.
    members: Vec<Member>,
    people: People,
    others_control: bool,
    /// The host's "Pause for everyone" switch: set here on the host, and
    /// from the host's state on a guest.
    shared_pause: bool,
    /// The host's pick, as `shared_pause` is.
    mode: Mode,
    /// The turn order the host dragged the members into, as `shared_pause` is.
    turns: Turns,
    /// The votes while the mode is Voting: kept here by the phone playing the
    /// Party, from its state on every other device.
    votes: Votes,
    karaoke: Karaoke,
    note: String,
    asked: Option<Asked<Song>>,
    /// A guest's view of the host: the last state, the clock run from it,
    /// and its songs (the one playing first) with who added each.
    state: Value,
    clock: Option<Clock>,
    songs: Vec<(Song, Option<Adder>)>,
    /// A guest listens on this phone, not only on the host's.
    local: bool,
    /// A call or another app stopped this phone's sound. The Party goes on.
    muted: bool,
    skips: party::Skips,
    /// A guest's swap the host hasn't answered yet.
    swapped: Option<Sent>,
    /// The mix the host's song came in on, for the mix animation.
    came_in: Option<party::CameIn>,
}

impl Here {
    fn set_members(&mut self, mut members: Vec<Member>) {
        let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
        // A guest's are with the host's songs.
        let added = self.songs.iter().filter_map(|(_, by)| by.as_ref()).chain(adders.values());
        self.people.follow(&mut members, added);
        self.members = members;
    }

    fn colour(&self, who: &Adder) -> u32 {
        argb(self.people.colour(&who.id, &who.name))
    }

    /// Whether a guest may play a song at once or reorder the queue.
    fn may_reorder(&self) -> bool {
        self.others_control && self.mode.guests_reorder()
    }

    /// Whether a song a guest picks to play starts at once.
    fn picks_now(&self) -> bool {
        self.may_reorder() && !self.mode.host_waits()
    }
}

/// Something the Party asks, answered with `party_picked`.
#[derive(uniffi::Record, Clone)]
pub struct PartyAsk {
    pub title: String,
    pub options: Vec<String>,
}

/// "Sam's turn • Up next: Eli", its names apart from the words between them.
#[derive(uniffi::Record, Clone)]
pub struct PartyRoomLine {
    pub now: String,
    pub between: String,
    pub next: String,
}

/// The modes a Party has, for the picker.
#[derive(uniffi::Record, Clone)]
pub struct PartyModes {
    pub names: Vec<String>,
    /// What each does.
    pub abouts: Vec<String>,
}

/// The votes on a waiting song.
#[derive(uniffi::Record, Clone)]
pub struct PartySongVotes {
    pub count: u32,
    /// This phone's is one of them.
    pub mine: bool,
}

/// The votes in a Party that has them.
#[derive(uniffi::Record, Clone)]
pub struct PartyVotes {
    /// By video id. A song nobody voted for isn't here.
    pub songs: HashMap<String, PartySongVotes>,
    /// The votes to skip the song playing, "1 of 2". Empty with nobody to
    /// vote with.
    pub skip: String,
    /// This phone's is one of them.
    pub skip_mine: bool,
}

/// Whether this phone plays a Party it hosts whose votes order the queue.
pub(crate) fn by_votes() -> bool {
    host_mode().by_votes() && crate::connect::holds_party()
}

/// Whether this phone is a guest in a Party.
pub(crate) fn guest() -> bool {
    PARTY.lock().unwrap().as_ref().is_some_and(|h| !h.ticket.host)
}

/// The mode of the Party this phone hosts. Normal outside one.
pub(crate) fn host_mode() -> Mode {
    PARTY.lock().unwrap().as_ref().filter(|h| h.ticket.host).map(|h| h.mode).unwrap_or_default()
}

/// The host's song as this phone's engine has it, while a guest listens here.
struct Loaded {
    video_id: String,
    generation: u64,
    tried: Instant,
    /// Keeps this phone's place in step with the host's.
    governor: Governor,
    /// The song wouldn't open; it is tried again after a pause.
    failed: bool,
    /// When the gap to the host was last written to the log.
    logged: Instant,
    /// Came in on the host's mix, which starts (or started) then: the
    /// governor keeps out until it is over, and the host's state may name
    /// the song going out for a moment yet.
    mixed: Option<(tonearm_core::mix::Transition, Instant)>,
}

/// How often the gap to the host is written to the log while playing along.
const GAP_LOG_EVERY: Duration = Duration::from_secs(3);

/// How long a song that wouldn't open waits before the next try.
const RETRY: Duration = Duration::from_secs(5);
/// How soon a copy that ran out or stopped early is opened again.
const REOPEN: Duration = Duration::from_secs(2);
/// A seek takes a moment to land, in which the host plays on: aim a little past.
const SEEK_LEAD_MS: u64 = 150;

/// How much later this phone's sound reaches the ear than on its own
/// speaker: Bluetooth's 100 to 300 ms, 0 on the speaker. Measured by the
/// app (`party_output_latency`) when the output changes. A guest listening
/// here plays this far ahead, so it is heard in step with the host.
static OUTPUT_LATENCY_MS: AtomicU64 = AtomicU64::new(0);

/// The most that is believed: a wild reading is not acted on.
const MAX_OUTPUT_LATENCY_MS: u64 = 600;

fn output_latency() -> u64 {
    OUTPUT_LATENCY_MS.load(Ordering::Relaxed)
}

/// The "On the TV" toggles in the Party menu.
#[derive(uniffi::Record, Clone)]
pub struct PartyTv {
    /// Show them: this phone hosts, and casts to Tonearm's own receiver.
    pub available: bool,
    pub qr: bool,
    pub members: bool,
    pub queue: bool,
}

/// The host's picks for the TV, while this phone hosts a Party.
pub(crate) fn tv_toggles() -> Option<tonearm_core::cast::TvToggles> {
    PARTY.lock().unwrap().as_ref().filter(|h| h.ticket.host)?;
    Some(*TV.lock().unwrap())
}

/// What a Party guest, or a Tonearm Connect remote, shows in place of its
/// own player.
pub(crate) struct Remote {
    pub songs: Vec<Song>,
    pub clock: Clock,
    /// "In Eli's Party", "Playing on Eli's laptop".
    pub line: String,
    /// Listening on this phone, which something has silenced.
    pub muted: bool,
    /// The other device's shuffle and repeat. A Party's are its host's
    /// alone: off here.
    pub shuffle: bool,
    pub repeat: tonearm_core::session::Repeat,
    /// A Tonearm Connect remote, whose buttons all reach the active device.
    pub connect: bool,
    pub reach: Reach,
}

static PARTY: Mutex<Option<Here>> = Mutex::new(None);
/// The host's song in this phone's engine, while a guest listens here.
static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);
/// The song whose stream is being found for the engine, so it isn't asked for twice.
static OPENING: Mutex<Option<String>> = Mutex::new(None);
/// Engine generations for the host's songs start here, far from the queue's
/// own count, so the queue's thread never mistakes one for the other.
static LOCAL_GENERATION: AtomicU64 = AtomicU64::new(1 << 62);
/// Where the guest's own song stood when it was put aside, to put back on leaving.
static OWN_MS: AtomicU64 = AtomicU64::new(0);
/// The host's state should go again whatever it is: just connected again.
static RESEND: AtomicBool = AtomicBool::new(false);
/// Karaoke wants the lyrics open over whatever shows, once.
static OPEN_LYRICS: AtomicBool = AtomicBool::new(false);
/// Bumped on every change the queue's header shows.
static VERSION: AtomicU64 = AtomicU64::new(0);
/// What a guest who pressed Play on a list is to be asked.
static ASK: Mutex<Option<PartyAsk>> = Mutex::new(None);
/// What to tell the user once: "Sam added Guide Light", "The host ended the Party".
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Who added each queued song, by video id.
static ADDERS: Mutex<Option<HashMap<String, Adder>>> = Mutex::new(None);
/// What the host picked in the Party menu for the TV. Memory only: every
/// new Party starts with all on.
static TV: Mutex<tonearm_core::cast::TvToggles> =
    Mutex::new(tonearm_core::cast::TvToggles { qr: true, members: true, queue: true });
/// The Party thread for the current Party should stop.
static STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
/// The mix this phone's player will play into its next song, as it last
/// planned it, for a host's state.
static HOST_MIX: Mutex<Option<party::HostMix>> = Mutex::new(None);
/// The song a guest's mix comes into, opened in this phone's engine ahead
/// of the mix: its video id and the engine's token for it.
static NEXT_UP: Mutex<Option<(String, u64)>> = Mutex::new(None);
/// Engine tokens for songs opened ahead of a host's mix, far from the
/// queue's own.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1 << 62);

thread_local! {
    /// Set on the thread that reads the Party's messages.
    static READS_MESSAGES: Cell<bool> = const { Cell::new(false) };
}

/// Whether this is the thread that reads the Party's messages, which nothing
/// may hold up.
pub(crate) fn on_party_thread() -> bool {
    READS_MESSAGES.get()
}

/// The player's plan for its coming mix, each tick (see `HOST_MIX`).
pub(crate) fn note_host_mix(
    next_id: Option<&str>,
    planned: Option<&(tonearm_core::transition::Settings, tonearm_core::mix::Transition)>,
    duration: f32,
) {
    let mix = match (next_id, planned) {
        (Some(id), Some((settings, plan))) => party::HostMix::of(id, settings, plan, duration as f64),
        _ => None,
    };
    *HOST_MIX.lock().unwrap() = mix;
}

/// The ticket of the Party this phone is in.
pub(crate) fn ticket() -> Option<Ticket> {
    PARTY.lock().unwrap().as_ref().map(|h| h.ticket.clone())
}

pub(crate) fn note(text: impl Into<String>) {
    NOTES.lock().unwrap().push(text.into());
}

fn bump() {
    VERSION.fetch_add(1, Ordering::SeqCst);
}

fn argb(rgb: u32) -> u32 {
    0xFF00_0000 | rgb
}

fn person(here: &Here, m: &Member) -> PartyPerson {
    PartyPerson { id: m.id.clone(), name: m.name.clone(), line: m.line(), host: m.host, colour: here.colour(&m.adder()) }
}

/// Who a song in the host's queue was added by, if anyone.
pub(crate) fn adder_now(video_id: &str) -> Option<Adder> {
    ADDERS.lock().unwrap().as_ref()?.get(video_id).cloned()
}

pub(crate) fn adder_set(video_id: &str, who: &Adder) {
    ADDERS.lock().unwrap().get_or_insert_with(HashMap::new).insert(video_id.to_string(), who.clone());
}

/// The host put a new list in the `queue`, whose songs are nobody's.
fn keep_adders(queue: &Queue<Song>) {
    if let Some(map) = ADDERS.lock().unwrap().as_mut() {
        party::keep_adders(map, queue, |s: &Song| Some(s.video_id.as_str()));
    }
}

fn party_song(song: &Song) -> Value {
    json!({
        "video_id": song.video_id,
        "title": song.title,
        "subtitle": song.artist,
        "artists": song.artists.iter().map(|a| &a.name).collect::<Vec<_>>(),
        "art": song.cover,
        "duration": song.duration,
    })
}

/// This phone's user in the Party it hosts, whom its own songs go under.
fn own_adder() -> Option<Adder> {
    let party = PARTY.lock().unwrap();
    party.as_ref().filter(|h| h.ticket.host).and_then(|h| party::host_adder(&h.members))
}

/// Who queued a song, for the mode's turns: a guest, or None for the host.
pub(crate) fn owners() -> impl Fn(&Song) -> Option<String> {
    let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
    let members = PARTY.lock().unwrap().as_ref().map(|h| h.members.clone()).unwrap_or_default();
    move |song| party::owner(&members, adders.get(&song.video_id))
}

/// A member as who adds a song now. None outside a Party.
fn adder_of(id: &str, name: &str) -> Option<Adder> {
    PARTY.lock().unwrap().as_mut().map(|h| h.people.adder(&h.members, id, name))
}

/// Who the song at a place in the host's queue shows as added by.
pub(crate) fn shown_adders() -> impl Fn(&Queue<Song>, usize) -> Option<Adder> {
    let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
    let host = own_adder();
    move |queue, at| {
        let added = adders.get(&queue.items().get(at)?.video_id).cloned();
        party::shown_adder(queue, at, added, host.as_ref())
    }
}

/// A guest's view of the host's state: its songs, and a clock for its place.
fn take_state(here: &mut Here, state: Value, stored: bool) {
    // The host's own switch is its own; an echo of an older state could
    // turn it back. Another of the account's devices playing the Party
    // tells this one.
    if !here.ticket.host || !crate::connect::holds_party() {
        here.people.hear(&state, &mut here.members);
        here.turns.hear(&state);
        here.shared_pause = party::shared_pause(&state);
        if let Some(mode) = Mode::said_in(&state) {
            here.mode = mode;
            here.votes = Votes::of_state(&state);
        }
    }
    // The host's new song came in on the mix its last state named: the
    // guest's Now playing shows the mix animation too.
    if here.state["song"]["video_id"] != state["song"]["video_id"] {
        here.came_in = party::came_in(&here.state, &state);
    }
    let mine = |by: &Adder| party::is_by(&here.members, &here.ticket.member_id, Some(by));
    if let Some(message) = Sent::settle(&mut here.swapped, &state, mine) {
        here.live.send(message);
    }
    here.clock = state["song"].is_object().then(|| Clock::of_at(&state, stored, here.live.server_now()));
    here.songs = party::state_songs(&state)
        .into_iter()
        .filter_map(|(item, by)| Some((song(&item)?, by)))
        .collect();
    here.state = state;
}

/// The guest's songs and adders in one line, and how many are queued, to tell
/// when they changed.
fn songs_key(here: &Here) -> String {
    let songs: Vec<String> = here.songs.iter().map(|(s, by)| format!("{}/{}", s.video_id, by.as_ref().map_or("", |a| a.name.as_str()))).collect();
    format!("{} {}", party::queued(&here.state), songs.join(","))
}

/// Whether `friend` is in the Party this phone is in.
pub(crate) fn has(friend: &tonearm_core::friends::Friend, friends: &[tonearm_core::friends::Friend]) -> bool {
    PARTY.lock().unwrap().as_ref().is_some_and(|h| friend.is_beside(&h.ticket.code, &h.members, friends))
}

#[uniffi::export]
impl Tonearm {
    /// Starts a Party with this phone as host, shown to guests as `name`.
    /// Needs the Tonearm account. Blocks on the network.
    pub fn party_start(self: Arc<Self>, name: String) -> Result<(), TonearmError> {
        if PARTY.lock().unwrap().is_some() {
            return Ok(());
        }
        let ticket = party::start(&name)?;
        self.party_enter(ticket, false);
        Ok(())
    }

    /// Joins a Party by its code, or a link to it. Blocks on the network.
    pub fn party_join(self: Arc<Self>, code: String, name: String) -> Result<(), TonearmError> {
        let code = party::code_from(&code).ok_or_else(|| "That isn't a Party code or link".to_string())?;
        if let Some(ticket) = ticket() {
            return if ticket.code == code { Ok(()) } else { Err(ticket.already_in(&code).into()) };
        }
        let ticket = party::join(&code, &name)?;
        self.party_enter(ticket, false);
        Ok(())
    }

    /// Who is hosting a Party and how many are in it, without joining. Blocks
    /// on the network. The error is what joining it would have said.
    pub fn party_look(&self, code: String) -> Result<PartyLook, TonearmError> {
        let code = party::code_from(&code).ok_or_else(|| "That isn't a Party code or link".to_string())?;
        let s = party::summary(&code)?;
        Ok(PartyLook { code: s.code, host: s.host, members: s.members })
    }

    /// What to say to a code or link opened while in a Party already, which
    /// changes nothing. None when not in one.
    pub fn party_already(&self, code: String) -> Option<String> {
        let ticket = ticket()?;
        Some(ticket.already_in(&party::code_from(&code).unwrap_or_default()))
    }

    /// The Party code in a scan or a pasted link, or None if it isn't one.
    pub fn party_code_from(&self, text: String) -> Option<String> {
        party::code_from(&text)
    }

    /// The Party, as the queue's header shows it. None when not in one.
    pub fn party(&self) -> Option<PartyView> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref()?;
        Some(PartyView {
            code: here.ticket.code.clone(),
            name: here.ticket.name.clone(),
            link: party::link(&here.ticket.code),
            host: here.ticket.host,
            members: here.turns.shown(here.mode, &here.members).into_iter().map(|m| person(here, m)).collect(),
            others_control: here.others_control,
            can_reorder: here.ticket.host || here.may_reorder(),
            can_drag: (here.ticket.host || here.may_reorder()) && !here.mode.by_votes(),
            can_order: here.ticket.host && here.mode.takes_turns(),
            mode: here.mode.index() as u32,
            mode_name: if here.mode == Mode::Normal { String::new() } else { here.mode.name().into() },
            turn: here.karaoke.line(),
            shared_pause: here.shared_pause,
            note: here.note.clone(),
        })
    }

    /// Changes when anything `party()` shows changes.
    pub fn party_version(&self) -> u64 {
        VERSION.load(Ordering::SeqCst)
    }

    /// Whose turn it is to sing, over the lyrics to everyone in the room:
    /// empty for a song nobody sings, None when the Party isn't Karaoke.
    pub fn party_room_line(&self) -> Option<PartyRoomLine> {
        let party = PARTY.lock().unwrap();
        let [now, between, next] = party.as_ref().filter(|h| h.mode == Mode::Karaoke)?.karaoke.room_parts();
        Some(PartyRoomLine { now, between, next })
    }

    /// Whether Karaoke wants the lyrics opened now. True once.
    pub fn party_opens_lyrics(&self) -> bool {
        OPEN_LYRICS.swap(false, Ordering::SeqCst)
    }

    /// What to tell the user, once each.
    pub fn party_notes(&self) -> Vec<String> {
        std::mem::take(&mut *NOTES.lock().unwrap())
    }

    /// Who in a Party added each queued song, by its video id. The radio's
    /// and autoplay's have nobody.
    pub fn party_adders(&self) -> HashMap<String, PartyAdder> {
        // Another of the account's devices may play the Party, and says.
        let holds = crate::connect::holds_party();
        let people = match PARTY.lock().unwrap().as_ref() {
            None => return HashMap::new(),
            // A guest knows them from the host's state.
            Some(here) if !here.ticket.host || !holds => {
                // The list behind the queued songs is nobody's.
                let queued = here.songs.iter().take(1 + party::queued(&here.state));
                let adder = |by: &Adder| PartyAdder { name: by.name.clone(), colour: here.colour(by) };
                return queued.filter_map(|(s, by)| Some((s.video_id.clone(), adder(by.as_ref()?)))).collect();
            }
            Some(here) => here.people.clone(),
        };
        let shown = shown_adders();
        let queue = self.queue.lock().unwrap();
        let by_place = queue.items().iter().enumerate().take(queue.queued_end());
        let adder = |by: Adder| PartyAdder { colour: argb(people.colour(&by.id, &by.name)), name: by.name };
        by_place.filter_map(|(at, s)| Some((s.video_id.clone(), adder(shown(&queue, at)?)))).collect()
    }

    /// The host ends the Party; a guest leaves it, and has their own queue
    /// and song back, paused where they were.
    pub fn party_end(&self) {
        let Some(here) = self.party_leave_here() else { return };
        // The account's other devices leave it too.
        crate::connect::set_party(None);
        if here.ticket.host {
            party::end_for_sure(here.ticket.clone());
        } else {
            here.live.send(json!({ "type": "leave" }));
            let live = here.live.clone();
            // A moment for the message to go before the connection closes.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(800));
                drop(live);
            });
        }
    }

    /// The "On the TV" toggles, for the Party's ⋯ menu.
    pub fn party_tv(&self) -> PartyTv {
        let tv = *TV.lock().unwrap();
        PartyTv {
            available: tv_toggles().is_some() && self.cast_shows_songs(),
            qr: tv.qr,
            members: tv.members,
            queue: tv.queue,
        }
    }

    /// Sets one of them (0 the join QR code, 1 members, 2 up next) and
    /// shows it on the TV at once.
    pub fn set_party_tv(&self, part: u32, on: bool) {
        {
            let mut tv = TV.lock().unwrap();
            match part {
                0 => tv.qr = on,
                1 => tv.members = on,
                2 => tv.queue = on,
                _ => {}
            }
        }
        self.cast_parts_changed();
    }

    /// A guest's answer to "where do you want to listen": this phone as
    /// well as the host's speaker, or the host's speaker alone. Can change
    /// any time while in the Party.
    pub fn party_listen_here(&self, on: bool) {
        let was = {
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut().filter(|h| !h.ticket.host) else { return };
            let was = here.local;
            here.local = on;
            here.muted = false;
            party::set_listens_here(&here.ticket.code, on);
            was
        };
        if was && !on {
            self.party_restore_own();
        }
        self.changed();
        bump();
    }

    /// Whether this phone plays the Party's music itself (a guest who chose to).
    pub fn party_listening_here(&self) -> bool {
        PARTY.lock().unwrap().as_ref().is_some_and(|h| !h.ticket.host && h.local)
    }

    /// How long the current output takes to be heard, in milliseconds, as the
    /// app measured it. A Party guest listening here plays that far ahead.
    pub fn party_output_latency(&self, ms: u32) {
        let ms = (ms as u64).min(MAX_OUTPUT_LATENCY_MS);
        let was = OUTPUT_LATENCY_MS.swap(ms, Ordering::Relaxed);
        if was != ms {
            crate::playing::log(&format!("party: output latency {ms} ms"));
            // Judged afresh against the new aim.
            if let Some(l) = LOADED.lock().unwrap().as_mut() {
                l.governor.reset(Instant::now());
            }
        }
    }

    /// Silences or brings back the sound on this phone alone (a call, another
    /// app), leaving the Party where it is. Whether that changed anything:
    /// false for a phone its user had silenced already.
    pub fn party_mute(&self, on: bool) -> bool {
        let was = {
            let mut party = PARTY.lock().unwrap();
            party.as_mut().filter(|h| !h.ticket.host && h.local).map(|here| std::mem::replace(&mut here.muted, on))
        };
        if on && was.is_some() {
            self.pause_here();
        }
        bump();
        was.is_some_and(|was| was != on)
    }

    pub fn party_set_others(&self, on: bool) {
        if let Some(here) = PARTY.lock().unwrap().as_mut() {
            here.live.send(party::others_control(on));
            here.others_control = on;
        }
        bump();
    }

    /// The host's "Pause for everyone" switch. Sent with the host's state,
    /// so guests have it at once.
    pub fn party_set_shared_pause(&self, on: bool) {
        self.party_set(PartySetting::SharedPause(on));
    }

    /// Whether a song picked to play joins the Party's queue instead, so
    /// Now playing stays shut: a guest's, or a host's whose Party takes turns.
    pub fn party_picks_wait(&self) -> bool {
        let guest = PARTY.lock().unwrap().as_ref().is_some_and(|h| !h.ticket.host);
        guest || self.host_pick_waits()
    }

    /// A guest's Play now for everyone, on one song.
    pub fn party_play_now(&self, item: Item) -> Result<String, TonearmError> {
        let song = song(&pages::core_item(&item)).ok_or_else(|| "Nothing to play".to_string())?;
        let party = PARTY.lock().unwrap();
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.picks_now()) else { return Ok(String::new()) };
        if party::host_away(&here.members) {
            return Ok(party::HOST_AWAY.into());
        }
        here.live.send(json!({ "type": "play_item", "item": party_song(&song) }));
        Ok(Pick::Now.told(&song.title, 1, &here.ticket.name))
    }

    /// The votes, while the Party's mode is Voting.
    pub fn party_votes(&self) -> Option<PartyVotes> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref().filter(|h| h.mode.by_votes())?;
        let me = party_votes::voter(&here.ticket.member_id);
        let songs = here.votes.songs();
        Some(PartyVotes {
            songs: songs.map(|id| (id.to_string(), PartySongVotes { count: here.votes.count(id) as u32, mine: here.votes.voted(id, &me) })).collect(),
            skip: here.votes.skip_line(),
            skip_mine: here.votes.voted_skip(&me),
        })
    }

    /// A press of a song's vote button, or with `skip` of the one to skip it:
    /// the opposite of what this phone's vote was.
    pub fn party_vote(&self, video_id: String, skip: bool) {
        let vote = {
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut().filter(|h| h.mode.by_votes()) else { return };
            let me = party_votes::voter(&here.ticket.member_id);
            let on = if skip { !here.votes.voted_skip(&me) } else { !here.votes.voted(&video_id, &me) };
            let vote = Vote { video_id, skip, on };
            if !here.ticket.host {
                here.live.send(vote.message());
            }
            here.votes.take(&me, &vote);
            vote
        };
        if !crate::connect::party_vote(&vote) {
            self.party_count_votes();
        }
        bump();
    }

    pub fn party_modes(&self) -> PartyModes {
        PartyModes { names: Mode::names(), abouts: Mode::abouts() }
    }

    /// The host's pick of the Party's mode, by its place in `party_modes`.
    /// False when it can't be used here, which a note says.
    pub fn party_set_mode(&self, index: u32) -> bool {
        let mode = Mode::at(index as usize);
        if let Some(why) = mode.unavailable() {
            note(why);
            bump();
            return false;
        }
        self.party_set(PartySetting::Mode(mode));
        true
    }

    /// The host drags a member to the place `to` in the list, which sets whose
    /// turn comes after whose. Shown at once, wherever the Party plays.
    pub fn party_move_member(&self, member_id: String, to: u32) {
        let turns = {
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
            let Some(turns) = here.turns.dragged(here.mode, &here.members, &member_id, to as usize) else { return };
            here.turns = turns.clone();
            turns
        };
        self.party_set(PartySetting::Turns(turns));
        bump();
    }

    /// The host removes someone. What to ask about the songs they queued.
    pub fn party_remove(&self, member_id: String) -> Option<PartyAsk> {
        let here = hosts_here();
        let queued: Vec<String> = self.queue.lock().unwrap().queued_items().iter().map(|s| s.video_id.clone()).collect();
        let mut party = PARTY.lock().unwrap();
        let party = party.as_mut()?;
        party.live.send(json!({ "type": "remove", "member": member_id }));
        let who = party.members.iter().find(|m| m.id == member_id)?.adder();
        let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
        let count = if here {
            queued.iter().filter(|id| adders.get(*id).is_some_and(|a| a.same(&who))).count()
        } else {
            party::queued_by(&party.state, &who)
        };
        if count == 0 {
            return None;
        }
        let (title, options) = party_list::songs_choices(&who.name, count);
        party.asked = Some(Asked::Songs(who));
        Some(PartyAsk { title, options: options.into() })
    }

    /// The host's Clear. What to ask first when others' songs are waiting.
    pub fn party_clear(&self) -> Option<PartyAsk> {
        if !hosts_here() {
            return None;
        }
        let owner = owners();
        let others = self.queue.lock().unwrap().queued_items().iter().filter(|s| owner(s).is_some()).count();
        if others == 0 {
            self.party_clear_now(false);
            return None;
        }
        PARTY.lock().unwrap().as_mut()?.asked = Some(Asked::Clear);
        Some(PartyAsk { title: "Clear the queue?".into(), options: party_list::clear_choices(others).into() })
    }

    /// What a guest who just pressed Play on a list is to be asked. Once.
    pub fn take_party_ask(&self) -> Option<PartyAsk> {
        ASK.lock().unwrap().take()
    }

    /// The answer to a `PartyAsk`, by its place.
    pub fn party_picked(&self, choice: u32) {
        let asked = PARTY.lock().unwrap().as_mut().and_then(|h| h.asked.take());
        match asked {
            Some(Asked::List(songs)) => {
                let party = PARTY.lock().unwrap();
                let Some(here) = party.as_ref() else { return };
                let (Some(pick), Some(first)) = (Pick::all(here.picks_now()).get(choice as usize), songs.first()) else { return };
                if party::host_away(&here.members) {
                    return note(party::HOST_AWAY);
                }
                for message in pick.messages(songs.iter().map(party_song).collect()) {
                    here.live.send(message);
                }
                note(pick.told(&first.title, songs.len(), &here.ticket.name));
            }
            Some(Asked::Clear) => self.party_clear_now(choice == 0),
            Some(Asked::Songs(who)) if choice == 1 => {
                if !crate::connect::party_take_out(&who) {
                    self.party_take_out_all(&who);
                }
            }
            _ => {}
        }
    }

    /// Whether the host's Clear shows: this phone plays the Party.
    pub fn party_clears(&self) -> bool {
        hosts_here()
    }

    /// Whether this guest queued the song at `index` themselves, so may take
    /// it out again.
    pub fn party_own_song(&self, index: u32) -> bool {
        PARTY.lock().unwrap().as_ref().is_some_and(|h| own_song(h, index as usize))
    }
}

/// Whether this phone hosts a Party and plays it.
pub(crate) fn hosts_here() -> bool {
    let host = PARTY.lock().unwrap().as_ref().is_some_and(|h| h.ticket.host);
    host && crate::connect::holds_party()
}

fn own_song(here: &Here, at: usize) -> bool {
    !here.ticket.host
        && (1..=party::queued(&here.state)).contains(&at)
        && here.songs.get(at).is_some_and(|(_, by)| party::is_by(&here.members, &here.ticket.member_id, by.as_ref()))
}

impl Tonearm {
    fn party_clear_now(&self, keep: bool) {
        let owner = owners();
        self.queue.lock().unwrap().clear(|song| keep && owner(song).is_some());
        self.changed();
        note(party_list::cleared(keep));
    }

    /// Takes out the songs `who` queued.
    pub(crate) fn party_take_out_all(&self, who: &Adder) {
        let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
        let mut queue = self.queue.lock().unwrap();
        while let Some(at) = queue.find_queued(|s| adders.get(&s.video_id).is_some_and(|a| a.same(who))) {
            if !queue.remove(at, |a, b| a.video_id == b.video_id) {
                break;
            }
        }
        drop(queue);
        self.changed();
    }

    /// The host's queue as this guest sees it.
    pub(crate) fn party_host_queue(&self) -> Option<Queue<Song>> {
        let songs = self.party_remote_view()?.songs;
        let queued = PARTY.lock().unwrap().as_ref().map_or(0, |h| party::queued(&h.state));
        let mut queue = Queue::default();
        queue.replace(songs, 0);
        queue.count_queued(queued);
        Some(queue)
    }

    /// A guest takes out a song of their own: the host does it. Gives it.
    pub(crate) fn party_take_out(&self, index: usize) -> Option<Song> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref().filter(|h| own_song(h, index))?;
        let song = here.songs[index].0.clone();
        here.live.send(json!({ "type": "take_out", "item": party_song(&song) }));
        Some(song)
    }

    /// As host, the place to play the queued song at `at` from, with nobody's
    /// songs skipped on the way to it.
    pub(crate) fn party_bring(&self, at: usize) -> usize {
        if hosts_here() { self.queue.lock().unwrap().bring(at) } else { at }
    }

    /// The host's new list is in the queue: its first song is the host's, and
    /// the others in it nobody's, whoever added them before.
    pub(crate) fn party_list_started(&self) {
        let first = {
            let queue = self.queue.lock().unwrap();
            keep_adders(&queue);
            queue.current().map(|s| s.video_id.clone())
        };
        if let Some(id) = first {
            self.party_host_added(&id);
        }
    }

    /// A guest's tap on one song of a list: that song alone goes to the Party.
    pub(crate) fn party_guest_tap(&self, songs: &[Song], at: usize) -> bool {
        songs.get(at).is_some_and(|song| self.party_guest_play(song))
    }

    /// A guest's Play on a whole list, from `index`: asked how much of it.
    pub(crate) fn party_guest_list(&self, mut songs: Vec<Song>, index: usize) {
        let songs = songs.split_off(index.min(songs.len()));
        let Some(first) = songs.first().cloned() else { return };
        if songs.len() == 1 {
            self.party_guest_play(&first);
            return;
        }
        let mut party = PARTY.lock().unwrap();
        let Some(here) = party.as_mut() else { return };
        let options = Pick::all(here.picks_now()).iter().map(|p| p.label(&first.title, songs.len())).collect();
        *ASK.lock().unwrap() = Some(PartyAsk { title: format!("Add to {}", here.ticket.name), options });
        here.asked = Some(Asked::List(songs));
    }
}

impl Tonearm {
    /// Changes one of the host's settings, on the account's device that
    /// plays the Party.
    fn party_set(&self, setting: PartySetting) {
        if !crate::connect::set_party_setting(&setting) {
            self.party_setting(setting);
        }
    }

    /// Makes one of the host's settings so, as the device playing the Party.
    pub(crate) fn party_setting(&self, setting: PartySetting) {
        let arranges = !matches!(setting, PartySetting::SharedPause(_));
        {
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
            match setting {
                PartySetting::SharedPause(on) => here.shared_pause = on,
                PartySetting::Mode(mode) => {
                    if mode == Mode::Dj {
                        crate::live_dj::party_dj_picked();
                    }
                    here.karaoke.picked(here.mode, mode);
                    here.mode = mode;
                    here.votes = Votes::default();
                }
                PartySetting::Turns(turns) => here.turns = turns,
            }
        }
        if arranges {
            let owner = owners();
            self.with_own_queue(|queue| {
                // The queue first, as everywhere that holds both.
                if let Some(here) = PARTY.lock().unwrap().as_ref() {
                    here.turns.arrange(here.mode, &here.members, queue, owner);
                }
            });
            self.changed();
        }
        RESEND.store(true, Ordering::SeqCst);
        bump();
    }

    /// The host's vote from another of the account's devices.
    pub(crate) fn party_own_vote(&self, vote: &Vote) {
        let me = PARTY.lock().unwrap().as_ref().map(|h| party_votes::voter(&h.ticket.member_id));
        if let Some(me) = me {
            self.party_take_vote(&me, vote);
        }
    }

    /// As the phone playing the Party: `who`'s press, counted and shown. The
    /// count alone redraws only what it moves, not a press that moves nothing.
    fn party_take_vote(&self, who: &str, vote: &Vote) {
        match PARTY.lock().unwrap().as_mut().filter(|h| h.ticket.host && h.mode.by_votes()) {
            Some(here) => here.votes.take(who, vote),
            None => return,
        };
        self.party_count_votes();
        bump();
    }

    /// As the phone playing the Party: someone (a guest's member id, or None
    /// for the host) adds a song waiting already, which is their vote for it
    /// in Voting. Whether it counted.
    pub(crate) fn party_vote_again(&self, video_id: &str, from: Option<&str>) -> bool {
        if !by_votes() {
            return false;
        }
        // A song only just added has its adder's own vote first.
        self.party_count_votes();
        let counted = PARTY.lock().unwrap().as_mut().is_some_and(|here| {
            let who = party_votes::voter(from.unwrap_or(&here.ticket.member_id));
            here.votes.again(&who, video_id)
        });
        if counted {
            self.party_count_votes();
            bump();
        }
        counted
    }

    /// As the phone playing the Party: the queue in the order of the votes, and
    /// the song skipped once enough want it.
    fn party_count_votes(&self) {
        // The votes are for the queue a preview has set aside, not its pair.
        if !by_votes() || self.held.lock().unwrap().is_some() {
            return;
        }
        let adders = ADDERS.lock().unwrap().clone().unwrap_or_default();
        let (moved, changed, skipped) = {
            // The queue first, as everywhere that holds both.
            let mut queue = self.queue.lock().unwrap();
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut().filter(|h| !h.members.is_empty()) else { return };
            let before = here.votes.clone();
            here.votes.members(&here.members);
            let members = &here.members;
            let adder = |s: &Song| party_votes::voter_named(members, adders.get(&s.video_id));
            let moved = here.votes.arrange(&mut queue, |s: &Song| Some(s.video_id.as_str()), adder);
            let skipped = here.votes.skip_passed().then(|| queue.current().map(|s| s.title.clone()).unwrap_or_default());
            (moved, here.votes != before, skipped)
        };
        if moved {
            self.changed();
        }
        if changed {
            bump();
        }
        if let Some(title) = skipped {
            note(format!("The Party voted to skip {title}"));
            let _ = self.next();
        }
    }

    /// Adds a song to the queue by hand, where the Party's mode has it, for
    /// the guest `by` or this phone's own user, `batch` as one of a whole
    /// list.
    pub(crate) fn queue_by_hand(&self, song: Song, by: Option<&Adder>, batch: bool) -> Added {
        let id = song.video_id.clone();
        let (who, owner) = (by.map(|a| a.id.as_str()), owners());
        let place = match PARTY.lock().unwrap().as_ref().filter(|h| h.ticket.host) {
            Some(h) => h.turns.place(h.mode, &h.members, who, batch, owner),
            None => Turns::default().place(Mode::Normal, &[], who, batch, owner),
        };
        let added = self.with_own_queue(|queue| queue.add_where(song, |s| s.video_id == id, place));
        if matches!(added, Added::Started | Added::Added) {
            match by {
                Some(who) => adder_set(&id, who),
                None => self.party_host_added(&id),
            }
        }
        added
    }

    /// Puts `new` in place of the song `old` at `at` in the queue, or of the
    /// one playing: a video plays as its song, or the other way. It still
    /// belongs to whoever added it, with its votes and its wait. False when
    /// the queue has moved on. The queue is held throughout, as the votes are
    /// counted holding it: counted halfway, the song would lose its own.
    pub(crate) fn swap_version(&self, at: Option<usize>, old: &str, new: &Song) -> bool {
        // The queue set aside for a preview still has the old one.
        let previewing = self.held.lock().unwrap().is_some();
        let mut queue = self.queue.lock().unwrap();
        let at = at.unwrap_or(queue.index());
        if !queue.swap_at(at, |s| s.video_id == old, new.clone()) {
            return false;
        }
        if let Some(map) = ADDERS.lock().unwrap().as_mut() {
            if let Some(who) = map.get(old).cloned() {
                map.insert(new.video_id.clone(), who);
            }
        }
        if !previewing {
            if let Some(here) = PARTY.lock().unwrap().as_mut().filter(|h| h.ticket.host) {
                here.votes.swapped(old, &new.video_id);
            }
            self.desk.lock().unwrap().swapped(old, &new.video_id);
        }
        true
    }

    /// Goes by the state just made here, or else the one another device sent,
    /// for Karaoke: vocals, whose turn it is and the big lyrics.
    fn party_sing(&self, made_here: Option<&Value>) {
        // A mix's preview is to be heard as it is.
        let previewing = self.held.lock().unwrap().is_some();
        let beat = {
            let mut party = PARTY.lock().unwrap();
            let Some(Here { karaoke, state, members, ticket, local, .. }) = party.as_mut() else { return };
            let plays = made_here.is_some() && !previewing || *local;
            karaoke.beat(made_here.unwrap_or(state), members, &ticket.member_id, plays)
        };
        if beat.changed {
            bump();
        }
        if let Some(say) = beat.say {
            note(say);
        }
        if beat.open_lyrics {
            OPEN_LYRICS.store(true, Ordering::SeqCst);
        }
    }

    /// A guest who listens on this phone: the host's song in this phone's
    /// engine, at the host's place, playing and pausing as the host does.
    /// Called every beat of the Party's thread, and does nothing unless a
    /// guest listens here. Never blocks: a song's stream is found on a
    /// thread of its own.
    fn party_follow(self: &Arc<Self>) {
        let (song, clock, muted, mix, host_next) = {
            let party = PARTY.lock().unwrap();
            let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.local) else { return };
            (
                here.songs.first().map(|(s, _)| s.clone()),
                here.clock.clone(),
                here.muted,
                party::host_mix(&here.state),
                here.state["next"][0]["video_id"].as_str().map(str::to_string),
            )
        };
        // Not with the sleep timer set to the song's end, which stops here instead.
        let mix = mix.filter(|_| !self.sleeps_after_host_song());
        let status = &self.audio.status;
        let state = status.state.load(Ordering::SeqCst);
        let (Some(song), Some(clock)) = (song, clock) else {
            // The host plays nothing now: nothing to follow on.
            if state == audio::PLAYING && LOADED.lock().unwrap().is_some() {
                self.audio.pause();
            }
            return;
        };
        let want = clock.playing && !muted;
        let host = clock.position_ms();
        let mut loaded = LOADED.lock().unwrap();
        // The sleep timer was set to the end of the song, and the song here
        // is over: the host moved on, or this copy ran out. The queue
        // thread, which checks this for the phone's own songs, stands aside.
        let song_over = loaded
            .as_ref()
            .is_some_and(|l| !l.failed && (l.video_id != song.video_id || state == audio::ENDED));
        if song_over && !muted && self.sleeps_after_host_song() {
            if state == audio::PLAYING {
                self.audio.pause();
            }
            drop(loaded);
            self.party_paused_here();
            self.sleep_done();
            return;
        }
        // Mixed into the host's next song here before the host's state says
        // it moved on too: left playing, unless the host went elsewhere or
        // never follows.
        let ahead_of_host = loaded.as_ref().is_some_and(|l| {
            l.video_id != song.video_id
                && host_next.as_deref() == Some(l.video_id.as_str())
                && l.mixed.as_ref().is_some_and(|(_, at)| Instant::now().saturating_duration_since(*at) < party::MIX_WAIT_FOR_HOST)
        });
        if ahead_of_host {
            return;
        }
        let reload = match loaded.as_ref() {
            None => true,
            Some(l) if l.video_id != song.video_id => true,
            // Something else took the engine (the guest's own song, say).
            Some(l) if !l.failed && status.generation.load(Ordering::SeqCst) != l.generation => true,
            Some(l) => {
                let waited = l.tried.elapsed();
                // The copy ran out or stopped while the host is still in the song.
                let ended_early = state == audio::ENDED
                    && want
                    && clock.duration_ms() > 0
                    && host + 3000 < clock.duration_ms();
                ((l.failed || state == audio::FAILED) && waited >= RETRY)
                    || ((ended_early || (state == audio::IDLE && want)) && waited >= REOPEN)
            }
        };
        if reload {
            let retry = loaded.as_ref().is_some_and(|l| l.video_id == song.video_id);
            // The song before the host's skip must not play on while the next is found.
            if !retry && state == audio::PLAYING {
                self.audio.pause();
            }
            drop(loaded);
            // A phone silenced by a call waits to be unmuted before it opens anything.
            if !muted {
                self.party_open(song, retry);
            }
            return;
        }
        let Some(l) = loaded.as_mut() else { return };
        if l.failed {
            return;
        }
        let now = Instant::now();
        match state {
            audio::PLAYING if !want => {
                self.audio.pause();
                self.audio.speed(1.0);
                l.governor = Governor::new();
            }
            audio::PAUSED if want => {
                // Playing again after a pause: the first readings are not trusted.
                l.governor.reset(now);
                // Silenced here a while (a call, another app) while the host
                // played on: to the host's place first, not the old one.
                let ours = status.position_ms.load(Ordering::SeqCst);
                let aim = party::listen_aim(host, clock.out_ms(), output_latency());
                if (ours as i64 - aim as i64).abs() >= Governor::SEEK_MS {
                    self.audio.seek((aim + SEEK_LEAD_MS) as f32 / 1000.0);
                }
                self.audio.play();
            }
            // Playing along: how far this phone is from the host, judged over
            // a few readings, closed by a hair of speed or, if big, a jump.
            audio::PLAYING => {
                let near_end = clock.duration_ms() > 0 && host + 1500 >= clock.duration_ms();
                // Where the engine should be: the host's place, less how
                // late the host's own sound is, plus how late this phone's is.
                let aim = party::listen_aim(host, clock.out_ms(), output_latency());
                let ours = status.position_now_ms();
                // In the host's mix, the speed lanes move this place: the
                // governor keeps out until it is over, then starts fresh.
                let mixing = match &l.mixed {
                    Some((plan, at)) if party::in_mix_window(plan, now.saturating_duration_since(*at)) => true,
                    Some(_) => {
                        l.mixed = None;
                        l.governor.reset(now);
                        false
                    }
                    None => false,
                };
                // The host's mix into its next song, when it comes.
                if let (true, false, Some(mix)) = (want, mixing, mix.as_ref()) {
                    let opened = NEXT_UP.lock().unwrap().clone().filter(|(v, _)| *v == mix.video_id);
                    let ready = opened.as_ref().is_some_and(|(_, token)| status.prepared.load(Ordering::SeqCst) == *token);
                    match party::mix_step(mix, ours, opened.is_some(), ready) {
                        party::MixStep::Open => {
                            drop(loaded);
                            self.party_open_next(mix.video_id.clone());
                            return;
                        }
                        party::MixStep::Start { plan, starts_in_ms } => {
                            let token = opened.map(|(_, t)| t).unwrap_or_default();
                            *NEXT_UP.lock().unwrap() = None;
                            let generation = LOCAL_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
                            self.audio.crossfade(token, generation, plan.clone());
                            *loaded = Some(Loaded {
                                video_id: mix.video_id.clone(),
                                generation,
                                tried: now,
                                governor: Governor::new(),
                                failed: false,
                                logged: now,
                                mixed: Some((plan, now + Duration::from_millis(starts_in_ms))),
                            });
                            return;
                        }
                        party::MixStep::Nothing => {}
                    }
                }
                if !near_end && !mixing {
                    let gap = ours as i64 - aim as i64;
                    let fix = l.governor.step(gap, now);
                    if l.logged.elapsed() >= GAP_LOG_EVERY || fix.seek {
                        l.logged = now;
                        crate::playing::log(&format!(
                            "party: gap {gap} ms (host out {} ms, ours {} ms), speed {:.3}{}",
                            clock.out_ms(),
                            output_latency(),
                            fix.speed.unwrap_or(l.governor.speed()),
                            if fix.seek { ", seek" } else { "" }
                        ));
                    }
                    if fix.seek {
                        self.audio.seek((aim + SEEK_LEAD_MS) as f32 / 1000.0);
                    }
                    if let Some(speed) = fix.speed {
                        self.audio.speed(speed);
                    }
                }
            }
            _ => {}
        }
    }

    /// A guest's: the mix the host's song came in on, while the host is
    /// still in it, for the mix animation. None otherwise.
    pub(crate) fn party_mix_in(&self) -> Option<crate::MixState> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref().filter(|h| !h.ticket.host)?;
        let (length_ms, elapsed_ms) = here.came_in?.shown(here.clock.as_ref()?.position_ms())?;
        Some(crate::MixState { length_ms, elapsed_ms })
    }

    /// Opens the song the host's mix comes into, beside the playing one, on
    /// a thread of its own. If it can't be found, no mix: the host's change
    /// cuts to it as before.
    fn party_open_next(self: &Arc<Self>, video_id: String) {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::SeqCst) + 1;
        *NEXT_UP.lock().unwrap() = Some((video_id.clone(), token));
        let me = self.clone();
        let _ = std::thread::Builder::new().name("party-next".into()).spawn(move || {
            let input = match tonearm_core::offline::local_file(&video_id) {
                Some(path) => Input::File(path),
                None => match me.resolver.resolve(&video_id) {
                    Ok(stream) => Input::Http { url: stream.url, headers: stream.headers, cache_as: Some(video_id.clone()) },
                    Err(message) => {
                        crate::playing::log(&format!("party: the host's next song didn't open: {message}"));
                        return;
                    }
                },
            };
            // Still the song to open, with this phone listening.
            let wanted = NEXT_UP.lock().unwrap().as_ref().is_some_and(|(_, t)| *t == token);
            if wanted && me.party_listening_here() {
                me.audio.prepare(input, token);
            }
        });
    }

    /// Finds the stream of the host's song and opens it, on a thread of its
    /// own, so the Party's events and clock carry on meanwhile.
    fn party_open(self: &Arc<Self>, song: Song, retry: bool) {
        {
            let mut opening = OPENING.lock().unwrap();
            if opening.as_deref() == Some(song.video_id.as_str()) {
                return;
            }
            *opening = Some(song.video_id.clone());
        }
        let me = self.clone();
        let id = song.video_id.clone();
        let spawned = std::thread::Builder::new().name("party-open".into()).spawn(move || {
            // Cleared however this ends.
            struct Done(String);
            impl Drop for Done {
                fn drop(&mut self) {
                    let mut opening = OPENING.lock().unwrap();
                    if opening.as_deref() == Some(self.0.as_str()) {
                        *opening = None;
                    }
                }
            }
            let _done = Done(song.video_id.clone());
            me.party_load(&song, retry);
        });
        if spawned.is_err() {
            let mut opening = OPENING.lock().unwrap();
            if opening.as_deref() == Some(id.as_str()) {
                *opening = None;
            }
        }
    }

    /// Opens the host's song in this phone's engine, at the host's place as
    /// it is once the stream is found, playing or held paused as the host
    /// is. Blocks while the stream is found.
    fn party_load(&self, song: &Song, retry: bool) {
        let now = Instant::now();
        let mut mark =
            Loaded { video_id: song.video_id.clone(), generation: 0, tried: now, governor: Governor::new(), failed: false, logged: now, mixed: None };
        // A link that failed once is not asked for again as it was.
        if retry {
            self.resolver.forget(&song.video_id);
        }
        let input = match tonearm_core::offline::local_file(&song.video_id) {
            Some(path) => Input::File(path),
            None => match self.resolver.resolve(&song.video_id) {
                Ok(stream) => Input::Http { url: stream.url, headers: stream.headers, cache_as: Some(song.video_id.clone()) },
                Err(message) => {
                    eprintln!("tonearm: the Party's song didn't open: {message}");
                    mark.failed = true;
                    if self.party_listening_here() {
                        *LOADED.lock().unwrap() = Some(mark);
                    }
                    return;
                }
            },
        };
        // Held from the check to the load, so leaving the Party or turning
        // this off can't land between them and leave the host's song playing.
        let mut loaded = LOADED.lock().unwrap();
        // The host's place now, which moved on while the stream was found.
        // The guest may have left, or turned this off, or the host changed song.
        let (at_ms, host_out, play) = {
            let party = PARTY.lock().unwrap();
            let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.local) else { return };
            let current = here.songs.first().map(|(s, _)| s.video_id.as_str());
            match here.clock.as_ref().filter(|_| current == Some(song.video_id.as_str())) {
                Some(clock) => (clock.position_ms(), clock.out_ms(), clock.playing && !here.muted),
                None => return,
            }
        };
        // A range of its own, so the queue's thread never takes the host's
        // song for the phone's own.
        let generation = LOCAL_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        self.audio.load(input, generation);
        *self.sounding.lock().unwrap() = None;
        // Commands run in order, so these land once the song is open.
        let aim = party::listen_aim(at_ms, host_out, output_latency());
        if aim > 0 {
            self.audio.seek((aim + SEEK_LEAD_MS) as f32 / 1000.0);
        }
        if !play {
            self.audio.pause();
        }
        mark.governor.reset(Instant::now());
        mark.generation = generation;
        *loaded = Some(mark);
    }

    /// Whether this phone's engine holds the host's song, not the phone's own.
    pub(crate) fn party_engine_borrowed(&self) -> bool {
        LOADED.lock().unwrap().is_some()
    }

    /// This phone's sound was paused by something here (the sleep timer, a
    /// call): a guest listening here stays silent until they press play.
    pub(crate) fn party_paused_here(&self) {
        if let Some(here) = PARTY.lock().unwrap().as_mut().filter(|h| !h.ticket.host && h.local) {
            here.muted = true;
        }
    }

    /// Whether this phone's engine is on the host's song now. Not so once
    /// the guest played their own while the host had nothing on.
    fn party_sounds(&self) -> bool {
        let generation = self.audio.status.generation.load(Ordering::SeqCst);
        LOADED.lock().unwrap().as_ref().is_some_and(|l| !l.failed && l.generation == generation)
    }

    /// Stops the guest's own song, one still loading too, and keeps its
    /// place to put it back. Takes the queue's lock: never call it holding
    /// PARTY.
    fn party_put_own_aside(&self) {
        self.stand_down();
        let status = &self.audio.status;
        let own_ms = match self.waiting() {
            Some((_, ms)) => ms,
            None if matches!(status.state.load(Ordering::SeqCst), audio::PLAYING | audio::PAUSED)
                && status.generation.load(Ordering::SeqCst) == self.generation.load(Ordering::SeqCst) =>
            {
                status.position_ms.load(Ordering::SeqCst)
            }
            None => 0,
        };
        OWN_MS.store(own_ms, Ordering::SeqCst);
    }

    /// The guest's own song back where it was left, paused, after the
    /// engine played the host's.
    fn party_restore_own(&self) {
        NEXT_UP.lock().unwrap().take();
        if LOADED.lock().unwrap().take().is_none() {
            return;
        }
        self.audio.stop();
        if let Some(song) = self.current_song() {
            *self.resume_at.lock().unwrap() = Some((song.video_id, OWN_MS.load(Ordering::SeqCst)));
        }
        self.loading.store(false, Ordering::SeqCst);
        self.changed();
    }

    /// The Party the account is in, from Tonearm Connect: another device
    /// started or joined it (or it was already when this phone came
    /// online), so this phone goes in with the account's ticket; or the
    /// account left it, so this phone leaves too, without telling the Party.
    pub(crate) fn party_from_account(self: Arc<Self>, ticket: Option<Ticket>) {
        let current = PARTY.lock().unwrap().as_ref().map(|h| (h.ticket.code.clone(), h.ticket.host));
        match (ticket, current) {
            (Some(ticket), Some((code, _))) if ticket.code == code => {}
            (Some(ticket), current) => {
                if current.is_some() {
                    self.party_leave_here();
                }
                // A guest's entering says so itself.
                if ticket.host {
                    note(format!("You're in {}", ticket.name));
                }
                self.party_enter(ticket, true);
            }
            (None, Some((_, host))) => {
                self.party_leave_here();
                note(if host { "The Party ended" } else { "You left the Party" });
            }
            (None, None) => {}
        }
    }

    /// Signed out of the account, or removed from it: this phone no longer
    /// hosts the account's Party.
    pub(crate) fn party_signed_out(&self) {
        if PARTY.lock().unwrap().as_ref().is_some_and(|h| h.ticket.host) {
            self.party_leave_here();
            note("You left the Party, as this phone is signed out");
        }
    }

    /// Out of the Party on this phone alone: a guest's own queue and song
    /// back, the Party's thread stopped. What it was, if there was one.
    fn party_leave_here(&self) -> Option<Here> {
        let here = PARTY.lock().unwrap().take()?;
        party::set_listens_here(&here.ticket.code, false);
        if here.local {
            self.party_restore_own();
        }
        self.changed();
        if let Some(stop) = STOP.lock().unwrap().take() {
            stop.store(true, Ordering::SeqCst);
        }
        ADDERS.lock().unwrap().take();
        crate::friends::party_changed();
        bump();
        self.cast_parts_changed();
        Some(here)
    }

    /// Into a Party. `from_account` when another of the account's devices
    /// is in it already (see `party_from_account`); otherwise they follow.
    fn party_enter(self: Arc<Self>, ticket: Ticket, from_account: bool) {
        if !from_account {
            crate::connect::set_party(Some(&ticket));
        }
        crate::friends::party_changed();
        if !ticket.host {
            // A preview's pair isn't the guest's own queue, which waits.
            self.put_held_back();
        }
        // The app reopened during the Party: this phone still plays it, once
        // play is pressed, as its own queue comes back paused.
        let local = from_account && !ticket.host && party::listens_here(&ticket.code);
        let live = Arc::new(Live::connect(&ticket));
        let stop =Arc::new(AtomicBool::new(false));
        *STOP.lock().unwrap() = Some(stop.clone());
        *ADDERS.lock().unwrap() = Some(HashMap::new());
        *TV.lock().unwrap() = Default::default();
        *PARTY.lock().unwrap() = Some(Here {
            ticket: ticket.clone(),
            live: live.clone(),
            members: Vec::new(),
            people: People::default(),
            others_control: false,
            shared_pause: true,
            mode: party::first_mode(&ticket.code),
            turns: Turns::default(),
            votes: Votes::default(),
            karaoke: Karaoke::default(),
            note: String::new(),
            asked: None,
            state: Value::Null,
            clock: None,
            songs: Vec::new(),
            local,
            muted: local,
            skips: Default::default(),
            swapped: None,
            came_in: None,
        });
        if ticket.host {
            // Whether Party DJ can be used, for the picker to say.
            std::thread::spawn(tonearm_core::dj::live::check_access);
        }
        if !ticket.host {
            // Their own music plays on until the host's first song comes.
            note(format!("You joined {}", ticket.name));
        }
        bump();
        self.cast_parts_changed();
        let me = self.clone();
        std::thread::Builder::new()
            .name("party-phone".into())
            .spawn(move || me.party_run(ticket, live, stop))
            .ok();
    }

    /// The Party's thread: the room's events, and the host's state.
    fn party_run(self: Arc<Self>, ticket: Ticket, live: Arc<Live>, stop: Arc<AtomicBool>) {
        READS_MESSAGES.set(true);
        let mut pacer = Pacer::default();
        while !stop.load(Ordering::SeqCst) {
            if let Some(event) = live.next_event(Duration::from_millis(250)) {
                if !self.party_event(&ticket, &live, event) {
                    return;
                }
            }
            if !ticket.host {
                self.party_follow();
            }
            // Sent by the account's device that plays the Party.
            if ticket.host && crate::connect::holds_party() {
                self.party_count_votes();
                if RESEND.swap(false, Ordering::SeqCst) {
                    pacer.reset();
                }
                let state = self.party_state();
                self.party_sing(Some(&state));
                if pacer.due(&state) {
                    live.send_state(state);
                }
            } else {
                self.party_sing(None);
            }
        }
    }

    /// Handles one event. False when the Party is over for this phone.
    fn party_event(&self, ticket: &Ticket, live: &Live, event: Event) -> bool {
        let mut over: Option<String> = None;
        // The guest's songs changed, so the player and queue read them again.
        let moved;
        // What the host plays, while another of the account's devices may play it.
        let mut host_state = None;
        // Who added the songs to come, when a host's app reopened.
        let mut reopened = None;
        // The host's first song came, to a guest: whether they had silenced
        // this phone.
        let began;
        {
            let mut party = PARTY.lock().unwrap();
            let Some(here) = party.as_mut() else { return false };
            let before = songs_key(here);
            let nothing_on = here.songs.is_empty();
            match event {
                Event::Welcome { name, others_control, members, state } => {
                    here.ticket.name = name;
                    here.others_control = others_control;
                    let first = here.members.is_empty();
                    here.set_members(members);
                    here.note.clear();
                    if ticket.host {
                        if first && crate::connect::holds_party() {
                            // With a state already, the app reopened during
                            // its own Party.
                            if let Some(party::Kept { shared_pause, mode, turns, adders }) = party::Kept::of(&state) {
                                here.shared_pause = shared_pause;
                                here.mode = mode;
                                here.turns = turns;
                                here.votes = Votes::of_state(&state);
                                here.people.hear(&state, &mut here.members);
                                reopened = Some((adders, here.votes.clone()));
                            } else {
                                here.others_control = false;
                                live.send(party::others_control(false));
                            }
                        }
                        // Another device plays it, or did until a moment
                        // ago: as it stands, for when it moves here.
                        if state.is_object() && !crate::connect::holds_party() {
                            host_state = Some(state.clone());
                            take_state(here, state, true);
                        }
                        RESEND.store(true, Ordering::SeqCst);
                    } else {
                        take_state(here, state, true);
                    }
                }
                Event::Members(members) => here.set_members(members),
                Event::State(state) => {
                    if ticket.host {
                        host_state = Some(state.clone());
                    }
                    take_state(here, state, false)
                }
                Event::Settings { others_control } => here.others_control = others_control,
                Event::Refused(message) => {
                    // What a guest expected to happen didn't: back to the
                    // host's last word.
                    if !ticket.host && !here.state.is_null() {
                        let state = here.state.clone();
                        take_state(here, state, true);
                    }
                    let mut letters = message.chars();
                    note(letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or(message));
                }
                Event::Reconnecting => here.note = "Reconnecting…".into(),
                Event::Removed => over = Some("The host removed you from the Party".into()),
                Event::Ended(reason) => {
                    over = Some(match reason.as_str() {
                        // Ended by this account's own host, maybe on another device.
                        "ended by the host" if ticket.host => "The Party ended".into(),
                        "ended by the host" => "The host ended the Party".into(),
                        "" => "The Party ended".into(),
                        other => format!("The Party ended: {other}"),
                    })
                }
                Event::Command { from, from_name, command, args } => {
                    drop(party);
                    // Every one of the account's devices hears it; the one
                    // that plays the Party carries it out.
                    if ticket.host && crate::connect::holds_party() {
                        self.party_command(live, &from, &from_name, &command, &args);
                    } else if ticket.host && command == "add" {
                        crate::connect::keep_party_add(&from, &from_name, &args);
                    }
                    bump();
                    return true;
                }
            }
            moved = songs_key(here) != before;
            began = (!ticket.host && nothing_on && !here.songs.is_empty()).then_some(here.muted);
        }
        if let Some(muted) = began.filter(|_| !self.party_sounds()) {
            self.party_put_own_aside();
            // Only their own song was stopped, not the Party's sound here.
            if let Some(here) = PARTY.lock().unwrap().as_mut() {
                here.muted = muted;
            }
        }
        // Another of the account's devices plays the Party: who added its
        // songs, for the avatars, and for when it moves here.
        if let Some((adders, votes)) = reopened {
            *ADDERS.lock().unwrap() = Some(adders);
            let owner = owners();
            self.queue.lock().unwrap().requeue(|s| owner(s).is_some() || votes.has(&s.video_id));
            self.changed();
        }
        if let Some(state) = host_state.filter(|_| !crate::connect::holds_party()) {
            for (item, by) in party::state_songs(&state) {
                if let (Some(id), Some(by)) = (item.video_id, by) {
                    adder_set(&id, &by);
                }
            }
        }
        if moved {
            self.changed();
        }
        bump();
        if let Some(message) = over {
            // A guest's own queue and song come back. The account's other
            // devices leave it too.
            self.party_leave_here();
            crate::connect::set_party(None);
            note(message);
            return false;
        }
        true
    }

    /// What the host sends: the song, playing or not, where in it and when
    /// that was measured, and the next songs with who added each.
    fn party_state(&self) -> Value {
        let shown = shown_adders();
        let (song, next, queued) = {
            let queue = self.queue.lock().unwrap();
            let sent = |(at, s): (usize, &Song)| party::with_adder(party_song(s), shown(&queue, at).as_ref());
            let mut coming = queue.items().iter().enumerate().skip(queue.index());
            (coming.next().map(sent), coming.take(party::STATE_NEXT).map(sent).collect(), queue.ahead())
        };
        let playback = self.playback();
        // Where it mixes and the line under the seek bar, as a Tonearm
        // Connect remote is sent them, for guests to show.
        let mix_span_ms = match self.mix_span_ms()[..] {
            [from, to] => Some((from.max(0) as u64, to.max(0) as u64)),
            _ => None,
        };
        let status = self.status_line(tonearm_core::play_status::Viewer::Party);
        // Read before the state is put together: a lock taken inside it is
        // held to its end, and the next one would wait forever.
        let shared_pause = PARTY.lock().unwrap().as_ref().is_none_or(|h| h.shared_pause);
        let mode = host_mode();
        let mut state = party::HostState {
            song,
            next,
            playing: matches!(playback.state, crate::PlayState::Playing),
            position_ms: playback.position_ms + self.audio.status.position_age_ms(),
            duration_ms: playback.duration_ms,
            out_ms: output_latency(),
            shared_pause,
            mode,
            mix: HOST_MIX.lock().unwrap().clone(),
            mix_span_ms,
            status,
            queued,
        }
        .to_json();
        if let Some(here) = PARTY.lock().unwrap().as_ref() {
            here.people.put_in(&mut state, &here.members);
            here.turns.put_in(&mut state);
            if here.mode.by_votes() {
                here.votes.put_in(&mut state);
            }
        }
        state
    }

    /// A guest's add that another of the account's devices heard while this
    /// phone was offline, or this one kept before it played the Party.
    pub(crate) fn party_missed_add(&self, from: &str, from_name: &str, args: &Value) {
        let live = PARTY.lock().unwrap().as_ref().filter(|h| h.ticket.host).map(|h| h.live.clone());
        if let Some(live) = live.filter(|_| crate::connect::holds_party()) {
            self.party_command(&live, from, from_name, "add", args);
        }
    }

    /// Carries out a guest's request, as host.
    fn party_command(&self, live: &Live, from: &str, from_name: &str, command: &str, args: &Value) {
        let (reorder, next, now) = match PARTY.lock().unwrap().as_ref() {
            Some(h) => (h.mode.guests_reorder(), h.may_reorder(), h.picks_now()),
            None => return,
        };
        match command {
            "add" => self.party_add(live, from, from_name, args, next && args["next"].as_bool().unwrap_or(false)),
            // From a guest on an older version, or whose app hasn't heard of
            // the mode yet: a song picked waits its turn, and a drag is
            // undone by the state sent again.
            "play_item" if !reorder || !now && args["index"].is_null() => self.party_add(live, from, from_name, args, false),
            "play_item" => {
                let Some(id) = party::song_from(&args["item"]).and_then(|i| i.video_id) else { return };
                let Some(command) = tonearm_core::connect_link::Command::parse(command, args) else { return };
                let fresh = !self.party_waiting(&id);
                self.carry_out_command(command);
                if let Some(who) = adder_of(from, from_name).filter(|_| fresh) {
                    adder_set(&id, &who);
                    self.changed();
                }
            }
            "take_out" => {
                let Some(id) = party::song_from(&args["item"]).and_then(|i| i.video_id) else { return };
                let Some(who) = adder_of(from, from_name) else { return };
                if !ADDERS.lock().unwrap().as_ref().and_then(|map| map.get(&id)).is_some_and(|a| a.same(&who)) {
                    return;
                }
                let at = self.queue.lock().unwrap().find_queued(|s| s.video_id == id);
                if let Some(at) = at {
                    self.guest_took_out(at);
                }
            }
            "move" if !reorder => RESEND.store(true, Ordering::SeqCst),
            // A guest's drag: places among the next songs, checked against
            // the song they saw there.
            "move" => {
                let places = {
                    let queue = self.queue.lock().unwrap();
                    party::move_places(args, queue.index(), queue.items().len(), |at, id| {
                        queue.items().get(at).is_some_and(|s| s.video_id == id)
                    })
                };
                if let Some((from, to)) = places {
                    self.move_in_queue(from as u32, to as u32);
                }
            }
            "vote" => {
                let Some(vote) = Vote::from_args(args) else { return };
                self.party_take_vote(&party_votes::voter(from), &vote);
            }
            // A guest in a browser searching for something to add.
            "search" => live.answer_search(&self.client, from, args),
            "next" | "seek" if !party::still_on(args, self.current_song().as_ref().map(|s| s.video_id.as_str())) => {}
            // "Pause for everyone" off: a guest's pause is only their own.
            // A guest on an older version, or in a browser, still asks.
            "pause" if !PARTY.lock().unwrap().as_ref().is_none_or(|h| h.shared_pause) => {}
            // The song a Next went to is still being found: a pause has it
            // wait, and it plays by itself.
            "pause" | "play" if matches!(self.playback().state, crate::PlayState::Loading) => {
                if command == "pause" {
                    self.stand_down();
                }
            }
            _ => {
                if let Some(command) = tonearm_core::connect_link::Command::parse(command, args) {
                    self.carry_out_command(command);
                }
            }
        }
    }

    /// Whether a song plays now or is queued already: whoever added it did.
    fn party_waiting(&self, id: &str) -> bool {
        self.with_own_queue(|queue| queue.current().into_iter().chain(queue.queued_items()).any(|s| s.video_id == id))
    }

    /// Adds a guest's songs, as host, with their avatar on the rows: next, or
    /// among the songs queued by hand, before the rest of the list.
    /// A song already queued stays where it is, or moves up for Play next.
    fn party_add(&self, live: &Live, from: &str, from_name: &str, args: &Value, next: bool) {
        let songs: Vec<Song> = party_list::added(args).iter().filter_map(song).collect();
        let Some(who) = adder_of(from, from_name) else { return };
        if let Some((old, new)) = party_swap::instead(args).zip(songs.first()) {
            // Gone from the queue meanwhile, the new song is added as any other.
            if !matches!(self.party_swap_in(Some(&who), old, new), None | Some(Swap::Gone { .. })) {
                return;
            }
        }
        // Repeating one song would keep theirs from ever playing.
        self.with_own_queue(|queue| {
            if queue.repeat == Repeat::One {
                queue.set_repeat(Repeat::Off);
            }
        });
        let batch = party_list::is_batch(args);
        let mode = host_mode();
        let (mut first, mut count, mut starts, mut moved) = (String::new(), 0, false, false);
        for song in songs {
            let (id, title) = (song.video_id.clone(), song.title.clone());
            if self.party_waiting(&id) {
                self.party_vote_again(&id, Some(from));
                moved |= self.with_own_queue(|queue| party_list::ask_again(queue, mode, next, |s| s.video_id == id));
                continue;
            }
            let added = if next {
                adder_set(&id, &who);
                self.with_own_queue(|queue| queue.play_next(song, |s| s.video_id == id))
            } else {
                self.queue_by_hand(song, Some(&who), batch)
            };
            if matches!(added, Added::Playing | Added::AlreadyQueued) {
                continue;
            }
            starts |= matches!(added, Added::Started);
            if count == 0 {
                first = title;
            }
            count += 1;
        }
        if count == 0 {
            if moved {
                self.changed();
            }
            return;
        }
        live.send(party::added(from, count));
        let name = &who.name;
        note(if count == 1 { format!("{name} added {first}") } else { format!("{name} added {count} songs") });
        self.changed();
        if starts {
            let _ = self.play_current();
        }
    }

    /// A guest's Play next or Add to queue: to the Party. None when this
    /// phone isn't a guest in one.
    pub(crate) fn party_guest_add(&self, song: &Song, next: bool) -> Option<String> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref().filter(|h| !h.ticket.host)?;
        let next = next && here.may_reorder();
        let place = here.songs.iter().position(|(s, _)| s.video_id == song.video_id).filter(|_| !next);
        let Some(told) = party_list::waiting_already(place, party::queued(&here.state)) else {
            if party::host_away(&here.members) {
                return Some(party::HOST_AWAY.into());
            }
            here.live.send(json!({ "type": "add", "item": party_song(song), "next": next }));
            return Some(format!("Added {} to {}", song.title, here.ticket.name));
        };
        let voted = here.votes.voted(&song.video_id, &party_votes::voter(&here.ticket.member_id));
        if !here.mode.by_votes() || voted || place == Some(0) {
            return Some(told);
        }
        drop(party);
        // Wanting it too is a vote for it.
        self.party_vote(song.video_id.clone(), false);
        Some(party_list::voted_for(&song.title))
    }

    /// A guest's: where the host will mix into the next song, start and end
    /// in milliseconds, for the seek bar's band; empty for none or a host
    /// too old to say.
    pub(crate) fn party_remote_mix_ms(&self) -> Vec<i64> {
        let party = PARTY.lock().unwrap();
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host) else { return Vec::new() };
        let Some(from) = here.state["mix_ms"].as_i64() else { return Vec::new() };
        vec![from, here.state["mix_end_ms"].as_i64().unwrap_or(from)]
    }

    /// A guest's: the host's line under the seek bar.
    pub(crate) fn party_remote_status(&self) -> String {
        let party = PARTY.lock().unwrap();
        party
            .as_ref()
            .filter(|h| !h.ticket.host)
            .and_then(|h| h.state["status"].as_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// A guest's view of the host's song, place and queue. None for the
    /// host, outside a Party, and until the host has said what plays.
    pub(crate) fn party_remote_view(&self) -> Option<Remote> {
        let party = PARTY.lock().unwrap();
        let here = party.as_ref().filter(|h| !h.ticket.host)?;
        let clock = here.clock.clone().filter(|_| !here.songs.is_empty())?;
        Some(Remote {
            songs: here.songs.iter().map(|(s, _)| s.clone()).collect(),
            reach: Reach::of_guest(here.others_control, here.local, clock.playing),
            clock,
            line: format!("In {}", here.ticket.name),
            muted: here.local && here.muted,
            shuffle: false,
            repeat: tonearm_core::session::Repeat::Off,
            connect: false,
        })
    }

    /// As a guest, asks the host for `command` instead of doing it here.
    /// What's asked shows at once, when the host lets guests change what's
    /// playing. False when this phone isn't a guest showing the host's song.
    pub(crate) fn party_remote(&self, command: &str, args: Value) -> bool {
        let mut party = PARTY.lock().unwrap();
        let Some(here) = party.as_mut().filter(|h| !h.ticket.host && h.clock.is_some()) else { return false };
        // A guest's pause is their own when the host turned "Pause for
        // everyone" off, or doesn't let guests control at all.
        let own_pause = !here.others_control || !here.shared_pause;
        if here.local {
            // Play on this phone is wanted again.
            if command == "play" {
                // Only this phone was silent, and the host plays on: just
                // unmute, which comes back in at the host's place.
                let host_playing = here.clock.as_ref().is_some_and(|c| c.playing);
                if std::mem::replace(&mut here.muted, false) && host_playing {
                    drop(party);
                    bump();
                    return true;
                }
            }
            let own = if command == "pause" { own_pause } else { !here.others_control };
            if own && matches!(command, "play" | "pause") {
                here.muted = command == "pause";
                drop(party);
                if command == "pause" {
                    self.pause_here();
                }
                bump();
                return true;
            }
        } else if command == "pause" && here.others_control && !here.shared_pause {
            // Listening on the host's speaker there is nothing of their own
            // to pause, and pausing it would pause everyone.
            let host = party::host_name(&here.members).to_string();
            drop(party);
            note(format!("Only {host} can pause for everyone. Play on this phone to pause just for you"));
            bump();
            return true;
        }
        if !here.others_control {
            let line = party::out_of_reach(&here.members);
            drop(party);
            note(line);
            bump();
            return true;
        }
        if let Some(clock) = here.clock.as_mut() {
            match command {
                "play" => clock.expect(None, Some(true)),
                "pause" => clock.expect(None, Some(false)),
                "seek" => clock.expect(args["ms"].as_u64(), None),
                _ => {}
            }
        }
        here.live.send(here.skips.command(command, args, &here.state));
        true
    }

    /// A guest's tap on a song in the Party's queue, by its place there (0
    /// is the song playing).
    pub(crate) fn party_remote_skip(&self, index: usize) -> bool {
        let party = PARTY.lock().unwrap();
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.clock.is_some()) else { return false };
        if let Some((song, _)) = here.songs.get(index).filter(|_| index > 0) {
            here.live.send(json!({ "type": "play_item", "item": party_song(song), "index": index - 1 }));
        }
        true
    }

    /// A guest's drag in the Party's queue, by places there (0 is the song
    /// playing). It shows moved at once when the host allows it.
    pub(crate) fn party_remote_move(&self, from: usize, to: usize) -> bool {
        let mut party = PARTY.lock().unwrap();
        let Some(here) = party.as_mut().filter(|h| !h.ticket.host && h.clock.is_some()) else { return false };
        if from == 0 || to == 0 || from >= here.songs.len() || to >= here.songs.len() {
            return true;
        }
        let id = here.songs[from].0.video_id.clone();
        here.live.send(json!({ "type": "move", "from": from - 1, "to": to - 1, "video_id": id }));
        if here.may_reorder() {
            let song = here.songs.remove(from);
            here.songs.insert(to, song);
        }
        true
    }

    /// Whether a guest here may play a song at once for everyone.
    pub(crate) fn party_guest_picks_now(&self) -> bool {
        PARTY.lock().unwrap().as_ref().is_some_and(|h| !h.ticket.host && h.picks_now())
    }

    /// A song picked to play anywhere in the app, by a guest: it joins the
    /// Party's queue. False when this phone isn't a guest.
    pub(crate) fn party_guest_play(&self, song: &Song) -> bool {
        self.party_guest_add(song, false).map(note).is_some()
    }

    /// Whether a song the host picks to play takes their turn in the queue,
    /// here or on the account's device this phone controls.
    fn host_pick_waits(&self) -> bool {
        if self.connect_remote_view().is_some() {
            return host_mode().host_waits();
        }
        let Some(current) = self.queue.lock().unwrap().current().cloned() else { return false };
        let on = matches!(self.playback().state, crate::PlayState::Playing | crate::PlayState::Loading | crate::PlayState::Paused);
        crate::connect::holds_party() && host_mode().pick_waits(on, owners()(&current))
    }

    /// Puts the host's pick in the queue as their turn, and the rest of its
    /// list behind everybody's songs. False when it should play as usual, or
    /// another device plays the Party and does this itself.
    pub(crate) fn party_host_pick(&self, songs: &[Song], index: usize, playlist_id: &Option<String>, mix: bool) -> bool {
        let Some(song) = songs.get(index) else { return false };
        if self.connect_remote_view().is_some() || !self.host_pick_waits() {
            return false;
        }
        // Not into a preview's pair.
        if self.held.lock().unwrap().is_some() {
            self.end_mix_preview();
        }
        let added = self.queue_by_hand(song.clone(), None, false);
        let voted = added == Added::AlreadyQueued && self.party_vote_again(&song.video_id, None);
        // A Spotify playlist's other songs may still be on their way.
        let more = songs.len() > 1 || playlist_id.as_deref().is_some_and(|id| self.spotify_left(id) > 0);
        let fills = more && host_mode() != Mode::Dj;
        if fills {
            self.stop_spotify_filling();
            {
                let mut queue = self.queue.lock().unwrap();
                queue.fill_behind(songs.to_vec(), index, |a, b| a.video_id == b.video_id);
                keep_adders(&queue);
            }
            self.take_playing_from();
            self.mix_mode.store(mix, Ordering::SeqCst);
            *self.playlist_origin.lock().unwrap() = playlist_id.clone();
            self.analyze_when_needed();
        } else {
            self.drop_playing_from(true);
        }
        let done = if fills { party_list::fills_in(&song.title) } else { format!("Added {} to the queue", song.title) };
        if let Ok(told) = self.after_adding(added, done, String::new()) {
            note(if voted { party_list::voted_for(&song.title) } else { told });
        }
        true
    }

    /// This phone added a song itself: the host's in a Party, even one a
    /// guest added before.
    pub(crate) fn party_host_added(&self, video_id: &str) {
        let host = own_adder();
        if let Some(map) = ADDERS.lock().unwrap().as_mut() {
            match host {
                Some(who) => map.insert(video_id.to_string(), who),
                None => map.remove(video_id),
            };
        }
    }
}

/// Whether the Party's music comes from the host's speaker alone, for a guest
/// not listening here.
pub(crate) fn heard_elsewhere() -> bool {
    PARTY.lock().unwrap().as_ref().is_some_and(|h| !h.ticket.host && !h.local)
}

/// The Party this phone hosts, for a cast's screen: its name, code and
/// who is in it, the host first. None for a guest or no Party: a guest
/// never plays the audio, so never casts.
pub(crate) fn party_for_cast() -> Option<(String, String, Vec<tonearm_core::cast::PartyMember>)> {
    let party = PARTY.lock().unwrap();
    let here = party.as_ref().filter(|h| h.ticket.host)?;
    let member = |m: &Member| tonearm_core::cast::PartyMember { name: m.name.clone(), avatar: None, host: m.host };
    let mut members: Vec<_> = here.members.iter().filter(|m| m.host).map(member).collect();
    members.extend(here.members.iter().filter(|m| !m.host && m.online).map(member));
    Some((here.ticket.name.clone(), here.ticket.code.clone(), members))
}
