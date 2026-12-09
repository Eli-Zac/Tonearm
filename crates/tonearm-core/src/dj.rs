//! Tonearm DJ: five mood mixes a day, made from the songs you play that
//! Tonearm has analysed, and put in an order that mixes well, each song
//! into the next at a tempo the mixer can match and in a key next to its
//! own on the Camelot wheel. They play in mix mode.
//!
//! The mixes are the account's, not a device's: the first of its devices
//! to open Home on a new day makes them, from its own history and
//! analyses, and sends them to the account; the server keeps the first
//! sent for a day, so every device shows the same five. A phone leaves the
//! making to a computer, which analyses every song it plays, and shows a
//! computer's mixes of the last few days until it does; with none, the
//! phone makes them. Signed out, a device makes its own. The day is the
//! maker's local date.

use crate::history::{self, History};
use crate::innertube::model::{Header, Item, Page, PageKind, Shelf};
use crate::library::{self, Feel};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// The browse id of a mix is this and its mood's slug.
pub const PREFIX: &str = "tonearm:dj:";
/// The Home shelf's title.
pub const TITLE: &str = "Tonearm DJ";
/// Where the day's mixes are kept between starts.
const FILE: &str = "dj";

/// Songs in a mix, most.
const LENGTH: usize = 20;
/// Fewer songs than this that fit a mood makes no mix of it.
const FEWEST: usize = 8;
/// The best fitting songs of a mood that the order is chosen from.
const CANDIDATES: usize = 50;
/// The share a song may be sped up or slowed down by to beat match, as
/// `transition` allows.
const MOST_STRETCH: f32 = 0.06;
/// Songs of one artist in a mix, most.
const PER_ARTIST: usize = 2;

/// A mood: its slug, title, line under the title, how well a song fits it
/// (0 to 1) and whether the mix builds from calm to loud.
struct Mood {
    slug: &'static str,
    title: &'static str,
    about: &'static str,
    fit: fn(&Song) -> f32,
    rising: bool,
}

const MOODS: [Mood; 5] = [
    Mood {
        slug: "chill",
        title: "Chill",
        about: "Slow, easy songs you play, mixed smoothly into each other.",
        fit: |s| near(s.energy, 0.1, 0.3) * near(s.tempo, 90.0, 22.0),
        rising: false,
    },
    Mood {
        slug: "feel-good",
        title: "Feel good",
        about: "Bright, upbeat songs in major keys.",
        fit: |s| s.mode(false) * near(s.energy, 0.65, 0.3) * near(s.tempo, 118.0, 16.0),
        rising: false,
    },
    Mood {
        slug: "late-night",
        title: "Late night",
        about: "Moody songs in minor keys, at an easy pace.",
        fit: |s| s.mode(true) * near(s.energy, 0.45, 0.3) * near(s.tempo, 106.0, 18.0),
        rising: false,
    },
    Mood {
        slug: "energy",
        title: "Energy",
        about: "Your fullest, fastest songs, back to back.",
        fit: |s| near(s.energy, 1.0, 0.35) * rising_from(s.tempo, 112.0, 10.0),
        rising: false,
    },
    Mood {
        slug: "slow-burn",
        title: "Slow burn",
        about: "Starts easy and builds, a song at a time.",
        fit: |_| 1.0,
        rising: true,
    },
];

/// 1 at `centre`, falling away over about `width` either side.
fn near(x: f32, centre: f32, width: f32) -> f32 {
    (-((x - centre) / width).powi(2)).exp()
}

/// Near 0 well below `from`, near 1 well above, `soft` the width between.
fn rising_from(x: f32, from: f32, soft: f32) -> f32 {
    1.0 / (1.0 + (-(x - from) / soft).exp())
}

/// A day's mix.
#[derive(Clone, Debug)]
pub struct Mix {
    /// Its browse id, `PREFIX` and the mood's slug.
    pub id: String,
    pub title: String,
    pub about: String,
    pub songs: Vec<Item>,
}

/// A song that can go in a mix, with what the mix is chosen by.
struct Song {
    item: Item,
    feel: Feel,
    /// Beats a minute as it feels: a very slow count is heard doubled.
    tempo: f32,
    /// How full and fast it is against the other songs, 0 to 1.
    energy: f32,
    /// How much you play it against the other songs, 0 to 1.
    liked: f32,
    artist: String,
}

