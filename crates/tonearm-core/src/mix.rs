//! The mixer. One rodio source that plays the current song and, during a
//! transition, the next one with it, to the very frame.
//!
//! Every transition is a plan (`Transition`): where it starts in the song
//! going out, where the song coming in starts from, and lanes that move
//! each song's volume and speed over time. A plain crossfade is one plan,
//! a beat matched mix is another, and later a mix you edit by hand is the
//! same thing again. The mixer only ever plays plans.
//!
//! Both songs come out of this one source, so they share one clock. Two
//! rodio sinks would each start on their own audio callback, a few
//! milliseconds apart, which is enough to make two kick drums flam.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use crate::library::{heard_tempo, Summary};

/// The mixer always puts out stereo. Mono songs play on both sides.
pub const CHANNELS: u16 = 2;
/// Frames between looks at the command queue. About 1.3 ms at 48 kHz.
const BLOCK: u32 = 64;

// ------------------------------------------------------------------ plans

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    /// The song going out.
    Out,
    /// The song coming in.
    In,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Param {
    /// A gain, 0 to 1, on top of levelling and the volume slider.
    Volume,
    /// How fast the song plays, 1 for as recorded. The pitch moves with it.
    Speed,
    /// The bass, below about 200 Hz, as a gain from 0 to 1.
    Bass,
    /// The mids, between the bass and the treble, as a gain from 0 to 1.
    Mid,
    /// The treble, above about 2.5 kHz, as a gain from 0 to 1.
    Treble,
    /// A high pass filter's cutoff in hertz. 20 or less is off.
    HighPass,
    /// A low pass filter's cutoff in hertz. 20 000 or more is off.
    LowPass,
    /// A rush of noise over the song, 0 to 1. It brightens as it rises.
    Noise,
    /// How much of the song feeds the transition's effect, 0 to 1.
    Send,
    /// How loud the effect comes back, 0 to 1.
    Wet,
}

/// An effect on the song going out. Times are in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectKind {
    Reverb,
    /// Echoes that bounce from side to side.
    PingPong(f64),
    Echo(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effect {
    pub kind: EffectKind,
}

/// How a lane moves from one key to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Linear,
    /// Slow at both ends.
    Smooth,
    /// Slow to start, as a quarter cosine. With `EaseOut` on the other
    /// song, a crossfade keeps the loudness steady.
    EaseIn,
    /// Quick to start, as a quarter sine.
    EaseOut,
}

impl Curve {
    fn shape(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let quarter = t * std::f32::consts::FRAC_PI_2;
        match self {
            Curve::Linear => t,
            Curve::Smooth => t * t * (3.0 - 2.0 * t),
            Curve::EaseIn => 1.0 - quarter.cos(),
            Curve::EaseOut => quarter.sin(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// Seconds from the start of the transition.
    pub at: f64,
    pub value: f32,
    /// How the lane gets here from the key before.
    pub curve: Curve,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub side: Side,
    pub param: Param,
    /// In time order.
    pub keys: Vec<Key>,
}

impl Lane {
    pub fn new(side: Side, param: Param, keys: &[(f64, f32, Curve)]) -> Lane {
        Lane {
            side,
            param,
            keys: keys
                .iter()
                .map(|&(at, value, curve)| Key { at, value, curve })
                .collect(),
        }
    }

    /// The lane's value `t` seconds in. It holds its first value before
    /// the first key and its last after the last.
    pub fn value(&self, t: f64) -> Option<f32> {
        let first = self.keys.first()?;
        if t <= first.at {
            return Some(first.value);
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t < b.at {
                let span = (b.at - a.at).max(1e-9);
                let along = b.curve.shape(((t - a.at) / span) as f32);
                return Some(a.value + (b.value - a.value) * along);
            }
        }
        self.keys.last().map(|k| k.value)
    }

    fn end(&self) -> f64 {
        self.keys.last().map_or(0.0, |k| k.at)
    }
}

/// Where in a mix the old song's singing stops and the new song's starts:
/// seconds of it in a plan, a share of its length (0 to 1) in
/// `transition::Settings`. None leaves a song's singing as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vocals {
    pub out_until: Option<f64>,
    pub in_from: Option<f64>,
}

impl Vocals {
    pub fn map(self, f: impl Fn(f64) -> f64) -> Vocals {
        Vocals { out_until: self.out_until.map(&f), in_from: self.in_from.map(&f) }
    }

    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({ "out_until": self.out_until, "in_from": self.in_from })
    }

    pub fn from_json(v: &serde_json::Value) -> Vocals {
        Vocals { out_until: v["out_until"].as_f64(), in_from: v["in_from"].as_f64() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// Where in the song going out it starts, in that song's seconds. None
    /// starts it at once.
    pub out_at: Option<f64>,
    /// Where the song coming in starts from, in its own seconds.
    pub in_from: f64,
    /// Seconds the songs overlap. The song going out stops at the end.
    pub length: f64,
    /// Lanes for the song coming in may run on past `length`, as when its
    /// speed eases back after the mix.
    pub lanes: Vec<Lane>,
    /// An effect fed from the song going out, which rings on after it.
    pub effect: Option<Effect>,
    /// Seconds of the song going out, from where the mix starts, that
    /// loop through the mix.
    pub out_loop: Option<f64>,
    /// The loop gets tighter each time round (see [`roll_length`]), starting
    /// from `out_loop`.
    pub loop_roll: bool,
    /// The song coming in keeps its pitch as its speed changes.
    pub key_lock: bool,
    pub vocals: Vocals,
}

impl Transition {
    /// The plain crossfade: starts at once, from the top of the next song,
    /// at equal power over `seconds`.
    pub fn fade(seconds: f64) -> Transition {
        let length = seconds.max(0.0);
        Transition {
            out_at: None,
            in_from: 0.0,
            length,
            lanes: vec![
                Lane::new(Side::Out, Param::Volume, &[(0.0, 1.0, Curve::Linear), (length, 0.0, Curve::EaseIn)]),
                Lane::new(Side::In, Param::Volume, &[(0.0, 0.0, Curve::Linear), (length, 1.0, Curve::EaseOut)]),
            ],
            effect: None,
            out_loop: None,
            loop_roll: false,
            key_lock: false,
            vocals: Vocals::default(),
        }
    }

    /// Seconds of itself a song plays in the mix's first `t`.
    pub(crate) fn played(&self, side: Side, t: f64) -> f64 {
        let Some(speed) = self.lanes.iter().find(|lane| lane.side == side && lane.param == Param::Speed) else {
            return t;
        };
        const SLICES: usize = 64;
        let slice = t / SLICES as f64;
        let at = |i: usize| speed.value(i as f64 * slice).unwrap_or(1.0) as f64;
        (0..SLICES).map(|i| (at(i) + at(i + 1)) / 2.0 * slice).sum()
    }

    /// When the last lane settles.
    fn end(&self) -> f64 {
        self.lanes.iter().map(Lane::end).fold(self.length, f64::max)
    }

    /// The plan as JSON, to send to another device that plays it as it is
    /// (a Party guest): everything the mixer needs, nothing about how it
    /// was planned. [`Transition::from_json`] reads it back.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        let lanes: Vec<_> = self
            .lanes
            .iter()
            .map(|lane| {
                let keys: Vec<_> = lane.keys.iter().map(|k| json!([k.at, k.value, curve_name(k.curve)])).collect();
                json!({
                    "side": if lane.side == Side::Out { "out" } else { "in" },
                    "param": param_name(lane.param),
                    "keys": keys,
                })
            })
            .collect();
        let effect = self.effect.map(|e| match e.kind {
            EffectKind::Reverb => json!({"kind": "reverb"}),
            EffectKind::PingPong(s) => json!({"kind": "ping_pong", "seconds": s}),
            EffectKind::Echo(s) => json!({"kind": "echo", "seconds": s}),
        });
        json!({
            "out_at": self.out_at,
            "in_from": self.in_from,
            "length": self.length,
            "lanes": lanes,
            "effect": effect,
            "out_loop": self.out_loop,
            "loop_roll": self.loop_roll,
            "key_lock": self.key_lock,
            "vocals": self.vocals.to_json(),
        })
    }

    /// A plan from [`Transition::to_json`]. None when anything in it is
    /// missing or unknown (a newer version's): the guest then cuts, as an
    /// older one did, rather than play half a mix.
    pub fn from_json(v: &serde_json::Value) -> Option<Transition> {
        let mut lanes = Vec::new();
        for lane in v["lanes"].as_array()? {
            let side = match lane["side"].as_str()? {
                "out" => Side::Out,
                "in" => Side::In,
                _ => return None,
            };
            let param = PARAMS.iter().find(|(_, name)| Some(*name) == lane["param"].as_str())?.0;
            let mut keys = Vec::new();
            for key in lane["keys"].as_array()? {
                let curve = CURVES.iter().find(|(_, name)| Some(*name) == key[2].as_str())?.0;
                keys.push(Key { at: key[0].as_f64()?, value: key[1].as_f64()? as f32, curve });
            }
            lanes.push(Lane { side, param, keys });
        }
        let effect = match &v["effect"] {
            serde_json::Value::Null => None,
            e => Some(Effect {
                kind: match e["kind"].as_str()? {
                    "reverb" => EffectKind::Reverb,
                    "ping_pong" => EffectKind::PingPong(e["seconds"].as_f64()?),
                    "echo" => EffectKind::Echo(e["seconds"].as_f64()?),
                    _ => return None,
                },
            }),
        };
        Some(Transition {
            out_at: v["out_at"].as_f64(),
            in_from: v["in_from"].as_f64()?,
            length: v["length"].as_f64()?,
            lanes,
            effect,
            out_loop: v["out_loop"].as_f64(),
            loop_roll: v["loop_roll"].as_bool().unwrap_or(false),
            key_lock: v["key_lock"].as_bool().unwrap_or(false),
            vocals: Vocals::from_json(&v["vocals"]),
        })
    }
}

/// Each `Param`'s name in a plan's JSON.
const PARAMS: [(Param, &str); 10] = [
    (Param::Volume, "volume"),
    (Param::Speed, "speed"),
    (Param::Bass, "bass"),
    (Param::Mid, "mid"),
    (Param::Treble, "treble"),
    (Param::HighPass, "high_pass"),
    (Param::LowPass, "low_pass"),
    (Param::Noise, "noise"),
    (Param::Send, "send"),
    (Param::Wet, "wet"),
];

/// Each `Curve`'s name in a plan's JSON.
const CURVES: [(Curve, &str); 4] =
    [(Curve::Linear, "linear"), (Curve::Smooth, "smooth"), (Curve::EaseIn, "ease_in"), (Curve::EaseOut, "ease_out")];

fn param_name(param: Param) -> &'static str {
    PARAMS.iter().find(|(p, _)| *p == param).map_or("volume", |(_, name)| name)
}

fn curve_name(curve: Curve) -> &'static str {
    CURVES.iter().find(|(c, _)| *c == curve).map_or("linear", |(_, name)| name)
}

