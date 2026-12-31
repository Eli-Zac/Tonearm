//! Turns a song's singing down, or off, as it plays.
//!
//! A neural network (Spleeter's voice model: Hennequin et al., JOSS 2020)
//! reads the song's spectrogram and says how much of each frequency, at each
//! moment, is the voice. That `Mask` is made on a thread of its own from the
//! place the song is at, many times faster than it plays, and `VoiceDown`
//! takes the voice out of the song's own samples as they are decoded. That
//! is before its speed, its key and any mix, so all of those work as ever.
//!
//! Only the voice is taken off, so with the singing at full the samples pass
//! through untouched, and where the mask isn't made yet the song just plays.
//!
//! A whole mask is kept beside the song in the cache ([`map`]), so the next
//! time it needs no network, and shared (`voice_share`), so a device without
//! the model can use it too.

#[cfg(all(not(target_os = "android"), feature = "voice-model"))]
pub(crate) mod best;
pub mod clean;
mod map;
mod party;
pub mod singing;

#[cfg(test)]
pub(crate) use party::SINGING_TEST;
pub(crate) use party::{sing, stop_singing};

use crate::analysis::{hann, Fft};
use crate::decode::Track;
use crate::{offline, voice_share};
use map::Map;
use rodio::Source;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// The spectrogram's frame and hop, in samples, and the bins the model reads
/// at `MODEL_RATE`: up to 11 kHz.
const FRAME: usize = 4096;
const HOP: usize = 1024;
const BINS: usize = 1024;
const MODEL_RATE: f32 = 44_100.0;
/// Frames the model reads at once, and those at each side of them that are
/// left out, as it sees too little around them.
const READ: usize = 512;
const BORDER: usize = 64;
/// The frames kept of each read: a piece of the mask.
const PIECE: usize = READ - 2 * BORDER;
/// How long the voice takes to go from full to none, in seconds, so moving
/// the slider never clicks.
const GLIDE: f32 = 0.15;
/// The same for a swear word, whose neighbours are to be heard.
const CUT: f32 = 0.03;
/// The longest a song waits to start for the first piece of its mask.
const READY: Duration = Duration::from_secs(2);
/// How long after no better map of a song was found it is asked for again,
/// while it plays, and how often it is seen whether it still does.
const ASK_AGAIN: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(2);
/// A squared Hann window, summed over the frames a quarter apart that cover
/// a sample.
const OVERLAP: f32 = 1.5;

static LEVEL: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// How loud the singing is in the song playing, from 0 (none) to 1 (as
/// recorded).
pub fn level() -> f32 {
    party::level_now().filter(|_| !too_slow()).unwrap_or_else(own_level)
}

/// The slider's own level: `level`, but for a song that somebody in a Party
/// sings.
pub(crate) fn own_level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

/// `level` for `song`. A file that doesn't say which song it is goes by the
/// one playing.
pub(crate) fn level_of(song: Option<&str>) -> f32 {
    match song {
        Some(song) => party::level_of(song).filter(|_| !too_slow()).unwrap_or_else(own_level),
        None => level(),
    }
}

/// Set when this device was too slow at it, until Tonearm closes.
static TOO_SLOW: AtomicBool = AtomicBool::new(false);

pub fn too_slow() -> bool {
    TOO_SLOW.load(Ordering::Relaxed)
}

/// The version of the map each song was last heard with, 0 for one nobody
/// has a map of on a device that can't make it.
static HEARD: Mutex<BTreeMap<String, u8>> = Mutex::new(BTreeMap::new());

fn set_heard(song: &str, version: u8) {
    HEARD.lock().unwrap_or_else(|e| e.into_inner()).insert(song.to_string(), version);
}

fn heard(song: Option<&str>) -> Option<u8> {
    HEARD.lock().unwrap_or_else(|e| e.into_inner()).get(song?).copied()
}

/// The song this computer is making the better map of.
static MAKING: Mutex<Option<String>> = Mutex::new(None);

#[cfg(any(test, all(not(target_os = "android"), feature = "voice-model")))]
pub(crate) fn set_making(song: Option<&str>) {
    *MAKING.lock().unwrap_or_else(|e| e.into_inner()) = song.map(str::to_string);
}

/// Whether `song` plays with the better model's map, which fills the sparkle
/// of both apps' button. Not known until the singing is first turned down.
pub fn enhanced(song: Option<&str>) -> bool {
    !too_slow() && heard(song).is_some_and(|version| version >= map::BEST)
}

/// Whether `song` plays with the quick model's map, which a better one can
/// take the place of.
pub fn quick(song: Option<&str>) -> bool {
    !too_slow() && heard(song).is_some_and(|version| (1..map::BEST).contains(&version))
}

/// What both apps' badge by the slider says while `song` plays: that its map
/// is the better model's, or being made here, or nothing.
pub fn badge(song: Option<&str>) -> &'static str {
    if enhanced(song) {
        "Enhanced"
    } else if !too_slow() && heard(song).is_some() && MAKING.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == song {
        "Enhancing"
    } else {
        ""
    }
}

/// What both apps say beside the slider while `song` plays: why it can't be
/// turned down, or nothing.
pub fn trouble(song: Option<&str>) -> &'static str {
    let model = *MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if too_slow() {
        "This device is too slow to turn the vocals down."
    } else if !model.is_empty() {
        model
    } else if heard(song) == Some(0) {
        "This song's vocals can't be turned down yet."
    } else {
        ""
    }
}

/// What both apps' Vocals slider shows, for a song played here or on the
/// device this one is a remote for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vocals {
    pub level: f32,
    /// As [`trouble`] says.
    pub trouble: String,
    /// As [`badge`] says.
    pub badge: String,
    /// As [`enhanced`] says.
    pub enhanced: bool,
}

/// The slider while `song` plays here. None where the singing can't be
/// turned down at all.
pub fn vocals(song: Option<&str>) -> Option<Vocals> {
    available().then(|| Vocals {
        level: level_of(song),
        trouble: trouble(song).into(),
        badge: badge(song).into(),
        enhanced: enhanced(song),
    })
}

/// Heard at once, on every song from now on until Tonearm closes. While
/// somebody in a Party sings the song playing, on that song alone.
pub fn set_level(level: f32) {
    clean::slider_moved();
    if !too_slow() && !party::set_now(level.clamp(0.0, 1.0)) {
        set_own_level(level);
    }
}

