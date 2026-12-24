//! Better voice maps (docs/voice-maps.md): a developer's computer runs the
//! better model over songs on its graphics card, and every device gets the maps
//! through `voice_share`.

use super::{at_work, Candidate, Doing, Failed, Job, Wait, LIST};
use crate::innertube::model::Item;
use crate::innertube::Client;
use crate::karaoke::{self, best};
use crate::{account, onnx, voice_share};
use ort::session::Session;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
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

/// Those of the most `played` songs without a better map yet. Blocks on the
/// network.
pub fn most_played(played: &[Candidate]) -> Result<Vec<Candidate>, String> {
    let made = made(&played.iter().map(Candidate::id).collect::<Vec<_>>())?;
    let left = played.iter().filter(|song| !made.iter().any(|id| id == song.id()));
    Ok(left.take(LIST).cloned().collect())
}

/// Those of `songs`, 500 at most, with a better map.
fn made(songs: &[&str]) -> Result<Vec<String>, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("POST", "/v1/voice/better", Some(&token), Some(json!({ "songs": songs })))?;
    Ok(answer["songs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect())
}

/// The better model, and the graphics card it runs on.
pub(super) struct Model {
    card: Card,
    file: PathBuf,
    /// None while it is out of the card's memory.
    session: Option<Session>,
}

impl Model {
    fn ready(job: &Job) -> Result<Model, Failed> {
        let card = Card::best().map_err(Failed::Batch)?;
        let file = model(job.stop, job.doing).map_err(Failed::Batch)?.ok_or(Failed::Stopped)?;
        Ok(Model { card, file, session: None })
    }

    /// The voice in a few seconds of music, once the card is free.
    fn hear(&mut self, job: &Job, heard: Vec<f32>) -> Result<Vec<f32>, String> {
        if self.card.spilled() {
            self.session = None;
        }
        job.wait(|| {
            let wait = (job.busy)().or_else(|| (!self.card.has_room()).then_some(Wait::Memory));
            if wait.is_some() {
                self.session = None;
            }
            wait
        });
        if job.stopped() {
            return Err(String::new());
        }
        let session = match &mut self.session {
            Some(session) => session,
            none => none.insert(onnx::session_on_card(&self.file, self.card.number).map_err(|e| e.to_string())?),
        };
        separate(session, heard)
    }
}

/// Makes and shares a song's better map. `model` is kept for the next.
pub(super) fn make(job: &Job, model: &mut Option<Model>) -> Result<(), Failed> {
    let model = match model {
        Some(model) => model,
        none => none.insert(Model::ready(job)?),
    };
    // Another computer may be at the same songs.
    if !made(&[job.song]).map_err(Failed::Batch)?.is_empty() {
        karaoke::ask_soon(job.song);
        return Ok(());
    }
    // One made here that didn't get to the server.
    if let Some(map) = karaoke::kept_better(job.song) {
        return share(job.song, &map);
    }
    let sound = best::read(job.file()?).map_err(Failed::Song)?;
    let map = best::map_of(
        &sound,
        |heard| model.hear(job, heard),
        |part| {
            job.part(part);
            !job.stopped()
        },
    );
    // A card that gave up would on the next song too.
    let map = map.map_err(Failed::Batch)?.ok_or(Failed::Stopped)?;
    if map.len() > voice_share::MAX {
        return Err(Failed::Song("it's too long".into()));
    }
    karaoke::keep_better(job.song, &map).map_err(Failed::Batch)?;
    if job.stopped() {
        return Err(Failed::Stopped);
    }
    share(job.song, &map)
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
pub fn test(stop: &AtomicBool, busy: bool, doing: &dyn Fn(Doing)) -> Result<Option<Speed>, String> {
    let _at_work = at_work();
    let card = Card::best()?;
    if busy {
        return Err("close the full screen app first".into());
    }
    if !card.has_room() {
        return Err("other apps have the graphics card's memory".into());
    }
    let Some(file) = model(stop, doing)? else { return Ok(None) };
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
fn share(song: &str, map: &[u8]) -> Result<(), Failed> {
    voice_share::send(song, map).map_err(|e| Failed::Batch(format!("couldn't share a map: {e}")))
}

fn separate(session: &mut Session, heard: Vec<f32>) -> Result<Vec<f32>, String> {
    let input = ort::value::Tensor::from_array((best::SHAPE, heard)).map_err(|e| e.to_string())?;
    let out = session.run(ort::inputs![input]).map_err(|e| e.to_string())?;
    let (_, voice) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    Ok(voice.to_vec())
}

fn model_path() -> Option<PathBuf> {
    Some(crate::store::data_dir()?.join("models").join("vocals-best.onnx"))
}

/// Whether the model is on this computer.
pub fn has_model() -> bool {
    model_path().is_some_and(|path| path.is_file())
}

/// Whether this computer has the graphics card for it.
pub fn able() -> bool {
    Card::best().is_ok()
}

/// The model's file, fetched the first time. None when stopped.
fn model(stop: &AtomicBool, doing: &dyn Fn(Doing)) -> Result<Option<PathBuf>, String> {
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

    /// The page's test, on this computer.
    #[test]
    #[ignore]
    fn probe_speed() {
        println!("{:?}", test(&AtomicBool::new(false), false, &|doing| println!("{doing:?}")));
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

    /// Beats found with the voice out of the way, for `probe_fix_check`: for
    /// each id in the file `PROBE_IDS` with a song in the folder `PROBE_CACHE`,
    /// writes the song without its voice to the folder `PROBE_OUT`, for the
    /// other finders (tools/beat-batch), and what Tonearm's own finder hears in
    /// it to found.json there. Goes on from where it was stopped.
    #[test]
    #[ignore]
    fn probe_without_voice() {
        let var = |name: &str| std::env::var(name).unwrap();
        let (cache, out) = (PathBuf::from(var("PROBE_CACHE")), PathBuf::from(var("PROBE_OUT")));
        let list = out.join("found.json");
        let mut found: Value = std::fs::read(&list).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
        let mut session = onnx::session_on_card(var("PROBE_MODEL").as_ref(), Card::best().unwrap().number).unwrap();
        for id in std::fs::read_to_string(var("PROBE_IDS")).unwrap().lines() {
            let song = cache.join(format!("{id}.m4a"));
            if found.get(id).is_some() || !song.exists() {
                continue;
            }
            let began = Instant::now();
            let sound = best::read(std::fs::read(&song).unwrap()).unwrap();
            let map = best::map_of(&sound, |heard| separate(&mut session, heard), |_| true).unwrap().unwrap();
            let file = out.join(format!("{id}.wav"));
            std::fs::write(&file, karaoke::tests::without_voice(&song, &map)).unwrap();
            let heard = crate::analysis::analyze_file(&file).unwrap();
            let heard = heard.straightened().unwrap_or(heard);
            found[id] = json!({ "tonearm": { "beats": heard.beats, "downbeats": heard.downbeats } });
            std::fs::write(&list, found.to_string()).unwrap();
            println!("{id} {:.0} s", began.elapsed().as_secs_f32());
        }
    }
}
