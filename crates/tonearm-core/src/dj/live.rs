//! Tonearm DJ: a set with no end and no list to see. It picks each song as the
//! one before it plays, from the same crate as the daily mixes: what you
//! play, and new songs like it.
//!
//! A pick weighs how much you like a song against how well it mixes out of
//! the last one, and looks a few songs ahead, so it won't take a good song
//! that leads nowhere. A pair with a mix already made by hand counts for
//! more, where it suits the set. The set keeps to one vibe for a while, then
//! moves to the one most like it; skips steer it, and "Switch it up" turns
//! it at once.
//!
//! Every pick says why it was made (`Because`), for a voice to tell later.
//! It needs a Tonearm account (`open`), which the server can shut out of it
//! (`ask_access`).

use super::*;
use crate::queue::Queue;
use std::collections::VecDeque;
use std::time::Duration;

mod crowd;

pub use crowd::{Add, Choice, For};

/// Its browse id: one of Tonearm Mixes', so it always plays mixed.
pub const ID: &str = "tonearm:dj:live";
/// What it is called, everywhere it is named.
pub const NAME: &str = "Tonearm DJ";
/// The row standing for its picks in the queue, over the style's line.
pub const PICKING: &str = "Picking as it goes";
/// Said as a set starts with no songs gathered yet (`songs_kept`).
pub const GETTING_READY: &str = "Getting your songs ready. This takes about a minute the first time.";
/// In the genres' place when there are none to pick from.
pub const NO_GENRES: &str = "Genres show here once you've played more music. You can still start without one.";

/// Songs looked ahead from a pick, and how many ways are followed at each.
const AHEAD: usize = 3;
const WAYS: usize = 6;
/// The share of a later song's cost that counts towards a pick.
const LATER: f32 = 0.6;
/// Songs in one vibe before the set moves on by itself.
const VIBE_SONGS: usize = 9;
/// Skips in a row that turn the set. The song after the last is lined up
/// already, so the one after that is the first of the new vibe.
const SKIPS_TURN: u32 = 2;
/// A style is offered with at least this many songs to play.
const STYLE_SONGS: usize = 15;
const MOST_STYLES: usize = 12;
/// Listens that make a song one you know, for a Familiar set.
const KNOWN: f32 = 3.0;
/// How strongly an artist is tagged with a style to be played in it.
const TAGGED: f32 = 0.25;

/// How much of the set is songs you've never played. A Familiar set has
/// none, and keeps to the songs you know well.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Discover {
    Familiar,
    #[default]
    Balanced,
    New,
}

impl Discover {
    pub const ALL: [Discover; 3] = [Discover::Familiar, Discover::Balanced, Discover::New];

    pub fn name(self) -> &'static str {
        match self {
            Discover::Familiar => "Familiar",
            Discover::Balanced => "Balanced",
            Discover::New => "Discover",
        }
    }

    /// Songs before an artist comes back: sooner in a Familiar set, as the
    /// songs you know best are often by a few artists.
    fn artist_rest(self) -> usize {
        match self {
            Discover::Familiar => 3,
            Discover::Balanced | Discover::New => 6,
        }
    }

    fn share(self) -> f32 {
        match self {
            Discover::Familiar => 0.0,
            Discover::Balanced => 1.0 / 3.0,
            Discover::New => 0.65,
        }
    }
}

/// What a set is asked to be: genres, as Last.fm tags, none for anything
/// you like, and how much of it is new.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub genres: Vec<String>,
    pub discover: Discover,
}

impl Style {
    /// It in a line: "House, Pop • Familiar".
    pub fn line(&self) -> String {
        let names: Vec<String> = self.genres.iter().map(|g| dj_scenes::titled(g)).collect();
        let genres = if names.is_empty() { "Any genre".into() } else { names.join(", ") };
        format!("{genres} • {}", self.discover.name())
    }

    fn to_json(&self) -> String {
        serde_json::json!({ "genres": self.genres, "discover": self.discover.name() }).to_string()
    }

    fn parse(text: &str) -> Style {
        let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        Style {
            genres: v["genres"].as_array().into_iter().flatten().filter_map(|g| g.as_str().map(str::to_string)).collect(),
            discover: Discover::ALL.into_iter().find(|d| v["discover"] == d.name()).unwrap_or_default(),
        }
    }
}

/// Why a song was picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Because {
    /// The set opens with it.
    Opens,
    /// Someone made the mix into it by hand.
    Verified,
    /// The set turns to another vibe with it.
    Turns,
    /// One you've never played, like what you do.
    New,
    /// It follows the last song well.
    Follows,
}

#[derive(Clone, Debug)]
pub struct Pick {
    pub item: Item,
    pub because: Because,
}

// ------------------------------------------------------------- the set playing

/// The set playing, if one is. The apps drive it with the calls below, all
/// of which can block: off the thread that draws.
static PLAYING: Mutex<Option<Set>> = Mutex::new(None);

/// The style last asked for: the picker opens on it, and a set carried on
/// after a restart keeps to it.
const STYLE: &str = "dj-style";

fn playing() -> std::sync::MutexGuard<'static, Option<Set>> {
    PLAYING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts a set, giving its first song, or an error to show.
pub fn begin(client: &Client, style: Style) -> Result<Pick, String> {
    let mut set = Set::start(client, style)?;
    let first = set.next(None).ok_or("There are no songs left to pick")?;
    crate::store::save_soon(STYLE, &set.style.to_json());
    *playing() = Some(set);
    Ok(first)
}