/// `set_level` for the slider's own level, whoever sings the song playing.
pub(crate) fn set_own_level(level: f32) {
    if !too_slow() {
        LEVEL.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

/// The level the singing was at when it was last turned off by `toggle`.
static KEPT: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Turns the singing off, or back to where it was.
pub fn toggle() {
    set_level(toggle_from(level()));
}

/// The level a toggle goes to from `level`, here or on the device this one is
/// a remote for.
pub(crate) fn toggle_from(level: f32) -> f32 {
    let (level, kept) = toggled(level, f32::from_bits(KEPT.load(Ordering::Relaxed)));
    KEPT.store(kept.to_bits(), Ordering::Relaxed);
    level
}

/// The level after a toggle, and the one to go back to.
fn toggled(level: f32, kept: f32) -> (f32, f32) {
    if level > 0.0 {
        (0.0, level)
    } else {
        (kept, kept)
    }
}

fn model_path() -> Option<std::path::PathBuf> {
    Some(crate::store::data_dir()?.join("models").join("vocals.onnx"))
}

/// Whether this device can find the singing itself.
fn finds_singing() -> bool {
    Model::runs() && model_path().is_some()
}

/// Whether the singing can be turned down here, on some songs at least.
pub fn available() -> bool {
    finds_singing() || voice_share::reachable()
}

/// The model's size and digest. Another model gets another name on the
/// server (`server/src/voice-maps.ts`), which older apps don't ask for.
const MODEL_SIZE: u64 = 19_681_017;
const MODEL_SHA256: &str = "24cef84aedcd1fe87c0b743ef3370ad34dc1fabf6c9014d6128a75a538c7b668";

/// What there is to say about getting the model. Empty once it is here.
static MODEL: Mutex<&str> = Mutex::new("");

/// The model's file. It isn't part of the app: the first song to need it
/// downloads it, and any other waits for that.
fn get_model() -> Result<std::path::PathBuf, String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let path = model_path().ok_or("no data folder")?;
    if path.is_file() {
        return Ok(path);
    }
    let say = |text| *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = text;
    say("Getting ready to turn the vocals down. This happens once.");
    let got = download_model(&path);
    say(if got.is_ok() { "" } else { "Couldn't get what this needs. It tries again with the next song." });
    got.map(|()| path)
}

fn download_model(path: &std::path::Path) -> Result<(), String> {
    let url = format!("{}/v1/models/vocals-1.onnx", crate::account::server());
    let http = crate::innertube::agent(Duration::from_secs(120));
    let bytes = crate::releases::fetch_checked(&http, &url, MODEL_SIZE, Some(MODEL_SHA256), |_, _| true)?;
    put_model(path, &bytes)
}

/// Keeps a model that came in whole.
pub(crate) fn put_model(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let partial = path.with_extension("part");
    std::fs::create_dir_all(path.parent().ok_or("no data folder")?)
        .and_then(|()| std::fs::write(&partial, bytes))
        .and_then(|()| std::fs::rename(&partial, path))
        .map_err(|e| e.to_string())
}

/// Opens the song once more, at its own rate, for the mask's reading of it.
pub type Open = Box<dyn FnOnce() -> Result<Track, String> + Send>;

/// How much of a song is voice: a byte for each of `BINS` at each frame, in
/// pieces of `PIECE` frames. Frame `f` is centred on sample `f * HOP`, of the
/// song as it plays or, made from another file of it, at that file's `rate`.
#[derive(Default)]
struct Mask {
    made: Mutex<Made>,
    /// The piece being played.
    playing: AtomicUsize,
    /// Set once there is no more of it to come, made whole or not.
    settled: AtomicBool,
}

#[derive(Default)]
struct Made {
    pieces: Vec<Option<Box<[u8]>>>,
    rate: Option<u32>,
}

impl Mask {
    fn made(&self) -> MutexGuard<'_, Made> {
        self.made.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The voice's share of each bin at `seconds` into the song, which plays
    /// at `rate`, between frames too. False where it isn't made yet.
    fn at(&self, seconds: f64, rate: u32, share: &mut [f32; BINS]) -> bool {
        let made = self.made();
        let frame = (seconds * made.rate.unwrap_or(rate) as f64 / HOP as f64).max(0.0);
        let (first, between) = (frame as usize, frame.fract() as f32);
        self.playing.store(first / PIECE, Ordering::Relaxed);
        let row = |f: usize| Some(&made.pieces.get(f / PIECE)?.as_deref()?[f % PIECE * BINS..][..BINS]);
        let Some(this) = row(first) else { return false };
        let next = row(first + 1).unwrap_or(this);
        for (share, (&a, &b)) in share.iter_mut().zip(this.iter().zip(next)) {
            *share = (a as f32 + (b as f32 - a as f32) * between) / 255.0;
        }
        true
    }

    /// Whether the song can start: its first piece is made, or won't be.
    fn ready(&self) -> bool {
        self.settled.load(Ordering::Relaxed) || self.made().pieces.first().is_some_and(Option::is_some)
    }

    /// The next piece to make of `count`: from the one playing on, then those
    /// before it.
    fn missing(&self, count: usize) -> Option<usize> {
        let playing = self.playing.load(Ordering::Relaxed).min(count);
        let made = self.made();
        (playing..count).chain(0..playing).find(|&i| !made.pieces.get(i).is_some_and(Option::is_some))
    }

    fn put(&self, index: usize, piece: Box<[u8]>) {
        let pieces = &mut self.made().pieces;
        if pieces.len() <= index {
            pieces.resize_with(index + 1, || None);
        }
        pieces[index] = Some(piece);
    }

    /// Goes by `map` instead from here on, all of it at once.
    fn replace(&self, map: &Map) -> Result<(), String> {
        let pieces = map.pieces.iter().map(|piece| map::unpack(piece).map(Some)).collect::<Result<_, _>>()?;
        *self.made() = Made { pieces, rate: Some(map.rate) };
        Ok(())
    }
}

/// A song's spectrum at one frame, both channels in one transform: they go in
/// as its real and imaginary parts, and what is done to a frequency is done
/// to both.
struct Spectrum {
    fft: Fft,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Spectrum {
    fn new() -> Spectrum {
        Spectrum { fft: Fft::new(FRAME), window: hann(FRAME), re: vec![0.0; FRAME], im: vec![0.0; FRAME] }
    }

    /// Reads `FRAME` frames from `at` on, with silence outside `samples`.
    fn read(&mut self, samples: &[f32], channels: usize, at: isize) {
        let right = 1.min(channels - 1);
        for i in 0..FRAME {
            let frame = usize::try_from(at + i as isize).ok().and_then(|f| samples.get(f * channels..(f + 1) * channels));
            let (l, r) = frame.map_or((0.0, 0.0), |f| (f[0], f[right]));
            self.re[i] = l * self.window[i];
            self.im[i] = r * self.window[i];
        }
        self.fft.run(&mut self.re, &mut self.im);
    }

    /// The left and right channels' strength at `bin`.
    fn strength(&self, bin: usize) -> (f32, f32) {
        let mirror = (FRAME - bin) % FRAME;
        let (a, b, c, d) = (self.re[bin], self.im[bin], self.re[mirror], self.im[mirror]);
        ((a + c).hypot(b - d) / 2.0, (b + d).hypot(c - a) / 2.0)
    }

    /// Keeps `gain(bin)` of each frequency and turns it back into sound, in
    /// `re` and `im`, scaled for overlapping frames.
    fn keep(&mut self, gain: impl Fn(usize) -> f32) {
        for bin in 0..=FRAME / 2 {
            let g = gain(bin);
            for i in [bin, (FRAME - bin) % FRAME] {
                if i == bin || i > FRAME / 2 {
                    self.re[i] *= g;
                    self.im[i] *= g;
                }
            }
        }
        // The transform back is the same one with the parts swapped.
        self.fft.run(&mut self.im, &mut self.re);
        let scale = 1.0 / (FRAME as f32 * OVERLAP);
        for i in 0..FRAME {
            self.re[i] *= self.window[i] * scale;
            self.im[i] *= self.window[i] * scale;
        }
    }
}

/// Takes the voice out of a song's samples as they are decoded.
pub struct VoiceDown {
    mask: Arc<Mask>,
    /// The song's video id, which its mask is kept by.
    song: Option<String>,
    /// Until the mask is first wanted.
    open: Option<Open>,
    /// Where the slider is, and how loud the singing is on its way there.
    wanted: &'static AtomicU32,
    level: f32,
    /// Where a mix takes the singing out, whatever the slider says.
    quiet: Option<(f64, f64)>,
    /// Where a swear word is sung, while those are taken out.
    words: Vec<(f64, f64)>,
    /// Whether the music goes instead of the voice.
    only: bool,
    /// Nothing has played yet since the start, or a seek.
    fresh: bool,
    /// What to take off the samples from the next one on, stereo: the frames
    /// so far, overlapping. `tail` is how many hops of it are left.
    off: Vec<f32>,
    tail: usize,
    spectrum: Spectrum,
    share: Box<[f32; BINS]>,
}

impl VoiceDown {
    pub fn new(song: Option<String>, open: Open) -> VoiceDown {
        VoiceDown {
            mask: Arc::default(),
            song,
            open: Some(open),
            wanted: &LEVEL,
            level: 1.0,
            quiet: None,
            words: Vec::new(),
            only: false,
            fresh: true,
            off: Vec::new(),
            tail: 0,
            spectrum: Spectrum::new(),
            share: Box::new([0.0; BINS]),
        }
    }

    /// Waits for the start of the mask, if the singing is down, so the song's
    /// first word isn't heard before it. Blocks, `READY` at most.
    pub fn get_ready(&mut self) {
        self.look();
        if self.slider() >= 1.0 && !self.only {
            return;
        }
        if let Some(open) = self.open.take() {
            listen(&self.mask, self.song.clone(), open, 0.0);
        }
        let began = Instant::now();
        while !self.mask.ready() && began.elapsed() < READY {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// For a mix rendered rather than played: by `song`'s better map alone,
    /// whatever the slider says. Blocks while it gets the map.
    pub fn rendered(song: &str) -> Result<VoiceDown, String> {
        static AS_RECORDED: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
        let map = singing::better(song).ok_or("Couldn't get the vocals of these songs")?;
        let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
        down.open = None;
        down.wanted = &AS_RECORDED;
        down.mask.replace(&map)?;
        Ok(down)
    }

    /// Takes the singing out between two of the song's own seconds, until it
    /// starts over.
    pub fn quieten_between(&mut self, from: f64, to: f64) {
        self.quiet = Some((from, to));
        if let Some(open) = self.open.take() {
            listen(&self.mask, self.song.clone(), open, from);
        }
    }

    /// Where a mix takes the singing out, for another file of the song to go on
    /// with.
    pub fn quiet(&self) -> Option<(f64, f64)> {
        self.quiet
    }

    /// Where the slider is for this song.
    fn slider(&self) -> f32 {
        if std::ptr::eq(self.wanted, &LEVEL) {
            level_of(self.song.as_deref())
        } else {
            f32::from_bits(self.wanted.load(Ordering::Relaxed))
        }
    }

    /// Takes up the preset, for a song that plays.
    fn look(&mut self) {
        if std::ptr::eq(self.wanted, &LEVEL) {
            self.only = clean::only_vocals();
            self.words = self.song.as_deref().filter(|_| clean::on()).map_or_else(Vec::new, clean::spans);
        }
    }

    /// How loud the singing is to be `at` seconds into the song, or the music
    /// while that is what goes.
    fn wanted_at(&self, at: f64) -> f32 {
        let within = |&(from, to): &(f64, f64)| (from..to).contains(&at);
        if self.only || self.quiet.iter().chain(&self.words).any(within) {
            0.0
        } else {
            self.slider()
        }
    }

    /// Starts over, for a seek: the samples that come next don't follow on.
    pub fn restart(&mut self) {
        self.quiet = None;
        self.off.clear();
        self.tail = 0;
        self.fresh = true;
    }

    /// Takes the voice out of `samples` from frame `done` on, as far as there
    /// is enough of the song after it to tell, or to the end once it has
    /// `ended`. Gives the frames that are done. Frame 0 is `start` seconds
    /// into the song.
    pub fn run(&mut self, samples: &mut [f32], channels: usize, rate: u32, start: f64, mut done: usize, ended: bool) -> usize {
        let frames = samples.len() / channels;
        self.look();
        // Ahead of the first word, which may be soon.
        if let Some(open) = self.open.take_if(|_| !self.words.is_empty()) {
            listen(&self.mask, self.song.clone(), open, start + done as f64 / rate as f64);
        }
        let glide = if self.words.is_empty() { GLIDE } else { CUT };
        while done < frames {
            let at = start + done as f64 / rate as f64;
            let level = self.wanted_at(at);
            if level >= 1.0 && self.level >= 1.0 && self.tail == 0 {
                self.fresh = false;
                let ahead = self.quiet.iter().chain(&self.words).map(|(from, _)| *from).filter(|from| *from > at);
                let Some(from) = ahead.min_by(f64::total_cmp) else { return frames };
                done = (((from - start) * rate as f64).ceil() as usize).clamp(done + 1, frames);
                continue;
            }
            if done + FRAME > frames && !ended {
                break;
            }
            if let Some(open) = self.open.take() {
                listen(&self.mask, self.song.clone(), open, at);
            }
            self.off.resize(FRAME * 2, 0.0);
            if std::mem::take(&mut self.fresh) {
                self.level = level;
                // The frames that begin before the first sample and reach it.
                for before in (1..FRAME / HOP).rev() {
                    self.take_off(samples, channels, done as isize - (before * HOP) as isize, rate, start);
                    self.move_on(HOP);
                }
            }
            let step = HOP as f32 / rate as f32 / glide;
            self.level += (level - self.level).clamp(-step, step);
            self.take_off(samples, channels, done as isize, rate, start);
            let hop = HOP.min(frames - done);
            for (frame, off) in samples[done * channels..(done + hop) * channels].chunks_mut(channels).zip(self.off.chunks(2)) {
                match frame {
                    [both] => *both -= (off[0] + off[1]) / 2.0,
                    [left, right, ..] => {
                        *left -= off[0];
                        *right -= off[1];
                    }
                    [] => {}
                }
            }
            self.move_on(hop);
            done += hop;
        }
        done
    }

    /// Lets go of the first `hop` frames of what is to come off.
    fn move_on(&mut self, hop: usize) {
        self.off.copy_within(hop * 2.., 0);
        self.off[(FRAME - hop) * 2..].fill(0.0);
        self.tail = self.tail.saturating_sub(1);
    }

    /// Adds the voice in the frame at `at` to what is to come off, if any is
    /// and the mask is made there.
    fn take_off(&mut self, samples: &[f32], channels: usize, at: isize, rate: u32, start: f64) {
        let middle = start + (at + FRAME as isize / 2) as f64 / rate as f64;
        if !self.mask.at(middle, rate, &mut self.share) || self.level >= 1.0 {
            return;
        }
        self.spectrum.read(samples, channels, at);
        let to_model = rate as f32 / MODEL_RATE;
        let (share, less) = (&self.share, 1.0 - self.level);
        // Above what the model hears, the voice is as loud as just below it.
        let above = share[BINS * 3 / 4..].iter().sum::<f32>() / (BINS / 4) as f32;
        let only = self.only;
        // Harder in a swear word: better a thinner beat than the word heard.
        let foul = self.words.iter().any(|(from, to)| (*from..*to).contains(&middle));
        self.spectrum.keep(|bin| {
            let voice = share.get((bin as f32 * to_model) as usize).copied().unwrap_or(above);
            let voice = if foul { voice.sqrt() } else { voice };
            less * if only { 1.0 - voice } else { voice }
        });
        for (off, (l, r)) in self.off.chunks_mut(2).zip(self.spectrum.re.iter().zip(&self.spectrum.im)) {
            off[0] += l;
            off[1] += r;
        }
        self.tail = FRAME / HOP;
    }
}

/// Fills `mask` on a thread of its own, from `from` seconds into the song,
/// for as long as something still plays by it: with the one kept or shared, or
/// else by listening to the song.
fn listen(mask: &Arc<Mask>, song: Option<String>, open: Open, from: f64) {
    if let Some(song) = &song {
        let mut playing = playing();
        playing.retain(|(_, mask)| mask.strong_count() > 0);
        playing.push((song.clone(), Arc::downgrade(mask)));
    }
    let mask = Arc::downgrade(mask);
    let worker = std::thread::Builder::new().name("voice".into());
    let _ = worker.spawn(move || {
        step_back();
        let song = song.as_deref();
        let kept = song.and_then(|song| Map::read(&offline::voice_map(song)?));
        let map = kept.or_else(|| shared(song?, 0));
        if let Some(song) = song {
            let made_here = if finds_singing() { map::QUICK } else { 0 };
            set_heard(song, map.as_ref().map_or(made_here, |map| map.version));
        }
        let done = match map {
            Some(map) => fill(&mask, &map, from),
            None if finds_singing() => make(&mask, song, open, from),
            None => Ok(()),
        };
        if let Some(mask) = mask.upgrade() {
            mask.settled.store(true, Ordering::Relaxed);
        }
        if let Err(e) = done.and_then(|()| song.map_or(Ok(()), |song| improve(&mask, song))) {
            crate::audio::note(&format!("voice: {e}"));
        }
    });
}

/// Lets everything else, the player first, go before this thread. On Android
/// the model's own threads, started from it, take that on.
pub(crate) fn step_back() {
    #[cfg(target_os = "android")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Tells a device that can't keep up from one that was busy for a moment.
#[derive(Default)]
struct Pace {
    behind: u32,
}

impl Pace {
    /// Whether to give up, after a piece that plays for `plays` took `took`.
    /// Half its time is the most it may take, as two songs play in a mix.
    fn too_slow(&mut self, took: Duration, plays: Duration) -> bool {
        self.behind = if took * 2 > plays { self.behind + 1 } else { 0 };
        self.behind >= 3
    }
}

/// The songs playing with their singing down, or that were, and their masks.
static PLAYING: Mutex<Vec<(String, Weak<Mask>)>> = Mutex::new(Vec::new());

fn playing() -> MutexGuard<'static, Vec<(String, Weak<Mask>)>> {
    PLAYING.lock().unwrap_or_else(|e| e.into_inner())
}

/// When the server was last asked for each song's map.
static ASKED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());

/// Has the server asked for a better map of `song` soon, if it plays: there is
/// one by now.
pub(crate) fn ask_soon(song: &str) {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).remove(song);
}

/// The server's map of a song, of a version above `above`, kept here from
/// then on.
fn shared(song: &str, above: u8) -> Option<Map> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).insert(song.to_string(), Instant::now());
    let bytes = voice_share::fetch(song, above)?;
    let map = Map::read(&bytes)?;
    offline::keep_voice_map(song, &bytes);
    Some(map)
}

