//! Audio engine. One thread owns the output device and the decoder.
//!
//! Tracks stream over HTTP into memory while they play. A four minute AAC
//! track is about 4 MB, and we free it as soon as the next track loads. A
//! track that finishes downloading is kept in the offline cache, and cached
//! or downloaded tracks play straight from their file.

use crate::cast::Pipe;
use crate::karaoke::VoiceDown;
use crate::play_status;
use crate::mix::{self, Transition};
use rodio::dynamic_mixer::DynamicMixerController;
use rodio::Sink;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub(crate) const CHUNK: u64 = 512 * 1024;
/// How many fresh links one download may ask for after refusals.
const RELINKS: u32 = 3;
/// Answers in a row that come short of the song with no error before the
/// download gives up on the link.
const SHORT_TRIES: u32 = 5;
/// How far short of its length a song may stop and still have ended.
const EARLY_MS: u64 = 10_000;

/// Whether a song that ended at `position_ms` of `duration_ms` ran out of
/// sound early: its stream stopped short, so it isn't over. A few seconds
/// of leeway, as a file's length and where its sound stops differ a little.
pub fn ended_early(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && position_ms + EARLY_MS < duration_ms
}

/// Where the downloads' notes go: stderr, or the phone's log once it hands
/// one over.
static NOTE: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

pub fn set_note(write: fn(&str)) {
    let _ = NOTE.set(write);
}

pub fn note(text: &str) {
    match NOTE.get() {
        Some(write) => write(text),
        None => eprintln!("{text}"),
    }
}

/// How every download error starts, so the player can tell them from
/// broken files and try a fresh link.
pub const STREAM_FAILED: &str = "Stream failed";

/// A download error as people can read it. Never the link itself: it is
/// long, says nothing useful, and is tied to this computer.
fn stream_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(403, _) => format!("{STREAM_FAILED}: YouTube refused the link (403)"),
        ureq::Error::Status(code, _) => format!("{STREAM_FAILED}: YouTube answered {code}"),
        ureq::Error::Transport(t) => format!("{STREAM_FAILED}: {}", t.kind()),
    }
}

pub const IDLE: u32 = 0;
pub const LOADING: u32 = 1;
pub const PLAYING: u32 = 2;
pub const PAUSED: u32 = 3;
pub const ENDED: u32 = 4;
pub const FAILED: u32 = 5;

/// Where a track's bytes come from.
#[derive(Clone)]
pub enum Input {
    /// Streamed over HTTP. With a video id, a download that finishes is
    /// kept in the offline cache.
    Http {
        url: String,
        headers: Vec<(String, String)>,
        cache_as: Option<String>,
    },
    /// A cached or downloaded file.
    File(std::path::PathBuf),
}

enum Command {
    Load { input: Input, generation: u64 },
    /// Opens the next song ahead, `from` seconds in, ready to mix into.
    Prepare { input: Input, token: u64, from: f64 },
    /// Mixes from the playing song into the prepared one by `plan`.
    Crossfade { token: u64, plan: Transition },
    /// Starts the prepared song the moment the playing one ends, with no
    /// gap. Token zero calls it off.
    Follow { token: u64, gain: f32 },
    /// The levelling gain for the song under `generation`.
    Gain { generation: u64, gain: f32 },
    Play,
    Pause,
    Seek(f32),
    /// Plays a hair faster or slower than normal (1.0), to close a small gap
    /// to another device's place. A new song starts at normal.
    Speed(f32),
    Volume(f32),
    /// When the sleep timer stops the music, faded out by then.
    SleepAt(Option<Instant>),
    /// Plays into a Cast device's stream from now on, or with None, back
    /// on this computer.
    Route(Option<Arc<Pipe>>),
    /// Opens the default output again and moves the song onto it: the
    /// device under it changed in a way its name doesn't show.
    Reopen,
    Stop,
}

#[derive(Default)]
pub struct Status {
    pub state: AtomicU32,
    pub position_ms: AtomicU64,
    /// When the mixer was at `position_ms`, in `clock_ms`. The place is
    /// copied here every 50 ms or so, so on its own it can be that old.
    pub position_at_ms: AtomicU64,
    /// Length of the loaded track as the file states it. Zero when unknown.
    pub duration_ms: AtomicU64,
    /// Which `load` call the state belongs to.
    pub generation: AtomicU64,
    /// Which `prepare` call has its song open and ready to fade in. Zero
    /// when none is.
    pub prepared: AtomicU64,
    /// Length of the prepared song as its file states it, in milliseconds.
    /// Set before `prepared`.
    pub prepared_duration_ms: AtomicU64,
    /// The `follow` token of a song that just started gaplessly. The app
    /// takes it, moves the queue on, and reports the song's generation.
    pub followed: AtomicU64,
    /// How far what is heard trails `position_ms`: about two seconds while
    /// casting, else zero. The position stays the mixer's own, which mixes
    /// are timed by. Only what is shown takes this off.
    pub lag_ms: AtomicU64,
    /// The mix under way in the engine: how long it lasts and how far it
    /// has got, in milliseconds. Zero length when none is. It only starts
    /// once the old song reaches the mix, and stands still while paused.
    pub mix_length_ms: AtomicU64,
    pub mix_elapsed_ms: AtomicU64,
    /// When all the mix changes has settled (`mix::Monitor`), in ms of it.
    pub mix_settled_ms: AtomicU64,
    /// How the mix under way changes its songs, as `mix::Heard::pack`
    /// writes it. Zero when none is.
    pub mix_heard: [AtomicU64; 2],
    pub error: Mutex<String>,
}

impl Status {
    /// Past the mix's length, but the new song is still easing back to its
    /// own tempo: its tempo still moves, so it still shows as mixing.
    pub fn mix_settling(&self) -> bool {
        let elapsed = self.mix_elapsed_ms.load(Ordering::SeqCst);
        let length = self.mix_length_ms.load(Ordering::SeqCst);
        length > 0 && elapsed >= length && elapsed < self.mix_settled_ms.load(Ordering::SeqCst)
    }

    /// How the mix under way changes its songs, while one is.
    pub fn mix_heard(&self) -> Option<crate::mix::Heard> {
        crate::mix::Heard::unpack([0, 1].map(|i| self.mix_heard[i].load(Ordering::SeqCst)))
    }
}

impl Status {
    /// The most `position_age_ms` adds. The mixer is pulled every few tens
    /// of milliseconds while it plays, so anything older is a stall (a
    /// stream buffering), when the place isn't moving on.
    const MOST_AGE_MS: u64 = 150;

    /// How far the song has played on since `position_ms` was measured,
    /// while it plays. Added to `position_ms`, the place is known to a few
    /// milliseconds instead of to the 50 ms or so between copies, which is
    /// what a Party needs to keep two devices together.
    pub fn position_age_ms(&self) -> u64 {
        if self.state.load(Ordering::SeqCst) != PLAYING {
            return 0;
        }
        clock_ms()
            .saturating_sub(self.position_at_ms.load(Ordering::SeqCst))
            .min(Self::MOST_AGE_MS)
    }

    /// `position_ms` with `position_age_ms` added.
    pub fn position_now_ms(&self) -> u64 {
        self.position_ms.load(Ordering::SeqCst) + self.position_age_ms()
    }
}

/// Where a seek sent the song, for what is shown. The engine reports the
/// old place for a moment after a seek, so a timeline drawn from its report
/// jumps back before it catches up. Shown instead is the place picked, until
/// the report comes within reach of it, or two seconds pass. A song
/// starting part way in holds its start the same way while it loads, which
/// can take longer, so the timeline never shows it at 0 first.
#[derive(Default)]
pub struct SeekHold {
    held: Mutex<Option<Held>>,
    /// Where the song being found starts once it opens. The engine has
    /// nothing to seek till then.
    opening: Mutex<Option<u64>>,
}

#[derive(Clone, Copy)]
struct Held {
    target: u64,
    since: Instant,
    /// A song's start, not a seek: held while it loads, without moving on.
    start: bool,
}

impl SeekHold {
    /// A seek to `ms`.
    pub fn set(&self, ms: u64) {
        *self.held.lock().unwrap() = Some(Held { target: ms, since: Instant::now(), start: false });
    }

    /// A song about to start `ms` in.
    pub fn set_start(&self, ms: u64) {
        *self.held.lock().unwrap() = Some(Held { target: ms, since: Instant::now(), start: true });
    }

    pub fn clear(&self) {
        *self.held.lock().unwrap() = None;
        *self.opening.lock().unwrap() = None;
    }

    /// A song is being found, to start `ms` in.
    pub fn open_at(&self, ms: u64) {
        if ms > 0 {
            self.set_start(ms);
        }
        *self.opening.lock().unwrap() = Some(ms);
    }

    /// A seek to `ms` while a song is being found: it starts there instead.
    /// False when none is, and the engine takes the seek.
    pub fn move_start(&self, ms: u64) -> bool {
        let mut opening = self.opening.lock().unwrap();
        if opening.is_none() {
            return false;
        }
        *opening = Some(ms);
        self.set_start(ms);
        true
    }

    /// The song is found: where it starts, any seek meanwhile included.
    pub fn take_start(&self) -> Option<u64> {
        self.opening.lock().unwrap().take().filter(|ms| *ms > 0)
    }

    /// The position to show, from the engine's `reported` one: the place
    /// picked while it is held, moving on with the time since if playing.
    pub fn apply(&self, reported: u64, playing: bool) -> u64 {
        let mut held = self.held.lock().unwrap();
        let Some(h) = *held else { return reported };
        let wait = if h.start { Duration::from_secs(20) } else { Duration::from_secs(2) };
        if reported.abs_diff(h.target) < 1500 || h.since.elapsed() > wait {
            *held = None;
            return reported;
        }
        h.target + if playing && !h.start { h.since.elapsed().as_millis() as u64 } else { 0 }
    }

    /// The position to time a mix by while playing: where a seek is going.
    /// A song's own start isn't waited for, as one slow to show would hold
    /// the mix back.
    pub fn heading(&self, reported: u64) -> u64 {
        let starting = self.held.lock().unwrap().as_ref().is_some_and(|h| h.start);
        if starting { reported } else { self.apply(reported, true) }
    }
}

/// Whether play or pause was last asked for, for what is shown. The engine
/// takes the command on its own thread, so for a moment after a tap it
/// still reports the old state, and a button drawn from that report flips
/// back before it flips over. Shown instead is the state asked for, until
/// the engine reports it (or stops on its own: loading, ended, failed), or
/// two seconds pass.
#[derive(Default)]
pub struct PlayHold {
    held: Mutex<Option<(bool, Instant)>>,
}

impl PlayHold {
    /// Play (`true`) or pause asked for.
    pub fn set(&self, playing: bool) {
        *self.held.lock().unwrap() = Some((playing, Instant::now()));
    }

    /// The engine's `state` to show: `PLAYING` or `PAUSED` as asked while
    /// held, anything else as it is.
    pub fn apply(&self, state: u32) -> u32 {
        let mut held = self.held.lock().unwrap();
        let Some((playing, since)) = *held else { return state };
        let wanted = if playing { PLAYING } else { PAUSED };
        let settled = state == wanted || !matches!(state, PLAYING | PAUSED);
        if settled || since.elapsed() > Duration::from_secs(2) {
            *held = None;
            return state;
        }
        wanted
    }
}

pub struct Audio {
    tx: Sender<Command>,
    pub status: Arc<Status>,
}

