//! Parties: a shared queue that a host's device plays and others add to.
//! The plan is `docs/party.md`; the server's side is `server/src/party.ts`.
//!
//! Starting a Party needs the Tonearm account; looking one up and joining
//! don't. Each member gets a token for that one Party, and keeps a live
//! connection ([`Live`]) to the Party's room on the server, which passes the
//! host's state to the guests and the guests' requests to the host.

use crate::account::{self, Qr};
use crate::innertube::agent;
use crate::party_mode::Mode;
use crate::party_turns::Turns;
use crate::queue::Queue;
use serde_json::{json, Value};
use crate::live::{Incoming, Options, Socket};
use crate::party_sync::mono_ms;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Where Party links point. The site opens the app (an Android App Link)
/// or, without the app, shows a page with the Party and a download link.
pub const LINK_BASE: &str = "https://tonearm.eli-zac.dev/party/";

/// The link for a Party's code, `K7Q-M4P`.
pub fn link(code: &str) -> String {
    format!("{LINK_BASE}{}", code.trim())
}

/// The QR code for a Party: its link, so a phone's own camera app can open it.
pub fn qr(code: &str) -> Option<Qr> {
    let made = qrcode::QrCode::new(link(code).as_bytes()).ok()?;
    Some(Qr {
        size: made.width(),
        dark: made.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect(),
    })
}

/// The Party code in a scan, a pasted link or a typed code, as `K7Q-M4P`.
/// None for anything else.
pub fn code_from(text: &str) -> Option<String> {
    let text = text.trim();
    let code = if let Some(rest) = text.strip_prefix(LINK_BASE).or_else(|| text.strip_prefix("tonearm://party/")) {
        rest.split(['?', '#', '/']).next()?
    } else if text.contains("://") {
        return None;
    } else {
        text
    };
    let clean: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    (clean.len() == 6).then(|| format!("{}-{}", &clean[..3], &clean[3..]))
}

/// A Party this device is in: which one, and its token there.
#[derive(Clone, Debug, PartialEq)]
pub struct Ticket {
    pub code: String,
    pub name: String,
    /// This device's member id in the Party.
    pub member_id: String,
    /// Good for this Party only.
    pub token: String,
    pub host: bool,
}

impl Ticket {
    /// What someone in this Party is told on opening a link to the Party `code`.
    pub fn already_in(&self, code: &str) -> String {
        match (self.code == code, self.host) {
            (true, _) => format!("You're already in {}", self.name),
            (false, true) => format!("You're hosting {}. End it first to join another Party", self.name),
            (false, false) => format!("You're in {}. Leave it first to join another Party", self.name),
        }
    }
}

/// What anyone can see of a Party before joining.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub code: String,
    pub name: String,
    pub host: String,
    pub members: u32,
    pub others_control: bool,
    /// The host's last state, as the host sent it.
    pub state: Value,
}

/// Someone in a Party.
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub host: bool,
    /// Songs they have added.
    pub added: u32,
    pub online: bool,
}

impl Member {
    /// The line under their name in the member list.
    pub fn line(&self) -> String {
        match (self.host, self.online, self.added) {
            (true, true, _) => "Host".into(),
            (true, false, _) => "Host, away".into(),
            (false, false, _) => "Away".into(),
            (false, true, 0) => "Joined".into(),
            (false, true, 1) => "Added 1 song".into(),
            (false, true, n) => format!("Added {n} songs"),
        }
    }

    /// As who adds a song.
    pub fn adder(&self) -> Adder {
        Adder { id: self.id.clone(), name: self.name.clone() }
    }
}

/// The song's cover as another device can fetch it: a web link. A download's
/// cover is a file on this device, so its web link is sent in its place.
fn shared_art(item: &crate::innertube::model::Item) -> String {
    if item.thumb.starts_with("http") {
        return item.thumb.clone();
    }
    item.video_id.as_deref().and_then(crate::offline::web_thumb).unwrap_or_default()
}

/// A song as it travels in a Party: a guest's add, the host's queue.
pub fn song_json(item: &crate::innertube::model::Item) -> Value {
    json!({
        "video_id": item.video_id,
        "title": item.title,
        "subtitle": item.subtitle,
        "artists": item.artists.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        // Their pages, beside the names (which older devices read alone),
        // so the artists and album link on the other device too.
        "artist_ids": item.artists.iter().map(|(_, id)| id.clone().unwrap_or_default()).collect::<Vec<_>>(),
        "album": item.album.as_ref().map(|(name, id)| json!({ "name": name, "id": id })),
        "art": shared_art(item),
        "duration": item.duration,
        "explicit": item.explicit,
    })
}

/// A song from a Party message. None without a video id.
pub fn song_from(v: &Value) -> Option<crate::innertube::model::Item> {
    let video_id = v["video_id"].as_str().filter(|id| !id.is_empty())?.to_string();
    // Each name with its page, when the device sent them (older ones don't).
    let ids = v["artist_ids"].as_array();
    let artists: Vec<(String, Option<String>)> = v["artists"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(i, n)| {
                    let id = ids.and_then(|ids| ids.get(i)?.as_str()).filter(|id| !id.is_empty()).map(str::to_string);
                    Some((n.as_str()?.to_string(), id))
                })
                .collect()
        })
        .unwrap_or_default();
    let album = match (v["album"]["name"].as_str(), v["album"]["id"].as_str()) {
        (Some(name), Some(id)) if !name.is_empty() && !id.is_empty() => Some((name.to_string(), id.to_string())),
        _ => None,
    };
    let subtitle = match text(v, "subtitle") {
        s if s.is_empty() => artists.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "),
        s => s,
    };
    Some(crate::innertube::model::Item {
        kind: crate::innertube::model::Kind::Song,
        title: text(v, "title"),
        subtitle,
        // A path on the sending device (older builds sent a download's) is
        // no cover here.
        thumb: Some(text(v, "art")).filter(|art| art.starts_with("http")).unwrap_or_default(),
        duration: text(v, "duration"),
        video_id: Some(video_id),
        artists,
        album,
        explicit: v["explicit"].as_bool().unwrap_or(false),
        ..Default::default()
    })
}

/// What another device plays, in a line about it: "Guide Light • Wisp".
/// None while nothing is.
pub fn playing_song(state: &Value) -> Option<String> {
    let song = song_from(&state["song"]).filter(|song| !song.title.is_empty())?;
    let by = if song.artists.is_empty() { crate::history::artist_of(&song) } else { song.artist_line() };
    Some(if by.is_empty() { song.title } else { format!("{} • {by}", song.title) })
}

/// Milliseconds since 1970, as a host stamps when it measured its place in
/// the song.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// How many of the songs after the playing one a host's state carries.
pub const STATE_NEXT: usize = 30;

/// Who added a song.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adder {
    /// Their member id. Empty from a host too old to say.
    pub id: String,
    /// As their songs show it, which stays theirs whoever else leaves.
    pub name: String,
}

impl Adder {
    /// Their member id, found by name among the `members` when it wasn't said.
    pub fn member<'a>(&'a self, members: &'a [Member]) -> Option<&'a str> {
        if !self.id.is_empty() {
            return Some(&self.id);
        }
        members.iter().find(|m| adder_name(members, &m.id, &m.name) == self.name).map(|m| m.id.as_str())
    }

    /// Whether both are one person.
    pub fn same(&self, other: &Adder) -> bool {
        if self.id.is_empty() || other.id.is_empty() { self.name == other.name } else { self.id == other.id }
    }

    /// From a song in a host's state.
    pub fn of(song: &Value) -> Option<Adder> {
        let name = song["added_by"].as_str().filter(|name| !name.is_empty())?;
        Some(Adder { id: text(song, "added_by_id"), name: name.to_string() })
    }
}

/// Which guest queued a song, for the mode's turns: None for the host's.
pub fn owner(members: &[Member], added: Option<&Adder>) -> Option<String> {
    let added = added?;
    let who = added.member(members).unwrap_or(&added.name);
    let host = members.iter().find(|m| m.host).map(|m| m.id.as_str());
    (host != Some(who)).then(|| who.to_string())
}

/// A song in a host's state (as [`song_json`] makes it), with who added it,
/// if somebody did. Older apps read the name alone.
pub fn with_adder(mut song: Value, added_by: Option<&Adder>) -> Value {
    if let Some(adder) = added_by {
        song["added_by"] = json!(adder.name);
        if !adder.id.is_empty() {
            song["added_by_id"] = json!(adder.id);
        }
    }
    song
}

/// The name a guest's songs go under. Two guests with the same name are
/// told apart by a number, as each has their own turns and avatar.
pub fn adder_name(members: &[Member], id: &str, name: &str) -> String {
    let before = members.iter().take_while(|m| m.id != id).filter(|m| m.name == name).count();
    if before == 0 || !members.iter().any(|m| m.id == id) {
        name.to_string()
    } else {
        format!("{name} {}", before + 1)
    }
}

