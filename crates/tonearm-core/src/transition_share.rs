//! Sharing a transition as a link (docs/transition-share.md): the clip the
//! link's page plays, rendered here through the real mixer and kept small
//! as an MP3, and the recipe Open in Tonearm plays.
//!
//! The clip runs from a little before the mix to a little after it, so who
//! hears it knows both songs. It is rendered offline, as fast as the songs
//! decode, while the music plays on.

use crate::mix::{Command, Deck, Mix, Monitor, Stream, Transition};
use std::sync::Arc;

/// The rate the clip is rendered and encoded at.
pub const RATE: u32 = 44_100;
/// How much of the first song plays before the mix, and of the second after.
pub const AROUND: f64 = 8.0;
/// The longest a clip is, however long the mix: the server takes no more.
pub const LONGEST: f64 = 60.0;

/// Where in the clip the mix is, in seconds, for the page's progress bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: f64,
    pub to: f64,
    /// The clip's whole length.
    pub length: f64,
}

/// What `render` gives: the clip as interleaved stereo at `RATE`, and
/// where the mix sits in it.
pub struct Clip {
    pub samples: Vec<f32>,
    pub span: Span,
}

/// How long the clip around a mix of `length` seconds is, and how far into
/// it the mix starts: `AROUND` either side, trimmed evenly to `LONGEST`.
pub fn span_for(length: f64) -> Span {
    let length = length.clamp(0.0, LONGEST);
    let around = ((LONGEST - length) / 2.0).min(AROUND).max(0.0);
    Span { from: around, to: around + length, length: length + 2.0 * around }
}

/// Renders the mix of `out` into `inn` by `plan`, through the mixer that
/// plays it: `out` from `AROUND` seconds before `plan.out_at`, `inn` from
/// `plan.in_from`, on to `AROUND` seconds after the mix. Both streams are
/// stereo at `RATE`. Blocks while it decodes.
///
/// The plan needs its `out_at`: one without, which the player starts when
/// it chooses, is given where it started when it played.
pub fn render(out: Box<dyn Stream>, inn: Box<dyn Stream>, plan: &Transition) -> Result<Clip, String> {
    let at = plan.out_at.ok_or("This transition has no place to mix")?;
    let span = span_for(plan.length);
    let mut out = Deck::new(out, 1.0);
    out.seek((at - span.from).max(0.0))?;
    let mut inn = Deck::new(inn, 1.0);
    inn.seek(plan.in_from)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let (done, _decks) = std::sync::mpsc::channel();
    let mut mix = Mix::new(RATE, out, rx, Arc::new(Monitor::default()), done);
    tx.send(Command::start(inn, plan.clone(), RATE)).map_err(|e| e.to_string())?;
    let frames = (span.length * RATE as f64) as usize;
    let samples: Vec<f32> = (&mut mix).take(frames * 2).collect();
    // Started near the song's start, the mix comes sooner than the span.
    let early = (span.from - at).max(0.0);
    let span = Span { from: span.from - early, to: span.to - early, length: samples.len() as f64 / 2.0 / RATE as f64 };
    Ok(Clip { samples, span })
}

/// The clip as an MP3, 128 kbps stereo: under 1 MB for 40 seconds, and
/// played by every browser and by Discord.
pub fn mp3(samples: &[f32]) -> Result<Vec<u8>, String> {
    use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, Quality};
    let mut lame = Builder::new().ok_or("Couldn't start the MP3 encoder")?;
    lame.set_num_channels(2).map_err(|e| e.to_string())?;
    lame.set_sample_rate(RATE).map_err(|e| e.to_string())?;
    lame.set_brate(Bitrate::Kbps128).map_err(|e| e.to_string())?;
    lame.set_quality(Quality::Best).map_err(|e| e.to_string())?;
    let mut lame = lame.build().map_err(|e| e.to_string())?;
    let pcm: Vec<i16> = samples.iter().map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect();
    let mut out = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(pcm.len() / 2) + 7200);
    let n = lame.encode(InterleavedPcm(&pcm), out.spare_capacity_mut()).map_err(|e| e.to_string())?;
    // SAFETY: the encoder wrote `n` bytes into the spare capacity.
    unsafe { out.set_len(out.len() + n) };
    let n = lame.flush::<FlushNoGap>(out.spare_capacity_mut()).map_err(|e| e.to_string())?;
    // SAFETY: as above, for the flush.
    unsafe { out.set_len(out.len() + n) };
    Ok(out)
}