// ------------------------------------------------------------------ decks

/// A song the mixer can play.
pub trait Stream: Iterator<Item = f32> + Send {
    fn channels(&self) -> usize;
    fn set_speed(&mut self, speed: f64);
    fn seek(&mut self, seconds: f64) -> Result<(), String>;
    /// Takes the singing out between two of its own seconds, until it seeks.
    fn quieten(&mut self, _from: f64, _to: f64) {}
}

impl Stream for crate::decode::Track {
    fn channels(&self) -> usize {
        rodio::Source::channels(self) as usize
    }

    fn set_speed(&mut self, speed: f64) {
        crate::decode::Track::set_speed(self, speed);
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        rodio::Source::try_seek(self, Duration::from_secs_f64(seconds.max(0.0))).map_err(|e| e.to_string())
    }

    fn quieten(&mut self, from: f64, to: f64) {
        crate::decode::Track::quieten_between(self, from, to);
    }
}

/// A two pole filter, one per channel, from the Audio EQ Cookbook.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    /// The last two inputs and outputs of each channel.
    x: [[f32; 2]; 2],
    y: [[f32; 2]; 2],
}

impl Biquad {
    fn set(&mut self, high: bool, hz: f32, rate: f32) {
        let w = 2.0 * std::f32::consts::PI * (hz / rate).clamp(1e-5, 0.49);
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2));
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        self.b = [b0 / a0, b1 / a0, b0 / a0];
        self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    fn run(&mut self, channel: usize, x: f32) -> f32 {
        let (xs, ys) = (&mut self.x[channel], &mut self.y[channel]);
        let y = self.b[0] * x + self.b[1] * xs[0] + self.b[2] * xs[1] - self.a[0] * ys[0] - self.a[1] * ys[1];
        *xs = [x, xs[0]];
        *ys = [y, ys[0]];
        y
    }

    /// An all pass: every frequency at full strength, its phase turned as
    /// a Linkwitz-Riley split at `hz` turns it.
    fn set_all_pass(&mut self, hz: f32, rate: f32) {
        let w = 2.0 * std::f32::consts::PI * (hz / rate).clamp(1e-5, 0.49);
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2));
        let a0 = 1.0 + alpha;
        self.b = [(1.0 - alpha) / a0, -2.0 * cos / a0, 1.0];
        self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    fn clear(&mut self) {
        self.x = [[0.0; 2]; 2];
        self.y = [[0.0; 2]; 2];
    }
}

/// A Linkwitz-Riley split at one frequency: two filters in a row each
/// side, so the two halves add back to the whole at full strength, and
/// either can be taken out cleanly (a 4th order slope, -48 dB two octaves
/// past the split).
#[derive(Clone, Copy, Default)]
struct Split {
    low: [Biquad; 2],
    high: [Biquad; 2],
}

impl Split {
    fn new(hz: f32, rate: f32) -> Split {
        let mut s = Split::default();
        for f in &mut s.low {
            f.set(false, hz, rate);
        }
        for f in &mut s.high {
            f.set(true, hz, rate);
        }
        s
    }

    /// The part below the split, and the part above.
    fn run(&mut self, channel: usize, x: f32) -> (f32, f32) {
        let low = self.low[0].run(channel, x);
        let high = self.high[0].run(channel, x);
        (self.low[1].run(channel, low), self.high[1].run(channel, high))
    }
}

/// Where the bass gain splits the sound.
const BASS_HZ: f32 = 200.0;
/// Where the treble gain splits it.
const TREBLE_HZ: f32 = 2500.0;
/// Frames the sound takes to move between the song as it is and its three
/// bands added back, which differ in phase: about 10 ms, so it never clicks.
const BAND_FADE: f32 = 512.0;

/// The EQ and filters a transition moves on one song.
#[derive(Clone, Copy)]
struct Tone {
    bass: f32,
    mid: f32,
    treble: f32,
    /// The three bands, split off and always running, so turning one down
    /// never starts from a cold filter and clicks. The bass is turned in
    /// phase by an all pass, as the treble split turns the other two.
    bass_split: Split,
    treble_split: Split,
    bass_phase: Biquad,
    /// 0 plays the song as it is, 1 the bands at their gains. Moves to 1
    /// while any band is turned down, and back once all are full.
    banded: f32,
    high_pass: f32,
    hp: Biquad,
    low_pass: f32,
    lp: Biquad,
    /// The cutoffs the filters were last set for.
    set: (f32, f32),
}

impl Tone {
    fn new(rate: f32) -> Tone {
        let mut bass_phase = Biquad::default();
        bass_phase.set_all_pass(TREBLE_HZ, rate);
        Tone {
            bass: 1.0,
            mid: 1.0,
            treble: 1.0,
            bass_split: Split::new(BASS_HZ, rate),
            treble_split: Split::new(TREBLE_HZ, rate),
            bass_phase,
            banded: 0.0,
            high_pass: 0.0,
            hp: Biquad::default(),
            low_pass: f32::MAX,
            lp: Biquad::default(),
            set: (0.0, 0.0),
        }
    }

    fn flat(&mut self) {
        self.bass = 1.0;
        self.mid = 1.0;
        self.treble = 1.0;
        self.high_pass = 0.0;
        self.low_pass = f32::MAX;
    }

    fn run(&mut self, frame: &mut [f32; 2], rate: f32) {
        let hp_on = self.high_pass > 20.0;
        let lp_on = self.low_pass < 20_000.0;
        if hp_on && self.set.0 != self.high_pass {
            self.hp.set(true, self.high_pass, rate);
            self.set.0 = self.high_pass;
        }
        if lp_on && self.set.1 != self.low_pass {
            self.lp.set(false, self.low_pass, rate);
            self.set.1 = self.low_pass;
        }
        let turned = self.bass < 1.0 || self.mid < 1.0 || self.treble < 1.0;
        self.banded = if turned {
            (self.banded + 1.0 / BAND_FADE).min(1.0)
        } else {
            (self.banded - 1.0 / BAND_FADE).max(0.0)
        };
        for (c, sample) in frame.iter_mut().enumerate() {
            let (low, rest) = self.bass_split.run(c, *sample);
            let low = self.bass_phase.run(c, low);
            let (mid, high) = self.treble_split.run(c, rest);
            if self.banded > 0.0 {
                let bands = self.bass * low + self.mid * mid + self.treble * high;
                *sample += (bands - *sample) * self.banded;
            }
            if hp_on {
                *sample = self.hp.run(c, *sample);
            }
            if lp_on {
                *sample = self.lp.run(c, *sample);
            }
        }
        // A filter that turns off forgets, so it starts clean next time.
        if !hp_on && self.set.0 != 0.0 {
            self.hp.clear();
            self.set.0 = 0.0;
        }
        if !lp_on && self.set.1 != 0.0 {
            self.lp.clear();
            self.set.1 = 0.0;
        }
    }
}

/// Seconds a levelling gain takes to glide from silence to full.
const GAIN_GLIDE: f64 = 0.5;

/// One song in the mixer, and where it has got to.
pub struct Deck {
    stream: Box<dyn Stream>,
    channels: usize,
    /// Seconds of the song played, as recorded. Runs faster when sped up.
    position: f64,
    speed: f64,
    /// Levelling gain, where it is gliding to, and the volume a transition
    /// gives it.
    gain: f32,
    gain_to: f32,
    /// Some of it has been heard.
    heard: bool,
    volume: f32,
    /// Made when the deck first plays, once the rate is known.
    tone: Option<Tone>,
    ended: bool,
    /// Keeps the pitch as the speed changes: the stream plays at its own
    /// speed, and this stretches it in time. None once back at speed 1.
    stretch: Option<Box<Stretch>>,
    /// A stretch of the song repeating, from when it was armed.
    looper: Option<Looper>,
    /// The noise lane, and the noise's own state.
    noise: f32,
    hiss: Hiss,
    /// The transition's effect, fed by this song as it goes out, and how
    /// much it is fed and comes back.
    fx: Option<Box<FxUnit>>,
    send: f32,
    wet: f32,
    /// The last frame before the volume, which feeds the effect.
    dry: [f32; 2],
    /// The mixer's rate, for counting the position in seconds.
    rate: f64,
}

impl Deck {
    pub fn new(stream: Box<dyn Stream>, gain: f32) -> Deck {
        Deck {
            channels: stream.channels().max(1),
            stream,
            position: 0.0,
            speed: 1.0,
            gain,
            gain_to: gain,
            heard: false,
            volume: 1.0,
            tone: None,
            ended: false,
            stretch: None,
            looper: None,
            noise: 0.0,
            hiss: Hiss::default(),
            fx: None,
            send: 0.0,
            wet: 1.0,
            dry: [0.0; 2],
            rate: 44_100.0,
        }
    }

    /// Sets the levelling gain. A song's loudness is often known only once it
    /// plays, and a step in its volume is a pop, so it glides there.
    fn level(&mut self, gain: f32) {
        self.gain_to = gain;
        if !self.heard {
            self.gain = gain;
        }
    }

    fn tone(&mut self, rate: f64) -> &mut Tone {
        self.tone.get_or_insert_with(|| Tone::new(rate as f32))
    }

    /// Keeps the song's pitch when its speed changes, at the mixer's
    /// `rate`. Before it plays.
    pub fn lock_key(&mut self, rate: f64) {
        self.stretch = Some(Box::new(Stretch::new(rate)));
    }

    /// Moves to `seconds` in, before it plays. Before 0, it waits that long
    /// in silence (at its speed) before playing from the top.
    pub fn seek(&mut self, seconds: f64) -> Result<(), String> {
        self.stream.seek(seconds.max(0.0))?;
        self.position = seconds;
        self.ended = false;
        if let Some(stretch) = self.stretch.as_mut() {
            stretch.reset();
        }
        self.looper = None;
        Ok(())
    }

    /// Its stream was opened `seconds` in already.
    pub fn starts_at(&mut self, seconds: f64) {
        self.position = seconds;
    }

    fn set_speed(&mut self, speed: f64) {
        if (speed - self.speed).abs() > 1e-7 {
            self.speed = speed;
            // Under key lock the stream stays at its own speed.
            if self.stretch.is_none() {
                self.stream.set_speed(speed);
            }
        }
    }

    /// The next frame of the song as it is, in stereo.
    fn read(stream: &mut Box<dyn Stream>, channels: usize) -> Option<[f32; 2]> {
        let mut frame = [0.0f32; 2];
        for c in 0..channels {
            let sample = stream.next()?;
            if c < 2 {
                frame[c] = sample;
            }
        }
        if channels == 1 {
            frame[1] = frame[0];
        }
        Some(frame)
    }

