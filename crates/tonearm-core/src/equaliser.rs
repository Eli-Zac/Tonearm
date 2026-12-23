//! The equaliser: six bands on whatever plays, cast included, with presets.
//! It belongs to the device, not the account, as it suits the speakers or
//! headphones there. A mix saved or shared is made without it.
//!
//! Off, or with every band at 0, the sound passes through untouched. Boosts
//! are given half their room by turning the whole down, and a limiter holds
//! what still goes over, so no setting distorts.

use crate::store;
use serde_json::{json, Value};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

const BANDS: usize = 6;
/// Each band's middle, in Hz. The first and last reach on to the ends.
const HZ: [f32; BANDS] = [60.0, 150.0, 400.0, 1000.0, 2400.0, 15000.0];
const BAND_NAMES: [&str; BANDS] = ["60 Hz", "150 Hz", "400 Hz", "1 kHz", "2.4 kHz", "15 kHz"];
/// How far a band goes up and down, in dB.
const RANGE: f32 = 12.0;
/// How wide each band is: at 1 its neighbours just meet.
const Q: f32 = 1.0;
/// Frames between steps of a band on its way to a new setting, and the
/// share of the way each step goes: a move takes about 50 ms.
const STEP: usize = 64;
const EASE: f32 = 0.08;
/// How long the limiter takes to let go, in seconds.
const RELEASE: f32 = 0.2;

const PRESETS: [(&str, [f32; BANDS]); 13] = [
    ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass booster", [6.0, 4.5, 1.5, 0.0, 0.0, 0.0]),
    ("Bass reducer", [-6.0, -4.5, -1.5, 0.0, 0.0, 0.0]),
    ("Treble booster", [0.0, 0.0, 0.0, 1.0, 3.5, 6.0]),
    ("Treble reducer", [0.0, 0.0, 0.0, -1.0, -3.5, -6.0]),
    ("Voices", [-3.0, -2.0, 1.0, 4.0, 4.0, 0.0]),
    ("Acoustic", [3.0, 2.5, 1.0, 1.0, 2.5, 2.0]),
    ("Classical", [3.0, 2.0, -1.0, -1.0, 1.0, 3.0]),
    ("Electronic", [5.0, 3.5, -1.0, 0.5, 2.0, 5.0]),
    ("Hip-hop", [5.5, 4.0, 0.5, -1.0, 1.5, 3.0]),
    ("Pop", [-1.0, 1.0, 3.0, 3.0, 1.0, -1.0]),
    ("Rock", [4.5, 3.0, -1.5, -0.5, 2.5, 4.5]),
    ("Small speakers", [-6.0, 3.0, 2.0, 0.0, 1.5, 3.0]),
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Settings {
    on: bool,
    /// In dB, from -`RANGE` to `RANGE`.
    bands: [f32; BANDS],
    /// The bands as the user last moved them, for Custom to bring back.
    own: Option<[f32; BANDS]>,
}

/// The equaliser as both apps show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub on: bool,
    /// The presets, and Custom once a band has been moved.
    pub presets: Vec<&'static str>,
    pub preset: usize,
    pub bands: Vec<ShownBand>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownBand {
    pub name: &'static str,
    /// Where its knob sits: 0 at the bottom, 1 at the top.
    pub at: f32,
    /// "+4.5 dB"
    pub value: String,
}

impl Settings {
    /// Which of `PRESETS` this is, or the one past them for Custom.
    fn preset(&self) -> usize {
        PRESETS.iter().position(|(_, bands)| *bands == self.bands).unwrap_or(PRESETS.len())
    }

    fn shown(&self) -> Shown {
        let own = self.own.is_some().then_some("Custom");
        Shown {
            on: self.on,
            presets: PRESETS.iter().map(|(name, _)| *name).chain(own).collect(),
            preset: self.preset(),
            bands: BAND_NAMES
                .into_iter()
                .zip(self.bands)
                .map(|(name, db)| ShownBand { name, at: (db + RANGE) / (2.0 * RANGE), value: db_text(db) })
                .collect(),
        }
    }

    fn pick(self, preset: usize) -> Settings {
        let bands = PRESETS.get(preset).map(|(_, bands)| *bands).or(self.own).unwrap_or(self.bands);
        Settings { on: true, bands, ..self }
    }

    /// Whole at 0, so a band is easy to put back.
    fn move_band(mut self, band: usize, at: f32) -> Settings {
        let db = (at.clamp(0.0, 1.0) * 2.0 - 1.0) * RANGE;
        if let Some(slot) = self.bands.get_mut(band) {
            *slot = if db.abs() < 0.6 { 0.0 } else { (db * 2.0).round() / 2.0 };
            self.own = Some(self.bands);
            self.on = true;
        }
        self
    }

    /// What the sound gets: nothing while off.
    fn heard(&self) -> [f32; BANDS] {
        if self.on { self.bands } else { [0.0; BANDS] }
    }
}

const FILE: &str = "equaliser";

static NOW: Mutex<Option<Settings>> = Mutex::new(None);
/// Counts up with each change, for the thread that plays.
static CHANGES: AtomicU32 = AtomicU32::new(1);

fn read(saved: &Value) -> Option<[f32; BANDS]> {
    let mut bands = [0.0; BANDS];
    for (band, value) in bands.iter_mut().zip(saved.as_array()?) {
        *band = (value.as_f64()? as f32).clamp(-RANGE, RANGE);
    }
    Some(bands)
}

fn settings() -> Settings {
    *NOW.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| {
        let saved: Value = store::load(FILE).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Settings {
            on: saved["on"].as_bool().unwrap_or(false),
            bands: read(&saved["bands"]).unwrap_or_default(),
            own: read(&saved["own"]),
        }
    })
}