/// What has happened since the last pick, told with the next one.
#[derive(Clone, Debug, Default)]
pub struct Since {
    /// Songs over: skipped, or played through.
    pub over: Vec<(Item, bool)>,
    /// Songs picked but taken out again, oldest first.
    pub gone: Vec<Item>,
    /// "Switch it up": another vibe from the next song on.
    pub switch: bool,
}

/// The next song, to follow the ask's `after`. After a restart the set begins again,
/// in the style it had.
pub fn next(client: &Client, ask: &Ask) -> Result<Choice<Pick>, String> {
    let choice = next_in_set(client, ask);
    if let Some(party) = &ask.party {
        crowd::widen(client, &party.adds);
    }
    choice
}

fn next_in_set(client: &Client, Ask { after, since, party, .. }: &Ask) -> Result<Choice<Pick>, String> {
    let mut playing = playing();
    if playing.is_none() {
        *playing = Some(Set::start(client, last_style())?);
    }
    let set = playing.as_mut().ok_or_else(|| format!("{NAME} isn't playing"))?;
    for item in since.gone.iter().rev() {
        set.put_back(item);
    }
    for (item, skipped) in &since.over {
        if *skipped { set.skipped(item) } else { set.played() }
    }
    if since.switch {
        set.change();
    }
    set.listen(party.as_ref().unwrap_or(&For::default()));
    if let Some(into) = party.as_ref().and_then(|p| p.into.as_ref()) {
        return Ok(set.lead(after, into, crowd::beat_match));
    }
    set.next(Some(after)).map(Choice::Play).ok_or_else(|| format!("{NAME} has played everything it had"))
}

/// Has the set playing begin again in another style, for the next pick on.
pub fn restyle(client: &Client, style: Style) -> Result<(), String> {
    let set = Set::start(client, style)?;
    crate::store::save_soon(STYLE, &set.style.to_json());
    *playing() = Some(set);
    Ok(())
}

/// A song as an app's queue holds it.
pub trait Queued: Clone {
    fn item(&self) -> Item;
}

impl Queued for Item {
    fn item(&self) -> Item {
        self.clone()
    }
}

/// What to ask `next` for, off the thread that draws, and to hand its
/// answer back with.
#[derive(Clone, Debug)]
pub struct Ask {
    number: u64,
    pub after: Item,
    pub since: Since,
    /// Who it is for, while Party DJ is on.
    pub party: Option<For>,
}

impl Ask {
    /// Whether it asks for a song to lead into the one next.
    pub fn leads(&self) -> bool {
        self.party.as_ref().is_some_and(|p| p.into.is_some())
    }
}

/// What came of an answer.
#[derive(Debug, PartialEq)]
pub enum Answered<T> {
    /// The song to add to the end of the queue. With `go`, "Switch it up"
    /// or Next was waiting for it: move on.
    Play { song: T, go: bool },
    /// Party DJ's lead into a song waiting is in the queue.
    Led,
    /// Nothing to add for now, as the queue has changed or the songs in it
    /// mix as they are.
    Late,
    /// Nothing to add; the DJ has stopped, for this reason.
    Over(String),
}

/// What an app keeps while Tonearm DJ plays, beside its queue: what has
/// happened since the last pick, and the ask under way.
#[derive(Debug, Default)]
pub struct Desk {
    since: Since,
    /// The song the pick waiting was made to follow.
    follows: Option<String>,
    asked: u64,
    asking: bool,
    /// The song "Switch it up" was asked over, until its pick is in.
    switching: Option<String>,
    /// The song Next was asked over with no pick in yet.
    hurried: Option<String>,
    /// The song playing is left for "Switch it up", which is no skip.
    leaving: bool,
    /// What it keeps for a Party, while Party DJ is on.
    party: Option<crowd::Party>,
}

impl Desk {
    /// A set starts: nothing before it counts.
    pub fn start(&mut self) {
        *self = Desk { asked: self.asked + 1, ..Desk::default() };
    }

    /// Party DJ comes on.
    pub fn start_party<T: Queued>(&mut self, queue: &Queue<T>) {
        self.party = Some(crowd::Party::start(queue));
    }

    /// Party DJ goes off. Tonearm DJ may play on.
    pub fn end_party(&mut self) {
        self.party = None;
    }

    /// The song `old` plays as another version of it, `new`: for a Party it
    /// is still the one that has waited.
    pub fn swapped(&mut self, old: &str, new: &str) {
        if let Some(party) = &mut self.party {
            party.swapped(old, new, self.asking);
        }
    }

    /// The song playing is over, `heard` seconds into its `length`. One left
    /// before half way was skipped; mixes start later than that.
    pub fn over(&mut self, song: &impl Queued, heard: f32, length: f32) {
        let item = song.item();
        let skipped = heard < length / 2.0 && !std::mem::take(&mut self.leaving);
        // Told once, though a change of song can pass here twice.
        if self.since.over.last().is_none_or(|(last, _)| last.video_id != item.video_id) {
            if let Some(party) = &mut self.party {
                party.over(&item, skipped);
            }
            self.since.over.push((item, skipped));
        }
    }

    /// Next was asked for with no pick in yet: move on once it is.
    pub fn hurry<T: Queued>(&mut self, queue: &Queue<T>) {
        self.hurried = queue.current().filter(|_| queue.wants_pick()).and_then(|s| s.item().video_id);
    }

    /// "Switch it up": the pick waiting goes, and `ask` asks for one in
    /// another vibe. False when there is nothing playing to move on from.
    pub fn switch<T: Queued>(&mut self, queue: &mut Queue<T>) -> bool {
        let Some(playing) = queue.current().filter(|_| queue.dj()).and_then(|s| s.item().video_id) else { return false };
        self.take(queue);
        self.since.switch = true;
        self.switching = Some(playing);
        true
    }