impl Audio {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Status::default());
        let shared = status.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(rx, shared))
            .expect("cannot start the audio thread");
        Audio { tx, status }
    }

    pub fn load(&self, input: Input, generation: u64) {
        self.status.generation.store(generation, Ordering::SeqCst);
        self.status.state.store(LOADING, Ordering::SeqCst);
        self.status.position_ms.store(0, Ordering::SeqCst);
        self.status.duration_ms.store(0, Ordering::SeqCst);
        self.status.prepared.store(0, Ordering::SeqCst);
        let _ = self.tx.send(Command::Load { input, generation });
    }
    /// Opens the song after this one in the background, so a crossfade can
    /// start it without a wait. `token` names this call in `prepared`.
    pub fn prepare(&self, input: Input, token: u64) {
        self.prepare_at(input, token, 0.0);
    }
    /// As `prepare`, with the song already `from` seconds in, for a plan
    /// whose `in_from` that is.
    pub fn prepare_at(&self, input: Input, token: u64, from: f64) {
        self.status.prepared.store(0, Ordering::SeqCst);
        let _ = self.tx.send(Command::Prepare { input, token, from });
    }
    /// Mixes from the playing song into the prepared one by `plan`. The new
    /// song is reported under `generation` from now on. Call only once
    /// `prepared` shows `token`.
    pub fn crossfade(&self, token: u64, generation: u64, plan: Transition) {
        self.status.generation.store(generation, Ordering::SeqCst);
        self.status
            .position_ms
            .store((plan.in_from * 1000.0) as u64, Ordering::SeqCst);
        self.status.duration_ms.store(0, Ordering::SeqCst);
        let _ = self.tx.send(Command::Crossfade { token, plan });
    }
    /// Plays the prepared song straight after this one ends. `gain` is its
    /// levelling gain. Call only once `prepared` shows `token`.
    pub fn follow(&self, token: u64, gain: f32) {
        let _ = self.tx.send(Command::Follow { token, gain });
    }
    /// Calls off a `follow`, as when the queue changes.
    pub fn unfollow(&self) {
        let _ = self.tx.send(Command::Follow { token: 0, gain: 1.0 });
    }
    /// A song that started through `follow` now belongs to `generation`.
    pub fn adopt(&self, generation: u64) {
        self.status.generation.store(generation, Ordering::SeqCst);
    }
    /// Sets the levelling gain of the song under `generation`, on top of
    /// the volume. Ignored once another song has started.
    pub fn gain(&self, generation: u64, gain: f32) {
        let _ = self.tx.send(Command::Gain { generation, gain });
    }
    pub fn play(&self) {
        let _ = self.tx.send(Command::Play);
    }
    pub fn pause(&self) {
        let _ = self.tx.send(Command::Pause);
    }
    /// The system's outputs changed (headphones or a car connected or
    /// gone): plays on through the default output as it is now. On Android
    /// the default output keeps one name whatever it routes to, and a
    /// stream on a device that left (Android Auto, say) goes silent rather
    /// than following, so the app says when to move.
    pub fn reopen_output(&self) {
        let _ = self.tx.send(Command::Reopen);
    }
    pub fn seek(&self, seconds: f32) {
        let _ = self.tx.send(Command::Seek(seconds));
    }
    /// The playback speed, 1.0 being normal. Only for the speaker on this
    /// device: a Cast device plays at its own pace.
    pub fn speed(&self, speed: f32) {
        let _ = self.tx.send(Command::Speed(speed));
    }
    pub fn volume(&self, volume: f32) {
        let _ = self.tx.send(Command::Volume(volume));
    }
    /// Fades the music out to silence `at` this time (`sleep::fade`),
    /// whatever plays by then; the app pauses it there. With None, or a later
    /// time, it comes back within a second.
    pub fn sleep_at(&self, at: Option<Instant>) {
        let _ = self.tx.send(Command::SleepAt(at));
    }
    /// Plays into `pipe` for a Cast device, or with None, here again. The
    /// song playing carries on where it was.
    pub fn route(&self, pipe: Option<Arc<Pipe>>) {
        let _ = self.tx.send(Command::Route(pipe));
    }
    pub fn stop(&self) {
        self.status.prepared.store(0, Ordering::SeqCst);
        let _ = self.tx.send(Command::Stop);
    }
}

/// Where the mixer plays: the sound card, or the stream a Cast device
/// pulls.
enum Out {
    Device(Sink),
    Cast { pipe: Arc<Pipe>, feed: u64 },
}

