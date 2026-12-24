//! Plain editor data and operations for playlist transitions.
//!
//! The desktop and phone draw this data themselves. In particular, the
//! picture is returned as SVG path strings so the core has no UI dependency.

use crate::analysis::Analysis;
use crate::mix::{Param, Side, Transition, Vocals};
use crate::transition::{self, Fixed, Preset, Settings, VOCAL_CHOICES};

pub const PICTURE_WIDTH: f64 = 340.0;
pub const PICTURE_HEIGHT: f64 = 230.0;
const STEPS: usize = 170;
const FREE_STEP: f64 = 0.5;
const VOCALS_COLOUR: u32 = 0xffff_7ab6;

#[derive(Clone, Debug, PartialEq)]
pub struct SongInfo {
    pub bpm: String,
    pub camelot: String,
    pub key_color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub title: String,
    pub options: Vec<String>,
    pub selected: usize,
    pub accent: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub out_wave: u32,
    pub in_wave: u32,
    pub low: u32,
    pub volume: u32,
    pub bass: u32,
    pub filter: u32,
    pub effect: u32,
    pub looping: u32,
    pub vocals: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub card_from: f32,
    pub card_to: f32,
    pub span: f32,
    pub out_wave: String,
    pub out_low: String,
    pub in_wave: String,
    pub in_low: String,
    pub volume: String,
    pub bass: String,
    pub filter: String,
    pub effect: String,
    /// The box over the song going out for the part of it that loops, and
    /// the faint copies of it the rest of the mix repeats it through.
    pub loop_first: String,
    pub loop_rest: String,
    /// A bar under each stretch each song sings, drawn over the same three
    /// pictures as its waveform.
    pub out_sung: String,
    pub in_sung: String,
    /// Where the old song's singing stops and the new one's starts, 0 to 1
    /// across the picture. None where a song keeps its singing.
    pub out_sung_until: Option<f32>,
    pub in_sung_from: Option<f32>,
    pub bars: String,
    pub beats: String,
    /// The line down the middle, the mix's turning point.
    pub centre: String,
    pub left: f64,
    pub right: f64,
    pub in_speed: f64,
    /// Seconds of the transition between the beat lines a dragged song
    /// snaps to.
    pub step: f64,
    pub out_start: f64,
    pub in_from: f64,
    /// Each song's own beats as drawn, x in picture units and the beat's
    /// number from a bar's start: the marks shown while it is dragged.
    pub out_marks: Vec<(f32, i32)>,
    pub in_marks: Vec<(f32, i32)>,
    pub palette: Palette,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorData {
    pub presets: Vec<String>,
    pub preset_selected: i32,
    pub choices: Vec<Choice>,
    pub changed: bool,
    pub can_beatmatch: bool,
    pub why_unmatched: String,
    pub beatmatch: bool,
    pub key_lock: bool,
    pub from: SongInfo,
    pub to: SongInfo,
    pub picture: Picture,
}

/// Key colour on the Camelot wheel, paler for the major keys.
pub fn key_color(camelot: &str) -> u32 {
    let number: f32 = camelot.trim_end_matches(['A', 'B']).parse().unwrap_or(1.0);
    let hue = (number - 1.0) * 30.0;
    let light = if camelot.ends_with('B') { 0.78 } else { 0.68 };
    let (r, g, b) = hsl(hue, 0.65, light);
    0xff00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn hsl(hue: f32, saturation: f32, light: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = light - c / 2.0;
    let (r, g, b) = match (hue / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let byte = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (byte(r), byte(g), byte(b))
}

pub fn song_info(analysis: Option<&Analysis>) -> SongInfo {
    let camelot = analysis
        .filter(|a| a.key_confidence >= 0.4)
        .and_then(Analysis::camelot)
        .unwrap_or_default();
    SongInfo {
        bpm: analysis
            .filter(|a| a.bpm > 0.0)
            .map(|a| format!("{:.0} BPM", a.bpm))
            .unwrap_or_default(),
        key_color: key_color(&camelot),
        camelot,
    }
}

pub fn picture_data(
    plan: &Transition,
    out_length: f64,
    out: Option<&Analysis>,
    inn: Option<&Analysis>,
    snap_step: f64,
) -> Picture {
    Picture::new(plan, out_length, out, inn, snap_step, &transition::Voices::default(), PICTURE_WIDTH)
}

pub fn incoming_speed(plan: &Transition) -> f64 {
    in_speed(plan)
}

pub fn drag_step(
    settings: &Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    inn_side: bool,
) -> f64 {
    let beat = transition::drag_step(settings, out, out_length, inn, seconds, inn_side);
    if beat > 0.0 { beat } else { FREE_STEP }
}

/// Seconds of the song going out a transition's preview plays before the mix.
pub const PREVIEW_LEAD: f64 = 5.0;

/// Where a transition's preview starts and what the editor's picture of it
/// holds, the same on both apps.
pub struct PreviewRun {
    /// Where the mix starts in the song going out, in seconds.
    pub out_start: f64,
    /// Where the preview starts in it, `PREVIEW_LEAD` earlier.
    pub start: f64,
    pub in_from: f64,
    pub in_speed: f64,
    /// The picture's span, in seconds of the transition.
    pub left: f64,
    pub right: f64,
}

/// Plans `chosen` as the player will, voices and all, so the preview
/// starts just before the mix it plays.
pub fn preview_run(
    chosen: Settings,
    out: Option<&Analysis>,
    length: f64,
    inn: Option<&Analysis>,
    mix_length: f64,
    voices: Option<&transition::Voices>,
) -> PreviewRun {
    let plan = transition::plan_with(chosen, out, length, inn, mix_length, voices);
    let out_start = plan.out_at.unwrap_or(length - plan.length);
    let picture = picture_data(&plan, length, out, inn, drag_step(&chosen, out, length, inn, mix_length, false));
    PreviewRun {
        out_start,
        start: (out_start - PREVIEW_LEAD).max(0.0),
        in_from: plan.in_from,
        in_speed: picture.in_speed,
        left: picture.left,
        right: picture.right,
    }
}

pub fn editor_data(
    settings: Settings,
    saved: Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    snap_step: f64,
    voices: Option<&transition::Voices>,
    mapped: &transition::Voices,
) -> EditorData {
    editor_data_at(settings, saved, out, out_length, inn, seconds, snap_step, voices, mapped, PICTURE_WIDTH)
}

/// `editor_data` with the picture drawn `width` units across (it is always
/// `PICTURE_HEIGHT` tall), for a picture shown wider than 340 by 230: its
/// paths keep their shape when drawn, so they are drawn at the shape shown.
pub fn editor_data_at(
    settings: Settings,
    saved: Settings,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    snap_step: f64,
    voices: Option<&transition::Voices>,
    mapped: &transition::Voices,
    width: f64,
) -> EditorData {
    use transition::*;
    let why_unmatched =
        transition::why_unmatched_riding(out, out_length, inn, seconds, settings.bars, settings.ride).unwrap_or_default();
    // As it will play: a mix not dragged keeps the voices apart.
    let plan = transition::plan_with(settings, out, out_length, inn, seconds, voices);
    let picture = Picture::new(&plan, out_length, out, inn, snap_step, mapped, width);
    let choices = vec![
        choice("Length", &LENGTH_CHOICES, settings.bars, 0xff8a_8a92),
        choice("Volume", &VOLUME_CHOICES, settings.volume, 0xff4f_b3ff),
        choice("EQ", &EQ_CHOICES, settings.eq, 0xfff5_c542),
        choice("Filter", &FILTER_CHOICES, settings.filter, 0xffc5_8af9),
        choice("Effects", &EFFECT_CHOICES, settings.effect, 0xffe8_e8ec),
        choice("Looping", &LOOP_CHOICES, settings.looping, 0xffff_9f43),
        vocals_choice(&settings, mapped),
    ];
    EditorData {
        presets: Preset::OFFERED.iter().map(|p| p.name().to_string()).collect(),
        preset_selected: Preset::OFFERED.iter().position(|p| *p == settings.preset).map_or(-1, |i| i as i32),
        choices,
        changed: settings != saved,
        can_beatmatch: why_unmatched.is_empty(),
        why_unmatched,
        beatmatch: settings.beatmatch,
        key_lock: settings.key_lock,
        from: song_info(out),
        to: song_info(inn),
        picture,
    }
}

/// The places in `VOCAL_CHOICES` the editor offers: those that take singing
/// out of songs with a better vocals map alone, and the one it has now.
fn vocal_offers(settings: &Settings, mapped: &transition::Voices) -> Vec<usize> {
    let now = transition::vocal_choice(settings.vocals);
    (0..VOCAL_CHOICES.len()).filter(|&i| i == now || can_lose(VOCAL_CHOICES[i].0, mapped)).collect()
}

/// Whether every song `vocals` takes the singing out of has a better vocals
/// map.
pub fn can_lose(vocals: Vocals, mapped: &transition::Voices) -> bool {
    (vocals.out_until.is_none() || mapped.out.is_some()) && (vocals.in_from.is_none() || mapped.inn.is_some())
}

/// With nothing to choose, its one option says why.
fn vocals_choice(settings: &Settings, mapped: &transition::Voices) -> Choice {
    let offers = vocal_offers(settings, mapped);
    let options = match offers[..] {
        [_] => vec!["Needs Enhanced vocals".to_string()],
        _ => offers.iter().map(|&i| VOCAL_CHOICES[i].1.to_string()).collect(),
    };
    let now = transition::vocal_choice(settings.vocals);
    Choice { title: "Vocals".into(), options, selected: offers.iter().position(|&i| i == now).unwrap_or(0), accent: VOCALS_COLOUR }
}

fn choice<T: Copy + PartialEq>(title: &str, values: &[(T, &str)], selected: T, accent: u32) -> Choice {
    Choice {
        title: title.to_string(),
        options: values.iter().map(|(_, label)| (*label).to_string()).collect(),
        selected: transition::index_of(values, selected),
        accent,
    }
}

pub fn pick_preset(
    mut settings: Settings,
    index: usize,
    out: Option<&Analysis>,
    inn: Option<&Analysis>,
) -> Result<Settings, String> {
    let preset = *Preset::OFFERED.get(index).ok_or_else(|| "Unknown transition preset".to_string())?;
    let bars = settings.bars;
    settings = if preset == Preset::Auto {
        Settings::auto(out, inn, true)
    } else {
        Settings::preset(preset)
    };
    settings.bars = bars;
    Ok(settings)
}

/// The parts of `pick_choice`, in the order `editor_data` lists the choices.
/// Callers use these names, not numbers, so a menu can't change another's.
pub const CHOICE_LENGTH: usize = 0;
pub const CHOICE_VOLUME: usize = 1;
pub const CHOICE_EQ: usize = 2;
pub const CHOICE_FILTER: usize = 3;
pub const CHOICE_EFFECT: usize = 4;
pub const CHOICE_LOOP: usize = 5;
pub const CHOICE_VOCALS: usize = 6;

pub fn pick_choice(mut settings: Settings, part: usize, index: usize) -> Result<Settings, String> {
    use transition::*;
    fn at<T: Copy>(values: &[(T, &str)], index: usize) -> Result<T, String> {
        values.get(index).map(|(value, _)| *value).ok_or_else(|| "Unknown transition choice".to_string())
    }
    match part {
        // A length of its own is a choice like the others: it makes the
        // transition custom, so it is kept when saved and not read as Auto.
        CHOICE_LENGTH => {
            settings.bars = at(&LENGTH_CHOICES, index)?;
            settings.preset = Preset::Custom;
            // A fix holds the old length: the new one places itself by the
            // shifts, to the beat.
            settings.fixed = None;
        }
        CHOICE_VOLUME => {
            settings.volume = at(&VOLUME_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        CHOICE_EQ => {
            settings.eq = at(&EQ_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        CHOICE_FILTER => {
            settings.filter = at(&FILTER_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        CHOICE_EFFECT => {
            settings.effect = at(&EFFECT_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        CHOICE_LOOP => {
            settings.looping = at(&LOOP_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        CHOICE_VOCALS => {
            settings.vocals = at(&VOCAL_CHOICES, index)?;
            settings.preset = Preset::Custom;
        }
        _ => return Err("Unknown transition choice".into()),
    }
    settings.assistant = false;
    Ok(settings)
}

/// `pick_choice` for the Vocals menu, which lists only what the songs can do.
pub fn pick_vocals(settings: Settings, index: usize, mapped: &transition::Voices) -> Result<Settings, String> {
    let offered = vocal_offers(&settings, mapped).get(index).copied();
    pick_choice(settings, CHOICE_VOCALS, offered.ok_or("Unknown transition choice")?)
}

/// Moves where the old song's singing stops (`side` 0) or the new one's
/// starts to `at`, 0 to 1 through the mix.
pub fn move_vocals(mut settings: Settings, side: usize, at: f64) -> Settings {
    let point = if side == 0 { &mut settings.vocals.out_until } else { &mut settings.vocals.in_from };
    if point.is_some() && at.is_finite() {
        *point = Some(at.clamp(0.0, 1.0));
        settings.preset = Preset::Custom;
        settings.assistant = false;
    }
    settings
}

/// Moves the mix so it starts `out_at` seconds into the song going out, and
/// the song coming in starts `in_from` seconds into itself, each on the
/// nearest beat as a drag would land. None leaves that side where it is.
pub fn place(
    mut settings: Settings,
    out_at: Option<f64>,
    in_from: Option<f64>,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    voices: Option<&transition::Voices>,
) -> Result<Settings, String> {
    for (side, wanted) in [(0, out_at), (1, in_from)] {
        let Some(wanted) = wanted else { continue };
        let plan = transition::plan_with(settings, out, out_length, inn, seconds, voices);
        let by = if side == 0 {
            wanted - plan.out_at.unwrap_or(out_length - plan.length)
        } else {
            (wanted - plan.in_from) / in_speed(&plan)
        };
        settings = drag(settings, side, by, false, out, out_length, inn, seconds, voices)?;
    }
    Ok(settings)
}

/// Moves one song of the mix, the old one with `side` 0, by `delta`
/// seconds of the mix: to the nearest beat line, or by exactly that with
/// `exact` (Shift held, or the phone's fine arrows) for a mix a hair off.
/// A beat matched mix is then fixed at the song times it plays at
/// (`Settings::fixed`), any fine offset it had kept through beat drags;
/// its shifts, for older versions, only ever move by whole beats.
pub fn drag(
    settings: Settings,
    side: usize,
    delta: f64,
    exact: bool,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    voices: Option<&transition::Voices>,
) -> Result<Settings, String> {
    if side > 1 {
        return Err("Unknown transition side".into());
    }
    let by_beats = Settings { fixed: None, ..settings };
    let Some(heard) = transition::fixed_with(&settings, out, out_length, inn, seconds, voices) else {
        // Not beat matched: by its shifts, which have no beat to snap to.
        return drag_by_beats(by_beats, side, delta, out, out_length, inn, seconds, voices);
    };
    // Fine moves leave the shifts on the beat they were.
    let beats = if exact { 0.0 } else { delta };
    let mut moved = drag_by_beats(by_beats, side, beats, out, out_length, inn, seconds, voices)?;
    let before = transition::fixed_with(&by_beats, out, out_length, inn, seconds, voices);
    let after = transition::fixed_with(&moved, out, out_length, inn, seconds, voices);
    let fixed = match (before, after) {
        // Where the beat drag put it, with the fine offset it had there.
        (Some(before), Some(after)) => Fixed {
            out_at: after.out_at + heard.out_at - before.out_at,
            in_from: after.in_from + heard.in_from - before.in_from,
            ..after
        },
        // The songs' analyses no longer find the mix the shifts count
        // from: the fix moves by whole beats of its own.
        _ => {
            let step = if side == 0 { heard.beat } else { heard.beat * heard.speed };
            nudged(heard, side, transition::snap(beats, step), out_length)
        }
    };
    let fine = if exact { delta } else { 0.0 };
    moved.fixed = Some(nudged(fixed, side, fine, out_length));
    Ok(moved)
}

/// `fixed` with one song moved by `delta` seconds of the mix, kept within
/// where the songs can go, as a drag of the shifts is.
fn nudged(mut fixed: Fixed, side: usize, delta: f64, out_length: f64) -> Fixed {
    if side == 0 {
        fixed.out_at += delta;
    } else {
        fixed.in_from += delta * fixed.speed;
    }
    fixed.out_at = fixed.out_at.clamp(0.0, transition::latest_out(out_length, fixed.length));
    fixed.in_from = fixed.in_from.max(transition::earliest_in(fixed.length, fixed.speed));
    fixed
}

/// `drag` by the shifts alone, to the nearest beat line where the songs
/// beat match.
fn drag_by_beats(
    mut settings: Settings,
    side: usize,
    delta: f64,
    out: Option<&Analysis>,
    out_length: f64,
    inn: Option<&Analysis>,
    seconds: f64,
    voices: Option<&transition::Voices>,
) -> Result<Settings, String> {
    let plan = transition::plan_with(settings, out, out_length, inn, seconds, voices);
    // Dragged from where it was shown: counted from that way of timing.
    settings.timing = settings.anchor();
    // The first drag of a mix the voices moved: counted from where it was
    // shown, not from where it would be without them, so it doesn't jump.
    // Shifts always count from the mix found without voices, so lyrics
    // learned later never move a mix dragged by hand.
    if settings.out_shift == 0.0 && settings.in_shift == 0.0 && plan.out_at.is_some() {
        // An Auto length chosen to keep the voices apart stays as shown:
        // the drag counts without voices, which would choose again.
        if settings.bars == 0 {
            let as_shown = transition::LENGTH_CHOICES
                .iter()
                .map(|&(bars, _)| bars)
                .filter(|&bars| bars > 0)
                .map(|bars| {
                    let length = transition::plan(Settings { bars, ..settings }, out, out_length, inn, seconds).length;
                    (bars, (length - plan.length).abs())
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((bars, off)) = as_shown {
                if off < 0.05 {
                    settings.bars = bars;
                }
            }
        }
        let plain = transition::plan(settings, out, out_length, inn, seconds);
        if let (Some(shown), Some(bare)) = (plan.out_at, plain.out_at) {
            settings.out_shift = shown - bare;
            settings.in_shift = plan.in_from - plain.in_from;
        }
    }
    let speed = plan
        .lanes
        .iter()
        .find(|lane| lane.side == Side::In && lane.param == Param::Speed)
        .and_then(|lane| lane.value(0.0))
        .unwrap_or(1.0) as f64;
    let step = drag_step(&settings, out, out_length, inn, seconds, side == 1);
    // By whole beats from where it was, as the editor shows it snapping to
    // the beat lines while dragged, so it stays where it was let go.
    if side == 0 {
        settings.out_shift += transition::snap(delta, step);
    } else {
        settings.in_shift += transition::snap(delta * speed, step);
    }
    // Past where a song can go (see `transition::latest_out` and
    // `earliest_in`), the mix stops there: keep only the drag that moved it,
    // so the arrows move it straight back rather than first using up the
    // rest. A beat's leeway, as the plan lands on the nearest beat.
    let beat = drag_step(&settings, out, out_length, inn, seconds, side == 1);
    let moved = transition::plan(settings, out, out_length, inn, seconds);
    if side == 0 {
        let zero = transition::plan(Settings { out_shift: 0.0, ..settings }, out, out_length, inn, seconds);
        if let (Some(m), Some(z)) = (moved.out_at, zero.out_at) {
            let asked = z + settings.out_shift;
            if asked > transition::latest_out(out_length, moved.length) + beat || asked < -beat {
                settings.out_shift = m - z;
            }
        }
    } else {
        let zero = transition::plan(Settings { in_shift: 0.0, ..settings }, out, out_length, inn, seconds);
        let asked = zero.in_from + settings.in_shift;
        if asked < transition::earliest_in(moved.length, in_speed(&moved)) - beat {
            settings.in_shift = moved.in_from - zero.in_from;
        }
    }
    settings.preset = Preset::Custom;
    settings.assistant = false;
    Ok(settings)
}

pub fn toggle_beatmatch(mut settings: Settings, can_beatmatch: bool) -> Settings {
    if can_beatmatch {
        settings.beatmatch = !settings.beatmatch;
        settings.preset = Preset::Custom;
        settings.assistant = false;
    }
    settings
}

pub fn toggle_key_lock(mut settings: Settings, can_beatmatch: bool) -> Settings {
    if can_beatmatch && settings.beatmatch {
        settings.key_lock = !settings.key_lock;
        settings.preset = Preset::Custom;
        settings.assistant = false;
    }
    settings
}

/// Seconds shown either side of the transition, as Spotify's editor has it:
/// the transition fills nearly the whole picture (about 15 of 350 pixels
/// each side), so its beat and bar lines sit where Spotify's do.
fn margin(length: f64) -> f64 {
    // The same share of the picture whatever the length, so the card is as
    // wide at two bars as at sixteen; a cut, hardly any length at all, keeps
    // a margin of its own.
    if length < 1.0 { 0.25 } else { length * 0.046 }
}

/// Seconds of the song going out that have played `t` seconds into the mix.
/// The picture is drawn in them rather than in the clock's: where the tempo
/// is ridden the old song plays faster or slower on the way, so its beats
/// stay evenly spaced, the new song's beats sit on them, and the middle of
/// the picture is the middle of the music, where the effects turn.
pub(crate) fn song_time(plan: &Transition, t: f64) -> f64 {
    plan.played(Side::Out, t)
}

/// The line down the middle of the picture: the turning point of the mix,
/// which the effects turn on.
fn centre(w: f64) -> String {
    let x = w / 2.0;
    format!("M {x:.1} 0 L {x:.1} {PICTURE_HEIGHT} ")
}

impl Picture {
    fn new(
        plan: &Transition,
        out_length: f64,
        out: Option<&Analysis>,
        inn: Option<&Analysis>,
        snap_step: f64,
        mapped: &transition::Voices,
        w: f64,
    ) -> Self {
        let length = song_time(plan, plan.length);
        let pad = margin(length);
        let from = -pad;
        let to = length + pad;
        let x = |t: f64| (t - from) / (to - from) * w;
        let speed = in_speed(plan);
        let out_start = plan.out_at.unwrap_or(out_length - plan.length);
        let passes = loop_passes(plan);
        let (out_wave, out_low) = wave(plan, out_length, from, to, speed, out, Side::Out, w, &passes);
        let (in_wave, in_low) = wave(plan, out_length, from, to, speed, inn, Side::In, w, &passes);
        let out_marks = marks(plan, out_length, from, to, speed, out, Side::Out, w);
        let in_marks = marks(plan, out_length, from, to, speed, inn, Side::In, w);
        let sung = |spans: &Option<crate::vocals::Sung>, side: Side| {
            nonempty(spans.as_ref().map_or_else(String::new, |spans| sung_bars(&columns(plan, out_length, from, to, speed, side, w, &passes), spans, side)))
        };
        let across = |t: f64| (x(song_time(plan, t)) / w) as f32;
        let (bars, beats) = grid(from, to, snap_step, w);
        let (loop_first, loop_rest) = loops(plan, &passes, from, to, w);
        Self {
            card_from: (x(0.0) / w) as f32,
            card_to: (x(length) / w) as f32,
            span: (to - from) as f32,
            out_wave,
            out_low,
            in_wave,
            in_low,
            volume: lanes(plan, from, to, Param::Volume, y, w),
            bass: lanes(plan, from, to, Param::Bass, bass_y, w),
            filter: filters(plan, from, to, w),
            effect: lanes(plan, from, to, Param::Send, y, w),
            loop_first,
            loop_rest,
            out_sung: sung(&mapped.out, Side::Out),
            in_sung: sung(&mapped.inn, Side::In),
            out_sung_until: plan.vocals.out_until.map(across),
            in_sung_from: plan.vocals.in_from.map(across),
            bars,
            beats,
            centre: centre(w),
            left: from,
            right: to,
            in_speed: speed,
            step: snap_step,
            out_start,
            in_from: plan.in_from,
            out_marks,
            in_marks,
            palette: Palette {
                out_wave: 0xffef_e6dc,
                in_wave: 0xff2f_62e0,
                low: 0xffe0_884a,
                volume: 0xff4f_b3ff,
                bass: 0xfff5_c542,
                filter: 0xffc5_8af9,
                effect: 0xffe8_e8ec,
                looping: 0xffff_9f43,
                vocals: VOCALS_COLOUR,
            },
        }
    }
}

fn in_speed(plan: &Transition) -> f64 {
    plan.lanes
        .iter()
        .find(|lane| lane.side == Side::In && lane.param == Param::Speed)
        .and_then(|lane| lane.value(0.0))
        .unwrap_or(1.0) as f64
}

fn half(side: Side) -> (f64, f64) {
    let h = PICTURE_HEIGHT / 2.0;
    if side == Side::Out { (0.0, h) } else { (h, h) }
}

fn y(side: Side, value: f32) -> f64 {
    let (top, h) = half(side);
    top + h * 0.16 + (1.0 - value.clamp(0.0, 1.0) as f64) * h * 0.68
}

/// The middle of a song's waveform, where a line sits while it takes
/// nothing from the song.
fn middle(side: Side) -> f64 {
    let (top, h) = half(side);
    top + h / 2.0
}

/// How far a line on a waveform's middle reaches either way at the most, as
/// a share of the song's half of the picture.
const LINE_REACH: f64 = 0.39;

/// Where a line is that is `offset` above its song's middle: 1 the furthest
/// up, -1 the furthest down.
fn above_middle(side: Side, offset: f32) -> f64 {
    middle(side) - offset.clamp(-1.0, 1.0) as f64 * half(side).1 * LINE_REACH
}

/// The bass line: on the middle while the song has all its bass, down by the
/// furthest it reaches when it has none.
fn bass_y(side: Side, value: f32) -> f64 {
    above_middle(side, value - 1.0)
}

/// A line over the mix, `place` giving its height for what `value` says at
/// each moment; nothing if it has no value.
fn line(
    plan: &Transition,
    from: f64,
    to: f64,
    value: impl Fn(f64) -> Option<f64>,
    w: f64,
) -> String {
    let mut path = String::new();
    for i in 0..=STEPS {
        let t = plan.length * i as f64 / STEPS as f64;
        let Some(y) = value(t) else { return String::new() };
        let x = (song_time(plan, t) - from) / (to - from) * w;
        path.push_str(&format!("{} {:.1} {:.1} ", if path.is_empty() { 'M' } else { 'L' }, x, y));
    }
    path
}

fn value(plan: &Transition, side: Side, param: Param, t: f64) -> Option<f32> {
    plan.lanes.iter().find(|lane| lane.side == side && lane.param == param)?.value(t)
}

fn lanes(plan: &Transition, from: f64, to: f64, param: Param, place: fn(Side, f32) -> f64, w: f64) -> String {
    let side_line = |side| line(plan, from, to, |t| value(plan, side, param, t).map(|v| place(side, v)), w);
    nonempty(format!("{}{}", side_line(Side::Out), side_line(Side::In)))
}

/// How far a cutoff has moved from where it does nothing (`open`) towards
/// where it takes the most (`closed`), 0 to 1, by pitch.
fn depth(hz: f32, open: f32, closed: f32) -> f32 {
    ((hz / open).ln() / (closed / open).ln()).clamp(0.0, 1.0)
}

/// How far a noise sweep reaches, against a filter at its furthest.
const NOISE_REACH: f32 = 0.5;

/// How far a song's filters have taken it from its middle at `t`: up for a
/// high pass (and the noise that rises with it), down for a low pass, 1 the
/// furthest. None when the song has no filter.
fn filter_offset(plan: &Transition, side: Side, t: f64) -> Option<f32> {
    let high = value(plan, side, Param::HighPass, t).map(|hz| depth(hz, transition::HIGH_PASS_OPEN, transition::HIGH_PASS_CLOSED));
    let low = value(plan, side, Param::LowPass, t).map(|hz| depth(hz, transition::LOW_PASS_OPEN, transition::LOW_PASS_CLOSED));
    let noise = value(plan, side, Param::Noise, t);
    if high.is_none() && low.is_none() && noise.is_none() {
        return None;
    }
    Some(high.unwrap_or(0.0) + noise.unwrap_or(0.0) * NOISE_REACH - low.unwrap_or(0.0))
}

/// Both songs' filter lines once either has a filter, the one without lying
/// flat on its middle.
fn filters(plan: &Transition, from: f64, to: f64, w: f64) -> String {
    let any = [Side::Out, Side::In].into_iter().any(|side| filter_offset(plan, side, 0.0).is_some());
    let side_line = |side| {
        line(plan, from, to, |t| filter_offset(plan, side, t).or(any.then_some(0.0)).map(|offset| above_middle(side, offset)), w)
    };
    nonempty(format!("{}{}", side_line(Side::Out), side_line(Side::In)))
}

/// The roundness of a loop's boxes' corners, in picture units.
const LOOP_CORNER: f64 = 3.0;

/// The part of the song going out that loops, as a box over its waveform
/// from the start of the mix, and the rest of the mix it repeats through as
/// a faint copy of the box each time round.
fn loops(plan: &Transition, passes: &[(f64, f64)], from: f64, to: f64, w: f64) -> (String, String) {
    let Some(&(_, each)) = passes.first() else { return (nonempty(String::new()), nonempty(String::new())) };
    let length = song_time(plan, plan.length);
    let x = |t: f64| (t - from) / (to - from) * w;
    let reach = half(Side::Out).1 * 0.4;
    let (top, bottom) = (middle(Side::Out) - reach, middle(Side::Out) + reach);
    // With rounded corners, as far as the box is wide.
    let square = |a: f64, b: f64| {
        let r = LOOP_CORNER.min((b - a) / 2.0).max(0.0);
        format!(
            "M {:.1} {top:.1} L {:.1} {top:.1} A {r:.1} {r:.1} 0 0 1 {b:.1} {:.1} L {b:.1} {:.1} A {r:.1} {r:.1} 0 0 1 {:.1} {bottom:.1} L {:.1} {bottom:.1} A {r:.1} {r:.1} 0 0 1 {a:.1} {:.1} L {a:.1} {:.1} A {r:.1} {r:.1} 0 0 1 {:.1} {top:.1} Z ",
            a + r, b - r, top + r, bottom - r, b - r, a + r, bottom - r, top + r, a + r
        )
    };
    let first = square(x(0.0), x(each.min(length)));
    // A copy each time round, a hair apart, unless they come too close to
    // tell apart.
    let mut rest = String::new();
    let tightest = passes.iter().skip(1).map(|&(_, len)| x(len) - x(0.0)).fold(f64::MAX, f64::min);
    if passes.len() > 1 && tightest >= 3.0 {
        for &(start, len) in &passes[1..] {
            rest.push_str(&square(x(start) + 0.75, x((start + len).min(length)) - 0.75));
        }
    } else if each < length {
        rest = square(x(each), x(length));
    }
    (first, nonempty(rest))
}

/// The most times round a loop is drawn.
const MOST_PASSES: usize = 512;

/// Each time round the loop through the mix, as (seconds from the mix's
/// start, seconds it lasts): the first, then every one after until the mix
/// ends. A rolling loop gets tighter each time ([`crate::mix::roll_length`]).
/// Empty when nothing loops.
fn loop_passes(plan: &Transition) -> Vec<(f64, f64)> {
    let Some(first) = plan.out_loop.filter(|each| *each > 0.0) else { return Vec::new() };
    let mut passes = Vec::new();
    let mut start = 0.0;
    while start < plan.length - 1e-9 && passes.len() < MOST_PASSES {
        let each = if plan.loop_roll { crate::mix::roll_length(first, passes.len() as u32) } else { first };
        passes.push((start, each));
        start += each;
    }
    passes
}

/// The closest the grid's lines come, in picture pixels, before it thins:
/// Spotify's are a beat apart over a four-bar mix, about 20 of its 340,
/// so the picture always holds about 16 of them.
pub const GRID_GAP: f64 = 18.0;

/// How many beats apart the grid's lines are drawn, beats `beat_px` apart:
/// as Spotify's, a long mix's lines don't crowd together but thin out, to
/// every second beat, then each bar, two bars, four, and so on, keeping the
/// ones that start a bar or phrase.
pub fn grid_every(beat_px: f64) -> i64 {
    let mut every = 1;
    while beat_px > 0.0 && beat_px * (every as f64) < GRID_GAP && every < 1024 {
        every *= 2;
    }
    every
}

/// Which of the grid's lines are drawn brighter, lines `every` beats apart:
/// each bar, or once those are the lines, each four bars, then sixteen.
pub fn grid_major(every: i64) -> i64 {
    let mut major = 4;
    while major <= every {
        major *= 4;
    }
    major
}

/// The grid's lines, counted out from the picture's middle (the middle of the
/// transition) both ways, so a mix of any length shows the same number of
/// bars on each side of the centre line, the bright ones the bars from it.
fn grid(from: f64, to: f64, step: f64, w: f64) -> (String, String) {
    let (mut bars, mut beats) = (String::new(), String::new());
    if step > 0.0 && to > from {
        let every = grid_every(step / (to - from) * w);
        let major = grid_major(every);
        let centre = (from + to) / 2.0;
        let first = ((from - centre) / step).ceil() as i64;
        let last = ((to - centre) / step).floor() as i64;
        for n in (first..=last).filter(|n| n.rem_euclid(every) == 0) {
            let x = (centre + n as f64 * step - from) / (to - from) * w;
            let path = format!("M {x:.1} 0 L {x:.1} {PICTURE_HEIGHT} ");
            if n.rem_euclid(major) == 0 { bars.push_str(&path) } else { beats.push_str(&path) }
        }
    }
    (nonempty(bars), nonempty(beats))
}

/// The stretch of the song a column of its waveform shows, the song going out
/// seconds `a0` to `a1` in: where it loops through the mix, the waveform of
/// the loop it repeats, since that is what plays there.
fn looped(passes: &[(f64, f64)], length: f64, side: Side, start: f64, a0: f64, a1: f64) -> (f64, f64) {
    if side != Side::Out {
        return (a0, a1);
    }
    let t = (a0 + a1) / 2.0 - start;
    if t < 0.0 || t >= length {
        return (a0, a1);
    }
    // Back to the top of the time round it is in.
    let back = passes.iter().rev().find(|&&(from, _)| from <= t).map_or(0.0, |&(from, _)| from);
    (a0 - back, a1 - back)
}

/// The columns a song is drawn in, over the three pictures its waveform is:
/// where each is across them, and the seconds of the song it shows.
fn columns(
    plan: &Transition,
    out_length: f64,
    from: f64,
    to: f64,
    speed: f64,
    side: Side,
    w: f64,
    passes: &[(f64, f64)],
) -> Vec<(f64, f64, f64)> {
    let start = plan.out_at.unwrap_or(out_length - plan.length);
    // A column each picture unit, cut on the song's own timeline (every
    // `width` seconds of the song from its start) rather than the picture's,
    // so a song dragged along keeps its shape: the same columns of it, only
    // moved. Cut on the picture's, each move took slightly different pieces
    // of the song into each column, and the peaks changed.
    let (base, factor) = match side {
        Side::Out => (start, 1.0),
        Side::In => (plan.in_from, if speed > 0.0 { speed } else { 1.0 }),
    };
    let at = |t: f64| base + t * factor;
    let width = (to - from) / w * factor;
    let left = from - (to - from);
    let (first, last) = ((at(left) / width).floor() as i64, (at(left + 3.0 * (to - from)) / width).ceil() as i64);
    (first..last)
        .filter_map(|k| {
            let (a0, a1) = (k as f64 * width, (k + 1) as f64 * width);
            let t = ((a0 + a1) / 2.0 - base) / factor;
            let x = ((t - from) / (to - from) * w) + w;
            let (s0, s1) = looped(passes, plan.length, side, start, a0, a1);
            (0.0..=3.0 * w).contains(&x).then_some((x, s0, s1))
        })
        .collect()
}

/// How tall the bars that show a song singing are, and how far from the line
/// between the songs.
const SUNG_HEIGHT: f64 = 8.0;
const SUNG_GAP: f64 = 16.0;

/// A bar for each run of `columns` that `spans` have singing in.
fn sung_bars(columns: &[(f64, f64, f64)], spans: &[(f64, f64)], side: Side) -> String {
    let half = PICTURE_HEIGHT / 2.0;
    let top = if side == Side::Out { half - SUNG_GAP - SUNG_HEIGHT } else { half + SUNG_GAP };
    let sings = |&(_, from, to): &(f64, f64, f64)| {
        let middle = (from + to) / 2.0;
        spans.iter().any(|&(a, b)| (a..b).contains(&middle))
    };
    let mut path = String::new();
    for run in columns.chunk_by(|a, b| sings(a) == sings(b)).filter(|run| sings(&run[0])) {
        let (left, right) = (run[0].0 - 0.5, run[run.len() - 1].0 + 0.5);
        path.push_str(&format!("M {left:.1} {top} L {right:.1} {top} L {right:.1} {0} L {left:.1} {0} Z ", top + SUNG_HEIGHT));
    }
    path
}

fn wave(
    plan: &Transition,
    out_length: f64,
    from: f64,
    to: f64,
    speed: f64,
    analysis: Option<&Analysis>,
    side: Side,
    w: f64,
    passes: &[(f64, f64)],
) -> (String, String) {
    let nothing = || (nonempty(String::new()), nonempty(String::new()));
    let Some(a) = analysis.filter(|a| a.waveform.len() >= 3 && a.length > 0.0) else { return nothing() };
    let frames = a.waveform.len() / 3;
    let rate = frames as f64 / a.length as f64;
    let mut levels = Vec::new();
    for (x, s0, s1) in columns(plan, out_length, from, to, speed, side, w, passes) {
        let (f0, f1) = ((s0 * rate).floor() as isize, (s1 * rate).ceil() as isize);
        if f1 <= 0 || f0 >= frames as isize { continue; }
        let (mut all, mut low) = (0u8, 0u8);
        for f in f0.max(0) as usize..(f1.max(f0 + 1) as usize).min(frames) {
            let bands = &a.waveform[f * 3..f * 3 + 3];
            all = all.max(*bands.iter().max().unwrap_or(&0));
            low = low.max(bands[0]);
        }
        levels.push((x, all as f64 / 255.0, low as f64 / 255.0));
    }
    if levels.is_empty() { return nothing(); }
    let middle = middle(side);
    // Thin, as Spotify draws them: the loudest reaches a sixth of its half
    // either way.
    let reach = half(side).1 * 0.17;
    let shape = |pick: fn(&(f64, f64, f64)) -> f64| {
        let mut path = String::new();
        for (i, level) in levels.iter().enumerate() {
            path.push_str(&format!("{} {:.1} {:.1} ", if i == 0 { 'M' } else { 'L' }, level.0, middle - pick(level) * reach));
        }
        for level in levels.iter().rev() {
            path.push_str(&format!("L {:.1} {:.1} ", level.0, middle + pick(level) * reach));
        }
        path.push('Z');
        path
    };
    (shape(|level| level.1), shape(|level| level.2 * level.2))
}

/// One song's own beats where the picture shows them, for the marks drawn
/// on it while it is dragged: across the three pictures its waveform is
/// drawn over (x in picture units, so from -340 to 680), each with its
/// number counted from the first beat of its music, so a bar falls every 4.
/// They are the song's alone, never worked out from where the mix is, so
/// they stay on the same beats however it is dragged: worked out from the
/// beats near the mix, bars jumped two beats with each move of a song whose
/// tracker marks a downbeat every two beats.
fn marks(plan: &Transition, out_length: f64, from: f64, to: f64, speed: f64, analysis: Option<&Analysis>, side: Side, w: f64) -> Vec<(f32, i32)> {
    let Some(a) = analysis.filter(|a| !a.beats.is_empty()) else { return Vec::new() };
    // The beats as a mix goes by them.
    let straight = a.straightened();
    let a = straight.as_ref().unwrap_or(a);
    let start = plan.out_at.unwrap_or(out_length - plan.length);
    let speed = if speed > 0.0 { speed } else { 1.0 };
    // Song seconds to picture units.
    let x = |s: f64| {
        let t = match side {
            Side::Out => s - start,
            Side::In => (s - plan.in_from) / speed,
        };
        (t - from) / (to - from) * w
    };
    let shown = |x: &f32| (-w as f32..=2.0 * w as f32).contains(x);
    // The first beat of the song's music, which starts a bar.
    let music = (a.grid_start as f64).max(crate::structure::edges(a).start);
    let first = a.beats.iter().position(|&b| b as f64 >= music - 0.1).unwrap_or(0);
    // Numbered by time at a steady song's tempo, so a stretch the tracker
    // ran fast through doesn't put every bar after it a beat out; else
    // counted beat by beat.
    let numbers = a.beat_numbers();
    let number = |i: usize| match a.steady() {
        true => ((a.beats[i] - a.beats[first]) as f64 / a.beat()).round() as i32,
        false => (numbers[i] - numbers[first]) as i32,
    };
    (0..a.beats.len()).map(|i| (x(a.beats[i] as f64) as f32, number(i))).filter(|(x, _)| shown(x)).collect()
}

fn nonempty(path: String) -> String {
    if path.is_empty() { "M 0 0".into() } else { path }
}

/// How the mix verified for a pair (the correction library's, played for
/// everyone) compares with the one the editor shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verified {
    No,
    Same,
    Differs,
}

impl Verified {
    pub fn of(library: Option<&Settings>, shown: &Settings) -> Verified {
        match library {
            None => Verified::No,
            Some(mix) if mix == shown => Verified::Same,
            Some(_) => Verified::Differs,
        }
    }
}

/// The mix an editor shows, as saving it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// A style picked, or changed by hand.
    Picked,
    Auto,
    /// Auto, before both songs are analysed: not yet the mix it will be.
    AutoEarly,
}

impl Shown {
    pub fn of(settings: &Settings, analysed: bool) -> Shown {
        match (settings.preset, analysed) {
            (Preset::Auto, true) => Shown::Auto,
            (Preset::Auto, false) => Shown::AutoEarly,
            _ => Shown::Picked,
        }
    }
}

/// What saving `settings` keeps. Auto is kept as no choice at all, so it
/// follows the songs if their analyses change; verified as it is (`verify`),
/// it is a mix like one made by hand, which nothing changes later.
pub fn to_keep(settings: Settings, verify: bool) -> Option<Settings> {
    match settings.preset {
        Preset::Auto => verify.then_some(Settings { preset: Preset::Custom, ..settings }),
        _ => Some(settings),
    }
}

/// What a choice in the Save menu does, the same on both apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveAct {
    /// Keeps the mix here only.
    Save,
    /// Keeps it, and verifies it.
    SaveVerify,
    /// Verifies the mix already kept here.
    Verify,
    /// Takes the pair out of the verified mixes, the mix kept here staying.
    Remove,
}

impl SaveAct {
    pub fn number(self) -> i32 {
        self as i32
    }

    pub fn from_number(n: i32) -> Option<SaveAct> {
        [SaveAct::Save, SaveAct::SaveVerify, SaveAct::Verify, SaveAct::Remove].into_iter().find(|a| *a as i32 == n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveChoice {
    pub act: SaveAct,
    pub title: &'static str,
    pub line: &'static str,
    pub enabled: bool,
    pub danger: bool,
}

/// The Save button of a developer's editor: what it does, and the menu
/// beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveMenu {
    pub primary: SaveAct,
    pub label: &'static str,
    pub choices: Vec<SaveChoice>,
}

/// The Save menu for an editor where the mix `shown` is `changed` from the
/// one kept here, `has_own` meaning one is kept at all, and `verified` says how the library's compares. `to_verify` is an
/// editor opened on a reported mix or from the Mix studio, where verifying is
/// the usual way to finish.
pub fn save_menu(shown: Shown, changed: bool, has_own: bool, verified: Verified, to_verify: bool) -> SaveMenu {
    let update = verified == Verified::Differs;
    let picked = shown == Shown::Picked;
    let mut choices = vec![SaveChoice {
        act: SaveAct::Save,
        title: "Save",
        line: match (changed, update) {
            (false, _) => "Nothing has changed to save",
            (true, true) => "Your copy only. The verified mix stays as it is.",
            (true, false) => "On this device only",
        },
        enabled: changed,
        danger: false,
    }];
    if verified != Verified::Same {
        if changed || !has_own || !picked {
            choices.push(SaveChoice {
                act: SaveAct::SaveVerify,
                title: match (picked, update) {
                    (true, true) => "Save & update verified",
                    (true, false) => "Save & Verify",
                    (false, _) => "Verify as it is",
                },
                line: match (shown, update) {
                    (Shown::AutoEarly, _) => "Once both songs are analysed",
                    (Shown::Auto, true) => "Auto's mix replaces the verified one, and stays just like this",
                    (Shown::Auto, false) => "Auto's mix plays for everyone, and stays just like this",
                    (Shown::Picked, true) => "Replaces the verified mix for everyone",
                    (Shown::Picked, false) => "Plays for everyone who hasn't saved their own",
                },
                enabled: shown != Shown::AutoEarly,
                danger: false,
            });
        } else {
            choices.push(SaveChoice {
                act: SaveAct::Verify,
                title: if update { "Update verified mix" } else { "Verify" },
                line: if update { "Replaces the verified mix for everyone" } else { "Plays for everyone who hasn't saved their own" },
                enabled: true,
                danger: false,
            });
        }
    }
    if verified != Verified::No {
        choices.push(SaveChoice {
            act: SaveAct::Remove,
            title: "Remove verified mix",
            line: "The mix kept here stays. It stops playing for everyone else.",
            enabled: true,
            danger: true,
        });
    }
    if to_verify {
        if let Some(i) = choices.iter().position(|c| c.act == SaveAct::SaveVerify && c.enabled) {
            let first = choices.remove(i);
            choices.insert(0, first);
        }
    }
    let primary = choices[0].act == SaveAct::SaveVerify;
    SaveMenu {
        primary: if primary { SaveAct::SaveVerify } else { SaveAct::Save },
        label: if primary { choices[0].title } else { "Save" },
        choices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNMAPPED: transition::Voices = transition::Voices { out: None, inn: None };

    fn acts(menu: &SaveMenu) -> Vec<(SaveAct, bool)> {
        menu.choices.iter().map(|c| (c.act, c.enabled)).collect()
    }

    #[test]
    fn a_changed_mix_saves_or_saves_and_verifies() {
        let menu = save_menu(Shown::Picked, true, false, Verified::No, false);
        assert_eq!((menu.primary, menu.label), (SaveAct::Save, "Save"));
        assert_eq!(acts(&menu), [(SaveAct::Save, true), (SaveAct::SaveVerify, true)]);
    }

    #[test]
    fn a_mix_kept_but_not_verified_offers_to_verify_it() {
        let menu = save_menu(Shown::Picked, false, true, Verified::No, false);
        assert_eq!(acts(&menu), [(SaveAct::Save, false), (SaveAct::Verify, true)]);
    }

    #[test]
    fn auto_is_verified_as_it_is_once_it_is_known() {
        let menu = save_menu(Shown::Auto, false, false, Verified::No, false);
        assert_eq!(acts(&menu), [(SaveAct::Save, false), (SaveAct::SaveVerify, true)]);
        assert_eq!(menu.choices[1].title, "Verify as it is");
        let early = save_menu(Shown::AutoEarly, false, false, Verified::No, true);
        assert_eq!(acts(&early), [(SaveAct::Save, false), (SaveAct::SaveVerify, false)]);
        assert_eq!(early.primary, SaveAct::Save);
    }

    #[test]
    fn auto_is_kept_only_to_verify_it() {
        let auto = Settings::auto(None, None, true);
        assert_eq!(to_keep(auto, false), None);
        let kept = to_keep(auto, true).unwrap();
        assert_eq!(kept, Settings { preset: Preset::Custom, ..auto });
        let blend = Settings::preset(Preset::Blend);
        assert_eq!((to_keep(blend, false), to_keep(blend, true)), (Some(blend), Some(blend)));
    }

    #[test]
    fn a_verified_mix_left_alone_can_only_be_removed() {
        let menu = save_menu(Shown::Picked, false, true, Verified::Same, false);
        assert_eq!(acts(&menu), [(SaveAct::Save, false), (SaveAct::Remove, true)]);
        assert!(menu.choices[1].danger);
    }

    #[test]
    fn changing_a_verified_mix_keeps_the_verified_one_until_asked() {
        let menu = save_menu(Shown::Picked, true, true, Verified::Differs, false);
        assert_eq!(menu.primary, SaveAct::Save);
        assert_eq!(acts(&menu), [(SaveAct::Save, true), (SaveAct::SaveVerify, true), (SaveAct::Remove, true)]);
        assert_eq!(menu.choices[1].title, "Save & update verified");
        // Kept already and different from the verified one: update it.
        let kept = save_menu(Shown::Picked, false, true, Verified::Differs, false);
        assert_eq!(kept.choices[1].act, SaveAct::Verify);
        assert_eq!(kept.choices[1].title, "Update verified mix");
    }

    #[test]
    fn a_reported_mix_is_finished_by_verifying_it() {
        let menu = save_menu(Shown::Picked, true, false, Verified::No, true);
        assert_eq!((menu.primary, menu.label), (SaveAct::SaveVerify, "Save & Verify"));
        assert_eq!(acts(&menu), [(SaveAct::SaveVerify, true), (SaveAct::Save, true)]);
        // Auto that is right already too.
        let auto = save_menu(Shown::Auto, false, false, Verified::No, true);
        assert_eq!((auto.primary, auto.label), (SaveAct::SaveVerify, "Verify as it is"));
    }

    #[test]
    fn the_library_mix_is_compared_with_the_one_shown() {
        let a = Settings::preset(Preset::OFFERED[0]);
        let b = Settings { bars: a.bars + 4, ..a };
        assert_eq!(Verified::of(None, &a), Verified::No);
        assert_eq!(Verified::of(Some(&a), &a), Verified::Same);
        assert_eq!(Verified::of(Some(&a), &b), Verified::Differs);
    }

    #[test]
    fn save_acts_round_trip_their_numbers() {
        for act in [SaveAct::Save, SaveAct::SaveVerify, SaveAct::Verify, SaveAct::Remove] {
            assert_eq!(SaveAct::from_number(act.number()), Some(act));
        }
        assert_eq!(SaveAct::from_number(9), None);
    }

    #[test]
    fn a_long_mix_thins_its_grid_to_bars_and_phrases() {
        // Wide apart: every beat, each bar brighter.
        assert_eq!((grid_every(20.0), grid_major(1)), (1, 4));
        // Crowded: every second beat, then each bar, the four-bar
        // phrases brighter.
        assert_eq!(grid_every(10.0), 2);
        assert_eq!(grid_every(5.0), 4);
        assert_eq!(grid_major(4), 16);
        assert_eq!(grid_every(2.0), 16);
        assert_eq!(grid_major(16), 64);
        // As busy as Spotify's whatever the mix's length: a four-bar mix
        // a line each beat, a long one no more lines than that.
        let lines = |s: &str| s.matches('M').count();
        for beats_long in [16.0, 32.0, 64.0, 128.0, 256.0] {
            let (bars, beats) = grid(0.0, beats_long * 0.5 * 1.09, 0.5, PICTURE_WIDTH);
            let n = lines(&bars) + lines(&beats);
            assert!((8..=19).contains(&n), "{beats_long} beats: {n} lines");
        }
    }

    /// Whatever its length or how far its grid is thinned, the picture shows
    /// the same lines either side of its middle, the centre line drawn
    /// brightest, as the transition is split in two.
    #[test]
    fn the_grid_is_the_same_either_side_of_the_centre_line() {
        let xs = |path: &str| -> Vec<f64> {
            let mut it = path.split_whitespace();
            let mut found = Vec::new();
            while let Some(word) = it.next() {
                if word == "M" {
                    found.push(it.next().and_then(|x| x.parse().ok()).unwrap_or(f64::NAN));
                }
            }
            found
        };
        for (beats_long, width) in [(16.0, 340.0), (17.0, 340.0), (32.0, 340.0), (34.0, 340.0), (64.0, 340.0), (128.0, 340.0), (32.0, 120.0), (96.0, 120.0)] {
            let length = beats_long * 0.5;
            let pad = (length * 0.046_f64).max(0.25);
            let (bars, beats) = grid(-pad, length + pad, 0.5, width);
            let mut lines: Vec<f64> = xs(&bars).into_iter().chain(xs(&beats)).filter(|x| !x.is_nan() && *x != 0.0).collect();
            lines.sort_by(f64::total_cmp);
            for x in &lines {
                assert!(lines.iter().any(|y| (x + y - width).abs() < 0.2), "{beats_long} beats, {width} wide: nothing opposite {x} in {lines:?}");
            }
            // The centre line is a bar line, the brightest.
            assert!(xs(&bars).iter().any(|x| (x - width / 2.0).abs() < 0.1), "{beats_long} beats: no centre line");
        }
    }

    /// A ridden mix lasts longer on the clock than its beats at the old
    /// song's tempo, and the picture is in the old song's seconds, so its
    /// card holds whole beats and the beats are evenly spaced; the card is as
    /// wide at any length.
    #[test]
    fn a_ridden_mix_is_drawn_in_the_old_songs_seconds() {
        use crate::mix::{Curve, Lane};
        let lane = |keys: &[(f64, f32, Curve)]| Lane::new(Side::Out, Param::Speed, keys);
        // Two bars at 140 bpm (8 beats of 0.4286 s) ridden to a song at 90
        // bpm, the old song slowing to 0.643 of its speed: 4.17 s.
        let beat = 60.0 / 140.0;
        let plan = |length: f64, lanes: Vec<Lane>| Transition { out_at: Some(0.0), in_from: 0.0, length, lanes, effect: None, out_loop: None, loop_roll: false, key_lock: true, vocals: Default::default() };
        let ridden = plan(4.17, vec![lane(&[(0.0, 1.0, Curve::Linear), (4.17, 0.643, Curve::Linear)])]);
        assert!((song_time(&ridden, 4.17) / beat - 8.0).abs() < 0.01, "{} beats", song_time(&ridden, 4.17) / beat);
        // Not ridden: the clock's.
        assert_eq!(song_time(&plan(8.0 * beat, Vec::new()), 3.0), 3.0);
        // The card as wide at any length.
        let share = |length: f64| length / (length + 2.0 * margin(length));
        assert!((share(3.4) - share(7.0)).abs() < 1e-9 && (share(7.0) - share(28.0)).abs() < 1e-9);
        // Both of its ends on a line of the grid, and the line down the
        // middle on the middle of the card.
        let picture = Picture::new(&ridden, 200.0, None, None, beat, &UNMAPPED, PICTURE_WIDTH);
        let middle = (picture.card_from + picture.card_to) as f64 / 2.0 * PICTURE_WIDTH;
        assert!((middle - PICTURE_WIDTH / 2.0).abs() < 0.01, "{middle}");
        assert!(picture.centre.starts_with(&format!("M {:.1} 0", PICTURE_WIDTH / 2.0)), "{}", picture.centre);
    }

    #[test]
    fn bars_count_right_after_a_stretch_the_tracker_ran_fast() {
        // 120 bpm; from 100 to 106 seconds the tracker runs fast and a
        // quarter second off, with a bar found there.
        let mut a = Analysis {
            length: 200.0,
            bpm: 120.0,
            bpm_confidence: 0.95,
            grid_start: 0.0,
            beats: (0..390).map(|n| n as f32 * 0.5).filter(|t| !(100.0..106.0).contains(t)).collect(),
            downbeats: (0..97).map(|n| n as f32 * 2.0).filter(|t| !(100.0..106.0).contains(t)).collect(),
            key: None,
            key_confidence: 0.0,
            waveform: Vec::new(),
        };
        a.beats.extend((0..13).map(|n| 100.25 + n as f32 * 0.44));
        a.beats.sort_by(f32::total_cmp);
        a.downbeats.push(102.01);
        a.downbeats.sort_by(f32::total_cmp);
        // A 16 bar mix starting in it, on the song's own bar at 102.
        let plan = Transition { out_at: Some(102.0), ..Transition::fade(32.0) };
        let found = marks(&plan, 200.0, 0.0, 32.0, 1.0, Some(&a), Side::Out, 320.0);
        // Counted from the music's first beat at 0 s, so 102 s is beat 204;
        // after the fast stretch (106 s on), each still on its beat.
        for (x, n) in found.iter().filter(|(x, _)| (40.5..=320.0).contains(x)) {
            assert!((x - (*n - 204) as f32 * 5.0).abs() < 0.5, "beat {n} at {x}");
        }
        assert!(found.iter().any(|(_, n)| *n == 204 + 64));
    }

    #[test]
    fn bars_stay_on_the_song_wherever_the_mix_moves() {
        // 120 bpm from 4 s, after a quiet intro; the tracker found a
        // downbeat every two beats, half of them on beat 3.
        let mut a = steady(120.0);
        a.grid_start = 4.0;
        a.beats.retain(|&t| t >= 4.0);
        a.downbeats = (0..90).map(|n| 4.0 + n as f32).collect();
        // Bars (every 4th mark) in song seconds, for the new song brought
        // in from `from`.
        let bars = |from: f64| -> Vec<i64> {
            let plan = Transition { in_from: from, ..Transition::fade(16.0) };
            let mut found: Vec<i64> = marks(&plan, 200.0, 0.0, 16.0, 1.0, Some(&a), Side::In, 320.0)
                .into_iter()
                .filter(|(_, n)| n.rem_euclid(4) == 0)
                .map(|(x, _)| (from + x as f64 / 320.0 * 16.0).round() as i64 * 10)
                .collect();
            found.sort();
            found
        };
        // Moved a beat, two beats, then a bar: the bars stay where the
        // music's first beat puts them, at 4 s and every 2 s on.
        for from in [20.0, 20.5, 21.0, 22.0] {
            let found = bars(from);
            assert!(!found.is_empty());
            assert!(found.iter().all(|t| (t / 10 - 4).rem_euclid(2) == 0), "{from}: {found:?}");
        }
    }

    #[test]
    fn a_fade_draws_inside_the_box() {
        let plan = Transition::fade(8.0);
        let pad = margin(plan.length);
        let (from, to) = (-pad, plan.length + pad);
        let path = lanes(&plan, from, to, Param::Volume, y, PICTURE_WIDTH);
        for number in path.split_whitespace().filter_map(|w| w.parse::<f64>().ok()) {
            assert!((0.0..=PICTURE_WIDTH).contains(&number), "{number} in {path}");
        }
        assert_eq!(lanes(&plan, from, to, Param::Bass, bass_y, PICTURE_WIDTH), "M 0 0");
    }

    #[test]
    fn editor_data_keeps_auto_unselected_and_reports_changes() {
        let settings = Settings::preset(Preset::Auto);
        let mut saved = settings;
        saved.bars = 4;
        let view = editor_data(settings, saved, None, 180.0, None, 8.0, 0.5, None, &UNMAPPED);
        assert_eq!(view.preset_selected, 0);
        assert!(view.changed);
        assert!(!view.can_beatmatch);
        assert_eq!(view.choices.len(), 7);
        assert!(view.picture.card_from < view.picture.card_to);
        assert_eq!(view.picture.palette.out_wave, 0xffef_e6dc);
    }

    #[test]
    fn editor_operations_reject_bad_choices_and_preserve_preset_length() {
        let mut settings = Settings::preset(Preset::Fade);
        settings.bars = 8;
        assert!(pick_choice(settings, 1, usize::MAX).is_err());
        let picked = pick_preset(settings, 0, None, None).unwrap();
        assert_eq!(picked.bars, 8);
        assert!(pick_preset(settings, usize::MAX, None, None).is_err());
    }

    #[test]
    fn each_menu_changes_only_its_own_setting() {
        use transition::*;
        let base = Settings::preset(Preset::Fade);
        let by = |part: usize| pick_choice(base, part, 1).unwrap();
        // Index 1 differs from the base on all but the volume, which Fade
        // may already have; the others must each move alone.
        let length = by(CHOICE_LENGTH);
        assert_eq!(length.bars, LENGTH_CHOICES[1].0);
        assert_eq!((length.volume, length.eq, length.filter, length.effect, length.looping), (base.volume, base.eq, base.filter, base.effect, base.looping));
        let volume = by(CHOICE_VOLUME);
        assert_eq!(volume.volume, VOLUME_CHOICES[1].0);
        assert_eq!((volume.bars, volume.eq, volume.filter, volume.effect, volume.looping), (base.bars, base.eq, base.filter, base.effect, base.looping));
        let eq = by(CHOICE_EQ);
        assert_eq!(eq.eq, EQ_CHOICES[1].0);
        assert_eq!((eq.bars, eq.volume, eq.filter, eq.effect, eq.looping), (base.bars, base.volume, base.filter, base.effect, base.looping));
        let filter = by(CHOICE_FILTER);
        assert_eq!(filter.filter, FILTER_CHOICES[1].0);
        assert_eq!((filter.bars, filter.volume, filter.eq, filter.effect, filter.looping), (base.bars, base.volume, base.eq, base.effect, base.looping));
        let effect = by(CHOICE_EFFECT);
        assert_eq!(effect.effect, EFFECT_CHOICES[1].0);
        assert_eq!((effect.bars, effect.volume, effect.eq, effect.filter, effect.looping), (base.bars, base.volume, base.eq, base.filter, base.looping));
        let looping = by(CHOICE_LOOP);
        assert_eq!(looping.looping, LOOP_CHOICES[1].0);
        assert_eq!((looping.bars, looping.volume, looping.eq, looping.filter, looping.effect), (base.bars, base.volume, base.eq, base.filter, base.effect));
        // And they are listed in this order, so a menu's row is its part.
        let view = editor_data(base, base, None, 180.0, None, 8.0, 0.5, None, &UNMAPPED);
        let titles: Vec<&str> = view.choices.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(&titles[..2], ["Length", "Volume"]);
    }

    #[test]
    fn vocals_offer_what_the_songs_maps_can_do() {
        let blend = Settings::preset(Preset::Blend);
        let sung = || Some(std::sync::Arc::new(vec![(100.0, 140.0)]));
        let voices = |out: bool, inn: bool| transition::Voices { out: sung().filter(|_| out), inn: sung().filter(|_| inn) };
        let row = |settings: &Settings, mapped| vocals_choice(settings, &mapped).options;
        assert_eq!(row(&blend, voices(false, false)), ["Needs Enhanced vocals"]);
        assert_eq!(row(&blend, voices(true, false)), ["Keep both", "Take out old song's"]);
        assert_eq!(row(&blend, voices(true, true)).len(), VOCAL_CHOICES.len());
        // The second offered is another choice without the old song's map.
        let new = pick_vocals(blend, 1, &voices(false, true)).unwrap();
        assert_eq!((new.vocals, new.preset), (Vocals { out_until: None, in_from: Some(1.0) }, Preset::Custom));
        // A mix made on another device still shows what it does.
        assert_eq!(row(&new, voices(false, false)), ["Keep both", "Take out new song's"]);
        assert!(pick_vocals(blend, 1, &voices(false, false)).is_err());
    }

    #[test]
    fn the_picture_shows_the_singing_and_where_it_hands_over() {
        let (out, inn) = (steady(128.0), steady(128.0));
        let mapped = transition::Voices { out: Some(std::sync::Arc::new(vec![(0.0, 200.0)])), inn: None };
        let hand_over = pick_choice(Settings::preset(Preset::Blend), CHOICE_VOCALS, 3).unwrap();
        let picture = |settings| editor_data(settings, settings, Some(&out), 200.0, Some(&inn), 8.0, 0.5, None, &mapped).picture;
        let shown = picture(hand_over);
        assert_eq!(shown.out_sung.matches('M').count(), 1);
        assert_eq!(shown.in_sung, nonempty(String::new()));
        assert!((shown.out_sung_until.unwrap() - 0.5).abs() < 1e-3 && (shown.in_sung_from.unwrap() - 0.5).abs() < 1e-3);
        // Dragged to the mix's end, and past it no further.
        let late = picture(move_vocals(hand_over, 0, 3.0));
        assert!((late.out_sung_until.unwrap() - late.card_to).abs() < 1e-3);
        assert_eq!(late.in_sung_from, shown.in_sung_from);
        // A song that keeps its singing has no point to move.
        let blend = Settings::preset(Preset::Blend);
        assert_eq!(move_vocals(blend, 0, 0.3), blend);
        // A loop's singing goes at once.
        let looping = picture(Settings { looping: transition::Looping::Beats(4), ..hand_over });
        assert!((looping.out_sung_until.unwrap() - looping.card_from).abs() < 1e-3);
    }

    #[test]
    fn changing_the_length_makes_an_auto_transition_custom() {
        let auto = Settings::preset(Preset::Auto);
        let index = transition::LENGTH_CHOICES.iter().position(|(bars, _)| *bars == 8).unwrap();
        let picked = pick_choice(auto, 0, index).unwrap();
        assert_eq!(picked.bars, 8);
        // Not Auto, so saving keeps it.
        assert_eq!(picked.preset, Preset::Custom);
    }

    fn steady(bpm: f32) -> Analysis {
        let beat = 60.0 / bpm;
        Analysis {
            length: 200.0,
            bpm,
            bpm_confidence: 0.9,
            grid_start: 0.0,
            beats: (0..).map(|n| n as f32 * beat).take_while(|&t| t < 190.0).collect(),
            downbeats: Vec::new(),
            key: None,
            key_confidence: 0.0,
            waveform: Vec::new(),
        }
    }

    #[test]
    fn a_mix_goes_where_it_is_placed() {
        let (out, inn) = (steady(120.0), steady(124.0));
        let length = out.length as f64;
        let made = Settings { assistant: true, ..Settings::preset(Preset::Blend) };
        let before = transition::plan(made, Some(&out), length, Some(&inn), 8.0);
        let (at, from) = (before.out_at.unwrap() - 16.0, before.in_from + 8.0);
        let placed = place(made, Some(at), Some(from), Some(&out), length, Some(&inn), 8.0, None).unwrap();
        let plan = transition::plan(placed, Some(&out), length, Some(&inn), 8.0);
        // On the nearest beat: within half of one.
        assert!((plan.out_at.unwrap() - at).abs() < 0.3, "{:?} for {at}", plan.out_at);
        assert!((plan.in_from - from).abs() < 0.3, "{} for {from}", plan.in_from);
        // Moved by hand, it is no longer the assistant's.
        assert!(!placed.assistant);
        assert!(Settings::from_json(&made.to_json()).unwrap().assistant);
    }

    #[test]
    fn a_moved_song_keeps_its_shape() {
        let mut song = steady(128.0);
        // A waveform with plenty of detail: 100 frames a second.
        song.waveform = (0..20_000u32).map(|i| ((i * 7919) % 251) as u8).collect();
        let heights = |out_at: f64| -> Vec<String> {
            let mut plan = Transition::fade(8.0);
            plan.out_at = Some(out_at);
            let pad = margin(plan.length);
            let (path, _) = wave(&plan, 200.0, -pad, plan.length + pad, 1.0, Some(&song), Side::Out, PICTURE_WIDTH, &[]);
            // The top edge's heights, in order, without where they are.
            path.split(['M', 'L']).filter_map(|p| p.split_whitespace().nth(1).map(str::to_string)).collect()
        };
        let before = heights(100.0);
        // A third of a column later: the same columns, only moved.
        let step = (8.0 + 2.0 * margin(8.0)) / PICTURE_WIDTH;
        let after = heights(100.0 + step / 3.0);
        let middle = &before[200..800];
        assert!(after.windows(middle.len()).any(|w| w == middle), "the song's shape changed when it moved");
    }

    #[test]
    fn a_nudge_keeps_the_picture_zoomed_as_it_opened() {
        let (out, inn) = (steady(128.0), steady(126.0));
        let beat = 60.0 / 128.0;
        for preset in [Preset::Auto, Preset::Blend, Preset::Fade] {
            for seconds in [8.0, 16.0] {
                let settings = Settings::preset(preset);
                let before = editor_data(settings, settings, Some(&out), 200.0, Some(&inn), seconds, beat, None, &UNMAPPED).picture.span;
                for side in [0, 1] {
                    let nudged = drag(settings, side, beat, false, Some(&out), 200.0, Some(&inn), seconds, None).unwrap();
                    let after = editor_data(nudged, settings, Some(&out), 200.0, Some(&inn), seconds, beat, None, &UNMAPPED).picture.span;
                    assert!((after - before).abs() < 1e-3, "{preset:?} {seconds}s side {side}: {before} then {after}");
                }
            }
        }
    }

    #[test]
    fn the_editor_shows_the_mix_as_it_plays_and_a_first_drag_starts_from_there() {
        let (out, inn) = (steady(128.0), steady(128.0));
        let blend = Settings::preset(Preset::Blend);
        let bare = transition::plan(blend, Some(&out), 200.0, Some(&inn), 8.0);
        let at = bare.out_at.unwrap();
        // The old song sings right where the mix would be.
        let voices = transition::Voices {
            out: Some(std::sync::Arc::new(vec![(at - 1.0, at + bare.length + 1.0)])),
            inn: Some(std::sync::Arc::new(vec![(0.0, 100.0)])),
        };
        let shown = transition::plan_with(blend, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices));
        let moved = shown.out_at.unwrap();
        assert!((moved - at).abs() > 1.0, "the voices moved nothing");
        // The picture is the plan as it plays.
        let view = editor_data(blend, blend, Some(&out), 200.0, Some(&inn), 8.0, 0.5, Some(&voices), &UNMAPPED);
        let bare_view = editor_data(blend, blend, Some(&out), 200.0, Some(&inn), 8.0, 0.5, None, &UNMAPPED);
        assert_ne!(view.picture.out_start, bare_view.picture.out_start);
        // Dragged a beat later: a beat later than where it was shown.
        let beat = 60.0 / 128.0;
        let dragged = drag(blend, 0, beat, false, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices)).unwrap();
        let now = transition::plan(dragged, Some(&out), 200.0, Some(&inn), 8.0).out_at.unwrap();
        assert!((now - (moved + beat)).abs() < 1e-3, "{now} after {moved}");
        // And voices learned later leave the dragged mix where it is.
        let later = transition::plan_with(dragged, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices));
        assert_eq!(later.out_at, Some(now));
    }

    #[test]
    fn a_first_drag_keeps_the_length_auto_chose_for_the_voices() {
        let (out, inn) = (steady(128.0), steady(128.0));
        let mut auto = Settings::preset(Preset::Blend);
        auto.bars = 0;
        let long = transition::plan(auto, Some(&out), 200.0, Some(&inn), 8.0);
        let at = long.out_at.unwrap();
        // The old song sings through most of the long mix, and the new one
        // from its start: Auto takes a shorter mix instead.
        let voices = transition::Voices {
            out: Some(std::sync::Arc::new(vec![(0.0, at + long.length - 4.0)])),
            inn: Some(std::sync::Arc::new(vec![(0.0, 100.0)])),
        };
        let shown = transition::plan_with(auto, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices));
        assert!(shown.length < long.length * 0.75, "the voices kept the long mix: {} of {}", shown.length, long.length);
        let beat = 60.0 / 128.0;
        for side in 0..2 {
            let dragged = drag(auto, side, beat, false, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices)).unwrap();
            let now = transition::plan_with(dragged, Some(&out), 200.0, Some(&inn), 8.0, Some(&voices));
            assert!((now.length - shown.length).abs() < 1e-3, "side {side}: {} after {}", now.length, shown.length);
        }
    }

    #[test]
    fn a_song_dragged_past_its_limit_keeps_only_the_drag_that_moved_it() {
        let (out, inn) = (steady(128.0), steady(128.0));
        let blend = Settings::preset(Preset::Blend);
        let beat = 60.0 / 128.0;
        let plan = |s: Settings| transition::plan(s, Some(&out), 200.0, Some(&inn), 8.0);
        let last = plan(blend);
        // Far later in the old song than it has room for: the mix stops with
        // its end half way through.
        let far = drag(blend, 0, 60.0, true, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        let held = plan(far).out_at.unwrap();
        assert!((held + last.length / 2.0 - 200.0).abs() < 60.0 / 128.0, "its end half way: {held}");
        // A beat back moves it a beat at once, not after using up the rest.
        let back = drag(far, 0, -beat, false, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        let now = plan(back).out_at.unwrap();
        assert!((held - beat - now).abs() < 1e-3, "{now} after {held}");
        // The same for the new song dragged far later: it starts half way.
        let early = drag(blend, 1, -60.0, true, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        let top = plan(early).in_from;
        assert!((top + last.length / 2.0).abs() < beat, "it starts half way: {top}");
        let on = drag(early, 1, beat, false, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        assert!((plan(on).in_from - (top + beat)).abs() < 1e-3, "{} after {top}", plan(on).in_from);
    }

    #[test]
    fn a_fine_drag_moves_a_mix_off_the_beat_and_a_beat_drag_keeps_it_there() {
        let (out, inn) = (steady(128.0), steady(126.0));
        let blend = Settings::preset(Preset::Blend);
        let beat = 60.0 / 128.0;
        let drag = |s: Settings, side: usize, by: f64, exact: bool| {
            drag(s, side, by, exact, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap()
        };
        let plan = |s: Settings| transition::plan(s, Some(&out), 200.0, Some(&inn), 8.0);
        let before = plan(blend);
        let speed = in_speed(&before);
        // 30 ms later in the new song, 20 ms earlier in the old: no beat
        // line between, so it plays exactly there.
        let fine = drag(drag(blend, 1, 0.03, true), 0, -0.02, true);
        let p = plan(fine);
        // The plan's speed lane is single precision.
        assert!((p.in_from - (before.in_from + 0.03 * speed)).abs() < 1e-6, "{} after {}", p.in_from, before.in_from);
        assert!((p.out_at.unwrap() - (before.out_at.unwrap() - 0.02)).abs() < 1e-9);
        // Older versions, which play the shifts, hear it on the beat.
        assert_eq!((fine.out_shift, fine.in_shift), (0.0, 0.0));
        // A beat later after that: still 20 ms off the old song's beat.
        let on = plan(drag(fine, 0, beat, false));
        assert!((on.out_at.unwrap() - (p.out_at.unwrap() + beat)).abs() < 1e-6, "{:?} after {:?}", on.out_at, p.out_at);
        assert!((on.in_from - p.in_from).abs() < 1e-9);
    }

    #[test]
    fn a_mix_saved_with_its_times_plays_there_whatever_the_analysis_says_later() {
        let (out, inn) = (steady(128.0), steady(128.0));
        let blend = Settings::preset(Preset::Blend);
        let dragged = drag(blend, 0, -0.013, true, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        let saved = Settings::from_json(&dragged.to_json()).unwrap();
        assert_eq!(saved, dragged);
        let heard = transition::plan(saved, Some(&out), 200.0, Some(&inn), 8.0);
        // Analysed again, its beats a little off from before.
        let (mut out2, mut inn2) = (steady(127.0), steady(129.0));
        out2.grid_start = 0.2;
        inn2.grid_start = 0.1;
        let later = transition::plan(saved, Some(&out2), 200.0, Some(&inn2), 8.0);
        assert_eq!((later.out_at, later.in_from, later.length), (heard.out_at, heard.in_from, heard.length));
        // Saved by a version without exact times, or damaged: by the shifts.
        let older = Settings::from_json(&blend.to_json()).unwrap();
        assert_eq!(older.fixed, None);
        let broken = saved.to_json().replace("\"speed\":", "\"speed\":\"x\",\"was\":");
        assert_eq!(Settings::from_json(&broken).unwrap().fixed, None);
    }

    #[test]
    fn a_mix_dragged_before_exact_times_freezes_where_it_plays() {
        let (out, inn) = (steady(128.0), steady(126.0));
        let blend = Settings::preset(Preset::Blend);
        let beat = 60.0 / 128.0;
        let mut old = drag(blend, 0, -3.0 * beat, false, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        old = drag(old, 1, beat, false, Some(&out), 200.0, Some(&inn), 8.0, None).unwrap();
        old.fixed = None;
        let heard = transition::plan(old, Some(&out), 200.0, Some(&inn), 8.0);
        let frozen = transition::freeze(old, &out, 200.0, &inn, 8.0);
        assert!(frozen.fixed.is_some());
        let now = transition::plan(frozen, Some(&out), 200.0, Some(&inn), 8.0);
        assert_eq!((now.out_at, now.in_from, now.length), (heard.out_at, heard.in_from, heard.length));
        // A mix not beat matched has no times to keep.
        let unmatched = Settings { beatmatch: false, ..blend };
        assert_eq!(transition::freeze(unmatched, &out, 200.0, &inn, 8.0), unmatched);
    }

    #[test]
    fn a_mix_saved_keeps_the_times_the_editor_showed() {
        let (out, inn) = (steady(128.0), steady(126.0));
        let blend = Settings::preset(Preset::Blend);
        let shown = transition::plan(blend, Some(&out), 200.0, Some(&inn), 8.0);
        let saved = transition::kept(blend, &out, 200.0, &inn, 8.0, None);
        assert!(saved.fixed.is_some());
        let played = transition::plan(saved, Some(&out), 200.0, Some(&inn), 8.0);
        assert_eq!((played.out_at, played.in_from, played.length), (shown.out_at, shown.in_from, shown.length));
        // Already exact, it stays as it is.
        assert_eq!(transition::kept(saved, &out, 200.0, &inn, 8.0, None), saved);
    }

    use crate::mix::Lane;
    use transition::{Eq, Filter};

    /// A path's points, as (x, y).
    fn points(path: &str) -> Vec<(f64, f64)> {
        let mut words = path.split_whitespace();
        let mut found = Vec::new();
        while let Some(word) = words.next() {
            // An arc's radii and flags come before the point it ends at.
            if word == "A" {
                words.nth(4);
            }
            if matches!(word, "M" | "L" | "A") {
                let mut number = || words.next().and_then(|n| n.parse::<f64>().ok()).unwrap();
                found.push((number(), number()));
            }
        }
        found
    }

    fn mix(length: f64, lanes: Vec<Lane>, out_loop: Option<f64>) -> Transition {
        Transition { out_at: Some(0.0), in_from: 0.0, length, lanes, effect: None, out_loop, loop_roll: false, key_lock: true, vocals: Default::default() }
    }

    /// The bass line sits on its song's middle while the song has its bass,
    /// and drops below it when it has none: the old song's at the start and
    /// the new song's at the end, with the swap at the middle of the picture.
    #[test]
    fn the_bass_line_drops_from_its_songs_middle() {
        let settings = Settings { eq: Eq::BassSwap, ..Settings::preset(Preset::Blend) };
        let plan = transition::plan(settings, None, 100.0, None, 16.0);
        let bass = Picture::new(&plan, 100.0, None, None, 0.5, &UNMAPPED, 340.0).bass;
        let all = points(&bass);
        let (out, inn) = all.split_at(all.len() / 2);
        assert!((out[0].1 - middle(Side::Out)).abs() < 0.1, "old song's bass starts on its middle: {:?}", out[0]);
        assert!(out.last().unwrap().1 > middle(Side::Out) + 10.0, "and ends below it");
        assert!(inn[0].1 > middle(Side::In) + 10.0, "new song's bass starts below its middle");
        assert!((inn.last().unwrap().1 - middle(Side::In)).abs() < 0.1, "and ends on it");
    }

    /// A filter draws both songs' lines, the one without a filter lying flat
    /// on its middle, and a high pass reaches above the middle where a low
    /// pass reaches below it.
    #[test]
    fn filters_draw_a_line_for_each_song_above_or_below_its_middle() {
        let planned = |style| transition::plan(Settings { filter: style, ..Settings::preset(Preset::Blend) }, None, 100.0, None, 16.0);
        let drawn = |style, side| {
            let path = Picture::new(&planned(style), 100.0, None, None, 0.5, &UNMAPPED, 340.0).filter;
            let all = points(&path);
            let (out, inn) = all.split_at(all.len() / 2);
            if side == Side::Out { out.to_vec() } else { inn.to_vec() }
        };
        let out = drawn(Filter::HighOut, Side::Out);
        assert!((out[0].1 - middle(Side::Out)).abs() < 0.1);
        assert!(out.last().unwrap().1 < middle(Side::Out) - 10.0, "a high pass out rises above the middle");
        let flat = drawn(Filter::HighOut, Side::In);
        assert!(flat.iter().all(|p| (p.1 - middle(Side::In)).abs() < 0.1), "the new song's line is flat");
        let low = drawn(Filter::LowOut, Side::Out);
        assert!(low.last().unwrap().1 > middle(Side::Out) + 10.0, "a low pass out drops below the middle");
        // None draws nothing.
        let nothing = Picture::new(&planned(Filter::None), 100.0, None, None, 0.5, &UNMAPPED, 340.0).filter;
        assert_eq!(nothing, "M 0 0");
    }

    /// Through a loop the song going out's waveform is the loop's, again each
    /// time round, and as it was before and after the mix.
    #[test]
    fn a_loops_waveform_repeats_through_the_mix() {
        let plan = mix(8.0, Vec::new(), Some(2.0));
        let passes = loop_passes(&plan);
        let looped = |side, a0, a1| looped(&passes, plan.length, side, 0.0, a0, a1);
        // 5.0 to 5.5 s of the song is 5.0 s into a mix starting at 0, in the
        // third time round: it shows 1.0 to 1.5.
        assert_eq!(looped(Side::Out, 5.0, 5.5), (1.0, 1.5));
        // Not the first time round, nor outside the mix, nor the new song.
        assert_eq!(looped(Side::Out, 0.5, 1.0), (0.5, 1.0));
        assert_eq!(looped(Side::Out, 9.0, 9.5), (9.0, 9.5));
        assert_eq!(looped(Side::In, 5.0, 5.5), (5.0, 5.5));
    }

    /// A loop roll gets tighter as a DJ rolls it, each step half as long and
    /// played twice as often, holding at the tightest, and its waveform
    /// follows, each time round showing the start of the first.
    #[test]
    fn a_loop_roll_tightens_each_time_round() {
        // Beats of half a second: the roll starts from 2 s.
        let plan = Transition { loop_roll: true, ..mix(8.0, Vec::new(), Some(2.0)) };
        let passes = loop_passes(&plan);
        let lengths: Vec<f64> = passes.iter().take(8).map(|p| p.1).collect();
        assert_eq!(lengths, [2.0, 2.0, 1.0, 1.0, 0.5, 0.5, 0.25, 0.25]);
        // Each begins where the one before ended, and they fill the mix.
        assert!(passes.windows(2).all(|w| (w[0].0 + w[0].1 - w[1].0).abs() < 1e-9));
        assert!(passes.last().map(|p| p.0 + p.1).unwrap() >= 8.0);
        // 3.1 s in is in the second time round (2.0 to 4.0), 1.1 s into it.
        let shown = looped(&passes, plan.length, Side::Out, 0.0, 3.1, 3.2);
        assert!((shown.0 - 1.1).abs() < 1e-9, "{shown:?}");
        // Drawn, the boxes get narrower.
        let rest = points(&Picture::new(&plan, 100.0, None, None, 0.5, &UNMAPPED, 340.0).loop_rest);
        assert!(!rest.is_empty());
    }

    /// A loop is a box over the song going out from the start of the mix for
    /// as many beats as it loops, with a faint copy of it for each time it
    /// comes round again; none when it does not loop.
    #[test]
    fn a_loop_draws_its_box_and_the_copies_through_the_mix() {
        let picture = |out_loop| Picture::new(&mix(8.0, Vec::new(), out_loop), 100.0, None, None, 0.5, &UNMAPPED, 340.0);
        let none = picture(None);
        assert_eq!((none.loop_first.as_str(), none.loop_rest.as_str()), ("M 0 0", "M 0 0"));
        // 2 seconds of a mix 8 long: the box covers a quarter of the card.
        let looped = picture(Some(2.0));
        let first = points(&looped.loop_first);
        let (card_from, card_to) = (looped.card_from as f64 * 340.0, looped.card_to as f64 * 340.0);
        let (left, right) = (first.iter().map(|p| p.0).fold(f64::MAX, f64::min), first.iter().map(|p| p.0).fold(0.0, f64::max));
        assert!((left - card_from).abs() < 0.2);
        assert!(((right - left) - (card_to - card_from) / 4.0).abs() < 0.2);
        // Over the song going out only.
        assert!(first.iter().all(|p| p.1 < PICTURE_HEIGHT / 2.0));
        // Three copies after it, the last ending where the mix does.
        let rest = points(&looped.loop_rest);
        assert_eq!(looped.loop_rest.matches('M').count(), 3);
        assert!((rest.iter().map(|p| p.0).fold(0.0, f64::max) - (card_to - 0.75)).abs() < 0.2);
        // A loop longer than the mix fills it and has nothing to repeat.
        let long = picture(Some(16.0));
        assert!((points(&long.loop_first).iter().map(|p| p.0).fold(0.0, f64::max) - card_to).abs() < 0.2);
        assert_eq!(long.loop_rest, "M 0 0");
    }
}