/// The better map kept here, as it is sent.
pub(crate) fn kept_better(song: &str) -> Option<Vec<u8>> {
    offline::voice_map(song).filter(|bytes| Map::read(bytes).is_some_and(|map| map.version >= map::BEST))
}

/// Keeps a better map made here, and swaps it in where its song plays now.
#[cfg(any(test, all(not(target_os = "android"), feature = "voice-model")))]
pub(crate) fn keep_better(song: &str, bytes: &[u8]) -> Result<(), String> {
    offline::keep_voice_map(song, bytes);
    let masks: Vec<_> = playing().iter().filter(|(id, _)| id == song).filter_map(|(_, mask)| mask.upgrade()).collect();
    if masks.is_empty() {
        return Ok(());
    }
    let map = Map::read(bytes).ok_or("a map made here can't be read")?;
    masks.iter().try_for_each(|mask| mask.replace(&map))?;
    set_heard(song, map.version);
    Ok(())
}

/// Swaps the map a song plays by, or none, for a better one as soon as someone
/// has made it, for as long as the song goes on. The server is asked only
/// while it is heard with its singing down: not paused, nor with it back up.
fn improve(mask: &Weak<Mask>, song: &str) -> Result<(), String> {
    let mut last = None;
    loop {
        let version = heard(Some(song)).unwrap_or(0);
        let Some(now) = mask.upgrade().map(|mask| mask.playing.load(Ordering::Relaxed)) else { return Ok(()) };
        if version >= map::BEST {
            return Ok(());
        }
        let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner()).get(song).copied();
        if last != Some(now) && asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN) && voice_share::reachable() {
            last = Some(now);
            if let (Some(map), Some(mask)) = (shared(song, version), mask.upgrade()) {
                mask.replace(&map)?;
                set_heard(song, map.version);
            }
        }
        std::thread::sleep(LOOK);
    }
}