    /// Whether the user is waiting for the next pick.
    pub fn wanted(&self) -> bool {
        self.switching() || self.hurried.is_some()
    }

    pub fn switching(&self) -> bool {
        self.switching.is_some()
    }

    fn take<T: Queued>(&mut self, queue: &mut Queue<T>) {
        self.since.gone.extend(queue.take_picks().iter().map(Queued::item));
    }

    /// The pick to ask for now, if one is wanted: call it whenever the queue
    /// has changed. A pick waiting that no longer follows the song it was
    /// made for is taken out of the queue first. `owner` says which guest of
    /// a Party added a song.
    pub fn ask<T: Queued>(&mut self, queue: &mut Queue<T>, owner: impl Fn(&T) -> Option<String>) -> Option<Ask> {
        let id = |song: Option<&T>| song.and_then(|s| s.item().video_id);
        let last = queue.items().len().checked_sub(1)?;
        if queue.dj() && queue.queued_end() <= last {
            let before = last.checked_sub(1).and_then(|n| id(queue.items().get(n)));
            if before != self.follows {
                self.take(queue);
            }
        }
        if queue.led() && !self.party.as_ref().is_some_and(|p| p.leads(queue)) {
            self.take(queue);
        }
        if let Some(party) = self.party.as_mut().filter(|_| queue.dj()) {
            party.watch(queue, owner);
        }
        if self.asking {
            return None;
        }
        // For a Party, the DJ picks of its own accord only with nobody's
        // song waiting; else it may lead into the next.
        let waiting = self.party.is_some() && queue.queued() > 0 && !self.since.switch;
        let into = match &mut self.party {
            Some(party) if waiting && queue.dj() => Some(party.into(queue)?),
            _ if waiting || !queue.wants_pick() => return None,
            _ => None,
        };
        let after = if into.is_some() { queue.current() } else { queue.items().last() }?.item();
        self.asking = true;
        self.asked += 1;
        let party = self.party.as_ref().map(|p| p.asks(queue, into));
        Some(Ask { number: self.asked, after, since: std::mem::take(&mut self.since), party })
    }

    /// Takes what `next` gave for `ask`, with the pick as this app's queue
    /// holds a song.
    pub fn answer<T: Queued>(&mut self, queue: &mut Queue<T>, ask: Ask, pick: Result<Choice<T>, String>) -> Answered<T> {
        // Another set has started since.
        if ask.number != self.asked {
            return Answered::Late;
        }
        self.asking = false;
        // Its queue may only be put aside, and be back.
        if !queue.dj() {
            return Answered::Late;
        }
        let song = match pick {
            Ok(Choice::Play(song)) => song,
            Ok(Choice::Straight) => return Answered::Late,
            Ok(Choice::Unsure) => {
                if let Some(party) = &mut self.party {
                    party.unsure();
                }
                return Answered::Late;
            }
            Err(why) => {
                self.switching = None;
                self.hurried = None;
                queue.end_dj();
                return Answered::Over(why);
            }
        };
        if let Some(into) = ask.party.as_ref().and_then(|p| p.into.as_ref()) {
            let id = |song: Option<&T>| song.and_then(|s| s.item().video_id);
            let party = self.party.as_mut().filter(|_| !queue.led() && !self.since.switch);
            let fits = id(queue.current()) == ask.after.video_id && id(queue.queued_items().first()) == into.video_id;
            let Some(party) = party.filter(|_| fits) else {
                self.since.gone.push(song.item());
                return Answered::Late;
            };
            party.put(&song.item());
            queue.lead(song);
            return Answered::Led;
        }
        let follows = queue.items().last().and_then(|s| s.item().video_id);
        if !queue.wants_pick() || follows != ask.after.video_id || self.since.switch {
            self.since.gone.push(song.item());
            return Answered::Late;
        }
        self.follows = follows;
        if let Some(party) = &mut self.party {
            party.put(&song.item());
        }
        let playing = queue.current().and_then(|s| s.item().video_id);
        let hurried = self.hurried.take();
        self.leaving = playing.is_some() && self.switching.take() == playing;
        Answered::Play { song, go: self.leaving || (playing.is_some() && hurried == playing) }
    }
}

/// The style last asked for, or the usual one.
pub fn last_style() -> Style {
    crate::store::load(STYLE).map(|text| Style::parse(&text)).unwrap_or_default()
}

/// Its card on Home: opened, it asks for a style; played, it starts in the
/// last one.
pub fn card() -> Item {
    Item {
        kind: crate::innertube::model::Kind::Playlist,
        title: NAME.into(),
        subtitle: "Picks songs you'll like and mixes them as it goes".into(),
        thumb: crate::dj_cover::live(),
        browse_id: Some(ID.into()),
        ..Item::default()
    }
}

/// Whether this device may use Tonearm DJ: it needs a Tonearm account.
pub fn open() -> bool {
    crate::account::token().is_some()
}

const SIGN_IN: &str = "Sign in to your Tonearm account to use Tonearm DJ";
const NOT_ALLOWED: &str = "Tonearm DJ isn't available on your account";
const TOO_FEW: &str = "Tonearm DJ needs to know your taste first. Play some songs you like, then try again.";

/// Why Tonearm DJ can't play here, as far as is known without asking
/// anyone. Reads files.
pub fn unavailable() -> Option<&'static str> {
    if !open() {
        Some(SIGN_IN)
    } else if !crate::store::load_switch(ACCESS, true) {
        Some(NOT_ALLOWED)
    } else {
        Gathered::load().filter(|g| g.songs.len() < FEWEST).map(|_| TOO_FEW)
    }
}

/// Asks the server whether this account may use it, for `unavailable` to
/// know. Waits for the answer a moment.
pub fn check_access() {
    if open() {
        ask_access()();
    }
}