// ------------------------------------------------------------ the apps' side

use crate::innertube::model::Item;
use crate::transition::{Settings, Voices};
use serde_json::{json, Value};

/// The address shared links start with; the id follows.
const LINK_PATH: &str = "tonearm.eli-zac.dev/t/";
/// How long before the mix Open in Tonearm starts the first song.
pub const OPEN_LEAD: f64 = 8.0;

/// The id in a shared transition's link: `https://tonearm.eli-zac.dev/t/<id>`
/// or `tonearm://t/<id>`. None for any other text.
pub fn id_from_link(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text
        .strip_prefix("tonearm://t/")
        .or_else(|| text.strip_prefix("https://").and_then(|t| t.strip_prefix(LINK_PATH)))
        .or_else(|| text.strip_prefix("http://").and_then(|t| t.strip_prefix(LINK_PATH)))?;
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    (6..=20).contains(&id.len()).then_some(id)
}

fn artist_of(item: &Item) -> String {
    let names: Vec<&str> = item.artists.iter().map(|(name, _)| name.as_str()).collect();
    if names.is_empty() { item.subtitle.split(" • ").next().unwrap_or_default().to_string() } else { names.join(", ") }
}

fn song_json(item: &Item, length: f64) -> Value {
    json!({
        "video_id": item.video_id,
        "title": item.title,
        "artist": artist_of(item),
        "cover": item.thumb,
        "length": length,
        "item": crate::party::song_json(item),
    })
}

/// A song's whole audio: its download or cached copy, or fetched (and
/// kept in the cache). Blocks on the network.
fn song_bytes(resolver: &dyn crate::resolver::Resolver, video_id: &str) -> Result<Vec<u8>, String> {
    if let Some(bytes) = crate::offline::file_here(video_id).and_then(|p| std::fs::read(p).ok()) {
        return Ok(bytes);
    }
    let stream = resolver.resolve(video_id)?;
    let bytes = crate::audio::fetch_all(&stream.url, &stream.headers)?;
    crate::offline::store_cache(video_id, &bytes);
    Ok(bytes)
}

/// `song`'s audio to render, ready to lose its singing where the mix says so.
fn open_track(bytes: Vec<u8>, song: &str, loses_singing: bool) -> Result<Box<dyn Stream>, String> {
    let mut track = crate::decode::Track::open(Box::new(std::io::Cursor::new(bytes)), RATE)?;
    if loses_singing {
        track.sing_along(crate::karaoke::VoiceDown::rendered(song)?);
    }
    Ok(Box::new(track))
}

/// The plan of the mix from `out` into `inn` by `settings`, as the player
/// plans it (voices and all), with the moment it starts filled in.
pub fn plan_for(out: &str, inn: &str, settings: Settings, out_length: f64, seconds: f64) -> Transition {
    let (a, b) = (crate::library::analysis(out), crate::library::analysis(inn));
    let voices = Voices::of(out, inn);
    let mut plan = crate::transition::plan_with(settings, a.as_ref(), out_length, b.as_ref(), seconds, Some(&voices));
    plan.out_at.get_or_insert((out_length - plan.length).max(0.0));
    plan
}