/// Where to move the mixer to.
enum Target<'a> {
    Device(&'a Arc<DynamicMixerController<f32>>),
    Cast(&'a Arc<Pipe>),
}

impl Out {
    /// Plays `mixer` on `to`, and stops whatever pulled it before.
    fn attach(mixer: &Arc<Mixer>, rate: u32, to: Target, volume: f32, paused: bool) -> Result<Out, String> {
        let take = || {
            let id = mixer.owner.fetch_add(1, Ordering::SeqCst) + 1;
            Handoff::new(mixer.clone(), id, rate)
        };
        match to {
            Target::Device(device) => {
                let (sink, queue) = Sink::new_idle();
                device.add(queue);
                sink.set_volume(volume);
                if paused {
                    sink.pause();
                }
                // The old output stops pulling before the new one starts.
                sink.append(take());
                Ok(Out::Device(sink))
            }
            Target::Cast(pipe) => {
                pipe.set_paused(paused);
                let feed = pipe.attach(Box::new(take()));
                Ok(Out::Cast {
                    pipe: pipe.clone(),
                    feed,
                })
            }
        }
    }

    fn play(&self) {
        match self {
            Out::Device(sink) => sink.play(),
            Out::Cast { pipe, .. } => pipe.set_paused(false),
        }
    }

    fn pause(&self) {
        match self {
            Out::Device(sink) => sink.pause(),
            Out::Cast { pipe, .. } => pipe.set_paused(true),
        }
    }

    fn is_paused(&self) -> bool {
        match self {
            Out::Device(sink) => sink.is_paused(),
            Out::Cast { pipe, .. } => pipe.paused(),
        }
    }

    /// Whether the mixer has run out: the song ended with nothing after.
    fn empty(&self) -> bool {
        match self {
            Out::Device(sink) => sink.empty(),
            Out::Cast { pipe, feed } => !pipe.has(*feed),
        }
    }

    fn speed(&self, speed: f32) {
        if let Out::Device(sink) = self {
            sink.set_speed(speed.clamp(0.5, 2.0));
        }
    }

    fn seek(&self, to: Duration) {
        match self {
            Out::Device(sink) => {
                let _ = sink.try_seek(to);
            }
            Out::Cast { pipe, feed } => pipe.seek(*feed, to),
        }
    }

    /// The Cast device has a volume of its own, which the app sets.
    fn set_volume(&self, volume: f32) {
        if let Out::Device(sink) = self {
            sink.set_volume(volume);
        }
    }

    /// How long what is heard trails what the mixer has made.
    fn lag(&self) -> Duration {
        match self {
            Out::Device(_) => OUTPUT_BUFFER,
            Out::Cast { pipe, .. } => pipe.lead(),
        }
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        if let Out::Cast { pipe, feed } = self {
            pipe.detach(*feed);
        }
    }
}

/// The song playing through the mixer, and how to reach it.
struct Playing {
    out: Out,
    /// The mixer behind the output, kept so it can move to another.
    mixer: Arc<Mixer>,
    /// The mixer's sample rate. Songs prepared for it open at this rate,
    /// even after a move to a device that runs at another.
    rate: u32,
    mix: Sender<mix::Command>,
    monitor: Arc<mix::Monitor>,
    /// The length of the song armed to follow, by its token.
    follow_length: Option<(u64, Option<Duration>)>,
}

impl Playing {
    fn send(&self, command: mix::Command) {
        let _ = self.mix.send(command);
    }

    /// Carries on through `to` from where the old output left off. A song
    /// mixed at another rate is resampled by the sink.
    fn move_to(&mut self, to: Target, volume: f32) -> Result<(), String> {
        let paused = self.out.is_paused();
        self.out = Out::attach(&self.mixer, self.rate, to, volume, paused)?;
        Ok(())
    }
}

/// How many samples a sink takes from the mixer at a time: about 5 ms.
/// Even, so a move between devices never splits a stereo frame.
const HANDOFF: usize = 512;

/// The mixer, shared by the sink that plays it now and any it moves to.
struct Mixer {
    mix: Mutex<mix::Mix>,
    /// The `Handoff` allowed to pull. Older ones end.
    owner: AtomicU64,
    /// When a sink last pulled from it, in `clock_ms`. Stops moving when
    /// the output underneath has died.
    pulled_ms: AtomicU64,
    /// A sink is inside a pull right now, which can wait on the network
    /// while a stream buffers: alive, however long it takes.
    pulling: AtomicBool,
    /// Pause, play, a skip and a seek fade, so none of them clicks. Kept
    /// here so a move to another output carries on from it.
    fader: Fader,
    sleep: Arc<SleepFade>,
    /// Only the handoff that pulls ever takes the lock.
    equaliser: Mutex<crate::equaliser::Equaliser>,
}

/// Whether the sound is faded in (heard) or out (silent), how long the
/// fade between takes, and how far in it is now (an f32's bits).
struct Fader {
    on: AtomicBool,
    ms: AtomicU32,
    level: AtomicU32,
}

/// How long pause and play take to fade out and in.
const PAUSE_FADE_MS: u32 = 150;
/// How long a skip or a seek takes to fade the old sound out and the new in.
const CUT_FADE_MS: u32 = 50;

impl Fader {
    fn new(level: f32) -> Fader {
        Fader { on: AtomicBool::new(true), ms: AtomicU32::new(CUT_FADE_MS), level: AtomicU32::new(level.to_bits()) }
    }

    fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Fades the sound in or out over `ms`. Fading out, waits until it is
    /// silent, so what is stopped or cut next makes no click. Nothing pulls
    /// a paused output, so there it goes silent at once.
    fn fade(&self, on: bool, ms: u32, paused: bool) {
        self.ms.store(ms, Ordering::Relaxed);
        self.on.store(on, Ordering::Relaxed);
        if on {
            return;
        }
        if paused {
            self.level.store(0f32.to_bits(), Ordering::Relaxed);
            return;
        }
        // A dead output never gets there: never waited on for long.
        let until = Instant::now() + Duration::from_millis(ms as u64 + 100);
        while self.level() > 0.0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Scales a chunk just taken from the mix by the fade, a step a frame.
    fn shape(&self, chunk: &mut [f32], rate: u32) {
        let target = if self.on.load(Ordering::Relaxed) { 1.0 } else { 0.0 };
        let mut level = self.level();
        if level == target {
            if target == 0.0 {
                chunk.fill(0.0);
            }
            return;
        }
        let step = 1000.0 / (rate as f32 * self.ms.load(Ordering::Relaxed).max(1) as f32);
        for frame in chunk.chunks_mut(2) {
            level = if target > level { (level + step).min(target) } else { (level - step).max(target) };
            // Eased, so the ends of the fade are soft too.
            let gain = level * level * (3.0 - 2.0 * level);
            for sample in frame {
                *sample *= gain;
            }
        }
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }
}

/// The sleep timer's fade. One for the engine, shared by every song's mixer,
/// so a skip carries on fading. It scales the sound after everything else, a
/// Cast device's stream too, and leaves the volume set as it is.
struct SleepFade {
    /// When the music is to be silent. None with no timer.
    at: Mutex<Option<Instant>>,
    /// The gain now (an f32's bits), which follows the timer's a step a frame.
    level: AtomicU32,
}

/// How long the sound takes to come all the way back when the timer is
/// turned off, or given more time, as it fades.
const SLEEP_BACK_MS: f32 = 1000.0;

impl SleepFade {
    fn new() -> SleepFade {
        SleepFade { at: Mutex::new(None), level: AtomicU32::new(1f32.to_bits()) }
    }

    fn set(&self, at: Option<Instant>) {
        *self.at.lock().unwrap_or_else(|e| e.into_inner()) = at;
    }

    fn target(&self) -> f32 {
        let at = *self.at.lock().unwrap_or_else(|e| e.into_inner());
        at.map_or(1.0, |at| crate::sleep::fade(at.saturating_duration_since(Instant::now())))
    }

    /// Straight to where the timer has it, for sound about to start.
    fn snap(&self) {
        self.level.store(self.target().to_bits(), Ordering::Relaxed);
    }

    fn shape(&self, chunk: &mut [f32], rate: u32) {
        let level = f32::from_bits(self.level.load(Ordering::Relaxed));
        let target = self.target();
        if chunk.is_empty() || (level == 1.0 && target == 1.0) {
            return;
        }
        let frames = chunk.len().div_ceil(2) as f32;
        let most = frames * 1000.0 / (rate as f32 * SLEEP_BACK_MS);
        let end = target.clamp(level - most, level + most);
        for (n, frame) in chunk.chunks_mut(2).enumerate() {
            let gain = level + (end - level) * (n + 1) as f32 / frames;
            for sample in frame {
                *sample *= gain;
            }
        }
        self.level.store(end.to_bits(), Ordering::Relaxed);
    }
}

/// Milliseconds since the engine first asked, for `Mixer::pulled_ms` and
/// the time stamp on the engine's place.
pub(crate) fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// How long a playing song may go unpulled before its output counts as
/// dead and is opened again.
const STALLED_MS: u64 = 600;

/// One sink's hold on the mixer. It reads a few milliseconds at a time,
/// so the lock is rare.
struct Handoff {
    mixer: Arc<Mixer>,
    id: u64,
    rate: u32,
    chunk: Vec<f32>,
    at: usize,
    ended: bool,
    /// For `timing`: when the last chunk was taken, and the last minute's
    /// worst wait, fill and gap.
    pulled: Option<Instant>,
    worst: timing::Worst,
}

impl Handoff {
    fn new(mixer: Arc<Mixer>, id: u64, rate: u32) -> Handoff {
        Handoff {
            mixer,
            id,
            rate,
            chunk: Vec::with_capacity(HANDOFF),
            at: 0,
            ended: false,
            pulled: None,
            worst: timing::Worst::default(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, mix::Mix> {
        self.mixer.mix.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Iterator for Handoff {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at == self.chunk.len() {
            if self.ended || self.mixer.owner.load(Ordering::Relaxed) != self.id {
                return None;
            }
            self.mixer.pulling.store(true, Ordering::Relaxed);
            let mut chunk = std::mem::take(&mut self.chunk);
            chunk.clear();
            let asked = timing::on().then(Instant::now);
            {
                let mut mix = self.lock();
                let got = asked.map(|_| Instant::now());
                chunk.extend((&mut *mix).take(HANDOFF));
                drop(mix);
                if let (Some(asked), Some(got)) = (asked, got) {
                    let done = Instant::now();
                    self.worst.note(self.pulled, asked, got, done);
                    self.pulled = Some(done);
                }
            }
            self.mixer.equaliser.lock().unwrap_or_else(|e| e.into_inner()).shape(&mut chunk, self.rate);
            self.mixer.fader.shape(&mut chunk, self.rate);
            self.mixer.sleep.shape(&mut chunk, self.rate);
            self.mixer.pulled_ms.store(clock_ms(), Ordering::Relaxed);
            self.mixer.pulling.store(false, Ordering::Relaxed);
            self.ended = chunk.len() < HANDOFF;
            self.chunk = chunk;
            self.at = 0;
            if self.chunk.is_empty() {
                return None;
            }
        }
        let sample = self.chunk[self.at];
        self.at += 1;
        Some(sample)
    }
}

impl rodio::Source for Handoff {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        2
    }

    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), rodio::source::SeekError> {
        // What was read ahead belongs to the old position.
        self.at = self.chunk.len();
        self.lock().try_seek(position)
    }
}

impl crate::cast::Feed for Handoff {
    fn fill(&mut self, out: &mut [f32]) -> usize {
        for (n, slot) in out.iter_mut().enumerate() {
            match self.next() {
                Some(sample) => *slot = sample,
                None => return n,
            }
        }
        out.len()
    }

    fn seek(&mut self, to: Duration) {
        let _ = rodio::Source::try_seek(self, to);
    }
}

fn run(rx: mpsc::Receiver<Command>, status: Arc<Status>) {
    // The device opens on first play, so an idle app holds no audio handle.
    let mut output: Option<Output> = None;
    // When the default device was last checked. A new default takes over
    // the song playing.
    let mut checked = Instant::now();
    // When a stalled output was last opened again (see the loop's end).
    let mut revived = Instant::now();
    let mut playing: Option<Playing> = None;
    // The next song, opened ahead for a crossfade, its `prepare` token and
    // how far in it is.
    let mut next: Option<(u64, crate::decode::Track, f64)> = None;
    // The latest `prepare` token. Songs opened for older ones are dropped.
    let mut wanted = 0u64;
    // Songs open on their own threads, as a stream can take seconds to
    // start, and hand themselves back here.
    let (opened_tx, opened_rx) = mpsc::channel::<(u64, Result<(crate::decode::Track, f64), String>)>();
    // Songs the mixer is done with, freed here rather than in the callback.
    let (done_tx, done_rx) = mpsc::channel::<mix::Deck>();
    let mut volume = 1.0f32;
    let sleep = Arc::new(SleepFade::new());
    // The Cast device's stream, while casting. Songs play into it in place
    // of the sound card, at its rate.
    let mut cast: Option<Arc<Pipe>> = None;
    let fail = |status: &Status, message: String| {
        *status.error.lock().unwrap() = message;
        status.state.store(FAILED, Ordering::SeqCst);
    };
    let length_ms = |track: &crate::decode::Track| {
        rodio::Source::total_duration(track).map_or(0, |l| l.as_millis() as u64)
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Command::Load { input, generation }) => {
                // A song cut off as it plays fades out, and the next in.
                let cut = playing.as_ref().is_some_and(|p| !p.out.is_paused() && !p.out.empty());
                if let Some(p) = playing.as_ref().filter(|_| cut) {
                    p.mixer.fader.fade(false, CUT_FADE_MS, false);
                }
                playing = None;
                next = None;
                wanted = 0;
                if generation != status.generation.load(Ordering::SeqCst) {
                    continue; // A newer track was requested while we waited.
                }
                if output.is_none() && cast.is_none() {
                    match open_output() {
                        Ok(opened) => output = Some(opened),
                        Err(e) => {
                            fail(&status, format!("No audio output: {e}"));
                            continue;
                        }
                    }
                }
                let (target, rate) = match (&cast, &output) {
                    (Some(pipe), _) => (Target::Cast(pipe), pipe.rate()),
                    (None, Some(o)) => (Target::Device(&o.mixer), o.rate),
                    (None, None) => unreachable!("opened above"),
                };
                let opened = open_track(input, rate).and_then(|track| {
                    status.duration_ms.store(length_ms(&track), Ordering::SeqCst);
                    sleep.snap();
                    start(target, rate, track, volume, done_tx.clone(), cut, sleep.clone())
                });
                match opened {
                    Ok(started) => {
                        playing = Some(started);
                        status.state.store(PLAYING, Ordering::SeqCst);
                    }
                    Err(message) => fail(&status, message),
                }
            }
            Ok(Command::Prepare { input, token, from }) => {
                wanted = token;
                next = None;
                // A song armed to follow was the old next one.
                if let Some(p) = &mut playing {
                    p.send(mix::Command::Unfollow);
                    p.follow_length = None;
                }
                // Only asked for while a song plays. It opens at the
                // mixer's rate, which a device change leaves as it was.
                if let Some(p) = &playing {
                    let (rate, opened) = (p.rate, opened_tx.clone());
                    std::thread::Builder::new()
                        .name("prepare".into())
                        .spawn(move || {
                            let song = open_track(input, rate).map(|mut track| {
                                let there = from > 0.0 && rodio::Source::try_seek(&mut track, Duration::from_secs_f64(from)).is_ok();
                                (track, if there { from } else { 0.0 })
                            });
                            let _ = opened.send((token, song));
                        })
                        .expect("cannot start the prepare thread");
                }
            }
            Ok(Command::Crossfade { token, mut plan }) => {
                status.prepared.store(0, Ordering::SeqCst);
                let ready = next.take().filter(|(t, ..)| *t == token);
                match (ready, &mut playing) {
                    (Some((_, track, from)), Some(p)) => {
                        status.duration_ms.store(length_ms(&track), Ordering::SeqCst);
                        p.send(mix::Command::Unfollow);
                        p.follow_length = None;
                        let mut deck = mix::Deck::new(Box::new(track), 1.0);
                        if from != 0.0 && plan.in_from == from {
                            deck.starts_at(from);
                        } else if plan.in_from != from {
                            if let Err(message) = deck.seek(plan.in_from) {
                                // Not lined up any more, so a plain fade.
                                eprintln!("crossfade: {message}");
                                plan = Transition::fade(plan.length);
                            }
                        }
                        // The app sends the new song's gain straight after.
                        p.send(mix::Command::start(deck, plan, p.rate));
                    }
                    // The app checks `prepared` first, so this is a race lost
                    // to another command. The player retries the song afresh.
                    _ => {
                        playing = None;
                        fail(&status, format!("{STREAM_FAILED}: the next song was not ready"));
                    }
                }
            }
            Ok(Command::Play) => {
                // Closed while paused (see Pause): the output opens as it is
                // now and the song moves onto it, still paused.
                if playing.is_some() && output.is_none() && cast.is_none() {
                    match open_output() {
                        Ok(opened) => {
                            if let Some(p) = &mut playing {
                                if let Err(e) = p.move_to(Target::Device(&opened.mixer), volume) {
                                    eprintln!("audio output: {e}");
                                }
                            }
                            output = Some(opened);
                            checked = Instant::now();
                        }
                        Err(e) => {
                            playing = None;
                            fail(&status, format!("No audio output: {e}"));
                        }
                    }
                }
                if let Some(p) = &playing {
                    if p.out.is_paused() {
                        sleep.snap();
                    }
                    // Paused, nothing pulled; that wasn't a dead output.
                    p.mixer.pulled_ms.store(clock_ms(), Ordering::Relaxed);
                    p.mixer.fader.fade(true, PAUSE_FADE_MS, false);
                    p.out.play();
                    status.state.store(PLAYING, Ordering::SeqCst);
                }
            }
            Ok(Command::Pause) => {
                if let Some(p) = &playing {
                    status.state.store(PAUSED, Ordering::SeqCst);
                    p.mixer.fader.fade(false, PAUSE_FADE_MS, p.out.is_paused());
                    p.out.pause();
                    // On a phone the output closes while paused. A paused
                    // song still kept its stream running, in silence, and
                    // Bluetooth earbuds go by the stream: they took it as
                    // still playing, so their next press sent pause again
                    // and only the one after it played.
                    if CLOSE_WHEN_PAUSED && cast.is_none() {
                        output = None;
                    }
                }
            }
            Ok(Command::Speed(speed)) => {
                if let Some(p) = &playing {
                    p.out.speed(speed);
                }
            }
            Ok(Command::Seek(seconds)) => {
                // A seek during a crossfade cuts the old song off. The new
                // one plays on at full volume.
                if let Some(p) = &playing {
                    let to = Duration::from_secs_f32(seconds.max(0.0));
                    if output.is_none() && cast.is_none() {
                        // Paused with the output closed: nothing pulls the
                        // sink to carry a seek out (it would wait forever),
                        // so the mixer is moved itself. The sink it gets on
                        // play starts from there.
                        let mut mix = p.mixer.mix.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = rodio::Source::try_seek(&mut *mix, to);
                    } else {
                        let paused = p.out.is_paused();
                        p.mixer.fader.fade(false, CUT_FADE_MS, paused);
                        p.out.seek(to);
                        // Paused, it fades in on play.
                        if !paused {
                            p.mixer.fader.fade(true, CUT_FADE_MS, false);
                        }
                    }
                }
            }
            Ok(Command::Route(Some(pipe))) => {
                // The stream runs at the rate the playing song is mixed at,
                // so it carries on without resampling. Songs after it open
                // at that rate too.
                let rate = playing
                    .as_ref()
                    .map(|p| p.rate)
                    .or(output.as_ref().map(|o| o.rate))
                    .unwrap_or(48_000);
                pipe.set_rate(rate);
                if let Some(p) = &mut playing {
                    if let Err(e) = p.move_to(Target::Cast(&pipe), volume) {
                        eprintln!("cast: {e}");
                    }
                }
                cast = Some(pipe);
            }
            Ok(Command::Route(None)) => {
                if cast.take().is_some() {
                    status.lag_ms.store(0, Ordering::SeqCst);
                    if output.is_none() {
                        output = open_output().map_err(|e| eprintln!("audio output: {e}")).ok();
                    }
                    if let Some(p) = &mut playing {
                        let moved = match &output {
                            Some(o) => p.move_to(Target::Device(&o.mixer), volume),
                            None => Err("no output device".into()),
                        };
                        if let Err(e) = moved {
                            playing = None;
                            fail(&status, format!("No audio output: {e}"));
                        }
                    }
                }
            }
            Ok(Command::Follow { token, gain }) => {
                let Some(p) = &mut playing else {
                    continue;
                };
                if token == 0 {
                    p.send(mix::Command::Unfollow);
                    p.follow_length = None;
                } else if let Some((_, track, _)) = next.take().filter(|(t, ..)| *t == token) {
                    p.follow_length = Some((token, rodio::Source::total_duration(&track)));
                    let deck = mix::Deck::new(Box::new(track), gain);
                    p.send(mix::Command::Follow { deck, token });
                }
            }
            Ok(Command::Gain { generation, gain }) => {
                if generation == status.generation.load(Ordering::SeqCst) {
                    if let Some(p) = &playing {
                        p.send(mix::Command::Gain(gain));
                    }
                }
            }
            Ok(Command::Volume(v)) => {
                volume = v.clamp(0.0, 1.0);
                if let Some(p) = &playing {
                    p.out.set_volume(volume);
                }
            }
            Ok(Command::SleepAt(at)) => sleep.set(at),
            // Unopened, the next play opens the default as it is then; while
            // casting, the phone's own output isn't in use.
            Ok(Command::Reopen) if output.is_some() && cast.is_none() => match open_output() {
                Ok(moved) => {
                    if let Some(p) = &mut playing {
                        if let Err(e) = p.move_to(Target::Device(&moved.mixer), volume) {
                            eprintln!("audio output: {e}");
                        }
                    }
                    output = Some(moved);
                    checked = Instant::now();
                }
                Err(e) => eprintln!("audio output: {e}"),
            },
            Ok(Command::Reopen) => {}
            Ok(Command::Stop) => {
                playing = None;
                next = None;
                wanted = 0;
                // As in Pause: left open it plays silence for as long as
                // nothing else is loaded (a guest on the host's speaker).
                if CLOSE_WHEN_PAUSED && cast.is_none() {
                    output = None;
                }
                status.state.store(IDLE, Ordering::SeqCst);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while done_rx.try_recv().is_ok() {}
        while let Ok((token, opened)) = opened_rx.try_recv() {
            // Dropping an older song stops its download.
            if token != wanted {
                continue;
            }
            match opened {
                Ok((track, from)) => {
                    status.prepared_duration_ms.store(length_ms(&track), Ordering::SeqCst);
                    next = Some((token, track, from));
                    status.prepared.store(token, Ordering::SeqCst);
                }
                // The song ends and the next starts as it did without
                // crossfade, which shows any error then.
                Err(message) => eprintln!("crossfade: {message}"),
            }
        }
        // While casting the sound card is not in use, so its changes wait.
        if output.is_some() && cast.is_none() && checked.elapsed() >= Duration::from_secs(1) {
            checked = Instant::now();
            let now = default_output_name();
            let current = output.as_ref().map(|o| o.name.as_str());
            // With no device at all, the old stream stays until one appears.
            if now.is_some() && now.as_deref() != current {
                match open_output() {
                    Ok(moved) => {
                        if let Some(p) = &mut playing {
                            if let Err(e) = p.move_to(Target::Device(&moved.mixer), volume) {
                                eprintln!("audio output: {e}");
                            }
                        }
                        output = Some(moved);
                    }
                    Err(e) => eprintln!("audio output: {e}"),
                }
            }
        }
        let Some(p) = &mut playing else {
            continue;
        };
        // A song playing that nothing has pulled from for a moment: its
        // output died under it. Android disconnects an AAudio stream when
        // the route changes (another app's voice input or call taking the
        // audio, say) rather than moving it, which left the song "playing"
        // in silence. It moves onto the default output as it is now, tried
        // again each second until one runs.
        let stalled = cast.is_none()
            && !p.out.is_paused()
            && status.state.load(Ordering::SeqCst) == PLAYING
            && !p.mixer.pulling.load(Ordering::Relaxed)
            && clock_ms().saturating_sub(p.mixer.pulled_ms.load(Ordering::Relaxed)) > STALLED_MS;
        if stalled && revived.elapsed() >= Duration::from_secs(1) {
            revived = Instant::now();
            match open_output() {
                Ok(moved) => {
                    match p.move_to(Target::Device(&moved.mixer), volume) {
                        Ok(()) => eprintln!("audio output: stalled, opened again on {}", moved.name),
                        Err(e) => eprintln!("audio output: {e}"),
                    }
                    output = Some(moved);
                    checked = Instant::now();
                }
                Err(e) => eprintln!("audio output: stalled, and could not open again: {e}"),
            }
            // Its new stream gets the same moment to start.
            p.mixer.pulled_ms.store(clock_ms(), Ordering::Relaxed);
        }
        // The armed song started the moment the last one ended.
        let followed = p.monitor.followed.swap(0, Ordering::SeqCst);
        if followed != 0 {
            let length = p
                .follow_length
                .take()
                .filter(|(t, _)| *t == followed)
                .and_then(|(_, l)| l);
            status.prepared.store(0, Ordering::SeqCst);
            status
                .duration_ms
                .store(length.map_or(0, |l| l.as_millis() as u64), Ordering::SeqCst);
            status.followed.store(followed, Ordering::SeqCst);
        }
        status
            .position_at_ms
            .store(p.monitor.position_at_ms.load(Ordering::Relaxed), Ordering::SeqCst);
        status
            .position_ms
            .store(p.monitor.position_ms.load(Ordering::Relaxed), Ordering::SeqCst);
        status
            .lag_ms
            .store(p.out.lag().as_millis() as u64, Ordering::SeqCst);
        status
            .mix_length_ms
            .store(p.monitor.mix_length_ms.load(Ordering::Relaxed), Ordering::SeqCst);
        status
            .mix_elapsed_ms
            .store(p.monitor.mix_elapsed_ms.load(Ordering::Relaxed), Ordering::SeqCst);
        status
            .mix_settled_ms
            .store(p.monitor.mix_settled_ms.load(Ordering::Relaxed), Ordering::SeqCst);
        for (shown, made) in status.mix_heard.iter().zip(&p.monitor.mix_heard) {
            shown.store(made.load(Ordering::Relaxed), Ordering::SeqCst);
        }
        if p.out.empty() && status.state.load(Ordering::SeqCst) == PLAYING {
            status.state.store(ENDED, Ordering::SeqCst);
        }
    }
}

/// Opens a track for the decoder. Blocks until its first bytes arrive.
fn open_track(input: Input, rate: u32) -> Result<crate::decode::Track, String> {
    open_track_with(input, rate, RESCUES)
}

/// `open_track`, going over to another file of the song at most `rescues`
/// times.
fn open_track_with(input: Input, rate: u32, rescues: u32) -> Result<crate::decode::Track, String> {
    match input {
        Input::Http {
            url,
            headers,
            cache_as,
        } => {
            let source = HttpSource::open(url, headers, cache_as.clone());
            let song = cache_as.clone();
            let shared = source.shared.clone();
            let stand_in = Arc::new(crate::decode::StandIn::default());
            if rescues > 0 {
                *shared.rescue.lock().unwrap() = Some(Rescue {
                    stand_in: stand_in.clone(),
                    rate,
                    cache_as,
                    reader: source.cancel.as_ref().map(Arc::downgrade).unwrap_or_default(),
                    after: rescues - 1,
                });
            }
            let spare = source.reader();
            let (listener, spare_listener) = (source.listener(), source.listener());
            open_streamed(source, spare, rate)
                .map(|mut track| {
                    track.stand_by(stand_in);
                    track.sing_along(VoiceDown::new(song, Box::new(move || open_streamed(listener, spare_listener, 0))));
                    track
                })
                .map_err(|e| {
                    // A failed download looks like a broken file
                    // to the decoder. Report the download error.
                    shared.buffer.lock().unwrap().error.clone().unwrap_or(e)
                })
        }
        Input::File(path) => {
            let opened = open_saved(&path, rate).map(|mut track| {
                let again = path.clone();
                track.sing_along(VoiceDown::new(crate::offline::song_of(&path), Box::new(move || open_saved(&again, 0))));
                track
            });
            // As a failed stream, so the song is picked up again, from YouTube.
            opened.map_err(|e| {
                crate::offline::discard_broken(&path);
                format!("{STREAM_FAILED}: {e}")
            })
        }
    }
}

fn open_saved(path: &std::path::Path, rate: u32) -> Result<crate::decode::Track, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Cannot open the saved song: {e}"))?;
    crate::decode::Track::open(Box::new(file), rate)
}

/// Opens a song still downloading. A file with its index at the end cannot
/// open from the head: `spare` tries again the slow way, reading it all.
fn open_streamed(source: HttpSource, spare: HttpSource, rate: u32) -> Result<crate::decode::Track, String> {
    open_from_head(source, rate).or_else(|_| crate::decode::Track::open(Box::new(spare), rate))
}

/// Opens a track from only the head of its file, so playback starts after the
/// first few kilobytes arrive.
fn open_from_head(source: HttpSource, rate: u32) -> Result<crate::decode::Track, String> {
    let opening = source.opening.clone();
    opening.store(true, Ordering::SeqCst);
    let track = crate::decode::Track::open(Box::new(source), rate);
    opening.store(false, Ordering::SeqCst);
    track
}

/// What finds a playing song another file: once YouTube has stopped serving
/// its own partway and no client has that one, or for better sound.
struct Rescue {
    stand_in: Arc<crate::decode::StandIn>,
    rate: u32,
    cache_as: Option<String>,
    /// Lets the bytes in hand be read once more, for as long as the song
    /// plays.
    reader: std::sync::Weak<Cancel>,
    /// How many more times the file it finds may itself be replaced.
    after: u32,
}

/// Files a song may go over to in one play, so one YouTube won't serve to
/// anyone ends rather than being opened again and again.
const RESCUES: u32 = 2;

/// How long before the bytes in hand run out the song goes over, in seconds:
/// a guess at where that is may be off by a second or two.
const HAND_OVER_BEFORE: f64 = 5.0;

impl Rescue {
    /// Opens the song's other file where `shared`'s will be left, lined up
    /// with it. Blocks: minutes of the song are usually still to play.
    fn find(&self, shared: &Arc<Shared>) -> Option<crate::decode::Ready> {
        use rodio::Source;
        let (stale, _) = shared.link()?;
        play_status::switching(&stale, Some(25));
        let fresh = crate::resolver::afresh(&stale)?;
        play_status::switching(&stale, Some(50));
        let links = (stale, fresh.url.clone());
        let input = Input::Http { url: fresh.url, headers: fresh.headers, cache_as: self.cache_as.clone() };
        let mut new = open_track_with(input, self.rate, self.after).ok()?;
        play_status::switching(&links.0, Some(75));
        let cancel = self.reader.upgrade()?;
        let mut old = open_from_head(HttpSource::over(shared.clone(), cancel), self.rate).ok()?;
        if !old.same_shape(&new) {
            return None;
        }
        let (have, total) = {
            let buffer = shared.buffer.lock().unwrap();
            (buffer.data.len() as f64, buffer.total? as f64)
        };
        let length = Some(fresh.duration as f64).filter(|d| *d > 0.0).or(old.total_duration().map(|d| d.as_secs_f64()))?;
        let runs_out = length * have / total;
        let from = (runs_out - HAND_OVER_BEFORE).max(runs_out / 2.0);
        let from = from.max(SLIP);
        let shift = shift_at(&mut old, &mut new, self.rate, from)?.unwrap_or(0.0);
        new.try_seek(Duration::from_secs_f64(from + shift)).ok()?;
        note(&format!("audio: another file of the song is ready to take over at {from:.1} s, {:.1} ms apart", shift * 1000.0));
        Some(crate::decode::Ready { track: new, from, shift, links })
    }

    /// The song at a higher rate, all here so that going over never waits for
    /// it, to take over shortly past where `shared`'s is playing. None where
    /// the two can't be lined up: the song then stays as it is. Blocks.
    fn better(&self, shared: &Arc<Shared>) -> Option<crate::decode::Ready> {
        use rodio::Source;
        let (now, _) = shared.link()?;
        let better = crate::resolver::better(&now)?;
        let links = (now, better.url.clone());
        let source = HttpSource::open(better.url, better.headers, None);
        let file = source.shared.clone();
        let song = self.cache_as.clone();
        let (spare, listener, spare_listener) = (source.reader(), source.listener(), source.listener());
        let mut new = open_streamed(source, spare, self.rate).ok()?;
        let mut buffer = file.buffer.lock().unwrap();
        while !buffer.done {
            if shared.stopped() {
                return None;
            }
            buffer = file.ready.wait_timeout(buffer, Duration::from_millis(250)).unwrap().0;
        }
        if buffer.error.is_some() || buffer.total != Some(buffer.data.len() as u64) {
            return None;
        }
        let bytes = song.is_some().then(|| buffer.data.clone());
        drop(buffer);
        if let (Some(bytes), Some(id)) = (bytes, &song) {
            crate::offline::store_cache(id, &bytes);
        }
        new.sing_along(VoiceDown::new(song, Box::new(move || open_streamed(listener, spare_listener, 0))));
        // Only listens, so the song's own place in the file isn't moved.
        let listener = HttpSource { shared: shared.clone(), position: 0, opening: Arc::default(), cancel: None };
        let mut old = open_from_head(listener, self.rate).ok()?;
        if !old.same_shape(&new) {
            return None;
        }
        let total = shared.buffer.lock().unwrap().total? as f64;
        let length = old.total_duration().map(|d| d.as_secs_f64()).or(Some(better.duration as f64)).filter(|d| *d > 0.0)?;
        // A quiet stretch can't be lined up, so a later one is tried.
        for _ in 0..BETTER_TRIES {
            let playing = length * shared.reading.load(Ordering::SeqCst) as f64 / total;
            let from = playing + BETTER_LEAD;
            if shared.stopped() || from + BETTER_LEAD > length {
                return None;
            }
            if let Some(shift) = shift_at(&mut old, &mut new, self.rate, from)? {
                new.try_seek(Duration::from_secs_f64(from + shift)).ok()?;
                note(&format!("audio: a better file of the song takes over at {from:.1} s, {:.1} ms apart", shift * 1000.0));
                return Some(crate::decode::Ready { track: new, from, shift, links });
            }
            std::thread::sleep(Duration::from_secs_f64(BETTER_LEAD));
        }
        None
    }
}

/// How far past where a song is playing its better file takes over, in
/// seconds: time to line the two up.
const BETTER_LEAD: f64 = 3.0;
const BETTER_TRIES: u32 = 10;

/// The furthest apart two encodings of a song are looked for, in seconds.
const SLIP: f64 = 0.06;

/// How much later `new` has the sound `old` has at `from`, in seconds. Two
/// encodings of a song can start a few milliseconds apart, enough to hear as
/// a click: a fifth of a second of the old one is looked for in the new, up
/// to `SLIP` either way. The inner None is for no likeness, as in silence.
fn shift_at(old: &mut crate::decode::Track, new: &mut crate::decode::Track, rate: u32, from: f64) -> Option<Option<f64>> {
    use rodio::Source;
    let channels = old.channels() as usize;
    let mono = |track: &mut crate::decode::Track, at: f64, seconds: f64| {
        track.try_seek(Duration::from_secs_f64(at)).ok()?;
        let samples: Vec<f32> = track.by_ref().take((seconds * rate as f64) as usize * channels).collect();
        Some(samples.chunks(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect::<Vec<f32>>())
    };
    let this = mono(old, from, 0.2)?;
    let later = mono(new, from - SLIP, 0.2 + 2.0 * SLIP)?;
    Some(crate::decode::lines_up(&this, &later).map(|at| at as f64 / rate as f64 - SLIP))
}

/// Plays `track` through a mixer on an output of its own. The songs after
/// it mix in on the same mixer.
fn start(
    target: Target,
    rate: u32,
    track: crate::decode::Track,
    volume: f32,
    done: Sender<mix::Deck>,
    fade_in: bool,
    sleep: Arc<SleepFade>,
) -> Result<Playing, String> {
    let (tx, rx) = mpsc::channel();
    let monitor = Arc::new(mix::Monitor::default());
    let deck = mix::Deck::new(Box::new(track), 1.0);
    let mixer = Arc::new(Mixer {
        mix: Mutex::new(mix::Mix::new(rate, deck, rx, monitor.clone(), done)),
        owner: AtomicU64::new(0),
        // Counts as pulled now, so a stream still starting isn't taken
        // for a dead one.
        pulled_ms: AtomicU64::new(clock_ms()),
        pulling: AtomicBool::new(false),
        fader: Fader::new(if fade_in { 0.0 } else { 1.0 }),
        sleep,
        equaliser: Mutex::default(),
    });
    let out = Out::attach(&mixer, rate, target, volume, false)?;
    Ok(Playing {
        out,
        mixer,
        rate,
        mix: tx,
        monitor,
        follow_length: None,
    })
}

/// How much sound the sound card holds ahead on Windows. Asked for
/// nothing, Windows gives about 10 ms, and any longer hold-up on the thread
/// that fills it is heard as a stutter: a game loading moves memory around
/// for tens of milliseconds at a time (43 ms seen as Fortnite opened).
/// What is heard trails the mixer by this much (`Out::lag`), so lyrics and
/// a Party allow for it.
pub const OUTPUT_BUFFER: Duration = Duration::from_millis(if cfg!(windows) { 120 } else { 0 });

/// How long after the mixer's place its sound is heard, in ms, as the
/// Android output stream measures it: Android's buffers and the output's
/// own delay (Bluetooth's included, as far as the device reports it). 0
/// until measured, and on other systems.
static HEARD_DELAY_MS: AtomicU32 = AtomicU32::new(0);

pub fn heard_delay_ms() -> u32 {
    HEARD_DELAY_MS.load(Ordering::Relaxed)
}

/// How often the Android output stream measures its delay.
#[cfg(target_os = "android")]
const MEASURE_EVERY: Duration = Duration::from_millis(500);

/// The Android output: Oboe's stream, opened as cpal opens it, filled from
/// the mixer. Opened here rather than through cpal so it can say how late
/// its sound is heard (`HEARD_DELAY_MS`): Oboe works that out from the
/// frame it last played and when, against the frames written since.
#[cfg(target_os = "android")]
struct Fill {
    source: Arc<Mutex<rodio::dynamic_mixer::DynamicMixer<f32>>>,
    measured: Option<Instant>,
}

#[cfg(target_os = "android")]
impl oboe::AudioOutputCallback for Fill {
    type FrameType = (f32, oboe::Stereo);

    fn on_audio_ready(
        &mut self,
        stream: &mut dyn oboe::AudioOutputStreamSafe,
        frames: &mut [(f32, f32)],
    ) -> oboe::DataCallbackResult {
        let mut source = self.source.lock().unwrap_or_else(|e| e.into_inner());
        for frame in frames.iter_mut() {
            *frame = (source.next().unwrap_or(0.0), source.next().unwrap_or(0.0));
        }
        drop(source);
        if self.measured.map_or(true, |at| at.elapsed() >= MEASURE_EVERY) {
            self.measured = Some(Instant::now());
            if let Ok(ms) = stream.calculate_latency_millis().map(|ms| ms.round()) {
                if ms > 0.0 {
                    HEARD_DELAY_MS.store(ms as u32, Ordering::Relaxed);
                }
            }
        }
        oboe::DataCallbackResult::Continue
    }
}

#[cfg(target_os = "android")]
type Stream = oboe::AudioStreamAsync<oboe::Output, Fill>;
#[cfg(not(target_os = "android"))]
type Stream = rodio::cpal::Stream;

#[cfg(target_os = "android")]
fn open_output() -> Result<Output, String> {
    use oboe::AudioStream;
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    let device = rodio::cpal::default_host().default_output_device().ok_or("no output device")?;
    let name = device.name().unwrap_or_default();
    let rate = device.default_output_config().map_err(|e| e.to_string())?.sample_rate().0;
    let (mixer, source) = rodio::dynamic_mixer::mixer::<f32>(2, rate);
    let mut stream = oboe::AudioStreamBuilder::default()
        .set_output()
        .set_f32()
        .set_stereo()
        .set_sample_rate(rate as i32)
        .set_callback(Fill { source: Arc::new(Mutex::new(source)), measured: None })
        .open_stream()
        .map_err(|e| e.to_string())?;
    stream.start().map_err(|e| e.to_string())?;
    Ok(Output { _stream: stream, mixer, rate, name })
}

/// Opens the default output device at its own rate and remembers that
/// rate, so the decoder can resample to it and rodio never has to. The
/// stream is opened here rather than by rodio, which always asks for the
/// smallest buffer, so it can hold `OUTPUT_BUFFER`.
#[cfg(not(target_os = "android"))]
fn open_output() -> Result<Output, String> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rodio::cpal::{BufferSize, SampleFormat};
    let device = rodio::cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let name = device.name().unwrap_or_default();
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let rate = supported.sample_rate().0;
    let format = supported.sample_format();
    let mut config = supported.config();
    let (mixer, source) = rodio::dynamic_mixer::mixer::<f32>(config.channels, rate);
    // The mixer's output, handed to whichever stream opens.
    let source = Arc::new(Mutex::new(source));
    let open = |config: &rodio::cpal::StreamConfig| -> Result<rodio::cpal::Stream, String> {
        let stream = match format {
            SampleFormat::F32 => play_into::<f32>(&device, config, source.clone()),
            SampleFormat::I16 => play_into::<i16>(&device, config, source.clone()),
            SampleFormat::I32 => play_into::<i32>(&device, config, source.clone()),
            SampleFormat::U16 => play_into::<u16>(&device, config, source.clone()),
            other => return Err(format!("sample format {other} not supported")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(stream)
    };
    let stream = if OUTPUT_BUFFER.is_zero() {
        open(&config)?
    } else {
        config.buffer_size = BufferSize::Fixed((rate as u64 * OUTPUT_BUFFER.as_millis() as u64 / 1000) as u32);
        // A device that won't hold that much plays with what it offers.
        open(&config).or_else(|_| {
            config.buffer_size = BufferSize::Default;
            open(&config)
        })?
    };
    Ok(Output {
        _stream: stream,
        mixer,
        rate,
        name,
    })
}

/// A stream on `device` filled from the mixer, in the device's sample type.
#[cfg(not(target_os = "android"))]
fn play_into<T>(
    device: &rodio::cpal::Device,
    config: &rodio::cpal::StreamConfig,
    source: Arc<Mutex<rodio::dynamic_mixer::DynamicMixer<f32>>>,
) -> Result<rodio::cpal::Stream, String>
where
    T: rodio::cpal::SizedSample + rodio::cpal::FromSample<f32>,
{
    use rodio::cpal::traits::DeviceTrait;
    // Only this stream's callback ever takes the lock.
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| {
                let mut source = source.lock().unwrap_or_else(|e| e.into_inner());
                for d in data.iter_mut() {
                    *d = T::from_sample(source.next().unwrap_or(0.0));
                }
            },
            |e| eprintln!("audio output: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Whether the output device closes while paused (see `Command::Pause`):
/// on Android, where a running stream keeps Bluetooth earbuds "playing".
const CLOSE_WHEN_PAUSED: bool = cfg!(target_os = "android");

/// An open output device.
struct Output {
    _stream: Stream,
    mixer: Arc<DynamicMixerController<f32>>,
    /// The device's own sample rate.
    rate: u32,
    /// Its name, to notice when the system default changes.
    name: String,
}

/// The name of the system's default output device, if there is one.
fn default_output_name() -> Option<String> {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    rodio::cpal::default_host().default_output_device()?.name().ok()
}

// ------------------------------------------------------------ HTTP source

#[derive(Default)]
struct Buffer {
    data: Vec<u8>,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
    /// A stretch fetched from the middle of the file for a seek past what
    /// the download in order has reached, so the song carries on from there
    /// at once instead of after everything before it has come.
    ahead: Option<Ahead>,
}

/// Bytes downloaded from `start` on, for a seek ahead of the download.
struct Ahead {
    start: u64,
    data: Vec<u8>,
    /// Which seek asked for it: the thread fetching it stops when another
    /// has, or when the download in order has joined it.
    id: u64,
    /// It has reached the end of the file.
    done: bool,
}

/// A seek this far past the bytes in hand starts a stretch of its own.
const AHEAD_GAP: u64 = 256 * 1024;

#[derive(Default)]
struct Shared {
    buffer: Mutex<Buffer>,
    ready: Condvar,
    cancelled: AtomicBool,
    /// YouTube stopped serving the file partway and nothing else has it.
    cut_off: AtomicBool,
    rescue: Mutex<Option<Rescue>>,
    /// Told the bytes so far and the whole size as the download goes.
    progress: Option<Box<dyn Fn(u64, u64) + Send + Sync>>,
    /// A song playing: a dropped connection is waited out and the download
    /// carries on from where it stopped, rather than the song failing.
    patient: bool,
    /// Set from outside to stop the download, as for a song fetched ahead
    /// that is no longer next.
    stop: Option<Arc<AtomicBool>>,
    /// The link the file comes from, and its headers: the download in
    /// order and a stretch fetched on a seek both use it, so a fresh link
    /// either one gets serves the other too.
    link: Mutex<Option<Link>>,
    /// Where the reader is in the file, so the download in order waits
    /// while the song plays from a stretch past it.
    reading: std::sync::atomic::AtomicU64,
    /// The last seek that asked for a stretch of its own.
    ahead_ids: std::sync::atomic::AtomicU64,
}

type Link = (String, Vec<(String, String)>);

impl Shared {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || self.stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst))
    }

    fn link(&self) -> Option<Link> {
        self.link.lock().unwrap().clone()
    }

    /// A link in place of `stale`, which YouTube stopped serving partway.
    /// Held locked while it is found, so when both fetches are refused only
    /// one asks; the other is handed what it found.
    fn relink(&self, stale: &str) -> Option<Link> {
        let mut link = self.link.lock().unwrap();
        if link.as_ref().is_some_and(|(url, _)| url != stale) {
            return link.clone();
        }
        play_status::switching(stale, Some(10));
        let fresh = crate::resolver::relink(stale)?;
        play_status::switched(stale, &fresh.url);
        *link = Some((fresh.url, fresh.headers));
        link.clone()
    }
}

/// Stops the download when the last reader of it goes away.
struct Cancel(Arc<Shared>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
    }
}

/// Fetches a whole track into memory. Blocks, so run it on a worker.
pub fn fetch_all(url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, String> {
    fetch_whole(url, headers, Shared::default())
}

/// `fetch_all`, given up (an error) once `stop` is set.
pub fn fetch_all_until(url: &str, headers: &[(String, String)], stop: Arc<AtomicBool>) -> Result<Vec<u8>, String> {
    fetch_whole(url, headers, Shared { stop: Some(stop), ..Shared::default() })
}

/// Downloads into `shared` to the end. Cut off where no client has the same
/// file, it starts over with another: half of each would not play.
fn fetch_whole(url: &str, headers: &[(String, String)], mut shared: Shared) -> Result<Vec<u8>, String> {
    if let Err(e) = download(url, headers, &shared) {
        let stale = shared.link().filter(|_| shared.cut_off.load(Ordering::SeqCst));
        let fresh = stale.and_then(|(stale, _)| crate::resolver::afresh(&stale)).ok_or(e)?;
        shared = Shared { stop: shared.stop, progress: shared.progress, ..Shared::default() };
        download(&fresh.url, &fresh.headers, &shared)?;
    }
    let buffer = shared.buffer.into_inner().unwrap();
    if buffer.data.is_empty() || buffer.total.is_some_and(|t| t != buffer.data.len() as u64) {
        return Err("The download stopped early".into());
    }
    Ok(buffer.data)
}

/// `fetch_all_until`, telling `progress` the bytes so far and the whole size.
pub fn fetch_all_with(
    url: &str,
    headers: &[(String, String)],
    progress: Box<dyn Fn(u64, u64) + Send + Sync>,
    stop: Arc<AtomicBool>,
) -> Result<Vec<u8>, String> {
    fetch_whole(url, headers, Shared { progress: Some(progress), stop: Some(stop), ..Shared::default() })
}

/// A `Read + Seek` view over a download that is still running. Reads block
/// until the bytes they need arrive.
pub struct HttpSource {
    shared: Arc<Shared>,
    position: u64,
    /// Set while the decoder opens the track. The source then says it
    /// cannot seek, so symphonia's MP4 reader stops at the first fragment.
    /// Otherwise it walks every fragment header in the file before it
    /// returns, and that waits for the whole download.
    opening: Arc<AtomicBool>,
    /// None for a listener, which the download neither waits nor goes on for.
    cancel: Option<Arc<Cancel>>,
}

impl HttpSource {
    pub fn open(url: String, headers: Vec<(String, String)>, cache_as: Option<String>) -> Self {
        let shared = Arc::new(Shared {
            // A song from a computer's library at home isn't waited out:
            // gone from the home network (out the door mid song), it fails,
            // and plays on from where it got to as streamed.
            patient: !crate::library_share::is_home(&url),
            link: Mutex::new(Some((url.clone(), headers.clone()))),
            ..Shared::default()
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                // Held until the whole song has gone to the analyzer below.
                let streaming = cache_as.as_deref().map(crate::offline::streaming);
                let result = download(&url, &headers, &worker);
                let mut rescue = worker.rescue.lock().unwrap().take();
                let link = worker.link().map(|(url, _)| url).unwrap_or_default();
                if let Some(rescue) = rescue.take_if(|_| worker.cut_off.load(Ordering::SeqCst) && !worker.cancelled.load(Ordering::SeqCst)) {
                    rescue.stand_in.coming(link.clone());
                    let cut_off = worker.clone();
                    let _ = std::thread::Builder::new().name("stand-in".into()).spawn(move || {
                        let found = rescue.find(&cut_off);
                        play_status::switching(&link, None);
                        rescue.stand_in.arrive(found);
                    });
                } else {
                    play_status::switching(&link, None);
                }
                let mut buffer = worker.buffer.lock().unwrap();
                buffer.done = true;
                buffer.error = result.err();
                worker.ready.notify_all();
                // Keep a whole track for next time. A skipped track stops
                // downloading and is not kept.
                let whole = buffer.error.is_none()
                    && !worker.cancelled.load(Ordering::SeqCst)
                    && buffer.total.is_some_and(|t| t == buffer.data.len() as u64);
                let bytes = (whole && cache_as.is_some()).then(|| buffer.data.clone());
                drop(buffer);
                if let (Some(bytes), Some(id)) = (bytes, cache_as) {
                    crate::offline::store_cache(&id, &bytes);
                }
                drop(streaming);
                // Only now, so the better file never holds up the song.
                if let Some(rescue) = rescue.filter(|_| whole) {
                    if let Some(better) = rescue.better(&worker) {
                        rescue.stand_in.arrive(Some(better));
                    }
                }
            })
            .expect("cannot start the download thread");
        let cancel = Arc::new(Cancel(shared.clone()));
        Self::over(shared, cancel)
    }

    /// A reader over a download, from the start.
    fn over(shared: Arc<Shared>, cancel: Arc<Cancel>) -> Self {
        HttpSource { shared, position: 0, opening: Arc::default(), cancel: Some(cancel) }
    }

    /// A seek to `target`. Past what has come and what a stretch already has
    /// by more than a little, the file is fetched from there too, so the
    /// song plays from the seek as soon as that first piece lands, on a slow
    /// connection too, and not once everything before it has come.
    fn fetch_from(&self, target: u64) {
        let id = {
            let mut buffer = self.shared.buffer.lock().unwrap();
            let Some(total) = buffer.total else { return };
            let have = buffer.data.len() as u64;
            if target >= total || target <= have + AHEAD_GAP {
                return;
            }
            // Covered by the stretch already coming, or about to be.
            if buffer.ahead.as_ref().is_some_and(|a| target >= a.start && target <= a.start + a.data.len() as u64 + AHEAD_GAP) {
                return;
            }
            let id = self.shared.ahead_ids.fetch_add(1, Ordering::SeqCst) + 1;
            buffer.ahead = Some(Ahead { start: target, data: Vec::new(), id, done: false });
            id
        };
        self.shared.ready.notify_all();
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name("download-ahead".into())
            .spawn(move || download_ahead(&shared, id, target));
    }

    /// A second reader over the same download, from the start.
    fn reader(&self) -> Self {
        HttpSource { shared: self.shared.clone(), position: 0, opening: Arc::default(), cancel: self.cancel.clone() }
    }

    /// A reader that only follows the download: it fetches nothing itself,
    /// and what it reads ends once the song has no reader of its own.
    fn listener(&self) -> Self {
        HttpSource { cancel: None, ..self.reader() }
    }
}

/// A request for `range` of the file at `url`, with its headers.
fn ranged(http: &ureq::Agent, url: &str, headers: &[(String, String)], range: &str) -> ureq::Request {
    let mut request = http.get(url).set("Range", range);
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("User-Agent")) {
        request = request.set("User-Agent", crate::innertube::USER_AGENT);
    }
    for (key, value) in headers {
        request = request.set(key, value);
    }
    request
}

/// Fetches in ranged chunks. YouTube throttles one long request hard but
/// serves short ranges at full speed.
fn download(url: &str, headers: &[(String, String)], shared: &Shared) -> Result<(), String> {
    let http = crate::innertube::agent(Duration::from_secs(20));
    let mut short = 0;
    shared.link.lock().unwrap().get_or_insert_with(|| (url.to_string(), headers.to_vec()));
    // A link YouTube stops serving partway (often at its first megabyte) is
    // swapped for a fresh one, from another client, and the song carries on
    // from the same byte. A few times at most, so a song YouTube won't play
    // at all still fails.
    let mut relinks = 0;
    loop {
        if shared.stopped() {
            return Ok(());
        }
        // While the song plays from a stretch fetched for a seek, that
        // stretch has the connection to itself.
        {
            let mut buffer = shared.buffer.lock().unwrap();
            while buffer
                .ahead
                .as_ref()
                .is_some_and(|a| !a.done && shared.reading.load(Ordering::SeqCst) >= a.start)
                && !shared.stopped()
            {
                buffer = shared.ready.wait_timeout(buffer, Duration::from_millis(250)).unwrap().0;
            }
        }
        // The bytes are kept in order from the start, so what is there says
        // where to carry on, after a dropped connection too.
        let offset = shared.buffer.lock().unwrap().data.len() as u64;
        let range = format!("bytes={offset}-{}", offset + CHUNK - 1);
        let Some((url, headers)) = shared.link() else { return Ok(()) };
        let response = match ranged(&http, &url, &headers, &range).call() {
            Ok(r) => r,
            // Past the end only when what is held reaches the song's length;
            // short of it the server is wrong, and ending here would end the
            // song partway through, so it is asked again like an empty answer.
            Err(ureq::Error::Status(416, _)) => match shared.buffer.lock().unwrap().total {
                Some(t) if offset < t => {
                    short += 1;
                    note(&format!("audio download: an answer was refused as past the end at {offset} of {t} bytes (http 416)"));
                    if !shared.patient || short > SHORT_TRIES {
                        return Err(format!("{STREAM_FAILED}: the download stopped at {offset} of {t} bytes"));
                    }
                    wait_to_retry(shared);
                    continue;
                }
                _ => return Ok(()),
            },
            // No connection: a song playing waits for it to come back.
            Err(ureq::Error::Transport(_)) if shared.patient => {
                wait_to_retry(shared);
                continue;
            }
            Err(e) => {
                let refused = matches!(e, ureq::Error::Status(403, _));
                let what = match &e {
                    ureq::Error::Status(403, _) => "refused".to_string(),
                    ureq::Error::Status(code, _) => format!("answered {code}"),
                    ureq::Error::Transport(_) => "couldn't be reached".to_string(),
                };
                play_status::trouble(&url, &format!("{what} at {}", play_status::megabytes(offset)));
                let e = stream_error(e);
                note(&format!("audio download: {e} at {offset} bytes"));
                if refused && offset > 0 && relinks < RELINKS && !shared.stopped() {
                    relinks += 1;
                    if shared.relink(&url).is_some() {
                        note(&format!("audio download: carrying on from {offset} bytes with a fresh link"));
                        continue;
                    }
                }
                shared.cut_off.store(refused && offset > 0, Ordering::SeqCst);
                return Err(e);
            }
        };
        let status = response.status();
        let total = response
            .header("Content-Range")
            .and_then(|h| h.rsplit('/').next())
            .and_then(|t| t.parse::<u64>().ok())
            .or_else(|| {
                (response.status() == 200)
                    .then(|| response.header("Content-Length")?.parse().ok())
                    .flatten()
            });
        let whole_file = response.status() == 200;
        let mut reader = response.into_reader();
        let mut chunk = [0u8; 16 * 1024];
        let mut received = 0u64;
        let mut dropped = false;
        // The stretch from a seek has been joined: carry on past it.
        let mut joined = false;
        loop {
            let n = match reader.read(&mut chunk) {
                Ok(n) => n,
                // Cut off partway: the bytes so far are kept, and a song
                // playing asks for the rest once the connection is back.
                Err(_) if shared.patient => {
                    dropped = true;
                    break;
                }
                Err(e) => return Err(format!("{STREAM_FAILED}: the connection dropped ({})", e.kind())),
            };
            if n == 0 || shared.stopped() {
                break;
            }
            let mut buffer = shared.buffer.lock().unwrap();
            if buffer.total.is_none() {
                buffer.total = total;
                if let Some(t) = total {
                    buffer.data.reserve_exact(t as usize);
                }
            }
            buffer.data.extend_from_slice(&chunk[..n]);
            received += n as u64;
            // Up to a stretch fetched for a seek: it joins on, and this
            // answer, which would only repeat it, is dropped.
            let len = buffer.data.len() as u64;
            if buffer.ahead.as_ref().is_some_and(|a| len >= a.start) {
                if let Some(a) = buffer.ahead.take() {
                    let end = a.start + a.data.len() as u64;
                    if end > len {
                        buffer.data.extend_from_slice(&a.data[(len - a.start) as usize..]);
                    }
                }
                joined = true;
            }
            let (so_far, whole) = (buffer.data.len() as u64, buffer.total);
            drop(buffer);
            if let Some(whole) = whole {
                play_status::loaded(&url, so_far, whole);
            }
            shared.ready.notify_all();
            if let (Some(report), Some(whole)) = (&shared.progress, whole) {
                report(so_far, whole);
            }
            if joined {
                break;
            }
        }
        if joined {
            continue;
        }
        if dropped {
            note(&format!("audio download: the connection dropped at {} bytes, asking again", offset + received));
            play_status::trouble(&url, &format!("dropped at {}", play_status::megabytes(offset + received)));
            wait_to_retry(shared);
            continue;
        }
        let offset = offset + received;
        match total.or(shared.buffer.lock().unwrap().total) {
            Some(t) if offset >= t => return Ok(()),
            // Short of the song with no error: an empty answer, or one cut
            // off cleanly. Ending here would end the song partway through,
            // so the rest is asked for again, a few times.
            Some(t) if received == 0 || whole_file => {
                short += 1;
                let how = if received == 0 { "came empty" } else { "ended early" };
                note(&format!("audio download: an answer {how} at {offset} of {t} bytes (http {status})"));
                play_status::trouble(&url, &format!("{how} at {}", play_status::megabytes(offset)));
                if !shared.patient || short > SHORT_TRIES {
                    return Err(format!("{STREAM_FAILED}: the download stopped at {offset} of {t} bytes"));
                }
                wait_to_retry(shared);
            }
            Some(_) => short = 0,
            None if whole_file || received == 0 => return Ok(()),
            None => {}
        }
    }
}

/// Fetches from `start` on, in ranged pieces, for a seek past the download in
/// order (see `HttpSource::fetch_from`), until the end of the file, until
/// another seek has asked for a stretch of its own, or until the download in
/// order has met it and taken it over.
fn download_ahead(shared: &Shared, id: u64, start: u64) {
    let http = crate::innertube::agent(Duration::from_secs(20));
    // Gives the stretch up: the seek then waits for the download in order,
    // as it did before.
    let give_up = || {
        let mut buffer = shared.buffer.lock().unwrap();
        if buffer.ahead.as_ref().is_some_and(|a| a.id == id) {
            buffer.ahead = None;
        }
        drop(buffer);
        shared.ready.notify_all();
    };
    let mut at = start;
    let mut failures = 0;
    let mut relinks = 0;
    loop {
        if shared.stopped() {
            return;
        }
        {
            let mut buffer = shared.buffer.lock().unwrap();
            let total = buffer.total.unwrap_or(u64::MAX);
            let Some(a) = buffer.ahead.as_mut().filter(|a| a.id == id) else { return };
            if at >= total {
                a.done = true;
                drop(buffer);
                shared.ready.notify_all();
                return;
            }
        }
        let range = format!("bytes={at}-{}", at + CHUNK - 1);
        let Some((url, headers)) = shared.link() else { return give_up() };
        let response = match ranged(&http, &url, &headers, &range).call() {
            // Only a ranged answer is from where it was asked for.
            Ok(r) if r.status() == 206 => r,
            Ok(_) => return give_up(),
            Err(ureq::Error::Status(403, _)) if relinks < RELINKS && shared.relink(&url).is_some() => {
                relinks += 1;
                continue;
            }
            Err(_) if failures < 3 => {
                failures += 1;
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(_) => return give_up(),
        };
        let mut reader = response.into_reader();
        let mut chunk = [0u8; 16 * 1024];
        let mut got = 0u64;
        loop {
            let n = match reader.read(&mut chunk) {
                Ok(n) => n,
                Err(_) => break,
            };
            if n == 0 || shared.stopped() {
                break;
            }
            let mut buffer = shared.buffer.lock().unwrap();
            // Another seek's, or taken over by the download in order.
            let Some(a) = buffer.ahead.as_mut().filter(|a| a.id == id) else { return };
            a.data.extend_from_slice(&chunk[..n]);
            drop(buffer);
            got += n as u64;
            at += n as u64;
            shared.ready.notify_all();
        }
        if got == 0 {
            failures += 1;
            if failures > 3 {
                return give_up();
            }
            std::thread::sleep(Duration::from_secs(1));
        } else {
            failures = 0;
        }
    }
}

/// A couple of seconds before asking again after a dropped connection, cut
/// short when the song is let go of.
fn wait_to_retry(shared: &Shared) {
    for _ in 0..8 {
        if shared.stopped() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let asked = timing::on().then(Instant::now);
        let mut buffer = self.shared.buffer.lock().unwrap();
        if let Some(asked) = asked {
            let wait = asked.elapsed();
            if wait > Duration::from_millis(2) {
                timing::note(format!("stream lock waited {:.1} ms", wait.as_secs_f64() * 1000.0));
            }
        }
        let started = asked;
        let mut waited = false;
        loop {
            // Woken by the download: how long the sound waited for it.
            if waited {
                if let Some(started) = started {
                    timing::note(format!(
                        "stream ran dry, waited {:.1} ms for the download",
                        started.elapsed().as_secs_f64() * 1000.0
                    ));
                }
            }
            let available = buffer.data.len() as u64;
            if self.cancel.is_some() {
                self.shared.reading.store(self.position, Ordering::SeqCst);
            }
            if self.position < available {
                let start = self.position as usize;
                let n = out.len().min(buffer.data.len() - start);
                out[..n].copy_from_slice(&buffer.data[start..start + n]);
                self.position += n as u64;
                return Ok(n);
            }
            // Past the download in order, in a stretch fetched for a seek.
            if let Some(a) = buffer.ahead.as_ref().filter(|a| self.position >= a.start && self.position < a.start + a.data.len() as u64) {
                let start = (self.position - a.start) as usize;
                let n = out.len().min(a.data.len() - start);
                out[..n].copy_from_slice(&a.data[start..start + n]);
                self.position += n as u64;
                return Ok(n);
            }
            if let Some(e) = &buffer.error {
                return Err(io::Error::other(e.clone()));
            }
            if buffer.done || buffer.total.is_some_and(|t| self.position >= t) {
                return Ok(0);
            }
            buffer = self.shared.ready.wait(buffer).unwrap();
            waited = true;
        }
    }
}

/// A log of how the sound card's thread keeps up, to track down stutter:
/// every slow or late chunk as it happens, and once a minute the worst
/// seen. Off, and nearly free, unless TONEARM_AUDIO_LOG names a file.
mod timing {
    use std::io::Write;
    use std::sync::mpsc::{self, Sender};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    static LOG: OnceLock<Option<Sender<String>>> = OnceLock::new();

    fn log() -> Option<&'static Sender<String>> {
        LOG.get_or_init(|| {
            let path = std::env::var_os("TONEARM_AUDIO_LOG")?;
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
            let (tx, rx) = mpsc::channel::<String>();
            // Written on a thread of its own: the sound card's never waits on a disk.
            std::thread::Builder::new()
                .name("audio-log".into())
                .spawn(move || {
                    for line in rx {
                        let _ = writeln!(file, "{line}");
                        let _ = file.flush();
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
    }

    pub fn on() -> bool {
        log().is_some()
    }

    pub fn note(line: String) {
        if let Some(tx) = log() {
            let _ = tx.send(format!("{} {line}", chrono::Local::now().format("%H:%M:%S%.3f")));
        }
    }

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    /// The worst of the last minute, for the minute's summary line.
    #[derive(Default)]
    pub struct Worst {
        since: Option<Instant>,
        chunks: u32,
        wait: Duration,
        fill: Duration,
        gap: Duration,
    }

    impl Worst {
        /// One chunk: asked for after the last ended at `last`, the mixer's
        /// lock got at `got`, filled by `done`. A wait is the lock held
        /// elsewhere; a fill is decoding and mixing; a gap is the sound
        /// card asking late (a chunk is about 5 ms of sound).
        pub fn note(&mut self, last: Option<Instant>, asked: Instant, got: Instant, done: Instant) {
            let wait = got - asked;
            let fill = done - got;
            // Longer than a second is a pause, not a stall.
            let gap = last.map(|l| asked - l).filter(|g| *g < Duration::from_secs(1)).unwrap_or_default();
            if wait > Duration::from_millis(2) || fill > Duration::from_millis(4) || gap > Duration::from_millis(30) {
                note(format!("slow chunk: lock {:.1} ms, fill {:.1} ms, asked {:.1} ms after the last", ms(wait), ms(fill), ms(gap)));
            }
            self.chunks += 1;
            self.wait = self.wait.max(wait);
            self.fill = self.fill.max(fill);
            self.gap = self.gap.max(gap);
            let since = *self.since.get_or_insert(done);
            if done - since >= Duration::from_secs(60) {
                note(format!(
                    "minute: {} chunks, worst lock {:.1} ms, fill {:.1} ms, gap {:.1} ms",
                    self.chunks, ms(self.wait), ms(self.fill), ms(self.gap)
                ));
                *self = Worst { since: Some(done), ..Worst::default() };
            }
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(n) => self.position as i64 + n,
            SeekFrom::End(n) => {
                let mut buffer = self.shared.buffer.lock().unwrap();
                while buffer.total.is_none() && !buffer.done {
                    buffer = self.shared.ready.wait(buffer).unwrap();
                }
                buffer.total.unwrap_or(buffer.data.len() as u64) as i64 + n
            }
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.position = target as u64;
        if self.cancel.is_some() {
            self.fetch_from(self.position);
        }
        Ok(self.position)
    }
}

impl symphonia::core::io::MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        !self.opening.load(Ordering::SeqCst)
    }

    /// Waits for the first response, which carries the full length.
    fn byte_len(&self) -> Option<u64> {
        let mut buffer = self.shared.buffer.lock().unwrap();
        while buffer.total.is_none() && !buffer.done {
            buffer = self.shared.ready.wait(buffer).unwrap();
        }
        buffer.total.or(Some(buffer.data.len() as u64))
    }
}

/// Casts a saved song as a device would hear it, over this computer's own
/// network: the engine moves to the stream mid song and back again.
/// `TONEARM_AUDIO_TEST="<song>" cargo test engine_casts -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn engine_casts_and_comes_back() {
    use std::io::{BufRead, BufReader, Write};
    let Ok(spec) = std::env::var("TONEARM_AUDIO_TEST") else {
        return;
    };
    let file = std::path::PathBuf::from(spec.split('|').next().unwrap());
    let audio = Audio::new();
    let s = audio.status.clone();
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let pos = || s.position_ms.load(Ordering::SeqCst);
    audio.volume(0.0);
    audio.load(Input::File(file), 1);
    audio.seek(60.0);
    wait("playing", &|| s.state.load(Ordering::SeqCst) == PLAYING && pos() > 60_200);

    let pipe = Pipe::new();
    let server = crate::cast::Server::start("127.0.0.1".parse().unwrap(), pipe.clone()).unwrap();
    audio.route(Some(pipe.clone()));
    // Not pulled until the device connects: the song waits where it was.
    std::thread::sleep(Duration::from_millis(400));
    let held = pos();
    std::thread::sleep(Duration::from_millis(300));
    assert!(pos().abs_diff(held) < 50, "moved with no device: {held} -> {}", pos());

    let address = server.url.trim_start_matches("http://");
    let (host, path) = address.split_at(address.find('/').unwrap());
    let mut stream = std::net::TcpStream::connect(host).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
    }
    let mut header = [0u8; 44];
    reader.read_exact(&mut header).unwrap();
    let rate = u32::from_le_bytes(header[24..28].try_into().unwrap());
    // A second of the song, which is not silence.
    let mut second = vec![0u8; rate as usize * 4];
    reader.read_exact(&mut second).unwrap();
    let loud = second
        .chunks(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() as u64)
        .sum::<u64>()
        / (second.len() as u64 / 2);
    assert!(loud > 100, "the stream is silent: {loud}");
    // The engine ran ahead by the lead, and what shows takes it off.
    wait("position moves on", &|| pos() > held + 1500);
    wait("lag reported", &|| s.lag_ms.load(Ordering::SeqCst) > 1000);

    // Paused: the stream stops coming once the lead is out.
    audio.pause();
    std::thread::sleep(Duration::from_millis(200));
    let paused_at = pos();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(pos(), paused_at, "moved while paused");
    audio.play();
    reader.read_exact(&mut second).unwrap();

    // Back on this computer, where it carries on from the same place.
    audio.route(None);
    std::thread::sleep(Duration::from_millis(200));
    let back = pos();
    wait("plays here again", &|| pos() > back + 300);
    assert_eq!(s.lag_ms.load(Ordering::SeqCst), OUTPUT_BUFFER.as_millis() as u64);
    assert_eq!(s.state.load(Ordering::SeqCst), PLAYING);
    pipe.close();
    audio.stop();
}

/// Plays saved songs through the real engine and output device, at zero
/// volume: `TONEARM_AUDIO_TEST="<song>|<song>" cargo test engine_plays
/// -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn engine_plays_seeks_mixes_and_follows() {
    let Ok(spec) = std::env::var("TONEARM_AUDIO_TEST") else {
        return;
    };
    let files: Vec<std::path::PathBuf> = spec.split('|').map(Into::into).collect();
    let audio = Audio::new();
    let s = audio.status.clone();
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
        eprintln!("{what}: {} ms", start.elapsed().as_millis());
    };
    let pos = || s.position_ms.load(Ordering::SeqCst);
    audio.volume(0.0);
    audio.load(Input::File(files[0].clone()), 1);
    wait("playing", &|| s.state.load(Ordering::SeqCst) == PLAYING && pos() > 200);
    assert!(s.duration_ms.load(Ordering::SeqCst) > 60_000);

    audio.seek(100.0);
    wait("seek to 100 s", &|| (100_000..101_000).contains(&pos()));
    audio.pause();
    std::thread::sleep(Duration::from_millis(300));
    let held = pos();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pos(), held, "position moved while paused");
    audio.play();
    wait("plays again", &|| pos() > held + 100);

    // A mix that waits for 101.5 s of the song going out.
    audio.prepare(Input::File(files[1].clone()), 7);
    wait("prepared", &|| s.prepared.load(Ordering::SeqCst) == 7);
    let mut plan = Transition::fade(2.0);
    let at = (pos() as f64 / 1000.0) + 1.0;
    plan.out_at = Some(at);
    plan.in_from = 30.0;
    audio.crossfade(7, 2, plan);
    // Until then the new song reports where it will start.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pos(), 30_000);
    wait("mix starts", &|| pos() > 30_050);
    wait("mix done", &|| pos() > 32_200);
    assert_eq!(s.state.load(Ordering::SeqCst), PLAYING);

    // Gapless: the first song again, armed to follow the end of this one.
    audio.prepare(Input::File(files[0].clone()), 8);
    wait("prepared again", &|| s.prepared.load(Ordering::SeqCst) == 8);
    audio.follow(8, 1.0);
    let length = s.duration_ms.load(Ordering::SeqCst);
    audio.seek(length as f32 / 1000.0 - 1.0);
    wait("followed", &|| s.followed.load(Ordering::SeqCst) == 8);
    assert!(pos() < 2_000, "the followed song starts at the top, not {}", pos());
    assert_eq!(s.state.load(Ordering::SeqCst), PLAYING);

    // And the end, with nothing to follow.
    let length = s.duration_ms.load(Ordering::SeqCst);
    assert!(length > 60_000, "the followed song's length is known");
    audio.seek(length as f32 / 1000.0 - 0.5);
    wait("ended", &|| s.state.load(Ordering::SeqCst) == ENDED);
    audio.stop();
}

/// A song's download that gets an empty answer partway, with no error,
/// asks again rather than ending there, and the song gets every byte.
#[cfg(test)]
#[test]
fn an_empty_answer_partway_is_asked_again() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let data: Vec<u8> = (0..1_700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/song", listener.local_addr().unwrap());
    let served = data.clone();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut range = (0u64, served.len() as u64 - 1);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    let (a, b) = r.trim().split_once('-').unwrap();
                    range = (a.parse().unwrap(), b.parse::<u64>().unwrap().min(served.len() as u64 - 1));
                }
            }
            // The third answer has nothing in it, as the phone saw 2 MB in.
            let body: &[u8] = if n == 2 { &[] } else { &served[range.0 as usize..=range.1 as usize] };
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                range.0, range.1, served.len(), body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let mut source = HttpSource::open(url, Vec::new(), None);
    let mut got = Vec::new();
    source.read_to_end(&mut got).unwrap();
    assert_eq!(got.len(), data.len());
    assert!(got == data);
}

