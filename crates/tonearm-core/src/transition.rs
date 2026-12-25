//! Transition styles: how one song mixes into the next.
//!
//! A transition is set by a few choices, like Spotify's editor: how the
//! volumes cross, what the EQ does, a filter sweep, an effect on the song
//! going out, a loop of its last beats, and whether the songs are beat
//! matched. Presets are named sets of those choices. Auto picks a preset
//! from the two songs' analyses.
//!
//! `plan` turns the choices and the two songs into a `mix::Transition`:
//! when it starts, where the next song starts from, and its lanes. The
//! mixer only ever plays those.
//!
//! Beat matching reads each song's tempo where the mix happens, not over
//! the whole song, so a song that changes tempo still mixes on the beat.

use crate::analysis::{Analysis, LocalGrid};
use crate::mix::{Curve, Effect, EffectKind, Lane, Param, Side, Transition, Vocals};
use crate::structure;
use std::borrow::Cow;

/// Default transition length for a mixed playlist when crossfade is off.
pub const MIX_MODE_SECONDS: f64 = 8.0;

/// How the two songs' volumes cross.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    /// Equal power across the whole mix.
    Smooth,
    /// No fades: both songs play at full volume across the whole mix, and
    /// the old one stops at the end. Wants a bass swap under it, or the
    /// low end doubles.
    Overlap,
    /// The new song comes up over the first two thirds, the old one goes
    /// over the last two.
    FadeInFadeOut,
    /// The new song starts at full, and the old one fades under it.
    CutInFadeOut,
    /// The new song fades in, and the old one stops at the end.
    FadeInCutOut,
    /// A straight swap halfway through.
    CenterCut,
    /// Both straight across, in gain rather than power, so it dips a
    /// little in the middle.
    Crossfade,
    /// The new song fades in over the whole mix, and the old one goes over
    /// the last quarter.
    FadeInFastOut,
    /// A straight swap on the downbeat.
    Cut,
}

/// What the EQ does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eq {
    None,
    /// The new song's bass stays out until the middle, then takes over
    /// from the old song's over one bar, as its dipped treble opens up.
    /// Two kick drums never play at once.
    BassSwap,
    /// The same, at the start of the mix.
    StartBassSwap,
    /// The same, at the end.
    EndBassSwap,
    /// The highs change over first, then the mids, then the bass.
    ThreeBand,
    /// Neither song has bass for a bar in the middle, then the new song's
    /// comes in.
    QuickBassCut,
    /// The old song's bass goes at the start, and the new song's comes in
    /// at the end, so the mix runs without bass.
    LongBassCut,
    /// The old song's bass fades out over the first half.
    StartFadeOut,
    /// The old song's bass fades out over the whole mix.
    BassFadeOut,
}

/// A filter sweep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    None,
    /// The old song goes muffled, as a low pass falls.
    LowOut,
    /// The new song opens up from muffled, as a low pass rises.
    LowIn,
    LowInLowOut,
    LowInHighOut,
    /// The old song thins out from the bottom up, as a high pass rises.
    HighOut,
    /// The new song fills in from the top down, as a high pass falls.
    HighIn,
    HighInHighOut,
    HighInLowOut,
    /// The old song thins out over the second half only.
    HighHalfOut,
    /// A rush of noise rises over the end of the old song.
    NoiseOutEnd,
}

/// An effect on the song going out. Its tail rings on over the new song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fx {
    None,
    /// Reverb that builds to the middle, then fades.
    ReverbOutCenter,
    /// Reverb that builds to the end and rings on.
    ReverbCutEnd,
    /// Reverb that builds to the end and fades with it.
    ReverbOutEnd,
    /// A delay bouncing between the sides, every half or three quarters
    /// of a beat.
    Delay(Fraction, Ending),
    /// An echo every half, three quarters or one beat.
    Echo(Fraction, Ending),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fraction {
    Half,
    ThreeQuarters,
    One,
}

impl Fraction {
    fn beats(self) -> f64 {
        match self {
            Fraction::Half => 0.5,
            Fraction::ThreeQuarters => 0.75,
            Fraction::One => 1.0,
        }
    }
}

/// How an effect's tail ends after the old song stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// It rings on by itself.
    Cut,
    /// It fades out.
    Out,
}

/// The old song's last beats, looped through the mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looping {
    None,
    Beats(u8),
    /// A loop roll: the first beats of the mix twice, then half of them
    /// twice, and so on, tighter each step. How many beats it starts from
    /// depends on the mix's length.
    Roll,
}

/// The beats a loop roll starts from in a mix `beats` beats long: a quarter
/// of it, rounded down to a power of two from 1 to 16, so the roll's first
/// size played twice is half the mix and the tighter steps after it fill the
/// rest.
fn roll_beats(beats: f64) -> f64 {
    (beats / 4.0).max(1.0).log2().floor().exp2().min(16.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Chosen from the songs: Blend when they beat match, Sweep when their
    /// keys clash, Fade otherwise.
    Auto,
    Fade,
    Blend,
    /// A blend under filters: the new song opens up from muffled as the old
    /// one thins out from the bottom, so two songs in clashing keys never
    /// sound in full together.
    Sweep,
    Rise,
    Cut,
    /// Changed by hand from a preset.
    Custom,
}

impl Preset {
    /// The presets offered, in order. Custom is not picked, it happens.
    pub const OFFERED: [Preset; 6] = [Preset::Auto, Preset::Fade, Preset::Blend, Preset::Sweep, Preset::Rise, Preset::Cut];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Auto => "Auto",
            Preset::Fade => "Fade",
            Preset::Blend => "Blend",
            Preset::Sweep => "Sweep",
            Preset::Rise => "Rise",
            Preset::Cut => "Cut",
            Preset::Custom => "Custom",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Preset::Auto => "auto",
            Preset::Fade => "fade",
            Preset::Blend => "blend",
            Preset::Sweep => "sweep",
            Preset::Rise => "rise",
            Preset::Cut => "cut",
            Preset::Custom => "custom",
        }
    }

    fn from_key(key: &str) -> Option<Preset> {
        [Preset::Auto, Preset::Fade, Preset::Blend, Preset::Sweep, Preset::Rise, Preset::Cut, Preset::Custom]
            .into_iter()
            .find(|p| p.key() == key)
    }
}

/// Every choice that makes a transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub preset: Preset,
    pub volume: Volume,
    pub eq: Eq,
    pub filter: Filter,
    pub effect: Fx,
    pub looping: Looping,
    pub beatmatch: bool,
    /// The song coming in keeps its key while its speed changes to match,
    /// rather than going up or down in pitch as on a turntable.
    pub key_lock: bool,
    /// Seconds the mix moves within the song going out, later when above
    /// zero, from where it would be. Dragged in the editor. Whole beats
    /// when the songs beat match.
    pub out_shift: f64,
    /// Seconds the song coming in starts later in itself, from its first
    /// downbeat, or from its top when not beat matched.
    pub in_shift: f64,
    /// How many bars the mix lasts. 0 is Auto: `AUTO_BARS` bars when the
    /// songs are beat matched, as in a mix, else as long as the crossfade
    /// setting says.
    pub bars: u32,
    /// Which way of finding the mix point the shifts above are counted
    /// from. A transition dragged by hand keeps the one it was dragged in,
    /// so a better way of finding mix points never moves it.
    pub timing: u8,
    /// Ride the tempo, as Automix's Experimental style does: songs further
    /// apart than a beat match stretches (`MOST_STRETCH`), up to
    /// `RIDE_STRETCH`, still match, both changing speed together through
    /// the mix, key locked, from the old song's tempo to the new one's.
    pub ride: bool,
    /// Made by an AI assistant, which may then change it again. Any change
    /// in the editor makes it the user's own.
    pub assistant: bool,
    /// A mix dragged by hand, at the song times it was heard at. It plays
    /// there however Auto or the songs' analyses change; the shifts above
    /// are still kept for older versions, which play them instead.
    pub fixed: Option<Fixed>,
    /// As shares of the mix, counted in the old song's bars.
    pub vocals: Vocals,
}

/// A beat matched mix at exact song times, to the millisecond rather than
/// the nearest beat: a fix made by ear, which no later way of timing or
/// analysis moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fixed {
    /// Where the song going out is as the mix starts, in its seconds.
    pub out_at: f64,
    /// Where the song coming in starts, in its own seconds.
    pub in_from: f64,
    /// How long the mix runs, in the old song's seconds.
    pub length: f64,
    /// The speed the new song plays at to match, and the old song's beat.
    pub speed: f64,
    pub beat: f64,
    /// The old song's first beats looped through the mix, if they were.
    pub out_loop: Option<f64>,
    /// The analyzer versions the two songs' analyses had when it was
    /// fixed, 0 when not known: a later analysis can then be checked
    /// against the fix.
    pub versions: (u32, u32),
}

impl Fixed {
    fn of(t: Timing) -> Fixed {
        let Timing { out_at, in_from, length, speed, beat, out_loop } = t;
        Fixed { out_at, in_from, length, speed, beat, out_loop, versions: (0, 0) }
    }

    fn timing(&self) -> Timing {
        let Fixed { out_at, in_from, length, speed, beat, out_loop, .. } = *self;
        Timing { out_at, in_from, length, speed, beat, out_loop }
    }

    pub fn to_json(self) -> serde_json::Value {
        let mut at = serde_json::json!({
            "out": self.out_at,
            "in": self.in_from,
            "length": self.length,
            "speed": self.speed,
            "beat": self.beat,
            "versions": [self.versions.0, self.versions.1],
        });
        if let Some(seconds) = self.out_loop {
            at["loop"] = seconds.into();
        }
        at
    }

    /// None for anything but a whole, sensible fix, so a damaged one plays
    /// by its shifts instead.
    pub fn from_json(v: &serde_json::Value) -> Option<Fixed> {
        let number = |key: &str| v[key].as_f64().filter(|n| n.is_finite());
        let version = |i: usize| v["versions"][i].as_u64().map_or(0, |n| n as u32);
        let fixed = Fixed {
            out_at: number("out")?,
            in_from: number("in")?,
            length: number("length")?,
            speed: number("speed")?,
            beat: number("beat")?,
            out_loop: number("loop"),
            versions: (version(0), version(1)),
        };
        (fixed.out_at >= 0.0 && fixed.length > 0.0 && fixed.speed > 0.0 && fixed.beat > 0.0).then_some(fixed)
    }
}

/// The newest way of finding mix points: as 17, with the new song's speed
/// taken from a longer stretch of each song where that keeps their drums
/// together better (`held`): by 17 a few bars tracked raggedly inside the mix
/// tilted the speed, and two steady songs slid apart through it.
/// 17 was as 16, with the new song's speed
/// fitted to the beats the two songs have tracked through the mix itself, each
/// old beat to the new song's nearest (`fitted_speed`), not to each song's
/// tempo where it meets the other: by 16 two songs of the same tempo played
/// at speed 1 drifted a tenth of a second apart over a long mix when their
/// tracked beats differed by a few tenths of a percent. And a song whose
/// first few beats alone were tracked half a beat off, an intro before its
/// kick, has them put back on its kick (`Analysis::straightened`): by 16 a
/// mix from its start had its first beats half a beat from the old song's.
/// 16 was as 15, with a ridden mix's speed
/// easing in and out, both songs by the one curve, rather than changing in a
/// straight line, and a ridden mix whose old song's speed would change by
/// more than `RIDDEN_RATE` a bar taking the longer length, where it changes
/// more gently (`ride_per_bar`): by 15 the ramp had a kink at each end and
/// an 8 bar mix could ask for 3% a bar, heard as a warble.
/// 15 was as 14, with the new song, where it
/// has no late bass entry (`bass_halfway`), brought in so its first firm
/// section start lands halfway through the mix (`section_halfway`): by 14 it
/// came in where the mix started, or by chance, where most mixes kept by
/// hand have it halfway.
/// 14 was as 13, with a mix whose tempo must
/// be ridden (the songs further apart than a plain match stretches) no longer
/// than 8 bars, and as late in the old song as it lets it be, the old song's
/// last part rather than an earlier section start (`tempo_ridden`, `RIDDEN_LATE`):
/// by 13 such a mix ran 16 bars with both songs drifting 13% off their own
/// tempo, finishing half a minute before the old song's end.
/// 13 was as 12, with a new song matched to
/// an old one at double time (one old bar to two of its own) brought in so
/// its first section start meets the old song's downbeat, any lead-in
/// before it playing over the end of the bar before (`on_its_first_section`):
/// by 12 a fast song with a half-time feel came in half an old bar off.
/// And where the old song's singing ends during an Auto mix, the mix
/// starts whole bars later, once its last line is sung, ending where it
/// did, and a short one is no longer doubled back over that line
/// (`last_words_end`, `grown`): by 12 the new song came in under it.
/// 12 was as 11, with each song's bars kept
/// four beats long through stretches where its downbeats were found every
/// beat or two (`Analysis::steady_bars`): there every beat had a vote for
/// where the bar starts, and a mix landed on whichever one was nearest.
/// 11 was as 10, with an Auto mix kept its
/// full length where the old song's kick sits off its tracked beat, and cut
/// to a few seconds (`quick`) only where the two songs' kicks really land
/// apart through it (`kicks_clash`): way 10 cut one mix in five that short.
/// 10 was as 9, with the new song brought
/// in where its kick is playing (`into_the_kick`), and the beats of a
/// song slipped half a beat for most of it put back on its kick
/// (`Analysis::straightened_by`): one brought in over
/// an intro of voice and piano, or a build with no kick yet, had the two
/// songs sound out of step for the whole mix, however well its beats
/// were matched.
/// 9 was as 8, with each song's bars
/// placed where most of its tracked downbeats within half a minute put
/// them (`voted_bar`), not by the one downbeat nearest the mix: a stray
/// one, as the tracker sometimes marks beat 3, or every other beat, had
/// mixes starting a beat or half a bar off the bar (`on_voted_bars`).
/// 8 was as 7, with a new song whose bass
/// comes in after a quiet start (`bass_entry`) brought in so its bass lands
/// halfway through the mix, as the bass swaps, rather than leaving its
/// near silent start under the old song for most of the mix; and of mixes
/// finishing at the same place, the one its bass comes in as it ends, or
/// else the shorter, for less of that start. That landing is on the first
/// bar at or after halfway, counted from the new song's music's first
/// downbeat, so the bass is in as the basses swap and the intro under the
/// old song is on its bars (`bass_halfway`).
/// 7 was as 6, with a song whose beats
/// were tracked half a beat off for part of it put back on its kick first
/// (`Analysis::straightened`). 6 was as 5, with an Auto length mix
/// as short as lets the old song play on later (`latest_ending`), not
/// always the longest that fits, and the new song from its very top, its
/// intro under the old song, when its beats run on its bars from there
/// and the mix then ends as one of its parts begins (`intro_top`).
/// 5 was as 4, on the downbeat of the
/// part of the song where the mix is (a song drifting off its overall
/// tempo is off its own grid there), the new song's groups counted from
/// its music's first bar (`music_downbeat`), and a mix starting on a
/// section suiting as well as one ending on one. 4 counted phrases in
/// 4-bar groups on each song's grid (`GROUP`), so both songs meet on a
/// group start. 3 was an Auto length mix as long as the songs let it be
/// (`AUTO_LENGTHS`), on a phrase; 2 the same always `AUTO_BARS` long, and
/// 1 the latest steady downbeat.
pub const TIMING: u8 = 18;

/// The song as way `version` reads its beats.
fn read_as(version: u8, a: &Analysis) -> Cow<'_, Analysis> {
    let straight = match version {
        17.. => a.straightened(),
        10..=16 => a.straightened_by(true),
        7..=9 => a.straightened_by(false),
        _ => None,
    };
    let read = straight.map_or(Cow::Borrowed(a), Cow::Owned);
    match read.steady_bars().filter(|_| version >= 12) {
        Some(steady) => Cow::Owned(steady),
        None => read,
    }
}

/// How many bars an Auto length mix lasts at the least, and always by
/// the older ways of timing.
pub const AUTO_BARS: u32 = 4;

/// The lengths an Auto mix tries, longest first, as a DJ takes their time
/// over a blend: 16 bars where the old song's outro and the new song's
/// intro keep a steady beat that long, without the two singing over each
/// other or the old song looping, else 8, else `AUTO_BARS`.
const AUTO_LENGTHS: [u32; 2] = [16, 8];

/// The longest, in bars, an Auto mix is by way 14 when its tempo must be
/// ridden (`tempo_ridden`).
const RIDDEN_BARS: u32 = 8;
/// How much more being late in the old song counts, by way 14, for a mix
/// whose tempo is ridden.
const RIDDEN_LATE: f64 = 3.0;

/// Whether `t` brings the new song to the old one's tempo by more than a
/// plain match stretches it: the tempo is ridden (`Settings::ride`).
fn tempo_ridden(t: &Timing) -> bool {
    (t.speed - 1.0).abs() > MOST_STRETCH
}

/// The most the old song's speed may change a bar, on average, by way 16 in a
/// ridden mix: past it the stretch is heard as a warble, and the longer mix
/// is taken, which changes the speed half as fast.
const RIDDEN_RATE: f64 = 0.012;

/// How much of its speed the old song changes each bar of a ridden mix `t`.
fn ride_per_bar(t: &Timing) -> f64 {
    let bars = t.length / (4.0 * t.beat);
    (1.0 - 1.0 / t.speed).abs() / bars.max(1.0)
}

/// The most of a long mix the two songs may sing over each other (see
/// `Voices::clash`) before a shorter one is tried.
const LONG_CLASH: f64 = 0.15;
/// By way 10, the most seconds the two songs may sing over each other in
/// a mix before a shorter one is tried. What the ear hears is how long two
/// voices go on together, not what share of the mix that is: a quarter of
/// an 8 bar mix is three seconds, and passes.
const LONG_CLASH_SECONDS: f64 = 5.0;
/// An Auto mix shorter than this, four bars of a fast song, is too quick
/// to hear as a mix, and by way 10 doubles.
const SHORTEST_MIX: f64 = 7.0;
/// The longest an Auto mix plays by way 10 where the old song's beat is
/// in doubt (`off_the_kick`): if its grid is wrong, a few seconds of it.
const QUICK_MIX: f64 = 8.0;

/// Whether the old song's kick falls well off its tracked beat around mix
/// `t`, a quarter beat or more: the grid there sits between the hits, as
/// on a syncopated trap beat, and the two songs may meet a beat apart
/// however well it is matched. The new song's start is left out, as an
/// intro without a steady kick reads the same.
fn off_the_kick(out: &Analysis, t: &Timing) -> bool {
    out.kick_eighth(t.out_at - 8.0, t.out_at + t.length.max(8.0)).is_some_and(|k| (2..=6).contains(&k))
}

/// Whether the two songs' drums land a quarter beat or more apart through
/// mix `t` (`hit_lag`): kick and snare together, clearly enough to tell,
/// and the snare alone too. The bass alone won't do: an off-beat bass line
/// meets the other song's kick half a beat away in nearly every pair whose
/// kick reads as off its beat, though their drums meet.
fn kicks_clash(out: &Analysis, inn: &Analysis, t: &Timing) -> bool {
    let apart = |bands| hit_lag(out, inn, t, bands).map(|(lag, clear)| (lag.abs() >= t.beat / 4.0, clear));
    matches!(apart([1.0, 1.0, 0.0]), Some((true, clear)) if clear >= KICKS_CLEAR)
        && matches!(apart([0.0, 1.0, 0.0]), Some((true, _)))
}

/// How much more the drums line up at their best lag than on average for
/// `kicks_clash` to trust it.
const KICKS_CLEAR: f64 = 1.8;

/// Mix `t` halved, down to two bars, until it plays at most `QUICK_MIX`,
/// ending where it did with the new song coming in from the same point,
/// so whole bars later against the old one.
fn quick(mut t: Timing) -> Timing {
    while t.length > QUICK_MIX && t.length / (4.0 * t.beat) > 2.5 && t.out_loop.is_none() {
        let half = t.length / 2.0;
        t = Timing { out_at: t.out_at + half, length: half, ..t };
    }
    t
}

/// Whether the two songs sing over each other too much in mix `t` for a
/// shorter mix not to be tried, by way `version`.
fn sung_over(voices: &Voices, t: &Timing, version: u8) -> bool {
    let clash = voices.clash(t);
    if version >= 10 { clash * t.length > LONG_CLASH_SECONDS } else { clash > LONG_CLASH }
}

/// The lengths in the editor's menu.
pub const LENGTH_CHOICES: [(u32, &str); 5] = [
    (0, "Auto"),
    (2, "2 bars"),
    (4, "4 bars"),
    (8, "8 bars"),
    (16, "16 bars"),
];

/// The choices in the editor's menus, in Spotify's order. The names are
/// also what is saved, so they stay put.
pub const VOLUME_CHOICES: [(Volume, &str); 9] = [
    (Volume::Smooth, "Smooth crossfade"),
    (Volume::Overlap, "Overlap"),
    (Volume::FadeInFadeOut, "Fade in fade out"),
    (Volume::CutInFadeOut, "Cut in fade out"),
    (Volume::FadeInCutOut, "Fade in cut out"),
    (Volume::CenterCut, "Center cut"),
    (Volume::Crossfade, "Crossfade"),
    (Volume::FadeInFastOut, "Fade in fast out"),
    (Volume::Cut, "Cut on the beat"),
];
pub const EQ_CHOICES: [(Eq, &str); 9] = [
    (Eq::BassSwap, "Center bass swap"),
    (Eq::EndBassSwap, "End bass swap"),
    (Eq::StartBassSwap, "Start bass swap"),
    (Eq::ThreeBand, "3-band fade"),
    (Eq::QuickBassCut, "Quick bass cut"),
    (Eq::LongBassCut, "Long bass cut"),
    (Eq::StartFadeOut, "Start fade out"),
    (Eq::BassFadeOut, "Bass fade out"),
    (Eq::None, "None"),
];
pub const FILTER_CHOICES: [(Filter, &str); 11] = [
    (Filter::LowOut, "Low pass filter out"),
    (Filter::LowIn, "Low pass filter in"),
    (Filter::LowInLowOut, "Low pass filter in low pass filter out"),
    (Filter::LowInHighOut, "Low pass filter in high pass filter out"),
    (Filter::HighOut, "High pass filter out"),
    (Filter::HighIn, "High pass filter in"),
    (Filter::HighInHighOut, "High pass filter in high pass filter out"),
    (Filter::HighInLowOut, "High pass filter in low pass filter out"),
    (Filter::HighHalfOut, "High pass filter half out"),
    (Filter::NoiseOutEnd, "Noise out end"),
    (Filter::None, "None"),
];
pub const EFFECT_CHOICES: [(Fx, &str); 12] = [
    (Fx::ReverbOutCenter, "Reverb out center"),
    (Fx::ReverbCutEnd, "Reverb cut end"),
    (Fx::ReverbOutEnd, "Reverb out end"),
    (Fx::Delay(Fraction::Half, Ending::Cut), "Delay ½ cut end"),
    (Fx::Delay(Fraction::ThreeQuarters, Ending::Cut), "Delay ¾ cut end"),
    (Fx::Echo(Fraction::Half, Ending::Cut), "Echo ½ cut end"),
    (Fx::Echo(Fraction::Half, Ending::Out), "Echo ½ out end"),
    (Fx::Echo(Fraction::ThreeQuarters, Ending::Cut), "Echo ¾ cut end"),
    (Fx::Echo(Fraction::ThreeQuarters, Ending::Out), "Echo ¾ out end"),
    (Fx::Echo(Fraction::One, Ending::Cut), "Echo 1 cut end"),
    (Fx::Echo(Fraction::One, Ending::Out), "Echo 1 out end"),
    (Fx::None, "None"),
];
pub const VOCAL_CHOICES: [(Vocals, &str); 5] = [
    (Vocals { out_until: None, in_from: None }, "Keep both"),
    (Vocals { out_until: Some(0.0), in_from: None }, "Take out old song's"),
    (Vocals { out_until: None, in_from: Some(1.0) }, "Take out new song's"),
    (Vocals { out_until: Some(0.5), in_from: Some(0.5) }, "Hand over"),
    (Vocals { out_until: Some(0.0), in_from: Some(1.0) }, "Take out both"),
];

/// The place in `VOCAL_CHOICES` of what `vocals` comes to, its points dragged
/// or not.
pub fn vocal_choice(vocals: Vocals) -> usize {
    let same = |(choice, _): &(Vocals, &str)| *choice == vocals;
    let alike = |(choice, _): &(Vocals, &str)| {
        (choice.out_until.is_some(), choice.in_from.is_some()) == (vocals.out_until.is_some(), vocals.in_from.is_some())
    };
    VOCAL_CHOICES.iter().position(same).or_else(|| VOCAL_CHOICES.iter().position(alike)).unwrap_or_default()
}

pub const LOOP_CHOICES: [(Looping, &str); 7] = [
    (Looping::Beats(1), "1 beat loop"),
    (Looping::Beats(2), "2 beat loop"),
    (Looping::Beats(4), "4 beat loop"),
    (Looping::Beats(8), "8 beat loop"),
    (Looping::Beats(16), "16 beat loop"),
    (Looping::Roll, "Loop roll"),
    (Looping::None, "None"),
];

impl Settings {
    /// A preset's choices. Auto's are Blend's until the songs say otherwise.
    pub fn preset(preset: Preset) -> Settings {
        let (volume, eq, filter) = match preset {
            Preset::Fade => (Volume::Smooth, Eq::None, Filter::None),
            Preset::Rise => (Volume::FadeInFadeOut, Eq::BassSwap, Filter::HighOut),
            Preset::Sweep => (Volume::FadeInFadeOut, Eq::BassSwap, Filter::LowInHighOut),
            Preset::Cut => (Volume::Cut, Eq::None, Filter::None),
            Preset::Auto | Preset::Blend | Preset::Custom => (Volume::FadeInFadeOut, Eq::BassSwap, Filter::None),
        };
        Settings {
            preset,
            volume,
            eq,
            filter,
            effect: Fx::None,
            looping: Looping::None,
            beatmatch: true,
            key_lock: false,
            out_shift: 0.0,
            in_shift: 0.0,
            bars: 0,
            timing: TIMING,
            ride: false,
            assistant: false,
            fixed: None,
            vocals: Vocals::default(),
        }
    }

    /// What Auto becomes for these two songs, as a DJ would pick:
    /// - songs that beat match blend with a bass swap;
    /// - songs that beat match but whose keys clash sweep, under filters, so
    ///   the two never sound in full together;
    /// - songs whose beats are too far apart in tempo to match fade, with
    ///   the old song echoing out, so its beat dissolves rather than
    ///   stumbling against the new one;
    /// - anything else fades smoothly, since a bass swap on drums that do
    ///   not line up sounds like a mistake.
    ///
    /// It rides the tempo for songs too far apart to beat match otherwise,
    /// and echoes and filters out songs that can't be matched at all, their
    /// beat dissolving and dulling as the new song rises, not just faded.
    pub fn auto(out: Option<&Analysis>, inn: Option<&Analysis>, beat_match: bool) -> Settings {
        let stretch = most_stretch(true);
        let timing = match (out, inn) {
            (Some(a), Some(b)) if beat_match => Some(timing_as(TIMING, a, f64::MAX, b, 8.0, 0, None, stretch)),
            _ => None,
        };
        let mut settings = match timing {
            Some(Ok(t)) => {
                let clash = matches!((out, inn), (Some(a), Some(b)) if keys_clash(a, b));
                let mut blend = Settings::preset(if clash { Preset::Sweep } else { Preset::Blend });
                // The new song plays at a different speed to match, which on
                // its own changes its pitch. Past a percent or so that puts it
                // out of tune with the old song through the mix (4% is most of
                // a semitone), so it keeps its key.
                blend.key_lock = (t.speed - 1.0).abs() > KEY_LOCK_ABOVE;
                blend.ride = true;
                blend
            }
            Some(Err(_)) => {
                let mut fade = Settings::preset(Preset::Fade);
                fade.effect = Fx::Echo(Fraction::One, Ending::Out);
                fade.filter = Filter::LowOut;
                fade.beatmatch = beat_match;
                fade
            }
            _ => {
                let mut fade = Settings::preset(Preset::Fade);
                fade.beatmatch = beat_match;
                fade
            }
        };
        settings.preset = Preset::Auto;
        settings
    }

    /// The way of timing the shifts count from. Without shifts there is
    /// nothing to keep, so the newest.
    pub fn anchor(&self) -> u8 {
        if self.out_shift == 0.0 && self.in_shift == 0.0 { TIMING } else { self.timing }
    }

    /// Whether this is a beat matched mix without its exact times yet, for
    /// `kept` and `freeze`.
    pub fn to_freeze(&self) -> bool {
        self.beatmatch && self.fixed.is_none()
    }

    /// The label on the chip between two songs.
    pub fn label(&self) -> &'static str {
        self.preset.name()
    }

    pub fn to_json(&self) -> String {
        let mut out = serde_json::json!({
            "preset": self.preset.key(),
            "volume": name_of(&VOLUME_CHOICES, self.volume),
            "eq": name_of(&EQ_CHOICES, self.eq),
            "filter": name_of(&FILTER_CHOICES, self.filter),
            "effect": name_of(&EFFECT_CHOICES, self.effect),
            "looping": name_of(&LOOP_CHOICES, self.looping),
            "beatmatch": self.beatmatch,
            "key_lock": self.key_lock,
            "out_shift": self.out_shift,
            "in_shift": self.in_shift,
            "bars": self.bars,
            "v": self.timing,
            "ride": self.ride,
        });
        if self.assistant {
            out["assistant"] = true.into();
        }
        if let Some(fixed) = self.fixed {
            out["at"] = fixed.to_json();
        }
        if self.vocals != Vocals::default() {
            out["vocals"] = self.vocals.to_json();
        }
        out.to_string()
    }

    pub fn from_json(text: &str) -> Option<Settings> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        // Saved by name. Older saves kept the place in shorter menus.
        fn pick<T: Copy + PartialEq>(v: &serde_json::Value, choices: &[(T, &str)], old: &[T]) -> Option<T> {
            match v {
                serde_json::Value::String(name) => choices.iter().find(|(_, n)| n == name).map(|(c, _)| *c),
                serde_json::Value::Number(n) => old.get(n.as_u64()? as usize).copied(),
                _ => None,
            }
        }
        // Field by field: a name this version does not know, saved by a
        // newer one on another device, falls back to its preset's choice
        // rather than losing the whole saved transition.
        let preset = v["preset"].as_str().and_then(Preset::from_key)?;
        let base = Settings::preset(preset);
        Some(Settings {
            preset,
            volume: pick(&v["volume"], &VOLUME_CHOICES, &[Volume::Smooth, Volume::FadeInFadeOut, Volume::Cut])
                .unwrap_or(base.volume),
            eq: pick(&v["eq"], &EQ_CHOICES, &[Eq::None, Eq::BassSwap]).unwrap_or(base.eq),
            filter: pick(&v["filter"], &FILTER_CHOICES, &[Filter::None, Filter::HighOut, Filter::LowIn])
                .unwrap_or(base.filter),
            effect: pick(&v["effect"], &EFFECT_CHOICES, &[]).unwrap_or(Fx::None),
            looping: pick(&v["looping"], &LOOP_CHOICES, &[]).unwrap_or(Looping::None),
            beatmatch: v["beatmatch"].as_bool().unwrap_or(base.beatmatch),
            key_lock: v["key_lock"].as_bool().unwrap_or(false),
            // Saved before timing had versions: the first, so a mix dragged
            // by hand stays where it was dragged to.
            timing: v["v"].as_u64().map_or(1, |n| n as u8),
            // Saved before they could be dragged: none.
            out_shift: v["out_shift"].as_f64().unwrap_or(0.0),
            in_shift: v["in_shift"].as_f64().unwrap_or(0.0),
            // Saved before a length could be picked: Auto.
            bars: v["bars"]
                .as_u64()
                .map(|n| n as u32)
                .filter(|n| LENGTH_CHOICES.iter().any(|(b, _)| b == n))
                .unwrap_or(0),
            // Saved before tempo rides: none.
            ride: v["ride"].as_bool().unwrap_or(false),
            assistant: v["assistant"].as_bool().unwrap_or(false),
            // Saved before mixes kept exact times: by its shifts.
            fixed: Fixed::from_json(&v["at"]),
            vocals: Vocals::from_json(&v["vocals"]).map(|at| at.clamp(0.0, 1.0)),
        })
    }
}

