//! Better voice maps, made in a batch (docs/voice-maps.md): a developer's
//! computer runs the better model over songs on its graphics card, and every
//! device gets the maps through `voice_share`. Windows only.

use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::karaoke::{self, best};
use crate::resolver::Resolver;
use crate::{account, listening, offline, onnx, voice_share};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::*;

/// The better model. It is only ever fetched here, from where its makers
/// put it: Tonearm shares the maps, never the model.
const MODEL_URL: &str = "https://huggingface.co/audiojs/mel-roformer/resolve/c1aba02c00a0bee852d6754fe6ede8164f90a4b3/mel-roformer.fp16.onnx";
const MODEL_SIZE: u64 = 464_050_097;
const MODEL_SHA256: &str = "adcbbb826f12453fbb86652b503242d565a9c81cdef1bca2fe0e54752eba91ef";
/// The graphics memory it takes, with a little to spare.
const TAKES: u64 = 4 << 30;
/// The memory a card has to have, for Windows and its apps to have some too.
const NEEDS_MEMORY: usize = 5 << 30;
/// This much of it in the computer's own memory instead is the model, put out
/// by a game. There it crawls, and Windows doesn't bring it back.
const SPILLED: u64 = 1 << 30;
/// How often a computer making maps by itself looks for songs, and the part of
/// that which is its turn: about what a song takes, so the next to look finds
/// it made.
const LOOK: u64 = 10 * 60;
const TURN: u64 = 2 * 60;
/// The most songs a list has.
const LIST: usize = 100;
/// The most songs the server is asked about at once.
const ASK: usize = 500;

/// A song that could have a better map.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub item: Item,
    /// How often it was played here. None for one listeners used.
    pub plays: Option<u64>,
}

/// Held by the work on the graphics card, which goes on for a moment once
/// stopped. The next waits for it: two models don't fit in the card's memory.
static AT_WORK: Mutex<()> = Mutex::new(());

fn at_work() -> MutexGuard<'static, ()> {
    AT_WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a batch is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    /// Fetching the model, this much of it so far.
    Model(f32),
    /// Leaving the graphics card alone for now.
    Waiting(Wait),
    /// On the song at this place in the list, this far through it.
    Song(usize, f32),
    /// Testing the computer, this much of it so far.
    Testing(f32),
}

/// What the graphics card is left alone for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wait {
    /// A game, or another full screen app.
    FullScreen,
    /// Other apps have its memory.
    Memory,
    /// Someone is using the computer, and the batch is for when nobody is.
    InUse,
}

/// The ids of songs listeners turned the singing down on that only have the
/// quick map, the newest first. Blocks on the network.
pub fn wanted() -> Result<Vec<String>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("GET", &format!("/v1/voice?limit={LIST}"), Some(&token), None)?;
    Ok(answer["songs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect())
}

/// The `wanted` songs, with their names. Blocks on the network.
pub fn used(client: &Client) -> Result<Vec<Candidate>, String> {
    let ids = wanted()?;
    // The server only knows their ids. Each name takes a request.
    let mut songs: Vec<Option<Item>> = Vec::new();
    for some in ids.chunks(8) {
        std::thread::scope(|scope| {
            let asked: Vec<_> = some.iter().map(|id| scope.spawn(|| client.song(id))).collect();
            songs.extend(asked.into_iter().map(|song| song.join().ok().flatten()));
        });
    }
    let named = ids.iter().zip(songs).map(|(id, song)| song.unwrap_or_else(|| Item { title: "Unknown song".into(), subtitle: id.to_string(), video_id: Some(id.to_string()), ..Item::default() }));
    Ok(named.map(|item| Candidate { item, plays: None }).collect())
}

/// The songs played most on this account without a better map yet, the most
/// played first. Blocks on the network.
pub fn most_played() -> Result<Vec<Candidate>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let songs: Vec<Candidate> =
        listening::most_played().into_iter().take(ASK).map(|(item, plays)| Candidate { item, plays: Some(plays) }).collect();
    let ids: Vec<&str> = songs.iter().filter_map(|s| s.item.video_id.as_deref()).collect();
    let made = made(&token, &ids)?;
    let left = songs.iter().filter(|s| !s.item.video_id.as_ref().is_some_and(|id| made.contains(id)));
    Ok(left.take(LIST).cloned().collect())
}