/// Whether the server let this account use it, as last heard.
const ACCESS: &str = "live-dj-access";
/// How long a set waits for that answer before going by the last one.
const ACCESS_WAIT: Duration = Duration::from_secs(4);

/// Asks the server whether this account may use Tonearm DJ, on a thread of
/// its own. The answer is waited for only when what is given back is called.
fn ask_access() -> impl FnOnce() -> bool {
    let (tell, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Some(token) = crate::account::token() else { return };
        let said = crate::account::call("GET", "/v1/live-dj", Some(&token), None);
        if let Some(allowed) = said.ok().and_then(|v| v["allowed"].as_bool()) {
            crate::store::save_switch(ACCESS, allowed);
            let _ = tell.send(allowed);
        }
    });
    move || answer.recv_timeout(ACCESS_WAIT).unwrap_or_else(|_| crate::store::load_switch(ACCESS, true))
}

/// How far gathering the songs has got, 0 to 1, for a picker waiting on
/// them. None when they aren't being gathered.
pub fn gathering() -> Option<f32> {
    super::gathering()
}

/// Whether the songs to pick from have been gathered here before: a set
/// then starts at once. Reads a file.
pub fn songs_kept() -> bool {
    Gathered::load().is_some()
}

/// The genres a set can keep to, (tag, name), those you play most first.
/// Blocks, a minute the first time while the songs are gathered.
pub fn genres(client: &Client) -> Vec<(String, String)> {
    genres_in(&crate_at_hand(client))
}

fn genres_in(all: &Crate) -> Vec<(String, String)> {
    let mut found: HashMap<&str, (usize, f32)> = HashMap::new();
    for song in &all.songs {
        for (tag, weight) in tags(all, song).iter().filter(|(_, w)| *w >= TAGGED) {
            let entry = found.entry(tag).or_default();
            entry.0 += 1;
            entry.1 += weight * (0.3 + song.liked);
        }
    }
    let mut found: Vec<(&str, f32)> = found.into_iter().filter(|(_, (n, _))| *n >= STYLE_SONGS).map(|(t, (_, w))| (t, w)).collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let mut names = HashSet::new();
    found
        .into_iter()
        .map(|(tag, _)| (tag.to_string(), dj_scenes::titled(tag)))
        // "hip hop" and "hip-hop" are one.
        .filter(|(_, name)| names.insert(name.clone()))
        .take(MOST_STYLES)
        .collect()
}

fn tags<'a>(all: &'a Crate, song: &Song) -> &'a [(String, f32)] {
    all.known.get(&song.artist).map(|a| a.tags.as_slice()).unwrap_or_default()
}

/// A set under way.
pub struct Set {
    songs: Arc<Crate>,
    style: Style,
    /// The songs the style allows.
    open: Vec<usize>,
    /// The scene the set is in, of the crate's `members`, and the songs
    /// picked since it came to it.
    vibe: usize,
    in_vibe: usize,
    turned: bool,
    /// Songs picked or played, never picked again.
    heard: HashSet<String>,
    /// The last few artists, newest last.
    recent: VecDeque<String>,
    /// What skips cost an artist, less with each song played through.
    against: HashMap<String, f32>,
    skips: u32,
    picked: usize,
    new: usize,
    dice: Dice,
    /// The guests of the Party it plays for.
    crowd: crowd::Crowd,
}

impl Set {
    /// Starts a set. Blocks while the songs are gathered; an error is one
    /// to show.
    pub fn start(client: &Client, style: Style) -> Result<Set, String> {
        if !open() {
            return Err(SIGN_IN.into());
        }
        let seed = chrono::Utc::now().timestamp_millis().to_string();
        // Asked while the songs are got.
        let allowed = ask_access();
        let songs = crate_at_hand(client);
        if !allowed() {
            return Err(NOT_ALLOWED.into());
        }
        let mut set = Set::of(songs, style, &seed)?;
        // Played in the last day: they have had their turn.
        let lately: HashSet<String> = History::load().songs_since(1).into_iter().filter_map(|i| i.video_id).collect();
        let pool = set.style.of_these(&set.songs, set.left(), STYLE_SONGS);
        let rested = pool.iter().filter(|&&n| !lately.contains(set.id(n))).count();
        // Most of the songs you know best may be ones you played today.
        let enough = if set.style.discover == Discover::Familiar { STYLE_SONGS.max(pool.len() / 2) } else { STYLE_SONGS };
        if rested >= enough {
            set.heard.extend(lately);
        }
        Ok(set)
    }

    fn of(songs: Arc<Crate>, style: Style, seed: &str) -> Result<Set, String> {
        let named: Vec<String> = style.genres.iter().map(|g| dj_scenes::titled(g)).collect();
        let open: Vec<usize> = (0..songs.songs.len())
            .filter(|&n| {
                named.is_empty()
                    || tags(&songs, &songs.songs[n]).iter().any(|(t, w)| *w >= TAGGED && named.contains(&dj_scenes::titled(t)))
            })
            .collect();
        if open.len() < FEWEST {
            return Err(if named.is_empty() {
                TOO_FEW.into()
            } else {
                format!("Not enough songs for {} yet", named.join(" and "))
            });
        }
        let mut dice = Dice::new(seed, "live");
        // Usually what you play most, not always.
        let first = style.of_these(&songs, open.clone(), STYLE_SONGS);
        let vibe = weighed(&songs, &first, &mut dice, |_| 1.0).unwrap_or(0);
        Ok(Set {
            songs,
            style,
            open,
            vibe,
            in_vibe: 0,
            turned: false,
            heard: HashSet::new(),
            recent: VecDeque::new(),
            against: HashMap::new(),
            skips: 0,
            picked: 0,
            new: 0,
            dice,
            crowd: crowd::Crowd::default(),
        })
    }