/// A "range not satisfiable" answer partway, from a server that is wrong
/// about it, is asked again rather than taken for the end of the song.
#[cfg(test)]
#[test]
fn a_refused_range_partway_is_asked_again() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let data: Vec<u8> = (0..1_700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/song", listener.local_addr().unwrap());
    let served = data.clone();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut range = (0u64, served.len() as u64 - 1);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    let (a, b) = r.trim().split_once('-').unwrap();
                    range = (a.parse().unwrap(), b.parse::<u64>().unwrap().min(served.len() as u64 - 1));
                }
            }
            // The third answer refuses the range, as if the song ended 1 MiB in.
            if n == 2 {
                let head = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", served.len());
                let _ = stream.write_all(head.as_bytes());
                continue;
            }
            let body = &served[range.0 as usize..=range.1 as usize];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                range.0, range.1, served.len(), body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let mut source = HttpSource::open(url, Vec::new(), None);
    let mut got = Vec::new();
    source.read_to_end(&mut got).unwrap();
    assert_eq!(got.len(), data.len(), "the song goes on past the refused answer");
    assert!(got == data);
}

/// A song YouTube cuts off partway, with only another quality of it to be
/// had, plays to its end as if nothing happened: whether the other file is
/// ready in time or the song has to wait for it.
#[cfg(test)]
#[test]
fn a_song_cut_off_goes_over_to_another_quality_unheard() {
    let _alone = crate::resolver::ONE_LIVE.lock().unwrap_or_else(|e| e.into_inner());
    use crate::resolver::{Resolver, Stream};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    const RATE: u32 = 44_100;
    static LOW: &[u8] = include_bytes!("fixtures/sweep-48k.m4a");
    static HIGH: &[u8] = include_bytes!("fixtures/sweep-96k.m4a");
    const CUT_AT: usize = 40_000;

    struct Two(String, AtomicU32);
    impl Resolver for Two {
        fn resolve(&self, _video_id: &str) -> Result<Stream, String> {
            let file = if self.1.fetch_add(1, Ordering::SeqCst) == 0 { "low" } else { "high" };
            Ok(Stream { url: format!("{}/{file}", self.0), duration: 12.0, headers: Vec::new() })
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut file, mut from, mut to) = (HIGH, 0, 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if line.starts_with("GET /low") {
                    file = LOW;
                }
                if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    let (a, b) = r.trim().split_once('-').unwrap();
                    (from, to) = (a.parse().unwrap(), b.parse::<usize>().unwrap());
                }
            }
            let served = if file.len() == LOW.len() { CUT_AT } else { file.len() };
            if from >= served {
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let body = &file[from..(to + 1).min(served)];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                from + body.len() - 1, file.len(), body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });

    let whole: Vec<f32> = crate::decode::Track::open(Box::new(io::Cursor::new(HIGH)), RATE).unwrap().collect();
    for in_time in [true, false] {
        let live = crate::resolver::make_live(Box::new(Two(at.clone(), AtomicU32::new(0))));
        let low = live.resolve("sweep").unwrap();
        let mut track = open_track(Input::Http { url: low.url, headers: low.headers, cache_as: None }, RATE).unwrap();
        for _ in 0..600 {
            if !in_time || track.stand_in_ready() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!in_time || track.stand_in_ready(), "the other file never came");
        let heard: Vec<f32> = track.by_ref().collect();
        assert!(heard.len().abs_diff(whole.len()) < RATE as usize / 5, "{} of {} samples", heard.len(), whole.len());
        // A twentieth of a second at a time: a gap or a jump in the song
        // shows as one far more off than the lower quality is.
        for (n, (heard, whole)) in heard.chunks(4410).zip(whole.chunks(4410)).enumerate().take(230) {
            let power = |x: &mut dyn Iterator<Item = f32>| x.map(|s| s * s).sum::<f32>();
            let off = power(&mut heard.iter().zip(whole).map(|(a, b)| a - b));
            let there = power(&mut whole.iter().copied());
            assert!(off < there * 0.25, "in time {in_time}: {:.2} s in, {off} off of {there}", n as f32 * 0.05);
        }
    }
}