    /// The next frame at the deck's speed: stretched under key lock, or
    /// from its loop.
    fn source(&mut self) -> Option<[f32; 2]> {
        let speed = self.speed;
        let (stream, channels, stretch) = (&mut self.stream, self.channels, &mut self.stretch);
        let mut live = || -> Option<[f32; 2]> {
            match stretch.as_mut() {
                Some(s) => s.next(speed, &mut || Deck::read(stream, channels)),
                None => Deck::read(stream, channels),
            }
        };
        let (frame, fresh) = match self.looper.as_mut() {
            Some(looper) => looper.next(&mut live)?,
            None => (live()?, true),
        };
        if fresh {
            self.position += speed / self.rate;
        }
        // Back at its own speed, the stretch has handed over to the stream,
        // some milliseconds from where the speeds put it: the next mix is
        // timed by where the song really is.
        if let Some(ahead) = self.stretch.as_ref().filter(|s| s.done()).map(|s| s.ahead()) {
            self.position += ahead / self.rate;
            self.stretch = None;
        }
        Some(frame)
    }

    /// The next stereo frame, at its gain and volume. None once it ends.
    fn frame(&mut self, rate: f64) -> Option<[f32; 2]> {
        if self.ended {
            return None;
        }
        self.rate = rate;
        // Not started yet: silence, the clock running at its speed.
        if self.position < 0.0 {
            self.position += self.speed / rate;
            self.dry = [0.0; 2];
            return Some([0.0; 2]);
        }
        let Some(mut frame) = self.source() else {
            self.ended = true;
            return None;
        };
        self.tone(rate).run(&mut frame, rate as f32);
        self.heard = true;
        if self.gain != self.gain_to {
            let step = (GAIN_GLIDE * rate).recip() as f32;
            self.gain += (self.gain_to - self.gain).clamp(-step, step);
        }
        self.dry = [frame[0] * self.gain, frame[1] * self.gain];
        let level = self.gain * self.volume;
        let mut out = [frame[0] * level, frame[1] * level];
        if self.noise > 0.0 {
            let n = self.hiss.next(self.noise, rate as f32);
            out[0] += n[0];
            out[1] += n[1];
        }
        Some(out)
    }

    /// The effect's output this frame, fed with the song's last frame when
    /// it played one, or silence as its tail rings on.
    fn effect(&mut self, played: bool) -> [f32; 2] {
        let Some(fx) = self.fx.as_mut() else {
            return [0.0; 2];
        };
        let input = if played { [self.dry[0] * self.send, self.dry[1] * self.send] } else { [0.0; 2] };
        let wet = fx.run(input);
        [wet[0] * self.wet, wet[1] * self.wet]
    }
}

// ---------------------------------------------------------------- key lock

/// How far the stretch may run ahead of or behind where its speed puts it,
/// in seconds. A join can so jump twice this, one wave of a 42 Hz bass.
const DRIFT: f64 = 0.012;
/// It looks for a join from this far out, and takes a good one early.
const DRIFT_LOOK: f64 = 0.005;
/// How long a join fades from one place in the song to the other, seconds.
const JOIN: f64 = 0.018;
/// Seconds between looks for a join.
const LOOK_EVERY: f64 = 0.004;
/// How alike (1 the same) two places must be to join before they have to.
const ALIKE: f32 = 0.92;
/// Frames averaged into one for the first, rough search.
const ROUGH: usize = 4;

/// Plays a song faster or slower at the same pitch. The song plays as it is,
/// and once it has drifted some milliseconds from where its speed puts it,
/// fades across to another place in it that sounds the same: a wave or a few
/// further on, or back. A few joins a second, each where the song repeats
/// itself best. (Laying down grains all the time instead, some forty a
/// second, made it flutter like a voice through a fan.)
struct Stretch {
    /// The song's frames from `base` on.
    input: Vec<[f32; 2]>,
    base: u64,
    /// Where in the song its speed puts it.
    next: f64,
    /// The frame that plays next.
    at: u64,
    /// The place a join under way is fading to, how far it has got, and how
    /// alike the two are.
    join: Option<(u64, usize, f32)>,
    /// Frames until the next look for a join.
    wait: usize,
    /// The speed has been other than 1.
    moved: bool,
    /// Back at speed 1 with what was read used up: the stream plays on.
    finished: bool,
    ended: bool,
    // The constants above, in frames.
    drift: f64,
    look: f64,
    fade: usize,
    every: usize,
    /// Room for the rough search: the song around `at`, a frame in `ROUGH`.
    rough: Vec<f32>,
}

impl Stretch {
    fn new(rate: f64) -> Stretch {
        let rate = rate.max(8_000.0);
        let fade = (JOIN * rate) as usize;
        let drift = DRIFT * rate;
        Stretch {
            input: Vec::with_capacity(fade * 12),
            base: 0,
            next: 0.0,
            at: 0,
            join: None,
            wait: 0,
            moved: false,
            finished: false,
            ended: false,
            drift,
            look: DRIFT_LOOK * rate,
            fade,
            every: (LOOK_EVERY * rate) as usize,
            rough: Vec::with_capacity((fade + drift as usize * 5) / ROUGH + 8),
        }
    }

    fn reset(&mut self) {
        self.input.clear();
        self.base = 0;
        self.next = 0.0;
        self.at = 0;
        self.join = None;
        self.wait = 0;
        self.moved = false;
        self.finished = false;
        self.ended = false;
    }

    fn done(&self) -> bool {
        self.finished
    }

    /// Frames the song is ahead of where its speed puts it.
    fn ahead(&self) -> f64 {
        self.at as f64 - self.next
    }

    /// Reads the song until frame `upto` is in, or it ends.
    fn fill(&mut self, upto: u64, pull: &mut dyn FnMut() -> Option<[f32; 2]>) {
        while !self.ended && self.base + (self.input.len() as u64) < upto {
            match pull() {
                Some(frame) => self.input.push(frame),
                None => self.ended = true,
            }
        }
    }

    fn end(&self) -> u64 {
        self.base + self.input.len() as u64
    }

    fn get(&self, n: u64) -> [f32; 2] {
        n.checked_sub(self.base)
            .and_then(|i| self.input.get(i as usize))
            .copied()
            .unwrap_or([0.0; 2])
    }

    fn mono(&self, n: u64) -> f32 {
        let f = self.get(n);
        f[0] + f[1]
    }