    pub fn style(&self) -> &Style {
        &self.style
    }

    fn id(&self, n: usize) -> &str {
        self.songs.songs[n].item.video_id.as_deref().unwrap_or_default()
    }

    /// The songs still to pick from.
    fn left(&self) -> Vec<usize> {
        self.open.iter().copied().filter(|&n| !self.heard.contains(self.id(n))).collect()
    }

    /// The next song, to follow `after`: the last song still to play, the
    /// DJ's own or one you queued. Reads analyses, so not for the thread
    /// that draws. None once every song has been played.
    pub fn next(&mut self, after: Option<&Item>) -> Option<Pick> {
        let last = after.and_then(|item| placed(&self.songs, item));
        if let Some(id) = after.and_then(|i| i.video_id.clone()) {
            self.heard.insert(id);
        }
        let open = self.candidates();
        if open.is_empty() {
            return None;
        }
        let all = self.songs.clone();
        // What each is worth whatever it follows.
        let suits: HashMap<usize, f32> = open.iter().map(|&n| (n, self.suits(&all, n))).collect();
        let chosen = look_ahead(&all, last.as_ref(), &open, &suits);
        Some(self.take(chosen, last.as_ref()))
    }

    /// The songs the next pick is one of, the set turned first when it is
    /// time. None once every song has been played.
    fn candidates(&mut self) -> Vec<usize> {
        if self.in_vibe >= VIBE_SONGS {
            self.turn(true);
        }
        let mut open = self.left();
        let rested: Vec<usize> = open.iter().copied().filter(|&n| !self.recent.contains(&self.songs.songs[n].artist)).collect();
        if !rested.is_empty() {
            open = rested;
        }
        let brought: Vec<usize> = open.iter().copied().filter(|n| self.crowd.brought.contains(n)).collect();
        open = self.style.of_these(&self.songs, open, WAYS);
        open.extend(brought.into_iter().filter(|n| !open.contains(n)).collect::<Vec<_>>());
        let all = &self.songs;
        // Two vibes rarely mix well, which would keep the set where it was.
        if self.turned {
            let there: Vec<usize> = open.iter().copied().filter(|n| all.members[self.vibe].1.contains(n)).collect();
            if !there.is_empty() {
                open = there;
            }
        }
        open
    }

    /// Picks a song, to follow `last`.
    fn take(&mut self, chosen: usize, last: Option<&Song>) -> Pick {
        let all = self.songs.clone();
        let song = &all.songs[chosen];
        let id = self.id(chosen).to_string();
        let because = match last {
            _ if self.picked == 0 => Because::Opens,
            _ if self.turned => Because::Turns,
            Some(last) if verified(last, song) => Because::Verified,
            _ if song.new => Because::New,
            _ => Because::Follows,
        };
        self.turned = false;
        self.picked += 1;
        self.in_vibe += 1;
        self.new += song.new as usize;
        self.recent.push_back(song.artist.clone());
        if self.recent.len() > self.style.discover.artist_rest() {
            self.recent.pop_front();
        }
        // The mixes made by hand out of it, for the pick after.
        crate::mix_library::want(&id);
        self.heard.insert(id);
        self.crowd.picked(&song.artist, tags(&all, song));
        Pick { item: song.item.clone(), because }
    }

    /// What a song costs the set whatever it follows: how little you play
    /// it, how far it is from the vibe, how the share of new songs stands, and
    /// for a Party how little it suits the guests.
    fn suits(&mut self, all: &Crate, n: usize) -> f32 {
        let song = &all.songs[n];
        // Scenes come from plays: with only likes there are none, and every song suits.
        let vibe = match all.members.get(self.vibe) {
            Some((scene, mine)) if !mine.contains(&n) => 1.0 - dj_scenes::cosine(tags(all, song), &all.scenes[*scene].tags),
            _ => 0.0,
        };
        // New songs are owed while there are fewer than asked for.
        let owed = self.style.discover.share() - self.new as f32 / self.picked.max(1) as f32;
        let share = match song.new {
            _ if self.crowd.brought.contains(&n) => 0.0,
            true => -owed,
            false => owed,
        };
        let taste = if song.new { 0.5 } else { song.liked };
        // The set breathes: up and back down over a dozen songs.
        let swell = 0.55 + 0.2 * (self.picked as f32 / 12.0 * std::f32::consts::TAU).sin();
        self.crowd.cost(vibe * 2.0 - taste * 1.2, &song.artist, tags(all, song))
            + share * 2.0
            + (song.energy - swell).abs()
            + self.against.get(&song.artist).copied().unwrap_or(0.0)
            + 0.4 * self.dice.roll()
    }

    /// A song that played through: skips are forgotten a little.
    fn played(&mut self) {
        self.skips = 0;
        for cost in self.against.values_mut() {
            *cost *= 0.85;
        }
    }

    /// A song skipped: its artist waits, and a few in a row turn the set.
    fn skipped(&mut self, item: &Item) {
        *self.against.entry(history::fold(&first_artist(item).0)).or_default() += 1.5;
        self.skips += 1;
        if self.skips >= SKIPS_TURN {
            self.change();
        }
    }

    /// Turns the set to another vibe at once.
    fn change(&mut self) {
        self.skips = 0;
        self.turn(false);
    }