/// A song playing from the quickest link goes over to the better file partway
/// with no gap, jump or step in its loudness, sought or not.
#[cfg(test)]
#[test]
fn a_song_goes_over_to_better_sound_unheard() {
    let _alone = crate::resolver::ONE_LIVE.lock().unwrap_or_else(|e| e.into_inner());
    use crate::resolver::{Resolver, Stream};
    use std::io::{BufRead, BufReader, Write};
    const RATE: u32 = 48_000;
    static LOW: &[u8] = include_bytes!("fixtures/sweep-48k.m4a");
    static HIGH: &[u8] = include_bytes!("fixtures/sweep-96k.m4a");

    struct Two(String);
    impl Two {
        fn link(&self, itag: u32) -> Result<Stream, String> {
            Ok(Stream { url: format!("{}/song?itag={itag}", self.0), duration: 12.0, headers: Vec::new() })
        }
    }
    impl Resolver for Two {
        fn resolve(&self, _video_id: &str) -> Result<Stream, String> {
            self.link(140)
        }
        fn resolve_better(&self, _video_id: &str) -> Result<Stream, String> {
            self.link(141)
        }
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut file = HIGH;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if line.contains("itag=140") {
                    file = LOW;
                }
            }
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                file.len() - 1, file.len(), file.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(file);
        }
    });

    let decoded = |file| crate::decode::Track::open(Box::new(io::Cursor::new(file)), RATE).unwrap();
    let whole: Vec<f32> = decoded(HIGH).collect();
    let live = crate::resolver::make_live(Box::new(Two(at)));
    for sought in [None, Some(9.0)] {
        let low = live.resolve("sweep").unwrap();
        let mut track = open_track(Input::Http { url: low.url, headers: low.headers, cache_as: None }, RATE).unwrap();
        for _ in 0..400 {
            if track.stand_in_ready() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(track.stand_in_ready(), "the better file never came");
        let mut start = 0;
        if let Some(to) = sought {
            rodio::Source::try_seek(&mut track, Duration::from_secs_f64(to)).unwrap();
            start = (to * RATE as f64) as usize * rodio::Source::channels(&track) as usize;
        }
        let heard: Vec<f32> = track.by_ref().collect();
        assert!(!track.stand_in_ready(), "it was never taken");
        let whole = &whole[start..];
        assert!(heard.len().abs_diff(whole.len()) < RATE as usize / 5, "{} of {} samples", heard.len(), whole.len());
        let pieces = heard.len().min(whole.len()) / 4800 - 4;
        for (n, (heard, whole)) in heard.chunks(4800).zip(whole.chunks(4800)).enumerate().take(pieces) {
            let power = |x: &mut dyn Iterator<Item = f32>| x.map(|s| s * s).sum::<f32>();
            let off = power(&mut heard.iter().zip(whole).map(|(a, b)| a - b));
            let there = power(&mut whole.iter().copied());
            assert!(off < there * 0.25, "sought {sought:?}: piece {n}, {off} off of {there}");
        }
    }
}