/// What a host sends: the song, playing or not, where in it and when that
/// was measured, and the next songs with who added each. Both apps fill it
/// from their own player; [`HostState::to_json`] is the message.
pub struct HostState {
    /// The playing song, from [`song_json`] and [`with_adder`].
    pub song: Option<Value>,
    /// Up to [`STATE_NEXT`] songs after it, the same way.
    pub next: Vec<Value>,
    pub playing: bool,
    /// To the millisecond: the copy a player reads can be 50 ms old.
    pub position_ms: u64,
    pub duration_ms: u64,
    /// How late the host's sound is past its own speakers (Bluetooth), so a
    /// guest listening along can be as late. 0 where it can't be measured.
    pub out_ms: u64,
    /// "Pause for everyone", the host's switch: a guest's pause pauses the
    /// whole Party. Off, a guest's pause is their own (they listen on their
    /// own device, and come back in at the host's place), and only the
    /// host's pauses everyone.
    pub shared_pause: bool,
    /// How the queue decides whose song is next.
    pub mode: crate::party_mode::Mode,
    /// The mix the host will play from this song into the next, from
    /// [`HostMix::of`], so a guest listening along hears the same mix.
    pub mix: Option<HostMix>,
    /// Where that mix starts and ends in the playing song, in milliseconds,
    /// for a guest's seek bar. None without a mix.
    pub mix_span_ms: Option<(u64, u64)>,
    /// The host's line under the seek bar: "Quality: Normal AAC 128 kbps",
    /// "Mixing", "Buffering". Empty when it shows none.
    pub status: String,
    /// How many of `next` play ahead of the rest of the list, from
    /// [`Queue::ahead`].
    pub queued: usize,
}

/// The mix a host plays from its song into the next one: which song comes
/// in and the exact plan, to the frame, that the host's engine runs. A
/// guest listening along runs the same plan through its own engine; it
/// needs no analysis of its own (friends are other accounts, which shared
/// analyses don't reach).
#[derive(Clone, Debug, PartialEq)]
pub struct HostMix {
    pub video_id: String,
    /// Its `out_at` is always set: where in the playing song the mix starts.
    pub plan: crate::mix::Transition,
}

impl HostMix {
    /// From the host's own plan for the pair, as its player decides with
    /// it. None where no mix plays: gapless, or a cut, both of which start
    /// the next song at the end. A plan not on the beat starts as its
    /// length from the end, as `next_song::decide` starts it.
    pub fn of(video_id: &str, settings: &crate::transition::Settings, plan: &crate::mix::Transition, duration_s: f64) -> Option<HostMix> {
        let mut plan = plan.clone();
        if plan.out_at.is_none() {
            if settings.volume == crate::transition::Volume::Cut || duration_s <= 0.0 || plan.length <= 0.0 {
                return None;
            }
            plan.out_at = Some((duration_s - plan.length).max(0.0));
        }
        Some(HostMix { video_id: video_id.to_string(), plan })
    }

    pub fn to_json(&self) -> Value {
        json!({"video_id": self.video_id, "plan": self.plan.to_json()})
    }
}

/// The mix in a host's state, if the next song it names is the one after
/// the playing song there. None from a host on an older version, or with
/// a plan this version can't read: the guest then cuts as it always did.
pub fn host_mix(state: &Value) -> Option<HostMix> {
    let mix = &state["mix"];
    let video_id = mix["video_id"].as_str()?;
    if state["next"][0]["video_id"].as_str() != Some(video_id) {
        return None;
    }
    let plan = crate::mix::Transition::from_json(&mix["plan"]).filter(|p| p.out_at.is_some())?;
    Some(HostMix { video_id: video_id.to_string(), plan })
}

/// How long before a host's mix starts a guest opens the next song.
pub const MIX_OPEN_AHEAD_MS: u64 = 30_000;

/// How long before a host's mix starts a guest hands its plan to the
/// engine, which then starts it to the frame at `out_at`. Late enough that
/// the place it waits for is the place the guest is kept to.
pub const MIX_HAND_OVER_MS: u64 = 1_500;

/// Whether a guest's engine should still be left alone: it started the
/// host's mix itself, at its own `out_at`, and the host's state hasn't yet
/// said the host moved on too. Given up after a while, as when the host
/// skipped instead.
pub const MIX_WAIT_FOR_HOST: Duration = Duration::from_secs(8);

/// What a guest listening along does about the host's coming mix, each
/// beat of its timer, from where its own engine is in the playing song.
#[derive(Clone, Debug, PartialEq)]
pub enum MixStep {
    Nothing,
    /// Open the song coming in, ready for the engine to mix into.
    Open,
    /// Hand the engine this plan now; the mix starts this many ms from now,
    /// at the plan's `out_at`, to the frame.
    Start { plan: crate::mix::Transition, starts_in_ms: u64 },
}

/// The step for the host's `mix` with this guest's engine `ours_ms` into
/// the playing song. `opened` says the song coming in was asked to open,
/// `ready` that the engine has it. A guest a little late still mixes, from
/// part way through and on the beat, as the host's own player would; later
/// than that it cuts at the host's change, as before.
pub fn mix_step(mix: &HostMix, ours_ms: u64, opened: bool, ready: bool) -> MixStep {
    let Some(at) = mix.plan.out_at.map(|s| (s * 1000.0) as u64) else { return MixStep::Nothing };
    if !opened {
        return if ours_ms + MIX_OPEN_AHEAD_MS >= at && ours_ms < at { MixStep::Open } else { MixStep::Nothing };
    }
    if !ready || ours_ms + MIX_HAND_OVER_MS < at {
        return MixStep::Nothing;
    }
    if ours_ms <= at {
        return MixStep::Start { plan: mix.plan.clone(), starts_in_ms: at - ours_ms };
    }
    match crate::next_song::late_by(&mix.plan, ours_ms as f32 / 1000.0) {
        Some(by) => MixStep::Start { plan: crate::next_song::from_part_way(&mix.plan, by), starts_in_ms: 0 },
        None => MixStep::Nothing,
    }
}

/// The mix a host's song came in on, for a guest's mix animation: the one
/// the host's state before said was coming into it. Its length and where
/// in the new song it started, both in ms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameIn {
    pub length_ms: u64,
    pub in_from_ms: u64,
}

/// Whether the host's song in `new` came in on the mix `old` announced.
pub fn came_in(old: &Value, new: &Value) -> Option<CameIn> {
    let mix = host_mix(old)?;
    (new["song"]["video_id"].as_str() == Some(mix.video_id.as_str())).then(|| CameIn {
        length_ms: (mix.plan.length * 1000.0) as u64,
        in_from_ms: (mix.plan.in_from * 1000.0) as u64,
    })
}

impl CameIn {
    /// How far through the mix the host is with its place in the new song
    /// at `position_ms`: (length, elapsed), None once it is over. Short
    /// mixes aren't animated, as on the host.
    pub fn shown(&self, position_ms: u64) -> Option<(u64, u64)> {
        let elapsed = position_ms.saturating_sub(self.in_from_ms);
        (self.length_ms >= 2000 && elapsed < self.length_ms).then_some((self.length_ms, elapsed))
    }
}

/// Whether a guest's place in the song coming in may be off from the
/// host's for now: during the mix and a moment after, the speed lanes move
/// it, and the governor would fight them.
pub fn in_mix_window(plan: &crate::mix::Transition, since_start: Duration) -> bool {
    let lanes_end = plan.lanes.iter().filter_map(|l| l.keys.last()).map(|k| k.at).fold(plan.length, f64::max);
    since_start.as_secs_f64() < lanes_end + 2.0
}

/// The Party this device plays along with, by its code.
const LISTENS_HERE: &str = "party-listens-here";

/// Keeps whether a guest's own device plays the Party `code` too, for when
/// the app reopens during it.
pub fn set_listens_here(code: &str, on: bool) {
    if on {
        crate::store::save_soon(LISTENS_HERE, code);
    } else if crate::store::load(LISTENS_HERE).is_some() {
        crate::store::clear(LISTENS_HERE);
    }
}

pub fn listens_here(code: &str) -> bool {
    crate::store::load(LISTENS_HERE).as_deref() == Some(code)
}

/// What a guest adding songs is told while [`host_away`]: the room keeps none
/// for later, so they aren't sent.
pub const HOST_AWAY: &str = "The host is away right now, so nothing was added";

/// Whether nobody is there to take a guest's songs.
pub fn host_away(members: &[Member]) -> bool {
    members.iter().any(|m| m.host && !m.online)
}

/// The host, whom their own songs go under.
pub fn host_adder(members: &[Member]) -> Option<Adder> {
    members.iter().find(|m| m.host).map(Member::adder)
}

/// Whether `adder` is the member `id`, who is still here.
pub fn is_by(members: &[Member], id: &str, adder: Option<&Adder>) -> bool {
    members.iter().any(|m| m.id == id) && adder.and_then(|a| a.member(members)) == Some(id)
}

/// How many of the songs next in a host's state somebody queued: all of them
/// from an older host, which doesn't say.
pub fn queued(state: &Value) -> usize {
    let next = state["next"].as_array().map_or(0, Vec::len);
    state["queued"].as_u64().map_or(next, |n| (n as usize).min(next))
}

/// How many of the songs queued in a host's state `who` added.
pub fn queued_by(state: &Value, who: &Adder) -> usize {
    let songs = state["next"].as_array().into_iter().flatten().take(queued(state));
    songs.filter(|song| Adder::of(song).is_some_and(|by| by.same(who))).count()
}

/// Who the song at `at` in the host's queue shows as added by: whoever
/// `added` it, or else the host, `host`, when they chose it.
pub fn shown_adder<T>(queue: &Queue<T>, at: usize, added: Option<Adder>, host: Option<&Adder>) -> Option<Adder> {
    added.or_else(|| host.filter(|_| queue.chosen(at)).cloned())
}

/// Once the host puts a list in the queue: only the song playing and the
/// queued ones keep who added them. The list's are nobody's, whoever added
/// one of them before.
pub fn keep_adders<T, A>(adders: &mut HashMap<String, A>, queue: &Queue<T>, id: impl Fn(&T) -> Option<&str>) {
    let kept: HashSet<&str> = queue.current().into_iter().chain(queue.queued_items()).filter_map(id).collect();
    adders.retain(|song, _| kept.contains(song.as_str()));
}

/// The host's "Play, pause and skip songs" switch, for the room. Off in
/// every new Party.
pub fn others_control(on: bool) -> Value {
    json!({ "type": "settings", "others_control": on })
}