/// Those of `songs` with a better map.
fn made(token: &str, songs: &[&str]) -> Result<Vec<String>, String> {
    let answer = account::call("POST", "/v1/voice/better", Some(token), Some(json!({ "songs": songs })))?;
    Ok(answer["songs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect())
}

/// A number that `text` always gives on `device`, and another on the next.
fn own_number(device: &str, text: &str) -> u64 {
    let hash = Sha256::digest(format!("{device} {text}"));
    hash.iter().take(8).fold(0, |number, byte| number << 8 | u64::from(*byte))
}

fn this_device() -> String {
    account::current().map(|account| account.device_id).unwrap_or_default()
}

/// Where a song comes in this computer's own order. Computers that start on
/// the same songs so rarely make the same one.
pub fn own_order() -> impl Fn(&str) -> u64 {
    let device = this_device();
    move |song| own_number(&device, song)
}

/// How long until this computer next looks for songs: each has its own turn, by
/// the clock.
pub fn until_look() -> Duration {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    Duration::from_secs(wait_for_turn(&this_device(), now))
}

fn wait_for_turn(device: &str, now: u64) -> u64 {
    let turn = own_number(device, "turn") % (LOOK / TURN) * TURN;
    LOOK - (now + LOOK - turn) % LOOK
}

/// The song a batch makes next, by its place, from the places `left`. Another
/// computer may be at the same songs, so one that has its better map by now is
/// passed over, and `skipped` hears of it.
fn next_song(songs: &[String], left: &mut impl Iterator<Item = usize>, stopped: impl Fn() -> bool, skipped: impl Fn(usize)) -> Result<Option<usize>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    for at in left {
        if stopped() {
            break;
        }
        if made(&token, &[&songs[at]])?.is_empty() {
            return Ok(Some(at));
        }
        skipped(at);
    }
    Ok(None)
}

/// Makes and shares the better map of each of `songs`, by their ids, until
/// `stop`. While `busy`, the graphics card is left alone. `doing` hears how
/// it goes and `done` how each song went. An error ends the whole batch.
pub fn run(
    songs: &[String],
    resolver: &dyn Resolver,
    stop: &Arc<AtomicBool>,
    busy: impl Fn() -> Option<Wait>,
    doing: impl Fn(Doing),
    done: impl Fn(usize, Result<(), String>),
) -> Result<(), String> {
    let _at_work = at_work();
    let told = |now| {
        karaoke::set_making(if let Doing::Song(at, _) = now { Some(&songs[at]) } else { None });
        doing(now);
    };
    let ended = make(songs, resolver, stop, busy, told, done);
    karaoke::set_making(None);
    ended
}

fn make(
    songs: &[String],
    resolver: &dyn Resolver,
    stop: &Arc<AtomicBool>,
    busy: impl Fn() -> Option<Wait>,
    doing: impl Fn(Doing),
    done: impl Fn(usize, Result<(), String>),
) -> Result<(), String> {
    let card = Card::best()?;
    let stopped = || stop.load(Ordering::SeqCst);
    let Some(file) = model(stop, &doing)? else { return Ok(()) };
    let busy = || busy().or_else(|| (!card.has_room()).then_some(Wait::Memory));
    let mut session = None;
    let mut left = 0..songs.len();
    let skipped = |at: usize| {
        karaoke::ask_soon(&songs[at]);
        done(at, Ok(()));
    };
    while let Some(at) = next_song(songs, &mut left, stopped, skipped)? {
        let song = &songs[at];
        doing(Doing::Song(at, 0.0));
        // One made here that didn't get to the server.
        if let Some(map) = karaoke::kept_better(song) {
            share(song, &map)?;
            done(at, Ok(()));
            continue;
        }
        let sound = match file_of(resolver, song, stop).and_then(best::read) {
            Ok(sound) => sound,
            Err(_) if stopped() => return Ok(()),
            Err(e) => {
                done(at, Err(e));
                continue;
            }
        };
        let map = best::map_of(
            &sound,
            |heard| {
                if card.spilled() {
                    session = None;
                }
                while let Some(wait) = busy().filter(|_| !stopped()) {
                    session = None;
                    doing(Doing::Waiting(wait));
                    std::thread::sleep(Duration::from_secs(2));
                }
                if stopped() {
                    return Err(String::new());
                }
                let session = match &mut session {
                    Some(session) => session,
                    none => none.insert(onnx::session_on_card(&file, card.number).map_err(|e| e.to_string())?),
                };
                separate(session, heard)
            },
            |part| {
                doing(Doing::Song(at, part));
                !stopped()
            },
        );
        match map {
            Ok(Some(map)) if map.len() > voice_share::MAX => done(at, Err("it's too long".into())),
            Ok(Some(map)) => {
                karaoke::keep_better(song, &map)?;
                if stopped() {
                    return Ok(());
                }
                share(song, &map)?;
                done(at, Ok(()));
            }
            Ok(None) => return Ok(()),
            Err(_) if stopped() => return Ok(()),
            // The card gave up: so it would on the next song.
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The length of the made up song a computer is tested on. It takes all of it:
/// a card with a heat or power problem is quick for the first half a minute.
const TEST_SONG: usize = 4 * 60;
/// When the test has seen enough of a card that crawls.
const TEST_ENDS: Duration = Duration::from_secs(90);

/// How a graphics card did in the test.
#[derive(Clone, Debug, PartialEq)]
pub struct Speed {
    pub card: String,
    /// The seconds a four minute song takes at the test's start and its end.
    pub fresh: f32,
    pub warm: f32,
}

impl Speed {
    /// From the seconds each pass of the model took, the first of which also
    /// got the card ready.
    fn of(card: String, passes: &[f32]) -> Speed {
        let passes = if passes.len() > 1 { &passes[1..] } else { passes };
        let some = passes.len().min(3);
        let song = |passes: &[f32]| {
            let mut sorted = passes.to_vec();
            sorted.sort_by(f32::total_cmp);
            sorted.get(sorted.len() / 2).copied().unwrap_or_default() * best::passes(TEST_SONG) as f32
        };
        Speed { card, fresh: song(&passes[..some]), warm: song(&passes[passes.len() - some..]) }
    }

    fn slowed(&self) -> bool {
        self.warm > 2.0 * self.fresh
    }

    /// The verdict, and why.
    pub fn says(&self) -> (&'static str, String) {
        let minutes = |seconds: f32| match (seconds / 60.0).round() as u32 {
            0 | 1 => "about a minute".to_string(),
            n => format!("about {n} min"),
        };
        let (card, fresh, warm) = (&self.card, minutes(self.fresh), minutes(self.warm));
        if self.slowed() {
            ("Not a good fit", format!("{card} slowed down under load, from {fresh} to {warm} a song"))
        } else if self.warm > TEST_SONG as f32 {
            ("Too slow", format!("{card} takes {warm} for a 4 minute song"))
        } else {
            ("Ready", format!("{card} takes {warm} for a 4 minute song"))
        }
    }
}

/// Works the graphics card as a batch does, to tell whether this computer is
/// up to one. None when stopped. Needs no server, and shares nothing.
pub fn test(stop: &AtomicBool, busy: bool, doing: impl Fn(Doing)) -> Result<Option<Speed>, String> {
    let _at_work = at_work();
    let card = Card::best()?;
    if busy {
        return Err("close the full screen app first".into());
    }
    if !card.has_room() {
        return Err("other apps have the graphics card's memory".into());
    }
    let Some(file) = model(stop, &doing)? else { return Ok(None) };
    doing(Doing::Testing(0.0));
    let mut session = onnx::session_on_card(&file, card.number).map_err(|e| e.to_string())?;
    let (began, mut last) = (Instant::now(), None::<Instant>);
    let mut passes: Vec<f32> = Vec::new();
    best::map_of(
        &best::made_up(TEST_SONG),
        |heard| separate(&mut session, heard),
        |part| {
            if let Some(last) = last.replace(Instant::now()) {
                passes.push(last.elapsed().as_secs_f32());
            }
            doing(Doing::Testing(part));
            let long_enough = passes.len() > 2 && began.elapsed() > TEST_ENDS;
            !long_enough && !stop.load(Ordering::SeqCst)
        },
    )?;
    Ok((!stop.load(Ordering::SeqCst)).then(|| Speed::of(card.name, &passes)))
}

/// Refused, or with no network, the songs after it would fail too.
fn share(song: &str, map: &[u8]) -> Result<(), String> {
    voice_share::send(song, map).map_err(|e| format!("couldn't share a map: {e}"))
}

fn separate(session: &mut ort::session::Session, heard: Vec<f32>) -> Result<Vec<f32>, String> {
    let input = ort::value::Tensor::from_array((best::SHAPE, heard)).map_err(|e| e.to_string())?;
    let out = session.run(ort::inputs![input]).map_err(|e| e.to_string())?;
    let (_, voice) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    Ok(voice.to_vec())
}

/// A song's file: the saved one, or fetched for this alone.
fn file_of(resolver: &dyn Resolver, song: &str, stop: &Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    if let Some(bytes) = offline::saved_file(song).and_then(|path| std::fs::read(path).ok()) {
        return Ok(bytes);
    }
    let stream = resolver.resolve(song)?;
    crate::audio::fetch_all_until(&stream.url, &stream.headers, stop.clone())
}

fn model_path() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join("models").join("vocals-best.onnx"))
}

/// Whether the model is on this computer.
pub fn has_model() -> bool {
    model_path().is_some_and(|path| path.is_file())
}

/// The model's file, fetched the first time. None when stopped.
fn model(stop: &AtomicBool, doing: &impl Fn(Doing)) -> Result<Option<PathBuf>, String> {
    let stopped = || stop.load(Ordering::SeqCst);
    if stopped() {
        return Ok(None);
    }
    let path = model_path().ok_or("no data folder")?;
    if path.is_file() {
        return Ok(Some(path));
    }
    doing(Doing::Model(0.0));
    let http = crate::innertube::agent(Duration::from_secs(60 * 60));
    let going = |got, of| {
        doing(Doing::Model(got as f32 / of as f32));
        !stopped()
    };
    let bytes = match crate::releases::fetch_checked(&http, MODEL_URL, MODEL_SIZE, Some(MODEL_SHA256), going) {
        Err(_) if stopped() => return Ok(None),
        fetched => fetched?,
    };
    karaoke::put_model(&path, &bytes)?;
    Ok(Some(path))
}

/// The graphics card with the most memory.
struct Card {
    /// Its place in Windows' list.
    number: i32,
    name: String,
    adapter: IDXGIAdapter3,
}

impl Card {
    /// An error when none has enough.
    fn best() -> Result<Card, String> {
        // SAFETY: plain queries of Windows' list of cards.
        let cards = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.message())?;
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect::<Vec<_>>()
        };
        let described = cards.iter().enumerate().filter_map(|(i, card)| Some((i, card, unsafe { card.GetDesc1() }.ok()?)));
        let most = described.max_by_key(|(_, _, about)| about.DedicatedVideoMemory).filter(|(_, _, about)| about.DedicatedVideoMemory >= NEEDS_MEMORY);
        let (number, card, about) = most.ok_or("this needs a graphics card with 6 GB of its own memory")?;
        Ok(Card {
            number: number as i32,
            name: String::from_utf16_lossy(&about.Description).trim_end_matches('\0').to_string(),
            adapter: card.cast().map_err(|e| e.message())?,
        })
    }

    /// What Windows lets this app have of the card's memory (or, for the
    /// other kind, of the computer's own), and what it has.
    fn memory(&self, kind: DXGI_MEMORY_SEGMENT_GROUP) -> DXGI_QUERY_VIDEO_MEMORY_INFO {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: a plain query. One that fails leaves zeroes.
        let _ = unsafe { self.adapter.QueryVideoMemoryInfo(0, kind, &mut info) };
        info
    }

    fn has_room(&self) -> bool {
        let info = self.memory(DXGI_MEMORY_SEGMENT_GROUP_LOCAL);
        info.Budget == 0 || info.Budget >= TAKES
    }

    fn spilled(&self) -> bool {
        self.memory(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).CurrentUsage > SPILLED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_judged_by_how_it_ends() {
        let says = |passes: &[f32]| Speed::of("Card".into(), passes).says();
        assert_eq!(says(&[4.0, 1.0, 1.1, 1.0, 1.0, 3.0, 1.0, 1.1]), ("Ready", "Card takes about a minute for a 4 minute song".into()));
        assert_eq!(says(&[4.0, 1.0, 1.0, 1.0, 1.0, 10.0, 10.0]), ("Not a good fit", "Card slowed down under load, from about a minute to about 10 min a song".into()));
        assert_eq!(says(&[20.0, 12.0, 12.0]), ("Too slow", "Card takes about 12 min for a 4 minute song".into()));
    }

    #[test]
    fn computers_go_their_own_way() {
        let order = |device: &str| {
            let mut songs: Vec<u32> = (0..20).collect();
            songs.sort_by_key(|song| own_number(device, &song.to_string()));
            songs
        };
        assert_eq!(order("one"), order("one"));
        assert_ne!(order("one"), order("two"));
    }

    #[test]
    fn a_turn_comes_every_ten_minutes_by_the_clock() {
        for device in ["one", "two", "three"] {
            let first = 5_000 + wait_for_turn(device, 5_000);
            assert_eq!(first % TURN, 0);
            assert_eq!(wait_for_turn(device, first), LOOK);
            assert_eq!(wait_for_turn(device, first - 1), 1);
            assert_eq!(wait_for_turn(device, first + 1), LOOK - 1);
        }
    }

    /// The page's test, on this computer.
    #[test]
    #[ignore]
    fn probe_speed() {
        println!("{:?}", test(&AtomicBool::new(false), false, |doing| println!("{doing:?}")));
    }

    /// The card's memory: what this app may have, and has.
    #[test]
    #[ignore]
    fn probe_memory() {
        let card = Card::best().unwrap();
        for kind in [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL] {
            let info = card.memory(kind);
            println!("{}: {} MB allowed, {} MB used, room {}", card.name, info.Budget >> 20, info.CurrentUsage >> 20, card.has_room());
        }
    }

    /// Makes the map of a song's file on the graphics card, and times it:
    /// `PROBE_FILE` the song, `PROBE_MODEL` the model, `PROBE_OUT` the map.
    #[test]
    #[ignore]
    fn probe_map() {
        let var = |name: &str| std::env::var(name).unwrap();
        let sound = best::read(std::fs::read(var("PROBE_FILE")).unwrap()).unwrap();
        let mut session = onnx::session_on_card(var("PROBE_MODEL").as_ref(), Card::best().unwrap().number).unwrap();
        let began = std::time::Instant::now();
        let map = best::map_of(&sound, |heard| separate(&mut session, heard), |_| true).unwrap().unwrap();
        println!("{:.1} s for {:.0} s of sound, {} KB", began.elapsed().as_secs_f32(), sound.len() as f32 / 88_200.0, map.len() / 1024);
        std::fs::write(var("PROBE_OUT"), map).unwrap();
    }
}