fn fill(mask: &Weak<Mask>, map: &Map, from: f64) -> Result<(), String> {
    if let Some(mask) = mask.upgrade() {
        mask.made().rate = Some(map.rate);
        mask.playing.store(map.piece_at(from), Ordering::Relaxed);
    }
    while let Some(mask) = mask.upgrade() {
        let Some(index) = mask.missing(map.pieces.len()) else { break };
        mask.put(index, map::unpack(&map.pieces[index])?);
    }
    Ok(())
}

/// Listens to the song for its voice, and keeps the mask once it is whole.
fn make(mask: &Weak<Mask>, song_id: Option<&str>, open: Open, from: f64) -> Result<(), String> {
    let mut model = Model::load(&get_model()?)?;
    let mut song = Song::new(open()?);
    if let Some(mask) = mask.upgrade() {
        mask.playing.store((from * song.rate as f64) as usize / HOP / PIECE, Ordering::Relaxed);
    }
    let plays = Duration::from_secs_f64((PIECE * HOP) as f64 / song.rate as f64);
    let mut pace = Pace::default();
    // `mask` isn't held while the song is read, which can wait on the download.
    while let Some(index) = mask.upgrade().and_then(|m| m.missing(song.pieces())) {
        let first = (index * PIECE) as isize - BORDER as isize;
        let heard = song.strengths(first)?;
        let began = Instant::now();
        let piece = model.voice(&heard)?;
        if pace.too_slow(began.elapsed(), plays) {
            set_own_level(1.0);
            TOO_SLOW.store(true, Ordering::Relaxed);
            return Err(format!("too slow: {:.1} s for {:.1} s of the song", began.elapsed().as_secs_f32(), plays.as_secs_f32()));
        }
        if let Some(mask) = mask.upgrade() {
            mask.put(index, piece);
        }
    }
    // The better one took over meanwhile: it stays the one kept.
    if heard(song_id) == Some(map::BEST) {
        return Ok(());
    }
    if let (Some(id), Some(mask)) = (song_id, mask.upgrade()) {
        let pieces = {
            let made = mask.made();
            made.pieces.iter().take(song.pieces()).flatten().map(|piece| map::pack(piece)).collect::<Result<_, _>>()?
        };
        let map = Map { version: map::QUICK, rate: song.rate, pieces }.write();
        offline::keep_voice_map(id, &map);
        if let Err(e) = voice_share::send(id, &map) {
            eprintln!("sharing the voice map of {id}: {e}");
        }
    }
    Ok(())
}