    /// The place to join to that continues the song best, and how alike it
    /// is, leaving the drift within bounds on its other side.
    fn best(&mut self, pull: &mut dyn FnMut() -> Option<[f32; 2]>) -> Option<(u64, f32)> {
        let ahead = self.ahead();
        // Ahead of its place it goes back, behind it goes on.
        let (from, to) = if ahead > 0.0 {
            (-(ahead + self.drift), -ahead.min(self.look))
        } else {
            (-ahead.max(-self.look), self.drift - ahead)
        };
        let lowest = (self.at as i64 + from as i64).max(self.base as i64);
        let highest = self.at as i64 + to as i64;
        self.fill(highest.max(self.at as i64) as u64 + self.fade as u64 + 8, pull);
        // Too near its end to join: the rest plays as it is.
        if lowest > highest || (highest.max(self.at as i64) as usize + self.fade) as u64 > self.end() {
            return None;
        }

        // Roughly first, on the song averaged down.
        let start = lowest.min(self.at as i64) as u64;
        let stop = highest.max(self.at as i64) as u64 + self.fade as u64;
        let mut rough = std::mem::take(&mut self.rough);
        rough.clear();
        rough.extend((0..(stop - start) as usize / ROUGH).map(|i| {
            let n = start + (i * ROUGH) as u64;
            (0..ROUGH as u64).map(|k| self.mono(n + k)).sum::<f32>()
        }));
        let len = self.fade / ROUGH - 1;
        let here = (self.at - start) as usize / ROUGH;
        let first = (lowest as u64 - start) as usize / ROUGH;
        let last = ((highest as u64 - start) as usize / ROUGH).min(rough.len().saturating_sub(len));
        let found = (first..=last)
            .map(|i| (i, alike(len, |k| rough[here + k], |k| rough[i + k])))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        self.rough = rough;
        let (place, score) = found?;
        // A poor match that can wait isn't worth looking at closer.
        if score < ALIKE && ahead.abs() < self.drift {
            return None;
        }

        // Then to the frame.
        let centre = self.at as i64 + (place as i64 - here as i64) * ROUGH as i64;
        let near = ROUGH as i64;
        ((centre - near).max(lowest)..=(centre + near).min(highest))
            .map(|c| {
                let score = alike(self.fade, |k| self.mono(self.at + k as u64), |k| self.mono(c as u64 + k as u64));
                (c as u64, score)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn next(&mut self, speed: f64, pull: &mut dyn FnMut() -> Option<[f32; 2]>) -> Option<[f32; 2]> {
        let level = (speed - 1.0).abs() < 1e-6;
        self.moved |= !level;
        if self.join.is_none() {
            if level && self.moved && self.at >= self.end() {
                self.finished = true;
                self.next += speed;
                self.at += 1;
                return pull();
            }
            if !level && self.ahead().abs() >= self.look {
                if self.wait == 0 {
                    self.wait = self.every;
                    let must = self.ahead().abs() >= self.drift;
                    if let Some((to, score)) = self.best(pull) {
                        if to != self.at && (must || score >= ALIKE) {
                            self.join = Some((to, 0, score.clamp(0.0, 1.0)));
                        }
                    }
                }
                self.wait -= 1;
            }
        }
        self.fill(self.at + 1, pull);
        if self.at >= self.end() {
            return None;
        }
        let mut frame = self.get(self.at);
        if let Some((to, done, score)) = self.join {
            let x = (done as f32 + 0.5) / self.fade as f32;
            let b = 0.5 - 0.5 * (std::f32::consts::PI * x).cos();
            let a = 1.0 - b;
            // As loud through the join as either side of it: two places less
            // alike add up to less.
            let g = 1.0 / (a * a + b * b + 2.0 * a * b * score).sqrt();
            let other = self.get(to);
            for c in 0..2 {
                frame[c] = (frame[c] * a + other[c] * b) * g;
            }
            if done + 1 >= self.fade {
                self.at = to;
                self.join = None;
                self.wait = 0;
            } else {
                self.join = Some((to + 1, done + 1, score));
            }
        }
        self.at += 1;
        self.next += speed;
        // What no join can go back to.
        let keep = self.at.min(self.join.map_or(self.at, |j| j.0)).saturating_sub(self.drift as u64 * 3);
        if keep > self.base + self.fade as u64 * 4 {
            self.input.drain(..(keep - self.base) as usize);
            self.base = keep;
        }
        Some(frame)
    }
}

/// How alike two runs of sound are, 1 being the same. Half by the sound as
/// it is, which is mostly its bass, and half by its changes, mostly the rest.
fn alike(len: usize, a: impl Fn(usize) -> f32, b: impl Fn(usize) -> f32) -> f32 {
    let (mut ab, mut aa, mut bb) = (0.0f32, 1e-9f32, 1e-9f32);
    let (mut dab, mut daa, mut dbb) = (0.0f32, 1e-9f32, 1e-9f32);
    let (mut la, mut lb) = (a(0), b(0));
    for k in 1..len {
        let (x, y) = (a(k), b(k));
        let (dx, dy) = (x - la, y - lb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
        dab += dx * dy;
        daa += dx * dx;
        dbb += dy * dy;
        (la, lb) = (x, y);
    }
    // Silence is like silence.
    if aa < 1e-6 && bb < 1e-6 {
        return 1.0;
    }
    0.5 * ab / (aa * bb).sqrt() + 0.5 * dab / (daa * dbb).sqrt()
}

// ------------------------------------------------------------------ loops

/// Frames the loop crossfades over where it comes round, so it does not
/// click. About 6 ms.
const LOOP_FADE: usize = 256;

/// A stretch of a song played over and over. The first time round it is
/// the song itself, recorded. After that it plays back, fading at each turn
/// from the song as it carried on into the top of the loop.
///
/// A rolling loop plays the first `length` frames once, then each time round
/// only the first part of them that [`roll_length`] leaves, tighter and tighter.
struct Looper {
    buffer: Vec<[f32; 2]>,
    length: usize,
    played: usize,
    roll: bool,
    /// The frames the current time round lasts, how far into it, and how
    /// many times round have turned.
    pass: usize,
    at: usize,
    turns: u32,
}

/// How long a loop that rolls lasts the `pass`th time round (counting from
/// 0), starting from `first`, as a DJ rolls a loop: each size is played twice
/// and the next is half as long (2 beats twice, 1 beat twice, half a beat
/// twice, and so on), so the roll speeds up. It holds at a sixteenth of
/// `first`.
pub fn roll_length(first: f64, pass: u32) -> f64 {
    let step = (pass / 2).min(30);
    (first / 2f64.powi(step as i32)).max(first / 16.0)
}

impl Looper {
    fn new(frames: usize, roll: bool) -> Looper {
        let length = frames.max(LOOP_FADE * 2);
        // The first time round is the song itself; a roll repeats it at once
        // by the next, tighter, time round.
        let turns = u32::from(roll);
        let pass = (roll_length(length as f64, turns).round() as usize).max(LOOP_FADE * 2);
        Looper { buffer: Vec::with_capacity(length + LOOP_FADE), length, played: 0, roll, pass, at: 0, turns }
    }

    /// The next frame, and whether it came from the song rather than the
    /// loop.
    fn next(&mut self, live: &mut dyn FnMut() -> Option<[f32; 2]>) -> Option<([f32; 2], bool)> {
        let n = self.played;
        self.played += 1;
        if n < self.length {
            let frame = live()?;
            self.buffer.push(frame);
            return Some((frame, true));
        }
        let i = self.at;
        // The song as it carried on past the loop, for the turns to fade from.
        let fresh = n < self.length + LOOP_FADE;
        if fresh {
            let frame = live().unwrap_or([0.0; 2]);
            self.buffer.push(frame);
        }
        let frame = if i < LOOP_FADE {
            let t = i as f32 / LOOP_FADE as f32;
            let (a, b) = (self.buffer[i], self.buffer[self.pass + i]);
            [a[0] * t + b[0] * (1.0 - t), a[1] * t + b[1] * (1.0 - t)]
        } else {
            self.buffer[i]
        };
        self.at += 1;
        if self.at >= self.pass {
            self.at = 0;
            if self.roll {
                self.turns += 1;
                self.pass = (roll_length(self.length as f64, self.turns).round() as usize).max(LOOP_FADE * 2);
            }
        }
        Some((frame, fresh && i < LOOP_FADE))
    }
}

// ------------------------------------------------------------------ noise

/// White noise through a high pass that rises with it, so it rushes up.
#[derive(Default)]
struct Hiss {
    seed: u32,
    filter: Biquad,
    cutoff: f32,
}

impl Hiss {
    fn next(&mut self, level: f32, rate: f32) -> [f32; 2] {
        let cutoff = 300.0 + 6000.0 * level;
        if (cutoff - self.cutoff).abs() > 20.0 {
            self.filter.set(true, cutoff, rate);
            self.cutoff = cutoff;
        }
        let mut out = [0.0; 2];
        for (c, sample) in out.iter_mut().enumerate() {
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (self.seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
            *sample = self.filter.run(c, white) * level * level * 0.25;
        }
        out
    }
}

// ---------------------------------------------------------------- effects

/// A delay line.
struct Line {
    buffer: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(frames: usize) -> Line {
        Line { buffer: vec![0.0; frames.max(1)], at: 0 }
    }

    fn out(&self) -> f32 {
        self.buffer[self.at]
    }

    /// Puts `x` in and moves on.
    fn put(&mut self, x: f32) {
        self.buffer[self.at] = x;
        self.at = (self.at + 1) % self.buffer.len();
    }
}

/// One of Freeverb's damped feedback combs.
struct Comb {
    line: Line,
    store: f32,
}

impl Comb {
    fn run(&mut self, x: f32) -> f32 {
        let y = self.line.out();
        self.store = y * 0.8 + self.store * 0.2;
        self.line.put(x + self.store * 0.84);
        y
    }
}

fn allpass(line: &mut Line, x: f32) -> f32 {
    let delayed = line.out();
    line.put(x + delayed * 0.5);
    delayed - x
}

/// The transition's effect. Built before it reaches the audio thread, as
/// its buffers are large.
enum FxUnit {
    /// Freeverb: combs side by side, then allpasses, each side a little
    /// different so it spreads.
    Reverb { combs: Vec<[Comb; 2]>, passes: Vec<[Line; 2]> },
    PingPong { left: Line, right: Line },
    Echo { line: Line, tone: f32 },
}

impl FxUnit {
    fn new(effect: Effect, rate: u32) -> FxUnit {
        let scale = rate as f64 / 44_100.0;
        let frames = |n: f64| ((n * scale) as usize).max(1);
        let seconds = |s: f64| ((s * rate as f64).round() as usize).max(1);
        match effect.kind {
            EffectKind::Reverb => FxUnit::Reverb {
                combs: [1116.0, 1188.0, 1277.0, 1356.0, 1422.0, 1491.0, 1557.0, 1617.0]
                    .iter()
                    .map(|&n| [0.0, 23.0].map(|spread| Comb { line: Line::new(frames(n + spread)), store: 0.0 }))
                    .collect(),
                passes: [556.0, 441.0, 341.0, 225.0]
                    .iter()
                    .map(|&n| [0.0, 23.0].map(|spread| Line::new(frames(n + spread))))
                    .collect(),
            },
            EffectKind::PingPong(s) => FxUnit::PingPong { left: Line::new(seconds(s)), right: Line::new(seconds(s)) },
            EffectKind::Echo(s) => FxUnit::Echo { line: Line::new(seconds(s)), tone: 0.0 },
        }
    }

    fn run(&mut self, input: [f32; 2]) -> [f32; 2] {
        let x = (input[0] + input[1]) * 0.5;
        match self {
            FxUnit::Reverb { combs, passes } => {
                let mut out = [0.0; 2];
                for (c, sample) in out.iter_mut().enumerate() {
                    let mut y: f32 = combs.iter_mut().map(|pair| pair[c].run(x * 0.03)).sum();
                    for pair in passes.iter_mut() {
                        y = allpass(&mut pair[c], y);
                    }
                    *sample = y * 3.0;
                }
                out
            }
            FxUnit::PingPong { left, right } => {
                let (l, r) = (left.out(), right.out());
                left.put(x + r * 0.5);
                right.put(l * 0.5);
                [l * 0.8, r * 0.8]
            }
            FxUnit::Echo { line, tone } => {
                let y = line.out();
                // Each echo a little darker, as on tape.
                *tone += (y - *tone) * 0.4;
                line.put(x + *tone * 0.55);
                [y * 0.8, y * 0.8]
            }
        }
    }
}

// ------------------------------------------------------------------ mixer

pub enum Command {
    /// Mixes into `deck` by `plan`. The deck is already at `plan.in_from`.
    /// Made by `Command::start`, which builds what the plan needs.
    Start { deck: Deck, plan: Transition, extras: Extras },
    /// Plays `deck` the moment the current song ends, with no gap, and
    /// reports `token` in `followed`.
    Follow { deck: Deck, token: u64 },
    Unfollow,
    /// The levelling gain of the newest song.
    Gain(f32),
}

/// What a transition needs besides its plan, built before it reaches the
/// audio thread so nothing large is made there.
pub struct Extras {
    fx: Option<Box<FxUnit>>,
    looper: Option<Looper>,
    /// Seconds of itself the song going out plays before its singing stops.
    sung: Option<f64>,
}

impl Command {
    /// Mixes into `deck` by `plan`, at the mixer's `rate`.
    pub fn start(mut deck: Deck, plan: Transition, rate: u32) -> Command {
        if plan.key_lock {
            deck.lock_key(rate as f64);
        }
        if let Some(from) = plan.vocals.in_from {
            deck.stream.quieten(plan.in_from.max(0.0), plan.in_from + plan.played(Side::In, from));
        }
        let sung = plan.vocals.out_until.map(|t| plan.played(Side::Out, t));
        let extras = Extras {
            sung,
            fx: plan.effect.map(|e| Box::new(FxUnit::new(e, rate))),
            looper: plan.out_loop.map(|seconds| Looper::new((seconds * rate as f64).round() as usize, plan.loop_roll)),
        };
        Command::Start { deck, plan, extras }
    }
}

/// What the mixer tells the audio thread.
#[derive(Default)]
pub struct Monitor {
    /// Where the newest song is, in milliseconds of it.
    pub position_ms: AtomicU64,
    /// When the mixer was there (`audio::clock_ms`).
    pub position_at_ms: AtomicU64,
    /// The token of a song that just started through `Follow`.
    pub followed: AtomicU64,
    /// The transition under way: its length and how far it has got, in
    /// milliseconds. Zero length when none is.
    pub mix_length_ms: AtomicU64,
    pub mix_elapsed_ms: AtomicU64,
    /// When every lane of the transition has settled (the new song back at
    /// its own tempo, an echo's tail gone), in milliseconds of it.
    pub mix_settled_ms: AtomicU64,
    /// Which song leads the transition and how it is changed, and the
    /// other's speed and how much of the sound the new song is, as
    /// [`Heard::pack`] writes them. Zero when none is under way.
    pub mix_heard: [AtomicU64; 2],
}

/// The song a transition's listener mostly hears, and how its tempo and
/// pitch are changed from the recording, for a live tempo and key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heard {
    /// The louder song is the one coming in, else the one going out.
    pub incoming: bool,
    /// The louder song's speed, 1 for as recorded.
    pub tempo: f64,
    /// How far its pitch is moved, as a ratio: 1 under key lock.
    pub pitch: f64,
    /// The other song's speed, while it plays too.
    pub other_tempo: Option<f64>,
    /// How much of the sound the song coming in is, 0 to 1.
    pub share: f64,
}

impl Heard {
    const SCALE: f64 = 100_000.0;
    const MASK: u64 = (1 << 24) - 1;
    const SHARE_SCALE: f64 = 10_000.0;

    /// Two numbers, written and read together.
    pub fn pack(self) -> [u64; 2] {
        let part = |x: f64| ((x * Self::SCALE).round() as u64).clamp(1, Self::MASK);
        let share = (self.share.clamp(0.0, 1.0) * Self::SHARE_SCALE).round() as u64;
        [
            1 << 49 | (self.incoming as u64) << 48 | part(self.tempo) << 24 | part(self.pitch),
            share << 24 | self.other_tempo.map_or(0, part),
        ]
    }

    pub fn unpack(packed: [u64; 2]) -> Option<Heard> {
        let [louder, other] = packed;
        (louder >> 49 == 1).then(|| Heard {
            incoming: louder >> 48 & 1 == 1,
            tempo: (louder >> 24 & Self::MASK) as f64 / Self::SCALE,
            pitch: (louder & Self::MASK) as f64 / Self::SCALE,
            other_tempo: Some(other & Self::MASK).filter(|&t| t > 0).map(|t| t as f64 / Self::SCALE),
            share: (other >> 24) as f64 / Self::SHARE_SCALE,
        })
    }

    /// The tempo and key heard, as the status line shows them, for `songs`
    /// (going out, coming in): the tempo moves from the old song's to the
    /// new one's as the new one is heard more, so it glides even between
    /// songs whose beats meet at double time; the key is the louder song's.
    /// None without the louder song's tempo.
    pub fn shown(&self, songs: (Option<Summary>, Option<Summary>)) -> Option<(String, String)> {
        let (louder, other) = if self.incoming { (songs.1, songs.0) } else { (songs.0, songs.1) };
        let louder = louder?;
        let (bpm, key) = louder.heard(self.tempo, self.pitch);
        if bpm.is_empty() {
            return None;
        }
        let blended = match (other.filter(|s| s.bpm > 0.0), self.other_tempo) {
            (Some(other), Some(other_tempo)) => {
                let (loud, quiet) = (louder.bpm as f64 * self.tempo, other.bpm as f64 * other_tempo);
                let weight = if self.incoming { self.share } else { 1.0 - self.share };
                heard_tempo(quiet + (loud - quiet) * weight)
            }
            _ => bpm,
        };
        Some((blended, key))
    }
}

pub struct Mix {
    rate: u32,
    current: Option<Deck>,
    /// The song going out during a transition.
    outgoing: Option<Deck>,
    /// The transition under way, and frames since it started.
    active: Option<(Transition, u64)>,
    /// A transition waiting for the song going out to reach `out_at`.
    queued: Option<(Deck, Transition, Extras)>,
    follow: Option<(Deck, u64)>,
    commands: Receiver<Command>,
    monitor: Arc<Monitor>,
    /// Decks done with go back to the audio thread to be freed. Freeing a
    /// song's buffers here would hold up the audio callback.
    done: Sender<Deck>,
    frame: [f32; 2],
    channel: usize,
    until_block: u32,
}

impl Mix {
    pub fn new(
        rate: u32,
        deck: Deck,
        commands: Receiver<Command>,
        monitor: Arc<Monitor>,
        done: Sender<Deck>,
    ) -> Mix {
        Mix {
            rate: rate.max(1),
            current: Some(deck),
            outgoing: None,
            active: None,
            queued: None,
            follow: None,
            commands,
            monitor,
            done,
            frame: [0.0; 2],
            channel: 2,
            until_block: 0,
        }
    }

    fn retire(&self, deck: Option<Deck>) {
        if let Some(deck) = deck {
            let _ = self.done.send(deck);
        }
    }

    /// Tells the monitor where the newest song is.
    fn report_position(&mut self) {
        let Some(deck) = self.newest() else { return };
        let ms = (deck.position * 1000.0) as u64;
        self.monitor.position_at_ms.store(crate::audio::clock_ms(), Ordering::Relaxed);
        self.monitor.position_ms.store(ms, Ordering::Relaxed);
    }

    fn newest(&mut self) -> Option<&mut Deck> {
        match &mut self.queued {
            Some((deck, _, _)) => Some(deck),
            None => self.current.as_mut(),
        }
    }

    fn take_commands(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Start { deck, plan, extras } => {
                    // A newer transition replaces one still waiting.
                    let replaced = self.queued.take();
                    let undone = replaced.as_ref().is_some_and(|(_, _, extras)| extras.sung.is_some());
                    if let Some(current) = self.current.as_mut().filter(|_| extras.sung.is_some() || undone) {
                        let starts = plan.out_at.unwrap_or(0.0).max(current.position);
                        current.stream.quieten(starts + extras.sung.unwrap_or(f64::INFINITY), f64::INFINITY);
                    }
                    self.queued = Some((deck, plan, extras));
                    self.retire(replaced.map(|(deck, _, _)| deck));
                }
                Command::Follow { deck, token } => {
                    let old = self.follow.replace((deck, token)).map(|(d, _)| d);
                    self.retire(old);
                }
                Command::Unfollow => {
                    let old = self.follow.take().map(|(d, _)| d);
                    self.retire(old);
                }
                Command::Gain(gain) => {
                    if let Some(deck) = self.newest() {
                        deck.level(gain);
                    }
                }
            }
        }
    }

    /// Starts the waiting transition once the song going out reaches it.
    fn start_due(&mut self, force: bool) {
        let due = match (&self.queued, &self.current) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some((_, plan, _)), Some(current)) => {
                force || current.ended || plan.out_at.is_none_or(|at| current.position >= at)
            }
        };
        if !due {
            return;
        }
        let (deck, plan, extras) = self.queued.take().unwrap();
        // One still going is cut off for the new one.
        let old = self.outgoing.take();
        self.retire(old);
        self.outgoing = self.current.replace(deck);
        if let Some(out) = self.outgoing.as_mut() {
            out.fx = extras.fx;
            out.looper = extras.looper;
            // A ridden tempo moves the old song's speed too: under key lock
            // it keeps its pitch as well. It starts at its own speed, so the
            // stretch picks up exactly where the song is.
            let rides = plan.lanes.iter().any(|l| l.side == Side::Out && l.param == Param::Speed);
            if plan.key_lock && rides && out.stretch.is_none() {
                out.lock_key(self.rate as f64);
            }
        }
        self.active = Some((plan, 0));
        self.automate();
    }