/// The player buttons that do something for a guest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// Skipping and seeking.
    pub moves: bool,
    /// Playing and pausing.
    pub pauses: bool,
}

impl Reach {
    pub const ALL: Reach = Reach { moves: true, pauses: true };

    /// A guest's, by the host's `others_control`. Without it, one who listens
    /// on their own device (`local`) can still silence that while the host
    /// plays.
    pub fn of_guest(others_control: bool, local: bool, host_playing: bool) -> Self {
        Reach { moves: others_control, pauses: others_control || (local && host_playing) }
    }
}

/// The host's name, for a line about them.
pub fn host_name(members: &[Member]) -> &str {
    members.iter().find(|m| m.host).map_or("the host", |m| &m.name)
}

/// To a guest whose button is the host's alone.
pub fn out_of_reach(members: &[Member]) -> String {
    format!("Only {} can change what's playing", host_name(members))
}

/// Tells the room that `count` songs of a guest's are in the queue. A server
/// too old for the count takes it as one.
pub fn added(member: &str, count: usize) -> Value {
    json!({ "type": "added", "member": member, "count": count })
}

/// What a host's app takes up again when it reopens during the Party, from
/// the last state it sent.
pub struct Kept {
    pub shared_pause: bool,
    pub mode: Mode,
    pub turns: Turns,
    /// Who added each song, the one playing too, by video id.
    pub adders: HashMap<String, Adder>,
}

impl Kept {
    /// None for a Party just started.
    pub fn of(state: &Value) -> Option<Kept> {
        state.is_object().then(|| Kept {
            shared_pause: shared_pause(state),
            mode: Mode::of_state(state),
            turns: Turns::said_in(state).unwrap_or_default(),
            adders: state_songs(state).into_iter().filter_map(|(item, by)| Some((item.video_id?, by?))).collect(),
        })
    }
}

/// Whether a host's state says a guest's pause pauses everyone. On unless
/// the host turned it off, so a host on an older version keeps it on.
pub fn shared_pause(state: &Value) -> bool {
    state["shared_pause"].as_bool().unwrap_or(true)
}

impl HostState {
    pub fn to_json(self) -> Value {
        json!({
            "song": self.song,
            "shared_pause": self.shared_pause,
            "mode": self.mode.id(),
            "playing": self.playing,
            "position_ms": self.position_ms,
            "duration_ms": self.duration_ms,
            "at": now_ms(),
            "out_ms": self.out_ms,
            "next": self.next,
            "mix": self.mix.map(|m| m.to_json()),
            // As a Tonearm Connect device sends them: where the mix into the
            // next song starts and ends, for the seek bar's shine, and the
            // line under it (its quality, Mixing, Buffering).
            "mix_ms": self.mix_span_ms.map(|(from, _)| from),
            "mix_end_ms": self.mix_span_ms.map(|(_, to)| to),
            "status": self.status,
            "queued": self.queued,
        })
    }
}

/// Where a host's state says its mix into the next song starts and ends,
/// as shares of the song: (1, 1) when it says none.
pub fn mix_shares(state: &Value) -> (f32, f32) {
    let duration = state["duration_ms"].as_u64().filter(|d| *d > 0).unwrap_or(0) as f32;
    match state["mix_ms"].as_u64() {
        Some(from) if duration > 0.0 => {
            let to = state["mix_end_ms"].as_u64().unwrap_or(from);
            ((from as f32 / duration).clamp(0.0, 1.0), (to as f32 / duration).clamp(0.0, 1.0))
        }
        _ => (1.0, 1.0),
    }
}

/// A guest's drag in the host's queue (`move`: `from`, `to`, `video_id`).
/// `from` and `to` count places among the next songs, so 0 is the song
/// after the playing one. Gives the two places in the whole queue, or None
/// when they no longer fit: `to` past the end, or the song at `from` no
/// longer the one the guest saw there. `is_at(place, video_id)` says
/// whether that song is at that place in the host's queue.
pub fn move_places(args: &Value, index: usize, len: usize, is_at: impl Fn(usize, &str) -> bool) -> Option<(usize, usize)> {
    let (from, to) = (args["from"].as_u64()? as usize, args["to"].as_u64()? as usize);
    let id = args["video_id"].as_str().unwrap_or_default();
    let (from, to) = (index + 1 + from, index + 1 + to);
    (to < len && from < len && is_at(from, id)).then_some((from, to))
}

/// A guest's `command` for the room. Next and a seek name the song they were
/// pressed on, the one playing in the host's `state`.
pub fn guest_command(command: &str, args: Value, state: &Value) -> Value {
    let mut message = args;
    message["type"] = json!(command);
    let song = &state["song"]["video_id"];
    if matches!(command, "next" | "seek") && song.is_string() {
        message["video_id"] = song.clone();
    }
    message
}

/// How long the host's state has to show a guest's Next before another names
/// the song showing again: the host may have turned the first away.
const SKIP_SHOWS_IN: Duration = Duration::from_secs(3);

/// The song a guest's last Next skipped. Pressed again before the host's state
/// has moved on, Next skips the one after it.
#[derive(Default)]
pub struct Skips(Option<(String, Instant)>);

impl Skips {
    /// `guest_command`, with quick presses of Next each naming their own song.
    pub fn command(&mut self, command: &str, args: Value, state: &Value) -> Value {
        let mut message = guest_command(command, args, state);
        if command == "next" {
            if let Some(id) = self.skipping(state, Instant::now()) {
                message["video_id"] = json!(id);
            }
        }
        message
    }

    fn skipping(&mut self, state: &Value, now: Instant) -> Option<String> {
        let next = state["next"].as_array().into_iter().flatten();
        let ids: Vec<&str> = std::iter::once(&state["song"]).chain(next).filter_map(|s| s["video_id"].as_str()).collect();
        let last = self.0.take().filter(|(_, at)| now.duration_since(*at) < SKIP_SHOWS_IN).map(|(id, _)| id);
        let at = last.as_deref().and_then(|last| ids.iter().position(|id| *id == last)).map_or(0, |i| i + 1);
        // Past the songs the state lists there is nothing more to skip.
        let id = ids.get(at).map(|id| id.to_string()).or(last)?;
        self.0 = Some((id.clone(), now));
        Some(id)
    }
}

/// How long after sending a guest's songs they are sent again, each time the
/// host's queue still doesn't show them. The room takes up to 90 seconds to
/// notice that a host's connection has died, and what it passes on until then
/// is lost.
const ASK_AGAIN: [Duration; 4] = [Duration::from_secs(8), Duration::from_secs(20), Duration::from_secs(40), Duration::from_secs(60)];
/// How long a host who is back has to take up their queue first.
const HOST_SETTLES: Duration = Duration::from_secs(3);

/// A guest's songs the host's queue hasn't shown yet. Sending them again is
/// safe: the host leaves a song that is waiting already where it is. Two that
/// trade places would trade back, so they are asked for once.
#[derive(Default)]
struct Unheard {
    adds: Vec<Add>,
    /// The songs the host's queue shows.
    waiting: HashSet<String>,
    host_away: bool,
}

struct Add {
    message: Value,
    due: Instant,
    tries: usize,
}

impl Unheard {
    fn sent(&mut self, message: &Value, now: Instant) {
        if message["type"] == "add" {
            let id = |song: &Value| song["video_id"].as_str().map(str::to_string);
            if let Some(old) = crate::party_swap::instead(message) {
                // Undone, or swapped once more.
                self.adds.retain(|add| id(&add.message["item"]).as_deref() != Some(old));
                if id(&message["item"]).is_some_and(|new| self.waiting.contains(&new)) {
                    return;
                }
            }
            self.adds.push(Add { message: message.clone(), due: now + ASK_AGAIN[0], tries: 0 });
        }
    }

    fn seen(&mut self, event: &Event, now: Instant) {
        match event {
            Event::Welcome { members, state, .. } => {
                self.host(host_away(members), now);
                self.shown(state);
            }
            Event::Members(members) => self.host(host_away(members), now),
            Event::State(state) => self.shown(state),
            _ => {}
        }
    }

    fn host(&mut self, away: bool, now: Instant) {
        if self.host_away && !away {
            for add in &mut self.adds {
                (add.due, add.tries) = (now + HOST_SETTLES, 0);
            }
        }
        self.host_away = away;
    }

    /// Lets go of the songs the host's state has playing or queued: one further
    /// down is the list's own, not the guest's.
    fn shown(&mut self, state: &Value) {
        let next = state["next"].as_array().into_iter().flatten().take(queued(state));
        self.waiting = std::iter::once(&state["song"]).chain(next).filter_map(|s| Some(s["video_id"].as_str()?.to_string())).collect();
        self.adds.retain(|add| add.message["item"]["video_id"].as_str().is_some_and(|id| !self.waiting.contains(id)));
    }

    /// The messages to send again now. Kept as they are while the host is away.
    fn due(&mut self, now: Instant) -> Vec<Value> {
        if self.host_away {
            return Vec::new();
        }
        let mut again = Vec::new();
        self.adds.retain_mut(|add| {
            if add.due > now {
                return true;
            }
            again.push(add.message.clone());
            add.tries += 1;
            let wait = ASK_AGAIN.get(add.tries);
            add.due = now + wait.copied().unwrap_or_default();
            wait.is_some()
        });
        again
    }
}

/// Whether the song a guest's Next or seek was for is still `playing`, so that
/// two pressing Next together skip one song. Older guests don't name theirs.
pub fn still_on(args: &Value, playing: Option<&str>) -> bool {
    args["video_id"].as_str().is_none_or(|id| playing == Some(id))
}

/// How often a host sends its state while nothing changes, so a guest who
/// missed a message catches up.
pub const STATE_EVERY: Duration = Duration::from_secs(15);

