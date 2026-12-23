//! Better voice maps, made in a batch (docs/voice-maps.md): a developer's
//! computer runs the better model over songs on its graphics card, and every
//! device gets the maps through `voice_share`. Windows only.

use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::karaoke::{self, best};
use crate::resolver::Resolver;
use crate::{account, listening, offline, onnx, voice_share};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The better model. It is only ever fetched here, from where its makers
/// put it: Tonearm shares the maps, never the model.
const MODEL_URL: &str = "https://huggingface.co/audiojs/mel-roformer/resolve/c1aba02c00a0bee852d6754fe6ede8164f90a4b3/mel-roformer.fp16.onnx";
const MODEL_SIZE: u64 = 464_050_097;
const MODEL_SHA256: &str = "adcbbb826f12453fbb86652b503242d565a9c81cdef1bca2fe0e54752eba91ef";
/// The graphics memory it takes, with a little to spare.
const NEEDS_MEMORY: usize = 7 << 30;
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
    /// Waiting for a game, or another full screen app, to close.
    Waiting,
    /// On the song at this place in the list, this far through it.
    Song(usize, f32),
    /// Testing the computer, this much of it so far.
    Testing(f32),
}

/// Songs listeners turned the singing down on that only have the quick map,
/// the newest first. Blocks on the network.
pub fn used(client: &Client) -> Result<Vec<Candidate>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("GET", &format!("/v1/voice?limit={LIST}"), Some(&token), None)?;
    let ids: Vec<&str> = answer["songs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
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
    let answer = account::call("POST", "/v1/voice/better", Some(&token), Some(json!({ "songs": ids })))?;
    let better: Vec<&str> = answer["songs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let left = songs.iter().filter(|s| !s.item.video_id.as_deref().is_some_and(|id| better.contains(&id)));
    Ok(left.take(LIST).cloned().collect())
}

/// Makes and shares the better map of each of `songs`, by their ids, until
/// `stop`. While `busy`, the graphics card is left alone. `doing` hears how
/// it goes and `done` how each song went. An error ends the whole batch.
pub fn run(
    songs: &[String],
    resolver: &dyn Resolver,
    stop: &Arc<AtomicBool>,
    busy: impl Fn() -> bool,
    doing: impl Fn(Doing),
    done: impl Fn(usize, Result<(), String>),
) -> Result<(), String> {
    let _at_work = at_work();
    let (card, _) = card()?;
    let stopped = || stop.load(Ordering::SeqCst);
    let Some(file) = model(stop, &doing)? else { return Ok(()) };
    let mut session = None;
    for (at, song) in songs.iter().enumerate() {
        if stopped() {
            return Ok(());
        }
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
                if busy() {
                    // Its memory is the game's now.
                    session = None;
                    doing(Doing::Waiting);
                    while busy() && !stopped() {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
                if stopped() {
                    return Err(String::new());
                }
                let session = match &mut session {
                    Some(session) => session,
                    none => none.insert(onnx::session_on_card(&file, card).map_err(|e| e.to_string())?),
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
                offline::keep_voice_map(song, &map);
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
    let (card, name) = card()?;
    if busy {
        return Err("close the full screen app first".into());
    }
    let Some(file) = model(stop, &doing)? else { return Ok(None) };
    doing(Doing::Testing(0.0));
    let mut session = onnx::session_on_card(&file, card).map_err(|e| e.to_string())?;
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
    Ok((!stop.load(Ordering::SeqCst)).then(|| Speed::of(name, &passes)))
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

/// The model's file, fetched the first time. None when stopped.
fn model(stop: &AtomicBool, doing: &impl Fn(Doing)) -> Result<Option<PathBuf>, String> {
    let stopped = || stop.load(Ordering::SeqCst);
    if stopped() {
        return Ok(None);
    }
    let path = crate::store::data_dir().ok_or("no data folder")?.join("models").join("vocals-best.onnx");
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

/// The graphics card with the most memory, if that is enough: its number and
/// its name.
fn card() -> Result<(i32, String), String> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: plain queries of Windows' list of cards.
    let cards = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.message())?;
        (0..).map_while(|i| factory.EnumAdapters1(i).ok()?.GetDesc1().ok()).collect::<Vec<_>>()
    };
    let most = cards.iter().enumerate().max_by_key(|(_, card)| card.DedicatedVideoMemory);
    let (at, card) = most.filter(|(_, card)| card.DedicatedVideoMemory >= NEEDS_MEMORY).ok_or("this needs a graphics card with 8 GB of its own memory")?;
    Ok((at as i32, String::from_utf16_lossy(&card.Description).trim_end_matches('\0').to_string()))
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

    /// The page's test, on this computer.
    #[test]
    #[ignore]
    fn probe_speed() {
        println!("{:?}", test(&AtomicBool::new(false), false, |doing| println!("{doing:?}")));
    }

    /// Makes the map of a song's file on the graphics card, and times it:
    /// `PROBE_FILE` the song, `PROBE_MODEL` the model, `PROBE_OUT` the map.
    #[test]
    #[ignore]
    fn probe_map() {
        let var = |name: &str| std::env::var(name).unwrap();
        let sound = best::read(std::fs::read(var("PROBE_FILE")).unwrap()).unwrap();
        let mut session = onnx::session_on_card(var("PROBE_MODEL").as_ref(), card().unwrap().0).unwrap();
        let began = std::time::Instant::now();
        let map = best::map_of(&sound, |heard| separate(&mut session, heard), |_| true).unwrap().unwrap();
        println!("{:.1} s for {:.0} s of sound, {} KB", began.elapsed().as_secs_f32(), sound.len() as f32 / 88_200.0, map.len() / 1024);
        std::fs::write(var("PROBE_OUT"), map).unwrap();
    }
}