/// How sure a key must be (`key_confidence`, -1 to 1) to count as a clash.
const SURE_KEY: f32 = 0.5;

/// Whether two songs' keys clash: both known for sure, and not neighbours
/// on the Camelot wheel (the same number, either letter, or one number
/// apart with the same letter), which DJs mix in key.
fn keys_clash(a: &Analysis, b: &Analysis) -> bool {
    if a.key_confidence < SURE_KEY || b.key_confidence < SURE_KEY {
        return false;
    }
    let (Some(x), Some(y)) = (a.camelot(), b.camelot()) else { return false };
    let split = |c: &str| -> Option<(u32, char)> {
        let letter = c.chars().last()?;
        Some((c[..c.len() - 1].parse().ok()?, letter))
    };
    let (Some((n, l)), Some((m, k))) = (split(&x), split(&y)) else { return false };
    let apart = (n as i32 - m as i32).rem_euclid(12).min((m as i32 - n as i32).rem_euclid(12));
    !(apart == 0 || (apart == 1 && l == k))
}

pub fn index_of<T: PartialEq + Copy>(choices: &[(T, &str)], value: T) -> usize {
    choices.iter().position(|(c, _)| *c == value).unwrap_or(0)
}

fn name_of<T: PartialEq + Copy>(choices: &[(T, &'static str)], value: T) -> &'static str {
    choices.iter().find(|(c, _)| *c == value).map_or("None", |(_, n)| n)
}

// ------------------------------------------------------------------ timing

/// The most a song is sped up or slowed down to match the other, as a
/// share. Past about 6% the change of pitch starts to stand out.
const MOST_STRETCH: f64 = 0.06;
/// The most when the tempo is ridden (`Settings::ride`): both songs move,
/// key locked, so each is furthest from its own tempo only where it is
/// quiet, the new song at the start and the old one at the end. With half
/// and double time, a quarter covers nearly any two songs.
pub const RIDE_STRETCH: f64 = 0.25;

/// The stretch a match may need: wider when the tempo is ridden.
fn most_stretch(ride: bool) -> f64 {
    if ride { RIDE_STRETCH } else { MOST_STRETCH }
}
/// A song whose beat starts later than this has a long intro with no beat.
/// Skipping all of it would lose too much, so it fades in instead.
const LATEST_FIRST_BEAT: f64 = 30.0;

/// How far from the end of the old song, or from the start of the new
/// one, to look for a section to mix at, in seconds.
const SECTION_REACH: f64 = 45.0;
/// A song's tempo where it comes in is at its own if it is within this
/// share of the whole song's.
const OWN_TEMPO: f64 = 0.02;
/// How firmly a change in the sound must show to count as a section.
const SECTION_FIRM: f32 = 0.5;

/// Auto keeps the new song's key when its speed changes by more than this
/// share, about 17 cents of pitch.
const KEY_LOCK_ABOVE: f64 = 0.01;

/// How long a cut takes, so the swap does not click.
const CUT: f64 = 0.02;

/// When a beat matched mix happens.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Timing {
    out_at: f64,
    in_from: f64,
    length: f64,
    /// The speed the new song plays at to match, and the old song's beat
    /// where the mix is.
    speed: f64,
    beat: f64,
    /// The old song's first beats from `out_at` looped through the mix, in
    /// seconds, when its music ends too soon after a phrase to play on.
    out_loop: Option<f64>,
}

/// When someone sings in each song, from synced lyrics, for the mix to keep
/// two voices apart. Either may be unknown.
#[derive(Clone, Debug, Default)]
pub struct Voices {
    pub out: Option<crate::vocals::Sung>,
    pub inn: Option<crate::vocals::Sung>,
}

impl Voices {
    /// The voices of two songs, as far as their lyrics are known.
    pub fn of(out_id: &str, inn_id: &str) -> Voices {
        Voices { out: crate::vocals::sung(out_id), inn: crate::vocals::sung(inn_id) }
    }

    /// When two songs sing by their better vocals maps, as far as those are
    /// here: which of them a mix can take the singing out of.
    pub fn mapped(out_id: &str, inn_id: &str) -> Voices {
        let sung = crate::karaoke::singing::sung;
        Voices { out: sung(out_id), inn: sung(inn_id) }
    }

    fn known(&self) -> bool {
        self.out.is_some()
    }

    /// The share of a mix, 0 to 1, where the two songs sing over each other.
    /// The old song's material repeats through a loop. Where the new song's
    /// singing is not known, the old one singing counts half.
    fn clash(&self, t: &Timing) -> f64 {
        let Some(out) = self.out.as_deref() else { return 0.0 };
        let step = 0.25;
        let steps = (t.length / step).ceil().max(1.0) as usize;
        let sings = |spans: &[(f64, f64)], at: f64| spans.iter().any(|&(a, b)| (a..b).contains(&at));
        let mut clash = 0.0;
        for i in 0..steps {
            let x = i as f64 * step;
            let old = t.out_at + t.out_loop.map_or(x, |l| x % l);
            if !sings(out, old) {
                continue;
            }
            clash += match self.inn.as_deref() {
                Some(inn) if sings(inn, t.in_from + x * t.speed) => 1.0,
                Some(_) => 0.0,
                None => 0.5,
            };
        }
        clash / steps as f64
    }
}

/// How much a mix point loses for its whole length sung over: more than
/// the difference between a section start and a half phrase, so two
/// voices clashing are worth a less tidy place.
const VOCAL_COST: f64 = 1.5;

/// How much a looped end loses against playing the song on: a loop is
/// for a song whose music runs out after its last phrase, not a habit.
const LOOP_COST: f64 = 1.2;

/// Why two songs cannot be beat matched.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unmatched {
    /// Neither end of the old song nor the start of the new one keeps a
    /// steady beat.
    NoBeat,
    /// Their tempos where they meet are this share apart.
    TempoApart(f64),
    /// The old song's beat stops well before it ends.
    BeatEndsEarly,
    /// The new song's beat starts too late.
    BeatStartsLate,
}

/// The speed the new song plays at so its beat, `in_beat` seconds, lands
/// on the old song's, `out_beat`. Half or double time matches beat for beat.
fn speed_for(out_beat: f64, in_beat: f64) -> f64 {
    [0.5, 1.0, 2.0]
        .into_iter()
        .map(|m| in_beat / (out_beat * m))
        .min_by(|a, b| a.ln().abs().total_cmp(&b.ln().abs()))
        .unwrap_or(1.0)
}

fn steady_part(a: &Analysis, from: f64, to: f64) -> Option<LocalGrid> {
    a.local(from, to).filter(LocalGrid::steady)
}

/// Beat matched timing from `out`, `out_length` seconds long, into `inn`,
/// exactly `bars` bars long, or `AUTO_BARS` when that is 0. `seconds` is the
/// stretch of steady beat to look for before the end.
///
/// The mix starts on a downbeat of the song going out, as late as lets it
/// finish before that song's beat stops, and where its beat is steady. The
/// song coming in starts from its first downbeat, at the old song's tempo
/// there, so beats and bars land together.
///
/// Found by way `version` of finding it (see `TIMING`), keeping the
/// songs' `voices` apart where they are known, and the new song's speed
/// within `stretch` of its own (`most_stretch`).
#[allow(clippy::too_many_arguments)]
fn timing_as(
    version: u8,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    bars: u32,
    voices: Option<&Voices>,
    stretch: f64,
) -> Result<Timing, Unmatched> {
    let (out, inn) = (read_as(version, out), read_as(version, inn));
    let (out, inn) = (out.as_ref(), inn.as_ref());
    // The hits lined up once the mix is chosen, so a nudge of a few
    // milliseconds never tips which length suits.
    let t = chosen(version, out, out_length, inn, seconds, bars, voices, stretch)?;
    if version < 10 {
        return Ok(t);
    }
    // Only Auto's own mixes move to a phrase: a length asked for keeps
    // where it was put.
    let t = if bars == 0 {
        let t = on_phrase_lines(out, out_length, inn, t);
        // By way 11 a kick off its beat alone keeps the mix's length: only
        // kicks that really land apart through the mix cut it short.
        let cut = off_the_kick(out, &t) && (version < 11 || kicks_clash(out, inn, &t));
        if cut { quick(t) } else { grown(voices, t, version) }
    } else {
        t
    };
    let t = on_the_kicks(out, inn, t);
    Ok(at_speed(version, out, inn, t))
}

/// The most way 17 may change a speed by fitting the tracked beats: a few
/// tenths of a percent is the tempo each song's grid was a little off, more
/// is beats tracked wrongly somewhere in the mix.
const FIT_REACH: f64 = 0.02;

/// The fewest old song beats in a mix to fit a speed to.
const FIT_BEATS: usize = 16;

/// The speed that puts the new song's tracked beats on the old song's through
/// the whole of `t`: the line through each old beat of the mix and the new
/// song's tracked beat nearest where `t` plays it. That is the speed the beats
/// themselves ask for, not the two songs' tempos where they meet, which for a
/// steady song is its overall tempo and can sit a few tenths of a percent off
/// them. None for a mix whose tempo is ridden or whose old song loops, where
/// the speed is not one number, with too few old beats in it, or where the
/// fit is far from the speed it had.
fn fitted_speed(out: &Analysis, inn: &Analysis, t: &Timing) -> Option<f64> {
    if t.out_loop.is_some() || tempo_ridden(t) {
        return None;
    }
    let nearest = |at: f64| {
        let next = inn.beats.partition_point(|&y| (y as f64) < at);
        [next.checked_sub(1), Some(next)]
            .into_iter()
            .flatten()
            .filter_map(|i| inn.beats.get(i))
            .map(|&y| y as f64)
            .min_by(|p, q| (p - at).abs().total_cmp(&(q - at).abs()))
    };
    let pairs: Vec<(f64, f64)> = out
        .beats
        .iter()
        .map(|&x| x as f64 - t.out_at)
        .filter(|x| (0.0..=t.length).contains(x))
        .filter_map(|x| nearest(t.in_from + x * t.speed).map(|y| (x, y)))
        .collect();
    if pairs.len() < FIT_BEATS {
        return None;
    }
    let (_, speed) = crate::analysis::line_through(&pairs)?;
    ((speed / t.speed - 1.0).abs() <= FIT_REACH).then_some(speed)
}

/// How far either side of a mix a song's beats are read for its tempo there.
const TEMPO_AROUND: f64 = 30.0;

/// The share of those beats that must sit on one line for it to be the tempo.
const TEMPO_HELD: f64 = 0.85;

/// Seconds between a song's beats around `from` to `to`, by one line through
/// them and those `TEMPO_AROUND` either side, where they keep one tempo: a
/// few bars tracked raggedly there hardly tilt so long a line.
fn held_beat(a: &Analysis, from: f64, to: f64) -> Option<f64> {
    let picked: Vec<(f64, f64)> = a
        .beats
        .iter()
        .zip(a.beat_numbers())
        .map(|(&t, n)| (n as f64, t as f64))
        .filter(|(_, t)| (from - TEMPO_AROUND..=to + TEMPO_AROUND).contains(t))
        .collect();
    if picked.len() < 2 * FIT_BEATS {
        return None;
    }
    let (start, beat) = crate::analysis::line_through(&picked)?;
    let on = picked.iter().filter(|(n, t)| (t - (start + beat * n)).abs() < crate::analysis::ON_GRID as f64).count();
    (on as f64 >= TEMPO_HELD * picked.len() as f64).then_some(beat)
}

/// How much less the drums must slide apart to take the held speed.
const SLIDE_LESS: f64 = 0.01;

/// How far the new song's drums slide against the old song's from the first
/// half of `t` to the second, in seconds. None where they don't tell: not
/// clear enough, or so far that they meet on another hit.
fn drum_slide(out: &Analysis, inn: &Analysis, t: &Timing) -> Option<f64> {
    let half = t.length / 2.0;
    let first = Timing { length: half, ..*t };
    let second = Timing { out_at: t.out_at + half, in_from: t.in_from + half * t.speed, ..first };
    let lag = |t: &Timing| hit_lag(out, inn, t, [1.0, 1.0, 0.0]).filter(|(_, clear)| *clear >= KICKS_CLEAR).map(|(lag, _)| lag);
    let slide = (lag(&second)? - lag(&first)?).abs();
    (slide < t.beat / 8.0).then_some(slide)
}

/// `t` at the speed of the two songs' tempos as they hold them around the mix
/// (`held_beat`), where their drums then slide apart less.
fn held(out: &Analysis, inn: &Analysis, t: Timing) -> Timing {
    if t.out_loop.is_some() || tempo_ridden(&t) {
        return t;
    }
    let at_held = || {
        let old = held_beat(out, t.out_at, t.out_at + t.length)?;
        let new = held_beat(inn, t.in_from, t.in_from + t.length * t.speed)?;
        let held = Timing { speed: speed_for(old, new), ..t };
        // Too close to the speed it has for the drums to tell, or too far.
        let apart = (held.speed / t.speed - 1.0).abs();
        if apart * t.length < SLIDE_LESS || apart > FIT_REACH {
            return None;
        }
        (drum_slide(out, inn, &held)? + SLIDE_LESS <= drum_slide(out, inn, &t)?).then_some(held)
    };
    at_held().unwrap_or(t)
}

/// `t` with the new song's speed as way `version` sets it once the mix is
/// placed.
fn at_speed(version: u8, out: &Analysis, inn: &Analysis, t: Timing) -> Timing {
    match version {
        18.. => held(out, inn, fitted(out, inn, t)),
        17 => fitted(out, inn, t),
        _ => t,
    }
}

/// `t` at the speed that fits the songs' tracked beats (`fitted_speed`).
fn fitted(out: &Analysis, inn: &Analysis, t: Timing) -> Timing {
    Timing { speed: fitted_speed(out, inn, &t).unwrap_or(t.speed), ..t }
}

/// How much louder a bar's bass must be than the one before for the new
/// song's bass to have dropped in there.
const BASS_DROP: f64 = 1.35;
/// How sure a section start of the old song must be to count its phrases
/// from.
const SURE_SECTION: f32 = 0.95;

/// Each bar's loudness in a song's low, mid and high bands, from `from`
/// for `bars` bars of `bar` song seconds, averaged over the bar.
fn bar_bands(a: &Analysis, from: f64, bar: f64, bars: usize) -> Vec<[f64; 3]> {
    let points = a.waveform.len() / 3;
    let point = |t: f64| (((t - 0.0245) * POINTS_A_SECOND - 2.0).round().max(0.0) as usize).min(points);
    (0..bars)
        .map(|k| {
            let (p, q) = (point(from + k as f64 * bar), point(from + (k + 1) as f64 * bar));
            let mut sum = [0.0; 3];
            for x in p..q {
                for (b, s) in sum.iter_mut().enumerate() {
                    *s += a.waveform[x * 3 + b] as f64;
                }
            }
            sum.map(|s| if q > p { s / (q - p) as f64 } else { 0.0 })
        })
        .collect()
}

/// Each bar's bass, as `bar_bands`.
fn bar_bass(a: &Analysis, from: f64, bar: f64, bars: usize) -> Vec<f64> {
    bar_bands(a, from, bar, bars).iter().map(|b| b[0]).collect()
}

/// The mix bar the new song's bass drops in on in `t`: the first a good
/// deal louder in the bass than the one before. None where it plays from
/// the start, or comes in too gently to tell.
fn bass_drop_bar(inn: &Analysis, t: &Timing) -> Option<usize> {
    let bar = 4.0 * t.beat;
    let bars = (t.length / bar).round() as usize;
    let lows = bar_bass(inn, t.in_from, bar * t.speed, bars);
    (1..=bars / 2).find(|&k| lows[k - 1] > 0.0 && lows[k] >= lows[k - 1] * BASS_DROP)
}

/// The mix bar, from `t`'s start, where the old song's section near
/// `at` really starts: of the bars either side of it, the one whose sound
/// changes most from the bar before. A section is found a beat or so off
/// where it starts, which can be either side of a bar line.
fn section_bar(out: &Analysis, t: &Timing, at: f64) -> i64 {
    let bar = 4.0 * t.beat;
    let near = ((at - t.out_at) / bar).round() as i64;
    let first = near - 2;
    let bands = bar_bands(out, t.out_at + first as f64 * bar, bar, 5);
    let change = |k: usize| -> f64 {
        (0..3).map(|b| ((bands[k][b] + 1.0) / (bands[k - 1][b] + 1.0)).ln().abs()).sum()
    };
    (2..=3).chain([1, 4]).max_by(|&a, &b| change(a).total_cmp(&change(b))).map_or(near, |k| first + k as i64)
}

/// `t` moved a whole number of bars later, so the new song's bass drops
/// in on one of the old song's phrase lines: its surest section start
/// near the mix, or 4, 8, 12 bars either side of it. A new song's drop
/// mid-phrase in the old one sounds as if it came in before the old one
/// had finished what it was playing. As it was where the new song's bass
/// doesn't drop in during the mix or the old song has no sure section near
/// it. Where the line leaves no room before the old song's beat stops, a
/// long mix halves and takes the latest line it fits on, the new song
/// coming in later rather than the old one cut short.
fn on_phrase_lines(out: &Analysis, out_length: f64, inn: &Analysis, t: Timing) -> Timing {
    let Some(drop) = bass_drop_bar(inn, &t) else {
        return t;
    };
    let bar = 4.0 * t.beat;
    let near = t.out_at - 8.0 * bar..t.out_at + t.length + 8.0 * bar;
    let sections = crate::structure::boundaries(out);
    let Some(section) = sections
        .iter()
        .filter(|s| s.strength >= SURE_SECTION && near.contains(&(s.time)))
        .min_by(|a, b| {
            let mid = t.out_at + t.length / 2.0;
            (a.time - mid).abs().total_cmp(&(b.time - mid).abs())
        })
    else {
        return t;
    };
    // Bars from the mix's start, on the mix's own bars.
    let line = section_bar(out, &t, section.time);
    let later = (line - drop as i64).rem_euclid(4);
    if later == 0 {
        return t;
    }
    // Into the old song's fade out is fine, past its beat isn't.
    let end = beat_stops(out, out_length) + 0.5 * t.beat;
    let moved = Timing { out_at: t.out_at + later as f64 * bar, ..t };
    if moved.out_at + moved.length <= end {
        return moved;
    }
    // Half as long, the drop still in it, on the latest line that fits.
    let bars = (t.length / bar).round() as usize;
    if bars < 8 || drop > bars / 2 {
        return t;
    }
    let half = Timing { length: t.length / 2.0, ..t };
    (0..)
        .map(|k| Timing { out_at: t.out_at + (later + 4 * k) as f64 * bar, ..half })
        .take_while(|h| h.out_at + h.length <= end)
        .last()
        .unwrap_or(t)
}

/// A short Auto mix `t` twice as long, finishing where it did with the new
/// song coming in from the same point, so four bars earlier against the
/// old one, still on its bars and phrases. As it was where it is long
/// enough already, or where it is short to keep two voices apart: unless
/// shortening didn't help, as the longer one sings over no more of itself.
fn grown(voices: Option<&Voices>, t: Timing, version: u8) -> Timing {
    let g = Timing { out_at: t.out_at - t.length, length: 2.0 * t.length, ..t };
    if t.length >= SHORTEST_MIX || t.out_loop.is_some() || g.out_at < 0.0 {
        return t;
    }
    // By way 13 the old song's last line is heard out first, however short
    // that leaves the mix.
    let words = voices.and_then(|v| v.out.as_deref()).and_then(|out| last_words_end(out, &g));
    if version >= 13 && words.is_some_and(|w| w > g.out_at && w <= t.out_at + t.beat / 4.0) {
        return t;
    }
    let apart = voices.filter(|v| v.known()).is_some_and(|v| sung_over(v, &g, TIMING) && v.clash(&g) > v.clash(&t) + 0.1);
    if apart { t } else { g }
}

/// `timing_as` on songs already read as way `version` reads them.
#[allow(clippy::too_many_arguments)]
fn chosen(
    version: u8,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    bars: u32,
    voices: Option<&Voices>,
    stretch: f64,
) -> Result<Timing, Unmatched> {
    // Auto by way 6: of the lengths that suit, the one that lets the old
    // song play on latest.
    if version >= 6 && bars == 0 {
        let known = voices.filter(|v| v.known());
        let mut suit: Vec<Timing> = AUTO_LENGTHS
            .into_iter()
            .filter_map(|n| timing_at(version, out, out_length, inn, seconds, n, voices, stretch).ok())
            .filter(|t| t.out_loop.is_none() && known.is_none_or(|v| !sung_over(v, t, version)))
            .collect();
        // By way 16 a ridden mix whose speed would change too fast takes the
        // longer length, where it changes more gently.
        if version >= 16 {
            let gentle: Vec<Timing> = suit.iter().filter(|t| !tempo_ridden(t) || ride_per_bar(t) <= RIDDEN_RATE).copied().collect();
            if !gentle.is_empty() {
                suit = gentle;
            }
        }
        // By way 14 a mix whose tempo must be ridden is no longer than 8
        // bars: both songs drift 13% from their own tempo through all of it.
        if version >= 14 && suit.iter().any(tempo_ridden) {
            let short: Vec<Timing> = suit.iter().filter(|t| t.length <= RIDDEN_BARS as f64 * 4.0 * t.beat * 1.05).copied().collect();
            if !short.is_empty() {
                suit = short;
            }
        }
        // A new song coming in quietly: the mix its bass comes in as it
        // ends, or else the shorter, for less of its quiet start.
        let entry = if version >= 8 { bass_entry(inn) } else { None };
        if let Some(t) = latest_ending(&suit, entry.is_some()) {
            let as_late = |o: &&Timing| (o.out_at + o.length - (t.out_at + t.length)).abs() <= t.beat;
            let at_end = |o: &&Timing| entry.is_some_and(|e| (0.9..=1.1).contains(&((e - o.in_from) / (o.length * o.speed))));
            let pick = suit.iter().filter(as_late).find(at_end).copied().unwrap_or(t);
            // Two voices for a few seconds are worth the old song playing
            // on longer, not a mix as late as the shortest one, longer.
            let sung = known.is_some_and(|v| v.clash(&pick) > LONG_CLASH);
            if version >= 10 && sung {
                if let Ok(short) = timing_at(version, out, out_length, inn, seconds, AUTO_BARS, voices, stretch) {
                    if short.out_at + short.length >= pick.out_at + pick.length - pick.beat {
                        return Ok(short);
                    }
                }
            }
            if version >= 13 {
                if let Some(words) = known.and_then(|v| v.out.as_deref()).and_then(|out| last_words_end(out, &pick)) {
                    // The old song's last line heard out before the new song
                    // comes in: the mix starts whole bars later, once it is
                    // sung, ending where it did, the new song from the same
                    // point. The longest such of 8 bars or `AUTO_BARS`.
                    let bar = 4.0 * pick.beat;
                            let after = [8, AUTO_BARS]
                        .into_iter()
                        .map(|n| n as f64 * bar)
                        .filter(|&length| length < pick.length - bar / 2.0)
                        .map(|length| Timing { out_at: pick.out_at + ((pick.length - length) / bar).round() * bar, length, ..pick })
                        .find(|o| o.out_at >= words - pick.beat / 4.0);
                    if let Some(after) = after {
                        return Ok(after);
                    }
                }
            }
            return Ok(pick);
        }
    }
    // Auto: the longest length that suits, by the newest way.
    if version >= 3 && bars == 0 {
        let known = voices.filter(|v| v.known());
        for n in AUTO_LENGTHS {
            let way = if version >= 4 { version } else { 2 };
            let Ok(t) = timing_at(way, out, out_length, inn, seconds, n, voices, stretch) else {
                continue;
            };
            if t.out_loop.is_none() && known.is_none_or(|v| !sung_over(v, &t, version)) {
                return Ok(t);
            }
        }
    }
    timing_at(version, out, out_length, inn, seconds, bars, voices, stretch)
}

/// Where the old song's singing ends within mix `t`, `sung` being its
/// spans: None when it doesn't sing through any of it.
fn last_words_end(sung: &[(f64, f64)], t: &Timing) -> Option<f64> {
    let end = t.out_at + t.length;
    sung.iter().filter(|&&(a, b)| a < end && b > t.out_at).map(|&(_, b)| b).fold(None, |m: Option<f64>, b| Some(m.map_or(b, |m| m.max(b))))
        .filter(|&b| b < end)
}

/// Of mixes of different lengths (the longest first), the one finishing
/// latest in the old song, so it plays on as long as it can: a 16 bar mix
/// that has to start half a minute early to fit loses to an 8 bar one
/// starting on the old song's last part. The longer where they finish
/// within a beat of each other, or the shorter if `shorter`.
fn latest_ending(mixes: &[Timing], shorter: bool) -> Option<Timing> {
    let mut best: Option<Timing> = None;
    for &t in mixes {
        let (end, then) = (t.out_at + t.length, best.map(|b| b.out_at + b.length));
        let later = then.is_none_or(|b| end > b + t.beat);
        let as_late = then.is_some_and(|b| (end - b).abs() <= t.beat);
        if later || (shorter && as_late && best.is_some_and(|b| t.length < b.length)) {
            best = Some(t);
        }
    }
    best
}

/// The timing exactly `bars` long (`AUTO_BARS` when 0), by way `version`.
#[allow(clippy::too_many_arguments)]
fn timing_at(
    version: u8,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    bars: u32,
    voices: Option<&Voices>,
    stretch: f64,
) -> Result<Timing, Unmatched> {
    let first = timing_v1(out, out_length, inn, seconds, bars, stretch)?;
    if version < 2 {
        return Ok(first);
    }
    let t = on_a_phrase(out, out_length, first, voices, stretch, version).unwrap_or(first);
    let t = if version >= 4 { grouped(out, out_length, inn, t, version) } else { t };
    let t = if version >= 10 { into_the_kick(inn, t) } else { t };
    let t = if version >= 9 { on_voted_bars(out, out_length, inn, t) } else { t };
    Ok(if version >= 13 { on_its_first_section(inn, t) } else { t })
}

/// `t` with the new song a bar earlier in itself where one bar of the old
/// song spans two of the new song's (the old song matched at double time)
/// and the first section the new song starts within reach would land on
/// the middle of an old bar: its first real downbeat then meets the old
/// song's, and a lead-in before it plays over the end of the bar before,
/// as a fast song with a half-time feel and a pickup is mixed by ear.
fn on_its_first_section(inn: &Analysis, t: Timing) -> Timing {
    let old_bar = 4.0 * t.beat * t.speed;
    let new_bar = 4.0 * inn.beat();
    if (old_bar / new_bar - 2.0).abs() > 0.1 {
        return t;
    }
    let Some(start) = structure::first_boundary(inn, t.in_from - inn.beat() / 4.0, t.in_from + 2.0 * old_bar, SECTION_FIRM) else {
        return t;
    };
    let bars = (start - t.in_from) / new_bar;
    let odd = (bars - bars.round()).abs() < 0.125 && (bars.round() as i64).rem_euclid(2) == 1;
    if odd { Timing { in_from: t.in_from - new_bar, ..t } } else { t }
}

/// Waveform points of a song a second, from its frame timing.
const POINTS_A_SECOND: f64 = 11_025.0 / 256.0;

/// How far after the old song's the new song's hits come in mix `t`, in
/// mix seconds within half a beat, and how clearly: each song's rises in
/// the waveform's bands, weighed by `bands` (low, mid, high), laid on the
/// mix's clock as it plays them, and the lag where they meet best, against
/// the average of all lags. None without both waveforms.
fn hit_lag(out: &Analysis, inn: &Analysis, t: &Timing, bands: [f64; 3]) -> Option<(f64, f64)> {
    /// Steps of the mix's clock a second.
    const RATE: f64 = 500.0;
    let rises = |a: &Analysis| -> Option<Vec<f64>> {
        let points = a.waveform.len() / 3;
        (points > 2).then(|| {
            (0..points)
                .map(|p| {
                    if p == 0 {
                        return 0.0;
                    }
                    (0..3).map(|b| bands[b] * (a.waveform[p * 3 + b] as f64 - a.waveform[(p - 1) * 3 + b] as f64).max(0.0)).sum()
                })
                .collect()
        })
    };
    let (old, new) = (rises(out)?, rises(inn)?);
    // A song's rise at song time `s`, between its points.
    let at = |r: &[f64], s: f64| -> f64 {
        let x = (s - 0.0245) * POINTS_A_SECOND - 2.0;
        if x < 0.0 || x + 1.0 >= r.len() as f64 {
            return 0.0;
        }
        let (i, w) = (x.floor() as usize, x.fract());
        r[i] * (1.0 - w) + r[i + 1] * w
    };
    let steps = (t.length * RATE) as usize;
    let o: Vec<f64> = (0..steps).map(|k| at(&old, t.out_at + k as f64 / RATE)).collect();
    let n: Vec<f64> = (0..steps).map(|k| at(&new, t.in_from + k as f64 / RATE * t.speed)).collect();
    let reach = (t.beat / 2.0 * RATE) as i64;
    let scores: Vec<(i64, f64)> = (-reach..=reach)
        .map(|lag| {
            let sum = (0..steps as i64)
                .filter(|&k| (0..steps as i64).contains(&(k + lag)))
                .map(|k| o[k as usize] * n[(k + lag) as usize])
                .sum::<f64>();
            (lag, sum)
        })
        .collect();
    let mean = scores.iter().map(|s| s.1).sum::<f64>() / scores.len() as f64;
    let best = scores.iter().cloned().fold((0, f64::MIN), |b, s| if s.1 > b.1 { s } else { b });
    (mean > 0.0).then(|| (best.0 as f64 / RATE, best.1 / mean))
}

/// `t` with the new song's hits on the old song's, where the two songs'
/// tracked beats put them part of a beat apart: the songs' kick and
/// snare (the waveform's low and mid bands) laid over each other through
/// the mix as it plays (`hit_lag`), and the new song moved by the lag
/// where they meet. A tracker can sit part of a beat off the kick for a
/// few bars, as where a song's drums first come in.
///
/// Left as it is under a sixteenth of a beat, the waveform's own steps,
/// and over a third: an off-beat bass line meets the other song's kick
/// half a beat away as well as its own kick does, and the beats as
/// tracked are the better guess there.
fn on_the_kicks(out: &Analysis, inn: &Analysis, t: Timing) -> Timing {
    match hit_lag(out, inn, &t, [1.0, 1.0, 0.0]) {
        Some((lag, clear)) if clear >= 1.8 && (t.beat / 16.0..t.beat / 3.0).contains(&lag.abs()) => {
            // A lead-in before the song's top (`on_its_first_section`) stays.
            Timing { in_from: (t.in_from + lag * t.speed).max(t.in_from.min(0.0)), ..t }
        }
        _ => t,
    }
}

/// Below this share of a song's usual pulse (`strong_pulse`) a stretch
/// has no kick to match: an intro of voice and piano, a build.
const WEAK_PULSE: f64 = 0.55;
/// A stretch the new song is moved to pulses at least this share of it.
const FULL_PULSE: f64 = 0.75;
/// How far into the new song a part with its kick is looked for.
const KICK_REACH: f64 = 120.0;

/// How strongly a song's bass usually pulses on its beat, where it does:
/// the upper quarter of its 8 second stretches (`Analysis::pulse`).
fn strong_pulse(a: &Analysis) -> Option<f64> {
    let mut all: Vec<f64> = (0..)
        .map(|n| n as f64 * 8.0)
        .take_while(|t| t + 8.0 <= a.length as f64)
        .filter_map(|t| a.pulse(t, t + 8.0))
        .collect();
    if all.len() < 4 {
        return None;
    }
    all.sort_by(f64::total_cmp);
    Some(all[all.len() * 3 / 4])
}

/// `t` with the new song coming in where its kick plays through the
/// whole mix, when where it was has next to none: a whole number of bars
/// later, so the mix still meets it on a bar. As it was where the song
/// has no such part in reach, or no waveform to tell.
fn into_the_kick(inn: &Analysis, t: Timing) -> Timing {
    let Some(strong) = strong_pulse(inn) else {
        return t;
    };
    let span = t.length * t.speed;
    let pulse = |from: f64| inn.pulse(from.max(0.0), from.max(0.0) + span);
    if pulse(t.in_from).is_none_or(|p| p >= WEAK_PULSE * strong) {
        return t;
    }
    let bar = 4.0 * t.beat * t.speed;
    let mut from = t.in_from + bar;
    while from + span <= (t.in_from + KICK_REACH).min(inn.length as f64) {
        if pulse(from).is_some_and(|p| p >= FULL_PULSE * strong) {
            // Whole bars from a point off the beat stay off it: onto the
            // beat there (`on_voted_bars` then finds its bar).
            let in_from = inn.local(from, from + 8.0).map_or(from, |g| g.nearest_beat(from));
            return Timing { in_from, ..t };
        }
        from += bar;
    }
    t
}

/// The bar start nearest `t` in `a`, with the bars where most of the
/// song's tracked downbeats within half a minute of `t` put them, on the
/// beat grid of the next few seconds from `t`: a minute's grid can sit a
/// fifth of a beat off the beats where the mix is. None when they don't agree well enough to
/// say (too few, or under 60% on one place in the bar), as in a song whose
/// tracked downbeats fall anywhere.
fn voted_bar(a: &Analysis, t: f64) -> Option<f64> {
    const REACH: f64 = 30.0;
    let g = a.local(t, t + 8.0)?;
    let mut votes = [0usize; 4];
    for &d in a.downbeats.iter().filter(|&&d| (d as f64 - t).abs() <= REACH) {
        let k = ((d as f64 - g.downbeat) / g.beat).round() as i64;
        votes[k.rem_euclid(4) as usize] += 1;
    }
    let total: usize = votes.iter().sum();
    let (best, &most) = votes.iter().enumerate().max_by_key(|(_, n)| **n)?;
    if total < 6 || most * 10 < total * 6 {
        return None;
    }
    let anchor = g.downbeat + best as f64 * g.beat;
    let bar = 4.0 * g.beat;
    Some(anchor + ((t - anchor) / bar).round() * bar)
}

/// `t` moved, by two beats at most, so the mix starts on a bar of the song
/// going out and brings the new one in on one of its own, as `voted_bar`
/// places them. A move that would run the mix past where the old song
/// must end goes a bar back instead.
fn on_voted_bars(out: &Analysis, out_length: f64, inn: &Analysis, mut t: Timing) -> Timing {
    let near = |moved: f64, beat: f64| moved.abs() <= 2.1 * beat;
    if let Some(at) = voted_bar(out, t.out_at).filter(|at| near(at - t.out_at, t.beat)) {
        let end = latest_end(out, out_length) + 0.5 * t.beat;
        let at = if at + t.length > end { at - 4.0 * t.beat } else { at };
        if at >= 0.0 {
            t.out_at = at;
        }
    }
    let in_beat = t.beat * t.speed;
    if let Some(from) = voted_bar(inn, t.in_from).filter(|from| near(from - t.in_from, in_beat)) {
        // Not before the song's start: the next bar instead.
        t.in_from = if from < -0.05 { from + 4.0 * in_beat } else { from.max(0.0) };
    }
    t
}

/// The latest the mix can finish in the song going out: before its beat
/// stops, and before a slow fade out or a silent end, so it finishes while
/// the song is still at full strength.
fn latest_end(out: &Analysis, out_length: f64) -> f64 {
    let room = out_length.min(out.length as f64);
    let end = beat_stops(out, out_length);
    match structure::edges(out).tail.filter(|&t| t > room * 0.5) {
        Some(tail) => end.min(tail),
        None => end,
    }
}

/// Where the song going out's beat stops, a beat after its last.
fn beat_stops(out: &Analysis, out_length: f64) -> f64 {
    let last = out.beats.last().map_or(0.0, |&b| b as f64);
    let last_beat = steady_part(out, last - 8.0, last).map_or(out.beat(), |g| g.beat);
    (last + last_beat).min(out_length)
}

/// Beats in a phrase: sections of a song run 8 or 16 bars, and DJs count
/// them 8 bars at a time.
const PHRASE: usize = 32;

/// The places a mix can finish, from `from` to `to` seconds of `a`, each
/// with how well it suits: a section starting there suits best, then the
/// start of a phrase, then of half of one. Phrases are counted from the
/// song's strongest section start, by bars as found, so a bar of two
/// beats or a missed beat does not throw the count.
fn phrase_ends(a: &Analysis, from: f64, to: f64, version: u8) -> Vec<(f64, f64)> {
    if version >= 4 && a.steady() {
        return grid_phrase_ends(a, from, to);
    }
    let mut ends: Vec<(f64, f64)> = structure::boundaries(a)
        .into_iter()
        .filter(|b| b.strength >= SECTION_FIRM)
        .map(|b| (structure::on_a_bar(a, b.time, 1.5 * a.beat()), 2.0 * b.strength as f64))
        .filter(|(t, _)| (from..=to).contains(t))
        .collect();
    let bars_in = |beats: usize| beats / 4;
    if let Some(anchor) = phrase_anchor(a) {
        for (i, &d) in a.downbeats.iter().enumerate() {
            let d = d as f64;
            if !(from..=to).contains(&d) {
                continue;
            }
            let apart = i.abs_diff(anchor);
            if apart % bars_in(PHRASE) == 0 {
                ends.push((d, 1.0));
            } else if apart % bars_in(PHRASE / 2) == 0 {
                ends.push((d, 0.4));
            }
        }
    } else if a.steady() {
        // No bars found: phrases on the song's one grid.
        let phrase = PHRASE as f64 * a.beat();
        let mut t = a.grid_start as f64 + ((from - a.grid_start as f64) / phrase).ceil() * phrase;
        while t <= to {
            ends.push((t, 1.0));
            t += phrase;
        }
    }
    ends
}

/// Beats in a group of four bars, as songs run their phrases. Counted on a
/// song's one grid from its first downbeat: the bars found one by one
/// slip (one in seven is not four beats), and section starts found by
/// loudness land two bars early or late often enough to be heard, while
/// counted this way they fall on a group start far more often than off it.
const GROUP: f64 = 16.0;

/// `t` moved to the nearest start of a 4-bar group of `a` (the later on a
/// tie), counted on its one grid from its first downbeat. As it was where
/// that grid does not hold.
fn on_a_group(a: &Analysis, t: f64) -> f64 {
    if !a.steady() {
        return t;
    }
    let n = (t - a.grid_start as f64) / a.beat();
    a.grid_start as f64 + (n / GROUP + 0.5).floor() * GROUP * a.beat()
}

/// The places a mix can finish by the newest way: each group start of
/// `a` from `from` to `to` seconds, an 8-bar phrase's suiting better than
/// half of one's, and best where a section starts on it too. A section
/// start found off the grid is not taken.
fn grid_phrase_ends(a: &Analysis, from: f64, to: f64) -> Vec<(f64, f64)> {
    let (beat, first) = (a.beat(), a.grid_start as f64);
    let sections: Vec<(f64, f64)> = structure::boundaries(a)
        .into_iter()
        .filter(|b| b.strength >= SECTION_FIRM)
        .map(|b| (b.time, b.strength as f64))
        .collect();
    let mut ends = Vec::new();
    let mut n = ((from - first) / (GROUP * beat)).ceil() as i64;
    loop {
        let t = first + n as f64 * GROUP * beat;
        if t > to {
            break;
        }
        let mut suits = if n.rem_euclid(2) == 0 { 1.0 } else { 0.4 };
        for &(s, strength) in &sections {
            if (s - t).abs() <= 1.5 * beat {
                suits = f64::max(suits, 2.0 * strength);
            }
        }
        ends.push((t, suits));
        n += 1;
    }
    ends
}

/// How well a section of `a` starting within `reach` seconds of `t` suits
/// a mix to start there, as `grid_phrase_ends` counts one; 0 without one.
fn section_at(a: &Analysis, t: f64, reach: f64) -> f64 {
    structure::boundaries(a)
        .into_iter()
        .filter(|b| b.strength >= SECTION_FIRM && (b.time - t).abs() <= reach)
        .map(|b| 2.0 * b.strength as f64)
        .fold(0.0, f64::max)
}

/// The first downbeat of a song's music, its 4-bar groups counted from
/// there: the bar on the local grid that starts with or after the first
/// tracked beat on that grid, once the music has started. Beats tracked in
/// the quiet before it, or ragged ones as it fades in, can put the song's
/// own first downbeat a beat or two off its bars.
fn music_downbeat(a: &Analysis) -> Option<f64> {
    let start = (a.grid_start as f64).max(structure::edges(a).start);
    let part = steady_part(a, start, start + 30.0)?;
    let first = a
        .beats
        .iter()
        .map(|&t| t as f64)
        .filter(|&t| t >= start - 0.1)
        .find(|&t| (t - part.nearest_beat(t)).abs() < 0.07)?;
    let mut d = part.nearest_downbeat(first);
    if d < first - 0.25 * part.beat {
        d += 4.0 * part.beat;
    }
    Some(d)
}

/// The timing with both songs on a group start (`on_a_group`): the mix
/// starting on one of the old song's, so it finishes on one too, and the
/// new song coming in on its own, not before its music starts. Each moves
/// only where its beat stays steady there and the mix still fits.
fn grouped(out: &Analysis, out_length: f64, inn: &Analysis, mut t: Timing, version: u8) -> Timing {
    let beats = (t.length / t.beat).round();
    if t.out_loop.is_none() && beats % GROUP == 0.0 {
        let room = out_length.min(out.length as f64);
        let to = latest_end(out, out_length) + 0.5 * t.beat;
        let mut at = on_a_group(out, t.out_at);
        if at + t.length > to {
            at -= GROUP * out.beat();
        }
        // On the downbeat there: a song whose tempo drifts a little from
        // its overall one can be half a beat off its grid by then, and the
        // nearest beat would start the mix on the second beat of a bar.
        if at >= room * 0.5 && at + t.length <= to {
            if let Some(part) = steady_part(out, at, at + t.length) {
                // Way 4 took the nearest beat, and keeps doing so for the
                // mixes dragged in it.
                let at = if version >= 5 { part.nearest_downbeat(at) } else { part.nearest_beat(at) };
                if at >= room * 0.5 && at + t.length <= to {
                    t.out_at = at;
                }
            }
        }
    }
    let first = (inn.grid_start as f64).max(structure::edges(inn).start);
    let music = if version >= 5 { music_downbeat(inn) } else { None };
    let mut from = match music {
        // Groups from the music's first bar, at the nearest one.
        Some(d) => {
            let group = GROUP * inn.beat();
            d + ((t.in_from - d) / group).round().max(0.0) * group
        }
        None => on_a_group(inn, t.in_from),
    };
    while from < first - 0.25 * inn.beat() {
        from += GROUP * inn.beat();
    }
    if let Some(part) = steady_part(inn, from, from + t.length) {
        if version >= 5 {
            let mut at = part.nearest_downbeat(from);
            if at < first - 0.25 * part.beat {
                at += 4.0 * part.beat;
            }
            t.in_from = at;
        } else {
            t.in_from = part.nearest_beat(from);
        }
    }
    if version >= 6 {
        if let Some(top) = intro_top(inn, &t) {
            t.in_from = top;
        }
    }
    if version >= 8 {
        if let Some(from) = bass_halfway(inn, &t) {
            t.in_from = from;
        }
    }
    if version >= 15 && bass_entry(inn).is_none() {
        if let Some(from) = section_halfway(inn, &t) {
            t.in_from = from;
        }
    }
    t
}

/// The strength a new song's section start needs for `section_halfway`.
const HALFWAY_SECTION: f32 = 0.7;

/// Where the new song comes in from so that its first firm section start
/// lands halfway through the mix, where Blend swaps the basses: its intro
/// plays under the old song and the song itself arrives as the swap is made,
/// as the mixes kept by hand have it, about 9 of 13. Counted in bars from
/// the music's first downbeat (`music_downbeat`), the first at or after
/// halfway, and not before the new song's music starts. None for a song
/// without a firm section the mix can be placed for.
fn section_halfway(inn: &Analysis, t: &Timing) -> Option<f64> {
    let music = music_downbeat(inn)?;
    let span = t.length * t.speed;
    let bar = 4.0 * inn.beat();
    let first = (inn.grid_start as f64).max(structure::edges(inn).start);
    structure::boundaries(inn).into_iter().filter(|b| b.strength >= HALFWAY_SECTION).find_map(|b| {
        let want = b.time - span / 2.0;
        // A bar a hair before halfway still counts as halfway.
        let at = music + ((want - music) / bar - 0.05).ceil() * bar;
        let at = steady_part(inn, at.max(0.0), b.time).map_or(at, |p| p.nearest_beat(at));
        (at >= first - 0.25 * inn.beat() && at < b.time).then_some(at)
    })
}

/// Where a song's bass first comes in after a quiet start: the first bar
/// at full bass, after at least four of the music with hardly any. Counted
/// in bars on its one grid, the bar on its own downbeat there. None for a
/// song with bass from the start, or with no steady beat to count by.
fn bass_entry(a: &Analysis) -> Option<f64> {
    let frames = a.waveform.len() / 3;
    if frames < 100 || !a.steady() {
        return None;
    }
    let fps = frames as f64 / a.length as f64;
    let low = |x: f64, y: f64| {
        let (f0, f1) = (((x.max(0.0) * fps) as usize).min(frames), ((y * fps) as usize).min(frames));
        (f0..f1).map(|f| a.waveform[f * 3] as f64).sum::<f64>() / f1.saturating_sub(f0).max(1) as f64 / 255.0
    };
    let bar = 4.0 * a.beat();
    let first = a.grid_start as f64 - ((a.grid_start as f64) / bar).floor() * bar;
    let lows: Vec<f64> = (0..((a.length as f64 - first) / bar) as usize)
        .map(|i| low(first + i as f64 * bar, first + (i + 1) as f64 * bar))
        .collect();
    if lows.len() < 16 {
        return None;
    }
    // The song's usual bass, from its louder bars.
    let mut sorted = lows.clone();
    sorted.sort_by(f64::total_cmp);
    let usual = sorted[sorted.len() * 3 / 4];
    let start = structure::edges(a).start;
    let entry = lows.iter().position(|&l| l >= 0.75 * usual)?;
    let quiet = (0..entry).filter(|&i| first + (i + 1) as f64 * bar > start).filter(|&i| lows[i] < 0.45 * usual).count();
    if quiet < 4 {
        return None;
    }
    let t = first + entry as f64 * bar;
    Some(steady_part(a, t - 8.0, t + 8.0).map_or(t, |p| p.nearest_downbeat(t)))
}

/// Where the new song comes in from so its bass (`bass_entry`) lands
/// halfway through the mix, when it would come in elsewhere inside it; on
/// a downbeat, and not before the music starts; also when it would come
/// in after it, the new song's quiet start then going on alone. None when
/// its bass comes in as the mix ends, or as it starts or before: that is
/// how it should be.
///
/// The downbeat is the first at or after halfway, so the bass is in by the
/// time Blend swaps the basses there, never a beat after with neither
/// playing. It is counted in bars from the music's first downbeat
/// (`music_downbeat`), the bars the new song's intro runs on under the old
/// song: the grid of the stretch the mix covers takes its bars from the
/// tracked downbeat in its middle, which is often the bass coming in, and a
/// stray one there a beat off put the whole intro on the second beat.
fn bass_halfway(inn: &Analysis, t: &Timing) -> Option<f64> {
    let entry = bass_entry(inn)?;
    let span = t.length * t.speed;
    let share = (entry - t.in_from) / span;
    if (0.9..=1.1).contains(&share) || share < 0.1 {
        return None;
    }
    let want = entry - span / 2.0;
    let part = steady_part(inn, want, want + span)?;
    let from = match music_downbeat(inn) {
        Some(d) => {
            let bar = 4.0 * part.beat;
            // A bar a hair before halfway still counts as halfway.
            let at = d + ((want - d) / bar - 0.05).ceil() * bar;
            // Onto the beat there, for a song drifting off its tempo.
            steady_part(inn, at, entry).map_or(at, |p| p.nearest_beat(at))
        }
        None => part.nearest_downbeat(want),
    };
    let first = (inn.grid_start as f64).max(structure::edges(inn).start);
    (from >= first - 0.25 * part.beat).then_some(from)
}

/// The new song's very top, for it to come in from there with its intro
/// under the old song: where its first beats run on the bars of its music
/// (a whole number of bars, at most a group, before its music's first
/// downbeat, `music_downbeat`) and the mix from there ends nearer one of
/// its section starts than from `t.in_from`, so the new song goes on alone
/// as a part of it begins. None otherwise.
fn intro_top(inn: &Analysis, t: &Timing) -> Option<f64> {
    let music = music_downbeat(inn)?;
    let top = inn.grid_start as f64;
    let part = steady_part(inn, top, music + 4.0 * inn.beat())?;
    let beats = (music - top) / part.beat;
    let bars = (beats / 4.0).round();
    if bars < 1.0 || bars * 4.0 > GROUP || (beats - bars * 4.0).abs() > 0.25 {
        return None;
    }
    // The new song's own seconds the mix covers.
    let span = t.length * t.speed;
    let sections: Vec<f64> = structure::boundaries(inn)
        .into_iter()
        .filter(|b| b.strength >= SECTION_FIRM)
        .map(|b| b.time)
        .collect();
    let off = |from: f64| sections.iter().map(|s| (s - (from + span)).abs()).fold(f64::INFINITY, f64::min);
    (off(top) < off(t.in_from)).then_some(top)
}

/// The found bar a song's phrases are counted from: its strongest section
/// start's, or its first. None without enough bars found.
fn phrase_anchor(a: &Analysis) -> Option<usize> {
    if a.downbeats.len() < 8 {
        return None;
    }
    Some(
        structure::boundaries(a)
            .into_iter()
            .max_by(|x, y| x.strength.total_cmp(&y.strength))
            .map(|b| structure::on_a_bar(a, b.time, 1.5 * a.beat()))
            .and_then(|t| a.downbeats.iter().position(|&d| (d as f64 - t).abs() < 0.05))
            .unwrap_or(0),
    )
}

/// The timing moved, when a better place suits, to finish on a phrase or a
/// section start of the song going out: the best scored of the places in
/// reach of its end, later ones ahead of earlier, where its beat stays
/// steady through the mix and the new song still matches it in tempo.
///
/// A song whose music runs out a few bars after a phrase can instead mix
/// from that phrase with its first beats looped, as a DJ loops a short
/// outro. And where the songs' `voices` are known, a place where the two
/// sing over each other scores lower.
fn on_a_phrase(
    out: &Analysis,
    out_length: f64,
    first: Timing,
    voices: Option<&Voices>,
    stretch: f64,
    version: u8,
) -> Option<Timing> {
    let room = out_length.min(out.length as f64);
    let beats = (first.length / first.beat).round();
    let in_beat = first.beat * first.speed;
    let to = latest_end(out, out_length) + 0.5 * first.beat;
    let from = (to - SECTION_REACH).max(room * 0.5 + first.length);
    let voices = voices.filter(|v| v.known());
    let sung = |t: &Timing| voices.map_or(0.0, |v| VOCAL_COST * v.clash(t));
    let mut best: Option<(f64, Timing)> = None;
    let mut consider = |score: f64, t: Timing| {
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, t));
        }
    };
    if to > from {
        for (end, suits) in phrase_ends(out, from, to, version) {
            let at = end - first.length;
            let Some(part) = steady_part(out, at, end) else {
                continue;
            };
            let at = if version >= 5 { part.nearest_downbeat(at) } else { part.nearest_beat(at) };
            let length = beats * part.beat;
            if at < room * 0.5 || at + length > to {
                continue;
            }
            let speed = speed_for(part.beat, in_beat);
            if (speed - 1.0).abs() > stretch {
                continue;
            }
            let late = (end - from) / (to - from);
            // By way 14 a ridden mix is as late as the old song lets it be:
            // the longer the tempo is ridden the worse it sounds, so it
            // takes the old song's last part, not an earlier section start.
            let late = if version >= 14 && (speed - 1.0).abs() > MOST_STRETCH { RIDDEN_LATE * late } else { late };
            // A mix starting as a section does suits as well as one ending
            // as one: the old song's last part played through the mix.
            let suits = if version >= 5 { suits.max(section_at(out, at, 0.5 * part.beat)) } else { suits };
            let t = Timing { out_at: at, in_from: first.in_from, length, speed, beat: part.beat, out_loop: None };
            consider(suits + late + 0.5 * part.confidence as f64 - sung(&t), t);
        }
    }
    // Looped from a phrase too near the end for the whole mix to follow.
    let loop_from = (to - first.length).max(room * 0.5);
    let loop_to = to - 4.0 * first.beat;
    if loop_to > loop_from {
        for (at, suits) in phrase_ends(out, loop_from, loop_to, version) {
            let Some(part) = steady_part(out, (to - 8.0).min(at), to) else {
                continue;
            };
            let at = if version >= 5 { part.nearest_downbeat(at) } else { part.nearest_beat(at) };
            let Some(n) = [16.0, 8.0, 4.0].into_iter().find(|n| at + n * part.beat <= to) else {
                continue;
            };
            let speed = speed_for(part.beat, in_beat);
            if (speed - 1.0).abs() > MOST_STRETCH {
                continue;
            }
            let end = at + n * part.beat;
            let late = if to > from { ((end - from) / (to - from)).clamp(0.0, 1.0) } else { 1.0 };
            let t = Timing {
                out_at: at,
                in_from: first.in_from,
                length: beats * part.beat,
                speed,
                beat: part.beat,
                out_loop: Some(n * part.beat),
            };
            consider(suits + late + 0.5 * part.confidence as f64 - LOOP_COST - sung(&t), t);
        }
    }
    // Where voices are known, the first way's place competes too, scored as
    // a plain section end would be, so a clash there can lose to one that
    // keeps the voices apart.
    if let Some(v) = voices {
        let score = 1.0 + 0.5 - VOCAL_COST * v.clash(&first);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, first));
        }
    }
    best.map(|(_, t)| t)
}

