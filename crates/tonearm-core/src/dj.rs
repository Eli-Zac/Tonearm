//! Tonearm Mixes (docs/tonearm-dj.md): up to five themed mixes a day, one per
//! scene you play enough of (`dj_scenes`), and Tonearm Radio, drifting from
//! scene to scene through all your taste. About two-thirds songs you've
//! played and a third new ones from YouTube Music's radio of the scene, all
//! with an analysis already, yours or the community's, and put in an order
//! that mixes: each song into the next at a tempo the mixer can match and
//! in a key next to its own on the Camelot wheel. They play in mix mode.
//!
//! The mixes are the account's, not a device's: the first of its devices
//! to open Home on a new day makes them and sends them to the account; the
//! server keeps the first sent for a day, so every device shows the same.
//! Signed out, a device makes its own. The day is the maker's local date.
//! Making takes a while the first time (what is known of each artist is
//! fetched), so it runs in the background, and Home shows the last mixes
//! there were, with a card saying what Tonearm Mixes is up to (`making`).

use crate::dj_cover::Look;
use crate::dj_scenes::{self, Artist, Palette, Scene};
use crate::history::{self, History};
use crate::innertube::model::{Header, Item, Page, PageKind, Shelf};
use crate::innertube::Client;
use crate::library::{self, Feel};
use crate::transition::Ready;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod live;

/// The browse id of a mix is this and its number, "01" to "05", or "radio".
pub const PREFIX: &str = "tonearm:dj:";
/// The card shown while today's mixes are being made.
const MAKING_ID: &str = "tonearm:dj:making";
/// The card's subtitle while today's mixes are being made.
pub const MAKING_SUBTITLE: &str = "Making today's mixes";
/// The Home shelf's title.
pub const TITLE: &str = "Tonearm Mixes";
/// Where the day's mixes are kept between starts.
const FILE: &str = "dj";
/// The songs of the last few days' mixes, which rest.
const RESTED_FILE: &str = "dj-rested";

/// Songs in a themed mix, and in Tonearm Radio.
const LENGTH: usize = 40;
const RADIO_LENGTH: usize = 50;
/// A scene that can't reach this many analysed songs makes no mix.
const FEWEST: usize = 10;
/// The fewest artists in a themed mix: fewer reads as a playlist of two.
const FEWEST_ARTISTS: usize = 4;
/// Themed mixes a day, most.
const MOST_MIXES: usize = 5;
/// The listening scenes are made from, in days.
const DAYS: u64 = 90;
/// Days a song in a day's mixes rests.
const REST_DAYS: i64 = 3;
/// The artists you play most that are grouped into scenes.
const TOP_ARTISTS: usize = 40;
/// Songs of a scene whose radios its new songs come from.
const SEEDS: usize = 8;
/// The share a song may be sped up or slowed down by to beat match, as
/// `transition` allows.
const MOST_STRETCH: f32 = 0.06;
/// A scene's pool splits by energy into two mixes when each half has this
/// many songs.
const SPLIT_HALF: usize = 30;

/// How a mix's energy runs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// Each song near the last one's energy.
    Level,
    /// Builds through the mix and eases off at the end.
    Build,
}

/// A mood's word, from the songs' energy, and how its mix runs.
fn mood(energy: f32) -> (&'static str, Shape) {
    match energy {
        e if e < 0.3 => ("Dreamy", Shape::Level),
        e if e < 0.5 => ("Late-Night", Shape::Level),
        e if e < 0.72 => ("Upbeat", Shape::Build),
        _ => ("High-Energy", Shape::Build),
    }
}

const WORDS: [&str; 4] = ["Dreamy", "Late-Night", "Upbeat", "High-Energy"];

/// A day's mix.
#[derive(Clone, Debug)]
pub struct Mix {
    /// Its browse id, `PREFIX` and its number.
    pub id: String,
    /// "Dreamy Bedroom Pop", or "Tonearm Radio".
    pub title: String,
    pub about: String,
    pub songs: Vec<Item>,
    /// The scene's sound, as the page writes it above the title:
    /// "Bedroom Pop", or "Everything" for Tonearm Radio.
    pub scene: String,
    /// The scene's artists, folded, so tomorrow's mix of the same scene
    /// keeps its number.
    pub artists: Vec<String>,
    /// The mood word, empty for Tonearm Radio.
    pub word: String,
    pub look: Look,
}

impl Mix {
    /// "01" to "05", or "radio".
    pub fn label(&self) -> &str {
        self.id.strip_prefix(PREFIX).unwrap_or(&self.id)
    }
}

/// A song that can go in a mix, with what the mix is chosen by.
#[derive(Clone)]
struct Song {
    item: Item,
    feel: Feel,
    /// How full and fast it is against the other songs, 0 to 1.
    energy: f32,
    /// How much you play it against the other songs, 0 to 1; 0 for new.
    liked: f32,
    /// Its first artist, folded.
    artist: String,
    /// Not one you've played.
    new: bool,
    /// How well you know it: about how many times you've listened to it.
    known: f32,
}

impl Song {
    /// Its place on the Camelot wheel: 1 to 12, and whether minor (A).
    fn camelot(&self) -> Option<(u8, bool)> {
        let key = self.feel.key? as usize;
        if self.feel.key_confidence < 0.15 {
            return None;
        }
        let (tonic, minor) = (key % 12, key >= 12);
        let major = if minor { (tonic + 3) % 12 } else { tonic };
        Some((((major * 7 + 7) % 12 + 1) as u8, minor))
    }
}

/// How far apart two songs' keys are for mixing: 0 the same key, small
/// for neighbours on the Camelot wheel, large for keys that clash.
fn key_distance(a: &Song, b: &Song) -> f32 {
    let (Some((na, ma)), Some((nb, mb))) = (a.camelot(), b.camelot()) else {
        return 0.7;
    };
    let steps = (na as i32 - nb as i32).rem_euclid(12).min((nb as i32 - na as i32).rem_euclid(12));
    match (steps, ma == mb) {
        (0, true) => 0.0,
        (1, true) => 0.25,
        (0, false) => 0.35,
        (2, true) => 0.8,
        _ => 1.5,
    }
}

/// The share one song is sped up or slowed down by to match the other's
/// beat, at half or double time if that is nearer.
fn stretch(a: f32, b: f32) -> f32 {
    [0.5f32, 1.0, 2.0]
        .into_iter()
        .map(|m| (b / (a * m)).ln().abs())
        .fold(f32::INFINITY, f32::min)
        .exp()
        - 1.0
}

/// A small random number generator, the same for the same seed.
struct Dice(u64);

impl Dice {
    fn new(day: &str, slug: &str) -> Dice {
        // FNV-1a, fixed, unlike std's hasher.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in day.bytes().chain([b'/']).chain(slug.bytes()) {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
        Dice(h)
    }

    /// 0 to 1.
    fn roll(&mut self) -> f32 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Each value's rank among them all, 0 for the least to 1 for the most.
fn ranks(values: &[f32]) -> Vec<f32> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut ranks = vec![0.0; values.len()];
    let last = (values.len().max(2) - 1) as f32;
    for (rank, &i) in order.iter().enumerate() {
        ranks[i] = rank as f32 / last;
    }
    ranks
}

/// A fan edit rather than the song: slowed, sped up, reverb, bass boosted.
/// Or a video saved as a song, with its intro and outro.
fn is_edit(title: &str) -> bool {
    const EDITS: [&str; 12] = [
        "slowed", "sped up", "speed up", "nightcore", "reverb", "8d audio", "bass boosted", "brainrot", "super slow",
        "music video", "official video", "lyric video",
    ];
    let title = title.to_lowercase();
    EDITS.iter().any(|e| title.contains(e))
}

/// A live or remixed version: left out of new songs, kept if you played it.
fn is_version(title: &str) -> bool {
    let title = title.to_lowercase();
    ["(live", "[live", "- live", " live at ", " live from ", "remix", "(acoustic", "- acoustic"].iter().any(|v| title.contains(v))
}

/// A title without what is in brackets or after a dash, folded: "No One
/// Noticed (Extended English)" is "no one noticed".
fn base_title(title: &str) -> String {
    let end = [title.find('('), title.find('['), title.find(" - ")].into_iter().flatten().min().unwrap_or(title.len());
    history::fold(title[..end].trim())
}

/// The first artist named, as written: "Don Toliver & Speedy" is Don
/// Toliver. With their page, if the song links it.
fn first_artist(item: &Item) -> (String, Option<String>) {
    item.artists.first().cloned().unwrap_or_else(|| (history::artist_of(item), None))
}

/// How driving a song is, 0 to 1: how full it is against the others, and
/// how fast.
fn energy(fullness: f32, bpm: f32) -> f32 {
    let tempo = if bpm < 75.0 { bpm * 2.0 } else { bpm };
    0.7 * fullness + 0.3 * ((tempo - 80.0) / 70.0).clamp(0.0, 1.0)
}

/// Songs with their feel, how much they are played and their artist,
/// compared with each other. Those with no steady beat or an odd length go.
fn compared(found: Vec<(Item, Feel, f32, String, bool)>) -> Vec<Song> {
    let found: Vec<_> = found.into_iter().filter(|(_, f, ..)| f.bpm > 0.0).collect();
    let fullness = ranks(&found.iter().map(|(_, f, ..)| f.fullness).collect::<Vec<_>>());
    let drums = ranks(&found.iter().map(|(_, f, ..)| f.drums).collect::<Vec<_>>());
    let liked = ranks(&found.iter().map(|(_, _, a, ..)| *a).collect::<Vec<_>>());
    found
        .into_iter()
        .enumerate()
        .map(|(n, (item, mut feel, _, artist, new))| {
            // Punch as a rank among these songs, 0 to 1.
            feel.drums = drums[n];
            Song { artist, item, feel, energy: energy(fullness[n], feel.bpm), liked: if new { 0.0 } else { liked[n] }, new, known: 0.0 }
        })
        .collect()
}

/// Whether a song's feel is fit for a mix: a steady beat, a sensible length.
fn fits(feel: &Feel) -> bool {
    feel.steady && (90.0..=600.0).contains(&feel.length)
}

/// A scene with fewer analysed songs than this has some analysed while
/// the mixes are made.
const SHORT: usize = 2 * FEWEST;
/// Songs analysed for one short scene, and for all, a day at most: each
/// is a whole song fetched.
const ANALYSE_SCENE: usize = 12;
const ANALYSE_MOST: usize = 24;