/// A song read a stretch at a time, for the model.
struct Song {
    track: Track,
    channels: usize,
    rate: u32,
    /// How long it is: what it says, until its end has been read.
    frames: usize,
    /// The stretch read so far that the next piece may still need, and the
    /// frame it starts at.
    held: Vec<f32>,
    from: usize,
    spectrum: Spectrum,
}

impl Song {
    fn new(track: Track) -> Song {
        let rate = track.source_rate();
        let frames = track.total_duration().map_or(usize::MAX, |d| (d.as_secs_f64() * rate as f64) as usize);
        Song { channels: track.channels() as usize, rate, frames, held: Vec::new(), from: 0, spectrum: Spectrum::new(), track }
    }

    /// How many pieces its mask has.
    fn pieces(&self) -> usize {
        (self.frames / HOP + 1).div_ceil(PIECE)
    }

    /// Both channels' strengths over the `READ` frames from spectrum frame
    /// `first`, bin by bin as the model counts them.
    fn strengths(&mut self, first: isize) -> Result<Vec<f32>, String> {
        let start = first * HOP as isize - FRAME as isize / 2;
        self.hold(start.max(0) as usize, (start + (READ * HOP + FRAME) as isize) as usize)?;
        let mut out = vec![0.0; 2 * READ * BINS];
        let (left, right) = out.split_at_mut(READ * BINS);
        let from_model = MODEL_RATE / self.rate as f32;
        for frame in 0..READ {
            self.spectrum.read(&self.held, self.channels, start + (frame * HOP) as isize - self.from as isize);
            for bin in 0..BINS {
                let own = (bin as f32 * from_model).round() as usize;
                let (l, r) = if own <= FRAME / 2 { self.spectrum.strength(own) } else { (0.0, 0.0) };
                left[frame * BINS + bin] = l;
                right[frame * BINS + bin] = r;
            }
        }
        Ok(out)
    }

    /// Reads on, or goes back, so `held` has the song's frames `from` to `to`.
    fn hold(&mut self, from: usize, to: usize) -> Result<(), String> {
        let held = self.held.len() / self.channels;
        if (self.from..=self.from + held).contains(&from) {
            self.held.drain(..(from - self.from) * self.channels);
        } else {
            self.held.clear();
            self.track.try_seek(Duration::from_secs_f64(from as f64 / self.rate as f64)).map_err(|e| e.to_string())?;
        }
        self.from = from;
        let more = ((to - from) * self.channels).saturating_sub(self.held.len());
        self.held.extend(self.track.by_ref().take(more));
        let read = from + self.held.len() / self.channels;
        if read < to {
            self.frames = self.frames.min(read);
        }
        Ok(())
    }
}