/// The first way of finding the timing: the latest steady section start
/// or downbeat. Kept for transitions dragged by hand from it.
fn timing_v1(out: &Analysis, out_length: f64, inn: &Analysis, seconds: f64, bars: u32, stretch: f64) -> Result<Timing, Unmatched> {
    if out.beats.len() < 16 || inn.beats.len() < 16 {
        return Err(Unmatched::NoBeat);
    }
    let room = out_length.min(out.length as f64);
    // From the end of the beat back, the last stretch that keeps a steady
    // beat for the whole mix.
    let mut end = latest_end(out, out_length);
    let mut steady_somewhere = false;
    let mut found = None;
    while end > room * 0.5 {
        let Some(rough) = steady_part(out, end - seconds.max(4.0), end) else {
            end -= 1.0;
            continue;
        };
        steady_somewhere = true;
        let beats = 4.0 * if bars > 0 { bars } else { AUTO_BARS } as f64;
        let span = beats * rough.beat;
        // The old song's last section finishes as the mix does: the latest
        // section start it can end on, not too far before its end, whose
        // mix keeps a steady beat. `end` steps back a second at a time, so
        // a section start up to a beat past it counts. A section start the
        // beat is not steady for is passed over for the one before it.
        let sections =
            structure::section_starts(out, SECTION_FIRM, (end - SECTION_REACH).max(room * 0.5 + span), end + rough.beat);
        let mut from_section = None;
        for &b in sections.iter().rev() {
            let at = b - span;
            if at < room * 0.5 {
                break;
            }
            if let Some(part) = steady_part(out, at, at + span) {
                // On the beat, and on a bar start when one is near, so the
                // two songs' bars line up.
                let at = part.nearest_beat(structure::on_a_bar(out, at, 2.0 * part.beat));
                from_section = Some((at, beats * part.beat, part.beat));
                break;
            }
        }
        if from_section.is_some() {
            found = from_section;
            break;
        }
        // No section: the latest downbeat that lets the mix finish by `end`.
        let at = rough.downbeat_before(end - span);
        if at < room * 0.5 {
            break;
        }
        if let Some(part) = steady_part(out, at, at + span) {
            // Measured over the mix itself, which is a little different.
            found = Some((part.nearest_downbeat(at), beats * part.beat, part.beat));
            break;
        }
        end = at;
    }
    let Some((out_at, length, beat)) = found else {
        return Err(if steady_somewhere { Unmatched::BeatEndsEarly } else { Unmatched::NoBeat });
    };
    // Where the new song's music starts: not in its silence.
    let first = (inn.grid_start as f64).max(structure::edges(inn).start);
    if !(0.0..=LATEST_FIRST_BEAT).contains(&first) {
        return Err(Unmatched::BeatStartsLate);
    }
    // The new song comes in at the start of a section where its beat stays
    // steady for the whole mix: its first one, if it opens loosely, with an
    // ad lib or a beatless intro, the first after that. Without sections, at
    // its first downbeat after any silence.
    let sections = structure::section_starts(inn, SECTION_FIRM, first - 0.3, first + SECTION_REACH);
    // One at the song's own tempo is preferred: where the tempo is off, as
    // in an intro that runs slower or faster than the rest, the new song
    // would have to settle to its real tempo after the mix.
    let own_tempo = |g: &LocalGrid| (g.beat / inn.beat() - 1.0).abs() <= OWN_TEMPO;
    let entry = sections
        .iter()
        .find_map(|&b| steady_part(inn, b, b + length).filter(own_tempo).map(|g| (b, g)))
        .or_else(|| sections.iter().find_map(|&b| steady_part(inn, b, b + length).map(|g| (b, g))));
    let (start, mut in_from) = match entry {
        Some((b, part)) => (part, part.nearest_beat(structure::on_a_bar(inn, b, 2.0 * part.beat))),
        None => {
            let start = steady_part(inn, first, first + length).ok_or(Unmatched::NoBeat)?;
            (start, start.nearest_downbeat(first))
        }
    };
    let bar = 4.0 * start.beat;
    while in_from < first - 0.25 * start.beat {
        in_from += bar;
    }
    let speed = speed_for(beat, start.beat);
    if (speed - 1.0).abs() > stretch {
        return Err(Unmatched::TempoApart(speed));
    }
    Ok(Timing { out_at, in_from, length, speed, beat, out_loop: None })
}

/// The timing with the songs moved by hand as `settings` say. Each song's
/// tempo is measured again where it was moved to, and the move lands on
/// the nearest beat there.
///
/// `voices` move only a mix not moved by hand: a drag counts from the mix
/// as found without them, which the editor shows.
fn matched(
    settings: &Settings,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    voices: Option<&Voices>,
) -> Option<Timing> {
    if !settings.beatmatch {
        return None;
    }
    if let Some(fixed) = settings.fixed {
        // Where each song starts was set by ear, their speed never was: a mix
        // from before way 18 takes the one that keeps the drums together.
        return Some(if settings.timing < 18 { held(&read_as(18, out), &read_as(18, inn), fixed.timing()) } else { fixed.timing() });
    }
    matched_by(settings, settings.anchor(), out, out_length, inn, seconds, voices)
}

/// `matched` without exact times, by way of timing `way`.
#[allow(clippy::too_many_arguments)]
fn matched_by(
    settings: &Settings,
    way: u8,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    voices: Option<&Voices>,
) -> Option<Timing> {
    let moved = settings.out_shift != 0.0 || settings.in_shift != 0.0;
    let voices = voices.filter(|_| !moved);
    let (out, inn) = (read_as(way, out), read_as(way, inn));
    let (out, inn) = (out.as_ref(), inn.as_ref());
    let mut t = timing_as(way, out, out_length, inn, seconds, settings.bars, voices, most_stretch(settings.ride)).ok()?;
    let beats = (t.length / t.beat).round();
    if settings.out_shift != 0.0 {
        // Moved by hand, the old song plays on rather than looping.
        t.out_loop = None;
        let mut at = t.out_at + settings.out_shift;
        if let Some(part) = steady_part(out, at, at + t.length) {
            t.beat = part.beat;
            t.length = beats * part.beat;
            at = part.nearest_beat(at);
        }
        // The old song lasts at least half way through the mix. Kept in
        // range by whole beats, so a mix on the beat stays on it.
        let latest = latest_out(out_length, t.length);
        while at > latest && at - t.beat >= 0.0 {
            at -= t.beat;
        }
        while at < 0.0 {
            at += t.beat;
        }
        t.out_at = at.clamp(0.0, latest);
    }
    // The new song starts by half way through the mix at the latest: before
    // that, a negative `in_from`, it waits in silence.
    let mut from = t.in_from + settings.in_shift;
    let mut in_beat = t.beat * t.speed;
    if let Some(part) = steady_part(inn, from.max(0.0), from.max(0.0) + t.length) {
        let speed = speed_for(t.beat, part.beat);
        if (speed - 1.0).abs() <= most_stretch(settings.ride) {
            t.speed = speed;
            in_beat = t.beat * speed;
        }
        from = part.nearest_beat(from);
    }
    let earliest = earliest_in(t.length, t.speed);
    while from < earliest {
        from += in_beat;
    }
    t.in_from = from.max(earliest);
    Some(at_speed(way, out, inn, t))
}

/// The mix `settings` play, at the exact song times it plays at, keeping
/// the songs' `voices` apart as `plan_with` does. None when not beat matched.
pub fn fixed_with(
    settings: &Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    voices: Option<&Voices>,
) -> Option<Fixed> {
    matched(settings, out?, out_length, inn?, seconds, voices).map(Fixed::of)
}

/// A mix as saved: beat matched, at the exact song times it plays at now,
/// so no later way of timing or analysis moves it. Any other setting, and a
/// mix not beat matched, comes back as it was.
pub fn kept(
    settings: Settings,
    out: &Analysis,
    out_length: f64,
    inn: &Analysis,
    seconds: f64,
    voices: Option<&Voices>,
) -> Settings {
    if !settings.to_freeze() {
        return settings;
    }
    let fixed = fixed_with(&settings, Some(out), out_length, Some(inn), seconds, voices);
    Settings { fixed, ..settings }
}

/// The way of timing a saved mix not dragged by hand played by before mixes
/// kept exact times: the newest in the last releases without them (0.26).
const LAST_RELEASED_TIMING: u8 = 8;

/// `kept` for a mix saved before mixes kept exact times, at the times the
/// releases then played it at: a dragged one by the way it was dragged in,
/// any other by `LAST_RELEASED_TIMING`, not the newest way, which can have
/// come since. Without voices: those releases knew a song's lyrics only
/// once fetched in that run, the next song's seldom, so a mix mostly
/// played as found without them, and a dragged one always did.
pub fn freeze(settings: Settings, out: &Analysis, out_length: f64, inn: &Analysis, seconds: f64) -> Settings {
    if !settings.to_freeze() {
        return settings;
    }
    let moved = settings.out_shift != 0.0 || settings.in_shift != 0.0;
    let way = if moved { settings.anchor() } else { LAST_RELEASED_TIMING };
    let fixed = matched_by(&settings, way, out, out_length, inn, seconds, None).map(Fixed::of);
    Settings { fixed, ..settings }
}