    /// Moves to another scene, `gently` to one like this one.
    fn turn(&mut self, gently: bool) {
        self.in_vibe = 0;
        let all = self.songs.clone();
        let left = self.style.of_these(&all, self.left(), STYLE_SONGS);
        let Some((here, _)) = all.members.get(self.vibe) else { return };
        let here = &all.scenes[*here].tags;
        let was = self.vibe;
        let to = weighed(&all, &left, &mut self.dice, |m| {
            let there = &all.scenes[all.members[m].0].tags;
            let like = dj_scenes::cosine(here, there);
            let leaning = match m == was {
                true => 0.0,
                false if gently => 0.1 + like,
                false => 1.1 - like,
            };
            leaning * self.crowd.fits(there)
        });
        if let Some(to) = to.filter(|to| *to != was) {
            self.vibe = to;
            self.turned = true;
        }
    }

    /// A song picked but not played, as one you queued goes before it: it
    /// may be picked again.
    pub fn put_back(&mut self, item: &Item) {
        if let Some(id) = &item.video_id {
            self.heard.remove(id);
        }
        self.recent.pop_back();
        self.picked = self.picked.saturating_sub(1);
        self.in_vibe = self.in_vibe.saturating_sub(1);
        // The song that turned the set: the next pick turns it instead.
        self.turned = self.in_vibe == 0 && self.picked > 0;
        if self.songs.songs.iter().any(|s| s.new && s.item.video_id == item.video_id) {
            self.new = self.new.saturating_sub(1);
        }
    }
}

impl Style {
    /// The songs of `open` to pick from: in a Familiar set, the ones you
    /// know well, or the `least` you know best when those are fewer.
    fn of_these(&self, all: &Crate, open: Vec<usize>, least: usize) -> Vec<usize> {
        if self.discover != Discover::Familiar {
            return open;
        }
        let mut played: Vec<usize> = open.iter().copied().filter(|&n| !all.songs[n].new).collect();
        played.sort_by(|&a, &b| {
            let (a, b) = (&all.songs[a], &all.songs[b]);
            b.known.total_cmp(&a.known).then(b.liked.total_cmp(&a.liked))
        });
        let known = played.iter().take_while(|&&n| all.songs[n].known >= KNOWN).count();
        played.truncate(known.max(least));
        if played.is_empty() { open } else { played }
    }
}

/// One of the crate's scenes with songs among `open`, by chance: the more
/// you play it and the more `leaning` gives it, the likelier.
fn weighed(all: &Crate, open: &[usize], dice: &mut Dice, leaning: impl Fn(usize) -> f32) -> Option<usize> {
    let open: HashSet<usize> = open.iter().copied().collect();
    let weights: Vec<f32> = all
        .members
        .iter()
        .enumerate()
        .map(|(m, (scene, mine))| {
            let some = mine.iter().filter(|n| open.contains(n)).count() >= 3;
            if some { all.scenes[*scene].weight.max(0.01).sqrt() * leaning(m) } else { 0.0 }
        })
        .collect();
    let mut at = dice.roll() * weights.iter().sum::<f32>();
    let likely = weights.iter().position(|w| {
        at -= w;
        *w > 0.0 && at <= 0.0
    });
    likely.or_else(|| weights.iter().rposition(|w| *w > 0.0))
}

/// Any song beside the crate's: one of them, or one you queued, measured
/// against them. None with no analysis.
fn placed(all: &Crate, item: &Item) -> Option<Song> {
    let id = item.video_id.as_ref()?;
    if let Some(s) = all.songs.iter().find(|s| s.item.video_id.as_ref() == Some(id)) {
        return Some(Song { item: item.clone(), ..s.clone() });
    }
    let feel = library::feels(std::slice::from_ref(id)).remove(id).filter(|f| f.bpm > 0.0)?;
    Some(measured(all, item, feel))
}

/// A song that isn't one of the crate's, measured against them.
fn measured(all: &Crate, item: &Item, mut feel: Feel) -> Song {
    let share = |below: usize, of: usize| below as f32 / of.max(1) as f32;
    let fullness = share(all.songs.iter().filter(|s| s.feel.fullness < feel.fullness).count(), all.songs.len());
    feel.drums = share(all.drums.partition_point(|d| *d < feel.drums), all.drums.len());
    let artist = history::fold(&first_artist(item).0);
    Song { item: item.clone(), energy: energy(fullness, feel.bpm), feel, liked: 0.0, artist, new: false, known: 0.0 }
}

/// What a pair costs: how badly it mixes, less for a mix made by hand.
fn pair(from: &Song, to: &Song) -> f32 {
    follows(from, to) - if verified(from, to) { VERIFIED } else { 0.0 }
}

/// The song of `open` that starts the best few songs from here.
fn look_ahead(all: &Crate, last: Option<&Song>, open: &[usize], suits: &HashMap<usize, f32>) -> usize {
    // The best to follow a song, by cost.
    let best = |from: Option<&Song>, way: &[usize]| {
        let artists: Vec<&str> = way.iter().map(|&n| all.songs[n].artist.as_str()).collect();
        let mut found: Vec<(usize, f32)> = open
            .iter()
            .filter(|n| !way.contains(n) && !artists.contains(&all.songs[**n].artist.as_str()))
            .map(|&n| (n, suits[&n] + from.map_or(0.0, |f| follows(f, &all.songs[n]))))
            .collect();
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        // Mixes made by hand are looked up for those near enough to win.
        found.truncate(WAYS * 4);
        if let Some(from) = from {
            for (n, cost) in &mut found {
                *cost += pair(from, &all.songs[*n]) - follows(from, &all.songs[*n]);
            }
            found.sort_by(|a, b| a.1.total_cmp(&b.1));
        }
        found.truncate(WAYS);
        found
    };
    let mut firsts = best(last, &[]);
    // A pair the mixer can't beat match would only fade.
    if let Some(out) = last.and_then(ready) {
        std::thread::scope(|scope| {
            for (n, cost) in &mut firsts {
                let out = &out;
                scope.spawn(move || {
                    if !ready(&all.songs[*n]).is_some_and(|inn| out.matches(&inn)) {
                        *cost += 2.5;
                    }
                });
            }
        });
    }
    let mut ways: Vec<(Vec<usize>, f32)> = firsts.into_iter().map(|(n, cost)| (vec![n], cost)).collect();
    let mut counts = 1.0;
    for _ in 1..AHEAD {
        counts *= LATER;
        let longer: Vec<(Vec<usize>, f32)> = ways
            .iter()
            .flat_map(|(way, cost)| {
                let from = way.last().map(|&n| &all.songs[n]);
                best(from, way).into_iter().map(move |(n, more)| ([way.as_slice(), &[n]].concat(), cost + more * counts))
            })
            .collect();
        // Every song played: the ways there are stand.
        if longer.is_empty() {
            break;
        }
        ways = longer;
        ways.sort_by(|a, b| a.1.total_cmp(&b.1));
        ways.truncate(WAYS * WAYS);
    }
    ways.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map_or(open[0], |(way, _)| way[0])
}