/// A song is listened to for its voice from what has come of it, without
/// waiting for the rest, and the listening ends when the song is let go of.
#[cfg(test)]
#[test]
fn a_listener_follows_a_download_and_never_holds_it() {
    use std::io::Write;
    static SONG: &[u8] = include_bytes!("fixtures/sweep-96k.m4a");
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/song", server.local_addr().unwrap());
    let (_stalled, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut stream = server.accept().unwrap().0;
        let _ = stream.read(&mut [0u8; 4096]);
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\n\r\n",
            SONG.len() - 1, SONG.len(), SONG.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&SONG[..SONG.len() / 2]);
        let _ = wait.recv();
    });
    let source = HttpSource::open(url, Vec::new(), None);
    let (listener, spare) = (source.listener(), source.listener());
    let shared = source.shared.clone();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut track = open_streamed(listener, spare, 0).unwrap();
        tell.send(track.by_ref().take(44_100).count()).unwrap();
        tell.send(track.count()).unwrap();
    });
    assert_eq!(told.recv_timeout(Duration::from_secs(10)), Ok(44_100), "it waited for the rest of the song");
    assert_eq!(shared.reading.load(Ordering::SeqCst), 0, "the player's place isn't moved");
    drop(source);
    assert!(shared.stopped(), "a listener doesn't keep the download going");
}