/// The latest a hand-dragged mix can start in the song going out: its
/// end half way through the mix.
pub fn latest_out(out_length: f64, length: f64) -> f64 {
    (out_length - length / 2.0).max(0.0)
}

/// The earliest a hand-dragged mix can start the song coming in, in its
/// own seconds at `speed`: negative, so it starts half way through the
/// mix, after that long in silence.
pub fn earliest_in(length: f64, speed: f64) -> f64 {
    -(length / 2.0) * speed
}

/// The beat a drag snaps to, in seconds of the song going out, or of the
/// song coming in with `inn_side`, where the mix is. Zero when the two do
/// not beat match.
pub fn drag_step(
    settings: &Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    inn_side: bool,
) -> f64 {
    let (Some(a), Some(b)) = (out, inn) else {
        return 0.0;
    };
    match matched(settings, a, out_length, b, seconds, None) {
        Some(t) if inn_side => in_step(b, &t),
        Some(t) => t.beat,
        None => 0.0,
    }
}

/// The new song's drag step in seconds of the song going out, as its lane
/// in the picture moves. Zero when the two do not beat match.
pub fn in_lane_step(settings: &Settings, out: Option<&Analysis>, out_length: f64, inn: Option<&Analysis>, seconds: f64) -> f64 {
    let (Some(a), Some(b)) = (out, inn) else {
        return 0.0;
    };
    matched(settings, a, out_length, b, seconds, None).map_or(0.0, |t| in_step(b, &t) / t.speed)
}

/// The new song's own beat where it comes in, when it is twice as fast as
/// the old one's (a song at 150 into one at 75): a step of the old song's
/// beat would move it two of its beats at a time, never onto the other
/// half of the old song's beat. Else the old song's beat at its speed.
fn in_step(inn: &Analysis, t: &Timing) -> f64 {
    let step = t.beat * t.speed;
    let own = steady_part(inn, t.in_from.max(0.0), t.in_from.max(0.0) + t.length).map(|g| g.beat);
    own.filter(|&own| step / own > 1.5).unwrap_or(step)
}

/// `shift` to the nearest whole `step`, or as it is with no step.
pub fn snap(shift: f64, step: f64) -> f64 {
    if step > 0.0 { (shift / step).round() * step } else { shift }
}

/// Why two songs cannot be beat matched, for the warning on their tempos.
/// None when they can.
pub fn why_unmatched(
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    bars: u32,
) -> Option<String> {
    why_unmatched_riding(out, out_length, inn, seconds, bars, false)
}

/// `why_unmatched`, for a transition that may `ride` the tempo, which
/// matches songs further apart.
pub fn why_unmatched_riding(
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    bars: u32,
    ride: bool,
) -> Option<String> {
    let (Some(a), Some(b)) = (out, inn) else {
        return Some("Beat matching waits until both songs are analyzed".into());
    };
    let why = match unmatched(&read_as(TIMING, a), out_length, &read_as(TIMING, b), seconds, bars, most_stretch(ride))? {
        Unmatched::NoBeat => "neither keeps a steady beat where they meet".to_string(),
        Unmatched::TempoApart(speed) => {
            format!("their tempos where they meet are {:.0}% apart", (speed - 1.0).abs() * 100.0)
        }
        Unmatched::BeatEndsEarly => "the first song's beat stops well before it ends".to_string(),
        Unmatched::BeatStartsLate => "the second song's beat starts too late".to_string(),
    };
    Some(format!("Beat matching not possible: {why}"))
}

/// Why songs already read by the newest way (`read_as`) cannot be beat
/// matched. The timing's first step settles that wherever it succeeds: all
/// the steps after it only move the mix.
fn unmatched(out: &Analysis, out_length: f64, inn: &Analysis, seconds: f64, bars: u32, stretch: f64) -> Option<Unmatched> {
    if timing_v1(out, out_length, inn, seconds, bars, stretch).is_ok() {
        return None;
    }
    chosen(TIMING, out, out_length, inn, seconds, bars, None, stretch).err()
}

/// A song read once for checking it against many others: reading its beats
/// takes longer than each check.
pub struct Ready(Analysis);

impl Ready {
    pub fn new(a: &Analysis) -> Self {
        Self(read_as(TIMING, a).into_owned())
    }

    /// Whether Auto beat matches this song into `next` in mix mode.
    pub fn matches(&self, next: &Self) -> bool {
        unmatched(&self.0, self.0.length as f64, &next.0, MIX_MODE_SECONDS, 0, most_stretch(false)).is_none()
    }
}

// -------------------------------------------------------------------- plan

/// How long an effect's tail rings on after the old song stops.
const TAIL: f64 = 4.0;

/// The transition `settings` make from `out`, `out_length` seconds long,
/// into `inn`, about `seconds` long.
///
/// Beat matched when the settings ask and the songs allow: it then starts
/// on a downbeat (`out_at`). Otherwise `out_at` is None, and the player
/// starts it `length` seconds before the old song ends.
pub fn plan(
    settings: Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
) -> Transition {
    plan_with(settings, out, out_length, inn, seconds, None)
}

/// `plan`, keeping the songs' `voices` from singing over each other where
/// the mix is found rather than moved by hand.
pub fn plan_with(
    settings: Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    voices: Option<&Voices>,
) -> Transition {
    let matched = match (out, inn) {
        (Some(a), Some(b)) => matched(&settings, a, out_length, b, seconds, voices),
        _ => None,
    };
    // A cut swaps in an instant: on the downbeat where a blend would have
    // finished, so the new song's first downbeat lands on the old song's.
    let cut = settings.volume == Volume::Cut;
    // Not beat matched: the new song starts where its music does, after any
    // silence, and the old one is left before a slow fade or silent end.
    let unmatched_in = || inn.map_or(0.0, |a| structure::edges(a).start) + settings.in_shift.max(0.0);
    let (mut out_at, in_from, length, beat) = match matched {
        // A looped end cuts where its loop would have turned, while the
        // song still plays.
        Some(t) if cut => (Some(t.out_at + t.out_loop.unwrap_or(t.length)), t.in_from, CUT, t.beat),
        Some(t) => (Some(t.out_at), t.in_from, t.length, t.beat),
        None if cut => (unmatched_out_at(out, out_length, CUT), unmatched_in(), CUT, 0.5),
        None => {
            // Bars at the old song's own tempo, or at 120 bpm before it is
            // analyzed.
            let length = match settings.bars {
                // In a mix Auto is the same number of bars as when matched.
                // Outside one, a crossfade lasts as long as its setting says.
                0 if !settings.beatmatch => seconds.max(0.5),
                0 => 4.0 * AUTO_BARS as f64 * out.map_or(0.5, Analysis::beat),
                bars => 4.0 * bars as f64 * out.map_or(0.5, Analysis::beat),
            };
            (unmatched_out_at(out, out_length, length), unmatched_in(), length, length / 16.0)
        }
    };
    // Moved by hand, not beat matched: by as much as dragged, and the old
    // song must last through the mix.
    if matched.is_none() && settings.out_shift != 0.0 {
        let latest = (out_length - length).max(0.0);
        out_at = Some((out_at.unwrap_or(latest) + settings.out_shift).clamp(0.0, latest));
    }
    let mut lanes = Vec::new();
    lanes.extend(volume_lanes(settings.volume, length));
    lanes.extend(eq_lanes(settings.eq, length, beat));
    lanes.extend(filter_lanes(settings.filter, length));
    let effect = effect_lanes(settings.effect, length, beat, &mut lanes);
    let mut key_lock = false;
    // A loop chosen in the settings, or one the timing found for a short
    // outro.
    let out_loop = match settings.looping {
        Looping::Beats(n) if !cut => Some(n as f64 * beat),
        Looping::Roll if !cut => Some(roll_beats(length / beat) * beat),
        _ if !cut => matched.and_then(|t| t.out_loop),
        _ => None,
    };
    let loop_roll = settings.looping == Looping::Roll && out_loop.is_some();
    // Further apart than a plain match stretches: the tempo ridden. Both
    // songs change speed together, so their beats stay lined up all the
    // way, from the old song's tempo at the start (the new one sped up or
    // slowed to it, while it is still quiet) to the new song's own at the
    // end (the old one at it, by then fading out). Not over a loop, whose
    // length is in the old song's seconds.
    let ride = matched.filter(|t| settings.ride && !cut && out_loop.is_none() && (t.speed - 1.0).abs() > MOST_STRETCH);
    let mut vocals = settings.vocals.map(|at| at * length);
    let mut length = length;
    if let Some(t) = ride {
        let end = 1.0 / t.speed;
        // The old song plays its bars faster or slower on the way, so the
        // mix takes as long as its bars do at the average speed, and still
        // ends on the downbeat it was planned to.
        let real = 2.0 * length / (1.0 + end);
        // By way 16 the speed eases in and out, both songs by the same
        // curve so their beats stay together: a straight ramp starts and
        // stops with a kink that is heard as a wobble.
        let smooth = settings.anchor() >= 16;
        let curve = if smooth { Curve::Smooth } else { Curve::Linear };
        // The mix's points stay on the old song's bars, so the bass swap and
        // the crossfade's middle are on its musical middle, the centre line
        // the editor draws.
        let on_bars = |at: f64| if smooth { ridden_eased(at, length, real, end) } else { ridden(at, length, real, end) };
        for key in lanes.iter_mut().flat_map(|lane| &mut lane.keys) {
            key.at = on_bars(key.at);
        }
        vocals = vocals.map(on_bars);
        lanes.push(Lane::new(Side::Out, Param::Speed, &[(0.0, 1.0, Curve::Linear), (real, end as f32, curve)]));
        lanes.push(Lane::new(Side::In, Param::Speed, &[(0.0, t.speed as f32, Curve::Linear), (real, 1.0, curve)]));
        // So far from their own tempos, both keep their pitch.
        key_lock = true;
        length = real;
    } else if let Some(t) = matched {
        if (t.speed - 1.0).abs() > 0.001 {
            // Back to its own tempo over two bars once the old song is gone.
            let settle = length + 8.0 * t.beat;
            lanes.push(Lane::new(
                Side::In,
                Param::Speed,
                &[(0.0, t.speed as f32, Curve::Linear), (length, t.speed as f32, Curve::Linear), (settle, 1.0, Curve::Smooth)],
            ));
            key_lock = settings.key_lock;
        }
    }
    // A loop repeats what it first played, so its singing goes at once.
    if out_loop.is_some() {
        vocals.out_until = vocals.out_until.map(|_| 0.0);
    }
    Transition { out_at, in_from, length, lanes, effect, out_loop, loop_roll, key_lock, vocals }
}

/// When, in a ridden mix `real` seconds long, the old song reaches `at`
/// seconds of what would have been a `nominal` mix at its own speed, its
/// speed going evenly from 1 to `end`. It has played `t + (end - 1) t² / 2
/// real` seconds of itself by `t`; this solves that for `t`. Past the mix,
/// as an echo's tail, seconds are seconds.
fn ridden(at: f64, nominal: f64, real: f64, end: f64) -> f64 {
    if at <= 0.0 {
        return at;
    }
    if at >= nominal {
        return real + (at - nominal);
    }
    let a = (end - 1.0) / (2.0 * real);
    if a.abs() < 1e-12 {
        return at;
    }
    (-1.0 + (1.0 + 4.0 * a * at).sqrt()) / (2.0 * a)
}

/// `ridden` for a speed that eases from 1 to `end` as a smooth step rather
/// than a straight line: the old song has played `t + (end - 1) real (x³ -
/// x⁴/2)` seconds of itself by `t`, `x = t / real`, which only grows, so the
/// `t` it reaches `at` by is found by halving.
fn ridden_eased(at: f64, nominal: f64, real: f64, end: f64) -> f64 {
    if at <= 0.0 {
        return at;
    }
    if at >= nominal {
        return real + (at - nominal);
    }
    let played = |t: f64| {
        let x = t / real;
        t + (end - 1.0) * real * (x * x * x - x * x * x * x / 2.0)
    };
    let (mut low, mut high) = (0.0, real);
    for _ in 0..48 {
        let middle = (low + high) / 2.0;
        if played(middle) < at { low = middle } else { high = middle }
    }
    (low + high) / 2.0
}

/// Where a mix `length` seconds long starts in a song that is not beat
/// matched, when the song fades out slowly or goes quiet before its end:
/// so it finishes about where the fade begins, on a section start if one
/// is near. None leaves it to start `length` before the end.
fn unmatched_out_at(out: Option<&Analysis>, out_length: f64, length: f64) -> Option<f64> {
    let out = out?;
    let room = out_length.min(out.length as f64);
    let tail = structure::edges(out).tail.filter(|&t| t > room * 0.5)?;
    let latest = (out_length - length).max(0.0);
    let mut end = tail + length * 0.25;
    if let Some(section) = structure::last_boundary(out, (end - 20.0).max(room * 0.5), end, SECTION_FIRM) {
        end = section;
    }
    let at = (end - length).min(latest);
    (at > room * 0.25 && at < latest - 1.0).then_some(at)
}

/// Whether saved mixes play: a copy started with `TONEARM_HEAR_AUTO` set
/// plays Auto's for every pair, to hear it against the saved ones.
pub fn saved_mixes_play() -> bool {
    std::env::var_os("TONEARM_HEAR_AUTO").is_none()
}

/// Chooses the saved setting (the listener's, else the correction
/// library's), or Auto's pick when none was saved.
pub fn settings_between(
    from: &str,
    to: &str,
    mix_mode: bool,
    out: Option<&Analysis>,
    inn: Option<&Analysis>,
    override_settings: Option<Settings>,
) -> Settings {
    override_settings
        .or_else(|| crate::library::played_mix(from, to).filter(|_| saved_mixes_play()))
        .unwrap_or_else(|| Settings::auto(out, inn, mix_mode))
}

/// Chooses and plans the transition between two songs. An explicit setting
/// (for example one being previewed) takes precedence over a saved setting;
/// otherwise Auto uses the songs' analyses and whether this is a mixed playlist.
pub fn plan_between(
    from: &str,
    to: &str,
    mix_mode: bool,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    override_settings: Option<Settings>,
) -> (Settings, Transition) {
    let settings = settings_between(from, to, mix_mode, out, inn, override_settings);
    let plan = plan(settings, out, out_length, inn, seconds);
    (settings, plan)
}

/// What Auto offers for a pair, kept with a fix or a rating as a lesson
/// (docs/automix-plan.md, step 3): each length it weighed, with the measures
/// it chose by, and the mix it plays. Null without both analyses.
pub fn offer(from: &str, to: &str, seconds: f64) -> serde_json::Value {
    use serde_json::json;
    let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
        return serde_json::Value::Null;
    };
    let voices = Voices::of(from, to);
    let auto = Settings::auto(Some(&a), Some(&b), true);
    let plan = plan_with(auto, Some(&a), a.length as f64, Some(&b), seconds, Some(&voices));
    let (ra, rb) = (read_as(TIMING, &a), read_as(TIMING, &b));
    let stretch = most_stretch(auto.ride);
    let weighed: Vec<_> = AUTO_LENGTHS
        .into_iter()
        .chain([AUTO_BARS])
        .filter_map(|n| {
            let t = timing_at(TIMING, &ra, a.length as f64, &rb, seconds, n, Some(&voices), stretch).ok()?;
            Some(json!({
                "bars": n,
                "out_at": t.out_at,
                "in_from": t.in_from,
                "length": t.length,
                "speed": t.speed,
                "loop": t.out_loop.is_some(),
                "sung_seconds": voices.clash(&t) * t.length,
                "sung_over": sung_over(&voices, &t, TIMING),
            }))
        })
        .collect();
    json!({
        "timing": TIMING,
        "versions": [crate::library::analysis_version(from), crate::library::analysis_version(to)],
        "out_length": a.length,
        "beats": [a.beat(), b.beat()],
        "voices_known": voices.known(),
        "bass_entry": bass_entry(&rb),
        "weighed": weighed,
        "played": {
            "out_at": plan.out_at.unwrap_or(a.length as f64 - plan.length),
            "in_from": plan.in_from,
            "length": plan.length,
        },
    })
}

/// A lane for one song, from (seconds, value, curve) keys.
fn lane(side: Side, param: Param, keys: &[(f64, f32, Curve)]) -> Lane {
    Lane::new(side, param, keys)
}

fn volume_lanes(style: Volume, length: f64) -> [Lane; 2] {
    use Curve::*;
    let l = length;
    let half = l / 2.0;
    // A swap this quick does not click.
    let snap = CUT.min(l / 4.0);
    let (out, inn): (Vec<(f64, f32, Curve)>, Vec<(f64, f32, Curve)>) = match style {
        Volume::Smooth => (vec![(0.0, 1.0, Linear), (l, 0.0, EaseIn)], vec![(0.0, 0.0, Linear), (l, 1.0, EaseOut)]),
        Volume::Overlap => (
            vec![(0.0, 1.0, Linear), (l - snap, 1.0, Linear), (l, 0.0, Linear)],
            vec![(0.0, 1.0, Linear)],
        ),
        Volume::FadeInFadeOut => (
            vec![(0.0, 1.0, Linear), (l / 3.0, 1.0, Linear), (l, 0.0, EaseIn)],
            vec![(0.0, 0.0, Linear), (l * 2.0 / 3.0, 1.0, EaseOut)],
        ),
        Volume::CutInFadeOut => (vec![(0.0, 1.0, Linear), (l, 0.0, EaseIn)], vec![(0.0, 1.0, Linear)]),
        Volume::FadeInCutOut => (
            vec![(0.0, 1.0, Linear), (l - snap, 1.0, Linear), (l, 0.0, Linear)],
            vec![(0.0, 0.0, Linear), (l, 1.0, EaseOut)],
        ),
        Volume::CenterCut => (
            vec![(0.0, 1.0, Linear), (half, 1.0, Linear), (half + snap, 0.0, Linear)],
            vec![(0.0, 0.0, Linear), (half, 0.0, Linear), (half + snap, 1.0, Linear)],
        ),
        Volume::Crossfade => (vec![(0.0, 1.0, Linear), (l, 0.0, Linear)], vec![(0.0, 0.0, Linear), (l, 1.0, Linear)]),
        Volume::FadeInFastOut => (
            vec![(0.0, 1.0, Linear), (l * 0.75, 1.0, Linear), (l, 0.0, EaseIn)],
            vec![(0.0, 0.0, Linear), (l, 1.0, EaseOut)],
        ),
        Volume::Cut => (vec![(0.0, 1.0, Linear), (l, 0.0, Linear)], vec![(0.0, 0.0, Linear), (l, 1.0, Linear)]),
    };
    [lane(Side::Out, Param::Volume, &out), lane(Side::In, Param::Volume, &inn)]
}

/// The bass of the two songs trades places at `at`, over `swap` seconds.
fn bass_swap_at(at: f64, swap: f64) -> [Lane; 2] {
    use Curve::*;
    [
        lane(Side::Out, Param::Bass, &[(0.0, 1.0, Linear), (at, 1.0, Linear), (at + swap, 0.0, Smooth)]),
        lane(Side::In, Param::Bass, &[(0.0, 0.0, Linear), (at, 0.0, Linear), (at + swap, 1.0, Smooth)]),
    ]
}

/// How far the song coming in has its treble down until the bass swap:
/// 8 dB, so its hats and vocals sit under the old song's rather than
/// fighting them, then open up as it takes over.
const TREBLE_DIP: f32 = 0.398;

/// The bass of the two songs trades places in the middle, over one bar,
/// as a DJ turns two knobs across a bar. The song coming in has its
/// treble dipped until then, and it opens up over the same bar.
fn bass_swap(length: f64, beat: f64) -> Vec<Lane> {
    use Curve::*;
    let swap = (4.0 * beat).min(length / 4.0);
    let at = length / 2.0 - swap / 2.0;
    let mut lanes = bass_swap_at(at, swap).to_vec();
    lanes.push(lane(
        Side::In,
        Param::Treble,
        &[(0.0, TREBLE_DIP, Linear), (at, TREBLE_DIP, Linear), (at + swap, 1.0, Smooth)],
    ));
    lanes
}

fn eq_lanes(style: Eq, length: f64, beat: f64) -> Vec<Lane> {
    use Curve::*;
    let l = length;
    let swap = beat.min(l / 4.0);
    match style {
        Eq::None => Vec::new(),
        Eq::BassSwap => bass_swap(l, beat),
        Eq::StartBassSwap => bass_swap_at(0.0, swap).to_vec(),
        Eq::EndBassSwap => bass_swap_at(l - swap, swap).to_vec(),
        Eq::ThreeBand => {
            // Each band changes over in its own third: highs, mids, bass.
            let third = l / 3.0;
            let mut lanes = Vec::new();
            for (n, param) in [Param::Treble, Param::Mid, Param::Bass].into_iter().enumerate() {
                let (from, to) = (third * n as f64, third * (n + 1) as f64);
                lanes.push(lane(Side::Out, param, &[(0.0, 1.0, Linear), (from, 1.0, Linear), (to, 0.0, Smooth)]));
                lanes.push(lane(Side::In, param, &[(0.0, 0.0, Linear), (from, 0.0, Linear), (to, 1.0, Smooth)]));
            }
            lanes
        }
        Eq::QuickBassCut => {
            let bar = (4.0 * beat).min(l / 2.0);
            let (gone, back) = (l / 2.0 - bar / 2.0, l / 2.0 + bar / 2.0);
            vec![
                lane(Side::Out, Param::Bass, &[(0.0, 1.0, Linear), (gone, 1.0, Linear), (gone + CUT, 0.0, Linear)]),
                lane(Side::In, Param::Bass, &[(0.0, 0.0, Linear), (back, 0.0, Linear), (back + CUT, 1.0, Linear)]),
            ]
        }
        Eq::LongBassCut => vec![
            lane(Side::Out, Param::Bass, &[(0.0, 1.0, Linear), (swap, 0.0, Smooth)]),
            lane(Side::In, Param::Bass, &[(0.0, 0.0, Linear), (l - swap, 0.0, Linear), (l, 1.0, Smooth)]),
        ],
        Eq::StartFadeOut => vec![lane(Side::Out, Param::Bass, &[(0.0, 1.0, Linear), (l / 2.0, 0.0, Smooth)])],
        Eq::BassFadeOut => vec![lane(Side::Out, Param::Bass, &[(0.0, 1.0, Linear), (l, 0.0, Smooth)])],
    }
}

/// The filters' cutoffs where they do nothing (open) and where they take the
/// most from a song (closed). The editor draws a filter's line from them.
pub(crate) const LOW_PASS_OPEN: f32 = 20_000.0;
pub(crate) const LOW_PASS_CLOSED: f32 = 300.0;
pub(crate) const HIGH_PASS_OPEN: f32 = 20.0;
pub(crate) const HIGH_PASS_CLOSED: f32 = 2000.0;

/// A cutoff moving from `from` Hz to `to` Hz between `start` and `end`
/// seconds, held before and after. It moves by equal steps in pitch, which
/// is how a sweep is heard to move evenly, and so is a straight line in the
/// editor.
fn sweep(side: Side, param: Param, start: f64, end: f64, from: f32, to: f32) -> Lane {
    const STEPS: usize = 8;
    let mut keys = vec![(0.0, from, Curve::Linear)];
    if start > 0.0 {
        keys.push((start, from, Curve::Linear));
    }
    for step in 1..=STEPS {
        let along = step as f32 / STEPS as f32;
        keys.push((start + (end - start) * along as f64, from * (to / from).powf(along), Curve::Linear));
    }
    lane(side, param, &keys)
}

/// Each song's filter takes its own half of the mix: the song coming in
/// opens up over the first half, and the song going out closes over the
/// second, so both are untouched at the middle.
fn filter_lanes(style: Filter, length: f64) -> Vec<Lane> {
    use Curve::*;
    let (l, half) = (length, length / 2.0);
    let low_out = || sweep(Side::Out, Param::LowPass, half, l, LOW_PASS_OPEN, LOW_PASS_CLOSED);
    let low_in = || sweep(Side::In, Param::LowPass, 0.0, half, LOW_PASS_CLOSED, LOW_PASS_OPEN);
    let high_out = || sweep(Side::Out, Param::HighPass, half, l, HIGH_PASS_OPEN, HIGH_PASS_CLOSED);
    let high_in = || sweep(Side::In, Param::HighPass, 0.0, half, HIGH_PASS_CLOSED, HIGH_PASS_OPEN);
    match style {
        Filter::None => Vec::new(),
        Filter::LowOut => vec![low_out()],
        Filter::LowIn => vec![low_in()],
        Filter::LowInLowOut => vec![low_in(), low_out()],
        Filter::LowInHighOut => vec![low_in(), high_out()],
        Filter::HighOut => vec![high_out()],
        Filter::HighIn => vec![high_in()],
        Filter::HighInHighOut => vec![high_in(), high_out()],
        Filter::HighInLowOut => vec![high_in(), low_out()],
        // Half as far as a high pass out goes, by pitch.
        Filter::HighHalfOut => {
            let midway = (HIGH_PASS_OPEN * HIGH_PASS_CLOSED).sqrt();
            vec![sweep(Side::Out, Param::HighPass, half, l, HIGH_PASS_OPEN, midway)]
        }
        Filter::NoiseOutEnd => vec![lane(
            Side::Out,
            Param::Noise,
            &[(0.0, 0.0, Linear), (l / 2.0, 0.0, Linear), (l, 1.0, EaseIn)],
        )],
    }
}