#[cfg(feature = "voice-model")]
struct Model(ort::session::Session);

#[cfg(feature = "voice-model")]
impl Model {
    fn runs() -> bool {
        crate::onnx::ready()
    }

    fn load(path: &std::path::Path) -> Result<Model, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        crate::onnx::session(&bytes).map(Model).map_err(|e| e.to_string())
    }

    /// The voice's share of each bin, both channels together, over the frames
    /// of a read that are kept.
    fn voice(&mut self, heard: &[f32]) -> Result<Box<[u8]>, String> {
        let input = ort::value::Tensor::from_array(([2usize, 1, READ, BINS], heard.to_vec())).map_err(|e| e.to_string())?;
        let out = self.0.run(ort::inputs![input]).map_err(|e| e.to_string())?;
        let (_, voice) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let right = READ * BINS;
        Ok((BORDER * BINS..(BORDER + PIECE) * BINS)
            .map(|i| {
                let share = (voice[i] + voice[right + i]) / (heard[i] + heard[right + i]).max(1e-6);
                (share.clamp(0.0, 1.0) * 255.0).round() as u8
            })
            .collect())
    }
}

#[cfg(not(feature = "voice-model"))]
struct Model;

#[cfg(not(feature = "voice-model"))]
impl Model {
    fn runs() -> bool {
        false
    }

    fn load(_: &std::path::Path) -> Result<Model, String> {
        Err("not in this build".into())
    }