/// Shares the mix from `out` into `inn` by `settings` (`seconds` being the
/// crossfade setting's mix length): renders the clip, uploads it with the
/// recipe and answers the link. `auto` says Auto mix chose it. Needs the
/// account; blocks for a few seconds, so run it on a worker.
pub fn share(
    resolver: &dyn crate::resolver::Resolver,
    out: &Item,
    inn: &Item,
    settings: Settings,
    seconds: f64,
    auto: bool,
) -> Result<String, String> {
    let token = crate::account::token().ok_or("Sign in to Tonearm to share transitions")?;
    let (a, b) = (
        out.video_id.as_deref().ok_or("That is not a song")?,
        inn.video_id.as_deref().ok_or("That is not a song")?,
    );
    let out_bytes = song_bytes(resolver, a)?;
    let in_bytes = song_bytes(resolver, b)?;
    let first = open_track(out_bytes.clone(), a, settings.vocals.out_until.is_some())?;
    let out_length = crate::library::analysis(a)
        .map(|x| x.length as f64)
        .filter(|&l| l > 0.0)
        .or_else(|| crate::decode::Track::open(Box::new(std::io::Cursor::new(out_bytes.clone())), RATE).ok().and_then(|t| rodio::Source::total_duration(&t)).map(|d| d.as_secs_f64()))
        .ok_or("Couldn't read the first song")?;
    let in_length = crate::library::analysis(b).map_or(0.0, |x| x.length as f64);
    let plan = plan_for(a, b, settings, out_length, seconds);
    let clip = render(first, open_track(in_bytes, b, settings.vocals.in_from.is_some())?, &plan)?;
    let mp3 = mp3(&clip.samples)?;
    let recipe = json!({
        "out": song_json(out, out_length),
        "in": song_json(inn, in_length),
        "plan": plan.to_json(),
        "settings": settings.to_json(),
        "span": { "from": clip.span.from, "to": clip.span.to, "length": clip.span.length },
        "auto": auto,
    });
    crate::account::follow_move();
    let made = crate::account::call("POST", "/v1/transitions", Some(&token), Some(recipe))?;
    let id = made["id"].as_str().ok_or("The server gave no link")?;
    let url = format!("{}/v1/transitions/{id}/clip", crate::account::server());
    let sent = crate::innertube::agent(std::time::Duration::from_secs(60))
        .put(&url)
        .set("authorization", &format!("Bearer {token}"))
        .set("content-type", "audio/mpeg")
        .send_bytes(&mp3);
    if let Err(e) = sent {
        let _ = crate::account::call("DELETE", &format!("/v1/transitions/{id}"), Some(&token), None);
        return Err(match e {
            ureq::Error::Status(code, _) => format!("The server answered {code} to the clip"),
            e => format!("Couldn't reach the Tonearm server: {e}"),
        });
    }
    Ok(made["link"].as_str().map_or_else(|| format!("https://{LINK_PATH}{id}"), str::to_string))
}

/// A shared transition, to play in the app: both songs in order, from
/// `start` seconds into the first, mixing by `settings`.
pub struct Opened {
    pub out: Item,
    pub inn: Item,
    pub settings: Settings,
    pub start: f64,
}

fn item_from(v: &Value) -> Option<Item> {
    crate::party::song_from(&v["item"]).or_else(|| {
        crate::party::song_from(&json!({
            "video_id": v["video_id"],
            "title": v["title"],
            "subtitle": v["artist"],
            "artists": [v["artist"]],
            "art": v["cover"],
        }))
    })
}

/// A shared link's recipe as the server keeps it. Blocks on the network.
pub fn recipe(id: &str) -> Result<Value, String> {
    crate::account::call("GET", &format!("/v1/transitions/{id}"), None, None)
}

/// Looks a shared link's id up. Needs no account. Blocks on the network.
pub fn open(id: &str) -> Result<Opened, String> {
    let v = recipe(id)?;
    let out = item_from(&v["out"]).ok_or("This link has no songs")?;
    let inn = item_from(&v["in"]).ok_or("This link has no songs")?;
    // Shares from before settings went with them play as the plan's Blend.
    let settings = v["settings"]
        .as_str()
        .and_then(Settings::from_json)
        .unwrap_or_else(|| Settings::preset(crate::transition::Preset::Blend));
    let at = v["plan"]["out_at"].as_f64().unwrap_or(0.0);
    Ok(Opened { out, inn, settings, start: (at - OPEN_LEAD).max(0.0) })
}

/// One of the account's shared links, for Settings.
pub struct Mine {
    pub id: String,
    pub link: String,
    /// "First song → Second song".
    pub title: String,
    /// Days left before it goes.
    pub days_left: i64,
}