fn ready(song: &Song) -> Option<Ready> {
    song.item.video_id.as_deref().and_then(library::analysis).map(|a| Ready::new(&a))
}

#[cfg(test)]
mod tests {
    use super::super::tests::song;
    use super::*;

    /// Two scenes of twenty songs, ten artists each: calm at 90, loud at 150.
    fn songs() -> Arc<Crate> {
        let mut songs = Vec::new();
        let mut known = HashMap::new();
        for n in 0..40 {
            let loud = n >= 20;
            let artist = format!("{}{}", if loud { "loud" } else { "calm" }, n % 10);
            let mut s = song(n, if loud { 150.0 } else { 90.0 }, 0, if loud { 0.8 } else { 0.3 }, &artist);
            s.item.artists = vec![(artist.clone(), None)];
            s.new = n % 4 == 0;
            s.liked = if s.new { 0.0 } else { 0.5 };
            s.known = if n % 2 == 1 { KNOWN } else { 0.0 };
            songs.push(s);
            let tag = if loud { "drum and bass" } else { "bedroom pop" };
            known.insert(artist.clone(), Artist { name: artist, tags: vec![(tag.into(), 1.0)], ..Artist::default() });
        }
        let scene = |name: &str, tag: &str| Scene {
            artists: (0..10).map(|n| format!("{name}{n}")).collect(),
            tags: vec![(tag.into(), 1.0)],
            weight: 5.0,
        };
        Arc::new(Crate {
            songs,
            scenes: vec![scene("calm", "bedroom pop"), scene("loud", "drum and bass")],
            members: vec![(0, (0..20).collect()), (1, (20..40).collect())],
            known,
            drums: vec![0.0; 40],
        })
    }

    pub(super) fn set(style: Style) -> Set {
        Set::of(songs(), style, "seed").unwrap()
    }

    fn run(set: &mut Set, count: usize) -> Vec<Pick> {
        let mut out: Vec<Pick> = Vec::new();
        for _ in 0..count {
            let last = out.last().map(|p| p.item.clone());
            out.extend(set.next(last.as_ref()));
        }
        out
    }

    fn loud(item: &Item) -> bool {
        first_artist(item).0.starts_with("loud")
    }

    #[test]
    fn a_style_is_kept_as_it_was() {
        let style = Style { genres: vec!["bedroom pop".into()], discover: Discover::New };
        assert_eq!(Style::parse(&style.to_json()), style);
        assert_eq!(Style::parse("not json"), Style::default());
    }

    #[test]
    fn a_set_plays_every_song_once_then_ends() {
        let mut set = set(Style::default());
        let picks = run(&mut set, 60);
        let ids: HashSet<_> = picks.iter().map(|p| p.item.video_id.clone()).collect();
        assert_eq!((picks.len(), ids.len()), (40, 40));
        assert_eq!(picks[0].because, Because::Opens);
    }

    #[test]
    fn a_set_of_likes_alone_has_no_scenes_and_plays_on() {
        let mut all = Arc::into_inner(songs()).unwrap();
        all.members.clear();
        let mut set = Set::of(Arc::new(all), Style::default(), "seed").unwrap();
        let first = run(&mut set, 1);
        set.change();
        assert_eq!(first.len() + run(&mut set, 60).len(), 40);
    }

    #[test]
    fn a_set_keeps_to_its_vibe_and_an_artist_rests() {
        let picks = run(&mut set(Style::default()), 8);
        assert!(picks.iter().all(|p| loud(&p.item) == loud(&picks[0].item)));
        for pair in picks.windows(2) {
            assert_ne!(first_artist(&pair[0].item).0, first_artist(&pair[1].item).0);
        }
    }

    #[test]
    fn a_genre_keeps_the_rest_out() {
        let style = Style { genres: vec!["drum and bass".into()], ..Style::default() };
        assert!(run(&mut set(style), 20).iter().all(|p| loud(&p.item)));
        assert!(Set::of(songs(), Style { genres: vec!["jazz".into()], ..Style::default() }, "seed").is_err());
        assert_eq!(genres_in(&songs()).len(), 2);
    }

    #[test]
    fn skips_in_a_row_turn_the_set() {
        let mut set = set(Style::default());
        let first = run(&mut set, 1).remove(0).item;
        set.skipped(&first);
        // One played through starts the count again.
        set.played();
        set.skipped(&first);
        assert!(!set.turned);
        set.skipped(&first);
        assert!(set.turned);
        let next = set.next(Some(&first)).unwrap();
        assert_ne!(loud(&next.item), loud(&first));
        assert_eq!(next.because, Because::Turns);
    }