/// The least time between two states: a state changing every moment goes
/// at most four times a second, under the server's 50 messages in 10 s.
const STATE_GAP: Duration = Duration::from_millis(250);

/// How far, in milliseconds, the place may be from where the other devices
/// run it on to before they are told: a song slow to start or held up would
/// leave their lyrics and video ahead.
const PLACE_OFF: u64 = 100;

/// How far the measured delay of a device's sound (`heard_ms`, `out_ms`) may
/// move, in ms, before it is news. It is measured again and again, and never
/// comes out quite the same.
const DELAY_OFF: u64 = 40;

/// More states than this in 10 s is more than playing ever makes: the log
/// then says what keeps changing.
const BUSY: usize = 20;

/// Decides when a host sends its state: when anything other than the place
/// in the song changed, when the place jumped (a seek, a hold-up), and every
/// [`STATE_EVERY`] anyway, never sooner than [`STATE_GAP`] after the last.
/// The place moving on as the song plays is no change: guests run their
/// own clock between states.
#[derive(Default)]
pub struct Pacer {
    key: String,
    position: u64,
    delay: u64,
    playing: bool,
    sent_at: Option<Instant>,
    last: Value,
    recent: std::collections::VecDeque<Instant>,
}

impl Pacer {
    /// Whether `state` should go now. When it says so, it counts as sent.
    pub fn due(&mut self, state: &Value) -> bool {
        let mut rest = state.clone();
        // What runs on with the clock: the place, and how far into a mix.
        if let Some(map) = rest.as_object_mut() {
            map.remove("position_ms");
            map.remove("at");
            map.remove("mix_in_elapsed_ms");
            map.remove("heard_ms");
            map.remove("out_ms");
        }
        let delay = ["heard_ms", "out_ms"].iter().find_map(|key| state[*key].as_u64()).unwrap_or(0);
        let key = rest.to_string();
        let position = state["position_ms"].as_u64().unwrap_or(0);
        let due = match self.sent_at {
            None => true,
            Some(at) if at.elapsed() < STATE_GAP => false,
            Some(at) => {
                let expected = if self.playing { self.position + at.elapsed().as_millis() as u64 } else { self.position };
                key != self.key || at.elapsed() >= STATE_EVERY || position.abs_diff(expected) > PLACE_OFF || delay.abs_diff(self.delay) > DELAY_OFF
            }
        };
        if due {
            self.note_busy(state);
            self.key = key;
            self.position = position;
            self.delay = delay;
            self.playing = state["playing"].as_bool().unwrap_or(false);
            self.sent_at = Some(Instant::now());
        }
        due
    }

    /// Sends the next state whatever it is, as after reconnecting.
    pub fn reset(&mut self) {
        self.sent_at = None;
    }

    /// Counts the states sent, and past [`BUSY`] in 10 s logs which of
    /// their fields changed since the last.
    fn note_busy(&mut self, state: &Value) {
        let now = Instant::now();
        self.recent.retain(|at| now.duration_since(*at) < Duration::from_secs(10));
        self.recent.push_back(now);
        if self.recent.len() > BUSY {
            let changed: Vec<&str> = match (state.as_object(), self.last.as_object()) {
                (Some(new), Some(old)) => new.keys().filter(|k| new.get(*k) != old.get(*k)).map(String::as_str).collect(),
                _ => vec!["all"],
            };
            crate::audio::note(&format!("state sent {} times in 10 s, changed: {}", self.recent.len(), changed.join(", ")));
        }
        self.last = state.clone();
    }
}

/// The host's song as a guest's clock runs it between states.
#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    position_ms: u64,
    duration_ms: u64,
    pub playing: bool,
    /// When that was, by [`mono_ms`].
    at: u64,
    out_ms: u64,
    /// When the host measured the place (`at_srv`), while how long ago that
    /// was isn't known: see [`Clock::catch_up`].
    unaged: Option<u64>,
}

/// The most of a host's `out_ms` that is believed.
const MAX_OUT_MS: u64 = 600;

/// Where a guest's engine should be for its sound to be heard with the
/// host's: the host's place, less how late the host's own output is, plus
/// how late this device's is (both past a built-in speaker).
pub fn listen_aim(host_ms: u64, host_out_ms: u64, own_out_ms: u64) -> u64 {
    (host_ms + own_out_ms).saturating_sub(host_out_ms)
}

impl Clock {
    /// From a state just arrived. `stored` is for one the room kept (as a
    /// welcome carries it), measured a while ago: the time since the host
    /// stamped it is added on. A state passed on at once is taken as it is,
    /// so the two devices' clocks needn't agree.
    pub fn of(state: &Value, stored: bool) -> Clock {
        Clock::of_at(state, stored, None)
    }

    /// As [`Clock::of`], but where the host stamped its state with the room
    /// server's time (`at_srv`) and this device knows that clock too
    /// (`server_now`, from [`Live::server_now`]), the time since the host
    /// measured its place is known exactly, whether the state just came or
    /// the room kept it, and the network delay drops out. Without both, it
    /// is `of`.
    pub fn of_at(state: &Value, stored: bool, server_now: Option<u64>) -> Clock {
        let playing = state["playing"].as_bool().unwrap_or(false);
        let mut position_ms = state["position_ms"].as_u64().unwrap_or(0);
        let cap = STATE_EVERY.as_millis() as u64 * 2;
        let stamped = state["at"].as_u64().unwrap_or(0);
        match (state["at_srv"].as_u64(), server_now) {
            (Some(at), Some(now)) if playing => position_ms += now.saturating_sub(at).min(cap),
            (Some(_), Some(_)) => {}
            _ if stored && playing && stamped > 0 => position_ms += now_ms().saturating_sub(stamped).min(cap),
            _ => {}
        }
        Clock {
            position_ms,
            duration_ms: state["duration_ms"].as_u64().unwrap_or(0),
            playing,
            at: mono_ms(),
            unaged: state["at_srv"].as_u64().filter(|_| playing && !stored && server_now.is_none()),
            out_ms: state["out_ms"].as_u64().unwrap_or(0).min(MAX_OUT_MS),
        }
    }

    /// The server's clock, known only now: a state that came before it was
    /// (the first one on connecting, up to [`STATE_EVERY`] old) gets its age
    /// added. True when that moved the place.
    pub fn catch_up(&mut self, server_now: u64) -> bool {
        let Some(at) = self.unaged.take() else { return false };
        let came = server_now.saturating_sub(mono_ms().saturating_sub(self.at));
        let age = came.saturating_sub(at).min(STATE_EVERY.as_millis() as u64 * 2);
        self.position_ms += age;
        age > 0
    }

    /// How much later the host's own sound is heard than its engine's place
    /// says, past what its built-in speaker takes (`out_ms` in its state):
    /// Bluetooth headphones on the host. A guest listening along aims this
    /// much behind the host's place.
    pub fn out_ms(&self) -> u64 {
        self.out_ms
    }

    /// Where the song is now, in milliseconds.
    pub fn position_ms(&self) -> u64 {
        let ran = if self.playing { mono_ms().saturating_sub(self.at) } else { 0 };
        let position = self.position_ms + ran;
        if self.duration_ms > 0 { position.min(self.duration_ms) } else { position }
    }

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// What a guest just asked the host for, shown at once until the host's
    /// next state says how it went: a new place, playing or paused.
    pub fn expect(&mut self, position_ms: Option<u64>, playing: Option<bool>) {
        self.position_ms = position_ms.unwrap_or_else(|| self.position_ms());
        self.at = mono_ms();
        self.unaged = None;
        if let Some(playing) = playing {
            self.playing = playing;
        }
    }
}

/// The songs in a host's state, the one playing first, each with who in
/// the Party added it (None for the host's own, the radio's and autoplay's).
/// Empty when nothing plays.
pub fn state_songs(state: &Value) -> Vec<(crate::innertube::model::Item, Option<Adder>)> {
    let Some(first) = song_from(&state["song"]) else { return Vec::new() };
    let mut songs = vec![(first, Adder::of(&state["song"]))];
    if let Some(next) = state["next"].as_array() {
        songs.extend(next.iter().filter_map(|v| Some((song_from(v)?, Adder::of(v)))));
    }
    songs
}

/// Who added each song in a host's state, where somebody did.
pub fn state_adders(state: &Value) -> impl Iterator<Item = Adder> + '_ {
    std::iter::once(&state["song"]).chain(state["next"].as_array().into_iter().flatten()).filter_map(Adder::of)
}

/// A request to the server with no account sign-in: a Party's own token, or none.
fn call(method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, String> {
    let url = format!("{}{path}", account::server());
    let mut request = agent(Duration::from_secs(20)).request(method, &url);
    if let Some(token) = token {
        request = request.set("authorization", &format!("Bearer {token}"));
    }
    let result = match body {
        Some(body) => request.send_json(body),
        None => request.call(),
    };
    match result {
        Ok(response) => response.into_json::<Value>().map_err(|e| e.to_string()),
        Err(ureq::Error::Status(code, response)) => {
            let message = response.into_json::<Value>().ok().and_then(|v| v["error"].as_str().map(str::to_string));
            Err(account::sentence(&message.unwrap_or_else(|| format!("The server answered {code}"))))
        }
        Err(e) => Err(format!("{UNREACHED}: {e}")),
    }
}

const UNREACHED: &str = "Couldn't reach the Tonearm server";

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn ticket(v: &Value, host: bool) -> Result<Ticket, String> {
    let ticket = Ticket {
        code: text(v, "code"),
        name: text(v, "name"),
        member_id: text(v, "member_id"),
        token: text(v, "token"),
        host,
    };
    if ticket.code.is_empty() || ticket.token.is_empty() {
        return Err("The server's answer had no Party in it".into());
    }
    Ok(ticket)
}

/// Starts a Party with this device as its host. `host_name` is how the host
/// shows to guests; the Party is named after it ("Eli's Party").
pub fn start(host_name: &str) -> Result<Ticket, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account to start a Party")?;
    let answer = account::call("POST", "/v1/party", Some(&token), Some(json!({ "host_name": host_name })))?;
    let ticket = ticket(&answer, true)?;
    *HOSTING.lock().unwrap_or_else(|e| e.into_inner()) = Some(link(&ticket.code));
    Ok(ticket)
}