    fn voice(&mut self, _: &[f32]) -> Result<Box<[u8]>, String> {
        Err("not in this build".into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    /// The song in the file at `path` with the voice `map` finds taken out, as
    /// a WAV file.
    #[cfg(all(not(target_os = "android"), feature = "voice-model"))]
    pub(crate) fn without_voice(path: &std::path::Path, map: &[u8]) -> Vec<u8> {
        let mut track = Track::open(Box::new(std::fs::File::open(path).unwrap()), 0).unwrap();
        let (rate, channels) = (track.source_rate(), track.channels() as usize);
        let mut samples: Vec<f32> = track.by_ref().collect();
        let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
        down.open = None;
        down.mask.replace(&Map::read(map).unwrap()).unwrap();
        turn(&mut down, 0.0);
        down.run(&mut samples, channels, rate, 0.0, 0, true);
        wav(&samples, channels, rate)
    }

    pub(crate) fn wav(samples: &[f32], channels: usize, rate: u32) -> Vec<u8> {
        let mut wav = Vec::with_capacity(44 + samples.len() * 2);
        let size = samples.len() as u32 * 2;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0");
        wav.extend_from_slice(&(channels as u16).to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        wav.extend_from_slice(&(channels as u16 * 2).to_le_bytes());
        wav.extend_from_slice(b"\x10\0data");
        wav.extend_from_slice(&size.to_le_bytes());
        wav.extend(samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
        wav
    }

    /// Turns `down` alone, as `set_level` would every song playing.
    fn turn(down: &mut VoiceDown, level: f32) {
        down.wanted = Box::leak(Box::new(AtomicU32::new(level.to_bits())));
    }

    #[test]
    fn a_better_map_made_here_takes_over_where_its_song_plays() {
        let map = |version, share| Map { version, rate: 44_100, pieces: vec![map::pack(&vec![share; PIECE * BINS]).unwrap()] };
        let (this, other) = (Arc::new(Mask::default()), Arc::new(Mask::default()));
        for (song, mask) in [("test-this", &this), ("test-other", &other)] {
            mask.replace(&map(map::QUICK, 0)).unwrap();
            playing().push((song.into(), Arc::downgrade(mask)));
        }
        keep_better("test-this", &map(map::BEST, 255).write()).unwrap();
        let share = |mask: &Mask| {
            let mut share = [0.0; BINS];
            assert!(mask.at(1.0, 44_100, &mut share));
            share[BINS / 2]
        };
        assert!(share(&this) > 0.9);
        assert!(share(&other) < 0.1);
        assert_eq!(badge(Some("test-this")), "Enhanced");
        // It has the best there is, so nothing goes on asking for it.
        improve(&Arc::downgrade(&this), "test-this").unwrap();
    }

    #[test]
    fn a_toggle_goes_back_to_where_the_singing_was() {
        assert_eq!(toggled(0.4, 1.0), (0.0, 0.4));
        assert_eq!(toggled(0.0, 0.4), (0.4, 0.4));
        // Dragged to nothing before any toggle: back to as recorded.
        assert_eq!(toggled(0.0, 1.0), (1.0, 1.0));
    }

    /// Ten seconds of a low and a high tone, the high one the "voice", and a
    /// mask that says so.
    fn song() -> (Vec<f32>, Vec<f32>, VoiceDown) {
        let tone = |hz: f32, i: usize| (2.0 * std::f32::consts::PI * hz * i as f32 / RATE as f32).sin() * 0.3;
        let both: Vec<f32> = (0..RATE as usize * 10).flat_map(|i| [tone(200.0, i) + tone(3000.0, i), tone(200.0, i) - tone(3000.0, i)]).collect();
        let rest: Vec<f32> = (0..RATE as usize * 10).flat_map(|i| [tone(200.0, i); 2]).collect();
        let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
        down.open = None;
        for piece in 0..2 {
            down.mask.put(piece, (0..PIECE * BINS).map(|i| if i % BINS > 100 { 255 } else { 0 }).collect());
        }
        (both, rest, down)
    }

    /// The song as a track runs it: `chunk` frames more at a time.
    fn played(down: &mut VoiceDown, song: &[f32], chunk: usize) -> Vec<f32> {
        let mut out: Vec<f32> = Vec::new();
        let mut done = 0;
        for more in song.chunks(chunk * 2) {
            out.extend_from_slice(more);
            done = down.run(&mut out, 2, RATE, 0.0, done, false);
        }
        assert_eq!(down.run(&mut out, 2, RATE, 0.0, done, true), song.len() / 2);
        out
    }

    fn loudest(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn only_a_better_map_gets_the_badge() {
        assert_eq!((badge(None), badge(Some("badge-new"))), ("", ""));
        for (version, says) in [(0, ""), (map::QUICK, ""), (map::BEST, "Enhanced")] {
            set_heard("badge-song", version);
            assert_eq!(badge(Some("badge-song")), says);
            assert_eq!(quick(Some("badge-song")), version == map::QUICK);
        }
        set_making(Some("badge-song"));
        for (version, says) in [(map::QUICK, "Enhancing"), (map::BEST, "Enhanced")] {
            set_heard("badge-song", version);
            assert_eq!(badge(Some("badge-song")), says);
        }
        assert_eq!((badge(None), badge(Some("badge-new"))), ("", ""));
        set_making(None);
        set_heard("badge-song", map::QUICK);
        assert_eq!(badge(Some("badge-song")), "");
    }

    #[test]
    fn a_song_at_full_singing_is_untouched() {
        let (both, _, mut down) = song();
        assert!(played(&mut down, &both, 1024) == both);
    }

    #[test]
    fn the_voice_goes_and_comes_back_and_the_rest_stays() {
        let (both, rest, mut down) = song();
        turn(&mut down, 0.0);
        let out = played(&mut down, &both, 1024);
        // Past the glide, and short of the end, which has no more to go by.
        let (from, to) = (RATE as usize, RATE as usize * 9);
        assert!(loudest(&out[from * 2..to * 2], &rest[from * 2..to * 2]) < 0.002);
        assert!(out.chunks(2).zip(both.chunks(2)).all(|(a, b)| (a[0] - b[0]).abs() < 0.32), "nothing jumps");

        turn(&mut down, 0.5);
        down.restart();
        let half = played(&mut down, &both, 777);
        let want: Vec<f32> = both.iter().zip(&rest).map(|(a, b)| (a + b) / 2.0).collect();
        assert!(loudest(&half[from * 2..to * 2], &want[from * 2..to * 2]) < 0.002);

        turn(&mut down, 1.0);
        down.restart();
        let back = played(&mut down, &both, 1024);
        assert!(back[from * 2..] == both[from * 2..], "untouched again once it is back");
    }

    #[test]
    fn a_mix_takes_the_voice_out_of_its_own_stretch_alone() {
        let (both, rest, mut down) = song();
        turn(&mut down, 1.0);
        down.quieten_between(3.0, 6.0);
        let out = played(&mut down, &both, 1024);
        let part = |from: usize, to: usize| from * RATE as usize * 2..to * RATE as usize * 2;
        assert!(out[part(0, 3)] == both[part(0, 3)]);
        assert!(loudest(&out[part(4, 6)], &rest[part(4, 6)]) < 0.002);
        assert!(loudest(&out[part(7, 9)], &both[part(7, 9)]) < 0.002);
        // A seek ends it: the song is whole when it plays again.
        down.restart();
        assert!(played(&mut down, &both, 1024) == both);
    }

    #[test]
    fn a_swear_word_goes_alone_and_vocals_only_leaves_just_the_voice() {
        let (both, rest, mut down) = song();
        turn(&mut down, 1.0);
        down.words = vec![(3.0, 3.4), (6.0, 6.3)];
        let out = played(&mut down, &both, 1024);
        let part = |from: f32, to: f32| (from * RATE as f32) as usize * 2..(to * RATE as f32) as usize * 2;
        for (from, to) in [(3.12, 3.4), (6.12, 6.3)] {
            assert!(loudest(&out[part(from, to)], &rest[part(from, to)]) < 0.002);
        }
        for (from, to) in [(0.0, 3.0), (3.55, 6.0), (6.45, 9.0)] {
            assert!(loudest(&out[part(from, to)], &both[part(from, to)]) < 0.002);
        }

        down.words.clear();
        down.only = true;
        down.restart();
        let voice: Vec<f32> = both.iter().zip(&rest).map(|(a, b)| a - b).collect();
        assert!(loudest(&played(&mut down, &both, 1024)[part(1.0, 9.0)], &voice[part(1.0, 9.0)]) < 0.002);
    }

    #[test]
    fn a_song_plays_as_it_is_until_its_mask_is_made() {
        let (both, _, mut down) = song();
        down.mask = Arc::default();
        turn(&mut down, 0.0);
        let out = played(&mut down, &both, 1024);
        assert!(out == both);
    }

    /// In a track, at another rate and after a seek: a mask of nothing
    /// changes nothing, and one of everything leaves silence.
    #[test]
    fn a_track_loses_what_the_mask_says_and_no_more() {
        let track = |share: Option<u8>| {
            let file: &[u8] = include_bytes!("fixtures/sweep-96k.m4a");
            let mut track = Track::open(Box::new(std::io::Cursor::new(file)), 48_000).unwrap();
            if let Some(share) = share {
                let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
                down.open = None;
                turn(&mut down, 0.0);
                (0..3).for_each(|i| down.mask.put(i, vec![share; PIECE * BINS].into()));
                track.sing_along(down);
            }
            track
        };
        let run = |mut track: Track| -> Vec<f32> {
            let mut heard: Vec<f32> = track.by_ref().take(48_000 * 4).collect();
            track.try_seek(Duration::from_secs(7)).unwrap();
            heard.extend(track);
            heard
        };
        let (plain, kept, gone) = (run(track(None)), run(track(Some(0))), run(track(Some(255))));
        assert_eq!((kept.len(), gone.len()), (plain.len(), plain.len()));
        assert!(kept == plain);
        // From the very first sample, and right after the seek too.
        let left = gone[..plain.len() - 48_000].iter().fold(0.0f32, |most, s| most.max(s.abs()));
        assert!(left < 0.01, "{left}");
    }

    #[test]
    fn a_mix_keeps_the_voice_out_as_the_song_goes_over_to_another_file() {
        let track = |from: u64| {
            let file: &[u8] = include_bytes!("fixtures/sweep-96k.m4a");
            let mut track = Track::open(Box::new(std::io::Cursor::new(file)), 48_000).unwrap();
            let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
            down.open = None;
            turn(&mut down, 1.0);
            (0..3).for_each(|i| down.mask.put(i, vec![255; PIECE * BINS].into()));
            track.sing_along(down);
            track.try_seek(Duration::from_secs(from)).unwrap();
            track
        };
        let mut song = track(0);
        song.quieten_between(2.0, 5.0);
        let stand_in = Arc::new(crate::decode::StandIn::default());
        song.stand_by(stand_in.clone());
        stand_in.arrive(Some(crate::decode::Ready { track: track(3), from: 3.0, shift: 0.0, links: Default::default() }));
        let second = 48_000 * song.channels() as usize;
        let heard: Vec<f32> = song.take(second * 7).collect();
        let loudest = |from: f64, to: f64| {
            let at = |t: f64| (t * second as f64) as usize;
            heard[at(from)..at(to)].iter().fold(0.0f32, |most, s| most.max(s.abs()))
        };
        assert!(loudest(1.0, 1.8) > 0.05 && loudest(5.5, 6.5) > 0.05);
        assert!(loudest(2.5, 2.9) < 0.01 && loudest(3.5, 4.8) < 0.01, "{} {}", loudest(2.5, 2.9), loudest(3.5, 4.8));
    }

    #[test]
    fn a_song_waits_for_the_start_of_its_mask_only_when_it_is_needed() {
        let waited = |level: f32, comes: fn(&Mask)| {
            let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
            down.open = None;
            turn(&mut down, level);
            let mask = down.mask.clone();
            let later = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                comes(&mask);
            });
            let began = Instant::now();
            down.get_ready();
            let took = began.elapsed();
            later.join().unwrap();
            took
        };
        let made: fn(&Mask) = |mask| mask.put(0, vec![0; PIECE * BINS].into());
        let given_up: fn(&Mask) = |mask| mask.settled.store(true, Ordering::Relaxed);
        for comes in [made, given_up] {
            let took = waited(0.0, comes);
            assert!(took >= Duration::from_millis(90) && took < READY, "{took:?}");
        }
        assert!(waited(1.0, made) < Duration::from_millis(90));
        assert!(waited(0.0, |_| {}) >= READY);
    }

    /// The song's mask as kept from a file at another rate: the same voice
    /// goes, as the place is counted in time.
    #[test]
    fn a_kept_mask_takes_the_same_voice_out() {
        let (both, rest, mut down) = song();
        let piece: Vec<u8> = (0..PIECE * BINS).map(|i| if i % BINS > 100 { 255 } else { 0 }).collect();
        let map = Map { version: map::QUICK, rate: 48_000, pieces: vec![map::pack(&piece).unwrap(); 2] };
        down.mask = Arc::default();
        fill(&Arc::downgrade(&down.mask), &map, 0.0).unwrap();
        turn(&mut down, 0.0);
        let out = played(&mut down, &both, 1024);
        let (from, to) = (RATE as usize, RATE as usize * 9);
        assert!(loudest(&out[from * 2..to * 2], &rest[from * 2..to * 2]) < 0.01);
    }

    #[test]
    fn a_better_map_takes_over_while_the_song_plays() {
        let (both, rest, mut down) = song();
        down.mask = Arc::default();
        let map = |version, rate, share: u8| {
            let piece: Vec<u8> = (0..PIECE * BINS).map(|i| if i % BINS > 100 { share } else { 0 }).collect();
            Map { version, rate, pieces: vec![map::pack(&piece).unwrap(); 2] }
        };
        fill(&Arc::downgrade(&down.mask), &map(map::QUICK, RATE, 0), 0.0).unwrap();
        turn(&mut down, 0.0);
        let mut out = both.clone();
        let half = RATE as usize * 5;
        let done = down.run(&mut out[..half * 2], 2, RATE, 0.0, 0, false);
        down.mask.replace(&map(map::BEST, 48_000, 255)).unwrap();
        down.run(&mut out, 2, RATE, 0.0, done, true);
        let gap = |from: usize, to: usize, other: &[f32]| loudest(&out[from * 2..to * 2], &other[from * 2..to * 2]);
        assert!(gap(RATE as usize, half - 2 * FRAME, &both) < 0.01);
        assert!(gap(half + 2 * FRAME, RATE as usize * 9, &rest) < 0.01);
    }

    #[test]
    fn a_device_is_too_slow_only_when_it_stays_behind() {
        let (slow, quick, plays) = (Duration::from_secs(5), Duration::from_secs(1), Duration::from_secs(9));
        let mut pace = Pace::default();
        let gave_up: Vec<bool> = [slow, slow, quick, slow, slow, slow].map(|took| pace.too_slow(took, plays)).into();
        assert_eq!(gave_up, [false, false, false, false, false, true]);
    }

    #[test]
    fn the_mask_is_made_from_the_place_playing_on() {
        let mask = Mask::default();
        mask.playing.store(3, Ordering::Relaxed);
        let mut order = Vec::new();
        while let Some(i) = mask.missing(5) {
            mask.put(i, vec![0; PIECE * BINS].into());
            order.push(i);
        }
        assert_eq!(order, [3, 4, 0, 1, 2]);
    }

    /// A real song with the singing off, as a WAV, and how long it took:
    /// `KARAOKE_SONG=x.m4a KARAOKE_OUT=y.wav cargo test --features voice-model
    /// --lib a_real_song_without_its_voice -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn a_real_song_without_its_voice() {
        let path = std::env::var("KARAOKE_SONG").unwrap();
        let open = {
            let path = path.clone();
            move || Track::open(Box::new(std::fs::File::open(path).unwrap()), 0)
        };
        let mask = Arc::new(Mask::default());
        let began = std::time::Instant::now();
        let worker = {
            let mask = Arc::downgrade(&mask);
            std::thread::spawn(move || make(&mask, None, Box::new(open), 40.0))
        };
        while mask.made().pieces.iter().flatten().count() == 0 && !worker.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        println!("first piece after {:.2} s", began.elapsed().as_secs_f64());
        worker.join().unwrap().unwrap();
        println!("whole song after {:.2} s", began.elapsed().as_secs_f64());

        let mut track = Track::open(Box::new(std::fs::File::open(&path).unwrap()), 0).unwrap();
        let (rate, channels) = (track.source_rate(), track.channels() as usize);
        let mut samples: Vec<f32> = track.by_ref().collect();
        let whole = samples.clone();
        let mut down = VoiceDown::new(None, Box::new(|| Err(String::new())));
        down.open = None;
        down.mask = mask;
        turn(&mut down, 0.0);
        let began = std::time::Instant::now();
        down.run(&mut samples, channels, rate, 0.0, 0, true);
        let seconds = whole.len() as f64 / channels as f64 / rate as f64;
        println!("taken out of {seconds:.0} s of song in {:.2} s", began.elapsed().as_secs_f64());
        let db = |s: &mut dyn Iterator<Item = f32>| {
            let (sum, n) = s.fold((0.0f64, 0u32), |(sum, n), x| (sum + (x * x) as f64, n + 1));
            10.0 * (sum / n.max(1) as f64 + 1e-12).log10()
        };
        println!(
            "song {:.1} dB, voice {:.1} dB, left {:.1} dB",
            db(&mut whole.iter().copied()),
            db(&mut whole.iter().zip(&samples).map(|(a, b)| a - b)),
            db(&mut samples.iter().copied())
        );
        if let Ok(out) = std::env::var("KARAOKE_OUT") {
            std::fs::write(out, wav(&samples, channels, rate)).unwrap();
        }
    }
}