#[cfg(test)]
#[test]
fn a_seek_while_a_song_is_found_moves_its_start() {
    let hold = SeekHold::default();
    assert!(!hold.move_start(5_000), "nothing opening: the engine takes it");
    hold.open_at(90_000);
    assert!(hold.move_start(60_000));
    assert_eq!(hold.apply(0, false), 60_000, "shown there while it loads");
    assert_eq!(hold.heading(63_000), 63_000, "a mix goes by where the song has got to");
    assert_eq!(hold.take_start(), Some(60_000));
    assert!(!hold.move_start(5_000), "open now");
    hold.open_at(90_000);
    assert!(hold.move_start(0));
    assert_eq!(hold.take_start(), None, "back to the top");
    hold.open_at(90_000);
    hold.clear();
    assert!(!hold.move_start(5_000), "another song came on instead");
}

#[cfg(test)]
#[test]
fn a_song_stopping_well_short_of_its_length_ended_early() {
    assert!(ended_early(64_600, 299_400));
    assert!(!ended_early(296_000, 299_400), "the last few seconds are its end");
    assert!(!ended_early(64_600, 0), "with no length known, an end is an end");
}

/// A song's download cut off partway carries on from where it stopped
/// once the connection answers again, and the song gets every byte.
#[cfg(test)]
#[test]
fn a_dropped_stream_carries_on_where_it_stopped() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let data: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/song", listener.local_addr().unwrap());
    let served = data.clone();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut range = (0u64, served.len() as u64 - 1);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    let (a, b) = r.trim().split_once('-').unwrap();
                    range = (a.parse().unwrap(), b.parse::<u64>().unwrap().min(served.len() as u64 - 1));
                }
            }
            let body = &served[range.0 as usize..=range.1 as usize];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                range.0, range.1, served.len(), body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            // The first answer is cut off a third of the way through.
            let end = if n == 0 { body.len() / 3 } else { body.len() };
            let _ = stream.write_all(&body[..end]);
        }
    });
    let mut source = HttpSource::open(url, Vec::new(), None);
    let mut got = Vec::new();
    source.read_to_end(&mut got).unwrap();
    assert_eq!(got.len(), data.len());
    assert!(got == data, "the bytes after the drop follow on from those before it");
}