    /// Sets each song's volume and speed from the lanes, for this frame.
    fn automate(&mut self) {
        let Some((plan, frames)) = &self.active else {
            return;
        };
        let rate = self.rate as f64;
        let t = *frames as f64 / rate;
        for lane in &plan.lanes {
            let deck = match lane.side {
                Side::Out => self.outgoing.as_mut(),
                Side::In => self.current.as_mut(),
            };
            let (Some(deck), Some(value)) = (deck, lane.value(t)) else {
                continue;
            };
            match lane.param {
                Param::Volume => deck.volume = value.clamp(0.0, 4.0),
                Param::Speed => deck.set_speed(value as f64),
                Param::Bass => deck.tone(rate).bass = value.clamp(0.0, 1.0),
                Param::Mid => deck.tone(rate).mid = value.clamp(0.0, 1.0),
                Param::Treble => deck.tone(rate).treble = value.clamp(0.0, 1.0),
                Param::HighPass => deck.tone(rate).high_pass = value,
                Param::LowPass => deck.tone(rate).low_pass = value,
                Param::Noise => deck.noise = value.clamp(0.0, 1.0),
                Param::Send => deck.send = value.clamp(0.0, 1.0),
                Param::Wet => deck.wet = value.clamp(0.0, 1.0),
            }
        }
    }

    /// The song the transition under way lets through loudest, by its
    /// volume lanes, and how it is changed.
    fn heard(&self) -> Option<Heard> {
        let (plan, frames) = self.active.as_ref()?;
        let t = *frames as f64 / self.rate as f64;
        let volume = |side: Side| {
            plan.lanes
                .iter()
                .find(|lane| lane.side == side && lane.param == Param::Volume)
                .and_then(|lane| lane.value(t))
                .unwrap_or(1.0)
        };
        // The song going out may have run out before the mix ends.
        let both = self.outgoing.is_some() && t < plan.length;
        let (louder_in, louder_out) = (volume(Side::In), volume(Side::Out));
        let incoming = louder_in >= louder_out || !both;
        let (deck, other) = if incoming {
            (self.current.as_ref()?, self.outgoing.as_ref())
        } else {
            (self.outgoing.as_ref()?, self.current.as_ref())
        };
        let pitch = if deck.stretch.is_some() { 1.0 } else { deck.speed };
        let share = match (both, louder_in + louder_out) {
            (true, sum) if sum > 0.0 => f64::from(louder_in / sum),
            (true, _) => 0.5,
            (false, _) => 1.0,
        };
        Some(Heard { incoming, tempo: deck.speed, pitch, other_tempo: other.filter(|_| both).map(|d| d.speed), share })
    }

    /// Mixes the next frame. None once nothing is left to play.
    fn next_frame(&mut self) -> Option<[f32; 2]> {
        if self.until_block == 0 {
            self.until_block = BLOCK;
            self.take_commands();
            self.report_position();
            let (length, settled, elapsed) = match &self.active {
                Some((plan, frames)) => {
                    ((plan.length * 1000.0) as u64, (plan.end() * 1000.0) as u64, *frames * 1000 / self.rate as u64)
                }
                None => (0, 0, 0),
            };
            self.monitor.mix_length_ms.store(length, Ordering::Relaxed);
            self.monitor.mix_settled_ms.store(settled, Ordering::Relaxed);
            self.monitor.mix_elapsed_ms.store(elapsed, Ordering::Relaxed);
            let heard = self.heard().map_or([0, 0], Heard::pack);
            for (slot, value) in self.monitor.mix_heard.iter().zip(heard) {
                slot.store(value, Ordering::Relaxed);
            }
        }
        self.until_block -= 1;
        self.start_due(false);
        let rate = self.rate as f64;
        if self.active.is_some() {
            self.automate();
        }
        let mut out = match self.current.as_mut().and_then(|d| d.frame(rate)) {
            Some(frame) => frame,
            None => {
                // The song ran out. What follows it starts on this frame.
                if let Some((deck, token)) = self.follow.take() {
                    let old = self.current.replace(deck);
                    self.retire(old);
                    self.monitor.followed.store(token, Ordering::SeqCst);
                    self.current.as_mut().and_then(|d| d.frame(rate)).unwrap_or([0.0; 2])
                } else if self.queued.is_some() {
                    self.start_due(true);
                    self.current.as_mut().and_then(|d| d.frame(rate)).unwrap_or([0.0; 2])
                } else if self.outgoing.is_none() {
                    return None;
                } else {
                    [0.0; 2]
                }
            }
        };
        if let Some((plan, frames)) = &mut self.active {
            let t = *frames as f64 / rate;
            *frames += 1;
            let (length, end) = (plan.length, plan.end());
            if let Some(deck) = self.outgoing.as_mut() {
                // The song stops at the end of the mix. Its effect's tail
                // rings on until the plan ends.
                let frame = if t < length { deck.frame(rate) } else { None };
                if let Some(frame) = frame {
                    out[0] += frame[0];
                    out[1] += frame[1];
                }
                let wet = deck.effect(frame.is_some());
                out[0] += wet[0];
                out[1] += wet[1];
                if frame.is_none() && (deck.fx.is_none() || t >= end) {
                    let old = self.outgoing.take();
                    self.retire(old);
                }
            }
            if t >= end && self.outgoing.is_none() {
                self.active = None;
            }
        }
        Some(out)
    }
}

