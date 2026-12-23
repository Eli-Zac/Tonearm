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
use std::sync::Arc;
use std::time::Duration;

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

/// What a batch is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doing {
    /// Fetching the model, this much of it so far.
    Model(f32),
    /// Waiting for a game, or another full screen app, to close.
    Waiting,
    /// On the song at this place in the list, this far through it.
    Song(usize, f32),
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
    let named = ids.iter().zip(songs).map(|(id, song)| song.unwrap_or_else(|| Item { title: id.to_string(), video_id: Some(id.to_string()), ..Item::default() }));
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
    let card = card().ok_or("This needs a graphics card with 8 GB of its own memory")?;
    let stopped = || stop.load(Ordering::SeqCst);
    let file = model(&doing)?;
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

/// The model's file, fetched the first time.
fn model(doing: &impl Fn(Doing)) -> Result<PathBuf, String> {
    let path = crate::store::data_dir().ok_or("no data folder")?.join("models").join("vocals-best.onnx");
    if path.is_file() {
        return Ok(path);
    }
    doing(Doing::Model(0.0));
    let http = crate::innertube::agent(Duration::from_secs(60 * 60));
    let bytes = crate::releases::fetch_checked(&http, MODEL_URL, MODEL_SIZE, Some(MODEL_SHA256), |got, of| doing(Doing::Model(got as f32 / of as f32)))?;
    karaoke::put_model(&path, &bytes)?;
    Ok(path)
}

/// The number of the graphics card with the most memory, if that is enough.
fn card() -> Option<i32> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: plain queries of Windows' list of cards.
    let memory = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..).map_while(|i| factory.EnumAdapters1(i).ok()?.GetDesc1().ok()).map(|card| card.DedicatedVideoMemory).collect::<Vec<_>>()
    };
    let (at, most) = memory.into_iter().enumerate().max_by_key(|(_, m)| *m)?;
    (most >= NEEDS_MEMORY).then_some(at as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the map of a song's file on the graphics card, and times it:
    /// `PROBE_FILE` the song, `PROBE_MODEL` the model, `PROBE_OUT` the map.
    #[test]
    #[ignore]
    fn probe_map() {
        let var = |name: &str| std::env::var(name).unwrap();
        let sound = best::read(std::fs::read(var("PROBE_FILE")).unwrap()).unwrap();
        let mut session = onnx::session_on_card(var("PROBE_MODEL").as_ref(), card().unwrap()).unwrap();
        let began = std::time::Instant::now();
        let map = best::map_of(&sound, |heard| separate(&mut session, heard), |_| true).unwrap().unwrap();
        println!("{:.1} s for {:.0} s of sound, {} KB", began.elapsed().as_secs_f32(), sound.len() as f32 / 88_200.0, map.len() / 1024);
        std::fs::write(var("PROBE_OUT"), map).unwrap();
    }
}