impl Song {
    /// How well its key's mode fits: major for `minor` false.
    fn mode(&self, minor: bool) -> f32 {
        match self.feel.key {
            _ if self.feel.key_confidence < 0.2 => 0.6,
            Some(k) if (k >= 12) == minor => 1.0,
            Some(_) => 0.3,
            None => 0.6,
        }
    }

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

/// A title without what is in brackets or after a dash, folded: "No One
/// Noticed (Extended English)" is "no one noticed".
fn base_title(title: &str) -> String {
    let end = [title.find('('), title.find('['), title.find(" - ")].into_iter().flatten().min().unwrap_or(title.len());
    history::fold(title[..end].trim())
}

/// The songs mixes can be made of: songs from the history, not videos or
/// fan edits, with a steady beat and a sensible length.
fn songs(history: &History) -> Vec<Song> {
    let items: Vec<Item> = history
        .recent(true, usize::MAX)
        .into_iter()
        .filter(|i| i.video_id.is_some() && !crate::innertube::is_video(i))
        .collect();
    let ids: Vec<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
    let feels = library::feels(&ids);
    let mut seen = HashSet::new();
    let mut found: Vec<(Item, Feel, f32, String)> = Vec::new();
    for item in items {
        let Some(feel) = item.video_id.as_ref().and_then(|id| feels.get(id)).copied() else { continue };
        if !feel.steady || !(90.0..=600.0).contains(&feel.length) {
            continue;
        }
        // The first artist named: "Don Toliver & Speedy" is Don Toliver.
        let artist = history::fold(&item.artists.first().map(|(n, _)| n.clone()).unwrap_or_else(|| history::artist_of(&item)));
        if artist.is_empty() || is_edit(&item.title) {
            continue;
        }
        // The same song twice: an album's and a single's, or an extended
        // version of it.
        if !seen.insert(format!("{}|{artist}", base_title(&item.title))) {
            continue;
        }
        let affinity = history.affinity(&item) as f32;
        found.push((item, feel, affinity, artist));
    }
    compared(found)
}

/// Songs with how much they are played and their artist, compared with each
/// other.
fn compared(found: Vec<(Item, Feel, f32, String)>) -> Vec<Song> {
    let tempos: Vec<f32> = found.iter().map(|(_, f, _, _)| if f.bpm < 75.0 { f.bpm * 2.0 } else { f.bpm }).collect();
    let fullness = ranks(&found.iter().map(|(_, f, _, _)| f.fullness).collect::<Vec<_>>());
    let drums = ranks(&found.iter().map(|(_, f, _, _)| f.drums).collect::<Vec<_>>());
    let liked = ranks(&found.iter().map(|(_, _, a, _)| *a).collect::<Vec<_>>());
    found
        .into_iter()
        .enumerate()
        .map(|(n, (item, mut feel, _, artist))| {
            let tempo = tempos[n];
            let pace = ((tempo - 80.0) / 70.0).clamp(0.0, 1.0);
            // Punch as a rank among these songs, 0 to 1.
            feel.drums = drums[n];
            Song {
                artist,
                item,
                feel,
                tempo,
                energy: 0.7 * fullness[n] + 0.3 * pace,
                liked: liked[n],
            }
        })
        .collect()
}

/// Makes the day's mixes from `songs`. Moods with too few songs that fit
/// are left out. A song goes in one mix only while there are songs enough.
fn make(songs: &[Song], day: &str) -> Vec<Mix> {
    let mut used: HashSet<usize> = HashSet::new();
    let mut mixes = Vec::new();
    for mood in &MOODS {
        let mut dice = Dice::new(day, mood.slug);
        let spare = songs.len().saturating_sub(used.len()) >= CANDIDATES;
        let mut scored: Vec<(usize, f32)> = songs
            .iter()
            .enumerate()
            .filter(|(n, _)| !spare || !used.contains(n))
            .map(|(n, s)| {
                let fit = (mood.fit)(s);
                (n, fit, fit * (0.7 + 0.3 * s.liked) * (0.8 + 0.4 * dice.roll()))
            })
            .filter(|&(_, fit, _)| fit > 0.15)
            .map(|(n, _, score)| (n, score))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        // A build needs songs from calm to full to choose among at each step.
        scored.truncate(if mood.rising { CANDIDATES * 3 } else { CANDIDATES });
        if scored.len() < FEWEST {
            continue;
        }
        let order = chain(songs, &scored, mood.rising, LENGTH, PER_ARTIST, &mut dice);
        if order.len() < FEWEST {
            continue;
        }
        used.extend(order.iter().copied());
        mixes.push(Mix {
            id: format!("{PREFIX}{}", mood.slug),
            title: mood.title.into(),
            about: mood.about.into(),
            songs: order.iter().map(|&n| songs[n].item.clone()).collect(),
        });
    }
    mixes
}

/// Puts the `candidates` (song, score) in an order that mixes: each next
/// song the one that best follows the last, by tempo, key and energy, of
/// those that fit the mood best. `rising` builds from calm to full. At most
/// `length` songs, and `most` by one artist.
fn chain(songs: &[Song], candidates: &[(usize, f32)], rising: bool, length: usize, most: usize, dice: &mut Dice) -> Vec<usize> {
    let length = length.min(candidates.len());
    let first = if rising {
        // The calmest of the ten best.
        candidates.iter().take(10).min_by(|a, b| songs[a.0].energy.total_cmp(&songs[b.0].energy))
    } else {
        candidates.first()
    };
    let Some(&(first, _)) = first else { return Vec::new() };
    let mut order = vec![first];
    let mut per_artist: HashMap<&str, usize> = HashMap::from([(songs[first].artist.as_str(), 1)]);
    // Full analyses, read as the planner needs them.
    let mut analyses: HashMap<usize, Option<crate::analysis::Analysis>> = HashMap::new();
    while order.len() < length {
        let last_n = *order.last().unwrap();
        let last = &songs[last_n];
        let at = order.len() as f32 / (length - 1).max(1) as f32;
        let mut costs: Vec<(usize, f32)> = candidates
            .iter()
            .filter(|(n, _)| !order.contains(n))
            .filter(|(n, _)| per_artist.get(songs[*n].artist.as_str()).copied().unwrap_or(0) < most)
            .map(|&(n, score)| {
                let song = &songs[n];
                let energy = if rising {
                    // Where the build has got to: from calm to full.
                    let drop = if song.energy < last.energy - 0.08 { 3.0 } else { 0.0 };
                    (song.energy - (0.15 + 0.8 * at)).abs() * 6.0 + drop
                } else {
                    (song.energy - last.energy).abs() * 1.5
                };
                let cost = follows(last, song) + energy - score + 0.2 * dice.roll();
                (n, cost)
            })
            .collect();
        costs.sort_by(|a, b| a.1.total_cmp(&b.1));
        // The few best by the summary are tried with the mixer's own
        // planner: a pair it cannot beat match where they meet would mix
        // as a plain fade, so it goes down the list.
        for (n, cost) in costs.iter_mut().take(PLANNED) {
            let mut read = |i: usize| {
                analyses
                    .entry(i)
                    .or_insert_with(|| songs[i].item.video_id.as_deref().and_then(library::analysis))
                    .clone()
            };
            let (out, inn) = (read(last_n), read(*n));
            if let (Some(out), Some(inn)) = (out, inn) {
                let unmatched = crate::transition::why_unmatched(
                    Some(&out),
                    out.length as f64,
                    Some(&inn),
                    crate::transition::MIX_MODE_SECONDS,
                    0,
                );
                if unmatched.is_some() {
                    *cost += 2.5;
                }
            }
        }
        let Some(&(next, _)) = costs.iter().min_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        *per_artist.entry(songs[next].artist.as_str()).or_insert(0) += 1;
        order.push(next);
    }
    order
}

/// All of `items` in an order that mixes, starting with the first, or with
/// `rising` the calmest of them, building up. Then the ones with no known
/// beat, which can't be placed.
pub fn order_to_mix(items: Vec<Item>, rising: bool) -> (Vec<Item>, Vec<Item>) {
    let ids: Vec<String> = items.iter().filter_map(|i| i.video_id.clone()).collect();
    let feels = library::feels(&ids);
    let feel_of = |i: &Item| i.video_id.as_ref().and_then(|id| feels.get(id)).filter(|f| f.bpm > 0.0).copied();
    let (known, unknown): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|i| feel_of(i).is_some());
    let found = known
        .into_iter()
        .filter_map(|item| {
            let feel = feel_of(&item)?;
            let artist = history::fold(&item.artists.first().map(|(n, _)| n.clone()).unwrap_or_else(|| history::artist_of(&item)));
            Some((item, feel, 0.0, artist))
        })
        .collect();
    let mut songs: Vec<Option<Song>> = Vec::new();
    let order = {
        let all = compared(found);
        let mut candidates: Vec<(usize, f32)> = (0..all.len()).map(|n| (n, 0.0)).collect();
        if rising {
            // `chain` starts from the calmest of the first few.
            candidates.sort_by(|a, b| all[a.0].energy.total_cmp(&all[b.0].energy));
        }
        let order = chain(&all, &candidates, rising, usize::MAX, usize::MAX, &mut Dice::new("order", "mix"));
        songs.extend(all.into_iter().map(Some));
        order
    };
    (order.into_iter().filter_map(|n| songs[n].take()).map(|s| s.item).collect(), unknown)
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

/// The local date, as the account keeps the day's mixes by.
fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// The mixes in use, and their day.
static MIXES: Mutex<Option<(String, Vec<Mix>)>> = Mutex::new(None);

fn mix_json(m: &Mix) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "about": m.about,
        "songs": m.songs.iter().map(Item::to_json).collect::<Vec<_>>(),
    })
}