impl Iterator for Mix {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.channel >= 2 {
            self.frame = self.next_frame()?;
            self.channel = 0;
        }
        let sample = self.frame[self.channel];
        self.channel += 1;
        Some(sample)
    }
}

impl rodio::Source for Mix {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    /// Seeks the newest song. A transition under way or waiting ends there: the song
    /// going out stops, and the one coming in plays on at full volume and
    /// its own speed.
    fn try_seek(&mut self, position: Duration) -> Result<(), rodio::source::SeekError> {
        // One just sent counts: the app already shows its song.
        self.take_commands();
        self.start_due(true);
        if self.active.take().is_some() {
            let old = self.outgoing.take();
            self.retire(old);
            if let Some(deck) = self.current.as_mut() {
                deck.volume = 1.0;
                deck.set_speed(1.0);
                if let Some(tone) = deck.tone.as_mut() {
                    tone.flat();
                }
            }
        }
        let Some(deck) = self.newest() else {
            return Ok(());
        };
        deck.seek(position.as_secs_f64())
            .map_err(|e| rodio::source::SeekError::Other(Box::new(std::io::Error::other(e))))?;
        // Paused, no frame is mixed to report it, and the timeline went
        // back to the old place.
        self.report_position();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_plan_goes_through_json_as_it_was() {
        let mut lanes: Vec<Lane> = PARAMS
            .iter()
            .map(|&(param, _)| Lane::new(Side::In, param, &[(0.0, 0.25, Curve::Linear), (2.5, 1.0, Curve::Smooth)]))
            .collect();
        lanes.push(Lane::new(Side::Out, Param::Volume, &[(0.0, 1.0, Curve::EaseIn), (8.0, 0.0, Curve::EaseOut)]));
        let plan = Transition {
            out_at: Some(181.25),
            in_from: 12.5,
            length: 8.0,
            lanes,
            effect: Some(Effect { kind: EffectKind::PingPong(0.375) }),
            out_loop: Some(1.875),
            loop_roll: true,
            key_lock: true,
            vocals: Vocals { out_until: Some(4.0), in_from: None },
        };
        assert_eq!(Transition::from_json(&plan.to_json()), Some(plan.clone()));
        for kind in [EffectKind::Reverb, EffectKind::Echo(0.5)] {
            let other = Transition { effect: Some(Effect { kind }), out_at: None, out_loop: None, ..plan.clone() };
            assert_eq!(Transition::from_json(&other.to_json()), Some(other));
        }
        // Something it doesn't know: no plan, not part of one.
        let mut newer = plan.to_json();
        newer["lanes"][0]["param"] = serde_json::json!("flanger");
        assert_eq!(Transition::from_json(&newer), None);
    }

    /// How loud a sine at `hz` comes out of a tone set by `setup`, in dB
    /// against how loud it went in, measured after the filters settle.
    fn tone_gain(hz: f32, setup: impl Fn(&mut Tone)) -> f32 {
        let rate = 48_000.0;
        let mut tone = Tone::new(rate);
        setup(&mut tone);
        // By power rather than peaks: a few samples a cycle miss the peaks.
        let (mut power_in, mut power_out) = (0.0f64, 0.0f64);
        for n in 0..(rate as usize) {
            let x = (2.0 * std::f64::consts::PI * hz as f64 * n as f64 / rate as f64).sin() as f32;
            let mut frame = [x, x];
            tone.run(&mut frame, rate);
            if n > rate as usize / 2 {
                power_in += (x * x) as f64;
                power_out += (frame[0] * frame[0]) as f64;
            }
        }
        10.0 * (power_out / power_in).log10() as f32
    }

    #[test]
    fn bass_goes_all_the_way() {
        // Kick drums sit around 50 Hz: two of them must never double.
        let (kick, mids, highs) =
            (tone_gain(50.0, |t| t.bass = 0.0), tone_gain(1000.0, |t| t.bass = 0.0), tone_gain(8000.0, |t| t.bass = 0.0));
        assert!(kick < -35.0, "50 Hz came out at {kick} dB");
        // The mids and highs are untouched.
        assert!(mids.abs() < 0.5, "1 kHz came out at {mids} dB");
        assert!(highs.abs() < 0.5, "8 kHz came out at {highs} dB");
    }

    #[test]
    fn bands_add_back_flat() {
        // Banded with every band at full is the song at full strength.
        for hz in [40.0, 200.0, 700.0, 2500.0, 10_000.0] {
            let db = tone_gain(hz, |t| {
                t.mid = 0.9999;
            });
            assert!(db.abs() < 0.3, "{hz} Hz came out at {db} dB");
        }
        // An 8 dB treble dip takes the highs down and leaves the bass.
        let dip = 10f32.powf(-8.0 / 20.0);
        assert!((tone_gain(10_000.0, |t| t.treble = dip) + 8.0).abs() < 0.5);
        assert!(tone_gain(60.0, |t| t.treble = dip).abs() < 0.5);
    }

    /// A mono song where every sample is `level`, `frames` long.
    struct Flat {
        level: f32,
        left: usize,
        speed: f64,
    }

    impl Iterator for Flat {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            self.left = self.left.checked_sub(1)?;
            Some(self.level)
        }
    }

    impl Stream for Flat {
        fn channels(&self) -> usize {
            1
        }
        fn set_speed(&mut self, speed: f64) {
            self.speed = speed;
        }
        fn seek(&mut self, _: f64) -> Result<(), String> {
            Ok(())
        }
    }

    fn flat(level: f32, frames: usize) -> Deck {
        Deck::new(Box::new(Flat { level, left: frames, speed: 1.0 }), 1.0)
    }

    #[test]
    fn a_gain_known_late_glides_in() {
        let mut deck = flat(1.0, 100_000);
        deck.level(0.8);
        assert_eq!(deck.frame(48_000.0).unwrap()[0], 0.8, "at once before it is heard");
        deck.level(0.3);
        let mut last = 0.8;
        for _ in 0..24_000 {
            let now = deck.frame(48_000.0).unwrap()[0];
            assert!((now - last).abs() < 0.0001, "{last} to {now}");
            last = now;
        }
        assert_eq!(last, 0.3);
    }

    #[test]
    fn each_song_loses_its_singing_over_its_own_part_of_the_mix() {
        type Quiet = std::sync::Arc<std::sync::Mutex<Option<(f64, f64)>>>;
        struct Sung(Flat, Quiet);
        impl Iterator for Sung {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                self.0.next()
            }
        }
        impl Stream for Sung {
            fn channels(&self) -> usize {
                1
            }
            fn set_speed(&mut self, _: f64) {}
            fn seek(&mut self, _: f64) -> Result<(), String> {
                Ok(())
            }
            fn quieten(&mut self, from: f64, to: f64) {
                *self.1.lock().unwrap() = Some((from, to));
            }
        }
        let sung = || {
            let quiet = Quiet::default();
            (Deck::new(Box::new(Sung(Flat { level: 0.1, left: 10_000, speed: 1.0 }, quiet.clone())), 1.0), quiet)
        };
        let mixed = || {
            let ((old, out_quiet), (new, in_quiet)) = (sung(), sung());
            let mut plan = Transition { out_at: Some(20.0), in_from: 3.0, ..Transition::fade(8.0) };
            plan.lanes.push(Lane::new(Side::In, Param::Speed, &[(0.0, 1.5, Curve::Linear)]));
            plan.vocals = Vocals { out_until: Some(4.0), in_from: Some(4.0) };
            let (mix, tx, _) = mixer(old);
            tx.send(Command::start(new, plan, 100)).unwrap();
            mix.take(2).for_each(drop);
            let (out, inn) = (*out_quiet.lock().unwrap(), *in_quiet.lock().unwrap());
            (out.unwrap(), inn.unwrap())
        };
        let (out, (from, to)) = mixed();
        assert_eq!(out, (24.0, f64::INFINITY));
        assert_eq!(from, 3.0);
        assert!((to - 9.0).abs() < 1e-6, "{to}");