/// The most songs a guest's search sends back.
const SEARCH_RESULTS: usize = 20;
/// The longest search a guest may send, in characters.
const SEARCH_QUERY_MAX: usize = 100;

/// The link of the Party this device hosts, while it does.
static HOSTING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The join link of the Party this device hosts, or None. Discord's status
/// can carry it as a Listen along button.
pub fn hosting_link() -> Option<String> {
    HOSTING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The Party last looked up and the mode it was in.
static LOOKED: std::sync::Mutex<Option<(String, Mode)>> = std::sync::Mutex::new(None);

fn looked_at(code: &str, state: &Value) {
    *LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((code.to_string(), Mode::of_state(state)));
}

/// The mode to show on entering a Party until its first state comes: the one
/// it was in when looked up before joining. Normal for one not looked up.
pub fn first_mode(code: &str) -> Mode {
    let looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    looked.as_ref().filter(|(at, _)| at == code).map(|(_, mode)| *mode).unwrap_or_default()
}

/// What a Party is, from its code, without joining.
pub fn summary(code: &str) -> Result<Summary, String> {
    let code = code_from(code).ok_or("That isn't a Party code")?;
    let v = call("GET", &format!("/v1/party/{code}"), None, None)?;
    looked_at(&code, &v["state"]);
    Ok(Summary {
        code: text(&v, "code"),
        name: text(&v, "name"),
        host: text(&v, "host"),
        members: v["members"].as_u64().unwrap_or(0) as u32,
        others_control: v["others_control"].as_bool().unwrap_or(false),
        state: v["state"].clone(),
    })
}

/// Joins a Party as a guest, shown to the others as `name`.
pub fn join(code: &str, name: &str) -> Result<Ticket, String> {
    let code = code_from(code).ok_or("That isn't a Party code")?;
    let answer = call("POST", &format!("/v1/party/{code}/join"), None, Some(json!({ "name": name })))?;
    ticket(&answer, false)
}

/// Ends a Party for everyone. Host only.
pub fn end(ticket: &Ticket) -> Result<(), String> {
    *HOSTING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    call("DELETE", &format!("/v1/party/{}", ticket.code), Some(&ticket.token), None).map(|_| ())
}

/// Ends a Party, trying again while the server can't be reached: for as
/// long as it would keep a Party without its host.
pub fn end_for_sure(ticket: Ticket) {
    std::thread::spawn(move || {
        for wait in [0, 3, 10, 20].into_iter().chain([30; 60]) {
            std::thread::sleep(Duration::from_secs(wait));
            match end(&ticket) {
                Err(message) if message.starts_with(UNREACHED) => {}
                _ => return,
            }
        }
    });
}

/// Something that happened in the Party, from the live connection.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Connected (again): everything as it stands now.
    Welcome { name: String, others_control: bool, members: Vec<Member>, state: Value },
    /// Someone joined, left, came online or went away, or added a song.
    Members(Vec<Member>),
    /// The host's new state. Guests only.
    State(Value),
    /// The host changed whether guests may control playback.
    Settings { others_control: bool },
    /// A guest's request, for the host to carry out: "add" (with `item` and
    /// `next` in `args`), "play", "pause", "next", "previous", "seek"
    /// (`ms`), "move" (`from`, `to`) or "play_item" (`item`). Host only.
    Command { from: String, from_name: String, command: String, args: Value },
    /// The server refused something this device sent.
    Refused(String),
    /// The connection dropped; it is being made again.
    Reconnecting,
    /// The host removed this device from the Party. The connection stops.
    Removed,
    /// The Party is over (`reason`), or no longer exists. The connection stops.
    Ended(String),
}