fn change(to: Settings) {
    *NOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// Writes the settings down, as a slider lets go or a choice is made.
pub fn save() {
    let Settings { on, bands, own } = settings();
    let _ = store::save(FILE, &json!({ "on": on, "bands": bands, "own": own }).to_string());
}

pub fn shown() -> Shown {
    settings().shown()
}

pub fn set_on(on: bool) {
    change(Settings { on, ..settings() });
    save();
}

/// Takes one of `Shown::presets`, turning the equaliser on.
pub fn pick(preset: usize) {
    change(settings().pick(preset));
    save();
}

/// Moves a band's knob to `at`, heard at once; `save` when it is let go.
pub fn move_band(band: usize, at: f32) {
    change(settings().move_band(band, at));
}

/// "+4.5 dB", for a band's value.
fn db_text(db: f32) -> String {
    let sign = if db > 0.0 { "+" } else { "" };
    if db.fract() == 0.0 { format!("{sign}{db:.0} dB") } else { format!("{sign}{db:.1} dB") }
}

/// A band's filter, from the Audio EQ Cookbook: a shelf at either end, a
/// bell between.
#[derive(Clone, Copy, Default)]
struct Band {
    b: [f32; 3],
    a: [f32; 2],
    /// What each channel carries over to the next frame.
    kept: [[f32; 2]; 2],
}

impl Band {
    fn set(&mut self, band: usize, db: f32, rate: f32) {
        let gain = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * (HZ[band] / rate).min(0.45);
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * Q));
        let (b, a) = if band == 0 || band == BANDS - 1 {
            // The high shelf is the low one with the spectrum turned over.
            let cos = if band == 0 { cos } else { -cos };
            let turned = if band == 0 { 1.0 } else { -1.0 };
            let (up, down, root) = (gain + 1.0, gain - 1.0, 2.0 * gain.sqrt() * alpha);
            (
                [gain * (up - down * cos + root), turned * 2.0 * gain * (down - up * cos), gain * (up - down * cos - root)],
                [up + down * cos + root, turned * -2.0 * (down + up * cos), up + down * cos - root],
            )
        } else {
            ([1.0 + alpha * gain, -2.0 * cos, 1.0 - alpha * gain], [1.0 + alpha / gain, -2.0 * cos, 1.0 - alpha / gain])
        };
        self.b = b.map(|v| v / a[0]);
        self.a = [a[1] / a[0], a[2] / a[0]];
    }

    fn run(&mut self, channel: usize, x: f32) -> f32 {
        let kept = &mut self.kept[channel];
        let y = self.b[0] * x + kept[0];
        kept[0] = self.b[1] * x - self.a[0] * y + kept[1];
        kept[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// How much louder it makes `hz`, in dB.
    fn at(&self, hz: f32, rate: f32) -> f32 {
        let w = 2.0 * PI * hz / rate;
        let size = |c: [f32; 3]| {
            let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
            let im = c[1] * w.sin() + c[2] * (2.0 * w).sin();
            re * re + im * im
        };
        10.0 * (size(self.b) / size([1.0, self.a[0], self.a[1]])).log10()
    }
}

/// The most any pitch is turned up by, in dB.
fn loudest(bands: &[Band; BANDS], rate: f32) -> f32 {
    (0..60)
        .map(|i| 30.0 * 2f32.powf(i as f32 / 6.4))
        .filter(|hz| *hz < rate * 0.48)
        .map(|hz| bands.iter().map(|band| band.at(hz, rate)).sum())
        .fold(0.0, f32::max)
}

/// The equaliser of one player, on its way through the sound.
pub struct Equaliser {
    seen: u32,
    wanted: [f32; BANDS],
    now: [f32; BANDS],
    bands: [Band; BANDS],
    /// Turned down by this for the boosts' room.
    room: f32,
    /// What the limiter lets through, 1 when nothing goes over.
    held: f32,
}

impl Default for Equaliser {
    fn default() -> Equaliser {
        let now = settings().heard();
        Equaliser { seen: 0, wanted: now, now, bands: [Band::default(); BANDS], room: 1.0, held: 1.0 }
    }
}

impl Equaliser {
    /// Shapes stereo `sound` in place, at the settings as they are now.
    pub fn shape(&mut self, sound: &mut [f32], rate: u32) {
        let rate = rate as f32;
        let changes = CHANGES.load(Ordering::Relaxed);
        if changes != self.seen {
            // Never waited for: missed now, it is there for the next piece.
            if let Ok(settings) = NOW.try_lock() {
                if let Some(settings) = *settings {
                    self.wanted = settings.heard();
                }
                self.seen = changes;
                self.set(rate);
            }
        }
        if self.now == self.wanted && self.now == [0.0; BANDS] && self.held == 1.0 {
            return;
        }
        let release = 1.0 - (-1.0 / (RELEASE * rate)).exp();
        for piece in sound.chunks_mut(STEP * 2) {
            if self.now != self.wanted {
                for (now, wanted) in self.now.iter_mut().zip(self.wanted) {
                    *now += (wanted - *now) * EASE;
                    if (wanted - *now).abs() < 0.02 {
                        *now = wanted;
                    }
                }
                self.set(rate);
            }
            for frame in piece.chunks_mut(2) {
                let mut peak = 0f32;
                for (channel, sample) in frame.iter_mut().enumerate() {
                    let mut out = *sample * self.room;
                    for band in &mut self.bands {
                        out = band.run(channel, out);
                    }
                    *sample = out;
                    peak = peak.max(out.abs());
                }
                self.held += (1.0 - self.held) * release;
                if self.held > 0.9999 {
                    self.held = 1.0;
                }
                if peak * self.held > 1.0 {
                    self.held = 1.0 / peak;
                }
                for sample in frame {
                    *sample *= self.held;
                }
            }
        }
    }

    fn set(&mut self, rate: f32) {
        for (i, band) in self.bands.iter_mut().enumerate() {
            band.set(i, self.now[i], rate);
        }
        self.room = 10f32.powf(-loudest(&self.bands, rate) / 2.0 / 20.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(bands: [f32; BANDS]) -> Equaliser {
        let mut eq = Equaliser { seen: CHANGES.load(Ordering::Relaxed), wanted: bands, now: bands, bands: [Band::default(); BANDS], room: 1.0, held: 1.0 };
        eq.set(48_000.0);
        eq
    }

    /// A tone's loudness once through, against how it went in, in dB.
    fn heard(eq: &mut Equaliser, hz: f32, loud: f32) -> f32 {
        let mut sound: Vec<f32> = (0..48_000).flat_map(|i| [loud * (2.0 * PI * hz * i as f32 / 48_000.0).sin(); 2]).collect();
        eq.shape(&mut sound, 48_000);
        let peak = sound[48_000..].iter().fold(0f32, |most, s| most.max(s.abs()));
        20.0 * (peak / loud).log10()
    }

    #[test]
    fn flat_leaves_the_sound_alone() {
        let before: Vec<f32> = (0..2_000).map(|i| (i as f32 * 0.37).sin()).collect();
        let mut after = before.clone();
        at([0.0; BANDS]).shape(&mut after, 48_000);
        assert_eq!(before, after);
    }

    #[test]
    fn a_band_lifts_its_own_pitch() {
        let mut eq = at([0.0, 0.0, 0.0, 8.0, 0.0, 0.0]);
        let room = 20.0 * eq.room.log10();
        assert!((room + 4.0).abs() < 0.2, "{room}");
        assert!((heard(&mut eq, 1000.0, 0.1) - room - 8.0).abs() < 0.3);
        assert!((heard(&mut eq, 60.0, 0.1) - room).abs() < 0.3);
    }

    #[test]
    fn the_ends_are_shelves() {
        let bands = at([6.0, 0.0, 0.0, 0.0, 0.0, -6.0]).bands;
        assert!((bands[0].at(20.0, 48_000.0) - 6.0).abs() < 0.5);
        assert!(bands[0].at(2_000.0, 48_000.0).abs() < 0.1);
        assert!((bands[5].at(22_000.0, 48_000.0) + 6.0).abs() < 1.0);
        assert!(bands[5].at(200.0, 48_000.0).abs() < 0.1);
    }

    #[test]
    fn nothing_goes_over_full_scale() {
        let mut eq = at([RANGE; BANDS]);
        for hz in [60.0, 400.0, 3_000.0] {
            let mut sound: Vec<f32> = (0..20_000).flat_map(|i| [(2.0 * PI * hz * i as f32 / 48_000.0).sin().signum(); 2]).collect();
            eq.shape(&mut sound, 48_000);
            assert!(sound.iter().all(|s| s.abs() <= 1.0001));
        }
    }

    #[test]
    fn a_change_glides_without_a_jump() {
        let mut eq = at([0.0; BANDS]);
        eq.wanted = [RANGE; BANDS];
        let mut sound: Vec<f32> = (0..9_600).flat_map(|i| [0.1 * (2.0 * PI * 100.0 * i as f32 / 48_000.0).sin(); 2]).collect();
        eq.shape(&mut sound, 48_000);
        assert_eq!(eq.now, eq.wanted);
        let jump = sound.chunks(2).zip(sound[2..].chunks(2)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0f32, f32::max);
        assert!(jump < 0.03, "{jump}");
    }

    #[test]
    fn presets_are_known_by_their_bands() {
        let flat = Settings { on: false, bands: [0.0; BANDS], own: None };
        for i in 0..PRESETS.len() {
            assert_eq!(flat.pick(i).preset(), i);
        }
    }

    #[test]
    fn custom_brings_back_the_bands_as_moved() {
        let flat = Settings { on: false, bands: [0.0; BANDS], own: None };
        assert_eq!(flat.shown().presets.len(), PRESETS.len());
        let moved = flat.move_band(1, 1.0).move_band(2, 0.51);
        assert!(moved.on);
        assert_eq!(moved.bands, [0.0, RANGE, 0.0, 0.0, 0.0, 0.0]);
        let back = moved.pick(1).pick(PRESETS.len());
        assert_eq!(back.bands, moved.bands);
        let shown = back.shown();
        assert_eq!(shown.presets[shown.preset], "Custom");
        assert_eq!((shown.bands[1].at, shown.bands[1].value.as_str()), (1.0, "+12 dB"));
    }

    #[test]
    fn a_band_is_named_in_words() {
        assert_eq!(db_text(0.0), "0 dB");
        assert_eq!(db_text(4.5), "+4.5 dB");
        assert_eq!(db_text(-12.0), "-12 dB");
    }
}