        // A mix that keeps the singing, in place of one still waiting.
        let (old, quiet) = sung();
        let (mix, tx, _) = mixer(old);
        for vocals in [Vocals { out_until: Some(0.0), in_from: None }, Vocals::default()] {
            let plan = Transition { out_at: Some(20.0), vocals, ..Transition::fade(8.0) };
            tx.send(Command::start(sung().0, plan, 100)).unwrap();
        }
        mix.take(2).for_each(drop);
        let (from, _) = quiet.lock().unwrap().unwrap();
        assert_eq!(from, f64::INFINITY);
    }

    #[test]
    fn a_song_seeked_before_its_top_waits_in_silence() {
        let mut deck = flat(0.5, 1000);
        deck.seek(-0.25).unwrap();
        let played: Vec<f32> = (0..60).filter_map(|_| deck.frame(100.0)).map(|f| f[0]).collect();
        // A quarter of a second at 100 frames a second: 25 silent, then the
        // song from its top.
        assert!(played[..24].iter().all(|&s| s == 0.0), "{played:?}");
        assert!(played[27..].iter().all(|&s| s > 0.0), "{played:?}");
        assert!((deck.position - 0.35).abs() < 0.02, "{}", deck.position);
    }

    fn mixer(deck: Deck) -> (Mix, Sender<Command>, Arc<Monitor>) {
        let (tx, rx) = mpsc::channel();
        let (done, _) = mpsc::channel();
        let monitor = Arc::new(Monitor::default());
        (Mix::new(100, deck, rx, monitor.clone(), done), tx, monitor)
    }

    fn frames(mix: &mut Mix, count: usize) -> Vec<f32> {
        (0..count).filter_map(|_| mix.next_frame()).map(|f| f[0]).collect()
    }

    #[test]
    fn a_seek_as_a_mix_is_about_to_start_goes_to_the_new_song() {
        // Taken in by the mixer already, and only just sent.
        for heard in [0, 10] {
            let (mut mix, tx, monitor) = mixer(flat(0.25, 1000));
            frames(&mut mix, 10);
            let plan = Transition { out_at: Some(5.0), ..Transition::fade(1.0) };
            tx.send(Command::start(flat(0.5, 1000), plan, 100)).unwrap();
            frames(&mut mix, heard);
            rodio::Source::try_seek(&mut mix, Duration::from_secs(3)).unwrap();
            assert_eq!(monitor.position_ms.load(Ordering::Relaxed), 3000);
            // Alone and whole, past where the mix would have been too.
            let after = frames(&mut mix, 700);
            assert!(after[2..].iter().all(|&s| (s - 0.5).abs() < 1e-3), "{:?}", &after[..10]);
        }
    }

    #[test]
    fn a_crossfade_starts_with_the_old_song_and_ends_with_the_new() {
        let plan = Transition::fade(1.0);
        let out = &plan.lanes[0];
        let inn = &plan.lanes[1];
        assert_eq!((out.value(0.0), inn.value(0.0)), (Some(1.0), Some(0.0)));
        assert!(out.value(1.0).unwrap().abs() < 1e-6);
        assert!((inn.value(1.0).unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(out.value(-1.0), out.value(0.0));
        assert_eq!(inn.value(5.0), inn.value(1.0));
    }

    #[test]
    fn a_crossfade_keeps_the_loudness_steady() {
        let plan = Transition::fade(1.0);
        for step in 0..=100 {
            let t = step as f64 / 100.0;
            let (a, b) = (plan.lanes[0].value(t).unwrap(), plan.lanes[1].value(t).unwrap());
            assert!((a * a + b * b - 1.0).abs() < 1e-4, "at {t}");
        }
    }

    #[test]
    fn a_transition_waits_for_its_frame_in_the_old_song() {
        let (mut mix, tx, _) = mixer(flat(1.0, 1000));
        let mut plan = Transition::fade(0.5);
        plan.out_at = Some(0.2);
        tx.send(Command::start(flat(0.25, 1000), plan, 100)).unwrap();
        let out = frames(&mut mix, 30);
        // 100 frames a second: the old song alone for 20 frames.
        assert!(out[..20].iter().all(|&s| s == 1.0));
        assert_eq!(out[20], 1.0); // the fade's first frame is all old song
        assert!((out[29] - 1.0).abs() > 1e-3);
    }

    #[test]
    fn the_old_song_stops_when_the_transition_ends() {
        let (mut mix, tx, _) = mixer(flat(1.0, 1000));
        tx.send(Command::start(flat(0.25, 1000), Transition::fade(0.5), 100)).unwrap();
        let out = frames(&mut mix, 80);
        assert!(out[60..].iter().all(|&s| (s - 0.25).abs() < 1e-6));
    }

    #[test]
    fn a_followed_song_starts_on_the_next_frame() {
        let (mut mix, tx, monitor) = mixer(flat(1.0, 10));
        tx.send(Command::Follow { deck: flat(0.5, 10), token: 7 }).unwrap();
        let out = frames(&mut mix, 20);
        assert_eq!(out.len(), 20);
        assert_eq!((out[9], out[10]), (1.0, 0.5));
        assert_eq!(monitor.followed.load(Ordering::SeqCst), 7);
        assert!(mix.next_frame().is_none());
    }

    #[test]
    fn speed_lanes_move_the_song_coming_in() {
        let (mut mix, tx, monitor) = mixer(flat(1.0, 1000));
        let mut plan = Transition::fade(0.2);
        plan.lanes.push(Lane::new(Side::In, Param::Speed, &[(0.0, 1.5, Curve::Linear), (0.2, 1.5, Curve::Linear), (0.4, 1.0, Curve::Smooth)]));
        tx.send(Command::start(flat(0.5, 1000), plan, 100)).unwrap();
        frames(&mut mix, 100);
        let speed = mix.current.as_ref().unwrap().speed;
        assert_eq!(speed, 1.0);
        // 0.2 s at 1.5, then a smooth ease to 1 over 0.2 s, then 0.6 s.
        let seconds = mix.current.as_ref().unwrap().position;
        assert!((seconds - (0.3 + 0.25 + 0.6)).abs() < 0.03, "{seconds}");
        let _ = monitor;
    }

    /// Times a signal crosses zero going up, a second.
    fn pitch(samples: &[f32], rate: f32) -> f32 {
        let ups = samples.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        ups as f32 * rate / samples.len() as f32
    }

    #[test]
    fn heard_survives_packing() {
        let heard = Heard { incoming: true, tempo: 1.03125, pitch: 1.0, other_tempo: Some(0.97), share: 0.625 };
        assert_eq!(Heard::unpack(heard.pack()), Some(heard));
        let alone = Heard { other_tempo: None, share: 1.0, ..heard };
        assert_eq!(Heard::unpack(alone.pack()), Some(alone));
        assert_eq!(Heard::unpack([0, 0]), None);
    }

    #[test]
    fn the_tempo_heard_glides_from_one_song_to_the_other() {
        let song = |bpm| Summary { bpm, steady: true, key: Some(0), key_confidence: 1.0 };
        let songs = (Some(song(85.0)), Some(song(170.0)));
        let heard = |share: f64| Heard { incoming: share >= 0.5, tempo: 1.0, pitch: 1.0, other_tempo: Some(1.0), share };
        let bpm = |share| heard(share).shown(songs).unwrap().0;
        assert_eq!(bpm(0.0), "85.0");
        assert_eq!(bpm(0.5), "127.5");
        assert_eq!(bpm(1.0), "170.0");
        // The old song gone: the new one's alone.
        let alone = Heard { other_tempo: None, ..heard(1.0) };
        assert_eq!(alone.shown(songs).unwrap().0, "170.0");
    }

    #[test]
    fn key_lock_changes_the_speed_but_not_the_pitch() {
        const RATE: f32 = 48_000.0;
        let mut n = 0u64;
        let mut sine = || {
            n += 1;
            let v = (2.0 * std::f32::consts::PI * 440.0 * n as f32 / RATE).sin();
            Some([v, v])
        };
        let mut stretch = Stretch::new(RATE as f64);
        let out: Vec<f32> = (0..48_000).map(|_| stretch.next(1.05, &mut sine).unwrap()[0]).collect();
        let heard = pitch(&out[4096..], RATE);
        assert!((heard - 440.0).abs() < 4.0, "{heard} Hz");
        // A second out took about 1.05 s of the song.
        assert!((stretch.next / RATE as f64 - 1.05).abs() < 0.02, "{}", stretch.next);
        // Back at speed 1 it hands over to the song itself, seamlessly.
        let mut last = 0.0;
        for _ in 0..20_000 {
            last = stretch.next(1.0, &mut sine).unwrap()[0];
        }
        assert!(stretch.done());
        let next = stretch.next(1.0, &mut sine).unwrap()[0];
        assert!((next - last).abs() < 0.1, "jumped from {last} to {next}");
    }

    #[test]
    fn key_lock_leaves_most_of_the_song_as_it_is() {
        const RATE: f64 = 48_000.0;
        // A bass and a note over it, sped up 3% for 10 s.
        let mut n = 0u64;
        let mut song = || {
            n += 1;
            let t = n as f64 / RATE;
            let v = (0.5 * (t * 50.0 * std::f64::consts::TAU).sin() + 0.2 * (t * 311.0 * std::f64::consts::TAU).sin()) as f32;
            Some([v, v])
        };
        let mut stretch = Stretch::new(RATE);
        let (mut joins, mut joining, mut furthest) = (0, false, 0.0f64);
        let mut out = Vec::new();
        for _ in 0..480_000 {
            out.push(stretch.next(1.03, &mut song).unwrap()[0]);
            joins += (stretch.join.is_some() && !joining) as usize;
            joining = stretch.join.is_some();
            furthest = furthest.max(stretch.ahead().abs());
        }
        // The grains before this made a join every 21 ms, over 460.
        assert!(joins < 200, "{joins} joins");
        assert!(furthest < 0.016 * RATE, "{furthest} frames out of place");
        // As loud throughout, every 60 ms (three waves of the bass).
        let level = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        let levels: Vec<f32> = out.chunks_exact(2880).map(level).collect();
        let (low, high) = levels.iter().fold((f32::MAX, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(high / low < 1.1, "{low} to {high}");
    }

    #[test]
    fn key_lock_waits_for_the_speed_to_move() {
        // A ride starts at the song's own speed: that isn't being back at it.
        let mut n = 0.0f32;
        let mut ramp = || {
            n += 1.0;
            Some([n, n])
        };
        let mut stretch = Stretch::new(48_000.0);
        for i in 0..5000 {
            assert_eq!(stretch.next(1.0, &mut ramp).unwrap()[0], i as f32 + 1.0);
        }
        assert!(!stretch.done());
    }

    #[test]
    fn a_loop_repeats_the_song_after_its_first_time_round() {
        let mut n = 0.0f32;
        let mut ramp = || {
            n += 1.0;
            Some([n, n])
        };
        let mut looper = Looper::new(1000, false);
        let first: Vec<f32> = (0..1000).map(|_| looper.next(&mut ramp).unwrap().0[0]).collect();
        let again: Vec<f32> = (0..1000).map(|_| looper.next(&mut ramp).unwrap().0[0]).collect();
        assert_eq!(first[0], 1.0);
        assert_eq!(&again[LOOP_FADE..], &first[LOOP_FADE..]);
        // Each turn fades from the song as it carried on into the loop.
        assert!((again[0] - 1001.0).abs() < 1e-3);
        let third = looper.next(&mut ramp).unwrap();
        assert!(!third.1);
    }

    /// A rolling loop plays its first beats once, then half of them, then half
    /// of that, down to an eighth and holding there, each time round the start
    /// of what was recorded.
    #[test]
    fn a_rolling_loop_repeats_a_shorter_stretch_each_time_round() {
        let mut n = 0.0f32;
        let mut ramp = || {
            n += 1.0;
            Some([n, n])
        };
        let length = 8000;
        let mut looper = Looper::new(length, true);
        let mut play = |frames: usize| -> Vec<f32> { (0..frames).map(|_| looper.next(&mut ramp).unwrap().0[0]).collect() };
        let first = play(length);
        assert_eq!(first[0], 1.0);
        // The first size twice, then half as long twice, a quarter twice.
        for (turn, frames) in [(1, 8000), (2, 4000), (3, 4000), (4, 2000), (5, 2000), (6, 1000)] {
            let again = play(frames);
            assert_eq!(&again[LOOP_FADE..], &first[LOOP_FADE..frames], "time round {turn}");
        }
        // It holds at a sixteenth.
        assert_eq!(roll_length(8000.0, 40), 500.0);
    }

    #[test]
    fn a_looped_old_song_plays_on_past_its_own_end() {
        // 100 frames a second: the old song has 7 s left, the mix lasts 10,
        // looping its first 6 s, so its last 3 s come after its real end.
        let (mut mix, tx, _) = mixer(flat(1.0, 700));
        let mut plan = Transition::fade(10.0);
        plan.out_loop = Some(6.0);
        tx.send(Command::start(flat(0.0, 2000), plan, 100)).unwrap();
        let out = frames(&mut mix, 1100);
        assert_eq!(out.len(), 1100);
        // The new song is silent, so all that is heard is the old one: still
        // there after frame 700, fading with the mix, never dropping out.
        assert!(out[700..950].iter().all(|&s| s > 0.01), "dropped out: {:?}", out[700..950].iter().position(|&s| s <= 0.01));
        // Gone once the mix is over.
        assert!(out[1010..].iter().all(|&s| s.abs() < 1e-6));
    }

    #[test]
    fn a_ridden_tempo_locks_the_old_songs_key_too() {
        let (mut mix, tx, _) = mixer(flat(1.0, 1000));
        let mut plan = Transition::fade(2.0);
        plan.key_lock = true;
        plan.lanes.push(Lane::new(Side::Out, Param::Speed, &[(0.0, 1.0, Curve::Linear), (2.0, 0.8, Curve::Linear)]));
        tx.send(Command::start(flat(0.5, 1000), plan, 100)).unwrap();
        let _ = frames(&mut mix, 50);
        assert!(mix.outgoing.as_ref().is_some_and(|d| d.stretch.is_some()));
        // Without its speed moving, the old song plays as it was.
        let (mut mix, tx, _) = mixer(flat(1.0, 1000));
        let mut plan = Transition::fade(2.0);
        plan.key_lock = true;
        tx.send(Command::start(flat(0.5, 1000), plan, 100)).unwrap();
        let _ = frames(&mut mix, 50);
        assert!(mix.outgoing.as_ref().is_some_and(|d| d.stretch.is_none()));
    }

    #[test]
    fn the_monitor_tells_how_far_the_mix_has_got() {
        let (mut mix, tx, monitor) = mixer(flat(1.0, 1000));
        tx.send(Command::start(flat(0.5, 1000), Transition::fade(2.0), 100)).unwrap();
        let _ = frames(&mut mix, 100);
        assert_eq!(monitor.mix_length_ms.load(Ordering::Relaxed), 2000);
        let elapsed = monitor.mix_elapsed_ms.load(Ordering::Relaxed);
        assert!(elapsed > 0 && elapsed < 2000, "{elapsed}");
        let _ = frames(&mut mix, 300);
        assert_eq!(monitor.mix_length_ms.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn an_echo_rings_on_after_the_old_song_stops() {
        let (mut mix, tx, _) = mixer(flat(1.0, 1000));
        let mut plan = Transition::fade(0.5);
        plan.effect = Some(Effect { kind: EffectKind::Echo(0.1) });
        plan.lanes.push(Lane::new(Side::Out, Param::Send, &[(0.0, 1.0, Curve::Linear)]));
        plan.lanes.push(Lane::new(Side::Out, Param::Wet, &[(0.0, 1.0, Curve::Linear), (2.0, 1.0, Curve::Linear)]));
        tx.send(Command::start(flat(0.0, 1000), plan, 100)).unwrap();
        let out = frames(&mut mix, 300);
        // The new song is silent: all that is heard past 0.5 s is the echo.
        assert!(out[55..80].iter().any(|&s| s.abs() > 0.05));
        assert!(out[250..].iter().all(|&s| s == 0.0));
    }
}

/// Renders a beat matched mix between two saved songs into a WAV, through
/// the real mixer: `TONEARM_MIX="<file out> <file in> <wav>" cargo test
/// render_mix --release -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn render_mix() {
    use std::io::Write;
    let Ok(spec) = std::env::var("TONEARM_MIX") else {
        return;
    };
    let parts: Vec<&str> = spec.split('|').collect();
    let (out_path, in_path, wav) = (parts[0], parts[1], parts[2]);
    const RATE: u32 = 44_100;
    let open = |path: &str| crate::decode::Track::open(Box::new(std::fs::File::open(path).unwrap()), RATE).unwrap();
    let analyze = |path: &str| crate::analysis::analyze_file(std::path::Path::new(path)).unwrap();
    let (mut a, mut b) = (analyze(out_path), analyze(in_path));
    // Bar starts from elsewhere, as JSON files of {"downbeats": [seconds]},
    // in place of the analyzer's: TONEARM_DOWNBEATS="<out json>|<in json>".
    if let Ok(files) = std::env::var("TONEARM_DOWNBEATS") {
        for (analysis, file) in [&mut a, &mut b].into_iter().zip(files.split('|')) {
            let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
            let bars: Vec<f32> = json["downbeats"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            eprintln!("{file}: {} bars in place of {}", bars.len(), analysis.downbeats.len());
            analysis.grid_start = bars[0];
            analysis.downbeats = bars;
        }
    }
    eprintln!("out {:.2} BPM ({:.2}), in {:.2} BPM ({:.2})", a.bpm, a.bpm_confidence, b.bpm, b.bpm_confidence);
    let out_track = open(out_path);
    let length = rodio::Source::total_duration(&out_track).unwrap().as_secs_f64();
    let preset = std::env::var("TONEARM_MIX_PRESET").unwrap_or_default();
    let preset = crate::transition::Preset::OFFERED
        .into_iter()
        .find(|p| p.name().eq_ignore_ascii_case(&preset))
        .unwrap_or(crate::transition::Preset::Blend);
    // "auto" mixes as Auto does in the app, which can keep the new song's key.
    let settings = if std::env::var("TONEARM_MIX_PRESET").is_ok_and(|p| p.eq_ignore_ascii_case("auto")) {
        crate::transition::Settings::auto(Some(&a), Some(&b), true)
    } else {
        crate::transition::Settings::preset(preset)
    };
    eprintln!("  settings: {settings:?}");
    let plan = crate::transition::plan(settings, Some(&a), length, Some(&b), 8.0);
    assert!(plan.out_at.is_some(), "these two cannot be beat matched");
    let at = plan.out_at.unwrap();
    eprintln!("mix at {at:.2}s of {length:.0}s, into {:.2}s, {:.1}s long", plan.in_from, plan.length);
    eprintln!(
        "  speed of the new song {:.4} (out {:.2} BPM, in {:.2} BPM whole song)",
        plan.lanes.iter().find(|l| l.param == Param::Speed).and_then(|l| l.value(0.0)).unwrap_or(1.0),
        a.bpm,
        b.bpm
    );
    let lead = 12.0;
    let seconds = lead + plan.length + 20.0;
    // The mix, and each song alone through the same plan, to measure.
    let render = |keep_out: bool, keep_in: bool| -> Vec<f32> {
        let mut plan = plan.clone();
        for lane in plan.lanes.iter_mut().filter(|l| l.param == Param::Volume) {
            let keep = if lane.side == Side::Out { keep_out } else { keep_in };
            if !keep {
                lane.keys.iter_mut().for_each(|k| k.value = 0.0);
            }
        }
        let mut out = Deck::new(Box::new(open(out_path)), 1.0);
        out.seek(at - lead).unwrap();
        let mut inn = Deck::new(Box::new(open(in_path)), 1.0);
        inn.seek(plan.in_from).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (done, _keep) = std::sync::mpsc::channel();
        let mut mix = Mix::new(RATE, out, rx, Arc::new(Monitor::default()), done);
        tx.send(Command::start(inn, plan, RATE)).unwrap();
        (&mut mix).take((seconds * RATE as f64) as usize * 2).collect()
    };
    // How far the songs' onsets sit apart over the overlap, in ms.
    let mono = |s: &[f32]| -> Vec<f32> { s.chunks(2).map(|f| 0.5 * (f[0] + f[1])).collect() };
    let window = |s: Vec<f32>| -> Vec<f32> {
        let from = (lead * RATE as f64) as usize;
        s[from..from + (plan.length * RATE as f64) as usize].to_vec()
    };
    let (full_out, full_in) = (mono(&render(true, false)), mono(&render(false, true)));
    // The whole of each, not only the mix, and where the mix is in them.
    for (name, stem) in [("out", &full_out), ("in", &full_in)] {
        let bytes: Vec<u8> = stem.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(format!("{wav}.{name}.full.f32"), bytes).unwrap();
    }
    std::fs::write(format!("{wav}.timing.txt"), format!("{lead} {}", plan.length)).unwrap();
    let (out_stem, in_stem) = (window(full_out.clone()), window(full_in.clone()));
    // Each song's part of the mix on its own, as raw mono f32 at RATE, for
    // looking at kicks and snares separately.
    for (name, stem) in [("out", &out_stem), ("in", &in_stem)] {
        let bytes: Vec<u8> = stem.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(format!("{wav}.{name}.f32"), bytes).unwrap();
    }
    let (a_curve, frame_rate) = crate::analysis::onset_curve(&out_stem, RATE as f32);
    let (b_curve, _) = crate::analysis::onset_curve(&in_stem, RATE as f32);
    let score = |lag: i32| -> f32 {
        (0..a_curve.len() as i32)
            .filter_map(|i| Some(a_curve[i as usize] * *b_curve.get((i + lag).max(0) as usize)?))
            .sum()
    };
    let lags: Vec<(i32, f32)> = (-12..=12).map(|l| (l, score(l))).collect();
    let best = lags.iter().max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
    // A wide look, a beat and a half either side, because the fine search
    // above cannot tell a beat out from a beat in.
    let wide_reach = (1.5 * 60.0 / a.bpm as f64 * frame_rate as f64) as i32;
    let wide: Vec<(i32, f32)> = (-wide_reach..=wide_reach).map(|l| (l, score(l))).collect();
    let wide_best = wide.iter().max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
    let at_zero = score(0);
    eprintln!(
        "  wide search (a beat is {:.0} ms): strongest at {:+.0} ms; at 0 ms the fit is {:.0}% of that",
        60_000.0 / a.bpm,
        wide_best.0 as f32 * 1000.0 / frame_rate,
        100.0 * at_zero / wide_best.1.max(1e-9)
    );
    // Strong peaks one beat apart say whether it could just as well be a beat off.
    let beat_frames = (60.0 / a.bpm as f64 * frame_rate as f64).round() as i32;
    for k in [-2, -1, 1, 2] {
        eprintln!(
            "    fit at {:+} beats: {:.0}% of the fit at 0",
            k,
            100.0 * score(k * beat_frames) / at_zero.max(1e-9)
        );
    }
    eprintln!(
        "onsets of the song coming in sit {:+.0} ms from the song going out (one frame is {:.1} ms)",
        best.0 as f32 * 1000.0 / frame_rate,
        1000.0 / frame_rate
    );
    // The same, over the first and the last third of the mix, to show drift.
    for (name, from, to) in [("first third", 0, a_curve.len() / 3), ("last third", a_curve.len() * 2 / 3, a_curve.len())] {
        let part = |lag: i32| -> f32 {
            (from..to).filter_map(|i| Some(a_curve[i] * *b_curve.get((i as i32 + lag).max(0) as usize)?)).sum()
        };
        let best = (-40..=40).map(|l| (l, part(l))).max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
        eprintln!("  {name}: {:+.0} ms", best.0 as f32 * 1000.0 / frame_rate);
    }
    let samples: Vec<i16> = render(true, true)
        .into_iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
        .collect();
    let mut file = std::fs::File::create(wav).unwrap();
    let bytes = samples.len() as u32 * 2;
    let mut header = Vec::new();
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + bytes).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&RATE.to_le_bytes());
    header.extend_from_slice(&(RATE * 4).to_le_bytes());
    header.extend_from_slice(&4u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&bytes.to_le_bytes());
    file.write_all(&header).unwrap();
    file.write_all(&samples.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    eprintln!("wrote {wav}: the mix starts {lead}s in");
}