/// The songs to analyse for scenes short of analysed songs, by video id:
/// each such scene's played songs first, then its new ones, taking turns between artists so a scene short of artists
/// gains them.
fn to_analyse(
    scenes: &[Scene],
    worth: &[usize],
    played: &[(Item, f32, String)],
    found: &[(Item, Feel, f32, String, bool)],
    fresh: &[(Item, usize)],
    fresh_feels: &HashMap<String, Feel>,
) -> Vec<String> {
    let has = |id: &Option<String>| id.as_ref().is_some_and(|id| library::has_analysis(id));
    let mut out: Vec<String> = Vec::new();
    for &s in worth {
        let scene = &scenes[s];
        let mut artists: HashSet<String> = HashSet::new();
        let mut songs = 0;
        for f in found.iter().filter(|f| scene.artists.contains(&f.3)) {
            songs += 1;
            artists.insert(f.3.clone());
        }
        for (item, _) in fresh.iter().filter(|(_, at)| *at == s) {
            if item.video_id.as_ref().and_then(|id| fresh_feels.get(id)).is_some_and(fits) {
                songs += 1;
                artists.insert(history::fold(&first_artist(item).0));
            }
        }
        if songs >= SHORT && artists.len() >= FEWEST_ARTISTS {
            continue;
        }
        // Played, most played first; then new, in the radios' order.
        let mut mine: Vec<&(Item, f32, String)> = played.iter().filter(|(i, _, a)| scene.artists.contains(a) && !has(&i.video_id)).collect();
        mine.sort_by(|a, b| b.1.total_cmp(&a.1));
        let candidates = mine
            .iter()
            .map(|(i, _, a)| (i, a.clone()))
            .chain(fresh.iter().filter(|(i, at)| *at == s && !has(&i.video_id)).map(|(i, _)| (i, history::fold(&first_artist(i).0))));
        // Taking turns: an artist's second song after every artist's first.
        let mut turns: HashMap<String, usize> = HashMap::new();
        let mut ranked: Vec<(usize, usize, String)> = candidates
            .enumerate()
            .filter_map(|(n, (item, artist))| {
                let id = item.video_id.clone()?;
                let turn = turns.entry(artist).or_insert(0);
                *turn += 1;
                Some((*turn, n, id))
            })
            .collect();
        ranked.sort();
        let room = ANALYSE_SCENE.min(SHORT.saturating_sub(songs).max(ANALYSE_SCENE / 2));
        for (_, _, id) in ranked.into_iter().take(room) {
            if out.len() == ANALYSE_MOST {
                return out;
            }
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Fetches and analyses `songs`, two at a time, counting them done.
fn analyse(songs: &[String]) {
    let Some(resolver) = crate::resolver::default() else { return };
    let resolver: &dyn crate::resolver::Resolver = resolver.as_ref();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let finished = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(id) = songs.get(n) else { break };
                if !library::has_analysis(id) && !crate::analysis_share::fetch_now(id) {
                    match resolver.resolve(id).and_then(|stream| crate::audio::fetch_all(&stream.url, &stream.headers)) {
                        Ok(bytes) => {
                            let _ = crate::analysis::analyze_now(id, bytes);
                        }
                        Err(message) => eprintln!("tonearm dj: {id}: {message}"),
                    }
                }
                done(finished.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
            });
        }
    });
    crate::analysis::rest();
}

// ------------------------------------------------------------- making

/// What making the mixes is up to, in order: going through your music;
/// finding new songs, in two parts (radios of your favourites, then
/// checking the new artists fit); mixing; drawing the covers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Music,
    Radios,
    Checking,
    Mixing,
    Covers,
}

/// What Tonearm Mixes says it's doing in each part, a playful word and the
/// plain line under it, for anyone: no "scenes" or "crates".
pub fn lines(part: u8) -> &'static [(&'static str, &'static str)] {
    match part {
        0 => &[
            ("Burrowing…", "through what you've played"),
            ("Perusing…", "your last few weeks of music"),
            ("Spelunking…", "through your listening"),
            ("Herding…", "your songs into groups"),
            ("Wrangling…", "songs that go together"),
        ],
        1 => &[
            ("Gallivanting…", "for new songs you'll like"),
            ("Scampering…", "after songs you haven't heard"),
            ("Moseying…", "for new music to add"),
            ("Foraging…", "for hidden gems"),
            ("Rummaging…", "through the record shop"),
        ],
        2 => &[
            ("Vetting…", "the new songs' artists"),
            ("Auditioning…", "new songs for your mixes"),
            ("Sniffing out…", "which new songs fit"),
            ("Double-checking…", "they suit your taste"),
        ],
        3 => &[
            ("Cooking…", "up today's mixes"),
            ("Harmonizing…", "songs that go well together"),
            ("Marinating…", "the mixes so they flow"),
            ("Shimmying…", "between songs"),
        ],
        _ => &[("Garnishing…", "your mixes with covers"), ("Frosting…", "the finishing touches"), ("Polishing…", "the covers")],
    }
}

/// The making under way: the part it's on, when it began, and for a part
/// that counts, how many are done of how many.
#[derive(Clone, Copy)]
struct Making {
    part: Part,
    at: Instant,
    done: u32,
    of: u32,
}

impl Making {
    fn begun() -> Making {
        Making { part: Part::Music, at: Instant::now(), done: 0, of: 0 }
    }

    /// How much of the gathering is behind it, 0 to 1, by how long each
    /// part of it usually takes. The last, the new songs' analyses fetched,
    /// isn't counted, so it never says 1.
    fn gathered(&self) -> f32 {
        const SECONDS: [f32; 4] = [5.0, 25.0, 4.0, 6.0];
        let part = (self.part as usize).min(SECONDS.len() - 1);
        let within = if self.of > 0 { self.done as f32 / self.of as f32 } else { 0.0 };
        (SECONDS[..part].iter().sum::<f32>() + SECONDS[part] * within) / SECONDS.iter().sum::<f32>()
    }
}

static MAKING: Mutex<Option<Making>> = Mutex::new(None);
/// The songs being gathered, for the mixes or for Tonearm DJ alone, and the
/// most `gathering` has told of it.
static GATHERED: Mutex<Option<(Making, f32)>> = Mutex::new(None);

/// Moves on the making and the gathering, whichever is under way.
fn moved(change: impl Fn(&mut Making)) {
    if let Some(m) = MAKING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        change(m);
    }
    if let Some((m, _)) = GATHERED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        change(m);
    }
}

/// On to `part`, with `of` things to count through (0: not counted).
fn part(part: Part, of: usize) {
    moved(|m| *m = Making { part, at: m.at, done: 0, of: of as u32 });
}

/// `done` of the part's things done.
fn done(done: usize) {
    moved(|m| m.done = (done as u32).min(m.of));
}

/// How far gathering the songs has got, 0 to 1, never going back; None when
/// they aren't being gathered.
fn gathering() -> Option<f32> {
    let mut gathered = GATHERED.lock().unwrap_or_else(|e| e.into_inner());
    let (making, most) = gathered.as_mut()?;
    *most = most.max(making.gathered());
    Some(*most)
}