/// The lanes that feed the old song into an effect and bring the effect
/// back, and the effect itself.
fn effect_lanes(style: Fx, length: f64, beat: f64, lanes: &mut Vec<Lane>) -> Option<Effect> {
    use Curve::*;
    let l = length;
    let (kind, ending, center) = match style {
        Fx::None => return None,
        Fx::ReverbOutCenter => (EffectKind::Reverb, Ending::Out, true),
        Fx::ReverbCutEnd => (EffectKind::Reverb, Ending::Cut, false),
        Fx::ReverbOutEnd => (EffectKind::Reverb, Ending::Out, false),
        Fx::Delay(f, e) => (EffectKind::PingPong(f.beats() * beat), e, false),
        Fx::Echo(f, e) => (EffectKind::Echo(f.beats() * beat), e, false),
    };
    if center {
        // Builds to the middle, stops taking the song, and fades by the end.
        let half = l / 2.0;
        lanes.push(lane(Side::Out, Param::Send, &[(0.0, 0.0, Linear), (half, 1.0, EaseIn), (half + CUT, 0.0, Linear)]));
        lanes.push(lane(Side::Out, Param::Wet, &[(0.0, 1.0, Linear), (half, 1.0, Linear), (l, 0.0, Smooth)]));
        return Some(Effect { kind });
    }
    match ending {
        // Takes the end of the song, and rings on after it.
        Ending::Cut => {
            lanes.push(lane(Side::Out, Param::Send, &[(0.0, 0.0, Linear), (l / 2.0, 0.0, Linear), (l, 1.0, EaseIn)]));
            lanes.push(lane(Side::Out, Param::Wet, &[(0.0, 1.0, Linear), (l + TAIL, 1.0, Linear), (l + TAIL + 0.5, 0.0, Smooth)]));
        }
        // Takes more of the song as it goes, and fades soon after it.
        Ending::Out => {
            lanes.push(lane(Side::Out, Param::Send, &[(0.0, 0.0, Linear), (l, 1.0, EaseIn)]));
            lanes.push(lane(Side::Out, Param::Wet, &[(0.0, 1.0, Linear), (l, 1.0, Linear), (l + TAIL / 2.0, 0.0, Smooth)]));
        }
    }
    Some(Effect { kind })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop roll starts from a bigger loop in a longer mix.
    #[test]
    fn a_loop_roll_starts_from_a_quarter_of_the_mix() {
        let starts: Vec<f64> = [2.0, 4.0, 8.0, 16.0, 24.0, 32.0, 64.0, 200.0].map(roll_beats).to_vec();
        assert_eq!(starts, [1.0, 1.0, 2.0, 4.0, 4.0, 8.0, 16.0, 16.0]);
    }

    /// Each song's filter takes its own half of the mix, so both are untouched
    /// at the middle, and a sweep moves evenly in pitch.
    #[test]
    fn each_songs_filter_takes_its_own_half_of_the_mix() {
        let at = |lanes: &[Lane], side, param, t| lanes.iter().find(|l| l.side == side && l.param == param).and_then(|l| l.value(t)).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() <= b * 1e-3;
        let lanes = filter_lanes(Filter::LowInLowOut, 16.0);
        // Coming in: closed at the start, open by the middle, and so after.
        assert!(near(at(&lanes, Side::In, Param::LowPass, 0.0), LOW_PASS_CLOSED));
        assert!(near(at(&lanes, Side::In, Param::LowPass, 8.0), LOW_PASS_OPEN));
        assert!(near(at(&lanes, Side::In, Param::LowPass, 16.0), LOW_PASS_OPEN));
        // Going out: open until the middle, closed at the end.
        assert!(near(at(&lanes, Side::Out, Param::LowPass, 0.0), LOW_PASS_OPEN));
        assert!(near(at(&lanes, Side::Out, Param::LowPass, 8.0), LOW_PASS_OPEN));
        assert!(near(at(&lanes, Side::Out, Param::LowPass, 16.0), LOW_PASS_CLOSED));
        // A quarter of the way through its half it has gone a quarter of the
        // way in pitch, not in Hz.
        let quarter = (LOW_PASS_OPEN * (LOW_PASS_CLOSED / LOW_PASS_OPEN).powf(0.25)).max(0.0);
        assert!(near(at(&lanes, Side::Out, Param::LowPass, 10.0), quarter));
        // Half out goes half as far, by pitch.
        let half = filter_lanes(Filter::HighHalfOut, 16.0);
        assert!(near(at(&half, Side::Out, Param::HighPass, 8.0), HIGH_PASS_OPEN));
        assert!(near(at(&half, Side::Out, Param::HighPass, 16.0), (HIGH_PASS_OPEN * HIGH_PASS_CLOSED).sqrt()));
        // High pass in starts closed and is open by the middle.
        let high_in = filter_lanes(Filter::HighIn, 16.0);
        assert!(near(at(&high_in, Side::In, Param::HighPass, 0.0), HIGH_PASS_CLOSED));
        assert!(near(at(&high_in, Side::In, Param::HighPass, 8.0), HIGH_PASS_OPEN));
    }

    fn song(beats: Vec<f32>, bpm: f32, grid_start: f32, length: f32) -> Analysis {
        Analysis {
            length,
            bpm,
            bpm_confidence: 0.9,
            grid_start,
            beats,
            downbeats: Vec::new(),
            key: None,
            key_confidence: 0.0,
            waveform: Vec::new(),
        }
    }

    fn steady(bpm: f32, grid_start: f32, length: f32) -> Analysis {
        let beat = 60.0 / bpm;
        let beats = (0..).map(|n| grid_start + n as f32 * beat).take_while(|&t| t < length - 10.0).collect();
        song(beats, bpm, grid_start, length)
    }

    /// Two songs of one tempo on paper whose tracked beats differ by half a
    /// percent: by way 17 the new song's speed follows the beats, so they
    /// stay together to the end of a 16 bar mix, not a tenth of a second apart.
    #[test]
    fn the_speed_follows_the_tracked_beats_through_the_mix() {
        let (out, mut inn) = (steady(120.0, 0.0, 300.0), steady(120.0, 0.0, 300.0));
        inn.beats = (0..600).map(|n| n as f32 * 0.5025).collect();
        let t = Timing { out_at: 100.0, in_from: 100.0 * 0.5025 / 0.5, length: 32.0, speed: 1.0, beat: 0.5, out_loop: None };
        let speed = fitted_speed(&out, &inn, &t).unwrap();
        assert!((speed - 1.005).abs() < 1e-4, "{speed}");
        // Its last beat meets the old song's, not a tenth of a second off.
        let end = t.in_from + t.length * speed;
        let nearest = inn.beats.iter().map(|&b| (b as f64 - end).abs()).fold(f64::MAX, f64::min);
        assert!(nearest < 0.01, "{nearest}");
        assert!(t.length * (speed - t.speed) > 0.1);
        // A mix whose old song loops or whose tempo is ridden has no one speed.
        assert!(fitted_speed(&out, &inn, &Timing { out_loop: Some(2.0), ..t }).is_none());
        assert!(fitted_speed(&out, &inn, &Timing { speed: 1.1, ..t }).is_none());
        // Nor does one with too few beats to fit.
        assert!(fitted_speed(&out, &inn, &Timing { length: 4.0, ..t }).is_none());
    }

    /// Songs 13% apart in tempo, whose mix must ride it: by way 14 it is 8
    /// bars, not 16, and no earlier in the old song than the 8 bar one.
    #[test]
    fn a_ridden_mix_is_short_and_late() {
        let (out, inn) = (steady(145.0, 0.0, 300.0), steady(128.0, 0.0, 300.0));
        let found = |way| timing_as(way, &out, 300.0, &inn, 8.0, 0, None, RIDE_STRETCH).unwrap();
        let bars = |t: Timing| (t.length / (4.0 * t.beat)).round() as u32;
        let (old, new) = (found(13), found(14));
        assert!(tempo_ridden(&new));
        assert_eq!(bars(old), 16);
        assert_eq!(bars(new), 8);
        assert!(new.out_at + new.length >= old.out_at + old.length);
    }

    /// `steady`, with its loudness at each time `level(t)`, so its parts
    /// and the start of its music are found as a real song's.
    /// `steady`, with its bass at `low(t)` and the rest of it full.
    fn bass_steady(bpm: f32, length: f32, low: impl Fn(f64) -> f32) -> Analysis {
        let mut a = steady(bpm, 0.0, length);
        let frames = (length as f64 * 43.0) as usize;
        a.waveform = (0..frames)
            .flat_map(|f| [(low(f as f64 / 43.0).clamp(0.0, 1.0) * 255.0) as u8, 160, 160])
            .collect();
        a
    }

    /// `steady` at 120 BPM, with a kick on every beat from `kick` seconds
    /// and only a bass that wanders before it, timed point by point as
    /// the analysis times its waveform.
    fn kick_from(kick: f64, length: f32) -> Analysis {
        kick_late(kick, 0.0, length)
    }

    /// `kick_from`, with the kick `late` seconds after each tracked beat.
    fn kick_late(kick: f64, late: f64, length: f32) -> Analysis {
        let mut a = steady(120.0, 0.0, length);
        let points = (length as f64 * 11_025.0 / 256.0) as usize;
        a.waveform = (0..points)
            .flat_map(|p| {
                let t = (p as f64 * 256.0 + 512.0) / 11_025.0 + 0.0245;
                let wander = 90 + (p * 7919 % 97) as u8;
                let low = if t >= kick && ((t - late).rem_euclid(0.5)) < 0.03 { 240 } else if t >= kick { 60 } else { wander };
                [low, 160, 160]
            })
            .collect();
        a
    }

    #[test]
    fn a_new_song_tracked_off_its_kick_is_lined_up_by_its_hits() {
        let t = Timing { out_at: 100.0, in_from: 40.0, length: 8.0, speed: 1.0, beat: 0.5, out_loop: None };
        let on = kick_from(0.0, 200.0);
        // The new song's kick 0.12 s after its tracked beats: it starts
        // that much further in, so its kick meets the old song's.
        let moved = on_the_kicks(&on, &kick_late(0.0, 0.12, 200.0), t);
        assert!((moved.in_from - 40.12).abs() < 0.02, "{}", moved.in_from);
        // The old song's late instead: the new song meets it as late.
        let moved = on_the_kicks(&kick_late(0.0, 0.12, 200.0), &on, t);
        assert!((moved.in_from - 39.88).abs() < 0.02, "{}", moved.in_from);
        // Half a beat apart could as well be a bass line on the off-beat:
        // left. As is a mix already on, or without waveforms.
        assert_eq!(on_the_kicks(&on, &kick_late(0.0, 0.25, 200.0), t).in_from, 40.0);
        assert_eq!(on_the_kicks(&on, &on, t).in_from, 40.0);
        assert_eq!(on_the_kicks(&steady(120.0, 0.0, 200.0), &steady(120.0, 0.0, 200.0), t).in_from, 40.0);
    }

    #[test]
    fn a_few_seconds_of_two_voices_dont_cut_a_mix_short() {
        // The old song sings all through a 12 s mix, the new one 3 s of it.
        let t = Timing { out_at: 100.0, in_from: 20.0, length: 12.0, speed: 1.0, beat: 0.5, out_loop: None };
        let voices = Voices { out: Some(std::sync::Arc::new(vec![(90.0, 130.0)])), inn: Some(std::sync::Arc::new(vec![(29.0, 32.0)])) };
        assert!(sung_over(&voices, &t, 9), "a quarter of the mix is too much by way 9");
        assert!(!sung_over(&voices, &t, 10), "three seconds pass by way 10");
        let long = Timing { length: 24.0, ..t };
        let sung_long = Voices { inn: Some(std::sync::Arc::new(vec![(26.0, 32.0)])), ..voices };
        assert!(sung_over(&sung_long, &long, 10), "six seconds don't");
    }

    /// A steady 120 bpm song whose bass hits `bass_late` and snare
    /// `snare_late` seconds after each tracked beat.
    fn drums(bass_late: f64, snare_late: f64) -> Analysis {
        let mut a = steady(120.0, 0.0, 200.0);
        let points = (200.0 * 11_025.0 / 256.0) as usize;
        let hit = |t: f64, late: f64| if (t - late).rem_euclid(0.5) < 0.03 { 240 } else { 60 };
        a.waveform = (0..points)
            .flat_map(|p| {
                let t = (p as f64 * 256.0 + 512.0) / 11_025.0 + 0.0245;
                [hit(t, bass_late), hit(t, snare_late), 160]
            })
            .collect();
        a
    }

    /// Two songs whose drums keep one tempo all through, the new one's beats
    /// tracked later and later over the second half of the mix alone: by way
    /// 17 its speed follows them and the drums slide apart.
    #[test]
    fn beats_tracked_raggedly_in_the_mix_do_not_tilt_its_speed() {
        let (out, mut inn) = (drums(0.0, 0.0), drums(0.0, 0.0));
        for b in inn.beats.iter_mut().filter(|b| (36.0..44.0).contains(*b)) {
            *b += (*b - 36.0) * 0.008;
        }
        let t = Timing { out_at: 100.0, in_from: 28.0, length: 16.0, speed: 1.0, beat: 0.5, out_loop: None };
        let (by_17, by_18) = (at_speed(17, &out, &inn, t), at_speed(18, &out, &inn, t));
        assert!((by_17.speed - 1.0).abs() > 0.002, "{}", by_17.speed);
        assert!((by_18.speed - 1.0).abs() < 0.0005, "{}", by_18.speed);
        // A mix saved with the tilted speed takes the held one, starting where
        // it was set; one saved since keeps what it has.
        let saved = |timing| Settings { timing, fixed: Some(Fixed::of(by_17)), ..Settings::preset(Preset::Blend) };
        let plays = |timing| matched(&saved(timing), &out, 200.0, &inn, 8.0, None).unwrap();
        assert_eq!(plays(17), by_18);
        assert_eq!(plays(18), by_17);
        // Without drums to tell by, it stays as fitted.
        inn.waveform.clear();
        assert_eq!(at_speed(18, &out, &inn, t).speed, by_17.speed);
    }

    #[test]
    fn an_off_beat_bass_line_over_drums_that_meet_is_no_clash() {
        let t = Timing { out_at: 90.0, in_from: 13.0, length: 16.0, speed: 1.0, beat: 0.5, out_loop: None };
        // The old song's bass half a beat off, its snare on the beat: the
        // drums meet, so the mix keeps its length.
        assert!(!kicks_clash(&drums(0.25, 0.0), &drums(0.0, 0.0), &t));
        // All of its drums half a beat off: they don't.
        assert!(kicks_clash(&drums(0.25, 0.25), &drums(0.0, 0.0), &t));
    }

    #[test]
    fn a_mix_over_a_beat_tracked_between_the_kicks_is_quick() {
        // A kick a quarter beat after each tracked beat, then on it.
        let t = Timing { out_at: 90.0, in_from: 13.0, length: 16.0, speed: 2.0, beat: 0.5, out_loop: None };
        assert!(off_the_kick(&kick_late(0.0, 0.125, 200.0), &t));
        assert!(!off_the_kick(&kick_from(0.0, 200.0), &t));
        // Halved to 8 seconds, ending where it did.
        let q = quick(t);
        assert_eq!((q.out_at, q.in_from, q.length), (98.0, 13.0, 8.0));
    }

    #[test]
    fn a_mix_of_a_few_seconds_doubles_ending_where_it_did() {
        let t = Timing { out_at: 190.0, in_from: 0.0, length: 6.3, speed: 1.0, beat: 0.39, out_loop: None };
        let g = grown(None, t, TIMING);
        assert_eq!((g.out_at, g.length, g.in_from), (183.7, 12.6, 0.0));
        let long_enough = Timing { length: 7.5, ..t };
        assert_eq!(grown(None, long_enough, TIMING).length, 7.5);
        // Kept short where that keeps two voices apart: the new song sings
        // from its top, and the old one only before the short mix.
        let voices = Voices { out: Some(std::sync::Arc::new(vec![(150.0, 189.0)])), inn: Some(std::sync::Arc::new(vec![(0.0, 60.0)])) };
        assert_eq!(grown(Some(&voices), t, TIMING).length, 6.3);
        // By way 13 kept short where the old song's last line ends just
        // before it, the new song not singing at all; by 12 doubled over it.
        let last_line = Voices { out: Some(std::sync::Arc::new(vec![(150.0, 189.0)])), inn: Some(std::sync::Arc::new(Vec::new())) };
        assert_eq!(grown(Some(&last_line), t, 13).length, 6.3);
        assert_eq!(grown(Some(&last_line), t, 12).length, 12.6);
    }

    #[test]
    fn a_long_mix_starts_once_the_old_song_has_sung_its_last_line() {
        let t = Timing { out_at: 100.0, in_from: 0.0, length: 32.0, speed: 1.0, beat: 0.5, out_loop: None };
        // Sings on into the mix and stops at 125.
        let sung = [(60.0, 125.0)];
        assert_eq!(last_words_end(&sung, &t), Some(125.0));
        // Singing past the mix's end leaves it as it is.
        assert_eq!(last_words_end(&[(60.0, 140.0)], &t), None);
        // None before the mix either.
        assert_eq!(last_words_end(&[(60.0, 90.0)], &t), None);
    }

    #[test]
    fn a_new_songs_bass_drop_is_found_in_the_mixs_first_half() {
        // 120 BPM: a bar is 2 s. The bass drops in at 20 s.
        let inn = bass_steady(120.0, 200.0, |t| if t < 20.0 { 0.2 } else { 0.8 });
        let t = Timing { out_at: 100.0, in_from: 16.0, length: 8.0, speed: 1.0, beat: 0.5, out_loop: None };
        assert_eq!(bass_drop_bar(&inn, &t), Some(2));
        // On the mix's last bar the new song has taken over anyway.
        assert_eq!(bass_drop_bar(&inn, &Timing { in_from: 14.0, ..t }), None);
        // Bass all through: nothing drops in.
        assert_eq!(bass_drop_bar(&inn, &Timing { in_from: 40.0, ..t }), None);
    }

    #[test]
    fn a_new_song_comes_in_where_its_kick_plays() {
        let t = Timing { out_at: 100.0, in_from: 8.0, length: 30.0, speed: 1.0, beat: 0.5, out_loop: None };
        // No kick until 40 s: it comes in a whole number of bars later,
        // where the kick plays under most of the mix.
        let moved = into_the_kick(&kick_from(40.0, 200.0), t);
        assert!(moved.in_from >= 30.0 && moved.in_from <= 42.0, "{}", moved.in_from);
        assert!(((moved.in_from - 8.0) / 2.0 - ((moved.in_from - 8.0) / 2.0).round()).abs() < 0.01, "{}", moved.in_from);
        // A kick from the top keeps it where it was, as does a song with
        // no waveform to tell.
        assert_eq!(into_the_kick(&kick_from(0.0, 200.0), t).in_from, 8.0);
        assert_eq!(into_the_kick(&steady(120.0, 0.0, 200.0), t).in_from, 8.0);
    }

    #[test]
    fn a_bass_after_a_quiet_start_lands_halfway() {
        // 120 BPM: a bar is 2 s. The new song's bass comes in at 20 s.
        let inn = bass_steady(120.0, 200.0, |t| if t < 20.0 { 0.1 } else { 0.7 });
        assert_eq!(bass_entry(&inn), Some(20.0));
        let t = Timing { out_at: 100.0, in_from: 4.0, length: 32.0, speed: 1.0, beat: 0.5, out_loop: None };
        // 16 bars from 4 s has it halfway already; from the top, 5/8 in,
        // it moves to 4 s.
        assert_eq!(bass_halfway(&inn, &t), Some(4.0));
        let t = Timing { in_from: 0.0, ..t };
        assert_eq!(bass_halfway(&inn, &t), Some(4.0));
        // At the end, or before the mix, it is left alone; after it, moved.
        assert_eq!(bass_halfway(&inn, &Timing { in_from: 20.0, length: 8.0, ..t }), None);
        assert_eq!(bass_halfway(&inn, &Timing { in_from: 21.0, length: 8.0, ..t }), None);
        assert_eq!(bass_halfway(&inn, &Timing { in_from: 2.0, length: 8.0, ..t }), Some(16.0));
        // Halfway would be before the song starts.
        assert_eq!(bass_halfway(&inn, &Timing { in_from: 0.0, length: 48.0, ..t }), None);
        // Bass from the start, or quiet for under four bars, has no entry.
        assert_eq!(bass_entry(&bass_steady(120.0, 200.0, |_| 0.7)), None);
        assert_eq!(bass_entry(&bass_steady(120.0, 200.0, |t| if t < 6.0 { 0.1 } else { 0.7 })), None);
        // Mixes ending together: the shorter for such a song, else the longer.
        let long = Timing { out_at: 100.0, in_from: 4.0, length: 32.0, speed: 1.0, beat: 0.5, out_loop: None };
        let short = Timing { out_at: 116.0, length: 16.0, ..long };
        assert_eq!(latest_ending(&[long, short], true).map(|t| t.length), Some(16.0));
        assert_eq!(latest_ending(&[long, short], false).map(|t| t.length), Some(32.0));
        // One finishing later still wins.
        let later = Timing { out_at: 120.0, length: 32.0, ..long };
        assert_eq!(latest_ending(&[later, short], true).map(|t| t.length), Some(32.0));
    }

    #[test]
    fn a_stray_downbeat_at_the_bass_keeps_the_intro_on_its_bars() {
        // 120 BPM: a bar is 2 s, on 0, 2, 4... The tracker found a bar a
        // beat off at 20.5 s, where the bass comes in, and none at 20 or 22.
        let mut inn = bass_steady(120.0, 200.0, |t| if t < 20.0 { 0.1 } else { 0.7 });
        inn.downbeats = (0..95).map(|n| n as f32 * 2.0).filter(|&t| t != 20.0 && t != 22.0).chain([20.5]).collect();
        inn.downbeats.sort_by(f32::total_cmp);
        let entry = bass_entry(&inn).unwrap();
        // 16 s of mix from the top: halfway puts the new song in from 8 s
        // before the bass. That is 12.5 s by the stray bar, the second beat
        // of the intro's bar at 12; on the intro's bars it is 14 s, the first
        // at or after halfway, so the bass is in as the basses swap.
        let t = Timing { out_at: 100.0, in_from: 0.0, length: 16.0, speed: 1.0, beat: 0.5, out_loop: None };
        let from = bass_halfway(&inn, &t).unwrap();
        assert!((from - 14.0).abs() < 0.01, "entry {entry} from {from}");
        assert!(entry - from <= 8.0 + 0.01);
    }

    fn loud_steady(bpm: f32, length: f32, level: impl Fn(f64) -> f32) -> Analysis {
        let mut a = steady(bpm, 0.0, length);
        let frames = (length as f64 * 43.0) as usize;
        a.waveform = (0..frames)
            .flat_map(|f| {
                let l = (level(f as f64 / 43.0).clamp(0.0, 1.0) * 255.0) as u8;
                [l, l, l]
            })
            .collect();
        a
    }

    #[test]
    fn a_new_song_on_its_bars_from_the_top_comes_in_with_its_intro() {
        // 120 bpm, bars of 2 seconds from 0: quiet to 6 seconds, its music
        // from 6, and a louder part from 16.
        let inn = loud_steady(120.0, 120.0, |t| if t < 6.0 { 0.05 } else if t < 16.0 { 0.4 } else { 0.9 });
        // Its music's first bar, a whole number of bars after the top.
        let d = music_downbeat(&inn).unwrap();
        assert!(d > 5.0 && (d / 2.0 - (d / 2.0).round()).abs() < 0.05, "music from {d}");
        // An 8 bar mix (16 seconds) from there ends past the part at 16;
        // from the top it ends as that part begins.
        let t = Timing { out_at: 100.0, in_from: d, length: 16.0, speed: 1.0, beat: 0.5, out_loop: None };
        assert_eq!(intro_top(&inn, &t), Some(0.0));
        // Where a part begins as the mix from the music ends, the music.
        let at = d + 16.0;
        let later = loud_steady(120.0, 120.0, move |t| if t < 6.0 { 0.05 } else if t < at { 0.4 } else { 0.9 });
        assert_eq!(music_downbeat(&later), Some(d));
        assert_eq!(intro_top(&later, &t), None);
    }

    #[test]
    fn auto_takes_a_shorter_mix_that_lets_the_old_song_play_on_later() {
        let at = |out_at: f64, length: f64| Timing { out_at, in_from: 0.0, length, speed: 1.0, beat: 0.6, out_loop: None };
        // 16 bars has to start at 146.7 to fit, finishing at 185.8; 8 bars
        // starts on the last part at 176.1 and finishes at 195.6.
        let (long, short) = (at(146.7, 39.1), at(176.1, 19.5));
        assert_eq!(latest_ending(&[long, short], false), Some(short));
        // Finishing together, the longer.
        let (long, short) = (at(142.6, 38.0), at(161.6, 19.0));
        assert_eq!(latest_ending(&[long, short], false), Some(long));
    }

    fn speed_of(plan: &Transition) -> f64 {
        plan.lanes.iter().find(|l| l.param == Param::Speed).map_or(1.0, |l| l.value(0.0).unwrap() as f64)
    }

    #[test]
    fn a_beat_mix_lands_both_songs_on_the_same_downbeats() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(124.0, 1.1, 180.0));
        let plan = plan(Settings::preset(Preset::Blend), Some(&out), 200.0, Some(&inn), 8.0);
        let beat = 60.0 / 128.0;
        let at = plan.out_at.unwrap();
        let bars = (at - 0.4) / (4.0 * beat);
        // Beats are kept to f32, so lined up to a fraction of a millisecond.
        assert!((bars - bars.round()).abs() < 1e-4);
        assert!(at + plan.length <= *out.beats.last().unwrap() as f64 + beat + 1e-4);
        assert!((plan.length - 64.0 * beat).abs() < 1e-4);
        assert!((plan.in_from - 1.1).abs() < 1e-4);
        let speed = plan.lanes.iter().find(|l| l.param == Param::Speed).unwrap();
        assert!((speed.value(1.0).unwrap() as f64 - 128.0 / 124.0).abs() < 1e-4);
        assert_eq!(speed.value(1000.0), Some(1.0));
    }

    #[test]
    fn both_songs_meet_on_a_group_of_four_bars() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(124.0, 1.1, 180.0));
        let (ob, ib) = (out.beat(), inn.beat());
        // Two bars off on each side, as a section start found by loudness
        // can be: both move onto a group start, counted from the first
        // downbeat.
        let off = Timing {
            out_at: 0.4 + (16.0 * 16.0 + 8.0) * ob,
            in_from: 1.1 + (16.0 + 8.0) * ib,
            length: 32.0 * ob,
            speed: 1.0,
            beat: ob,
            out_loop: None,
        };
        let t = grouped(&out, 200.0, &inn, off, TIMING);
        let groups = |a: f64, from: f64, beat: f64| (a - from) / (GROUP * beat);
        let (o, i) = (groups(t.out_at, 0.4, ob), groups(t.in_from, 1.1, ib));
        assert!((o - o.round()).abs() < 1e-3, "{o}");
        assert!((i - i.round()).abs() < 1e-3, "{i}");
        // And the mix as found starts on one, its end on one too.
        let found = timing_as(TIMING, &out, 200.0, &inn, 8.0, 0, None, MOST_STRETCH).unwrap();
        let o = groups(found.out_at, 0.4, ob);
        let e = groups(found.out_at + found.length, 0.4, ob);
        assert!((o - o.round()).abs() < 1e-3 && (e - e.round()).abs() < 1e-3, "{o} {e}");
    }

    #[test]
    fn a_new_song_twice_as_fast_drags_by_its_own_beat() {
        // 75 into 150: a beat of the old song is two of the new one's, so
        // the new song moves one of its beats, onto the old song's off-beat.
        let (out, inn) = (steady(75.0, 0.0, 200.0), steady(150.0, 0.0, 200.0));
        let blend = Settings::auto(Some(&out), Some(&inn), true);
        let step = drag_step(&blend, Some(&out), 200.0, Some(&inn), 8.0, true);
        assert!((step - 0.4).abs() < 1e-3, "{step}");
        assert!((in_lane_step(&blend, Some(&out), 200.0, Some(&inn), 8.0) - 0.4).abs() < 1e-3);
        assert!((drag_step(&blend, Some(&out), 200.0, Some(&inn), 8.0, false) - 0.8).abs() < 1e-3);
        // Moved one, the mix plays from there, not back on the old beat.
        let plain = plan(blend, Some(&out), 200.0, Some(&inn), 8.0);
        let moved = plan(Settings { in_shift: step, ..blend }, Some(&out), 200.0, Some(&inn), 8.0);
        assert!((moved.in_from - plain.in_from - 0.4).abs() < 1e-3, "{} {}", plain.in_from, moved.in_from);
        // Songs at one tempo drag as before.
        let same = steady(150.0, 0.0, 200.0);
        let s = Settings::auto(Some(&same), Some(&inn), true);
        assert!((drag_step(&s, Some(&same), 200.0, Some(&inn), 8.0, true) - 0.4).abs() < 1e-3);
    }

    #[test]
    fn a_stray_downbeat_near_the_mix_does_not_move_it_off_the_bar() {
        // Bars every 4 beats from the top of both songs, as most of their
        // tracked downbeats say; but at 120 s in the old song one was
        // tracked on beat 3, as the tracker sometimes does.
        let beat = 60.0 / 128.0;
        let bar = 4.0 * beat;
        let bars = |a: &mut Analysis| {
            a.downbeats = (0..).map(|n| (n as f64 * bar) as f32).take_while(|&t| t < a.length - 10.0).collect();
        };
        let mut out = steady(128.0, 0.0, 200.0);
        let mut inn = steady(128.0, 0.0, 200.0);
        bars(&mut out);
        bars(&mut inn);
        let at = 64.0 * bar; // 120 s, on a bar
        out.downbeats.retain(|&d| (d as f64 - at).abs() > 1.0);
        out.downbeats.push((at + 2.0 * beat) as f32);
        out.downbeats.sort_by(f32::total_cmp);
        // The grid of just that stretch follows the stray one...
        let local = out.local(at + 0.5, at + 1.4).unwrap();
        assert!(((local.nearest_downbeat(at) - at).abs() - 2.0 * beat).abs() < 1e-3);
        // ...and a mix placed by it starts on beat 3, which way 9 puts back
        // on the bar the rest of the minute agrees on.
        let off = Timing { out_at: at + 2.0 * beat, in_from: 8.0 * bar + 2.0 * beat, length: 16.0 * bar, speed: 1.0, beat, out_loop: None };
        let t = on_voted_bars(&out, 200.0, &inn, off);
        assert!((t.out_at - at).abs() < 1e-3 || (t.out_at - (at + bar)).abs() < 1e-3, "{}", t.out_at);
        assert!(((t.in_from / bar) - (t.in_from / bar).round()).abs() < 1e-3, "{}", t.in_from);
        // A song whose downbeats agree on nothing is left as it was.
        let mut loose = steady(128.0, 0.0, 200.0);
        loose.downbeats = (0..).map(|n| (n as f64 * beat * 1.0) as f32).take_while(|&t| t < 190.0).collect();
        assert_eq!(voted_bar(&loose, at), None);
    }

    #[test]
    fn a_half_time_new_song_meets_the_old_downbeat_on_its_first_section() {
        // 152 bpm, bars of 4 beats from 0, a lead-in bar before its music
        // comes in on the next bar; matched to an old song at 85 bpm, so
        // one old bar spans two of its own.
        let mut inn = loud_steady(152.0, 120.0, |t| if t < 1.55 { 0.3 } else { 0.9 });
        inn.downbeats = inn.beats.iter().copied().step_by(4).collect();
        let bar = 4.0 * inn.beat();
        let old_beat = 60.0 / 85.0;
        let t = Timing { out_at: 100.0, in_from: 0.0, length: 8.0, speed: bar * 2.0 / (4.0 * old_beat), beat: old_beat, out_loop: None };
        // From the top, the music's first bar lands mid old bar: a bar
        // earlier, so it lands on the old downbeat, the lead-in before it.
        assert!((on_its_first_section(&inn, t).in_from + bar).abs() < 0.01);
        // From the music's first bar it already does.
        let from_music = Timing { in_from: bar, ..t };
        assert_eq!(on_its_first_section(&inn, from_music).in_from, bar);
        // Bar for bar, every new bar is an old one's.
        let even = Timing { speed: 1.0, beat: inn.beat(), ..t };
        assert_eq!(on_its_first_section(&inn, even).in_from, 0.0);
    }

    #[test]
    fn downbeats_found_every_half_bar_near_the_end_still_mix_on_the_bar() {
        // Bars every 4 beats from the top of both songs, but in the old
        // song's last minute a downbeat was found every two beats, as a
        // snare on 3 can make the tracker do.
        let beat = 60.0 / 128.0;
        let bar = 4.0 * beat;
        let mut out = steady(128.0, 0.0, 240.0);
        let mut inn = steady(128.0, 0.0, 200.0);
        inn.downbeats = inn.beats.iter().step_by(4).copied().collect();
        out.downbeats = out.beats.iter().enumerate().filter(|(i, &b)| i % 4 == 0 || (i % 2 == 0 && b > 170.0)).map(|(_, &b)| b).collect();
        let on_bar = |t: f64| ((t / bar) - (t / bar).round()).abs() < 0.02;
        // A mix placed on beat 3 there, as the half bar's downbeat put it.
        let at = 96.0 * bar + 2.0 * beat;
        let off = Timing { out_at: at, in_from: 8.0 * bar, length: 8.0 * bar, speed: 1.0, beat, out_loop: None };
        let (old, new) = (read_as(11, &out), read_as(12, &out));
        // Way 11 finds no bar most of them agree on, so it stays there...
        assert!(!on_bar(on_voted_bars(&old, 240.0, &inn, off).out_at));
        // ...and way 12, counting the bars on through, puts it on one.
        let t = on_voted_bars(&new, 240.0, &inn, off);
        assert!(on_bar(t.out_at), "{} is {:.2} bars", t.out_at, t.out_at / bar);
        assert!(on_bar(t.in_from), "{}", t.in_from);
    }

    #[test]
    fn a_song_drifting_off_its_grid_still_mixes_on_a_downbeat() {
        // Played a little faster than its overall tempo says, as a song
        // can be: by its last minute its bars are half a beat or more off
        // the song's own grid.
        let real = 60.0 / 113.8;
        let beats: Vec<f32> = (0..).map(|n| 0.07 + n as f32 * real).take_while(|&t| t < 230.0).collect();
        let mut out = song(beats.clone(), 113.0, 0.07, 240.0);
        out.downbeats = beats.iter().step_by(4).copied().collect();
        let inn = steady(114.0, 1.1, 180.0);
        let t = timing_as(TIMING, &out, 240.0, &inn, 8.0, 0, None, MOST_STRETCH).unwrap();
        let off = out.downbeats.iter().map(|&d| (d as f64 - t.out_at).abs()).fold(f64::MAX, f64::min);
        assert!(off < 0.3 * real as f64, "{} is {off:.3} s off a bar", t.out_at);
        let ib = inn.beat();
        let i = (t.in_from - 1.1) / (4.0 * ib);
        assert!((i - i.round()).abs() < 1e-3, "{i}");
    }

    #[test]
    fn a_mix_lasts_the_bars_picked() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(124.0, 1.1, 180.0));
        let beat = 60.0 / 128.0;
        for bars in [2, 4, 8, 16] {
            let mut blend = Settings::preset(Preset::Blend);
            blend.bars = bars;
            let p = plan(blend, Some(&out), 200.0, Some(&inn), 8.0);
            let at = p.out_at.expect("beat matched");
            assert!((p.length - 4.0 * bars as f64 * beat).abs() < 1e-4, "{bars} bars: {}", p.length);
            // Still on a downbeat, and done before the beat stops.
            let downbeats = (at - 0.4) / (4.0 * beat);
            assert!((downbeats - downbeats.round()).abs() < 1e-4);
            assert!(at + p.length <= *out.beats.last().unwrap() as f64 + beat + 1e-4);
        }
        // Not beat matched, the bars are counted at the old song's tempo.
        let mut fade = Settings::preset(Preset::Fade);
        fade.beatmatch = false;
        fade.bars = 4;
        let p = plan(fade, Some(&out), 200.0, Some(&inn), 8.0);
        assert!(p.out_at.is_none());
        assert!((p.length - 16.0 * out.beat()).abs() < 1e-4);
    }

    #[test]
    fn a_song_that_changes_tempo_mixes_at_its_tempo_where_it_ends() {
        // 90 BPM for a minute, then 128 to the end. The whole song's grid
        // fits neither.
        let mut beats: Vec<f32> = (0..90).map(|n| 0.5 + n as f32 * 60.0 / 90.0).collect();
        let change = *beats.last().unwrap();
        beats.extend((1..).map(|n| change + n as f32 * 60.0 / 128.0).take_while(|&t| t < 190.0));
        let mut out = song(beats, 105.0, 0.5, 200.0);
        out.bpm_confidence = 0.3;
        let inn = steady(126.0, 0.8, 180.0);
        let plan = plan(Settings::preset(Preset::Blend), Some(&out), 200.0, Some(&inn), 8.0);
        let at = plan.out_at.expect("beat matched");
        assert!(at > change as f64);
        assert!((speed_of(&plan) - 128.0 / 126.0).abs() < 1e-3);
        // On one of the tracked beats, and on a downbeat counted through
        // the change: every fourth beat from the first.
        let n = out.beats.iter().position(|&b| (b as f64 - at).abs() < 1e-3).expect("on a beat");
        assert_eq!(n % 4, 0);
    }

    #[test]
    fn songs_too_far_apart_in_tempo_are_not_beat_matched() {
        let out = steady(128.0, 0.0, 200.0);
        let fade = Settings::preset(Preset::Fade);
        assert!(plan(fade, Some(&out), 200.0, Some(&steady(100.0, 0.0, 200.0)), 8.0).out_at.is_none());
        // But half time matches.
        assert!(plan(fade, Some(&out), 200.0, Some(&steady(64.5, 0.0, 200.0)), 8.0).out_at.is_some());
        // Beats all over the place do not.
        let mut seed = 7u32;
        let wobbly: Vec<f32> = (0..300)
            .map(|n| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                n as f32 * 0.47 + (seed >> 16) as f32 / 65_536.0 * 0.2
            })
            .collect();
        let wobbly = song(wobbly, 128.0, 0.0, 200.0);
        assert!(plan(fade, Some(&out), 200.0, Some(&wobbly), 8.0).out_at.is_none());
        assert!(why_unmatched(Some(&out), 200.0, Some(&wobbly), 8.0, 0).is_some());
        // And without analyses a plain crossfade, which does not beat match,
        // is a fade of the length asked.
        let mut crossfade = fade;
        crossfade.beatmatch = false;
        let plain = plan(crossfade, None, 200.0, None, 6.0);
        assert_eq!((plain.out_at, plain.length), (None, 6.0));
    }

    #[test]
    fn an_auto_length_mix_takes_its_time_whatever_the_crossfade_setting() {
        let (a, b) = (steady(128.0, 0.0, 200.0), steady(126.0, 0.0, 200.0));
        let auto = Settings::auto(Some(&a), Some(&b), true);
        assert_eq!(auto.bars, 0);
        // Sixteen bars where both songs keep a steady beat that long.
        for seconds in [4.0, 8.0, 30.0] {
            let p = plan(auto, Some(&a), 200.0, Some(&b), seconds);
            assert!((p.length - 64.0 * a.beat()).abs() < 0.2, "{seconds}: {}", p.length);
        }
        // Not analysed, in a mix: four bars at 120 bpm.
        let blind = plan(Settings::auto(None, None, true), None, 200.0, None, 30.0);
        assert_eq!(blind.length, 8.0);
    }

    #[test]
    fn an_auto_mix_shortens_where_a_long_one_does_not_fit() {
        // A short song: sixteen bars (30 s) would start in its first half.
        let (short, b) = (steady(128.0, 0.0, 70.0), steady(128.0, 0.0, 200.0));
        let p = plan(Settings::preset(Preset::Blend), Some(&short), 70.0, Some(&b), 8.0);
        assert!((p.length - 32.0 * short.beat()).abs() < 0.2, "{}", p.length);
        // Two voices over most of a long mix: a shorter one that keeps them
        // apart instead.
        let a = steady(128.0, 0.0, 200.0);
        let long = timing_as(TIMING, &a, 200.0, &b, 8.0, 0, None, MOST_STRETCH).unwrap();
        let voices = Voices {
            out: sung(&[(0.0, long.out_at + long.length - 4.0)]),
            inn: sung(&[(0.0, 100.0)]),
        };
        let t = timing_as(TIMING, &a, 200.0, &b, 8.0, 0, Some(&voices), MOST_STRETCH).unwrap();
        assert!(t.length < long.length);
        assert!(voices.clash(&t) <= LONG_CLASH);
        // A transition dragged by hand under the older timing keeps its
        // four bars, so nothing moves under it.
        let mut dragged = Settings::preset(Preset::Blend);
        dragged.timing = 2;
        dragged.out_shift = -4.0 * a.beat();
        let p = plan(dragged, Some(&a), 200.0, Some(&b), 8.0);
        assert!((p.length - 16.0 * a.beat()).abs() < 1e-3);
    }

    #[test]
    fn auto_blends_songs_that_match_and_fades_the_rest() {
        let (a, b) = (steady(128.0, 0.0, 200.0), steady(126.0, 0.0, 200.0));
        let auto = Settings::auto(Some(&a), Some(&b), true);
        assert_eq!((auto.preset, auto.eq), (Preset::Auto, Eq::BassSwap));
        let far = steady(90.0, 0.0, 200.0);
        let auto = Settings::auto(Some(&a), Some(&far), true);
        assert_eq!((auto.eq, auto.volume), (Eq::None, Volume::Smooth));
    }

    #[test]
    fn a_bass_swap_never_plays_both_basses_at_full() {
        for style in [Eq::BassSwap, Eq::StartBassSwap, Eq::EndBassSwap, Eq::QuickBassCut, Eq::LongBassCut, Eq::ThreeBand] {
            let lanes = eq_lanes(style, 8.0, 0.5);
            let value = |side, t| {
                lanes
                    .iter()
                    .find(|l| l.side == side && l.param == Param::Bass)
                    .map_or(1.0, |l| l.value(t).unwrap())
            };
            for step in 0..=80 {
                let t = step as f64 / 10.0;
                let (out, inn) = (value(Side::Out, t), value(Side::In, t));
                assert!(out + inn <= 1.0 + 1e-5, "{style:?} at {t}: {out} + {inn}");
            }
        }
    }

    #[test]
    fn every_volume_style_starts_on_the_old_song_and_ends_on_the_new() {
        for (style, name) in VOLUME_CHOICES {
            let [out, inn] = volume_lanes(style, 8.0);
            assert_eq!(out.value(0.0), Some(1.0), "{name}");
            assert!(out.value(8.0).unwrap() < 1e-6, "{name}");
            assert!((inn.value(8.0).unwrap() - 1.0).abs() < 1e-6, "{name}");
        }
    }

    #[test]
    fn effects_ring_on_after_the_old_song() {
        let mut lanes = Vec::new();
        let effect = effect_lanes(Fx::Echo(Fraction::ThreeQuarters, Ending::Cut), 8.0, 0.5, &mut lanes);
        assert_eq!(effect.map(|e| e.kind), Some(EffectKind::Echo(0.375)));
        let wet = lanes.iter().find(|l| l.param == Param::Wet).unwrap();
        assert_eq!(wet.value(10.0), Some(1.0));
        let send = lanes.iter().find(|l| l.param == Param::Send).unwrap();
        assert_eq!(send.value(0.0), Some(0.0));
        assert_eq!(send.value(8.0), Some(1.0));
    }

    #[test]
    fn a_loop_is_whole_beats_of_the_old_song() {
        let (out, inn) = (steady(120.0, 0.0, 200.0), steady(120.0, 0.0, 200.0));
        let mut s = Settings::preset(Preset::Blend);
        s.looping = Looping::Beats(4);
        let plan = plan(s, Some(&out), 200.0, Some(&inn), 8.0);
        assert!((plan.out_loop.unwrap() - 2.0).abs() < 1e-6);
    }

    fn keyed(key: u8, confidence: f32) -> Analysis {
        let mut a = steady(128.0, 0.0, 200.0);
        a.key = Some(key);
        a.key_confidence = confidence;
        a
    }

    #[test]
    fn keys_clash_only_off_their_neighbours_on_the_wheel() {
        // C major is 8B: itself, A minor (8A), G major (9B) and F major
        // (7B) mix in key; F sharp major (2B) and E flat minor (2A) do not.
        let c = keyed(0, 0.9);
        for (key, clash) in [(0, false), (21, false), (7, false), (5, false), (6, true), (15, true)] {
            assert_eq!(keys_clash(&c, &keyed(key, 0.9)), clash, "C major and key {key}");
        }
        // A key not known for sure never counts as a clash.
        assert!(!keys_clash(&c, &keyed(6, 0.3)));
        assert!(!keys_clash(&keyed(0, 0.2), &keyed(6, 0.9)));
    }

    #[test]
    fn auto_sweeps_songs_whose_keys_clash() {
        let auto = Settings::auto(Some(&keyed(0, 0.9)), Some(&keyed(6, 0.9)), true);
        let sweep = Settings::preset(Preset::Sweep);
        assert_eq!(auto.preset, Preset::Auto);
        assert_eq!((auto.volume, auto.eq, auto.filter, auto.effect), (sweep.volume, sweep.eq, sweep.filter, sweep.effect));
        // In key: the plain blend.
        let auto = Settings::auto(Some(&keyed(0, 0.9)), Some(&keyed(7, 0.9)), true);
        assert_eq!(auto.filter, Settings::preset(Preset::Blend).filter);
    }

    #[test]
    fn auto_echoes_out_songs_too_far_apart_in_tempo() {
        let auto = Settings::auto(Some(&steady(128.0, 0.0, 200.0)), Some(&steady(100.0, 0.0, 200.0)), true);
        assert_eq!(auto.effect, Fx::Echo(Fraction::One, Ending::Out));
        // Nothing analysed: a plain fade, no echo.
        assert_eq!(Settings::auto(None, None, true).effect, Fx::None);
    }

    fn sung(spans: &[(f64, f64)]) -> Option<crate::vocals::Sung> {
        Some(std::sync::Arc::new(spans.to_vec()))
    }

    fn at(out_at: f64, length: f64, out_loop: Option<f64>) -> Timing {
        Timing { out_at, in_from: 0.0, length, speed: 1.0, beat: 0.5, out_loop }
    }

    #[test]
    fn a_vocal_clash_is_the_share_of_the_mix_both_sing() {
        let t = at(100.0, 8.0, None);
        let out = sung(&[(100.0, 104.0)]);
        // The old song sings the first half, the new one throughout.
        let both = Voices { out: out.clone(), inn: sung(&[(0.0, 50.0)]) };
        assert!((both.clash(&t) - 0.5).abs() < 0.05);
        // The new one only sings once the old one has stopped.
        let apart = Voices { out: out.clone(), inn: sung(&[(4.0, 50.0)]) };
        assert!(apart.clash(&t) < 0.05);
        // The new song's singing unknown: the old one singing counts half.
        let half = Voices { out: out.clone(), inn: None };
        assert!((half.clash(&t) - 0.25).abs() < 0.05);
        // Nothing known about the old song: no clash to avoid.
        assert_eq!(Voices { out: None, inn: sung(&[(0.0, 50.0)]) }.clash(&t), 0.0);
        // A loop repeats its first two seconds, sung, all through the mix.
        let looped = at(100.0, 8.0, Some(2.0));
        assert!((both.clash(&looped) - 1.0).abs() < 0.05);
    }

    #[test]
    fn a_mix_moves_off_two_voices_singing_together() {
        let (out, inn) = (steady(128.0, 0.0, 200.0), steady(128.0, 0.0, 200.0));
        let plain = timing_as(TIMING, &out, 200.0, &inn, 8.0, 0, None, MOST_STRETCH).unwrap();
        // The old song sings right through where the mix would be, and the
        // new one sings from its start.
        let voices = Voices {
            out: sung(&[(plain.out_at - 1.0, plain.out_at + plain.length + 1.0)]),
            inn: sung(&[(0.0, 100.0)]),
        };
        let moved = timing_as(TIMING, &out, 200.0, &inn, 8.0, 0, Some(&voices), MOST_STRETCH).unwrap();
        assert!(voices.clash(&moved) < voices.clash(&plain), "{} at {}", voices.clash(&moved), moved.out_at);
        // Still on the beat.
        let beats = moved.out_at / (60.0 / 128.0);
        assert!((beats - beats.round()).abs() < 1e-3);
        // Dragged by hand, the voices move nothing: the editor's place holds.
        let mut dragged = Settings::preset(Preset::Blend);
        dragged.out_shift = 60.0 / 128.0 * 4.0;
        let with = plan_with(dragged, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices));
        let without = plan(dragged, Some(&out), 200.0, Some(&inn), 8.0);
        assert_eq!(with.out_at, without.out_at);
    }

    #[test]
    fn a_short_sung_outro_loops_its_quiet_bars_rather_than_sing_over() {
        // 120 BPM, its beat stopping at 181.5 s, a phrase at 176 s, and
        // singing everywhere but the bars from 176 to 180.
        let out = steady(120.0, 0.0, 191.6);
        let inn = steady(120.0, 0.0, 200.0);
        let voices = Voices { out: sung(&[(0.0, 176.0), (180.0, 200.0)]), inn: sung(&[(0.0, 100.0)]) };
        let t = timing_as(TIMING, &out, 191.6, &inn, 8.0, 0, Some(&voices), MOST_STRETCH).unwrap();
        assert_eq!(t.out_loop, Some(4.0), "at {} looping {:?}", t.out_at, t.out_loop);
        assert!((t.out_at - 176.0).abs() < 1e-3);
        assert!(voices.clash(&t) < 0.05);
        // The plan loops it, and a cut swaps where the loop would turn.
        let p = plan_with(Settings::preset(Preset::Blend), Some(&out), 191.6, Some(&inn), 8.0, Some(&voices));
        assert_eq!(p.out_loop, Some(4.0));
        let mut cut = Settings::preset(Preset::Blend);
        cut.volume = Volume::Cut;
        let p = plan_with(cut, Some(&out), 191.6, Some(&inn), 8.0, Some(&voices));
        assert!((p.out_at.unwrap() - 180.0).abs() < 1e-3);
        assert_eq!(p.out_loop, None);
    }

    fn speed_lane(plan: &Transition, side: Side) -> Option<&Lane> {
        plan.lanes.iter().find(|l| l.side == side && l.param == Param::Speed)
    }

    #[test]
    fn a_ridden_tempo_matches_songs_a_plain_mix_cannot() {
        // 128 and 104 BPM: 23% apart.
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(104.0, 0.9, 200.0));
        let blend = Settings::preset(Preset::Blend);
        assert!(plan(blend, Some(&out), 200.0, Some(&inn), 8.0).out_at.is_none());
        assert!(why_unmatched_riding(Some(&out), 200.0, Some(&inn), 8.0, 0, false).is_some());
        assert!(why_unmatched_riding(Some(&out), 200.0, Some(&inn), 8.0, 0, true).is_none());
        let riding = Settings { ride: true, ..blend };
        let p = plan(riding, Some(&out), 200.0, Some(&inn), 8.0);
        assert!(p.out_at.is_some());
        assert!(p.key_lock);
        let s = 128.0 / 104.0;
        // The new song starts at the old one's tempo and ends at its own;
        // the old one starts at its own and ends at the new one's.
        let inn_speed = speed_lane(&p, Side::In).unwrap();
        let out_speed = speed_lane(&p, Side::Out).unwrap();
        assert!((inn_speed.value(0.0).unwrap() as f64 - s).abs() < 1e-3);
        assert!((inn_speed.value(p.length).unwrap() - 1.0).abs() < 1e-6);
        assert!((out_speed.value(0.0).unwrap() - 1.0).abs() < 1e-6);
        assert!((out_speed.value(p.length).unwrap() as f64 - 1.0 / s).abs() < 1e-3);
        // Songs close enough for a plain match aren't ridden.
        let near = plan(riding, Some(&out), 200.0, Some(&steady(126.0, 0.9, 200.0)), 8.0);
        assert!(speed_lane(&near, Side::Out).is_none());
    }

    #[test]
    fn a_ridden_mix_keeps_the_beats_together_and_ends_on_the_downbeat() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(104.0, 0.9, 200.0));
        let p = plan(Settings { ride: true, ..Settings::preset(Preset::Blend) }, Some(&out), 200.0, Some(&inn), 8.0);
        let (out_speed, inn_speed) = (speed_lane(&p, Side::Out).unwrap(), speed_lane(&p, Side::In).unwrap());
        let (out_beat, in_beat) = (60.0 / 128.0, 60.0 / 104.0);
        // Each song's beats played so far, step by step through the mix.
        let (mut out_played, mut in_played) = (0.0, 0.0);
        let dt = 0.001;
        let steps = (p.length / dt).round() as usize;
        for i in 0..steps {
            let t = (i as f64 + 0.5) * dt;
            out_played += out_speed.value(t).unwrap() as f64 * dt / out_beat;
            in_played += inn_speed.value(t).unwrap() as f64 * dt / in_beat;
            assert!((out_played - in_played).abs() < 0.01, "apart by {} beats at {t}", out_played - in_played);
        }
        // Sixteen bars of the old song (a pair this far apart takes the longer, by way 16),
        // as planned, so it ends on a downbeat.
        assert!((out_played - 64.0).abs() < 0.02, "{out_played} beats");
    }

    /// The bass swap sits on the editor's centre line, ridden or not: the
    /// picture is in the old song's seconds, and the swap is halfway through
    /// the old song's bars.
    #[test]
    fn a_mixs_bass_swap_is_on_the_centre_line() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(104.0, 0.9, 200.0));
        let swap_middle = |settings: Settings| {
            let p = plan(settings, Some(&out), 200.0, Some(&inn), 8.0);
            let bass = p.lanes.iter().find(|l| l.side == Side::Out && l.param == Param::Bass).unwrap();
            let at: Vec<f64> = bass.keys.iter().map(|k| k.at).filter(|&at| at > 0.0 && at < p.length).collect();
            let middle = (at[0] + at[at.len() - 1]) / 2.0;
            (crate::mix_editor::song_time(&p, middle), crate::mix_editor::song_time(&p, p.length))
        };
        for ride in [true, false] {
            let (middle, length) = swap_middle(Settings { ride, ..Settings::preset(Preset::Blend) });
            // Within 20 ms: a ridden speed bends the swap's own bar a little.
            assert!((middle - length / 2.0).abs() < 0.02, "ride {ride}: swap at {middle} of {length}");
        }
    }

    /// By way 16 a ridden mix's speed eases in and out, both songs by the one
    /// curve: no kink where it starts and stops, the two songs' beats still
    /// in step, and the swap still on the centre line.
    #[test]
    fn a_ridden_mixs_speed_eases_in_and_out() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(104.0, 0.9, 200.0));
        let settings = Settings { ride: true, ..Settings::preset(Preset::Blend) };
        let p = plan(settings, Some(&out), 200.0, Some(&inn), 8.0);
        let lane = |side| p.lanes.iter().find(|l| l.side == side && l.param == Param::Speed).unwrap();
        let (slow, quick) = (lane(Side::Out), lane(Side::In));
        let real = slow.keys.last().unwrap().at;
        // The last key arrives by the smooth curve, so the speed has barely
        // left 1 a twentieth of the way in, where a straight ramp is 5% there.
        let end = f64::from(slow.keys.last().unwrap().value);
        let left = (f64::from(slow.value(real / 20.0).unwrap()) - 1.0) / (end - 1.0);
        assert!(left < 0.01, "left {left}");
        // The songs' speeds keep one ratio throughout, so their beats stay together.
        let ratio = |t: f64| f64::from(quick.value(t).unwrap()) / f64::from(slow.value(t).unwrap());
        for t in [0.0, real * 0.1, real * 0.5, real * 0.9, real] {
            assert!((ratio(t) - ratio(0.0)).abs() < 1e-4, "ratio at {t}: {} against {}", ratio(t), ratio(0.0));
        }
        // And the mix still plays the bars it was planned on: the old song has
        // played its nominal length by the end.
        let played = crate::mix_editor::song_time(&p, p.length);
        let nominal = 16.0 * 4.0 * 60.0 / 128.0;
        assert!((played - nominal).abs() < 0.2, "played {played} of {nominal}");
    }

    /// Songs 13% apart in tempo: by way 16 the 8 bar mix would change the old
    /// song's speed by more than `RIDDEN_RATE` a bar, so the longer is taken.
    #[test]
    fn a_ridden_mix_that_would_warble_is_longer() {
        let (out, inn) = (steady(145.0, 0.0, 300.0), steady(128.0, 0.0, 300.0));
        let found = |way| timing_as(way, &out, 300.0, &inn, 8.0, 0, None, RIDE_STRETCH).unwrap();
        let bars = |t: Timing| (t.length / (4.0 * t.beat)).round() as u32;
        let (old, new) = (found(15), found(16));
        assert!(tempo_ridden(&new));
        assert_eq!(bars(old), 8);
        assert_eq!(bars(new), 16);
        assert!(ride_per_bar(&old) > RIDDEN_RATE && ride_per_bar(&new) <= RIDDEN_RATE);
        // A pair that is only a little apart rides gently even over 8 bars.
        let near = steady(136.0, 0.0, 300.0);
        let t = timing_as(16, &out, 300.0, &near, 8.0, 0, None, RIDE_STRETCH).unwrap();
        assert!(!tempo_ridden(&t) || ride_per_bar(&t) <= RIDDEN_RATE);
    }

    #[test]
    fn auto_rides_the_tempo_and_echoes_out_what_cannot_match() {
        let (a, far) = (steady(128.0, 0.0, 200.0), steady(104.0, 0.0, 200.0));
        let riding = Settings::auto(Some(&a), Some(&far), true);
        assert_eq!((riding.eq, riding.ride), (Eq::BassSwap, true));
        assert!(riding.key_lock);
        // Beats all over the place: echoed and filtered out, not just faded.
        let mut seed = 3u32;
        let wobbly: Vec<f32> = (0..300)
            .map(|n| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                n as f32 * 0.47 + (seed >> 16) as f32 / 65_536.0 * 0.2
            })
            .collect();
        let wobbly = song(wobbly, 128.0, 0.0, 200.0);
        let lost = Settings::auto(Some(&a), Some(&wobbly), true);
        assert_eq!((lost.effect, lost.filter), (Fx::Echo(Fraction::One, Ending::Out), Filter::LowOut));
        // Kept when saved.
        assert!(Settings::from_json(&riding.to_json()).unwrap().ride);
    }

    #[test]
    fn auto_keeps_the_key_when_the_tempos_are_a_few_percent_apart() {
        let out = steady(142.0, 0.4, 200.0);
        // 4% apart: out of tune by most of a semitone without it.
        assert!(Settings::auto(Some(&out), Some(&steady(148.0, 0.4, 200.0)), true).key_lock);
        // Hardly apart, and with nothing to match: no need.
        assert!(!Settings::auto(Some(&out), Some(&steady(142.5, 0.4, 200.0)), true).key_lock);
        assert!(!Settings::auto(None, None, true).key_lock);
    }

    #[test]
    fn key_lock_holds_only_when_the_speed_changes() {
        let out = steady(128.0, 0.0, 200.0);
        let mut s = Settings::preset(Preset::Blend);
        s.key_lock = true;
        assert!(plan(s, Some(&out), 200.0, Some(&steady(124.0, 0.0, 200.0)), 8.0).key_lock);
        assert!(!plan(s, Some(&out), 200.0, Some(&steady(128.0, 0.0, 200.0)), 8.0).key_lock);
        s.key_lock = false;
        assert!(!plan(s, Some(&out), 200.0, Some(&steady(124.0, 0.0, 200.0)), 8.0).key_lock);
    }

    #[test]
    fn a_cut_swaps_on_the_downbeat_a_blend_would_end_on() {
        let (out, inn) = (steady(128.0, 0.0, 200.0), steady(128.0, 0.0, 200.0));
        let blend = plan(Settings::preset(Preset::Blend), Some(&out), 200.0, Some(&inn), 8.0);
        let cut = plan(Settings::preset(Preset::Cut), Some(&out), 200.0, Some(&inn), 8.0);
        assert_eq!(cut.length, CUT);
        assert!((cut.out_at.unwrap() - (blend.out_at.unwrap() + blend.length)).abs() < 1e-9);
        assert_eq!(cut.in_from, blend.in_from);
    }

    #[test]
    fn drags_snap_to_beats_and_stay_in_the_songs() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(128.0, 1.1, 180.0));
        let beat = 60.0 / 128.0;
        let blend = Settings::preset(Preset::Blend);
        let auto = plan(blend, Some(&out), 200.0, Some(&inn), 8.0);
        // A little over two beats earlier snaps to two.
        let step = drag_step(&blend, Some(&out), 200.0, Some(&inn), 8.0, false);
        assert!((step - beat).abs() < 1e-6);
        let mut moved = blend;
        moved.out_shift = snap(-2.2 * beat, step);
        moved.in_shift = snap(0.9 * beat, drag_step(&blend, Some(&out), 200.0, Some(&inn), 8.0, true));
        let shifted = plan(moved, Some(&out), 200.0, Some(&inn), 8.0);
        assert!((shifted.out_at.unwrap() - (auto.out_at.unwrap() - 2.0 * beat)).abs() < 1e-6);
        assert!((shifted.in_from - (auto.in_from + beat)).abs() < 1e-6);
        // Off the beat by a little, it lands back on one.
        moved.out_shift = -2.0 * beat + 0.05;
        let near = plan(moved, Some(&out), 200.0, Some(&inn), 8.0);
        assert!((near.out_at.unwrap() - (auto.out_at.unwrap() - 2.0 * beat)).abs() < 1e-6);
        // The new song starts half way through the mix at the latest, still
        // on a beat.
        moved.in_shift = -60.0;
        let early = plan(moved, Some(&out), 200.0, Some(&inn), 8.0);
        assert!(early.in_from >= -early.length / 2.0 - 1e-9 && early.in_from < -early.length / 2.0 + beat, "{}", early.in_from);
        let beats = (early.in_from - 1.1) / beat;
        assert!((beats - beats.round()).abs() < 1e-5);
        // Not beat matched: nothing to snap to, and it moves by the second.
        assert_eq!(drag_step(&blend, None, 200.0, None, 8.0, false), 0.0);
        let mut plain = Settings::preset(Preset::Fade);
        plain.beatmatch = false;
        plain.out_shift = -10.25;
        let p = plan(plain, None, 200.0, None, 8.0);
        assert_eq!(p.out_at, Some(200.0 - 8.0 - 10.25));
    }

    #[test]
    fn settings_survive_json() {
        let mut s = Settings::preset(Preset::Rise);
        s.preset = Preset::Custom;
        s.beatmatch = false;
        s.key_lock = true;
        s.effect = Fx::Echo(Fraction::One, Ending::Out);
        s.looping = Looping::Beats(8);
        s.eq = Eq::ThreeBand;
        s.out_shift = -3.75;
        s.in_shift = 1.875;
        s.bars = 16;
        assert_eq!(Settings::from_json(&s.to_json()), Some(s));
        assert!(!s.to_json().contains("vocals"), "nothing new for older versions to read");
        for (at, (vocals, _)) in VOCAL_CHOICES.into_iter().enumerate() {
            let sung = Settings { vocals, ..s };
            assert_eq!(Settings::from_json(&sung.to_json()), Some(sung));
            assert_eq!(vocal_choice(vocals), at);
        }
        let dragged = Vocals { out_until: Some(0.3), in_from: Some(0.7) };
        assert_eq!(VOCAL_CHOICES[vocal_choice(dragged)].1, "Hand over");
        assert_eq!(Settings::from_json("{}"), None);
        // Saved by an older version, by place in the menus.
        let old = r#"{"preset":"rise","volume":1,"eq":1,"filter":1,"beatmatch":true}"#;
        // Saved before timing had versions: the first.
        let mut rise = Settings::preset(Preset::Rise);
        rise.timing = 1;
        assert_eq!(Settings::from_json(old), Some(rise));
        // A name from a newer version falls back to its preset's choice,
        // and keeps the rest.
        let newer = r#"{"preset":"blend","volume":"Spin back","eq":"None","beatmatch":true,"v":2,"out_shift":4.0}"#;
        let got = Settings::from_json(newer).unwrap();
        assert_eq!((got.volume, got.eq, got.out_shift, got.timing), (Volume::FadeInFadeOut, Eq::None, 4.0, 2));
    }

    #[test]
    fn a_dragged_mix_keeps_its_timing() {
        let mut s = Settings::preset(Preset::Blend);
        s.timing = 1;
        // Not dragged: nothing to keep, so the newest.
        assert_eq!(s.anchor(), TIMING);
        s.out_shift = -2.0;
        assert_eq!(s.anchor(), 1);
    }

    /// How long Auto's mixes are by each way of timing, over pairs of
    /// library songs, and which of way 10's rules shortened them. Run with
    /// `cargo test probe_lengths -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_lengths() {
        let stretch = if std::env::var("PROBE_RIDE").is_ok() { RIDE_STRETCH } else { MOST_STRETCH };
        let ids: Vec<String> =
            crate::library::analyses_after(0, (0, ""), 100_000).into_iter().map(|(id, _)| id).collect();
        let songs: Vec<(String, Analysis)> = ids
            .iter()
            .filter_map(|id| crate::library::analysis(id).map(|a| (id.clone(), a)))
            .filter(|(_, a)| a.downbeats.len() >= 16 && a.steady())
            .take(301)
            .collect();
        let pairs: Vec<_> = songs.windows(2).collect();
        println!("{} pairs", pairs.len());
        for version in [2u8, 3, 5, 6, 8, 9, 10, 11, 12, 13] {
            let mut secs = Vec::new();
            let mut bars = [0usize; 5];
            for w in &pairs {
                let ((ida, a), (idb, b)) = (&w[0], &w[1]);
                let voices = Voices::of(ida, idb);
                let Ok(t) = timing_as(version, a, a.length as f64, b, 8.0, 0, Some(&voices), stretch) else { continue };
                secs.push(t.length);
                let n = (t.length / (4.0 * t.beat)).round() as u32;
                bars[match n { 0..=2 => 0, 3..=5 => 1, 6..=11 => 2, 12..=20 => 3, _ => 4 }] += 1;
            }
            secs.sort_by(f64::total_cmp);
            let mean = secs.iter().sum::<f64>() / secs.len().max(1) as f64;
            println!(
                "way {version:>2}: {} mixes, mean {mean:.1} s, median {:.1} s | <=2 bars {} | 4 {} | 8 {} | 16 {} | more {}",
                secs.len(), secs.get(secs.len() / 2).copied().unwrap_or(0.0), bars[0], bars[1], bars[2], bars[3], bars[4]
            );
        }
        // What the newest way moves against the one before, in beats.
        let mut moved = std::collections::BTreeMap::<String, usize>::new();
        for w in &pairs {
            let ((ida, a), (idb, b)) = (&w[0], &w[1]);
            let voices = Voices::of(ida, idb);
            let (Ok(p), Ok(n)) = (
                timing_as(TIMING - 1, a, a.length as f64, b, 8.0, 0, Some(&voices), stretch),
                timing_as(TIMING, a, a.length as f64, b, 8.0, 0, Some(&voices), stretch),
            ) else {
                continue;
            };
            let beats = |x: f64, y: f64, beat: f64| ((y - x) / beat).round() as i64;
            let key = format!(
                "out {:+} in {:+} length {:+}",
                beats(p.out_at, n.out_at, p.beat),
                beats(p.in_from, n.in_from, p.beat * p.speed),
                beats(p.length, n.length, p.beat)
            );
            if !key.starts_with("out +0 in +0 length +0") {
                println!("  moved {ida} > {idb}: {key}; out {:.2} > {:.2}, in {:.2} > {:.2}", p.out_at, n.out_at, p.in_from, n.in_from);
            }
            *moved.entry(key).or_default() += 1;
        }
        println!("way {} against {}, in beats: {moved:?}", TIMING, TIMING - 1);
        // The newest way step by step, for each mix it leaves 4 bars or
        // shorter: why it is that short.
        let mut why = std::collections::BTreeMap::<&str, usize>::new();
        for w in &pairs {
            let ((ida, a), (idb, b)) = (&w[0], &w[1]);
            let voices = Voices::of(ida, idb);
            let (o, i) = (read_as(TIMING, a), read_as(TIMING, b));
            let Ok(c) = chosen(TIMING, &o, o.length as f64, &i, 8.0, 0, Some(&voices), stretch) else { continue };
            let Ok(last) = timing_as(TIMING, a, a.length as f64, b, 8.0, 0, Some(&voices), stretch) else { continue };
            if (last.length / (4.0 * last.beat)).round() as u32 > AUTO_BARS {
                continue;
            }
            let fits: Vec<Timing> = AUTO_LENGTHS
                .iter()
                .filter_map(|&k| timing_at(TIMING, &o, o.length as f64, &i, 8.0, k, Some(&voices), stretch).ok())
                .collect();
            let p = on_phrase_lines(&o, o.length as f64, &i, c);
            if off_the_kick(&o, &p) {
                for bands in [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
                    if let Some((lag, clear)) = hit_lag(&o, &i, &p, bands) {
                        print!(" {:+.2} beat x{clear:.1}", lag / p.beat);
                    }
                }
                println!("  <- {ida} > {idb} kick eighth {:?}", o.kick_eighth(p.out_at - 8.0, p.out_at + p.length.max(8.0)));
            }
            let reason = if (c.length / (4.0 * c.beat)).round() as u32 > AUTO_BARS {
                if p.length < c.length - 0.01 { "halved by phrase lines" } else { "cut off the kick" }
            } else if fits.is_empty() {
                "no steady 8 bars before the old song ends"
            } else if fits.iter().all(|t| t.out_loop.is_some()) {
                "8 or 16 bars would loop the old song"
            } else if voices.known() && fits.iter().filter(|t| t.out_loop.is_none()).all(|t| sung_over(&voices, t, TIMING)) {
                "8 or 16 bars sing over each other"
            } else if voices.known() {
                "4 bars ends as late, with less singing over"
            } else {
                "other"
            };
            *why.entry(reason).or_default() += 1;
        }
        println!("way {TIMING}, mixes 4 bars or shorter: {why:?}");
        // The pair the kick rule was made for, Hurts Me > Ride, by the same measures.
        if let (Some(a), Some(b)) = (crate::library::analysis("Cod9E9Yueqc"), crate::library::analysis("w1Smzzw_w7Q")) {
            let voices = Voices::of("Cod9E9Yueqc", "w1Smzzw_w7Q");
            let (o, i) = (read_as(TIMING, &a), read_as(TIMING, &b));
            if let Ok(c) = chosen(TIMING, &o, o.length as f64, &i, 8.0, 0, Some(&voices), MOST_STRETCH) {
                let p = on_phrase_lines(&o, o.length as f64, &i, c);
                for bands in [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
                    if let Some((lag, clear)) = hit_lag(&o, &i, &p, bands) {
                        print!(" {:+.2} beat x{clear:.1}", lag / p.beat);
                    }
                }
                println!("  <- Hurts Me > Ride, off the kick {}", off_the_kick(&o, &p));
            }
        }
    }

    /// How far off a 4-bar group, counted from each song's strongest
    /// section start, the section starts and the mixes between songs in
    /// this computer's library land. Run with
    /// `cargo test probe_phrases -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_phrases() {
        let ids: Vec<String> =
            crate::library::analyses_after(0, (0, ""), 100_000).into_iter().map(|(id, _)| id).collect();
        let songs: Vec<(String, Analysis)> = ids
            .iter()
            .filter_map(|id| crate::library::analysis(id).map(|a| (id.clone(), a)))
            .filter(|(_, a)| a.downbeats.len() >= 16 && a.steady())
            .collect();
        println!("{} songs with bars of {}", songs.len(), ids.len());
        // Off a group by -1, 0, 1 or 2 bars, or not on a found bar at all.
        let off = |a: &Analysis, t: f64| -> Option<i64> {
            let anchor = phrase_anchor(a)? as i64;
            let i = a.downbeats.iter().position(|&d| (d as f64 - t).abs() < 0.3 * a.beat())? as i64;
            Some(((i - anchor).rem_euclid(4) + 1) % 4 - 1)
        };
        let mut sections = std::collections::BTreeMap::new();
        let mut odd_bars = 0;
        let mut bars = 0;
        for (_, a) in &songs {
            for w in a.downbeats.windows(2) {
                bars += 1;
                let n = a.beats.iter().filter(|&&b| b >= w[0] - 0.05 && b < w[1] - 0.05).count();
                if n != 4 {
                    odd_bars += 1;
                }
            }
            for b in structure::boundaries(a).into_iter().filter(|b| b.strength >= SECTION_FIRM) {
                let t = structure::on_a_bar(a, b.time, 1.5 * a.beat());
                *sections.entry(off(a, t).map_or("none".to_string(), |o| o.to_string())).or_insert(0) += 1;
            }
        }
        println!("bars not of 4 beats: {odd_bars} of {bars}");
        println!("section starts off a group by bars: {sections:?}");
        let (mut outs, mut ins) = (std::collections::BTreeMap::new(), std::collections::BTreeMap::new());
        let mut matched = 0;
        for pair in songs.windows(2) {
            let ((_, a), (_, b)) = (&pair[0], &pair[1]);
            let settings = Settings::auto(Some(a), Some(b), true);
            let p = plan(settings, Some(a), a.length as f64, Some(b), 8.0);
            let Some(at) = p.out_at.filter(|_| speed_of(&p) != 1.0 || p.in_from > 0.0) else {
                continue;
            };
            matched += 1;
            *outs.entry(off(a, at).map_or("none".to_string(), |o| o.to_string())).or_insert(0) += 1;
            *ins.entry(off(b, p.in_from).map_or("none".to_string(), |o| o.to_string())).or_insert(0) += 1;
        }
        println!("{matched} mixes; old song's bar the mix starts on, off a group: {outs:?}");
        println!("new song's first bar, off a group: {ins:?}");
        // By beats on the song's one grid, from its first downbeat and from
        // its strongest section start: beats off a 4-bar group, -8 to 7.
        let by_beats = |a: &Analysis, from: f64, t: f64| -> i64 {
            let n = ((t - from) / a.beat()).round() as i64;
            (n + 8).rem_euclid(16) - 8
        };
        let strongest = |a: &Analysis| {
            structure::boundaries(a)
                .into_iter()
                .max_by(|x, y| x.strength.total_cmp(&y.strength))
                .map(|b| structure::on_a_bar(a, b.time, 1.5 * a.beat()))
        };
        let (mut from_first, mut from_strongest, mut strongest_vs_first) =
            (std::collections::BTreeMap::new(), std::collections::BTreeMap::new(), std::collections::BTreeMap::new());
        for (_, a) in &songs {
            let first = a.grid_start as f64;
            let top = strongest(a);
            if let Some(s) = top {
                *strongest_vs_first.entry(by_beats(a, first, s)).or_insert(0) += 1;
            }
            for b in structure::boundaries(a).into_iter().filter(|b| b.strength >= SECTION_FIRM) {
                let t = structure::on_a_bar(a, b.time, 1.5 * a.beat());
                *from_first.entry(by_beats(a, first, t)).or_insert(0) += 1;
                if let Some(s) = top {
                    *from_strongest.entry(by_beats(a, s, t)).or_insert(0) += 1;
                }
            }
        }
        println!("strongest section start, beats off a group from the first downbeat: {strongest_vs_first:?}");
        println!("section starts, beats off a group from the first downbeat: {from_first:?}");
        println!("section starts, beats off a group from the strongest: {from_strongest:?}");
        for version in [3, TIMING] {
            let (mut outs, mut ins) = (std::collections::BTreeMap::new(), std::collections::BTreeMap::new());
            for pair in songs.windows(2) {
                let ((_, a), (_, b)) = (&pair[0], &pair[1]);
                let Ok(t) = timing_as(version, a, a.length as f64, b, 8.0, 0, None, MOST_STRETCH) else {
                    continue;
                };
                *outs.entry(by_beats(a, a.grid_start as f64, t.out_at)).or_insert(0) += 1;
                *ins.entry(by_beats(b, b.grid_start as f64, t.in_from)).or_insert(0) += 1;
            }
            println!("way {version}: old song's mix start, beats off a group: {outs:?}");
            println!("way {version}: new song's first beat, beats off a group: {ins:?}");
        }
    }

    /// Auto against every mix ever saved by hand (`library::mix_judgements`),
    /// a pair matching when its start, entry and length are each within a
    /// quarter beat. A save from way 1 or 2 left on an Auto length was a
    /// 4-bar mix by default, so only its places count. With
    /// `PROBE_BASELINE=<file>`, fails if a pair listed there no longer
    /// matches; `PROBE_WRITE=1` writes this run's matches to it. Run with
    /// The open mix reports as the server keeps them, raw, into
    /// PROBE_OUT (a file): read only, with this computer's developer
    /// sign-in. `cargo test -p tonearm-core --lib probe_reports_raw -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_reports_raw() {
        let token = crate::account::token().expect("signed in");
        let answer = crate::account::call("GET", "/v1/mix-reports", Some(&token), None).expect("reports");
        let out = std::env::var("PROBE_OUT").expect("PROBE_OUT");
        std::fs::write(&out, serde_json::to_string_pretty(&answer).unwrap()).unwrap();
        println!("pairs: {}", answer["pairs"].as_array().map_or(0, |p| p.len()));
    }

    /// Each report in PROBE_IN (from probe_reports_raw) against the songs'
    /// analyses: where the mix played on each song's bars and sections,
    /// and what Auto picks now. Read only.
    #[test]
    #[ignore]
    fn probe_reports() {
        let text = std::fs::read_to_string(std::env::var("PROBE_IN").expect("PROBE_IN")).unwrap();
        let data: serde_json::Value = serde_json::from_str(&text).unwrap();
        let pairs = data["pairs"].as_array().cloned().unwrap_or_default();
        let ids: Vec<String> = pairs.iter().flat_map(|p| [p["from"].as_str().unwrap().to_string(), p["to"].as_str().unwrap().to_string()]).collect();
        crate::analysis_share::fetch_many(&ids);
        // Their synced lyrics too, as the player has them, for the voices.
        if std::env::var("PROBE_LYRICS").is_ok() {
            let client = crate::innertube::Client::new();
            for p in &pairs {
                let c = &p["reports"][0]["choice"];
                for side in ["from", "to"] {
                    let id = p[side].as_str().unwrap();
                    let seconds = crate::library::analysis(id).map_or(0.0, |a| a.length);
                    let title = c[format!("{side}_title")].as_str().unwrap_or("");
                    let artist = c[format!("{side}_artist")].as_str().unwrap_or("");
                    let q = crate::lyrics::Query { video_id: id, title, artist, seconds, video: false };
                    let got = crate::lyrics::fetch(&client, &q).is_some();
                    println!("lyrics {title}: {got} sung {}", crate::vocals::sung(id).is_some());
                }
            }
        }
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        for p in pairs {
            let (from, to) = (p["from"].as_str().unwrap(), p["to"].as_str().unwrap());
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
                println!("{from} -> {to}: no analysis");
                continue;
            };
            for r in p["reports"].as_array().unwrap() {
                let c = &r["choice"];
                let out_at = c["out_at"].as_f64().unwrap_or(0.0);
                let in_from = c["in_from"].as_f64().unwrap_or(0.0);
                let length = c["length"].as_f64().unwrap_or(0.0);
                println!(
                    "== {} -> {} | {:?} {:?}",
                    p["from_title"].as_str().unwrap_or(""),
                    p["to_title"].as_str().unwrap_or(""),
                    r["reasons"],
                    r["note"]
                );
                println!("  bpm {:.1} -> {:.1} (conf {:.2}/{:.2}) lengths {:.0}/{:.0}", a.bpm, b.bpm, a.bpm_confidence, b.bpm_confidence, a.length, b.length);
                println!("  played out_at {:.2} in_from {:.2} length {:.2} ({:.1} old beats), ends old at {:.2}", out_at, in_from, length, length / a.beat(), out_at + length);
                if let Some(g) = a.local(out_at - 4.0, out_at + length.max(8.0)) {
                    let off = (out_at - g.nearest_downbeat(out_at)) / g.beat;
                    println!("  old local beat {:.3} ({:.1} bpm) conf {:.2} steady {}: out_at {:+.2} beats from a downbeat", g.beat, 60.0 / g.beat, g.confidence, g.steady(), off);
                }
                if let Some(g) = b.local(in_from.max(0.0), in_from + 20.0) {
                    let off = (in_from - g.nearest_downbeat(in_from)) / g.beat;
                    println!("  new local beat {:.3} ({:.1} bpm) conf {:.2} steady {}: in_from {:+.2} beats from a downbeat", g.beat, 60.0 / g.beat, g.confidence, g.steady(), off);
                }
                // Beat of the bar (1..4) at t, the bars where voted_bar puts them.
                let bar_beat = |x: &Analysis, t: f64| -> String {
                    match (voted_bar(x, t), x.local(t - 30.0, t + 30.0)) {
                        (Some(bar), Some(g)) => format!("{:.2}", ((t - bar) / g.beat).rem_euclid(4.0) + 1.0),
                        _ => "?".into(),
                    }
                };
                println!("  played: old beat {} new beat {}", bar_beat(&a, out_at), bar_beat(&b, in_from));
                let ea = structure::edges(&a);
                println!("  old latest_end {:.2} edges {:?}", latest_end(&a, a.length as f64), ea);
                println!("  old sections from {:.0}: {:?}", out_at - 40.0, structure::section_starts(&a, 0.5, out_at - 40.0, a.length as f64).into_iter().map(r2).collect::<Vec<_>>());
                let eb = structure::edges(&b);
                println!(
                    "  new edges start {:.2} music_downbeat {:?} bass_entry {:?} grid_start {:.2}",
                    eb.start,
                    music_downbeat(&b).map(r2),
                    bass_entry(&b).map(r2),
                    b.grid_start
                );
                println!("  new sections 0..90: {:?}", structure::section_starts(&b, 0.5, 0.0, 90.0).into_iter().map(r2).collect::<Vec<_>>());
                let speed = b.bpm as f64 / a.bpm as f64;
                println!("  new song at the mix's end ~{:.2} (speed {:.3})", in_from + length / speed.max(0.01) * 1.0, a.bpm as f64 / b.bpm as f64);
                let auto = Settings::auto(Some(&a), Some(&b), true);
                let now = plan(auto, Some(&a), a.length as f64, Some(&b), 8.0);
                let voices = Voices::of(from, to);
                let sung = plan_with(auto, Some(&a), a.length as f64, Some(&b), 8.0, Some(&voices));
                for (name, q) in [("auto now", &now), ("with voices", &sung)] {
                    let off_out = q.out_at.and_then(|t| a.local(t - 4.0, t + q.length.max(8.0)).map(|g| (t - g.nearest_downbeat(t)) / g.beat));
                    let off_in = b.local(q.in_from.max(0.0), q.in_from + 20.0).map(|g| (q.in_from - g.nearest_downbeat(q.in_from)) / g.beat);
                    println!(
                        "  {name}: out_at {:?} ({:+.2} beats, bar beat {}) in_from {:.2} ({:+.2} beats, bar beat {}) length {:.2}",
                        q.out_at.map(r2),
                        off_out.unwrap_or(f64::NAN),
                        q.out_at.map_or("-".into(), |t| bar_beat(&a, t)),
                        q.in_from,
                        off_in.unwrap_or(f64::NAN),
                        bar_beat(&b, q.in_from),
                        q.length
                    );
                }
                println!("  voices known: {}", format!("{voices:?}") != format!("{:?}", Voices::default()));
            }
        }
    }

    /// `cargo test -p tonearm-core --lib probe_book -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_book() {
        let mut matched = Vec::new();
        let mut counted = 0;
        for (from, to, json) in crate::library::mix_judgements() {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let Some(saved) = Settings::from_json(&json).filter(|s| !s.assistant) else { continue };
            if saved.out_shift == 0.0 && saved.in_shift == 0.0 && saved.bars == 0 {
                continue; // left on Auto: no judgement of timing
            }
            let length = a.length as f64;
            let (ps, pa) = (plan(saved, Some(&a), length, Some(&b), 8.0), plan(Settings::auto(Some(&a), Some(&b), true), Some(&a), length, Some(&b), 8.0));
            let (Some(s), Some(t)) = (ps.out_at, pa.out_at) else { continue };
            let off = [(t - s) / a.beat(), (pa.in_from - ps.in_from) / b.beat(), (pa.length - ps.length) / a.beat()];
            // Dragged on a 4-bar mix, before Auto chose its length: not
            // comparable with a longer one, so shown but not counted.
            if saved.timing < 3 && saved.bars == 0 {
                println!("OLD   {from}>{to} way {} (4-bar era) off by {:+.1}/{:+.1}/{:+.1} beats", saved.timing, off[0], off[1], off[2]);
                continue;
            }
            counted += 1;
            let ok = off.iter().all(|d| d.abs() < 0.25);
            println!("{} {from}>{to} way {} off by {:+.1}/{:+.1}/{:+.1} beats", if ok { "MATCH" } else { "OFF  " }, saved.timing, off[0], off[1], off[2]);
            if ok {
                matched.push(format!("{from}>{to}"));
            }
        }
        // Results confirmed by ear whose saved mix has gone, one a line:
        // `from>to out_at in_from length`, in mix-pins.txt in the data folder.
        let pins = crate::store::data_dir().and_then(|d| std::fs::read_to_string(d.join("mix-pins.txt")).ok()).unwrap_or_default();
        for line in pins.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let (Some((from, to)), Some(want)) = (parts.first().and_then(|p| p.split_once('>')), parts.get(1..4)) else { continue };
            let want: Vec<f64> = want.iter().filter_map(|x| x.parse().ok()).collect();
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else { continue };
            let pa = plan(Settings::auto(Some(&a), Some(&b), true), Some(&a), a.length as f64, Some(&b), 8.0);
            let Some(t) = pa.out_at else { continue };
            counted += 1;
            let off = [(t - want[0]) / a.beat(), (pa.in_from - want[1]) / b.beat(), (pa.length - want[2]) / a.beat()];
            let ok = off.iter().all(|d| d.abs() < 0.25);
            println!("{} {from}>{to} pinned off by {:+.1}/{:+.1}/{:+.1} beats", if ok { "MATCH" } else { "OFF  " }, off[0], off[1], off[2]);
            if ok {
                matched.push(format!("{from}>{to}"));
            }
        }
        println!("Auto matches {} of {counted} judgements", matched.len());
        let Ok(path) = std::env::var("PROBE_BASELINE") else { return };
        if std::env::var("PROBE_WRITE").is_ok() {
            std::fs::write(&path, matched.join("\n")).unwrap();
            return;
        }
        let lost: Vec<String> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|p| !p.is_empty() && !matched.iter().any(|m| m == p))
            .map(str::to_string)
            .collect();
        assert!(lost.is_empty(), "no longer matching: {lost:?}");
    }

    /// What Auto picks for given pairs, saved or not: `PROBE_PAIRS=from>to,from>to`.
    /// For checking pairs fixed earlier whose saved mix has since gone.
    /// `PROBE_WAYS=1` lists every way from 5, to see which one moved a pair.
    #[test]
    #[ignore]
    fn probe_pairs() {
        let pairs = std::env::var("PROBE_PAIRS").unwrap_or_default();
        for pair in pairs.split(',').filter(|p| !p.is_empty()) {
            let Some((from, to)) = pair.split_once('>') else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
                println!("{from} -> {to}: no analysis here");
                continue;
            };
            let first = if std::env::var("PROBE_WAYS").is_ok() { 5 } else { TIMING };
            for timing in first..=TIMING {
                // Without a shift every way is planned as the newest (`anchor`).
                let p = plan(Settings { timing, out_shift: 1e-6, ..Settings::auto(Some(&a), Some(&b), true) }, Some(&a), a.length as f64, Some(&b), 8.0);
                println!("{from} -> {to} way {timing}: out_at {:?} in_from {:.2} length {:.2} ({:.1} bars)", p.out_at, p.in_from, p.length, p.length / a.beat() / 4.0);
            }
        }
    }

    /// Every saved mix's plan at a mix length of `PROBE_SECONDS` (8): one
    /// line each, to diff between two builds on the same profile. With
    /// `PROBE_FREEZE` the profile's mixes are frozen first: a copy only.
    #[test]
    #[ignore]
    fn probe_plans() {
        if std::env::var("PROBE_FREEZE").is_ok() {
            crate::library::freeze_saved_mixes();
        }
        let seconds = std::env::var("PROBE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(8.0);
        for (from, to, json) in crate::library::transitions() {
            let Some(saved) = Settings::from_json(&json) else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let voices = std::env::var("PROBE_VOICES").is_ok().then(|| Voices::of(&from, &to));
            let p = plan_with(saved, Some(&a), a.length as f64, Some(&b), seconds, voices.as_ref());
            println!("PLAN {from} -> {to}: out_at {:?} in_from {:.3} length {:.3}", p.out_at.map(|t| (t * 1000.0).round() / 1000.0), p.in_from, p.length);
        }
    }

    /// Auto's mix for each of `PAIRS=a>b,...`, with where its start sits in
    /// each song's bars, as read by way `TIMING`: the old song's beat of the
    /// bar and the new song's, at the mix start and at each old downbeat.
    #[test]
    #[ignore]
    fn probe_auto_bars() {
        let pairs = std::env::var("PAIRS").unwrap_or_default();
        let beat_of_bar = |a: &Analysis, s: f64| -> String {
            let Some((i, b)) = a.beats.iter().enumerate().min_by(|x, y| (*x.1 as f64 - s).abs().total_cmp(&(*y.1 as f64 - s).abs())) else {
                return "-".into();
            };
            let off = (*b as f64 - s) / a.beat();
            let Some(down) = a.downbeats.iter().rev().find(|&&d| d <= a.beats[i] + 0.02) else { return "-".into() };
            let n = a.beats.iter().filter(|&&x| x >= down - 0.02 && x < a.beats[i] - 0.02).count() + 1;
            format!("{n}{}", if off.abs() > 0.2 { format!("({off:+.2})") } else { String::new() })
        };
        for pair in pairs.split(',') {
            let Some((from, to)) = pair.split_once('>') else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
                println!("{pair}: no analysis");
                continue;
            };
            let (ra, rb) = (read_as(TIMING, &a), read_as(TIMING, &b));
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let voices = Voices::of(from, to);
            let p = plan_with(auto, Some(&a), a.length as f64, Some(&b), 8.0, Some(&voices));
            println!("  voices known: {}", voices.known());
            let Some(out_at) = p.out_at else { continue };
            let speed = speed_for(ra.beat(), rb.beat());
            println!(
                "{pair}: bpm {:.1} > {:.1} speed {speed:.3} out_at {out_at:.2} in_from {:.2} length {:.2} ({:.1} old bars)",
                a.bpm, b.bpm, p.in_from, p.length, p.length / ra.beat() / 4.0
            );
            println!("  start: old beat {} new beat {}", beat_of_bar(&ra, out_at), beat_of_bar(&rb, p.in_from));
            for &d in ra.downbeats.iter().filter(|&&d| (d as f64) >= out_at - 0.05 && (d as f64) < out_at + p.length) {
                let s = p.in_from + (d as f64 - out_at) * speed;
                println!("  old downbeat {d:.2} -> new {s:.2} beat {}", beat_of_bar(&rb, s));
            }
            let downs: Vec<String> = rb.downbeats.iter().filter(|&&d| (d as f64) < p.in_from + 12.0).map(|d| format!("{d:.2}")).collect();
            println!("  new downbeats: {}", downs.join(" "));
            let downs: Vec<String> =
                ra.downbeats.iter().filter(|&&d| (d as f64) > out_at - 6.0 && (d as f64) < out_at + p.length).map(|d| format!("{d:.2}")).collect();
            println!("  old downbeats: {}", downs.join(" "));
        }
    }

    /// Each mix saved by hand with its exact times, against where the old
    /// song's singing ends before the mix ends, and Auto's start: whether
    /// the user starts the mix once the old song stops singing.
    #[test]
    #[ignore]
    fn probe_sung_end() {
        for (from, to, json) in crate::library::transitions() {
            let Some(saved) = Settings::from_json(&json) else { continue };
            let Some(fixed) = saved.fixed.filter(|_| !saved.assistant) else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let Some(sung) = crate::vocals::sung(&from) else {
                println!("{from}>{to}: no lyrics");
                continue;
            };
            let end = fixed.out_at + fixed.length;
            let last = sung.iter().filter(|s| s.0 < end).map(|s| s.1.min(end)).fold(0.0, f64::max);
            let voices = Voices::of(&from, &to);
            let p = plan_with(Settings::auto(Some(&a), Some(&b), true), Some(&a), a.length as f64, Some(&b), 8.0, Some(&voices));
            let bar = 4.0 * a.beat();
            println!(
                "{from}>{to}: saved out {:.2} ({:.1} bars) ends {end:.2}; old singing ends {last:.2} = {:+.1} bars from the start; auto out {:?} ({:.1} bars)",
                fixed.out_at,
                fixed.length / bar,
                (last - fixed.out_at) / bar,
                p.out_at.map(|t| (t * 100.0).round() / 100.0),
                p.length / bar
            );
        }
    }

    /// How far the new song's tracked beats drift from the old song's through
    /// each saved pair's Auto mix: the plan's speed, the speed that fits the
    /// tracked beats best, and the offsets at the start and end of the mix.
    #[test]
    #[ignore]
    fn probe_beat_drift() {
        for (from, to, _) in crate::library::transitions() {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let way = std::env::var("PROBE_WAY").ok().and_then(|w| w.parse().ok()).unwrap_or(TIMING);
            let Some(t) = matched_by(&auto, way, &a, a.length as f64, &b, 8.0, None) else { continue };
            // The songs as the timing read their beats.
            let (a, b) = (read_as(way, &a).into_owned(), read_as(way, &b).into_owned());
            // Each old beat in the mix with the new song's nearest tracked beat.
            let pairs: Vec<(f64, f64)> = a
                .beats
                .iter()
                .map(|&x| x as f64)
                .filter(|x| (t.out_at..=t.out_at + t.length).contains(x))
                .filter_map(|x| {
                    let at = t.in_from + (x - t.out_at) * t.speed;
                    b.beats.iter().map(|&y| y as f64).min_by(|p, q| (p - at).abs().total_cmp(&(q - at).abs())).map(|y| (x - t.out_at, y - at))
                })
                .collect();
            if pairs.len() < 16 {
                continue;
            }
            let mean = |s: &[(f64, f64)]| s.iter().map(|p| p.1).sum::<f64>() / s.len() as f64 * 1000.0;
            if std::env::var("PROBE_OFFSETS").is_ok_and(|id| from.starts_with(&id)) {
                println!("  offsets (ms) beat by beat: {:?}", pairs.iter().map(|p| (p.1 * 1000.0).round()).collect::<Vec<_>>());
                let beat = b.beat();
                let phase = |x: f32| ((x as f64 / (beat / 2.0)).fract() * 100.0).round() / 100.0;
                println!("  new song in_from {:.2} beat {beat:.4} bpm {}; first beats: {:?}", t.in_from, b.bpm, b.beats.iter().take(24).map(|&x| (x * 100.0).round() / 100.0).collect::<Vec<_>>());
                println!("  new song half-beat phases of its first 24 beats: {:?}", b.beats.iter().take(24).map(|&x| phase(x)).collect::<Vec<_>>());
            }
            let n = pairs.len() / 4;
            // The offset grows linearly: its slope is the speed left to correct.
            let (mx, my) = (pairs.iter().map(|p| p.0).sum::<f64>() / pairs.len() as f64, pairs.iter().map(|p| p.1).sum::<f64>() / pairs.len() as f64);
            let slope = pairs.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / pairs.iter().map(|p| (p.0 - mx) * (p.0 - mx)).sum::<f64>();
            println!(
                "{from}>{to} {:.1}>{:.1} bpm speed {:.4} fits {:.4} first {:+.0} ms last {:+.0} ms over {:.0} s",
                a.bpm,
                b.bpm,
                t.speed,
                t.speed * (1.0 + slope / t.speed),
                mean(&pairs[..n]),
                mean(&pairs[pairs.len() - n..]),
                t.length
            );
        }
    }

    /// How far the songs' drums slide apart through each saved pair's Auto
    /// mix (`drum_slide`), and its speed, by way 17 and by the newest.
    #[test]
    #[ignore]
    fn probe_slide() {
        for (from, to, _) in crate::library::transitions() {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let by = |way: u8| {
                let t = matched_by(&auto, way, &a, a.length as f64, &b, 8.0, None)?;
                let ms = drum_slide(&read_as(way, &a), &read_as(way, &b), &t).map(|s| (s * 1000.0).round());
                Some((t.speed, ms))
            };
            println!("{from}>{to} by 17 {:.5?} by {TIMING} {:.5?}", by(17), by(TIMING));
        }
        println!("saved mixes that take another speed:");
        for (from, to, json) in crate::library::transitions() {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let Some((settings, fixed)) = Settings::from_json(&json).and_then(|s| Some((s, s.fixed?.timing()))) else { continue };
            let Some(now) = matched(&settings, &a, a.length as f64, &b, 8.0, None).filter(|t| t.speed != fixed.speed) else { continue };
            let slid = |t: &Timing| drum_slide(&a, &b, t).map(|s| (s * 1000.0).round());
            println!("{from}>{to} {:.5} -> {:.5}, drums slide {:?} -> {:?} ms over {:.0} s", fixed.speed, now.speed, slid(&fixed), slid(&now), now.length);
        }
    }

    /// Every mix saved by hand against Auto's, in beats on each song's grid,
    /// newest saved first. `PROBE_LATEST=<n>` shows only the newest n. Run
    /// with `cargo test -p tonearm-core --lib probe_saved -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_saved() {
        let by_beats = |a: &Analysis, t: f64| (t - a.grid_start as f64) / a.beat();
        let latest = std::env::var("PROBE_LATEST").ok().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
        // The mixes saved on this computer, or with PROBE_REPORTS the
        // corrections of reported mixes from any device, each with what the
        // reports said.
        let pairs: Vec<(String, String, Option<Settings>, String)> = if std::env::var("PROBE_REPORTS").is_ok() {
            let corrections = crate::mix_report::corrections().expect("fetching the corrections (a developer account signed in?)");
            for c in corrections.iter().filter(|c| c.beats_wrong) {
                println!("beats wrong: {} -> {}  {:?} {:?}", c.from, c.to, c.reasons, c.notes);
            }
            corrections
                .into_iter()
                .filter(|c| c.settings.is_some())
                .map(|c| (c.from, c.to, c.settings, format!("reported: {:?} {:?}", c.reasons, c.notes)))
                .collect()
        } else {
            crate::library::transitions().into_iter().map(|(from, to, json)| (from, to, Settings::from_json(&json), String::new())).collect()
        };
        let pairs: Vec<_> = pairs.into_iter().take(latest).collect();
        // Analyses this computer lacks, from the community.
        let ids: Vec<String> = pairs.iter().flat_map(|(a, b, _, _)| [a.clone(), b.clone()]).collect();
        crate::analysis_share::fetch_many(&ids);
        for (from, to, saved, said) in pairs {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else {
                println!("{from} -> {to}: no analysis for a song, skipped");
                continue;
            };
            // An assistant's is nobody's judgement by ear.
            let Some(saved) = saved.filter(|s| !s.assistant) else { continue };
            if !said.is_empty() {
                println!("{said}");
            }
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let length = a.length as f64;
            let (ps, pa) = (plan(saved, Some(&a), length, Some(&b), 8.0), plan(auto, Some(&a), length, Some(&b), 8.0));
            println!(
                "{from} {:.0}bpm -> {to} {:.0}bpm  timing {} bars {} shifts {:.2}/{:.2}",
                a.bpm, b.bpm, saved.timing, saved.bars, saved.out_shift, saved.in_shift
            );
            for (name, p) in [("saved", &ps), ("auto ", &pa)] {
                println!(
                    "  {name} out_at {:?} ({:?} beats) in_from {:.2} ({:.2} beats) length {:.2} ({:.1} old beats)",
                    p.out_at,
                    p.out_at.map(|t| (by_beats(&a, t) * 100.0).round() / 100.0),
                    p.in_from,
                    by_beats(&b, p.in_from),
                    p.length,
                    p.length / a.beat()
                );
            }
            for bars in [16, 8] {
                let t = timing_at(TIMING, &a, length, &b, 8.0, bars, None, most_stretch(auto.ride));
                println!("  way {TIMING} at {bars} bars (out, in, length, end): {:?}", t.map(|t| (t.out_at, t.in_from, t.length, t.out_at + t.length)));
            }
            if let (Some(s), Some(t)) = (ps.out_at, pa.out_at) {
                if std::env::var("PROBE_ALL").is_ok() || (s - t).abs() > 0.05 || (ps.in_from - pa.in_from).abs() > 0.05 || (ps.length - pa.length).abs() > 0.05 {
                    let near = |v: &[f32], c: f64| -> Vec<String> {
                        v.iter().filter(|&&d| (d as f64 - c).abs() < 4.0).map(|d| format!("{d:.2}")).collect()
                    };
                    println!("  old downbeats near: {:?}", near(&a.downbeats, s));
                    println!("  old beats near: {:?}", near(&a.beats, s));
                    println!("  new downbeats from top: {:?}", b.downbeats.iter().take(6).map(|d| format!("{d:.2}")).collect::<Vec<_>>());
                    println!("  new grid_start {:.2} edges start {:.2}", b.grid_start, structure::edges(&b).start);
                    let span = |v: &[f32], x: f64, y: f64| -> Vec<String> {
                        v.iter().filter(|&&d| (d as f64) >= x && (d as f64) <= y).map(|d| format!("{d:.2}")).collect()
                    };
                    println!("  old downbeats {s:.0}..{:.0}: {:?}", s + 40.0, span(&a.downbeats, s - 6.0, s + 40.0));
                    println!("  old beats: {:?}", span(&a.beats, s + 28.0, s + 40.0));
                    for (x, y) in [(s - 4.0, s + 4.0), (s, s + 34.0), (s + 30.0, s + 36.0)] {
                        println!("  old local {x:.1}..{y:.1}: {:?}", a.local(x, y));
                    }
                    println!("  steady part: {:?}", steady_part(&a, t, t + 34.0).map(|p| (p.nearest_beat(t), p.nearest_beat(s), p.beat)));
                    println!("  new beats: {:?}", span(&b.beats, 0.0, 6.0));
                    let e = structure::edges(&b).start;
                    println!("  new local from music start: {:?}", b.local(e, e + 30.0));
                    println!("  new beats after start: {:?}", span(&b.beats, e, e + 12.0));
                    println!("  new downbeats after start: {:?}", span(&b.downbeats, e, e + 30.0));
                    println!("  old latest_end {:.2} edges {:?}", latest_end(&a, length), structure::edges(&a));
                    println!("  old grid_start {:.2} beat {:.4} sections {:?}", a.grid_start, a.beat(),
                        structure::boundaries(&a).iter().filter(|x| (x.time as f64 - s).abs() < 40.0).map(|x| format!("{:.2}@{:.2}", x.time, x.strength)).collect::<Vec<_>>());
                    println!("  new sections first 90 s: {:?}",
                        structure::boundaries(&b).iter().filter(|x| x.time < 90.0).map(|x| format!("{:.2}@{:.2}", x.time, x.strength)).collect::<Vec<_>>());
                    println!("  new music_downbeat {:?} grid_start {:.2} first beats {:?}", music_downbeat(&b), b.grid_start, span(&b.beats, 0.0, 2.0));
                    if let Some(entry) = bass_entry(&b) {
                        let width = pa.length * (a.bpm / b.bpm) as f64;
                        let want = entry - width / 2.0;
                        println!(
                            "  new bass_entry {entry:.2} span {width:.2} want {want:.2} steady part {:?} local {:?}",
                            steady_part(&b, want, want + width).map(|p| (p.nearest_downbeat(want), p.beat)),
                            b.local(want, want + width)
                        );
                    } else {
                        println!("  new bass_entry None");
                    }
                    // The old song's parts from 60 s before the saved mix to
                    // its end, each with its loudness in the three bands.
                    let frames = a.waveform.len() / 3;
                    let fps = frames as f64 / a.length as f64;
                    let level = |x: f64, y: f64| -> [f64; 3] {
                        let (f0, f1) = (((x * fps) as usize).min(frames), ((y * fps) as usize).min(frames));
                        let n = (f1.saturating_sub(f0)).max(1) as f64;
                        let mut sum = [0.0; 3];
                        for f in f0..f1 {
                            for k in 0..3 {
                                sum[k] += a.waveform[f * 3 + k] as f64 / 255.0;
                            }
                        }
                        sum.map(|v| (v / n * 100.0).round() / 100.0)
                    };
                    let mut cuts: Vec<f64> = structure::boundaries(&a).iter().filter(|x| x.time > s - 60.0).map(|x| x.time).collect();
                    cuts.push(a.length as f64);
                    let mut from = s - 60.0;
                    for c in cuts {
                        println!("    old part {from:.2}..{c:.2} bands {:?}", level(from, c));
                        from = c;
                    }
                    for bars in [16, 8] {
                        let t = timing_at(TIMING, &a, length, &b, 8.0, bars, None, most_stretch(auto.ride));
                        println!("  way {TIMING} at {bars} bars: {:?}", t.map(|t| (t.out_at, t.in_from, t.length, t.out_at + t.length)));
                    }
                }
            }
        }
    }

    /// Where every mix saved by hand sits against the songs' sections, next
    /// to Auto's: for each, the old song's section starts (strength 0.3 up)
    /// within a minute of the mix as bars from where it starts, and the new
    /// song's within 20 s of where it plays, as bars from where the mix ends.
    /// `PROBE_LATEST=<n>` shows only the newest n. Run with `cargo test -p
    /// tonearm-core --lib probe_where -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_where() {
        let latest = std::env::var("PROBE_LATEST").ok().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
        let pairs: Vec<_> = crate::library::transitions().into_iter().take(latest).collect();
        for (from, to, json) in pairs {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let Some(saved) = Settings::from_json(&json).filter(|s| !s.assistant) else { continue };
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let length = a.length as f64;
            let (ps, pa) = (plan(saved, Some(&a), length, Some(&b), 8.0), plan(auto, Some(&a), length, Some(&b), 8.0));
            println!("{from} {:.0}bpm -> {to} {:.0}bpm  way {} bars {}", a.bpm, b.bpm, saved.timing, saved.bars);
            let (old_bar, new_bar) = (4.0 * a.beat(), 4.0 * b.beat());
            let old_cuts: Vec<(f64, f32)> = structure::boundaries(&a).iter().map(|x| (x.time as f64, x.strength)).collect();
            let new_cuts: Vec<(f64, f32)> = structure::boundaries(&b).iter().map(|x| (x.time as f64, x.strength)).collect();
            for (name, p) in [("saved", &ps), ("auto ", &pa)] {
                let Some(out_at) = p.out_at else { continue };
                let new_end = p.in_from + p.length * (a.bpm / b.bpm) as f64;
                // Offsets in bars: a section start 1.0 after the mix starts is one bar in.
                let old: Vec<String> = old_cuts
                    .iter()
                    .filter(|(t, s)| *s >= 0.3 && (*t - out_at).abs() < 60.0)
                    .map(|(t, s)| format!("{:+.2}@{s:.1}", (t - out_at) / old_bar))
                    .collect();
                let new: Vec<String> = new_cuts
                    .iter()
                    .filter(|(t, s)| *s >= 0.3 && *t > p.in_from - 20.0 && *t < new_end + 20.0)
                    .map(|(t, s)| format!("{:+.2}@{s:.1}", (t - new_end) / new_bar))
                    .collect();
                println!(
                    "  {name} out_at {out_at:.2} ({:.1} bars from the end, song {:.0} s) in_from {:.2} length {:.2} ({:.0} bars)",
                    (length - out_at) / old_bar,
                    length,
                    p.in_from,
                    p.length,
                    p.length / old_bar
                );
                if std::env::var("PROBE_LISTS").is_ok() {
                    println!("    old sections vs mix start (bars): {old:?}");
                    println!("    new sections vs mix end   (bars): {new:?}");
                }
                // The old song's bass (the low band of its waveform) in the
                // eight seconds before and after the mix starts, and after
                // and before it ends.
                let frames = a.waveform.len() / 3;
                let fps = frames as f64 / a.length as f64;
                let low = |x: f64, y: f64| -> f64 {
                    let (f0, f1) = (((x.max(0.0) * fps) as usize).min(frames), ((y.max(0.0) * fps) as usize).min(frames));
                    let n = f1.saturating_sub(f0).max(1) as f64;
                    (f0..f1).map(|f| a.waveform[f * 3] as f64 / 255.0).sum::<f64>() / n
                };
                let end = out_at + p.length;
                println!(
                    "    old bass {:.2} -> {:.2} across the start, {:.2} -> {:.2} across the end",
                    low(out_at - 8.0, out_at),
                    low(out_at, out_at + 8.0),
                    low(end - 8.0, end),
                    low(end, end + 8.0)
                );
                // Section starts of both songs that fall together in the
                // mix: each in the mix's beats from its start, the closest
                // pair first.
                let settings = if name == "saved" { saved } else { auto };
                if let Some(t) = matched(&settings, &a, length, &b, 8.0, None) {
                    let span = (t.length / t.beat).round() * b.beat();
                    let to_mix = |at: f64, from: f64, width: f64| (at - from) / width * t.length / t.beat;
                    let olds: Vec<f64> = old_cuts.iter().filter(|(_, s)| *s >= 0.7).map(|(c, _)| to_mix(*c, out_at, t.length)).collect();
                    let news: Vec<f64> = new_cuts.iter().filter(|(_, s)| *s >= 0.7).map(|(c, _)| to_mix(*c, p.in_from, span)).collect();
                    let mut pairs: Vec<(f64, f64)> = Vec::new();
                    let beats = t.length / t.beat;
                    for &o in &olds {
                        for &n in &news {
                            if (-1.0..=beats).contains(&o) && (-1.0..=beats).contains(&n) {
                                pairs.push(((o - n).abs(), o));
                            }
                        }
                    }
                    // Where the new song's first firm section starts in the
                    // mix, as a share of it: 0 at the start, 1 at the end.
                    let first_new = news.iter().copied().filter(|n| *n >= 0.0 && *n <= beats).fold(f64::NAN, f64::min);
                    println!("    new song's first section at {:.2} of the mix ({:.1} beats)", first_new / beats, first_new);
                    pairs.sort_by(|x, y| x.0.total_cmp(&y.0));
                    println!(
                        "    sections together: {:?} of {:.0} beats",
                        pairs.iter().take(3).map(|(d, at)| format!("{d:.2} apart at beat {at:.1}")).collect::<Vec<_>>(),
                        beats
                    );
                }
            }
        }
    }

    /// The library's songs whose beats `Analysis::straightened` puts back on
    /// the kick, each with its tempo and some of its beats before and after.
    /// For each saved mix, where the new song's bass first comes in after a
    /// quiet start, and where in the mix the user put it. Run with
    /// `cargo test -p tonearm-core --lib probe_bass -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_bass() {
        for (from, to, json) in crate::library::transitions() {
            let (Some(a), Some(b)) = (crate::library::analysis(&from), crate::library::analysis(&to)) else { continue };
            let Some(saved) = Settings::from_json(&json).filter(|s| !s.assistant) else { continue };
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let length = a.length as f64;
            let (ps, pa) = (plan(saved, Some(&a), length, Some(&b), 8.0), plan(auto, Some(&a), length, Some(&b), 8.0));
            let frames = b.waveform.len() / 3;
            if frames < 100 {
                continue;
            }
            let fps = frames as f64 / b.length as f64;
            let low = |x: f64, y: f64| -> f64 {
                let (f0, f1) = (((x * fps) as usize).min(frames), ((y * fps) as usize).min(frames));
                (f0..f1).map(|f| b.waveform[f * 3] as f64).sum::<f64>() / (f1.saturating_sub(f0)).max(1) as f64 / 255.0
            };
            let bar = 4.0 * b.beat();
            let mut bars: Vec<f64> = (0..(b.length as f64 / bar) as usize).map(|i| low(i as f64 * bar, (i + 1) as f64 * bar)).collect();
            let profile: String = bars.iter().take(24).map(|v| char::from(b"0123456789"[((v * 10.0) as usize).min(9)])).collect();
            bars.sort_by(f64::total_cmp);
            let typical = bars[bars.len() * 3 / 4];
            let span = |p: &crate::mix::Transition| (p.in_from, p.in_from + p.length * crate::mix_editor::incoming_speed(p));
            let (s0, s1) = span(&ps);
            let (a0, a1) = span(&pa);
            // The first bar at full bass after two or more nearly without.
            let lows: Vec<f64> = (0..(b.length as f64 / bar) as usize).map(|i| low(i as f64 * bar, (i + 1) as f64 * bar)).collect();
            let entry = (2..lows.len()).find(|&i| lows[i] >= 0.75 * typical && lows[i - 1] < 0.45 * typical && lows[i - 2] < 0.45 * typical);
            let at = entry.map(|i| i as f64 * bar);
            let share = |x: f64, y: f64| at.map(|t| ((t - x) / (y - x) * 100.0).round());
            println!(
                "{from}->{to} t{} bars {:2} {:?} typ {:.2} lows/bar {profile} entry {:?} | saved new {s0:6.2}..{s1:6.2} at {:?}% | auto {a0:6.2}..{a1:6.2} at {:?}%",
                saved.timing, saved.bars, saved.eq, typical, at.map(|t| (t * 100.0).round() / 100.0), share(s0, s1), share(a0, a1)
            );
        }
    }

    /// `hit_lag` for mixes given as PROBE_LAG=out,in,out_at,in_from,length,speed,bpm,name;...
    /// in each band weighing.
    #[test]
    #[ignore]
    fn probe_lag() {
        for case in std::env::var("PROBE_LAG").unwrap().split(';') {
            let v: Vec<&str> = case.split(',').collect();
            let f = |i: usize| v[i].parse::<f64>().unwrap();
            let out = crate::library::analysis(v[0]).expect("analysis");
            let inn = crate::library::analysis(v[1]).expect("analysis");
            let (out, inn) = (read_as(TIMING, &out), read_as(TIMING, &inn));
            let t = Timing { out_at: f(2), in_from: f(3), length: f(4), speed: f(5), beat: 60.0 / f(6), out_loop: None };
            let mut line = format!("{:<28}", v[7]);
            for (name, bands) in [("low", [1.0, 0.0, 0.0]), ("mid", [0.0, 1.0, 0.0]), ("high", [0.0, 0.0, 1.0]), ("low+mid", [1.0, 1.0, 0.0]), ("all", [1.0, 1.0, 1.0])] {
                let (lag, clear) = hit_lag(&out, &inn, &t, bands).unwrap_or((f64::NAN, 0.0));
                line += &format!(" {name} {:+4.0}ms/{clear:.2}", lag * 1000.0);
            }
            println!("LAG {line}");
        }
    }

    /// Each bar's bass of a new song from a point, and its drop bar:
    /// PROBE_DROP=id,from,bar seconds,bars;...
    #[test]
    #[ignore]
    fn probe_drop() {
        for case in std::env::var("PROBE_DROP").unwrap().split(';') {
            let v: Vec<&str> = case.split(',').collect();
            let f = |i: usize| v[i].parse::<f64>().unwrap();
            let a = crate::library::analysis(v[0]).expect("analysis");
            let lows = bar_bass(&a, f(1), f(2), f(3) as usize);
            println!("DROP {} {}", v[0], lows.iter().map(|l| format!("{l:.0}")).collect::<Vec<_>>().join(" "));
        }
    }

    /// The scoreboard: Auto against mixes judged by ear, PROBE_TRUTH a JSON
    /// list of {name, from, to, out_at, in_from, length}. A mix matches
    /// when Auto starts within a quarter beat of it, brings the new song
    /// in within a quarter of its beat, and lasts within a beat. Also each
    /// Auto length's vocal clash, for why a length was turned down.
    #[test]
    #[ignore]
    fn probe_score() {
        let text = std::fs::read_to_string(std::env::var("PROBE_TRUTH").expect("PROBE_TRUTH")).unwrap();
        let truth: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        // Their synced lyrics, as the player has them, for the voices.
        let client = crate::innertube::Client::new();
        for m in &truth {
            for side in ["from", "to"] {
                let id = m[side].as_str().unwrap();
                let seconds = crate::library::analysis(id).map_or(0.0, |a| a.length);
                let title = m[format!("{side}_title")].as_str().unwrap_or("");
                let artist = m[format!("{side}_artist")].as_str().unwrap_or("");
                if crate::vocals::sung(id).is_none() {
                    let q = crate::lyrics::Query { video_id: id, title, artist, seconds, video: false };
                    crate::lyrics::fetch(&client, &q);
                }
            }
        }
        let mut hits = 0;
        for m in &truth {
            let (from, to) = (m["from"].as_str().unwrap(), m["to"].as_str().unwrap());
            let f = |k: &str| m[k].as_f64().unwrap();
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
                println!("SCORE {:<30} no analysis", m["name"].as_str().unwrap());
                continue;
            };
            let voices = Voices::of(from, to);
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let q = plan_with(auto, Some(&a), a.length as f64, Some(&b), 8.0, Some(&voices));
            let out_at = q.out_at.unwrap_or(a.length as f64 - q.length);
            let (ob, nb) = (a.beat(), b.beat());
            let hit = (out_at - f("out_at")).abs() < ob / 4.0 && (q.in_from - f("in_from")).abs() < nb / 4.0 && (q.length - f("length")).abs() < ob;
            hits += usize::from(hit);
            println!(
                "SCORE {:<30} {} auto {:7.2}/{:6.2}/{:5.2}  target {:7.2}/{:6.2}/{:5.2}  off {:+.1} bars, new {:+.1} beats",
                m["name"].as_str().unwrap(),
                if hit { "HIT " } else { "miss" },
                out_at,
                q.in_from,
                q.length,
                f("out_at"),
                f("in_from"),
                f("length"),
                (out_at - f("out_at")) / (4.0 * ob),
                (q.in_from - f("in_from")) / nb
            );
            // Each Auto length's clash, by the way the mix is found now.
            let (ra, rb) = (read_as(TIMING, &a), read_as(TIMING, &b));
            let mut line = String::new();
            for n in AUTO_LENGTHS.into_iter().chain([AUTO_BARS]) {
                match timing_at(TIMING, &ra, a.length as f64, &rb, 8.0, n, Some(&voices), most_stretch(auto.ride)) {
                    Ok(t) => line += &format!(" {n}bars@{:.2}+{:.1} clash {:.2} ({:.1}s) loop {}", t.out_at, t.length, voices.clash(&t), voices.clash(&t) * t.length, t.out_loop.is_some()),
                    Err(_) => line += &format!(" {n}bars: none"),
                }
            }
            println!("      known {}{line}", voices.known());
            println!(
                "      kick eighth: old {:?} new {:?}",
                ra.kick_eighth(out_at - 8.0, out_at + q.length.max(8.0)),
                rb.kick_eighth(q.in_from, q.in_from + q.length.max(20.0))
            );
            if let Ok(c) = chosen(TIMING, &ra, a.length as f64, &rb, 8.0, 0, Some(&voices), most_stretch(auto.ride)) {
                let p = on_phrase_lines(&ra, a.length as f64, &rb, c);
                println!(
                    "      chosen {:.2}+{:.2} in {:.2}, on phrase {:.2}, old length {:.2} latest_end {:.2} edges {:?} last beat {:?} fades {:?}",
                    c.out_at,
                    c.length,
                    c.in_from,
                    p.out_at,
                    a.length,
                    latest_end(&ra, a.length as f64),
                    structure::edges(&ra),
                    ra.beats.last(),
                    structure::boundaries(&ra).iter().rev().take(3).map(|s| (s.time, s.strength)).collect::<Vec<_>>()
                );
            }
        }
        println!("SCORE total {hits} of {}", truth.len());
    }

    /// The scoreboard of step 3 (docs/automix-plan.md): every lesson the
    /// developer accounts sent, scored against Auto as it plans now, the
    /// held-back third apart from the rest. A fix counts as a hit when Auto
    /// matches its exact times as `probe_score` judges; a "good" rating
    /// when Auto still plays the mix that was rated. The newest lesson per
    /// pair and kind wins. Needs the account signed in on this computer,
    /// and both songs analysed here.
    #[test]
    #[ignore]
    fn probe_lessons() {
        use std::collections::HashMap;
        let lessons = crate::mix_lessons::fetch_all().expect("lessons");
        let mut newest: HashMap<(String, String, String), &serde_json::Value> = HashMap::new();
        for l in &lessons {
            let key = |k: &str| l[k].as_str().unwrap_or_default().to_string();
            newest.insert((key("kind"), key("from"), key("to")), l);
        }
        // (hits, scored) for the trained part and the held-back one.
        let mut board = [[0usize; 2]; 2];
        let mut ratings: HashMap<String, usize> = HashMap::new();
        for ((kind, from, to), l) in &newest {
            let held = l["held_back"].as_bool().unwrap_or(false);
            if kind == "rating" {
                *ratings.entry(l["rating"].as_str().unwrap_or("?").to_string()).or_default() += 1;
            }
            // What the lesson says is right: a fix's exact times, or the
            // mix heard when it was rated good.
            let truth = match (kind.as_str(), l["rating"].as_str()) {
                ("fix", _) => {
                    let at = &l["picked"]["at"];
                    at["out"].as_f64().zip(at["in"].as_f64()).zip(at["length"].as_f64()).map(|((o, i), n)| (o, i, n))
                }
                ("rating", Some("good")) => {
                    let p = &l["played"];
                    p["out_at"].as_f64().zip(p["in_from"].as_f64()).zip(p["length"].as_f64()).map(|((o, i), n)| (o, i, n))
                }
                _ => None,
            };
            let Some((out_at, in_from, length)) = truth else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else {
                println!("LESSON {kind:<6} {from} -> {to}: no analysis here");
                continue;
            };
            let voices = Voices::of(from, to);
            let auto = Settings::auto(Some(&a), Some(&b), true);
            let q = plan_with(auto, Some(&a), a.length as f64, Some(&b), 8.0, Some(&voices));
            let auto_out = q.out_at.unwrap_or(a.length as f64 - q.length);
            let (ob, nb) = (a.beat(), b.beat());
            let hit = (auto_out - out_at).abs() < ob / 4.0 && (q.in_from - in_from).abs() < nb / 4.0 && (q.length - length).abs() < ob;
            let side = usize::from(held);
            board[side][0] += usize::from(hit);
            board[side][1] += 1;
            println!(
                "LESSON {kind:<6} {} {from} -> {to}{} auto {auto_out:7.2}/{:6.2}/{:5.2} truth {out_at:7.2}/{in_from:6.2}/{length:5.2}",
                if hit { "HIT " } else { "miss" },
                if held { " (held back)" } else { "" },
                q.in_from,
                q.length,
            );
        }
        println!("LESSONS {} sent, ratings {ratings:?}", lessons.len());
        println!("SCORE trained {} of {}", board[0][0], board[0][1]);
        println!("SCORE held back {} of {}", board[1][0], board[1][1]);
    }

    /// `Analysis::pulse` in 8 s steps: PROBE_PULSE=id@from-to;id@from-to.
    #[test]
    #[ignore]
    fn probe_pulse() {
        for part in std::env::var("PROBE_PULSE").unwrap().split(';') {
            let (id, span) = part.split_once('@').unwrap();
            let (from, to) = span.split_once('-').unwrap();
            let (from, to): (f64, f64) = (from.parse().unwrap(), to.parse().unwrap());
            let a = crate::library::analysis(id).expect("analysis");
            let a = a.straightened().unwrap_or(a);
            let mut t = from;
            let mut line = Vec::new();
            while t < to {
                line.push(format!("{t:.0}:{}", a.pulse(t, t + 8.0).map_or("-".into(), |p| format!("{p:.1}"))));
                t += 8.0;
            }
            println!("{id}: {}", line.join(" "));
        }
    }

    /// Every tracked beat and downbeat of PROBE_ID, one per line, for
    /// checking against the audio elsewhere.
    #[test]
    #[ignore]
    fn probe_beats() {
        let id = std::env::var("PROBE_ID").unwrap();
        let a = crate::library::analysis(&id).expect("analysis"); let a = a.straightened().unwrap_or(a);
        for t in &a.beats {
            println!("B {t:.4}");
        }
        for t in &a.downbeats {
            println!("D {t:.4}");
        }
    }

    /// The tracked beats of PROBE_ID from PROBE_FROM for PROBE_SECONDS, against
    /// one straight grid through them: its beat, and how far each stretch of
    /// beats sits off it (a song speeding up shows a curve).
    #[test]
    #[ignore]
    fn probe_tempo() {
        let id = std::env::var("PROBE_ID").unwrap();
        let from: f64 = std::env::var("PROBE_FROM").unwrap().parse().unwrap();
        let span: f64 = std::env::var("PROBE_SECONDS").unwrap().parse().unwrap();
        let a = crate::library::analysis(&id).expect("analysis");
        let beats: Vec<f64> = a.beats.iter().map(|&t| t as f64).filter(|t| (from..=from + span).contains(t)).collect();
        let n = beats.len() as f64;
        let (mk, mt) = (beats.len() as f64 / 2.0 - 0.5, beats.iter().sum::<f64>() / n);
        let (mut kk, mut kt) = (0.0, 0.0);
        for (k, t) in beats.iter().enumerate() {
            kk += (k as f64 - mk).powi(2);
            kt += (k as f64 - mk) * (t - mt);
        }
        let beat = kt / kk;
        println!("{id} {from:.1}..{:.1}: {} beats, fitted beat {:.5} = {:.3} bpm (song says {:.2})", from + span, beats.len(), beat, 60.0 / beat, a.bpm);
        for chunk in beats.chunks(8).enumerate() {
            let offs: Vec<f64> = chunk.1.iter().enumerate().map(|(i, t)| (t - (mt + beat * ((chunk.0 * 8 + i) as f64 - mk))) * 1000.0).collect();
            println!("  beats from {:.2}: off grid ms {:?}", chunk.1[0], offs.iter().map(|o| o.round() as i64).collect::<Vec<_>>());
        }
    }

    /// Where the bass jumps within the beat, around PROBE_AT in PROBE_ID:
    /// the sum of its rises in 8 places across the local beat, place 0
    /// on the tracked beats. A kick on the beats peaks at 0.
    #[test]
    #[ignore]
    fn probe_phase() {
        let id = std::env::var("PROBE_ID").unwrap();
        let a = crate::library::analysis(&id).expect("analysis");
        let frames = a.waveform.len() / 3;
        let fps = frames as f64 / a.length as f64;
        for at in std::env::var("PROBE_AT").unwrap().split(',').map(|t| t.parse::<f64>().unwrap()) {
            let g = a.local(at - 8.0, at + 8.0).unwrap();
            let mut bins = [0.0f64; 8];
            let near: Vec<f64> = a.beats.iter().map(|&t| t as f64).filter(|t| (t - at).abs() <= 8.0).collect();
            for &t in &near {
                for (k, bin) in bins.iter_mut().enumerate() {
                    // A waveform point is two analysis frames (128 samples at
                    // 11025 Hz each, timed by the centre of 1024 as beats are).
                    let at = t + g.beat * k as f64 / 8.0;
                    let f = (((at - 0.0245) * 11_025.0 - 512.0) / 256.0).round().max(0.0) as usize;
                    if f >= 1 && f < frames {
                        *bin += (a.waveform[f * 3] as f64 - a.waveform[(f - 1) * 3] as f64).max(0.0);
                    }
                }
            }
            let most = bins.iter().cloned().fold(1.0, f64::max);
            let bar: Vec<String> = bins.iter().map(|b| format!("{:>3.0}", b / most * 100.0)).collect();
            println!("{id} at {at:.0}: beat {:.3} fps {fps:.1} beats {} bass rise by eighth of a beat [{}]", g.beat, near.len(), bar.join(" "));
        }
    }

    /// Run with `cargo test -p tonearm-core --lib probe_slips -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_slips() {
        for (id, _) in crate::library::analyses_after(0, (0, ""), 100_000) {
            if std::env::var("PROBE_ID").is_ok_and(|p| p != id) { continue; } let Some(a) = crate::library::analysis(&id) else { continue };
            let newest = std::env::var("PROBE_NEWEST").is_ok();
            let Some(b) = (if newest { a.straightened() } else { a.straightened_by(std::env::var("PROBE_EXACT").is_ok()) }) else { continue };
            let some: Vec<String> = b.beats.iter().step_by(8).map(|t| format!("{t:.3}")).collect();
            println!("SLIP {id} {:.3} {:.2} {:.3} {:.3} {}", a.bpm, a.bpm_confidence, a.grid_start, b.grid_start, some.join(","));
        }
    }

    /// Looks at the mix between two songs in this computer's library. Run
    /// with `PROBE_FROM=<id> PROBE_TO=<id> cargo test probe_mix -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_mix() {
        let (from, to) = (std::env::var("PROBE_FROM").unwrap(), std::env::var("PROBE_TO").unwrap());
        let (a, b) = (crate::library::analysis(&from).unwrap(), crate::library::analysis(&to).unwrap());
        let length = a.length as f64;
        let (settings, plan) = plan_between(&from, &to, true, Some(&a), length, Some(&b), 8.0, None);
        println!("settings {settings:?}");
        println!("plan out_at {:?} in_from {:.3} length {:.3}", plan.out_at, plan.in_from, plan.length);
        println!("why not matched: {:?}", why_unmatched(Some(&a), length, Some(&b), 8.0, 0));
        for end in [214.0, 206.0, 198.0, 190.0, 180.0, 170.0, 150.0, 120.0] {
            let g = a.local(end - 8.0, end);
            println!(
                "out local {end:.0}: {}",
                g.map_or("none".to_string(), |g| format!(
                    "beat {:.4} ({:.2} bpm, global {:.2}) conf {:.2} on {} beats",
                    g.beat,
                    60.0 / g.beat,
                    a.bpm,
                    g.confidence,
                    g.beats
                ))
            );
        }
        let g = b.local(0.0, 8.0);
        println!("in local 0-8: {:?}", g);
        for (name, song, times) in [("out", &a, [170.0, 178.7, 187.9, 197.0, 204.2]), ("in", &b, [1.6, 7.9, 13.6, 27.1, 36.8])] {
            for t in times {
                let g = song.local(t, t + 9.0);
                println!(
                    "{name} steady stretch {t:.1}-{:.1}: {}",
                    t + 9.0,
                    g.map_or("none".to_string(), |g| format!("conf {:.2} on {} beats, beat {:.4}", g.confidence, g.beats, g.beat))
                );
            }
        }
        println!("edges out {:?} in {:?}", structure::edges(&a), structure::edges(&b));
        println!(
            "steady out {} (conf {:.2}, {} beats) in {} (conf {:.2}, {} beats); last beat {:.1}s of {:.1}s",
            a.steady(),
            a.bpm_confidence,
            a.beats.len(),
            b.steady(),
            b.bpm_confidence,
            b.beats.len(),
            a.beats.last().copied().unwrap_or(0.0),
            a.length
        );
        println!("edges out {:?} in {:?}", structure::edges(&a), structure::edges(&b));
        let show = |name: &str, a: &Analysis| {
            let found: Vec<String> = structure::boundaries(a).iter().map(|b| format!("{:.1}s({:.2})", b.time, b.strength)).collect();
            println!("sections {name}: {}", found.join(" "));
        };
        show("out", &a);
        show("in", &b);
        // Where a time falls among the beats and found bars of a song.
        let place = |a: &Analysis, t: f64| {
            let beat = a.beats.iter().map(|&x| x as f64).min_by(|x, y| (x - t).abs().total_cmp(&(y - t).abs())).unwrap();
            let down = a.downbeats.iter().map(|&x| x as f64).min_by(|x, y| (x - t).abs().total_cmp(&(y - t).abs())).unwrap_or(f64::NAN);
            // Tracked beats between the nearest found downbeat at or before the beat and the beat.
            let earlier = a.downbeats.iter().map(|&x| x as f64).filter(|&d| d <= beat + 0.05).last().unwrap_or(f64::NAN);
            let k = a.beats.iter().filter(|&&x| (x as f64) >= earlier - 0.05 && (x as f64) < beat - 0.05).count();
            format!("t {t:.3}: nearest beat {beat:.3} ({:+.3}), nearest found downbeat {down:.3} ({:+.3}), beat {} of the bar", beat - t, down - t, k + 1)
        };
        if let Some(at) = plan.out_at {
            println!("OUT {}", place(&a, at));
        }
        println!("IN  {}", place(&b, plan.in_from));
        println!("out grid_start {:.3} bpm {:.2}; in grid_start {:.3} bpm {:.2}", a.grid_start, a.bpm, b.grid_start, b.bpm);
    }
}