#[cfg(test)]
#[test]
fn a_fade_out_ends_silent_and_a_fade_in_comes_back() {
    let fader = Fader::new(1.0);
    fader.on.store(false, Ordering::Relaxed);
    // 50 ms at 48 kHz is 2,400 frames: three chunks of 1,024 get there.
    let mut chunk = vec![1.0f32; 2048];
    for _ in 0..3 {
        chunk.fill(1.0);
        fader.shape(&mut chunk, 48_000);
    }
    assert_eq!(fader.level(), 0.0);
    assert!(chunk[0] > 0.0 && chunk[2047] == 0.0, "silent by the end of the fade");
    chunk.fill(1.0);
    fader.shape(&mut chunk, 48_000);
    assert!(chunk.iter().all(|s| *s == 0.0), "stays silent");
    fader.on.store(true, Ordering::Relaxed);
    chunk.fill(1.0);
    fader.shape(&mut chunk, 48_000);
    assert!(chunk[0] < 0.01 && chunk[2047] > chunk[0], "comes back gradually");
}

#[cfg(test)]
#[test]
fn a_sleep_fade_called_off_comes_back_within_a_second_without_a_step() {
    let sleep = SleepFade::new();
    let mut chunk = vec![1.0f32; HANDOFF];
    sleep.set(Some(Instant::now() + Duration::from_secs(60)));
    sleep.shape(&mut chunk, 48_000);
    assert!(chunk.iter().all(|s| *s == 1.0), "not fading yet");
    // Its end passed: silent, as a song skipped to then starts.
    sleep.set(Some(Instant::now()));
    sleep.snap();
    sleep.shape(&mut chunk, 48_000);
    assert!(chunk.iter().all(|s| *s == 0.0));
    sleep.set(None);
    let mut heard = Vec::new();
    // A second at 48 kHz, 256 frames at a time.
    for _ in 0..48_000 / 256 + 1 {
        chunk.fill(1.0);
        sleep.shape(&mut chunk, 48_000);
        heard.extend_from_slice(&chunk);
    }
    assert_eq!(heard.last(), Some(&1.0));
    assert!(heard[0] < 0.001 && heard.windows(2).all(|w| (0.0..0.001).contains(&(w[1] - w[0]))));
    // Paused by the timer, the next play starts whole.
    sleep.set(Some(Instant::now()));
    sleep.snap();
    sleep.set(None);
    sleep.snap();
    chunk.fill(1.0);
    sleep.shape(&mut chunk, 48_000);
    assert!(chunk.iter().all(|s| *s == 1.0));
}