/// How the making is going, for the card that shows it: the part, 0 to 4
/// (your music, radios, checking new artists, mixing, covers), and for a
/// part that counts, how many are done of how many. None when not making,
/// here or on another of the account's devices.
pub fn progress() -> Option<(u8, u32, u32)> {
    own_progress().or(*REMOTE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// This device's own making, for Tonearm Connect to tell the others.
pub fn own_progress() -> Option<(u8, u32, u32)> {
    let m = (*MAKING.lock().unwrap_or_else(|e| e.into_inner()))?;
    Some((m.part as u8, m.done, m.of))
}

/// Another of the account's devices making today's mixes, as it tells
/// through Tonearm Connect.
static REMOTE: Mutex<Option<(u8, u32, u32)>> = Mutex::new(None);

/// How another device's making is going (None: done). Once it's done, the
/// account holds its mixes: the next `mixes` asks for them. Whether this
/// began one, for Home to show the card.
pub fn set_remote(making: Option<(u8, u32, u32)>) -> bool {
    let was = std::mem::replace(&mut *REMOTE.lock().unwrap_or_else(|e| e.into_inner()), making);
    if was.is_some() && making.is_none() {
        *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    was.is_none() && making.is_some()
}

/// What Tonearm Mixes is up to while it makes today's mixes, a line that
/// changes every few seconds ("Cooking… up today's mixes"); None when it
/// isn't making them.
pub fn making() -> Option<String> {
    let (part, ..) = progress()?;
    let lines = lines(part);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (word, line) = lines[(secs / 3) as usize % lines.len()];
    Some(format!("{word} {line}"))
}

/// The songs played in the last `DAYS`, not videos or fan edits, each
/// once: (song, how much you play it, first artist folded).
fn played(history: &History) -> Vec<(Item, f32, String)> {
    let mut seen = HashSet::new();
    history
        .songs_since(DAYS)
        .into_iter()
        .filter(|i| !crate::innertube::is_video(i) && !is_edit(&i.title))
        .filter_map(|item| {
            let artist = history::fold(&first_artist(&item).0);
            // The same song twice: an album's and a single's, or an
            // extended version of it.
            if artist.is_empty() || !seen.insert(format!("{}|{artist}", base_title(&item.title))) {
                return None;
            }
            let weight = history.affinity(&item) as f32;
            Some((item, weight, artist))
        })
        .collect()
}

/// What a like counts for, in listens.
const LIKE: f32 = 5.0;
/// Liked songs not played lately that join the songs to pick from, the
/// newest likes first.
const MOST_LIKED: usize = 300;

/// Adds your liked songs to those `played`, and tells how well you know each.
fn with_liked(played: Vec<(Item, f32, String)>, liked: Vec<Item>, history: &History) -> Vec<(Item, f32, String, f32)> {
    let name = crate::listening::song_name;
    let times = crate::listening::times_played();
    let likes: HashSet<String> = liked.iter().map(name).collect();
    let mut seen: HashSet<String> = played.iter().map(|(item, ..)| name(item)).collect();
    let rest: Vec<(Item, f32, String)> = liked
        .into_iter()
        .filter(|item| !crate::innertube::is_video(item) && !is_edit(&item.title) && seen.insert(name(item)))
        .take(MOST_LIKED)
        .map(|item| {
            let (weight, artist) = (history.affinity(&item) as f32, history::fold(&first_artist(&item).0));
            (item, weight, artist)
        })
        .collect();
    played
        .into_iter()
        .chain(rest)
        .map(|(item, weight, artist)| {
            let name = name(&item);
            let listens = (history.listens(&item) as f32).max(times.get(&name).copied().unwrap_or(0) as f32);
            let known = listens + if likes.contains(&name) { LIKE } else { 0.0 };
            (item, weight, artist, known)
        })
        .collect()
}

/// A scene's pool: its songs, as indexes into the songs.
struct Pool<'a> {
    scene: &'a Scene,
    songs: Vec<usize>,
}

/// The songs there are to pick from, all analysed: those you play and new
/// ones like them, by scene.
#[derive(Clone)]
struct Crate {
    songs: Vec<Song>,
    scenes: Vec<Scene>,
    /// The scenes with songs, most played first, each with its songs.
    members: Vec<(usize, Vec<usize>)>,
    known: HashMap<String, Artist>,
    /// The songs' punch before it was ranked, in order, to place another by.
    drums: Vec<f32>,
}

/// What gathering found, as kept on disk: gathering takes a minute, and
/// Tonearm DJ starts from the last one at once.
struct Gathered {
    /// When, unix seconds.
    at: u64,
    /// Each song, how much it is played, its first artist folded, for a new
    /// one the scene it was found for, and how well you know it.
    songs: Vec<(Item, f32, String, Option<usize>, f32)>,
    scenes: Vec<Scene>,
    /// The scenes worth a mix, most played first.
    worth: Vec<usize>,
    /// Songs still to be analysed, for the scenes short of analysed ones.
    lacking: Vec<String>,
}

impl Gathered {
    const FILE: &str = "dj-songs";
    /// How long one is mixed from before the songs are gathered again.
    const FRESH: u64 = 6 * 3600;

    fn age(&self) -> u64 {
        (chrono::Utc::now().timestamp() as u64).saturating_sub(self.at)
    }

    fn load() -> Option<Gathered> {
        Gathered::parse(&crate::store::load(Self::FILE)?).filter(|g| !g.songs.is_empty())
    }

    fn save(&self) {
        crate::store::save_soon(Self::FILE, &self.to_json());
    }

    fn to_json(&self) -> String {
        let songs: Vec<Value> =
            self.songs.iter().map(|(item, weight, artist, scene, known)| json!([item.to_json(), weight, artist, scene, known])).collect();
        let scenes: Vec<Value> = self.scenes.iter().map(|s| json!([s.artists, s.tags, s.weight])).collect();
        json!({ "at": self.at, "songs": songs, "scenes": scenes, "worth": self.worth, "lacking": self.lacking }).to_string()
    }

    fn parse(text: &str) -> Option<Gathered> {
        let v: Value = serde_json::from_str(text).ok()?;
        let scenes: Vec<Scene> = v["scenes"]
            .as_array()?
            .iter()
            .filter_map(|s| {
                Some(Scene {
                    artists: serde_json::from_value(s[0].clone()).ok()?,
                    tags: serde_json::from_value(s[1].clone()).ok()?,
                    weight: s[2].as_f64()? as f32,
                })
            })
            .collect();
        let place = |v: &Value| v.as_u64().map(|n| n as usize).filter(|n| *n < scenes.len());
        let songs = v["songs"]
            .as_array()?
            .iter()
            .filter_map(|s| {
                // Left out by versions before Familiar went by it.
                let known = s[4].as_f64().unwrap_or(0.0) as f32;
                Some((Item::from_json(&s[0]), s[1].as_f64()? as f32, s[2].as_str()?.to_string(), place(&s[3]), known))
            })
            .collect();
        let worth = v["worth"].as_array()?.iter().filter_map(place).collect();
        let lacking = v["lacking"].as_array().into_iter().flatten().filter_map(|id| Some(id.as_str()?.to_string())).collect();
        Some(Gathered { at: v["at"].as_u64()?, songs, scenes, worth, lacking })
    }

    /// The crate of them: the ones analysed by now, fit for a mix.
    fn songs(&self) -> Crate {
        let ids: Vec<String> = self.songs.iter().filter_map(|(i, ..)| i.video_id.clone()).collect();
        let feels = library::feels(&ids);
        let mut found = Vec::new();
        let mut scene_of = Vec::new();
        let mut knows = Vec::new();
        for (item, weight, artist, scene, known) in &self.songs {
            let Some(feel) = item.video_id.as_ref().and_then(|id| feels.get(id)).copied().filter(|f| fits(f) && f.bpm > 0.0) else {
                continue;
            };
            scene_of.push(*scene);
            knows.push(*known);
            found.push((item.clone(), feel, *weight, artist.clone(), scene.is_some()));
        }
        let mut drums: Vec<f32> = found.iter().map(|(_, feel, ..)| feel.drums).collect();
        drums.sort_by(f32::total_cmp);
        let mut songs = compared(found);
        for (song, known) in songs.iter_mut().zip(knows) {
            song.known = known;
        }
        let belongs = |s: usize, n: usize| match scene_of[n] {
            Some(scene) => scene == s,
            None => self.scenes[s].artists.contains(&songs[n].artist),
        };
        let members = self.worth.iter().map(|&s| (s, (0..songs.len()).filter(|&n| belongs(s, n)).collect())).collect();
        Crate { songs, scenes: self.scenes.clone(), members, known: dj_scenes::known(), drums }
    }
}

/// The crate last put together, when its songs were gathered.
static CRATE: Mutex<Option<(u64, Arc<Crate>)>> = Mutex::new(None);
/// Held while songs are gathered: one gathering at a time.
static GATHERING: Mutex<()> = Mutex::new(());

/// The crate of the songs last gathered here, however old, and its age.
fn kept_crate() -> Option<(u64, Arc<Crate>)> {
    let gathered = Gathered::load()?;
    let mut kept = CRATE.lock().unwrap_or_else(|e| e.into_inner());
    match kept.as_ref() {
        Some((at, songs)) if *at == gathered.at => Some((gathered.age(), songs.clone())),
        _ => {
            let songs = Arc::new(gathered.songs());
            *kept = Some((gathered.at, songs.clone()));
            Some((gathered.age(), songs))
        }
    }
}

/// The songs gathered hold another account's likes.
pub(crate) fn forget_songs() {
    crate::store::clear(Gathered::FILE);
    *CRATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The crate, its songs gathered in the last few hours and its short scenes
/// filled. Blocks a few minutes when that is still to be done; a second
/// asking meanwhile waits for the first.
fn crate_of(client: &Client) -> Arc<Crate> {
    let _one = GATHERING.lock().unwrap_or_else(|e| e.into_inner());
    let mut gathered = Gathered::load().filter(|g| g.age() < Gathered::FRESH).unwrap_or_else(|| {
        *GATHERED.lock().unwrap_or_else(|e| e.into_inner()) = Some((Making::begun(), 0.0));
        let gathered = gather(client, &History::load());
        *GATHERED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // One with nothing in it is tried again: offline, or nothing played
        // yet. Kept before the short scenes are filled, for `crate_at_hand`.
        if !gathered.songs.is_empty() {
            gathered.save();
        }
        gathered
    });
    // Not on mobile data: each is a whole song fetched.
    if !gathered.lacking.is_empty() && !crate::song_version::metered() {
        let took = timer();
        part(Part::Checking, gathered.lacking.len());
        analyse(&std::mem::take(&mut gathered.lacking));
        took("short scenes' songs analysed");
        gathered.save();
        *CRATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    kept_crate().map_or_else(|| Arc::new(gathered.songs()), |(_, songs)| songs)
}

/// The crate at hand, for something that can't wait: the last one, with a
/// new one gathered behind it when that is old. Blocks only the first time,
/// until the songs are in: the short scenes fill behind it.
fn crate_at_hand(client: &Client) -> Arc<Crate> {
    let kept = kept_crate();
    if let Some((_, songs)) = kept.as_ref().filter(|(age, _)| *age < Gathered::FRESH) {
        return songs.clone();
    }
    let gathering = {
        let client = client.clone();
        std::thread::spawn(move || crate_of(&client))
    };
    if let Some((_, songs)) = kept {
        return songs;
    }
    while !gathering.is_finished() {
        if let Some((_, songs)) = kept_crate() {
            return songs;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    gathering.join().unwrap_or_else(|_| crate_of(client))
}

/// Prints how long each step took, asked to by `TONEARM_DJ_TIMES`.
fn timer() -> impl Fn(&str) {
    let clock = Instant::now();
    move |what| if std::env::var_os("TONEARM_DJ_TIMES").is_some() { eprintln!("{:>6.1}s  {what}", clock.elapsed().as_secs_f32()) }
}

/// Gathers the songs. Blocks for a while: artists, radios and analyses are
/// fetched.
fn gather(client: &Client, history: &History) -> Gathered {
    let took = timer();
    let played = played(history);
    took("history read");
    // The artists you play most, with their pages.
    let mut weights: HashMap<String, (f32, String, Option<String>)> = HashMap::new();
    for (item, weight, artist) in &played {
        let (written, id) = first_artist(item);
        let entry = weights.entry(artist.clone()).or_insert((0.0, written, None));
        entry.0 += weight;
        if entry.2.is_none() {
            entry.2 = id.or_else(|| history.artist_id(&entry.1));
        }
    }
    let mut top: Vec<(String, f32)> = weights.iter().map(|(k, (w, ..))| (k.clone(), *w)).collect();
    top.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(TOP_ARTISTS);
    let wanted: Vec<(String, Option<String>)> = top.iter().map(|(k, _)| (weights[k].1.clone(), weights[k].2.clone())).collect();
    let mut known = dj_scenes::ensure_counting(client, &wanted, &|n, of| {
        if n == 0 {
            part(Part::Music, of);
        }
        done(n);
    });
    took("your artists looked up");
    let scenes = dj_scenes::group(&top, &known);
    let knows = with_liked(played, client.liked_songs().unwrap_or_default(), history);
    let played: Vec<(Item, f32, String)> = knows.iter().map(|(item, weight, artist, _)| (item.clone(), *weight, artist.clone())).collect();
    took("liked songs read");
    // Played songs, with the community's analyses of those not here.
    let ids: Vec<String> = played.iter().filter_map(|(i, ..)| i.video_id.clone()).collect();
    crate::analysis_share::fetch_many(&ids);
    took("played songs: analyses fetched");
    let feels = library::feels(&ids);
    took("played songs: feels");
    let found: Vec<(Item, Feel, f32, String, bool)> = played
        .iter()
        .filter_map(|(item, weight, artist)| {
            let feel = item.video_id.as_ref().and_then(|id| feels.get(id)).copied().filter(fits)?;
            Some((item.clone(), feel, *weight, artist.clone(), false))
        })
        .collect();
    // New songs: the radios of each scene's most played songs.
    let mut taken: HashSet<String> = played.iter().map(|(i, _, a)| format!("{}|{a}", base_title(&i.title))).collect();
    let mut fresh: Vec<(Item, usize)> = Vec::new();
    let worth: Vec<usize> = (0..scenes.len()).filter(|&s| scenes[s].weight > 0.0).take(MOST_MIXES + 3).collect();
    part(Part::Radios, worth.len());
    for (n, &s) in worth.iter().enumerate() {
        done(n);
        let mut seeds: Vec<&(Item, Feel, f32, String, bool)> = found.iter().filter(|f| scenes[s].artists.contains(&f.3)).collect();
        seeds.sort_by(|a, b| b.2.total_cmp(&a.2));
        let radios: Vec<Vec<Item>> = std::thread::scope(|scope| {
            let jobs: Vec<_> = seeds
                .iter()
                .take(SEEDS)
                .filter_map(|f| f.0.video_id.clone())
                .map(|id| scope.spawn(move || client.queue(Some(&id), None).map(|(items, _)| items).unwrap_or_default()))
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        for item in radios.into_iter().flatten() {
            if item.video_id.is_none() || crate::innertube::is_video(&item) || is_edit(&item.title) || is_version(&item.title) {
                continue;
            }
            let artist = history::fold(&first_artist(&item).0);
            if artist.is_empty() || !taken.insert(format!("{}|{artist}", base_title(&item.title))) {
                continue;
            }
            fresh.push((item, s));
        }
    }
    took("radios fetched");
    // What is known of the new songs' artists, for weeding: their tags.
    let strangers: Vec<(String, Option<String>)> = {
        let mut seen = HashSet::new();
        fresh
            .iter()
            .map(|(i, _)| first_artist(i).0)
            .filter(|a| !known.contains_key(&history::fold(a)) && seen.insert(history::fold(a)))
            .take(60)
            .map(|a| (a, None))
            .collect()
    };
    part(Part::Checking, 0);
    if !strangers.is_empty() {
        known = dj_scenes::ensure_counting(client, &strangers, &|n, of| {
            if n == 0 {
                part(Part::Checking, of);
            }
            done(n);
        });
    }
    took("new artists looked up");
    let fresh: Vec<(Item, usize)> =
        fresh.into_iter().filter(|(i, s)| dj_scenes::belongs(&scenes[*s], &history::fold(&first_artist(i).0), &known)).collect();
    let fresh_ids: Vec<String> = fresh.iter().filter_map(|(i, _)| i.video_id.clone()).collect();
    crate::analysis_share::fetch_many(&fresh_ids);
    took("new songs: analyses fetched");
    let fresh_feels = library::feels(&fresh_ids);
    took("new songs: feels");
    // A scene short of analysed songs gets some analysed, so it makes a mix:
    // its played songs first, then its new ones.
    let lacking = to_analyse(&scenes, &worth, &played, &found, &fresh, &fresh_feels);
    let songs = knows
        .into_iter()
        .map(|(item, weight, artist, known)| (item, weight, artist, None, known))
        .chain(fresh.into_iter().map(|(item, s)| {
            let artist = history::fold(&first_artist(&item).0);
            (item, 0.0, artist, Some(s), 0.0)
        }))
        .collect();
    Gathered { at: chrono::Utc::now().timestamp() as u64, songs, scenes, worth, lacking }
}

/// Makes the day's mixes. `previous`, the last day's, give scenes their
/// numbers; `rested` are songs of the last few days' mixes. Blocks while the
/// songs are gathered.
fn make(client: &Client, day: &str, previous: &[Mix], rested: &HashSet<String>) -> Vec<Mix> {
    let gathered = crate_of(client);
    let Crate { songs, scenes, known, .. } = &*gathered;
    let took = timer();
    part(Part::Mixing, 0);
    let pools: Vec<Pool> = gathered.members.iter().map(|(s, mine)| Pool { scene: &scenes[*s], songs: mine.clone() }).collect();
    let mut mixes = themed(songs, &pools, day, rested);
    let radio = radio(songs, &pools, day, rested, &mixes);
    number(&mut mixes, previous);
    took("mixes put together");
    // The covers' looks: each scene's three artists most in its mix.
    // One set of colours a scene: the halves of a split scene share it.
    let mut scenes_in: Vec<&Scene> = Vec::new();
    for (_, pool, _) in &mixes {
        if !scenes_in.iter().any(|s| std::ptr::eq(*s, pool.scene)) {
            scenes_in.push(pool.scene);
        }
    }
    let colours = dj_scenes::palettes(&scenes_in);
    let palette_of = |scene: &Scene| scenes_in.iter().position(|s| std::ptr::eq(*s, scene)).map(|i| colours[i]).unwrap_or(dj_scenes::RADIO_PALETTE);
    // Round pictures first: YouTube Music crops them on the face.
    let faces = dj_scenes::faces();
    let photo = |artist: &str| {
        faces.get(artist).cloned().filter(|p| !p.is_empty()).or_else(|| known.get(artist).map(|a: &Artist| a.photo.clone()).filter(|p| !p.is_empty()))
    };
    let mut out: Vec<Mix> = mixes
        .into_iter()
        .map(|(mut mix, pool, _)| {
            let palette = palette_of(pool.scene);
            mix.look = look(mix.label(), &photos(&mix, &pool.scene.artists, &photo), palette);
            mix
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some((mut mix, firsts)) = radio {
        let mut seen: HashSet<String> = HashSet::new();
        let mut photos: Vec<String> = Vec::new();
        for a in firsts.iter().filter(|a| seen.insert(history::fold(a))) {
            if let Some(p) = photo(a).filter(|p| !photos.contains(p)) {
                photos.push(p);
            }
        }
        photos.truncate(3);
        mix.look = look("radio", &photos, dj_scenes::RADIO_PALETTE);
        out.push(mix);
    }
    out
}

fn look(label: &str, photos: &[String], (deep, mid, light): Palette) -> Look {
    Look { label: label.into(), photos: photos.to_vec(), deep: deep.into(), mid: mid.into(), light: light.into() }
}

/// Up to three photos for a mix: its artists with the most songs in it,
/// then the scene's.
fn photos(mix: &Mix, scene: &[String], photo: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for song in &mix.songs {
        *counts.entry(history::fold(&first_artist(song).0)).or_default() += 1;
    }
    let mut artists: Vec<(String, usize)> = counts.into_iter().collect();
    artists.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut out: Vec<String> = Vec::new();
    // Each artist once, whatever the name's spelling or the photo's address.
    let mut seen: HashSet<String> = HashSet::new();
    for artist in artists.iter().map(|(a, _)| a.as_str()).chain(scene.iter().map(String::as_str)) {
        if !seen.insert(history::fold(artist)) {
            continue;
        }
        if let Some(p) = photo(artist).filter(|p| !out.contains(p)) {
            out.push(p);
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// The songs of a pool that may go in today: those not resting, unless
/// the pool is too small without them.
fn rest(songs: &[Song], pool: &[usize], rested: &HashSet<String>) -> Vec<usize> {
    let fresh: Vec<usize> = pool.iter().copied().filter(|&n| !songs[n].item.video_id.as_ref().is_some_and(|id| rested.contains(id))).collect();
    if fresh.len() >= LENGTH {
        fresh
    } else {
        pool.to_vec()
    }
}

/// The themed mixes, numbered later: one for each scene with songs enough,
/// split in two by energy when big, five at most, the most played scenes
/// first. Each with its pool and its average energy.
fn themed<'a>(songs: &[Song], pools: &'a [Pool<'a>], day: &str, rested: &HashSet<String>) -> Vec<(Mix, &'a Pool<'a>, f32)> {
    let mut mixes = Vec::new();
    // Every scene with songs enough has a mix before any splits: the
    // biggest split while there are mixes to spare.
    // Scenes past the fifth stand in for any that still come out short.
    let open: Vec<(&Pool, Vec<usize>)> = pools
        .iter()
        .map(|pool| (pool, rest(songs, &pool.songs, rested)))
        .filter(|(pool, open)| {
            let artists: HashSet<&str> = open.iter().map(|&n| songs[n].artist.as_str()).collect();
            let fits = open.len() >= FEWEST && artists.len() >= FEWEST_ARTISTS;
            if !fits {
                skipped(pool, open.len(), artists.len());
            }
            fits
        })
        .collect();
    let mut spare = MOST_MIXES.saturating_sub(open.len());
    let mut by_size: Vec<usize> = (0..open.len().min(MOST_MIXES)).filter(|&i| open[i].1.len() >= 2 * SPLIT_HALF).collect();
    by_size.sort_by_key(|&i| std::cmp::Reverse(open[i].1.len()));
    let mut splits = HashSet::new();
    for i in by_size {
        if spare > 0 {
            splits.insert(i);
            spare -= 1;
        }
    }
    for (i, (pool, open)) in open.into_iter().enumerate() {
        if mixes.len() >= MOST_MIXES {
            break;
        }
        let pool: &'a Pool<'a> = pool;
        let mut by_energy = open;
        by_energy.sort_by(|&a, &b| songs[a].energy.total_cmp(&songs[b].energy));
        let halves: Vec<Vec<usize>> = if splits.contains(&i) {
            let (calm, loud) = by_energy.split_at(by_energy.len() / 2);
            vec![calm.to_vec(), loud.to_vec()]
        } else {
            vec![by_energy]
        };
        let mut words: Vec<&str> = halves.iter().map(|h| mood(median_energy(songs, h)).0).collect();
        if words.len() == 2 && words[0] == words[1] {
            // Two halves of one mood: the calmer a word calmer, or the
            // louder a word louder.
            let at = WORDS.iter().position(|w| *w == words[0]).unwrap_or(0);
            if at > 0 {
                words[0] = WORDS[at - 1];
            } else {
                words[1] = WORDS[1];
            }
        }
        for (half, word) in halves.iter().zip(words) {
            let shape = if WORDS.iter().position(|w| *w == word).unwrap_or(0) >= 2 { Shape::Build } else { Shape::Level };
            let scene_name = dj_scenes::sound(pool.scene);
            let mut dice = Dice::new(day, &format!("{}{word}", pool.scene.artists.first().map(String::as_str).unwrap_or("")));
            let candidates = pick(songs, half, LENGTH, &mut dice);
            let most = most_per_artist(songs, &candidates);
            let order = chain(songs, &candidates, shape, LENGTH, most, &mut dice, None);
            let artists: HashSet<&str> = order.iter().map(|&n| songs[n].artist.as_str()).collect();
            if order.len() < FEWEST || artists.len() < FEWEST_ARTISTS {
                skipped(pool, order.len(), artists.len());
                continue;
            }
            let lead = order.first().map(|&n| first_artist(&songs[n].item).0).unwrap_or_default();
            let scene = scene_name.clone().unwrap_or_else(|| lead.clone());
            let title = match &scene_name {
                Some(name) => format!("{word} {name}"),
                None => format!("{word} {lead} Mix"),
            };
            let energy = order.iter().map(|&n| songs[n].energy).sum::<f32>() / order.len() as f32;
            mixes.push((
                Mix {
                    id: String::new(),
                    title,
                    about: format!("{scene} you play, with new songs from the same scene."),
                    songs: order.iter().map(|&n| songs[n].item.clone()).collect(),
                    scene,
                    artists: pool.scene.artists.clone(),
                    word: word.into(),
                    look: look("", &[], dj_scenes::RADIO_PALETTE),
                },
                pool,
                energy,
            ));
        }
    }
    mixes
}

fn median_energy(songs: &[Song], pool: &[usize]) -> f32 {
    let mut e: Vec<f32> = pool.iter().map(|&n| songs[n].energy).collect();
    e.sort_by(f32::total_cmp);
    e.get(e.len() / 2).copied().unwrap_or(0.5)
}

/// The songs a mix of `length` is chosen from, scored: the played ones you
/// play most and some new ones, about two to one, with a little chance.
fn pick(songs: &[Song], pool: &[usize], length: usize, dice: &mut Dice) -> Vec<(usize, f32)> {
    let mut played: Vec<(usize, f32)> =
        pool.iter().filter(|&&n| !songs[n].new).map(|&n| (n, 0.5 + 0.5 * songs[n].liked + 0.4 * dice.roll())).collect();
    let mut new: Vec<(usize, f32)> = pool.iter().filter(|&&n| songs[n].new).map(|&n| (n, 0.6 + 0.4 * dice.roll())).collect();
    played.sort_by(|a, b| b.1.total_cmp(&a.1));
    new.sort_by(|a, b| b.1.total_cmp(&a.1));
    // A third new, each side filling in for the other when short; a few
    // spare on each, so the order can choose.
    let want_new = (length / 3).min(new.len()).max(length.saturating_sub(played.len()).min(new.len()));
    let want_played = length.saturating_sub(want_new).min(played.len());
    let spare = |want: usize| want + want / 3 + 1;
    played.truncate(spare(want_played));
    new.truncate(spare(want_new));
    played.extend(new);
    played.sort_by(|a, b| b.1.total_cmp(&a.1));
    played
}

/// Songs of one artist a mix of these candidates may have: enough that a
/// scene of few artists still fills, never a mix of one artist.
fn most_per_artist(songs: &[Song], candidates: &[(usize, f32)]) -> usize {
    let artists: HashSet<&str> = candidates.iter().map(|(n, _)| songs[*n].artist.as_str()).collect();
    (LENGTH / artists.len().max(1) + 1).clamp(2, 5)
}

/// Gives each mix a number: the last day's number of the mix most like it
/// (its scene's artists, its mood), else the lowest free.
fn number(mixes: &mut [(Mix, &Pool, f32)], previous: &[Mix]) {
    let mut used: HashSet<String> = HashSet::new();
    let overlap = |a: &[String], b: &[String]| {
        let shared = a.iter().filter(|x| b.contains(x)).count();
        shared as f32 / (a.len() + b.len() - shared).max(1) as f32
    };
    // Best matches first, so a close match isn't taken by a looser one.
    let mut pairs: Vec<(usize, &Mix, f32)> = Vec::new();
    for (i, (mix, ..)) in mixes.iter().enumerate() {
        for old in previous.iter().filter(|m| m.label() != "radio") {
            let score = overlap(&mix.artists, &old.artists) + if old.word == mix.word { 0.2 } else { 0.0 };
            if overlap(&mix.artists, &old.artists) >= 0.3 {
                pairs.push((i, old, score));
            }
        }
    }
    pairs.sort_by(|a, b| b.2.total_cmp(&a.2));
    for (i, old, _) in pairs {
        if mixes[i].0.id.is_empty() && !used.contains(old.label()) {
            used.insert(old.label().to_string());
            mixes[i].0.id = old.id.clone();
        }
    }
    for (mix, ..) in mixes.iter_mut().filter(|(m, ..)| m.id.is_empty()) {
        let free = (1..=MOST_MIXES).map(|n| format!("{n:02}")).find(|l| !used.contains(l)).unwrap_or_else(|| "05".into());
        used.insert(free.clone());
        mix.id = format!("{PREFIX}{free}");
    }
}

/// Tonearm Radio: a stretch of each scene in turn, each scene the one most
/// like the last, each stretch starting with the song that best follows
/// the last stretch. Songs in today's themed mixes are left for them while
/// there are others. With the first artist of each scene, for its cover.
fn radio(songs: &[Song], pools: &[Pool], day: &str, rested: &HashSet<String>, mixes: &[(Mix, &Pool, f32)]) -> Option<(Mix, Vec<String>)> {
    let in_mixes: HashSet<&str> = mixes.iter().flat_map(|(m, ..)| m.songs.iter().filter_map(|s| s.video_id.as_deref())).collect();
    let open: Vec<(usize, Vec<usize>)> = pools
        .iter()
        .enumerate()
        .map(|(p, pool)| {
            let open = rest(songs, &pool.songs, rested);
            let spare: Vec<usize> =
                open.iter().copied().filter(|&n| !songs[n].item.video_id.as_deref().is_some_and(|id| in_mixes.contains(id))).collect();
            (p, if spare.len() >= 3 { spare } else { open })
        })
        .filter(|(_, o)| o.len() >= 3)
        .collect();
    if open.is_empty() {
        return None;
    }
    // The scenes in turn: the biggest, then each the most like the last.
    let mut order = vec![0usize];
    while order.len() < open.len().min(6) {
        let last = pools[open[*order.last()?].0].scene;
        let next = (0..open.len())
            .filter(|i| !order.contains(i))
            .max_by(|&a, &b| {
                let like = |i: usize| dj_scenes::cosine(&last.tags, &pools[open[i].0].scene.tags);
                like(a).total_cmp(&like(b))
            })?;
        order.push(next);
    }
    let each = RADIO_LENGTH.div_ceil(order.len()).max(3);
    let mut dice = Dice::new(day, "radio");
    let mut all: Vec<usize> = Vec::new();
    let mut firsts = Vec::new();
    for &i in &order {
        let pool = &open[i].1;
        let candidates = pick(songs, pool, each, &mut dice);
        let most = most_per_artist(songs, &candidates).min(3);
        let after = all.last().copied();
        let stretch = chain(songs, &candidates, Shape::Level, each.min(RADIO_LENGTH - all.len()), most, &mut dice, after);
        all.extend(stretch.into_iter().filter(|n| !all.contains(n)).collect::<Vec<_>>());
        if let Some(first) = pools[open[i].0].scene.artists.first() {
            firsts.push(first.clone());
        }
        if all.len() >= RADIO_LENGTH {
            break;
        }
    }
    (all.len() >= FEWEST).then(|| {
        (
            Mix {
                id: format!("{PREFIX}radio"),
                title: "Tonearm Radio".into(),
                about: "Everything you play, drifting from scene to scene through songs that bridge them.".into(),
                songs: all.iter().map(|&n| songs[n].item.clone()).collect(),
                scene: "Everything".into(),
                artists: Vec::new(),
                word: String::new(),
                look: look("radio", &[], dj_scenes::RADIO_PALETTE),
            },
            firsts,
        )
    })
}

/// Puts the `candidates` (song, score) in an order that mixes: each next
/// song the one that best follows the last, by tempo, key and energy, of
/// those scored best. `shape` says how the energy runs. At most `length`
/// songs, and `most` by one artist. `after`, a song already played, is
/// followed by the first; otherwise the best scored starts.
fn chain(songs: &[Song], candidates: &[(usize, f32)], shape: Shape, length: usize, most: usize, dice: &mut Dice, after: Option<usize>) -> Vec<usize> {
    linked_chain(songs, candidates, shape, length, most, dice, after, &HashMap::new())
}

/// As `chain`, with each song in `links` followed by the one it leads to.
#[allow(clippy::too_many_arguments)]
fn linked_chain(
    songs: &[Song],
    candidates: &[(usize, f32)],
    shape: Shape,
    length: usize,
    most: usize,
    dice: &mut Dice,
    after: Option<usize>,
    links: &HashMap<usize, usize>,
) -> Vec<usize> {
    let led_to: HashSet<usize> = links.values().copied().collect();
    let length = length.min(candidates.len());
    let mut order: Vec<usize> = Vec::new();
    let mut placed = vec![false; songs.len()];
    let mut per_artist: HashMap<&str, usize> = HashMap::new();
    // Full analyses, read as the planner needs them.
    let mut ready: HashMap<usize, Option<Ready>> = HashMap::new();
    if after.is_none() {
        let first = match shape {
            // A build starts from the calmest of the ten best.
            Shape::Build => candidates.iter().take(10).min_by(|a, b| songs[a.0].energy.total_cmp(&songs[b.0].energy)),
            Shape::Level => candidates.first(),
        };
        let Some(&(first, _)) = first else { return order };
        order.push(first);
        placed[first] = true;
        per_artist.insert(songs[first].artist.as_str(), 1);
    }
    while order.len() < length {
        let Some(last_n) = order.last().copied().or(after) else { break };
        if let Some(&next) = links.get(&last_n).filter(|n| !placed[**n]) {
            *per_artist.entry(songs[next].artist.as_str()).or_insert(0) += 1;
            order.push(next);
            placed[next] = true;
            continue;
        }
        let last = &songs[last_n];
        let at = order.len() as f32 / (length - 1).max(1) as f32;
        let mut costs: Vec<(usize, f32)> = candidates
            .iter()
            .filter(|(n, _)| !placed[*n] && Some(*n) != after && !led_to.contains(n))
            .filter(|(n, _)| per_artist.get(songs[*n].artist.as_str()).copied().unwrap_or(0) < most)
            .map(|&(n, score)| {
                let song = &songs[n];
                let energy = match shape {
                    Shape::Build => {
                        // Where the build has got to: up through most of
                        // the mix, then easing off.
                        let target = if at < 0.8 { 0.2 + 0.75 * at / 0.8 } else { 0.95 - 1.25 * (at - 0.8) };
                        let drop = if at < 0.8 && song.energy < last.energy - 0.12 { 2.0 } else { 0.0 };
                        (song.energy - target).abs() * 5.0 + drop
                    }
                    Shape::Level => (song.energy - last.energy).abs() * 1.5,
                };
                let cost = follows(last, song) + energy - score + 0.2 * dice.roll();
                (n, cost)
            })
            .collect();
        costs.sort_by(|a, b| a.1.total_cmp(&b.1));
        // The few best by the summary are tried with the mixer's own
        // planner: a pair it cannot beat match where they meet would mix
        // as a plain fade, so it goes down the list.
        let tried = costs.len().min(PLANNED);
        for i in costs[..tried].iter().map(|c| c.0).chain([last_n]) {
            ready.entry(i).or_insert_with(|| {
                songs[i].item.video_id.as_deref().and_then(library::analysis).map(|a| Ready::new(&a))
            });
        }
        for (n, cost) in &mut costs[..tried] {
            if verified(last, &songs[*n]) {
                *cost -= VERIFIED;
            }
        }
        if let Some(out) = &ready[&last_n] {
            std::thread::scope(|scope| {
                for (n, cost) in &mut costs[..tried] {
                    let Some(inn) = &ready[n] else { continue };
                    scope.spawn(move || {
                        if !out.matches(inn) {
                            *cost += 2.5;
                        }
                    });
                }
            });
        }
        let Some(&(next, _)) = costs.iter().min_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        *per_artist.entry(songs[next].artist.as_str()).or_insert(0) += 1;
        order.push(next);
        placed[next] = true;
    }
    order
}

/// What a mix made by hand takes off a pair's cost.
const VERIFIED: f32 = 1.6;

/// Whether the mix from one song into another was made by hand: yours, or
/// the library's.
fn verified(from: &Song, to: &Song) -> bool {
    matches!((&from.item.video_id, &to.item.video_id), (Some(a), Some(b)) if library::has_made_mix(a, b))
}

/// Which song leads to which, of the `pairs` with a mix made by hand: each
/// song in one pair either way, the pairs listed first winning, never round
/// in a ring, and none leading to `first`, which starts the list.
fn links(pairs: &[(usize, usize)], first: Option<usize>) -> HashMap<usize, usize> {
    let mut links = HashMap::new();
    let mut led_to: HashSet<usize> = first.into_iter().collect();
    for &(from, to) in pairs {
        if links.contains_key(&from) || led_to.contains(&to) {
            continue;
        }
        let mut end = to;
        while let Some(&next) = links.get(&end) {
            end = next;
        }
        if end != from {
            links.insert(from, to);
            led_to.insert(to);
        }
    }
    links
}

/// The places of `items` in an order that mixes, starting with the first, or
/// with `rising` the calmest of them, building up; and the places of those
/// with no known beat, which can't be placed. Songs with a mix made by hand
/// between them, verified ones above all, are kept together to play it.
/// Waits for the correction library's mixes.
pub fn order_places(items: &[Item], rising: bool) -> (Vec<usize>, Vec<usize>) {
    let ids: Vec<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
    let feels = library::feels(&ids);
    let feel_of = |i: &Item| i.video_id.as_ref().and_then(|id| feels.get(id)).filter(|f| f.bpm > 0.0).copied();
    // Each known song with its place in `items`, in the same order as `all`.
    let (mut known, mut unknown) = (Vec::new(), Vec::new());
    let mut found = Vec::new();
    for (place, item) in items.iter().enumerate() {
        match feel_of(item) {
            Some(feel) => {
                known.push(place);
                found.push((item.clone(), feel, 0.0, history::fold(&first_artist(item).0), false));
            }
            None => unknown.push(place),
        }
    }
    let all = compared(found);
    let mut candidates: Vec<(usize, f32)> = (0..all.len()).map(|n| (n, 0.0)).collect();
    if rising {
        // `chain` starts from the calmest of the first few.
        candidates.sort_by(|a, b| all[a.0].energy.total_cmp(&all[b.0].energy));
    }
    let shape = if rising { Shape::Build } else { Shape::Level };
    crate::mix_library::fetch_new(&ids);
    let mut place_of: HashMap<&str, usize> = HashMap::new();
    for (n, song) in all.iter().enumerate() {
        place_of.entry(song.item.video_id.as_deref().unwrap_or_default()).or_insert(n);
    }
    let pairs: Vec<(usize, usize)> = library::made_mixes(&ids)
        .iter()
        .filter_map(|(from, to)| Some((*place_of.get(from.as_str())?, *place_of.get(to.as_str())?)))
        .collect();
    let links = links(&pairs, (!rising).then_some(0));
    let order = linked_chain(&all, &candidates, shape, usize::MAX, usize::MAX, &mut Dice::new("order", "mix"), None, &links);
    (order.into_iter().map(|n| known[n]).collect(), unknown)
}

/// All of `items` in an order that mixes, as `order_places` puts them, then
/// the ones with no known beat.
pub fn order_to_mix(items: Vec<Item>, rising: bool) -> (Vec<Item>, Vec<Item>) {
    let (order, unknown) = order_places(&items, rising);
    let pick = |places: Vec<usize>| places.into_iter().map(|n| items[n].clone()).collect();
    (pick(order), pick(unknown))
}

/// The best by the summary at each step that the planner checks.
const PLANNED: usize = 6;

/// How badly `song` follows `last` in a mix, 0 for a perfect pair: their
/// tempos, keys, how they sound, their drums, and how the end of `last`
/// meets the start of `song`.
fn follows(last: &Song, song: &Song) -> f32 {
    let s = stretch(last.feel.bpm, song.feel.bpm);
    let tempo = if s <= MOST_STRETCH { s / MOST_STRETCH } else { 3.0 + s * 10.0 };
    let distance = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt();
    let sound = distance(&last.feel.sound, &song.feel.sound) * 4.0;
    let meeting = distance(&last.feel.outro, &song.feel.intro) * 3.0;
    let drums = (last.feel.drums - song.feel.drums).abs() * 2.5;
    let same_artist = if song.artist == last.artist { 3.0 } else { 0.0 };
    tempo + key_distance(last, song) + sound + meeting + drums + same_artist
}

// ------------------------------------------------------------------ the day

/// The UTC date, as the account keeps the day's mixes by: new mixes come
/// at the same moment on every device, wherever it is.
fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// Seconds until the next mixes, at midnight UTC.
pub fn seconds_to_next() -> u64 {
    (next_midnight() - chrono::Utc::now()).num_seconds().max(0) as u64
}

fn next_midnight() -> chrono::DateTime<chrono::Utc> {
    let today = chrono::Utc::now().date_naive();
    (today + chrono::Days::new(1)).and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()
}

/// Whether there are mixes today. With too little listening to make any,
/// Home's card says so instead of counting down to more.
pub fn any_made() -> bool {
    !current().is_empty()
}

/// The making's last line and, under it, the strip's two, with no mixes.
pub const NONE_MADE: ((&str, &str), (&str, &str)) =
    (("Not yet…", "play more songs to get your mixes"), ("Your mixes come here", "Play more songs to get them"));

/// When the next mixes come, in words for the strip: "today at 10 am",
/// "tomorrow" or "tomorrow at 10:30 am", by the local clock.
pub fn next_in_words() -> String {
    use chrono::{Local, Timelike};
    let at = next_midnight().with_timezone(&Local);
    let (h, m) = (at.hour(), at.minute());
    let half = if h < 12 { "am" } else { "pm" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let time = match (h, m) {
        (0, 0) => String::new(),
        (_, 0) => format!(" at {h12} {half}"),
        _ => format!(" at {h12}:{m:02} {half}"),
    };
    if at.date_naive() == Local::now().date_naive() { format!("today{time}") } else { format!("tomorrow{time}") }
}

/// The mixes in use, and their day.
static MIXES: Mutex<Option<(String, Vec<Mix>)>> = Mutex::new(None);

fn mix_json(m: &Mix) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "about": m.about,
        "scene": m.scene,
        "artists": m.artists,
        "word": m.word,
        "look": { "photos": m.look.photos, "deep": m.look.deep, "mid": m.look.mid, "light": m.look.light },
        "songs": m.songs.iter().map(Item::to_json).collect::<Vec<_>>(),
    })
}

fn mix_from(v: &Value) -> Option<Mix> {
    let id = v["id"].as_str()?;
    let label = id.strip_prefix(PREFIX)?;
    // The mood mixes of before have no look: they are dropped.
    let l = &v["look"];
    l.is_object().then_some(())?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let songs: Vec<Item> = v["songs"].as_array()?.iter().map(Item::from_json).filter(|i| i.video_id.is_some()).collect();
    (!songs.is_empty()).then(|| Mix {
        id: id.into(),
        title: text(&v["title"]),
        about: text(&v["about"]),
        scene: text(&v["scene"]),
        artists: v["artists"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)).collect(),
        word: text(&v["word"]),
        look: Look {
            label: label.into(),
            photos: l["photos"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect(),
            deep: text(&l["deep"]),
            mid: text(&l["mid"]),
            light: text(&l["light"]),
        },
        songs,
    })
}

fn to_text(mixes: &[Mix]) -> String {
    json!({ "mixes": mixes.iter().map(mix_json).collect::<Vec<_>>() }).to_string()
}

fn from_text(text: &str) -> Vec<Mix> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["mixes"].as_array().map(|a| a.iter().filter_map(mix_from).collect()))
        .unwrap_or_default()
}

/// Keeps `mixes` as the ones in use, in memory and on disk, and their songs
/// as resting.
fn keep(day: &str, mixes: Vec<Mix>) -> Vec<Mix> {
    crate::store::save_soon(FILE, &json!({ "day": day, "data": to_text(&mixes) }).to_string());
    *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = Some((day.to_string(), mixes.clone()));
    rest_songs(day, &mixes);
    mixes
}

/// The mixes kept on disk, and their day.
fn kept() -> Option<(String, Vec<Mix>)> {
    let v: Value = serde_json::from_str(&crate::store::load(FILE)?).ok()?;
    Some((v["day"].as_str()?.to_string(), from_text(v["data"].as_str()?)))
}

/// Days from one "2026-12-03" to another; None if either is not a date.
fn days_between(from: &str, to: &str) -> Option<i64> {
    let date = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    Some((date(to)? - date(from)?).num_days())
}

/// The songs of each recent day's mixes, by day.
fn rested_days() -> HashMap<String, Vec<String>> {
    let v: Value = crate::store::load(RESTED_FILE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(d, ids)| (d.clone(), ids.as_array().into_iter().flatten().filter_map(|i| i.as_str().map(str::to_string)).collect()))
        .collect()
}

/// Notes the songs of a day's mixes, forgetting days older than the rest.
fn rest_songs(day: &str, mixes: &[Mix]) {
    let mut days = rested_days();
    days.insert(day.into(), mixes.iter().flat_map(|m| m.songs.iter().filter_map(|s| s.video_id.clone())).collect());
    days.retain(|d, _| days_between(d, day).is_some_and(|n| (0..=REST_DAYS).contains(&n)));
    crate::store::save_soon(RESTED_FILE, &json!(days).to_string());
}

/// The songs resting on `day`: those of the mixes of the days before it.
fn resting(day: &str) -> HashSet<String> {
    rested_days()
        .into_iter()
        .filter(|(d, _)| days_between(d, day).is_some_and(|n| (1..=REST_DAYS).contains(&n)))
        .flat_map(|(_, ids)| ids)
        .collect()
}

/// The account's mixes and their day. None signed out, offline, or before
/// any device made any.
fn account_mixes(token: &str) -> Option<(String, Vec<Mix>)> {
    let answer = crate::account::call("GET", "/v1/dj", Some(token), None).ok()?;
    Some((answer["day"].as_str()?.to_string(), from_text(answer["data"].as_str()?)))
}

/// Today's mixes, with their covers drawn: kept for the day, or the
/// account's for today. Otherwise starts making them in the background and
/// gives the last mixes there were meanwhile; `making` says how it's going,
/// and `is_new_day` stays true until they're made. Blocks for a moment
/// (the account is asked): run it off the UI thread.
pub fn mixes(client: &Client) -> Vec<Mix> {
    let mixes = todays(client);
    crate::dj_cover::draw_all(&mixes.iter().map(|m| m.look.clone()).collect::<Vec<_>>());
    mixes
}

/// For testing the card shown while they're made: the next `mixes` makes
/// today's again, whatever is kept. Sent to the account, they replace its
/// day's only if those are an older Tonearm's.
pub fn remake() {
    REMAKE.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::dj_cover::redraw();
}

static REMAKE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn todays(client: &Client) -> Vec<Mix> {
    let day = today();
    if REMAKE.swap(false, std::sync::atomic::Ordering::Relaxed) {
        let last = current();
        *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = None;
        start_making(client, day, last.clone(), true);
        return last;
    }
    // Another device is making them: the last there were meanwhile.
    if REMOTE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return current();
    }
    if let Some((d, mixes)) = MIXES.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if d == day && !mixes.is_empty() {
            return mixes;
        }
    }
    let token = crate::account::token();
    let on_disk = kept();
    // Made before signing in, today's are only kept if the account has none.
    if let Some((d, mixes)) = on_disk.as_ref().filter(|(d, m)| *d == day && !m.is_empty() && token.is_none()) {
        return keep(d, mixes.clone());
    }
    let from_account = token.as_deref().and_then(account_mixes);
    if let Some((d, mixes)) = from_account.as_ref().filter(|(d, m)| *d == day && !m.is_empty()) {
        return keep(d, mixes.clone());
    }
    // The account's today are ones this can't read, made by an older
    // Tonearm: the ones made here today, rather than making them again at
    // every start.
    let unreadable = from_account.as_ref().is_some_and(|(d, m)| *d == day && m.is_empty());
    if let Some((d, mixes)) = on_disk.as_ref().filter(|(d, m)| unreadable && *d == day && !m.is_empty()) {
        // Sent to the account, they take the older Tonearm's place, so
        // the other devices show these too.
        let (day, sent) = (d.clone(), mixes.clone());
        let _ = std::thread::Builder::new().name("tonearm dj send".into()).spawn(move || finish(&day, sent, false));
        return keep(d, mixes.clone());
    }
    let last = from_account.or(on_disk).filter(|(_, m)| !m.is_empty());
    start_making(client, day, last.as_ref().map(|(_, m)| m.clone()).unwrap_or_default(), false);
    // Meanwhile, the last there were.
    last.map(|(_, m)| m).unwrap_or_default()
}

/// Makes today's mixes on a thread of its own, once at a time, sends them
/// to the account and keeps what it answers. Made `again`, they replace
/// the account's day's for every device.
fn start_making(client: &Client, day: String, previous: Vec<Mix>, again: bool) {
    {
        let mut making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        if making.is_some() {
            return;
        }
        *making = Some(Making::begun());
    }
    let client = client.clone();
    let _ = std::thread::Builder::new().name("tonearm dj".into()).spawn(move || {
        let made = make(&client, &day, &previous, &resting(&day));
        finish(&day, made, again);
        // The mixes kept, perhaps another device's: their covers.
        let mixes = current();
        part(Part::Covers, mixes.len());
        crate::dj_cover::draw_counting(&mixes.iter().map(|m| m.look.clone()).collect::<Vec<_>>(), done);
        *MAKING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    });
}

/// Keeps the mixes just made, as the account's if signed in: the account
/// answers with the mixes it keeps for today, these or another device's
/// sent first, unless these were made `again`. With nothing made, the day
/// passes with the last mixes.
fn finish(day: &str, made: Vec<Mix>, again: bool) {
    if made.is_empty() {
        // Nothing to make them from yet: the last there were, today's, so
        // making isn't tried again until tomorrow.
        let last = current();
        keep(day, last);
        return;
    }
    let Some(token) = crate::account::token() else {
        keep(day, made);
        return;
    };
    let mut data: Value = serde_json::from_str(&to_text(&made)).unwrap_or_default();
    data["maker"] = json!(crate::account::device_kind());
    let body = json!({ "day": day, "data": data.to_string(), "remake": again });
    match crate::account::call("PUT", "/v1/dj", Some(&token), Some(body)) {
        Ok(answer) => {
            let kept = answer["data"].as_str().map(from_text).filter(|m| !m.is_empty());
            let day = answer["day"].as_str().unwrap_or(day).to_string();
            keep(&day, kept.unwrap_or(made));
        }
        // Offline: these, for now. Not kept on disk as the account's, so
        // the next Home asks the account again.
        Err(_) => *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = Some((String::new(), made)),
    }
}

/// Whether the mixes in use are not today's, so `mixes` would make or
/// fetch new ones. Asks no one: cheap enough for a timer.
pub fn is_new_day() -> bool {
    let day = today();
    let current = MIXES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(d, _)| d.clone());
    match current {
        Some(d) => d != day,
        None => kept().is_none_or(|(d, _)| d != day),
    }
}

/// The mixes `mixes` gave last, without asking anyone.
fn current() -> Vec<Mix> {
    if let Some((_, mixes)) = MIXES.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if !mixes.is_empty() {
            return mixes;
        }
    }
    kept().map(|(_, m)| m).unwrap_or_default()
}

/// Today here, the day of the mixes kept here, and the account's, with
/// how many mixes each holds, for `--probe dj-days`.
pub fn days() -> Vec<String> {
    let mut lines = vec![format!("today {}", today())];
    match kept() {
        Some((d, m)) => lines.push(format!("kept {d} ({} mixes)", m.len())),
        None => lines.push("kept none".into()),
    }
    match crate::account::token() {
        Some(token) => match crate::account::call("GET", "/v1/dj", Some(&token), None) {
            Ok(answer) => {
                let text = answer["data"].as_str().unwrap_or_default();
                lines.push(format!("account {} ({} mixes)", answer["day"].as_str().unwrap_or("none"), from_text(text).len()));
                let data: Value = serde_json::from_str(text).unwrap_or_default();
                let first = &data["mixes"][0];
                let keys: Vec<&String> = first.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                lines.push(format!("  made by {}, first {} with {keys:?}", data["maker"], first["id"]));
            }
            Err(e) => lines.push(format!("account error: {e}")),
        },
        None => lines.push("signed out".into()),
    }
    lines
}

/// The mixes this device would make today, each song with its tempo, key
/// and energy, and the scenes, for `--probe dj`. Sends nothing and keeps
/// nothing. Blocks for a while.
pub fn preview(client: &Client) -> Vec<String> {
    let history = History::load();
    let day = today();
    SKIPPED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let made = make(client, &day, &kept().map(|(_, m)| m).unwrap_or_default(), &resting(&day));
    let known = dj_scenes::known();
    let mut lines: Vec<String> = SKIPPED.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    for mix in &made {
        lines.push(format!("== {} {} ({} songs) [{}]", mix.label(), mix.title, mix.songs.len(), mix.artists.join(", ")));
        lines.push(format!("   photos {}  colours {} {} {}", mix.look.photos.len(), mix.look.deep, mix.look.mid, mix.look.light));
        let ids: Vec<String> = mix.songs.iter().filter_map(|s| s.video_id.clone()).collect();
        let feels = library::feels(&ids);
        let played: HashSet<String> = history.songs_since(DAYS).into_iter().filter_map(|i| i.video_id).collect();
        for item in &mix.songs {
            let Some(feel) = item.video_id.as_ref().and_then(|id| feels.get(id)) else { continue };
            let artist = first_artist(item).0;
            let tags: Vec<&str> = known.get(&history::fold(&artist)).map(|a| a.tags.iter().take(3).map(|(t, _)| t.as_str()).collect()).unwrap_or_default();
            let new = if item.video_id.as_ref().is_some_and(|id| played.contains(id)) { "   " } else { "new" };
            lines.push(format!("  {new} {:>5.1} bpm  {} - {}  ({})", feel.bpm, item.title, artist, tags.join(", ")));
        }
    }
    lines
}

// -------------------------------------------------------------------- pages

/// Whether `id` is one of Tonearm Mixes. They always play mixed.
pub fn is_dj(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// The playlists with mix mode on, as `library::mixed_playlists`, and
/// Tonearm Mixes, which always mix. Kept apart from the library's so
/// they are never sent to the account as settings.
pub fn mixed_playlists() -> HashSet<String> {
    let mut all = library::mixed_playlists();
    all.extend((1..=MOST_MIXES).map(|n| format!("{PREFIX}{n:02}")));
    all.insert(format!("{PREFIX}radio"));
    all.insert(live::ID.into());
    all
}

/// Whether a playlist mixes as it plays: mix mode on, or a Tonearm mix.
pub fn is_mixed(id: &str) -> bool {
    is_dj(id) || library::is_mixed(id)
}

/// A playlist's line under its name once it mixes, as Spotify words a
/// mixed playlist: "Playlist • Eli" becomes "Mixed playlist • Eli". None
/// for anything that isn't a playlist with mix mode on, so every list,
/// the library and the side menu can say it the same way.
pub fn mixed_subtitle(item: &crate::innertube::model::Item) -> Option<String> {
    if item.video_id.is_some() {
        return None;
    }
    let id = item.browse_id.as_deref().or(item.playlist_id.as_deref())?;
    let playlist = item.kind == crate::innertube::model::Kind::Playlist
        || id.starts_with("VL")
        || id.starts_with(crate::spotify::PREFIX)
        || is_dj(id);
    if !playlist || !is_mixed(id) {
        return None;
    }
    let line = item.subtitle.trim();
    if line.starts_with("Mixed playlist") {
        return Some(line.to_string());
    }
    Some(match line.strip_prefix("Playlist") {
        Some(rest) => format!("Mixed playlist{rest}"),
        None if line.is_empty() => "Mixed playlist".to_string(),
        None => format!("Mixed playlist • {line}"),
    })
}

/// "Wisp, beabadoobee, Clairo and more": the mix's first artists.
fn artists(mix: &Mix) -> String {
    let mut names: Vec<String> = Vec::new();
    for song in &mix.songs {
        let name = first_artist(song).0;
        if !name.is_empty() && !names.iter().any(|n| history::fold(n) == history::fold(&name)) {
            names.push(name);
        }
        if names.len() == 3 {
            break;
        }
    }
    match names.len() {
        0 => mix.about.clone(),
        _ => format!("{} and more", names.join(", ")),
    }
}

/// The cover with no photos, on the site, for Cast and Discord.
pub fn still(mix: &Mix) -> String {
    mix.look.still()
}

/// The line the page writes above a mix's title: "TONEARM MIX • BEDROOM
/// POP", or "TONEARM • EVERYTHING" for Tonearm Radio. None for a page
/// that isn't a mix of today's.
pub fn eyebrow(id: &str) -> Option<String> {
    current().into_iter().find(|m| m.id == id).map(|m| eyebrow_of(&m))
}

fn eyebrow_of(mix: &Mix) -> String {
    let brand = if mix.label() == "radio" { "TONEARM" } else { "TONEARM MIX" };
    format!("{brand} • {}", mix.scene.to_uppercase())
}

/// A mix's cover and artists today, for a card of it kept from another
/// day: the cover with no photos, and no artists, when there is none.
pub fn card(id: &str) -> (String, Option<String>) {
    if id == MAKING_ID {
        return (format!("{}radio.png", crate::dj_cover::STILL), None);
    }
    if id == live::ID {
        return (crate::dj_cover::live(), Some(live::card().subtitle));
    }
    match current().iter().find(|m| m.id == id) {
        Some(mix) => (mix.look.cover(), Some(artists(mix))),
        None => (format!("{}{}.png", crate::dj_cover::STILL, id.strip_prefix(PREFIX).unwrap_or(id)), None),
    }
}

/// Scenes left without a mix in the last making, and why, for the preview.
static SKIPPED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn skipped(pool: &Pool, songs: usize, artists: usize) {
    let name = dj_scenes::sound(pool.scene).unwrap_or_else(|| pool.scene.artists.join(", "));
    SKIPPED.lock().unwrap_or_else(|e| e.into_inner()).push(format!("-- no mix: {name}: {songs} songs, {artists} artists"));
}

/// The Home shelf of the day's mixes, always led by Tonearm Mixes' card:
/// while today's are being made, saying what it's up to (subtitle
/// [`MAKING_SUBTITLE`]), otherwise the strip counting down to the next.
/// Then Tonearm DJ's, before the mixes.
pub fn shelf(mixes: &[Mix]) -> Option<Shelf> {
    let line = making();
    let mut items: Vec<Item> = vec![Item {
        kind: crate::innertube::model::Kind::Playlist,
        subtitle: if line.is_some() { MAKING_SUBTITLE } else { "Next mixes" }.into(),
        title: line.unwrap_or_default(),
        thumb: format!("{}radio.png", crate::dj_cover::STILL),
        browse_id: Some(MAKING_ID.into()),
        ..Item::default()
    }];
    items.push(live::card());
    items.extend(mixes.iter().map(|mix| Item {
        kind: crate::innertube::model::Kind::Playlist,
        title: mix.title.clone(),
        subtitle: artists(mix),
        thumb: mix.look.cover(),
        browse_id: Some(mix.id.clone()),
        ..Item::default()
    }));
    (!items.is_empty()).then(|| Shelf { title: TITLE.into(), carousel: true, items, ..Shelf::default() })
}

/// A mix's page: its songs, in the order they mix.
pub fn page(id: &str) -> Result<Page, String> {
    if id == MAKING_ID {
        let line = making().unwrap_or_else(|| "Today's mixes are ready.".into());
        return Err(format!("{line} They'll be on Home in a few minutes."));
    }
    if id == live::ID {
        return Err(format!("{} picks as it plays, so there's no list to open", live::NAME));
    }
    let mix = current()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("Today's Tonearm Mixes have changed. Open them again from Home.")?;
    let count = mix.songs.len();
    let header = Header {
        kind: PageKind::Playlist,
        label: TITLE.into(),
        title: mix.title.clone(),
        byline: TITLE.into(),
        meta: format!("{count} songs • New every day"),
        about: format!("{} Each song mixes into the next at a tempo and in a key that match.", mix.about),
        thumb: mix.look.cover(),
        playlist_id: Some(mix.id.clone()),
        dj: Some(crate::innertube::model::DjHeader {
            eyebrow: eyebrow_of(&mix),
            number: if mix.label() == "radio" { "Radio".into() } else { mix.label().into() },
            strips: mix.look.strips(),
            deep: mix.look.deep.clone(),
        }),
        ..Header::default()
    };
    let shelf = Shelf { items: mix.songs, ..Shelf::default() };
    Ok(Page { title: mix.title, shelves: vec![shelf], header: Some(header), ..Page::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn song(n: usize, bpm: f32, key: u8, energy: f32, artist: &str) -> Song {
        Song {
            item: Item { title: format!("Song {n}"), video_id: Some(format!("v{n}")), ..Item::default() },
            feel: Feel { bpm, steady: true, key: Some(key), key_confidence: 0.8, length: 200.0, fullness: energy, sound: [0.5; 6], intro: [0.5; 3], outro: [0.5; 3], drums: 0.5 },
            energy,
            liked: 0.5,
            artist: artist.into(),
            new: n % 3 == 0,
            known: 0.0,
        }
    }

    fn scene(artists: &[&str]) -> Scene {
        Scene { artists: artists.iter().map(|a| a.to_string()).collect(), tags: vec![("bedroom pop".into(), 1.0)], weight: 1.0 }
    }

    #[test]
    fn days_between_dates() {
        assert_eq!(days_between("2026-11-30", "2026-12-03"), Some(3));
        assert_eq!(days_between("2026-12-03", "2026-12-03"), Some(0));
        assert_eq!(days_between("", "2026-12-03"), None);
    }

    #[test]
    fn versions_and_edits_are_caught() {
        assert_eq!(base_title("No One Noticed (Extended English)"), base_title("No One Noticed"));
        assert_eq!(base_title("Gypsy Woman - Basement Boy Mix"), "gypsy woman");
        assert!(is_edit("TIKI TIKI FUNK (SUPER SLOWED)"));
        assert!(!is_edit("Everlong"));
        assert!(is_version("Sofia (Live at Electric Lady)"));
        assert!(!is_version("Bags"));
    }

    #[test]
    fn stretch_allows_half_and_double_time() {
        assert!(stretch(120.0, 122.0) < 0.02);
        assert!(stretch(87.0, 174.0) < 0.001);
        assert!(stretch(100.0, 120.0) > MOST_STRETCH);
    }

    #[test]
    fn camelot_neighbours_are_near() {
        // C major (8B), G major (9B), A minor (8A), F# major (2B).
        let (c, g, am, fs) = (song(0, 120.0, 0, 0.5, "a"), song(1, 120.0, 7, 0.5, "b"), song(2, 120.0, 21, 0.5, "c"), song(3, 120.0, 6, 0.5, "d"));
        assert_eq!(key_distance(&c, &c), 0.0);
        assert!(key_distance(&c, &g) < 0.5);
        assert!(key_distance(&c, &am) < 0.5);
        assert!(key_distance(&c, &fs) > 1.0);
    }

    #[test]
    fn a_chain_keeps_tempos_together() {
        let songs: Vec<Song> = (0..20).map(|n| song(n, if n % 2 == 0 { 100.0 } else { 140.0 }, 0, 0.5, &format!("artist {n}"))).collect();
        let candidates: Vec<(usize, f32)> = (0..20).map(|n| (n, 0.5)).collect();
        let order = chain(&songs, &candidates, Shape::Level, LENGTH, 2, &mut Dice::new("2026-12-03", "x"), None);
        assert_eq!(order.len(), 20);
        let jumps = order.windows(2).filter(|w| stretch(songs[w[0]].feel.bpm, songs[w[1]].feel.bpm) > MOST_STRETCH).count();
        assert_eq!(jumps, 1);
    }

    #[test]
    fn songs_with_a_made_mix_stay_together() {
        // Pairs whose tempos would never put them side by side.
        let songs: Vec<Song> = (0..20).map(|n| song(n, if n % 2 == 0 { 100.0 } else { 140.0 }, 0, 0.5, &format!("artist {n}"))).collect();
        let candidates: Vec<(usize, f32)> = (0..20).map(|n| (n, 0.5)).collect();
        let links = links(&[(4, 7), (7, 10), (3, 16)], Some(0));
        let order = linked_chain(&songs, &candidates, Shape::Level, usize::MAX, usize::MAX, &mut Dice::new("order", "mix"), None, &links);
        assert_eq!((order.len(), order[0]), (20, 0));
        assert_eq!(order.iter().collect::<HashSet<_>>().len(), 20);
        for (from, to) in [(4, 7), (7, 10), (3, 16)] {
            assert!(order.windows(2).any(|w| w == [from, to]), "{from} to {to}: {order:?}");
        }
    }

    #[test]
    fn links_keep_one_each_way_and_no_rings() {
        assert_eq!(links(&[(1, 2), (1, 3), (4, 2), (2, 3), (3, 1), (5, 0), (6, 6)], Some(0)), HashMap::from([(1, 2), (2, 3)]));
    }

    #[test]
    fn a_build_rises_then_eases_off() {
        let songs: Vec<Song> = (0..40).map(|n| song(n, 120.0, 0, n as f32 / 40.0, &format!("artist {n}"))).collect();
        let candidates: Vec<(usize, f32)> = (0..40).map(|n| (n, 0.5)).collect();
        let order = chain(&songs, &candidates, Shape::Build, LENGTH, 2, &mut Dice::new("d", "b"), None);
        let e = |share: f32| songs[order[(share * (order.len() - 1) as f32) as usize]].energy;
        assert!(e(0.0) < e(0.6));
        assert!(e(0.75) > e(1.0));
    }

    #[test]
    fn a_scene_makes_a_mix_and_two_when_big() {
        let songs: Vec<Song> = (0..160).map(|n| song(n, 100.0 + (n % 5) as f32, (n % 3) as u8, (n % 40) as f32 / 40.0, &format!("a{}", n % 12))).collect();
        let few = scene(&["a0", "a1"]);
        let small = scene(&["a0", "a1", "a2", "a3", "a4", "a5"]);
        let big = scene(&["a0", "a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "a10", "a11"]);
        // Two artists make no mix, however many songs they have.
        let pools = [Pool { scene: &few, songs: (0..160).filter(|n| n % 12 < 2).collect() }];
        assert!(themed(&songs, &pools, "2026-12-10", &HashSet::new()).is_empty());
        let pools = [Pool { scene: &small, songs: (0..160).filter(|n| n % 12 < 6).take(40).collect() }];
        let mixes = themed(&songs, &pools, "2026-12-10", &HashSet::new());
        assert_eq!(mixes.len(), 1);
        assert!(mixes[0].0.title.ends_with("Bedroom Pop"));
        let pools = [Pool { scene: &big, songs: (0..160).collect() }];
        let mixes = themed(&songs, &pools, "2026-12-10", &HashSet::new());
        assert_eq!(mixes.len(), 2);
        assert_ne!(mixes[0].0.word, mixes[1].0.word);
        for (mix, ..) in &mixes {
            assert!(mix.songs.len() >= FEWEST && mix.songs.len() <= LENGTH);
        }
    }

    #[test]
    fn gathering_only_ever_fills() {
        let at = |part, done, of| Making { part, at: Instant::now(), done, of }.gathered();
        let steps = [at(Part::Music, 0, 0), at(Part::Music, 3, 6), at(Part::Radios, 0, 8), at(Part::Radios, 4, 8), at(Part::Checking, 0, 0), at(Part::Checking, 9, 9)];
        assert!(steps[0] == 0.0 && steps[5] < 1.0, "{steps:?}");
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
    }

    #[test]
    fn gathered_songs_survive_text() {
        let song = |id: &str| Item { title: id.into(), video_id: Some(id.into()), artists: vec![("Wisp".into(), None)], ..Item::default() };
        let gathered = Gathered {
            at: 7,
            songs: vec![(song("a"), 2.5, "wisp".into(), None, 6.0), (song("b"), 0.0, "wisp".into(), Some(0), 0.0)],
            scenes: vec![scene(&["wisp"])],
            worth: vec![0],
            lacking: vec!["b".into()],
        };
        let back = Gathered::parse(&gathered.to_json()).unwrap();
        assert_eq!((back.at, &back.scenes, &back.worth, &back.lacking), (7, &gathered.scenes, &gathered.worth, &gathered.lacking));
        let rows = |g: &Gathered| g.songs.iter().map(|(i, w, a, s, k)| (i.video_id.clone(), i.artists.clone(), *w, a.clone(), *s, *k)).collect::<Vec<_>>();
        assert_eq!(rows(&back), rows(&gathered));
    }

    #[test]
    fn a_scene_keeps_its_number() {
        let s = scene(&["clairo", "faye webster"]);
        let pool = Pool { scene: &s, songs: Vec::new() };
        let mix = |id: &str, artists: &[&str]| Mix {
            id: id.into(),
            title: String::new(),
            about: String::new(),
            songs: Vec::new(),
            scene: String::new(),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            word: "Dreamy".into(),
            look: look("", &[], dj_scenes::RADIO_PALETTE),
        };
        let previous = [mix(&format!("{PREFIX}01"), &["don toliver"]), mix(&format!("{PREFIX}02"), &["clairo", "faye webster", "the marias"])];
        let mut mixes = vec![(mix("", &["clairo", "faye webster"]), &pool, 0.2), (mix("", &["wisp"]), &pool, 0.5)];
        number(&mut mixes, &previous);
        assert_eq!(mixes[0].0.label(), "02");
        assert_eq!(mixes[1].0.label(), "01");
    }

    #[test]
    fn mixes_survive_text() {
        let mix = Mix {
            id: format!("{PREFIX}01"),
            title: "Dreamy Bedroom Pop".into(),
            about: "Easy".into(),
            songs: vec![Item { title: "One".into(), video_id: Some("v1".into()), ..Item::default() }],
            scene: "Bedroom Pop".into(),
            artists: vec!["clairo".into()],
            word: "Dreamy".into(),
            look: look("01", &["https://x/p.jpg".into()], dj_scenes::RADIO_PALETTE),
        };
        let back = from_text(&to_text(std::slice::from_ref(&mix)));
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].id.as_str(), back[0].title.as_str(), back[0].scene.as_str()), (mix.id.as_str(), "Dreamy Bedroom Pop", "Bedroom Pop"));
        assert_eq!(back[0].look, mix.look);
        assert_eq!(back[0].songs[0].video_id.as_deref(), Some("v1"));
        // The mood mixes of before are dropped.
        assert!(from_text(r#"{"mixes":[{"id":"tonearm:dj:chill","title":"Chill","songs":[{"title":"x","video_id":"v"}]}]}"#).is_empty());
    }

    /// How long DJ order takes over this profile's first `PROBE_SONGS` (300)
    /// analysed songs, and the order, to compare two builds.
    #[test]
    #[ignore]
    fn probe_order_places() {
        let most: usize = std::env::var("PROBE_SONGS").ok().and_then(|n| n.parse().ok()).unwrap_or(300);
        let db = rusqlite::Connection::open(crate::store::data_dir().unwrap().join("library.db")).unwrap();
        let mut query = db.prepare("SELECT video_id FROM analysis ORDER BY video_id LIMIT ?1").unwrap();
        let items: Vec<Item> = query
            .query_map([most as i64], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|id| Item { video_id: id.ok(), ..Item::default() })
            .collect();
        let began = std::time::Instant::now();
        let (order, unknown) = order_places(&items, false);
        println!("{} songs, {} unknown: {:?}", items.len(), unknown.len(), began.elapsed());
        println!("ORDER {order:?}");
        let ids: Vec<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
        let made = library::made_mixes(&ids);
        let kept = order.windows(2).filter(|w| made.contains(&(ids[w[0]].clone(), ids[w[1]].clone()))).count();
        println!("made mixes between them {}, played {kept}", made.len());
    }
}