fn mix_from(v: &Value) -> Option<Mix> {
    let id = v["id"].as_str()?;
    if !id.starts_with(PREFIX) {
        return None;
    }
    let songs: Vec<Item> = v["songs"].as_array()?.iter().map(Item::from_json).filter(|i| i.video_id.is_some()).collect();
    (!songs.is_empty()).then(|| Mix {
        id: id.into(),
        title: v["title"].as_str().unwrap_or_default().into(),
        about: v["about"].as_str().unwrap_or_default().into(),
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

/// Keeps `mixes` as the ones in use, in memory and on disk.
fn keep(day: &str, mixes: Vec<Mix>) -> Vec<Mix> {
    let _ = crate::store::save(FILE, &json!({ "day": day, "data": to_text(&mixes) }).to_string());
    *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = Some((day.to_string(), mixes.clone()));
    mixes
}

/// The mixes kept on disk, and their day.
fn kept() -> Option<(String, Vec<Mix>)> {
    let v: Value = serde_json::from_str(&crate::store::load(FILE)?).ok()?;
    Some((v["day"].as_str()?.to_string(), from_text(v["data"].as_str()?)))
}

/// The account's mixes, their day, and whether a computer made them. None
/// signed out, offline, or before any device made any.
fn account_mixes(token: &str) -> Option<(String, Vec<Mix>, bool)> {
    let answer = crate::account::call("GET", "/v1/dj", Some(token), None).ok()?;
    let data = answer["data"].as_str()?;
    let by_computer = serde_json::from_str::<Value>(data).is_ok_and(|v| v["maker"] == "computer");
    Some((answer["day"].as_str()?.to_string(), from_text(data), by_computer))
}

/// How long a phone shows a computer's mixes before making its own. A
/// computer makes better ones: it analyses every song it plays, and is
/// where most listening is, so a phone waits for it to open Home.
const PHONE_WAITS_DAYS: i64 = 3;

/// Days from one "2026-12-03" to another; None if either is not a date.
fn days_between(from: &str, to: &str) -> Option<i64> {
    let date = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    Some((date(to)? - date(from)?).num_days())
}

/// Today's mixes, with their covers drawn. Blocks: run it off the UI
/// thread. See `todays`.
pub fn mixes() -> Vec<Mix> {
    let mixes = todays();
    draw_covers(&mixes);
    mixes
}

/// Today's mixes. Kept for the day; otherwise the account's for today, or
/// made here, from this device's history and analyses, and sent to the
/// account, which answers with the mixes it keeps for today: these, or
/// another device's sent first. With nothing to make them from, the last
/// mixes there were.
fn todays() -> Vec<Mix> {
    let day = today();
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
    if let Some((d, mixes, _)) = from_account.as_ref().filter(|(d, m, _)| *d == day && !m.is_empty()) {
        return keep(d, mixes.clone());
    }
    // A phone shows a computer's mixes of the last few days until the
    // computer makes today's, asking the account again each Home.
    if crate::account::device_kind() == "phone" {
        let recent = from_account.as_ref().filter(|(d, m, by_computer)| {
            *by_computer && !m.is_empty() && days_between(d, &day).is_some_and(|n| n <= PHONE_WAITS_DAYS)
        });
        if let Some((d, mixes, _)) = recent {
            return keep(d, mixes.clone());
        }
    }
    let made = make(&songs(&History::load()), &day);
    if made.is_empty() {
        // Nothing to make them from yet: the last there were, if any.
        let last = from_account.map(|(d, m, _)| (d, m)).or(on_disk).filter(|(_, m)| !m.is_empty());
        return last.map(|(d, m)| keep(&d, m)).unwrap_or_default();
    }
    let Some(token) = token else {
        return keep(&day, made);
    };
    let mut data: Value = serde_json::from_str(&to_text(&made)).unwrap_or_default();
    data["maker"] = json!(crate::account::device_kind());
    let body = json!({ "day": day, "data": data.to_string() });
    match crate::account::call("PUT", "/v1/dj", Some(&token), Some(body)) {
        Ok(answer) => {
            let kept = answer["data"].as_str().map(from_text).filter(|m| !m.is_empty());
            let day = answer["day"].as_str().unwrap_or(&day).to_string();
            keep(&day, kept.unwrap_or(made))
        }
        // Offline: these, for now. Not kept on disk as the account's, so
        // the next Home asks the account again.
        Err(_) => {
            *MIXES.lock().unwrap_or_else(|e| e.into_inner()) = Some((String::new(), made.clone()));
            made
        }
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
        return mixes;
    }
    kept().map(|(_, m)| m).unwrap_or_default()
}

/// The mixes this device would make today, each song with its tempo, key
/// and energy, for `--probe dj`. Sends nothing and keeps nothing.
pub fn preview() -> Vec<String> {
    let songs = songs(&History::load());
    let mut lines = vec![format!("{} songs to choose from", songs.len())];
    for mix in make(&songs, &today()) {
        lines.push(format!("== {} ({} songs) {}", mix.title, mix.songs.len(), cover(&mix)));
        let mut last: Option<&Song> = None;
        for item in &mix.songs {
            let Some(s) = songs.iter().find(|s| s.item.video_id == item.video_id) else { continue };
            let key = s.camelot().map(|(n, minor)| format!("{n}{}", if minor { 'A' } else { 'B' })).unwrap_or("?".into());
            // How well it follows the last song, and whether the planner
            // could beat match the two ("fade" when not).
            let pair = last.map(|l| {
                let read = |x: &Song| x.item.video_id.as_deref().and_then(library::analysis);
                let fade = match (read(l), read(s)) {
                    (Some(a), Some(b)) => crate::transition::why_unmatched(
                        Some(&a), a.length as f64, Some(&b), crate::transition::MIX_MODE_SECONDS, 0,
                    )
                    .is_some(),
                    _ => true,
                };
                format!("{:>4.1}{}", follows(l, s), if fade { " fade" } else { "     " })
            });
            lines.push(format!(
                "  {:>9}  {:>5.1} bpm  {:>3}  energy {:.2}  drums {:.2}  {} - {}",
                pair.unwrap_or_default(), s.feel.bpm, key, s.energy, s.feel.drums, item.title, history::artist_of(item)
            ));
            last = Some(s);
        }
    }
    lines
}

// -------------------------------------------------------------------- pages

/// Whether `id` is one of Tonearm DJ's mixes. They always play mixed.
pub fn is_dj(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// The playlists with mix mode on, as `library::mixed_playlists`, and
/// Tonearm DJ's mixes, which always mix. Kept apart from the library's so
/// they are never sent to the account as settings.
pub fn mixed_playlists() -> HashSet<String> {
    let mut all = library::mixed_playlists();
    all.extend(MOODS.iter().map(|m| format!("{PREFIX}{}", m.slug)));
    all
}

/// "Wisp, beabadoobee, Clairo and more": the mix's first artists.
fn artists(mix: &Mix) -> String {
    let mut names: Vec<String> = Vec::new();
    for song in &mix.songs {
        // The first artist named, so "Don Toliver & Speedy" is Don Toliver.
        let name = song.artists.first().map(|(n, _)| n.clone()).unwrap_or_else(|| history::artist_of(song));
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

// ------------------------------------------------------------------- covers
//
// A mix's cover is its first song's art with the mood's band across the
// bottom, as YouTube Music's My Mix covers are: drawn here, on each device,
// from the mix, so every device draws the same. The bands are drawn by
// assets/render_dj_covers.py; the site has each mood's cover with no art
// (STILL), for Cast and Discord, which need an address, and for when the
// art cannot be had.

/// Each mood's band, see-through above it, 640 square.
const BANDS: [(&str, &[u8]); 5] = [
    ("chill", include_bytes!("../../../assets/dj/chill.png")),
    ("feel-good", include_bytes!("../../../assets/dj/feel-good.png")),
    ("late-night", include_bytes!("../../../assets/dj/late-night.png")),
    ("energy", include_bytes!("../../../assets/dj/energy.png")),
    ("slow-burn", include_bytes!("../../../assets/dj/slow-burn.png")),
];
/// Where the site keeps the covers with no art, by mood: `<slug>.png`.
pub const STILL: &str = "https://tonearm.eli-zac.dev/dj/";
const COVER_PX: u32 = 640;

fn slug(mix: &Mix) -> &str {
    mix.id.strip_prefix(PREFIX).unwrap_or(&mix.id)
}

/// Where a mix's drawn cover goes: named by its mood and its art, so a new
/// day's art draws a new one.
fn cover_file(mix: &Mix) -> Option<std::path::PathBuf> {
    let art = &mix.songs.first()?.thumb;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in art.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    Some(crate::store::data_dir()?.join("dj").join(format!("{}-{h:016x}.png", slug(mix))))
}

/// The cover with no art, on the site.
pub fn still(mix: &Mix) -> String {
    format!("{STILL}{}.png", slug(mix))
}

/// The cover: drawn here once `draw_covers` has, otherwise the one with
/// no art.
fn cover(mix: &Mix) -> String {
    match cover_file(mix).filter(|f| f.exists()) {
        Some(file) => format!("file:{}", file.display()),
        None => still(mix),
    }
}

/// A mix's cover and artists today, for a card of it kept from another
/// day: the mood's cover with no art, and no artists, when there is none.
pub fn card(id: &str) -> (String, Option<String>) {
    match current().iter().find(|m| m.id == id) {
        Some(mix) => (cover(mix), Some(artists(mix))),
        None => (format!("{STILL}{}.png", id.strip_prefix(PREFIX).unwrap_or(id)), None),
    }
}

/// Draws one mix's cover: its first song's art, cut square, the band over it.
fn draw_cover(http: &ureq::Agent, mix: &Mix, file: &std::path::Path) -> Result<(), String> {
    use std::io::Read;
    let band = BANDS.iter().find(|(s, _)| *s == slug(mix)).ok_or("no band")?.1;
    let art = &mix.songs.first().ok_or("no songs")?.thumb;
    let url = crate::innertube::sized(art, COVER_PX);
    let url = if url.starts_with("//") { format!("https:{url}") } else { url };
    let mut bytes = Vec::new();
    http.get(&url)
        .call()
        .map_err(|e| e.to_string())?
        .into_reader()
        .take(8 << 20)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let art = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let side = art.width().min(art.height());
    let square = art
        .crop_imm((art.width() - side) / 2, (art.height() - side) / 2, side, side)
        .resize_exact(COVER_PX, COVER_PX, image::imageops::FilterType::Triangle);
    let mut cover = square.into_rgba8();
    let band = image::load_from_memory(band).map_err(|e| e.to_string())?.into_rgba8();
    image::imageops::overlay(&mut cover, &band, 0, 0);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // Written aside and moved in, so a cover is never read half written.
    let part = file.with_extension("part");
    image::DynamicImage::ImageRgba8(cover).to_rgb8().save_with_format(&part, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    std::fs::rename(&part, file).map_err(|e| e.to_string())
}

/// Draws the covers `mixes` have none of yet, and drops older days'.
/// Blocks: a download each.
fn draw_covers(mixes: &[Mix]) {
    let http = crate::innertube::agent(std::time::Duration::from_secs(15));
    let mut keep = HashSet::new();
    for mix in mixes {
        let Some(file) = cover_file(mix) else { continue };
        if !file.exists() {
            if let Err(e) = draw_cover(&http, mix, &file) {
                eprintln!("Tonearm DJ cover for {}: {e}", mix.title);
            }
        }
        keep.insert(file);
    }
    let Some(folder) = crate::store::data_dir().map(|d| d.join("dj")) else { return };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if !keep.contains(&entry.path()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The Home shelf of the day's mixes. None when there are none.
pub fn shelf(mixes: &[Mix]) -> Option<Shelf> {
    (!mixes.is_empty()).then(|| Shelf {
        title: TITLE.into(),
        carousel: true,
        items: mixes
            .iter()
            .map(|mix| Item {
                kind: crate::innertube::model::Kind::Playlist,
                title: mix.title.clone(),
                subtitle: artists(mix),
                thumb: cover(mix),
                browse_id: Some(mix.id.clone()),
                ..Item::default()
            })
            .collect(),
        ..Shelf::default()
    })
}

/// A mix's page: its songs, in the order they mix.
pub fn page(id: &str) -> Result<Page, String> {
    let mix = current()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("Today's Tonearm DJ mixes have changed. Open them again from Home.")?;
    let count = mix.songs.len();
    let header = Header {
        kind: PageKind::Playlist,
        label: TITLE.into(),
        title: mix.title.clone(),
        byline: TITLE.into(),
        meta: format!("{count} songs • New every day"),
        about: format!("{} Picked from the songs you play and put in an order that mixes: each song into the next at a tempo and in a key that match.", mix.about),
        thumb: cover(&mix),
        playlist_id: Some(mix.id.clone()),
        ..Header::default()
    };
    let shelf = Shelf { items: mix.songs, ..Shelf::default() };
    Ok(Page { title: mix.title, shelves: vec![shelf], header: Some(header), ..Page::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(n: usize, bpm: f32, key: u8, energy: f32, artist: &str) -> Song {
        Song {
            item: Item { title: format!("Song {n}"), video_id: Some(format!("v{n}")), ..Item::default() },
            feel: Feel { bpm, steady: true, key: Some(key), key_confidence: 0.8, length: 200.0, fullness: energy, sound: [0.5; 6], intro: [0.5; 3], outro: [0.5; 3], drums: 0.5 },
            tempo: bpm,
            energy,
            liked: 0.5,
            artist: artist.into(),
        }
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
        // Two tempo groups: the order should not jump between them more
        // than it must.
        let songs: Vec<Song> = (0..20)
            .map(|n| song(n, if n % 2 == 0 { 100.0 } else { 140.0 }, 0, 0.5, &format!("artist {n}")))
            .collect();
        let candidates: Vec<(usize, f32)> = (0..20).map(|n| (n, 0.5)).collect();
        let order = chain(&songs, &candidates, false, LENGTH, PER_ARTIST, &mut Dice::new("2026-12-03", "x"));
        assert_eq!(order.len(), 20);
        let jumps = order.windows(2).filter(|w| stretch(songs[w[0]].feel.bpm, songs[w[1]].feel.bpm) > MOST_STRETCH).count();
        assert_eq!(jumps, 1);
    }

    #[test]
    fn mixes_are_the_same_for_the_same_day() {
        let songs: Vec<Song> = (0..120)
            .map(|n| song(n, 80.0 + (n % 60) as f32, (n % 24) as u8, (n % 10) as f32 / 10.0, &format!("artist {}", n % 40)))
            .collect();
        let ids = |mixes: &[Mix]| -> Vec<Vec<String>> {
            mixes.iter().map(|m| m.songs.iter().filter_map(|s| s.video_id.clone()).collect()).collect()
        };
        let a = make(&songs, "2026-12-03");
        assert_eq!(ids(&a), ids(&make(&songs, "2026-12-03")));
        assert_ne!(ids(&a), ids(&make(&songs, "2026-12-04")));
        assert!(!a.is_empty());
        for mix in &a {
            assert!(mix.songs.len() >= FEWEST);
        }
    }

    #[test]
    fn mixes_survive_text() {
        let mix = Mix {
            id: format!("{PREFIX}chill"),
            title: "Chill".into(),
            about: "Easy".into(),
            songs: vec![Item { title: "One".into(), video_id: Some("v1".into()), ..Item::default() }],
        };
        let back = from_text(&to_text(std::slice::from_ref(&mix)));
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].id.as_str(), back[0].title.as_str(), back[0].about.as_str()), (mix.id.as_str(), "Chill", "Easy"));
        assert_eq!(back[0].songs[0].video_id.as_deref(), Some("v1"));
    }
}