    #[test]
    fn the_share_of_new_songs_is_as_asked() {
        let new = |discover| {
            let mut set = set(Style { discover, ..Style::default() });
            run(&mut set, 9);
            set.new
        };
        assert!(new(Discover::Familiar) < new(Discover::New));
    }

    #[test]
    fn a_familiar_set_plays_the_songs_you_know_first() {
        let mut set = set(Style { discover: Discover::Familiar, ..Style::default() });
        let all = set.songs.clone();
        let knows = |p: &Pick| all.songs.iter().any(|s| s.item.video_id == p.item.video_id && s.known >= KNOWN);
        // Then the rest of what you play, rather than stopping.
        let picks = run(&mut set, 23);
        assert_eq!(picks.len(), 23);
        assert!(picks[..10].iter().all(knows));
    }

    #[test]
    fn a_familiar_set_rests_the_artist_you_play_most() {
        let mut songs = Arc::into_inner(songs()).unwrap();
        for (n, s) in songs.songs.iter_mut().enumerate() {
            // Half of it one artist, and the only songs you know well.
            s.known = if n % 2 == 0 { 9.0 } else { 0.5 };
            s.new = false;
            if n % 2 == 0 {
                s.artist = "most played".into();
                s.item.artists = vec![(s.artist.clone(), None)];
            }
        }
        let mut set = Set::of(Arc::new(songs), Style { discover: Discover::Familiar, ..Style::default() }, "seed").unwrap();
        let by: Vec<bool> = run(&mut set, 16).iter().map(|p| first_artist(&p.item).0 == "most played").collect();
        assert!(by.windows(4).all(|w| w.iter().filter(|b| **b).count() == 1), "{by:?}");
    }

    #[test]
    fn a_pick_put_back_can_be_picked_again() {
        let mut set = set(Style::default());
        let first = run(&mut set, 1).remove(0).item;
        let next = set.next(Some(&first)).unwrap().item;
        let id = next.video_id.clone().unwrap();
        assert!(set.heard.contains(&id));
        set.put_back(&next);
        assert!(!set.heard.contains(&id));
        assert_eq!(set.picked, 1);
    }

    pub(super) fn named(id: &str) -> Item {
        Item { title: id.into(), video_id: Some(id.into()), ..Item::default() }
    }

    pub(super) fn dj_queue(ids: &[&str]) -> Queue<Item> {
        let mut queue = Queue::default();
        queue.set(ids.iter().map(|id| named(id)).collect(), 0);
        queue.start_dj();
        queue
    }

    #[test]
    fn the_desk_keeps_one_pick_ready() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!(ask.after.title, "a");
        // Only one ask at a time.
        assert!(desk.ask(&mut queue, |_| None).is_none());
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("b")))), Answered::Play { song: named("b"), go: false });
        queue.extend([named("b")]);
        assert!(desk.ask(&mut queue, |_| None).is_none());
        // Skipped into it: the next pick is told.
        desk.over(&named("a"), 20.0, 200.0);
        queue.go(1);
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!((ask.after.title.as_str(), ask.since.over[0].1), ("b", true));
    }

    #[test]
    fn a_song_queued_has_the_pick_made_again() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        // Queued while the pick was on its way: it comes too late.
        queue.add(named("mine"), |_| false);
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("b")))), Answered::Late);
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!((ask.after.title.as_str(), ask.since.gone[0].title.as_str()), ("mine", "b"));
        assert!(matches!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("c")))), Answered::Play { .. }));
        queue.extend([named("c")]);
        // And once it was in.
        queue.add(named("too"), |_| false);
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!((ask.after.title.as_str(), ask.since.gone[0].title.as_str()), ("too", "c"));
        assert_eq!(queue.items().len(), 3);
    }

    #[test]
    fn going_back_keeps_what_was_picked() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        for pick in ["b", "c"] {
            let ask = desk.ask(&mut queue, |_| None).unwrap();
            assert!(matches!(desk.answer(&mut queue, ask, Ok(Choice::Play(named(pick)))), Answered::Play { .. }));
            queue.extend([named(pick)]);
            queue.go(queue.items().len() - 2 + usize::from(pick == "b"));
        }
        queue.go(0);
        assert!(desk.ask(&mut queue, |_| None).is_none());
        assert_eq!(queue.items().len(), 3);
    }

    #[test]
    fn switching_it_up_moves_on_once_picked() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        // Asked while a pick was on its way: that one is too late.
        assert!(desk.switch(&mut queue));
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("b")))), Answered::Late);
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert!(ask.since.switch);
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("c")))), Answered::Play { song: named("c"), go: true });
        assert!(!desk.switching());
        // Left early for it, but no skip.
        desk.over(&named("a"), 20.0, 200.0);
        queue.extend([named("c")]);
        queue.go(1);
        assert!(!desk.ask(&mut queue, |_| None).unwrap().since.over[0].1);
    }

    #[test]
    fn next_before_the_pick_is_in_waits_for_it() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!(queue.next(), crate::queue::Step::Stop);
        desk.hurry(&queue);
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("b")))), Answered::Play { song: named("b"), go: true });
    }

    #[test]
    fn a_dj_with_nothing_left_hands_over() {
        let (mut desk, mut queue) = (Desk::default(), dj_queue(&["a"]));
        desk.start();
        let ask = desk.ask(&mut queue, |_| None).unwrap();
        assert_eq!(desk.answer(&mut queue, ask, Err("none".into())), Answered::Over("none".into()));
        assert!(!queue.dj() && queue.wants_autoplay());
    }
}