/// The account's shared links, newest first. Blocks on the network.
pub fn mine() -> Result<Vec<Mine>, String> {
    let token = crate::account::token().ok_or("Not signed in")?;
    let v = crate::account::call("GET", "/v1/transitions", Some(&token), None)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    Ok(v["transitions"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|t| {
                    Some(Mine {
                        id: t["id"].as_str()?.to_string(),
                        link: t["link"].as_str()?.to_string(),
                        title: format!("{} → {}", t["out"]["title"].as_str()?, t["in"]["title"].as_str()?),
                        days_left: ((t["expires"].as_i64()? - now) / 86_400_000).max(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Deletes one of the account's shared links, clip and all.
pub fn delete(id: &str) -> Result<(), String> {
    let token = crate::account::token().ok_or("Not signed in")?;
    crate::account::call("DELETE", &format!("/v1/transitions/{id}"), Some(&token), None).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_give_their_id() {
        assert_eq!(id_from_link("https://tonearm.eli-zac.dev/t/EBNskHaeSf").as_deref(), Some("EBNskHaeSf"));
        assert_eq!(id_from_link(" tonearm://t/EBNskHaeSf?x=1 ").as_deref(), Some("EBNskHaeSf"));
        assert_eq!(id_from_link("https://tonearm.eli-zac.dev/party/ABC123"), None);
        assert_eq!(id_from_link("https://tonearm.eli-zac.dev/t/ab"), None);
    }

    #[test]
    fn a_short_mix_keeps_eight_seconds_either_side() {
        assert_eq!(span_for(16.0), Span { from: 8.0, to: 24.0, length: 32.0 });
    }

    #[test]
    fn a_long_mix_is_trimmed_to_a_minute() {
        let s = span_for(50.0);
        assert_eq!(s.length, LONGEST);
        assert_eq!(s.from, 5.0);
        assert_eq!(s.to, 55.0);
        assert_eq!(span_for(90.0), Span { from: 0.0, to: 60.0, length: 60.0 });
    }

    #[test]
    fn a_second_of_tone_encodes_small() {
        let samples: Vec<f32> = (0..RATE as usize)
            .flat_map(|i| {
                let s = (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
                [s, s]
            })
            .collect();
        let bytes = mp3(&samples).unwrap();
        // 128 kbps is 16 kB a second; an MP3 frame starts 0xFFF.
        assert!((10_000..24_000).contains(&bytes.len()), "{} bytes", bytes.len());
        assert_eq!(bytes[0], 0xFF);
        assert_eq!(bytes[1] & 0xE0, 0xE0);
    }

    /// A share clip of two saved songs, through Auto mix's plan:
    /// `TONEARM_SHARE="<out file>|<in file>|<mp3 out>" cargo test
    /// share_clip --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn share_clip() {
        let spec = std::env::var("TONEARM_SHARE").expect("TONEARM_SHARE");
        let parts: Vec<&str> = spec.split('|').collect();
        let open = |path: &str| -> Box<dyn Stream> {
            Box::new(crate::decode::Track::open(Box::new(std::fs::File::open(path).unwrap()), RATE).unwrap())
        };
        let analyze = |path: &str| crate::analysis::analyze_file(std::path::Path::new(path)).unwrap();
        let (a, b) = (analyze(parts[0]), analyze(parts[1]));
        let length = rodio::Source::total_duration(&crate::decode::Track::open(
            Box::new(std::fs::File::open(parts[0]).unwrap()),
            RATE,
        ).unwrap())
        .unwrap()
        .as_secs_f64();
        let settings = crate::transition::Settings::auto(Some(&a), Some(&b), true);
        let mut plan = crate::transition::plan(settings, Some(&a), length, Some(&b), 8.0);
        // Not beat matched: the player starts it to end with the song.
        plan.out_at.get_or_insert(length - plan.length);
        let started = std::time::Instant::now();
        let clip = render(open(parts[0]), open(parts[1]), &plan).unwrap();
        let rendered = started.elapsed();
        let bytes = mp3(&clip.samples).unwrap();
        std::fs::write(parts[2], &bytes).unwrap();
        eprintln!(
            "mix at {:.1}s for {:.1}s; clip {:.1}s, mix from {:.1}s to {:.1}s; rendered in {:.1}s, {} kB",
            plan.out_at.unwrap(),
            plan.length,
            clip.span.length,
            clip.span.from,
            clip.span.to,
            rendered.as_secs_f64(),
            bytes.len() / 1024
        );
    }
}