fn members(v: &Value) -> Vec<Member> {
    v.as_array()
        .map(|list| {
            list.iter()
                .map(|m| Member {
                    id: text(m, "id"),
                    name: text(m, "name"),
                    host: m["host"].as_bool().unwrap_or(false),
                    added: m["added"].as_u64().unwrap_or(0) as u32,
                    online: m["online"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Why the room refused something, for a toast. A server older than this app
/// only names the message it doesn't know.
fn refusal(error: String) -> String {
    if error.starts_with("unknown message") {
        return "the Tonearm server doesn't know how to do that yet".into();
    }
    error
}

/// A message from the room as an event. None for anything unknown.
fn event(v: &Value) -> Option<Event> {
    Some(match v["type"].as_str()? {
        "welcome" => Event::Welcome {
            name: text(v, "name"),
            others_control: v["others_control"].as_bool().unwrap_or(false),
            members: members(&v["members"]),
            state: v["state"].clone(),
        },
        "members" => Event::Members(members(&v["members"])),
        "state" => Event::State(v["state"].clone()),
        "settings" => Event::Settings { others_control: v["others_control"].as_bool().unwrap_or(false) },
        "command" => Event::Command {
            from: text(v, "from"),
            from_name: text(v, "from_name"),
            command: text(v, "command"),
            args: v["args"].clone(),
        },
        "error" => Event::Refused(refusal(text(v, "error"))),
        "removed" => Event::Removed,
        "ended" => Event::Ended(text(v, "reason")),
        _ => return None,
    })
}

/// The live connection to a Party's room (a [`live::Socket`]). It reconnects
/// by itself until the Party ends, this device is removed, or it is dropped.
/// Of the messages sent while it is reconnecting, those that still count go
/// once connected. After each Welcome, the device that plays the Party sends
/// a fresh state itself.
pub struct Live {
    socket: Socket,
    /// The Party's link, to stop offering it once the Party is over.
    link: String,
    unheard: std::sync::Mutex<Unheard>,
}

/// The Party is over (ended, or this device left it): its link no longer
/// counts as hosted here.
fn forget_hosting(party: &str) {
    let mut hosting = HOSTING.lock().unwrap_or_else(|e| e.into_inner());
    if hosting.as_deref() == Some(party) {
        *hosting = None;
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        forget_hosting(&self.link);
    }
}

impl Live {
    /// Notes an event that ends the Party, or shows a guest's songs arrived.
    fn seen(&self, event: Option<Event>) -> Option<Event> {
        if let Some(event) = &event {
            self.unheard.lock().unwrap_or_else(|e| e.into_inner()).seen(event, Instant::now());
        }
        if matches!(event, Some(Event::Ended(_)) | Some(Event::Removed)) {
            forget_hosting(&self.link);
        }
        event
    }

    pub fn connect(ticket: &Ticket) -> Live {
        let socket = Socket::open(Options {
            path: format!("/v1/party/{}/live", ticket.code),
            token: ticket.token.clone(),
            name: "party",
            hello: None,
            resend: &[],
            ends: &["removed", "ended"],
        });
        Live { socket, link: link(&ticket.code), unheard: Default::default() }
    }

    /// The room server's time now in milliseconds, as best this device
    /// knows it. None until the room has answered a time request (and for
    /// good with a server that doesn't know them).
    pub fn server_now(&self) -> Option<u64> {
        self.socket.server_now()
    }

    /// Answers a guest's search, as host, on a thread of its own: YouTube
    /// Music's songs for `args.query`, from the host's own sign-in, sent
    /// back to that guest alone with the search's `args.id`. A guest in a
    /// browser has no YouTube Music of its own to ask.
    pub fn answer_search(&self, client: &crate::innertube::Client, from: &str, args: &Value) {
        let query: String = text(args, "query").trim().chars().take(SEARCH_QUERY_MAX).collect();
        if query.is_empty() {
            return;
        }
        let (out, client, to, id) = (self.socket.sender(), client.clone(), from.to_string(), args["id"].clone());
        std::thread::spawn(move || {
            let answer = match client.search_in(&query, 1) {
                Ok(page) => {
                    let items: Vec<Value> = page
                        .shelves
                        .iter()
                        .flat_map(|shelf| shelf.items.iter())
                        .filter(|item| item.video_id.is_some())
                        .take(SEARCH_RESULTS)
                        .map(song_json)
                        .collect();
                    json!({ "type": "results", "to": to, "id": id, "items": items })
                }
                Err(_) => json!({ "type": "results", "to": to, "id": id, "items": [], "error": "The host couldn't search right now" }),
            };
            let _ = out.send(answer);
        });
    }

    /// Sends one message to the room: `{"type": "add", ...}` and so on.
    pub fn send(&self, message: Value) {
        self.unheard.lock().unwrap_or_else(|e| e.into_inner()).sent(&message, Instant::now());
        self.socket.send(message);
    }

    /// Sends a guest's songs again that never reached the host.
    fn send_again(&self) {
        for message in self.unheard.lock().unwrap_or_else(|e| e.into_inner()).due(Instant::now()) {
            self.socket.send(message);
        }
    }

    /// The host's state, for the guests. Stamped with the room server's time
    /// (`at_srv`) when known, so a guest can tell how old the place in it is.
    pub fn send_state(&self, mut state: Value) {
        if let (Some(now), Some(map)) = (self.server_now(), state.as_object_mut()) {
            map.insert("at_srv".into(), json!(now));
        }
        self.send(json!({ "type": "state", "state": state }));
    }

    /// Events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.send_again();
        self.socket.incoming().into_iter().filter_map(|i| self.seen(party_event(i))).collect()
    }

    /// Waits up to `wait` for the next event.
    pub fn next_event(&self, wait: Duration) -> Option<Event> {
        self.send_again();
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let incoming = self.socket.next(left)?;
            if let Some(event) = self.seen(party_event(incoming)) {
                return Some(event);
            }
            if left.is_zero() {
                return None;
            }
        }
    }
}

/// What came in on the room's connection, as a Party event.
fn party_event(incoming: Incoming) -> Option<Event> {
    match incoming {
        Incoming::Message(v) => event(&v),
        Incoming::Reconnecting => Some(Event::Reconnecting),
        // Gone or not ours any more.
        Incoming::Refused(_) => Some(Event::Ended(String::new())),
        Incoming::Removed => Some(Event::Removed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_opened_during_a_party_says_what_is_in_the_way() {
        let ticket = |host| Ticket { code: "K7Q-M4P".into(), name: "Eli's Party".into(), member_id: "m".into(), token: "t".into(), host };
        assert_eq!(ticket(true).already_in("K7Q-M4P"), "You're already in Eli's Party");
        assert_eq!(ticket(true).already_in("AAA-BBB"), "You're hosting Eli's Party. End it first to join another Party");
        assert_eq!(ticket(false).already_in("AAA-BBB"), "You're in Eli's Party. Leave it first to join another Party");
    }

    #[test]
    fn listening_here_is_kept_for_that_party_alone() {
        set_listens_here("K7Q-M4P", true);
        assert!(listens_here("K7Q-M4P") && !listens_here("AAA-BBB"));
        set_listens_here("K7Q-M4P", false);
        assert!(!listens_here("K7Q-M4P"));
    }

    #[test]
    fn a_cover_file_on_one_device_is_not_sent_as_a_cover() {
        let song = |thumb: &str| crate::innertube::model::Item {
            video_id: Some("v".into()),
            thumb: thumb.into(),
            ..Default::default()
        };
        assert_eq!(song_json(&song("https://lh3.googleusercontent.com/a"))["art"], "https://lh3.googleusercontent.com/a");
        assert_eq!(song_json(&song("file:C:\\Tonearm\\covers\\v.jpg"))["art"], "");
        assert_eq!(song_json(&song("/data/user/0/app.tonearm/files/v.jpg"))["art"], "");
        let path = json!({ "video_id": "v", "art": "file:C:\\Tonearm\\covers\\v.jpg" });
        assert_eq!(song_from(&path).unwrap().thumb, "");
    }

    #[test]
    fn a_song_keeps_its_artist_and_album_links_between_devices() {
        let item = crate::innertube::model::Item {
            video_id: Some("v".into()),
            title: "Bambi".into(),
            artists: vec![("Clairo".into(), Some("UCa".into())), ("Guest".into(), None)],
            album: Some(("Charm".into(), "MPREb".into())),
            ..Default::default()
        };
        let back = song_from(&song_json(&item)).unwrap();
        assert_eq!(back.artists, vec![("Clairo".to_string(), Some("UCa".to_string())), ("Guest".to_string(), None)]);
        assert_eq!(back.album, Some(("Charm".to_string(), "MPREb".to_string())));
        // From a device too old to send the links: names alone.
        let old = json!({ "video_id": "v", "title": "Bambi", "artists": ["Clairo"] });
        assert_eq!(song_from(&old).unwrap().artists, vec![("Clairo".to_string(), None)]);
    }

    #[test]
    fn a_line_names_the_song_and_its_artists_alone() {
        let subtitle = "Calvin Harris & Ellie Goulding • 1.3B plays • Motion";
        let mut state = json!({ "song": { "video_id": "v", "title": "Outside", "subtitle": subtitle } });
        let line = Some("Outside • Calvin Harris & Ellie Goulding");
        assert_eq!(playing_song(&state).as_deref(), line);
        state["song"]["artists"] = json!(["Calvin Harris", "Ellie Goulding"]);
        assert_eq!(playing_song(&state).as_deref(), line);
        assert_eq!(playing_song(&json!({})), None);
    }

    #[test]
    fn a_guest_drag_lands_only_where_it_still_fits() {
        let queue = ["a", "b", "c", "d", "e"];
        let is_at = |place: usize, id: &str| queue.get(place) == Some(&id);
        let drag = |from: u64, to: u64, id: &str| json!({ "from": from, "to": to, "video_id": id });
        // Playing "b" (1): the next songs start at "c" (2).
        assert_eq!(move_places(&drag(0, 2, "c"), 1, queue.len(), is_at), Some((2, 4)));
        // The guest saw another song there.
        assert_eq!(move_places(&drag(0, 2, "d"), 1, queue.len(), is_at), None);
        // Past the end.
        assert_eq!(move_places(&drag(0, 3, "c"), 1, queue.len(), is_at), None);
        // Missing numbers.
        assert_eq!(move_places(&json!({ "video_id": "c" }), 1, queue.len(), is_at), None);
    }

    #[test]
    fn two_guests_pressing_next_together_skip_one_song() {
        let state = json!({ "song": { "video_id": "a" } });
        let next = guest_command("next", json!({}), &state);
        assert_eq!(next, json!({ "type": "next", "video_id": "a" }));
        assert!(still_on(&next, Some("a")));
        assert!(!still_on(&next, Some("b")));
        assert!(!still_on(&next, None));
        let seek = guest_command("seek", json!({ "ms": 5 }), &state);
        assert_eq!(seek, json!({ "type": "seek", "ms": 5, "video_id": "a" }));
        // Others keep their own `video_id`, and an older guest's Next counts.
        assert_eq!(guest_command("move", json!({ "video_id": "c" }), &state)["video_id"], "c");
        assert_eq!(guest_command("next", json!({}), &Value::Null), json!({ "type": "next" }));
        assert!(still_on(&json!({}), Some("b")));
    }

    #[test]
    fn a_guest_pressing_next_quickly_skips_a_song_each_time() {
        let state = |ids: &[&str]| {
            let songs: Vec<Value> = ids.iter().map(|id| json!({ "video_id": id })).collect();
            json!({ "song": songs[0], "next": songs[1..] })
        };
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut skips = Skips::default();
        let abc = state(&["a", "b", "c"]);
        assert_eq!(skips.skipping(&abc, at(0)).as_deref(), Some("a"));
        assert_eq!(skips.skipping(&abc, at(200)).as_deref(), Some("b"));
        // The host has only shown the first skip so far.
        assert_eq!(skips.skipping(&state(&["b", "c", "d"]), at(400)).as_deref(), Some("c"));
        // Both are done.
        assert_eq!(skips.skipping(&state(&["d", "e"]), at(900)).as_deref(), Some("d"));
        assert_eq!(skips.skipping(&state(&["d"]), at(1000)).as_deref(), Some("d"));
        // Turned away by the host: later, the song showing is meant again.
        assert_eq!(skips.skipping(&state(&["d", "e"]), at(5000)).as_deref(), Some("d"));
        assert_eq!(Skips::default().skipping(&Value::Null, start), None);
        assert_eq!(Skips::default().command("next", json!({}), &abc), json!({ "type": "next", "video_id": "a" }));
    }

    #[test]
    fn a_guests_song_is_sent_again_until_the_hosts_queue_shows_it() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let add = |id: &str| json!({ "type": "add", "item": { "video_id": id }, "next": false });
        let host = |online| Event::Members(vec![Member { id: "h".into(), name: "Eli".into(), host: true, added: 0, online }]);
        let state = |ids: &[&str]| {
            let next: Vec<Value> = ids.iter().map(|id| json!({ "video_id": id })).collect();
            Event::State(json!({ "song": { "video_id": "on" }, "next": next }))
        };
        let mut unheard = Unheard::default();
        unheard.seen(&host(true), at(0));
        unheard.sent(&add("a"), at(0));
        unheard.sent(&add("b"), at(0));
        unheard.sent(&json!({ "type": "next" }), at(0));
        assert!(unheard.due(at(5)).is_empty());
        // One arrived, the other is sent again, with longer waits. The host's
        // own list having it too isn't their asking for it.
        let queued_a = json!({ "song": { "video_id": "on" }, "next": [{ "video_id": "a" }, { "video_id": "b" }], "queued": 1 });
        unheard.seen(&Event::State(queued_a), at(6));
        assert_eq!(unheard.due(at(8)), [add("b")]);
        assert!(unheard.due(at(9)).is_empty());
        // The host was gone after all: sent once they are back.
        unheard.seen(&host(false), at(20));
        assert!(unheard.due(at(600)).is_empty());
        unheard.seen(&host(true), at(601));
        assert!(unheard.due(at(601)).is_empty());
        assert_eq!(unheard.due(at(604)), [add("b")]);
        unheard.seen(&state(&["b"]), at(605));
        assert!(unheard.due(at(700)).is_empty());
        // Far down a long queue the state never shows it: not sent for ever.
        // Two that trade places would trade back, and a swap undone stays so.
        let swap = |new: &str, old: &str| json!({ "type": "add", "item": { "video_id": new }, "instead": { "video_id": old } });
        unheard.seen(&state(&["b", "d"]), at(700));
        unheard.sent(&swap("d", "b"), at(700));
        unheard.sent(&swap("x", "b"), at(700));
        unheard.sent(&swap("b", "x"), at(701));
        assert!(unheard.due(at(700 + 60)).is_empty());

        unheard.sent(&add("c"), at(700));
        let times = (700..1000).filter(|s| !unheard.due(at(*s)).is_empty()).count();
        assert_eq!(times, ASK_AGAIN.len());
    }

    #[test]
    fn a_song_names_its_adder_only_when_a_guest_added_it() {
        let song = json!({ "video_id": "a" });
        let sam = with_adder(song.clone(), Some(&by("s", "Sam")));
        assert_eq!((&sam["added_by"], &sam["added_by_id"]), (&json!("Sam"), &json!("s")));
        assert_eq!(Adder::of(&sam), Some(by("s", "Sam")));
        assert!(with_adder(song.clone(), None).get("added_by").is_none());
        assert!(with_adder(song, Some(&by("", "Sam"))).get("added_by_id").is_none());
    }

    fn by(id: &str, name: &str) -> Adder {
        Adder { id: id.into(), name: name.into() }
    }

    #[test]
    fn a_guest_without_control_can_only_silence_their_own_device() {
        assert_eq!(Reach::of_guest(true, false, false), Reach::ALL);
        assert_eq!(Reach::of_guest(false, true, true), Reach { moves: false, pauses: true });
        assert_eq!(Reach::of_guest(false, true, false), Reach { moves: false, pauses: false });
        assert_eq!(Reach::of_guest(false, false, true), Reach { moves: false, pauses: false });
    }

    #[test]
    fn a_name_alone_still_finds_its_member() {
        let member = |id: &str, name: &str, host| Member { id: id.into(), name: name.into(), host, added: 0, online: true };
        let members = [member("h", "Eli", true), member("1", "Sam", false), member("2", "Sam", false)];
        assert!(is_by(&members, "2", Some(&by("", "Sam 2"))) && !is_by(&members, "1", Some(&by("", "Sam 2"))));
        assert_eq!(owner(&members, Some(&by("", "Sam 2"))).as_deref(), Some("2"));
        assert_eq!(owner(&members, Some(&by("", "Eli"))), None);
        assert_eq!(owner(&members, Some(&by("", "Gone"))).as_deref(), Some("Gone"));
        assert!(by("", "Sam").same(&by("1", "Sam")));
    }

    #[test]
    fn the_hosts_songs_show_the_host() {
        let member = |name: &str, host: bool| Member { id: name.into(), name: name.into(), host, added: 0, online: true };
        let host = host_adder(&[member("Sam", false), member("Eli", true)]);
        assert_eq!(host, Some(by("Eli", "Eli")));
        let mut queue: Queue<i32> = Queue::default();
        queue.set(vec![1, 2], 0);
        queue.extend_autoplay([3]);
        let shown = |at, added: Option<Adder>| shown_adder(&queue, at, added, host.as_ref());
        assert_eq!(shown(0, None), host);
        assert_eq!(shown(1, Some(by("s", "Sam"))), Some(by("s", "Sam")));
        assert_eq!(shown(2, None), None);
        assert_eq!(shown_adder(&queue, 0, None, None), None);
    }

    #[test]
    fn a_guest_starts_in_the_mode_the_party_was_looked_up_in() {
        looked_at("K7Q-M4P", &json!({ "mode": "voting" }));
        assert_eq!(first_mode("K7Q-M4P"), Mode::Voting);
        assert_eq!(first_mode("ABC-DEF"), Mode::Normal);
        looked_at("K7Q-M4P", &Value::Null);
        assert_eq!(first_mode("K7Q-M4P"), Mode::Normal);
    }

    #[test]
    fn only_the_host_being_away_stops_a_guests_songs() {
        let member = |host, online| Member { id: "1".into(), name: "Sam".into(), host, added: 0, online };
        assert!(host_away(&[member(true, false), member(false, true)]));
        assert!(!host_away(&[member(true, true), member(false, false)]));
        // Not welcomed yet: nobody known to be away.
        assert!(!host_away(&[]));
    }

    #[test]
    fn a_members_queued_songs_are_counted_from_the_state() {
        let by = |name: &str| json!({ "video_id": "v", "added_by": name });
        let who = |name: &str| Adder { id: String::new(), name: name.into() };
        let mut state = json!({ "song": by("Sam"), "next": [by("Sam"), by("Ana"), by("Sam")], "queued": 2 });
        assert_eq!((queued_by(&state, &who("Sam")), queued_by(&state, &who("Eli"))), (1, 0));
        // An older host doesn't say how many are queued.
        state["queued"] = Value::Null;
        assert_eq!(queued_by(&state, &who("Sam")), 2);
        assert_eq!(queued_by(&Value::Null, &who("Sam")), 0);
    }

    #[test]
    fn a_new_lists_songs_are_nobodys() {
        let mut queue: Queue<&str> = Queue::default();
        queue.set(vec!["heard", "playing", "old"], 1);
        queue.add("queued", |s| *s == "queued");
        queue.fill_behind(vec!["first", "heard", "new"], 0, |a, b| a == b);
        let mut adders: HashMap<String, String> = ["heard", "playing", "queued"].map(|s| (s.to_string(), "Sam".to_string())).into();
        keep_adders(&mut adders, &queue, |s: &&'static str| Some(*s));
        let mut left: Vec<_> = adders.into_keys().collect();
        left.sort();
        assert_eq!(left, ["playing", "queued"]);
    }

    #[test]
    fn a_whole_list_added_is_one_message() {
        assert_eq!(added("m1", 40), json!({ "type": "added", "member": "m1", "count": 40 }));
    }

    #[test]
    fn a_members_line_says_who_is_away() {
        let line = |host, online, added| Member { id: "1".into(), name: "Sam".into(), host, added, online }.line();
        assert_eq!(line(true, true, 0), "Host");
        assert_eq!(line(true, false, 0), "Host, away");
        assert_eq!(line(false, false, 2), "Away");
        assert_eq!(line(false, true, 0), "Joined");
        assert_eq!(line(false, true, 1), "Added 1 song");
        assert_eq!(line(false, true, 3), "Added 3 songs");
    }

    #[test]
    fn two_guests_with_one_name_are_told_apart() {
        let member = |id: &str, name: &str| Member { id: id.into(), name: name.into(), host: false, added: 0, online: true };
        let members = [member("1", "Sam"), member("2", "Alex"), member("3", "Sam")];
        assert_eq!(adder_name(&members, "1", "Sam"), "Sam");
        assert_eq!(adder_name(&members, "2", "Alex"), "Alex");
        assert_eq!(adder_name(&members, "3", "Sam"), "Sam 2");
        // Gone from the list already.
        assert_eq!(adder_name(&members, "9", "Sam"), "Sam");
    }

    #[test]
    fn a_link_and_its_code_go_both_ways() {
        assert_eq!(link("K7Q-M4P"), "https://tonearm.eli-zac.dev/party/K7Q-M4P");
        assert_eq!(code_from(&link("K7Q-M4P")).as_deref(), Some("K7Q-M4P"));
        assert_eq!(code_from("tonearm://party/k7qm4p").as_deref(), Some("K7Q-M4P"));
        assert_eq!(code_from(" k7q m4p ").as_deref(), Some("K7Q-M4P"));
    }

    #[test]
    fn other_links_and_short_codes_are_not_parties() {
        assert_eq!(code_from("https://example.com/party/K7Q-M4P"), None);
        assert_eq!(code_from("tonearm://pair?code=TG2G-P6SE"), None);
        assert_eq!(code_from("K7Q"), None);
    }

    #[test]
    fn a_party_qr_is_square() {
        let qr = qr("K7Q-M4P").unwrap();
        assert_eq!(qr.dark.len(), qr.size * qr.size);
    }

    #[test]
    fn a_guest_reads_the_hosts_stamp_against_the_shared_server_clock() {
        // A host on Bluetooth is heard 250 ms after its place: a guest on
        // speakers aims that much behind, a guest on the same buds level.
        let on_buds = json!({"playing": true, "position_ms": 10_000, "out_ms": 250});
        let clock = Clock::of(&on_buds, false);
        assert_eq!(clock.out_ms(), 250);
        assert_eq!(listen_aim(10_000, clock.out_ms(), 0), 9_750);
        assert_eq!(listen_aim(10_000, clock.out_ms(), 250), 10_000);
        assert_eq!(listen_aim(100, 250, 0), 0);
        assert_eq!(Clock::of(&json!({"out_ms": 5000}), false).out_ms(), MAX_OUT_MS);

        let state = json!({"playing": true, "position_ms": 1000, "duration_ms": 300_000, "at": 1, "at_srv": 50_000});
        // A live state that took 400 ms to arrive: the stamp says so.
        assert_eq!(Clock::of_at(&state, false, Some(50_400)).position_ms(), 1400);
        // The room's kept copy, old: the same, by the same clock.
        assert_eq!(Clock::of_at(&state, true, Some(58_000)).position_ms(), 9000);
        // Not older than twice the host's resend.
        assert_eq!(Clock::of_at(&state, true, Some(500_000)).position_ms(), 31_000);
        // A guest's clock a little behind the stamp doesn't run backwards.
        assert_eq!(Clock::of_at(&state, false, Some(49_000)).position_ms(), 1000);
        // Paused, nothing runs on.
        let paused = json!({"playing": false, "position_ms": 1000, "at_srv": 50_000});
        assert_eq!(Clock::of_at(&paused, true, Some(58_000)).position_ms(), 1000);
        // Without a shared clock it is as it was: a live state is taken as it comes.
        assert_eq!(Clock::of_at(&state, false, None).position_ms(), 1000);
        // The clock known a moment after: the age is added then, once.
        let mut late = Clock::of_at(&state, false, None);
        assert!(late.catch_up(58_000));
        assert!((9000..9100).contains(&late.position_ms()));
        assert!(!late.catch_up(70_000));
        // Not over what was asked for here meanwhile.
        let mut asked = Clock::of_at(&state, false, None);
        asked.expect(Some(5000), None);
        assert!(!asked.catch_up(58_000));
    }

    #[test]
    fn the_hosts_mix_travels_in_the_state() {
        use crate::mix::Transition;
        use crate::transition::{Preset, Settings, Volume};
        let fade = Transition::fade(8.0);
        let settings = Settings::preset(Preset::Blend);
        // Not on the beat: it starts its length before the end, as the host's does.
        let mix = HostMix::of("next", &settings, &fade, 200.0).unwrap();
        assert_eq!(mix.plan.out_at, Some(192.0));
        let state = |mix: Option<HostMix>, next: &str| {
            let mut state = HostState {
                song: Some(json!({"video_id": "now"})),
                next: vec![json!({"video_id": next})],
                playing: true,
                position_ms: 0,
                duration_ms: 200_000,
                out_ms: 0,
                shared_pause: true,
                mode: Default::default(),
                mix,
                mix_span_ms: Some((192_000, 200_000)),
                status: "Normal quality".into(),
                queued: 1,
            }
            .to_json();
            state["at"] = json!(1);
            state
        };
        // The shine on a guest's seek bar, and the line under it.
        assert_eq!(mix_shares(&state(None, "next")), (0.96, 1.0));
        assert_eq!(state(None, "next")["status"], "Normal quality");
        assert_eq!(mix_shares(&json!({"duration_ms": 200_000})), (1.0, 1.0));
        assert_eq!(host_mix(&state(Some(mix.clone()), "next")), Some(mix.clone()));
        // The queue changed under it: not that song's mix.
        assert_eq!(host_mix(&state(Some(mix.clone()), "other"), ), None);
        // A host on an older version sends none.
        assert_eq!(host_mix(&state(None, "next")), None);
        // A cut is no mix.
        let cut = Settings { volume: Volume::Cut, ..settings };
        assert_eq!(HostMix::of("next", &cut, &fade, 200.0), None);
        // On the beat, its own place stays.
        let mut beat = fade.clone();
        beat.out_at = Some(150.5);
        assert_eq!(HostMix::of("next", &cut, &beat, 200.0).unwrap().plan.out_at, Some(150.5));
        let beat = HostMix::of("next", &cut, &beat, 200.0).unwrap().plan;
        // A guest's steps: open 30 s ahead, hand over 1.5 s ahead.
        let beat = HostMix { video_id: "next".into(), plan: beat };
        assert_eq!(mix_step(&beat, 100_000, false, false), MixStep::Nothing);
        assert_eq!(mix_step(&beat, 121_000, false, false), MixStep::Open);
        assert_eq!(mix_step(&beat, 121_000, true, true), MixStep::Nothing);
        assert_eq!(mix_step(&beat, 149_500, true, false), MixStep::Nothing);
        assert_eq!(mix_step(&beat, 149_500, true, true), MixStep::Start { plan: beat.plan.clone(), starts_in_ms: 1000 });
        // Late by a little: still on the beat, from part way.
        assert!(matches!(mix_step(&beat, 151_000, true, true), MixStep::Start { starts_in_ms: 0, .. }));
        // Far too late: left to cut, and never opened past the point.
        assert_eq!(mix_step(&beat, 170_000, true, true), MixStep::Nothing);
        assert_eq!(mix_step(&beat, 151_000, false, false), MixStep::Nothing);
        // A guest's animation: the host's new song is the one the mix named.
        let before = state(Some(mix.clone()), "next");
        let after = json!({"song": {"video_id": "next"}});
        let came = came_in(&before, &after).unwrap();
        assert_eq!(came.shown(3000), Some((8000, 3000)));
        assert_eq!(came.shown(9000), None);
        assert_eq!(came_in(&before, &json!({"song": {"video_id": "other"}})), None);
        // The window the governor keeps out of: the mix and a moment after.
        assert!(in_mix_window(&fade, Duration::from_secs(9)));
        assert!(!in_mix_window(&fade, Duration::from_secs(11)));
    }

    #[test]
    fn pause_for_everyone_travels_in_the_state() {
        let state = |shared_pause| {
            HostState { song: None, next: Vec::new(), playing: true, position_ms: 0, duration_ms: 0, out_ms: 0, shared_pause, mode: Default::default(), mix: None, mix_span_ms: None, status: String::new(), queued: 0 }
                .to_json()
        };
        assert!(shared_pause(&state(true)));
        assert!(!shared_pause(&state(false)));
        // A host on an older version sends none: on, as it always was.
        assert!(shared_pause(&json!({"playing": true})));
    }

    #[test]
    fn the_host_sends_changes_and_seeks_not_the_song_playing_on() {
        let mut pacer = Pacer::default();
        let state = |title: &str, position: u64| json!({"song": {"title": title}, "playing": true, "position_ms": position, "at": 1});
        let later = |pacer: &mut Pacer| pacer.sent_at = pacer.sent_at.map(|at| at - STATE_GAP);
        assert!(pacer.due(&state("A", 1000)));
        later(&mut pacer);
        // Played on a little: no news.
        assert!(!pacer.due(&state("A", 1300)));
        // Seeked well ahead.
        assert!(pacer.due(&state("A", 60_000)));
        later(&mut pacer);
        // Held up a moment, which leaves the others ahead.
        assert!(pacer.due(&state("A", 60_100)));
        later(&mut pacer);
        // A mix into the song running on, as the place does: no news.
        let mut mixing = state("A", 60_100);
        mixing["mix_in_ms"] = 8000.into();
        mixing["mix_in_elapsed_ms"] = 100.into();
        assert!(pacer.due(&mixing));
        later(&mut pacer);
        mixing["position_ms"] = 60_400.into();
        mixing["mix_in_elapsed_ms"] = 400.into();
        assert!(!pacer.due(&mixing));
        // Its sound's delay measured again is no news; other headphones' is.
        mixing["heard_ms"] = 12.into();
        assert!(!pacer.due(&mixing));
        mixing["heard_ms"] = 180.into();
        assert!(pacer.due(&mixing));
        later(&mut pacer);
        // Another song goes; one more at once waits out the gap, then goes.
        assert!(pacer.due(&state("B", 0)));
        assert!(!pacer.due(&state("C", 0)));
        later(&mut pacer);
        assert!(pacer.due(&state("C", 0)));
        pacer.reset();
        assert!(pacer.due(&state("B", 0)));
    }

    #[test]
    fn a_guest_reads_the_hosts_songs_and_who_added_them() {
        let state = json!({
            "song": {"video_id": "a", "title": "A"},
            "next": [{"video_id": "b", "title": "B", "added_by": "Sam"}, {"title": "no id"}, {"video_id": "c", "added_by": ""}],
            "playing": false, "position_ms": 5000, "duration_ms": 200_000, "at": 1,
        });
        let songs = state_songs(&state);
        let names: Vec<_> = songs.iter().map(|(i, by)| (i.video_id.clone().unwrap(), by.clone())).collect();
        assert_eq!(names, [("a".to_string(), None), ("b".to_string(), Some(by("", "Sam"))), ("c".to_string(), None)]);
        // A host's app reopened during the Party has its settings again.
        let kept = Kept::of(&json!({ "song": {"video_id": "a", "added_by": "Ana"}, "next": state["next"], "mode": "turns", "shared_pause": false })).unwrap();
        assert_eq!((kept.mode, kept.shared_pause), (Mode::Turns, false));
        assert_eq!(kept.adders, HashMap::from([("a".to_string(), by("", "Ana")), ("b".to_string(), by("", "Sam"))]));
        assert!(Kept::of(&Value::Null).is_none());
        // Paused: the place stays put, stored or not.
        assert_eq!(Clock::of(&state, true).position_ms(), 5000);
        assert!(state_songs(&json!({"song": null})).is_empty());
    }

    #[test]
    fn a_stored_state_catches_up_on_the_time_since() {
        let state = json!({"playing": true, "position_ms": 1000, "duration_ms": 300_000, "at": now_ms() - 4000});
        let caught_up = Clock::of(&state, true).position_ms();
        assert!((5000..5500).contains(&caught_up), "{caught_up}");
        assert!(Clock::of(&state, false).position_ms() < 1500);
        // Never past the song's end.
        let late = json!({"playing": true, "position_ms": 299_000, "duration_ms": 300_000, "at": now_ms() - 10_000});
        assert_eq!(Clock::of(&late, true).position_ms(), 300_000);
    }

    #[test]
    fn the_rooms_messages_become_events() {
        let welcome = json!({"type": "welcome", "name": "Eli's Party", "others_control": true,
            "members": [{"id": "a", "name": "Eli", "host": true, "added": 0, "online": true}], "state": null});
        match event(&welcome) {
            Some(Event::Welcome { name, others_control, members, .. }) => {
                assert_eq!(name, "Eli's Party");
                assert!(others_control);
                assert_eq!(members[0].name, "Eli");
                assert!(members[0].host && members[0].online);
            }
            other => panic!("{other:?}"),
        }
        let command = json!({"type": "command", "from": "b", "from_name": "Sam", "command": "add",
            "args": {"item": {"video_id": "abc"}, "next": true}});
        assert_eq!(
            event(&command),
            Some(Event::Command {
                from: "b".into(),
                from_name: "Sam".into(),
                command: "add".into(),
                args: json!({"item": {"video_id": "abc"}, "next": true}),
            })
        );
        assert_eq!(event(&json!({"type": "ended", "reason": "bye"})), Some(Event::Ended("bye".into())));
        let refused = |error: &str| event(&json!({"type": "error", "error": error}));
        assert_eq!(refused("slow down"), Some(Event::Refused("slow down".into())));
        assert_eq!(refused("unknown message vote"), Some(Event::Refused("the Tonearm server doesn't know how to do that yet".into())));
        assert_eq!(event(&json!({"type": "removed"})), Some(Event::Removed));
        assert_eq!(event(&json!({"type": "nonsense"})), None);
    }
}
