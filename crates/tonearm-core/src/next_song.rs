//! When the next song gets ready and how the playing one runs into it, the
//! same on both apps: opened ahead of time, then started gaplessly, by a
//! crossfade or by a mix. Each app's tick works out which song follows,
//! whether it is opened or armed and the plan for the pair, then carries
//! out the `Action` that `decide` returns. Loading audio, the engine and
//! the screens stay in the apps.
//!
//! Positions are the mixer's own, never a Cast-adjusted time.

use crate::analysis::Analysis;
use crate::mix::Transition;
use crate::transition::{self, Settings, Volume};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long before the fade the next song starts opening. Its link and
/// first bytes can take a while to come.
pub const PREPARE_AHEAD: f32 = 30.0;
/// Opening the next song this far ahead leaves time to fetch and analyze
/// it before a beat matched mix, which can start well before the end: a
/// 16 bar mix finishing up to 45 s before the end starts over a minute
/// and a half before it in a slow song.
pub const PREPARE_AHEAD_MIXING: f32 = 120.0;
/// In a mix, the next song opens this far into the playing one, whatever
/// the plan: opened, it downloads whole and gets analyzed, so the mix can
/// be beat matched however early it starts. Not at once, so the playing
/// song's own download goes first.
pub const PREPARE_AFTER_MIXING: f32 = 20.0;
/// How long before a beat matched mix the player hands it to the engine,
/// which then starts it to the frame. Covers the slow tick and the audio
/// thread's position reports.
pub const MIX_LEAD: f32 = 0.5;
/// A beat matched mix handed over this late at the most (a slow tick, a
/// stall) still plays beat matched, from part way through, as if it had
/// started on time. Later than that it falls back to a fade at the end.
pub const LATE_MOST: f32 = 4.0;
/// A plan that would start within this many seconds of the playhead is
/// not swapped for a new one (a song just analyzed, lyrics just in), and
/// nor is one about to start: the mix plays as it was about to.
pub const LOCK_AHEAD: f32 = 15.0;
/// How many bars a quick mix into a song picked by hand lasts.
pub const HAND_MIX_BARS: u32 = 2;
/// How soon after the picked song opens a quick mix starts, at the least:
/// time to hand it over before its downbeat.
pub const HAND_MIX_LEAD: f32 = 1.0;
/// A fade shorter than this, left after a late start, is not worth it.
pub const SHORTEST_FADE: f32 = 0.5;
/// How long a song picked by hand may take to open before it starts the
/// plain way instead of fading in.
pub const HAND_FADE_WAIT: Duration = Duration::from_secs(8);

/// How the playing song runs into the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mixing {
    /// The next song starts the moment this one ends.
    Gapless,
    /// A crossfade of about this many seconds, the same every time: the
    /// Basic crossfade mode.
    Crossfade(f32),
    /// A crossfade of about this many seconds that uses the songs'
    /// analysis: the Automix crossfade mode. It skips a silent intro and
    /// starts early before a quiet ending.
    Automix(f32),
    /// A mix, in a playlist with mix mode on or a preview, of about this
    /// many seconds.
    Mix(f32),
}

impl Mixing {
    /// About how long the fade or mix lasts. Zero for gapless.
    pub fn seconds(self) -> f32 {
        match self {
            Mixing::Gapless => 0.0,
            Mixing::Crossfade(s) | Mixing::Automix(s) | Mixing::Mix(s) => s,
        }
    }

    pub fn is_mix(self) -> bool {
        matches!(self, Mixing::Mix(_))
    }

    /// Whether the plan uses the songs' analysis, so the analyzer should
    /// run.
    pub fn uses_analysis(self) -> bool {
        matches!(self, Mixing::Automix(_) | Mixing::Mix(_))
    }
}

/// How songs run into each other with the crossfade setting at
/// `crossfade_s` and `automix` when the crossfade mode is Automix:
/// Automix's Default style is an analysed crossfade, its Experimental
/// style full mixes, beat matched, in any list. `mix` is a playlist with
/// mix mode on, or the mix editor's preview: those always mix, even with
/// crossfade off, so one playlist can mix while the rest play gaplessly.
pub fn mixing(crossfade_s: u32, automix: bool, mix: bool) -> Mixing {
    mixing_as(crossfade_s, automix, mix, crate::settings::automix_experimental())
}

/// `mixing` with the Automix style given: `experimental` for full mixes.
pub fn mixing_as(crossfade_s: u32, automix: bool, mix: bool, experimental: bool) -> Mixing {
    match crossfade_s {
        0 if mix => Mixing::Mix(transition::MIX_MODE_SECONDS as f32),
        s if mix => Mixing::Mix(s as f32),
        0 => Mixing::Gapless,
        s if automix && experimental => Mixing::Mix(s as f32),
        s if automix => Mixing::Automix(s as f32),
        s => Mixing::Crossfade(s as f32),
    }
}

/// About how long mixes last, in seconds, for the mix editor: as its
/// preview has it, where a crossfade of 0 still mixes.
pub fn mix_length(crossfade_s: u32) -> f64 {
    mixing_as(crossfade_s, false, true, true).seconds() as f64
}

/// What is known of the two songs a transition joins.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pair<'a> {
    /// The playing song's analysis and the next one's, once analyzed.
    pub out: Option<&'a Analysis>,
    pub inn: Option<&'a Analysis>,
    /// The transition saved for the pair, if one was.
    pub saved: Option<Settings>,
    /// The settings being tried in the mix editor for this pair, if any.
    pub preview: Option<Settings>,
    /// When each song has singing, as far as its synced lyrics are known
    /// (`transition::Voices::of`), so a mix keeps two voices apart.
    pub voices: Option<&'a transition::Voices>,
}

/// The transition from the playing song, `duration` seconds long, into the
/// next one. None when the next song starts gaplessly. Settings being
/// previewed come first, then the pair's saved transition (edited by hand;
/// the apps pass it in a playlist with mix mode on), then Auto's pick for
/// the two songs, beat matched when mixing. The Basic crossfade leaves the
/// analysis out.
pub fn plan_next(m: Mixing, pair: &Pair, duration: f32) -> Option<(Settings, Transition)> {
    if m == Mixing::Gapless {
        return None;
    }
    let (out, inn) = if m.uses_analysis() { (pair.out, pair.inn) } else { (None, None) };
    let saved = if m.uses_analysis() { pair.saved } else { None };
    let settings = pair.preview.or(saved).unwrap_or_else(|| Settings::auto(out, inn, m.is_mix()));
    let plan = transition::plan_with(settings, out, duration as f64, inn, m.seconds() as f64, pair.voices);
    Some((settings, plan))
}

/// Bumped whenever a planned transition may have gone stale: a saved
/// transition changed, or a song was analyzed.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// Marks every kept plan stale, so the next tick plans its pair again.
pub fn replan() {
    EPOCH.fetch_add(1, Ordering::SeqCst);
}

fn epoch() -> u64 {
    EPOCH.load(Ordering::SeqCst)
}

/// The plan for the pair playing now, worked out once and kept until the
/// songs, the mixing or anything it was planned from changes.
#[derive(Default)]
pub struct PlanCache {
    kept: Option<Kept>,
}

struct Kept {
    from: String,
    into: String,
    mixing: Mixing,
    epoch: u64,
    planned: (Settings, Transition),
}

impl PlanCache {
    /// The plan from `from` into `into`, from `make` the first time.
    /// Nothing for gapless, without calling `make`.
    pub fn plan(
        &mut self,
        from: &str,
        into: &str,
        m: Mixing,
        make: impl FnOnce() -> Option<(Settings, Transition)>,
    ) -> Option<(Settings, Transition)> {
        self.plan_at(from, into, m, None, make)
    }

    /// `plan`, with the playing song at `at` (position, duration): a plan
    /// gone stale is kept rather than swapped when the mix is about to
    /// start, or when the new one would start too soon to make (`LOCK_AHEAD`),
    /// so the same pair doesn't mix differently for when its analysis or
    /// lyrics happened to come in.
    pub fn plan_at(
        &mut self,
        from: &str,
        into: &str,
        m: Mixing,
        at: Option<(f32, f32)>,
        make: impl FnOnce() -> Option<(Settings, Transition)>,
    ) -> Option<(Settings, Transition)> {
        if m == Mixing::Gapless {
            return None;
        }
        let now = epoch();
        let mut keep_if_late = None;
        if let Some(k) = &mut self.kept {
            if k.from == from && k.into == into && k.mixing == m {
                if k.epoch == now {
                    return Some(k.planned.clone());
                }
                if let Some((position, duration)) = at {
                    let old = start_of(duration, &k.planned.1) - position;
                    // Still to come, or late enough to recover, and close.
                    if old >= -LATE_MOST && old < LOCK_AHEAD {
                        k.epoch = now;
                        return Some(k.planned.clone());
                    }
                    if old >= -LATE_MOST {
                        keep_if_late = Some((position, duration));
                    }
                }
            }
        }
        let planned = make()?;
        if let Some((position, duration)) = keep_if_late {
            // The new plan would start too soon (or already passed): the
            // old one, still ahead, plays.
            if start_of(duration, &planned.1) - position < LOCK_AHEAD {
                let k = self.kept.as_mut().expect("kept above");
                k.epoch = now;
                return Some(k.planned.clone());
            }
        }
        self.kept = Some(Kept {
            from: from.to_string(),
            into: into.to_string(),
            mixing: m,
            epoch: now,
            planned: planned.clone(),
        });
        Some(planned)
    }

    /// Forgets the kept plan, as when the settings being previewed change.
    pub fn forget(&mut self) {
        self.kept = None;
    }

    /// Whether the kept plan joins the song `video_id`.
    pub fn involves(&self, video_id: &str) -> bool {
        self.kept.as_ref().is_some_and(|k| k.from == video_id || k.into == video_id)
    }
}

/// Where the next song stands in the engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Next {
    /// Not opened, or opened for another song or place in the queue.
    Closed,
    /// Opened, still loading.
    Opening,
    /// Opened and ready to start.
    Ready,
    /// Handed to the engine to start the moment this song ends.
    Armed,
}

impl Next {
    /// From whether it was opened for this song, whether the engine has it
    /// ready, and whether it is armed.
    pub fn of(opened: bool, ready: bool, armed: bool) -> Next {
        match (opened, ready, armed) {
            (false, _, _) => Next::Closed,
            (true, _, true) => Next::Armed,
            (true, true, false) => Next::Ready,
            (true, false, false) => Next::Opening,
        }
    }
}

/// One tick's view of the playing song and the next one.
#[derive(Clone, Copy, Debug)]
pub struct Tick<'a> {
    /// Where the playing song is, and how long it is, in seconds.
    pub position: f32,
    pub duration: f32,
    pub mixing: Mixing,
    /// Whether a song follows this one at its end. Not under repeat one,
    /// nor when the sleep timer stops after this song.
    pub follows: bool,
    /// The plan into the next song, from `plan_next`. None for gapless.
    pub plan: Option<&'a (Settings, Transition)>,
    pub next: Next,
}

/// What the app does this tick.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Nothing yet.
    Wait,
    /// Nothing follows any more: forget the opened song, and unarm it in
    /// the engine if it was armed.
    Drop,
    /// Open the next song in the engine.
    Prepare,
    /// Arm the opened song to start the moment this one ends.
    Follow,
    /// Move on to the next song, mixing into it by `plan`. `show_mix` says
    /// whether Now playing shows the mix animation.
    Start { plan: Transition, show_mix: bool },
}

/// What to do this tick. If the next song is not open in time, nothing
/// happens: the song ends and the next one starts the usual way.
pub fn decide(t: &Tick) -> Action {
    if t.duration <= 0.0 {
        return Action::Wait;
    }
    if !t.follows {
        return Action::Drop;
    }
    let left = t.duration - t.position;
    let (ready, armed) = match t.next {
        // Also opens it again when the queue changed underneath.
        Next::Closed => {
            let ahead = prepare_ahead(t.duration, t.plan.map(|(_, p)| p), t.mixing);
            return if left <= ahead { Action::Prepare } else { Action::Wait };
        }
        Next::Opening => (false, false),
        Next::Ready => (true, false),
        Next::Armed => (true, true),
    };
    // Gapless: the engine starts the next song to the frame.
    let Some((settings, plan)) = t.plan else {
        return if ready && !armed { Action::Follow } else { Action::Wait };
    };
    // Every mix shows the mix animation: mix mode's and Automix's, in a
    // playlist or not. Only a Basic crossfade just fades.
    let show_mix = t.mixing.uses_analysis();
    // Beat matched: handed over just before its downbeat, and the engine
    // starts it to the frame.
    if let Some(at) = plan.out_at {
        let at = at as f32;
        if t.position < at - MIX_LEAD {
            return Action::Wait;
        }
        if ready && t.position <= at {
            return Action::Start { plan: plan.clone(), show_mix };
        }
        // A little late (a slow tick): from part way through, still on
        // the beat.
        if let Some(by) = late_by(plan, t.position).filter(|_| ready) {
            return Action::Start { plan: from_part_way(plan, by), show_mix };
        }
        // Reached too late, as after a seek: the same style, unmatched.
    }
    // A cut not on the beat comes at the very end of the song, which is a
    // gapless start. The engine makes that to the frame; a tick could not.
    if settings.volume == Volume::Cut {
        return if ready && !armed { Action::Follow } else { Action::Wait };
    }
    let length = plan.length as f32;
    if left > length || !ready || left < SHORTEST_FADE.min(length) {
        return Action::Wait;
    }
    // Reached late, it mixes over what is left rather than cutting the old
    // song short.
    let mut unmatched = *settings;
    unmatched.beatmatch = false;
    unmatched.bars = 0;
    let plan = transition::plan(unmatched, None, t.duration as f64, None, left.min(length) as f64);
    Action::Start { plan, show_mix }
}

/// How many seconds before the playing song's end the next one starts
/// opening. A beat matched mix may start well before the end, and one not
/// yet planned needs time to fetch and analyze the next song.
pub fn prepare_ahead(duration: f32, plan: Option<&Transition>, m: Mixing) -> f32 {
    let ahead = match plan.map(|p| (p.out_at, p.length as f32)) {
        Some((Some(at), _)) => duration - at as f32 + PREPARE_AHEAD,
        Some((None, length)) if m.uses_analysis() => length + PREPARE_AHEAD_MIXING,
        Some((None, length)) => length + PREPARE_AHEAD,
        None => PREPARE_AHEAD,
    };
    // A mix or an Automix crossfade needs the next song analyzed, so it
    // opens early whatever the plan says for now.
    if m.uses_analysis() {
        ahead.max(duration - PREPARE_AFTER_MIXING)
    } else {
        ahead
    }
}

/// Where a plan starts in the playing song, `duration` seconds long: its
/// downbeat, or its length before the end.
pub fn start_of(duration: f32, plan: &Transition) -> f32 {
    plan.out_at.map_or(duration - plan.length as f32, |at| at as f32)
}

/// How far into a beat matched plan to start it, handed over at
/// `position`, past its downbeat: None when it is on time, or too late to
/// pick up on the beat (`LATE_MOST`, a quarter of the mix), or loops the
/// old song from the mix's start, which a late start would break.
pub fn late_by(plan: &Transition, position: f32) -> Option<f64> {
    let at = plan.out_at? as f32;
    if position <= at || plan.out_loop.is_some() {
        return None;
    }
    // A moment ahead of where the old song will be when the engine has it.
    let by = (position - at + MIX_LEAD) as f64;
    (by <= LATE_MOST.min(plan.length as f32 / 4.0) as f64).then_some(by)
}

/// Seconds of a song played by a speed lane over the first `t` seconds of
/// a transition: `t` at its own speed.
fn played(plan: &Transition, side: crate::mix::Side, t: f64) -> f64 {
    let speed = plan.lanes.iter().find(|l| l.side == side && l.param == crate::mix::Param::Speed);
    let steps = 100;
    let dt = t / steps as f64;
    (0..steps).map(|i| speed.and_then(|l| l.value((i as f64 + 0.5) * dt)).map_or(1.0, f64::from) * dt).sum()
}

/// A beat matched plan begun `by` seconds into it: each song starts where
/// it would have got to by then, and the lanes carry on from there, so a
/// late start stays on the beat and sounds as the rest of the mix would.
pub fn from_part_way(plan: &Transition, by: f64) -> Transition {
    use crate::mix::{Key, Side};
    let mut late = plan.clone();
    late.out_at = plan.out_at.map(|at| at + played(plan, Side::Out, by));
    late.in_from = plan.in_from + played(plan, Side::In, by);
    late.length = (plan.length - by).max(0.0);
    for lane in &mut late.lanes {
        let Some(now) = lane.value(by) else { continue };
        let linear = crate::mix::Curve::Linear;
        let mut keys = vec![Key { at: 0.0, value: now, curve: linear }];
        let mut rest = lane.keys.iter().filter(|k| k.at > by);
        // The step it was part way through, in short straight pieces, so
        // it keeps its shape where cut.
        if let Some(next) = rest.next() {
            let mut t = by + 0.25;
            while t < next.at {
                keys.push(Key { at: t - by, value: lane.value(t).unwrap_or(now), curve: linear });
                t += 0.25;
            }
            keys.push(Key { at: next.at - by, value: next.value, curve: linear });
        }
        keys.extend(rest.map(|k| Key { at: k.at - by, ..*k }));
        lane.keys = keys;
    }
    late
}

/// Where the mix into the next song starts, in seconds of the playing one,
/// for the marker on the seek bar. None when it would be in the first
/// quarter of the song.
pub fn mix_start(duration: f32, plan: &Transition) -> Option<f32> {
    let start = start_of(duration, plan);
    (start > duration * 0.25).then_some(start)
}

/// The stretch of the playing song the mix takes, start and end in its
/// seconds, for the band of light on the seek bar: from `mix_start` for
/// the length of the overlap, no further than the song's end.
pub fn mix_span(duration: f32, plan: &Transition) -> Option<(f32, f32)> {
    let start = mix_start(duration, plan)?;
    Some((start, (start + plan.length as f32).min(duration).max(start)))
}

/// `mix_span` at `position`, where the mix will really be: a beat matched
/// one passed too late to pick up (as `decide` falls back) is a fade over
/// the last of the song instead, and the band moves there.
pub fn mix_span_at(duration: f32, position: f32, plan: &Transition) -> Option<(f32, f32)> {
    let missed = plan.out_at.is_some_and(|at| position > at as f32 && late_by(plan, position).is_none());
    if missed {
        let length = (plan.length as f32).min(duration - position).max(0.0);
        return (length >= SHORTEST_FADE).then(|| (duration - length, duration));
    }
    mix_span(duration, plan)
}

/// The stretch of the song coming in that the mix takes, start and end in
/// its own seconds: from where it starts playing, as far as it gets by
/// the time the old song is gone, at the speeds the mix plays it.
pub fn mix_in_span(plan: &Transition) -> (f32, f32) {
    let played = played(plan, crate::mix::Side::In, plan.length);
    (plan.in_from as f32, (plan.in_from + played) as f32)
}

/// What the band of light on the seek bar covers at `position` seconds of
/// the song playing: while it is still mixing in (`mixing_in`, its
/// `mix_in_span`), what is left of that, the playhead eating into it as
/// the old song fades; after, the mix into the next song (`next`), if any.
/// So the band carries on through the mix rather than vanishing as the
/// new song takes over the bar.
pub fn seek_band(position: f32, mixing_in: Option<(f32, f32)>, next: Option<(f32, f32)>) -> Option<(f32, f32)> {
    match mixing_in {
        Some((from, to)) if position < to && position > from - 2.0 => Some((position.max(from), to)),
        _ => next,
    }
}

/// How long a song picked by hand crossfades from the playing one, or None
/// when it should simply start: crossfading picked songs is off (`on`),
/// the crossfade is off, nothing is playing, or too little of the playing
/// song is left. A short song left shortens the fade to what it has.
pub fn hand_fade_seconds(on: bool, crossfade_s: u32, playing: bool, duration: f32, position: f32) -> Option<f32> {
    if !on || crossfade_s == 0 || !playing {
        return None;
    }
    let left = duration - position;
    if duration <= 0.0 || left < SHORTEST_FADE {
        return None;
    }
    Some((crossfade_s as f32).min(left))
}

/// The plain crossfade into a song picked by hand, `seconds` long, from a
/// song `duration` seconds long.
pub fn hand_plan(duration: f32, seconds: f32) -> Transition {
    transition::plan(Settings::auto(None, None, false), None, duration as f64, None, seconds as f64)
}

/// A quick beat matched mix into a song picked by hand in a mix, over
/// `HAND_MIX_BARS` bars from the playing song's next downbeat at least
/// `HAND_MIX_LEAD` seconds after `position`, into the new song's intro.
/// None when the two songs can't be beat matched (not analyzed, tempos too
/// far apart) or too little of the playing song is left, for a plain fade.
pub fn hand_mix(out: Option<&Analysis>, inn: Option<&Analysis>, duration: f32, position: f32) -> Option<Transition> {
    let (a, b) = (out?, inn?);
    let ride = crate::settings::automix_experimental();
    let seconds = 4.0 * HAND_MIX_BARS as f64 * a.beat();
    transition::why_unmatched_riding(Some(a), duration as f64, Some(b), seconds, HAND_MIX_BARS, ride)
        .is_none()
        .then_some(())?;
    let mut settings = Settings::auto_as(Some(a), Some(b), true, ride);
    settings.bars = HAND_MIX_BARS;
    // Moved by hand counts from the 4 bar timing, which a moved mix keeps.
    settings.timing = 2;
    settings.out_shift = 1e-6;
    let found = transition::plan_with(settings, Some(a), duration as f64, Some(b), seconds, None);
    // Half a beat on, so landing on the nearest beat keeps it ahead.
    let want = (position + HAND_MIX_LEAD) as f64 + a.beat() / 2.0;
    settings.out_shift = want - found.out_at?;
    if settings.out_shift == 0.0 {
        settings.out_shift = 1e-6;
    }
    let plan = transition::plan_with(settings, Some(a), duration as f64, Some(b), seconds, None);
    let at = plan.out_at? as f32;
    // Somewhere without a steady beat the move doesn't land on one.
    let on_beat = a.beats.iter().any(|&beat| (beat - at).abs() < 0.03);
    (on_beat && at >= position + HAND_MIX_LEAD / 2.0 && at + plan.length as f32 <= duration).then_some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transition::Preset;

    fn analysed(length: f32, waveform: Vec<u8>, beats: Vec<f32>, bpm: f32) -> Analysis {
        Analysis {
            length,
            bpm,
            bpm_confidence: 0.9,
            grid_start: beats.first().copied().unwrap_or(0.0),
            beats,
            downbeats: Vec::new(),
            key: None,
            key_confidence: 0.0,
            waveform,
        }
    }

    /// Ten frames a second: silent for `quiet_start` seconds, then loud,
    /// then fading to nothing over the last `fade` seconds.
    fn shaped(length: f32, quiet_start: f32, fade: f32) -> Analysis {
        let frames = (length * 10.0) as usize;
        let mut waveform = Vec::new();
        for i in 0..frames {
            let t = i as f32 / 10.0;
            let level = if t < quiet_start {
                0.0
            } else if t > length - fade {
                200.0 * (length - t) / fade
            } else {
                200.0
            };
            waveform.extend([level as u8; 3]);
        }
        analysed(length, waveform, Vec::new(), 0.0)
    }

    fn steady(bpm: f32, grid_start: f32, length: f32) -> Analysis {
        let beat = 60.0 / bpm;
        let beats = (0..).map(|n| grid_start + n as f32 * beat).take_while(|&t| t < length - 10.0).collect();
        analysed(length, Vec::new(), beats, bpm)
    }

    fn tick<'a>(position: f32, m: Mixing, plan: Option<&'a (Settings, Transition)>, next: Next) -> Tick<'a> {
        Tick { position, duration: 200.0, mixing: m, follows: true, plan, next }
    }

    #[test]
    fn the_automix_style_decides_mixes_everywhere() {
        for experimental in [false, true] {
            assert_eq!(mixing_as(0, false, false, experimental), Mixing::Gapless);
            assert_eq!(mixing_as(0, true, false, experimental), Mixing::Gapless);
            assert_eq!(mixing_as(6, false, false, experimental), Mixing::Crossfade(6.0));
            // Mix mode and the editor's preview mix, even with crossfade off.
            assert_eq!(mixing_as(0, true, true, experimental), Mixing::Mix(8.0));
            assert_eq!(mixing_as(6, false, true, experimental), Mixing::Mix(6.0));
        }
        // Automix: Default an analysed crossfade, Experimental full mixes.
        assert_eq!(mixing_as(6, true, false, false), Mixing::Automix(6.0));
        assert_eq!(mixing_as(6, true, false, true), Mixing::Mix(6.0));
        assert_eq!(mix_length(0), 8.0);
        assert_eq!(mix_length(12), 12.0);
    }

    #[test]
    fn gapless_opens_ahead_and_arms_once() {
        let m = Mixing::Gapless;
        assert!(plan_next(m, &Pair::default(), 200.0).is_none());
        assert_eq!(decide(&tick(160.0, m, None, Next::Closed)), Action::Wait);
        assert_eq!(decide(&tick(171.0, m, None, Next::Closed)), Action::Prepare);
        assert_eq!(decide(&tick(172.0, m, None, Next::Opening)), Action::Wait);
        assert_eq!(decide(&tick(173.0, m, None, Next::Ready)), Action::Follow);
        assert_eq!(decide(&tick(174.0, m, None, Next::Armed)), Action::Wait);
    }

    #[test]
    fn nothing_following_drops_the_next_song() {
        let mut t = tick(100.0, Mixing::Gapless, None, Next::Armed);
        t.follows = false;
        assert_eq!(decide(&t), Action::Drop);
        // Before the length is known, nothing at all.
        t.duration = 0.0;
        assert_eq!(decide(&t), Action::Wait);
    }

    #[test]
    fn a_plain_crossfade_starts_its_length_before_the_end() {
        let m = Mixing::Crossfade(6.0);
        let planned = plan_next(m, &Pair::default(), 200.0).unwrap();
        assert_eq!(planned.0.preset, Preset::Auto);
        assert!(planned.1.out_at.is_none());
        assert_eq!(planned.1.length, 6.0);
        assert_eq!(decide(&tick(163.0, m, Some(&planned), Next::Closed)), Action::Wait);
        assert_eq!(decide(&tick(165.0, m, Some(&planned), Next::Closed)), Action::Prepare);
        assert_eq!(decide(&tick(193.0, m, Some(&planned), Next::Ready)), Action::Wait);
        assert_eq!(decide(&tick(194.5, m, Some(&planned), Next::Opening)), Action::Wait);
        match decide(&tick(194.0, m, Some(&planned), Next::Ready)) {
            Action::Start { plan, show_mix } => {
                assert_eq!(plan.length, 6.0);
                assert!(!show_mix);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_late_crossfade_mixes_over_what_is_left() {
        let m = Mixing::Crossfade(6.0);
        let planned = plan_next(m, &Pair::default(), 200.0).unwrap();
        match decide(&tick(197.0, m, Some(&planned), Next::Ready)) {
            Action::Start { plan, .. } => assert!((plan.length - 3.0).abs() < 1e-3),
            other => panic!("{other:?}"),
        }
        assert_eq!(decide(&tick(199.7, m, Some(&planned), Next::Ready)), Action::Wait);
    }

    #[test]
    fn a_beat_matched_mix_starts_on_its_downbeat() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(124.0, 1.1, 180.0));
        let m = Mixing::Mix(8.0);
        let pair = Pair { out: Some(&out), inn: Some(&inn), ..Pair::default() };
        let planned = plan_next(m, &pair, 200.0).unwrap();
        let at = planned.1.out_at.unwrap() as f32;
        let ahead = prepare_ahead(200.0, Some(&planned.1), m);
        assert!((ahead - (200.0 - at + PREPARE_AHEAD).max(200.0 - PREPARE_AFTER_MIXING)).abs() < 1e-3);
        assert_eq!(decide(&tick(at - 1.0, m, Some(&planned), Next::Ready)), Action::Wait);
        match decide(&tick(at - 0.2, m, Some(&planned), Next::Ready)) {
            Action::Start { plan, show_mix } => {
                assert_eq!(plan, planned.1);
                assert!(show_mix);
            }
            other => panic!("{other:?}"),
        }
        // A moment past it, still beat matched, from part way through.
        assert!(matches!(decide(&tick(at + 1.0, m, Some(&planned), Next::Ready)), Action::Start { .. }));
        // Well past it, as after a seek, it waits for the unmatched fade.
        assert_eq!(decide(&tick(at + 10.0, m, Some(&planned), Next::Ready)), Action::Wait);
        assert_eq!(mix_start(200.0, &planned.1), Some(at));
    }

    #[test]
    fn a_cut_is_left_to_the_engine() {
        let m = Mixing::Mix(8.0);
        let pair = Pair { saved: Some(Settings::preset(Preset::Cut)), ..Pair::default() };
        let planned = plan_next(m, &pair, 200.0).unwrap();
        assert_eq!(decide(&tick(199.0, m, Some(&planned), Next::Ready)), Action::Follow);
        assert_eq!(decide(&tick(199.5, m, Some(&planned), Next::Armed)), Action::Wait);
    }

    #[test]
    fn a_mix_not_beat_matched_opens_further_ahead() {
        let planned = plan_next(Mixing::Mix(8.0), &Pair::default(), 200.0).unwrap();
        assert!(planned.1.out_at.is_none());
        let length = planned.1.length as f32;
        assert_eq!(prepare_ahead(200.0, Some(&planned.1), Mixing::Crossfade(8.0)), length + PREPARE_AHEAD);
        // A mix opens it early whatever, to analyze it in time.
        assert_eq!(prepare_ahead(200.0, Some(&planned.1), Mixing::Mix(8.0)), 200.0 - PREPARE_AFTER_MIXING);
        assert_eq!(prepare_ahead(200.0, None, Mixing::Gapless), PREPARE_AHEAD);
    }

    #[test]
    fn a_preview_comes_before_the_saved_transition() {
        let pair = Pair {
            saved: Some(Settings::preset(Preset::Rise)),
            preview: Some(Settings::preset(Preset::Cut)),
            ..Pair::default()
        };
        assert_eq!(plan_next(Mixing::Mix(8.0), &pair, 200.0).unwrap().0.preset, Preset::Cut);
        let pair = Pair { preview: None, ..pair };
        assert_eq!(plan_next(Mixing::Mix(8.0), &pair, 200.0).unwrap().0.preset, Preset::Rise);
        // An edited mix plays under either Automix style; the Basic
        // crossfade leaves it out.
        assert_eq!(plan_next(Mixing::Automix(6.0), &pair, 200.0).unwrap().0.preset, Preset::Rise);
        assert_eq!(plan_next(Mixing::Crossfade(6.0), &pair, 200.0).unwrap().0.preset, Preset::Auto);
    }

    #[test]
    fn automix_skips_silence_and_quiet_tails() {
        let out = shaped(200.0, 0.0, 20.0);
        let inn = shaped(180.0, 5.0, 0.0);
        let pair = Pair { out: Some(&out), inn: Some(&inn), ..Pair::default() };
        let (_, plan) = plan_next(Mixing::Automix(6.0), &pair, 200.0).unwrap();
        assert!(plan.in_from >= 4.5, "starts at {}", plan.in_from);
        let at = plan.out_at.expect("starts before the quiet tail");
        assert!(at < 194.0 - 1.0, "starts at {at}");
        assert_eq!(plan.length, 6.0);
        // Automix mixes too, so it shows the mix animation.
        let planned = (Settings::auto(None, None, false), plan);
        match decide(&tick(at as f32, Mixing::Automix(6.0), Some(&planned), Next::Ready)) {
            Action::Start { show_mix, .. } => assert!(show_mix),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_basic_crossfade_ignores_the_analysis() {
        let out = shaped(200.0, 0.0, 20.0);
        let inn = shaped(180.0, 5.0, 0.0);
        let pair = Pair { out: Some(&out), inn: Some(&inn), ..Pair::default() };
        let (_, plan) = plan_next(Mixing::Crossfade(6.0), &pair, 200.0).unwrap();
        assert_eq!(plan.in_from, 0.0);
        assert!(plan.out_at.is_none());
        assert_eq!(plan.length, 6.0);
    }

    #[test]
    fn the_cache_keeps_a_plan_until_something_changes() {
        let mut cache = PlanCache::default();
        let m = Mixing::Crossfade(6.0);
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            plan_next(m, &Pair::default(), 200.0)
        };
        cache.plan("a", "b", m, make);
        cache.plan("a", "b", m, make);
        assert_eq!(made.get(), 1);
        assert!(cache.involves("b") && !cache.involves("c"));
        cache.plan("a", "c", m, make);
        assert_eq!(made.get(), 2);
        replan();
        cache.plan("a", "c", m, make);
        assert_eq!(made.get(), 3);
        cache.plan("a", "c", Mixing::Crossfade(4.0), make);
        assert_eq!(made.get(), 4);
        cache.forget();
        cache.plan("a", "c", Mixing::Crossfade(4.0), make);
        assert_eq!(made.get(), 5);
        assert!(cache.plan("a", "c", Mixing::Gapless, make).is_none());
        assert_eq!(made.get(), 5);
    }

    #[test]
    fn a_picked_song_fades_over_what_is_left() {
        assert_eq!(hand_fade_seconds(true, 6, true, 200.0, 100.0), Some(6.0));
        assert_eq!(hand_fade_seconds(true, 6, true, 200.0, 197.0), Some(3.0));
        assert_eq!(hand_fade_seconds(true, 6, true, 200.0, 199.8), None);
        assert_eq!(hand_fade_seconds(false, 6, true, 200.0, 100.0), None);
        assert_eq!(hand_fade_seconds(true, 0, true, 200.0, 100.0), None);
        assert_eq!(hand_fade_seconds(true, 6, false, 200.0, 100.0), None);
        assert_eq!(hand_fade_seconds(true, 6, true, 0.0, 0.0), None);
        let plan = hand_plan(200.0, 6.0);
        assert_eq!(plan.length, 6.0);
        assert!(plan.out_at.is_none());
    }

    #[test]
    fn the_mix_in_span_follows_the_new_songs_speed() {
        use crate::mix::{Curve, Lane, Param, Side};
        let mut plan = Transition::fade(10.0);
        plan.in_from = 5.0;
        assert_eq!(mix_in_span(&plan), (5.0, 15.0));
        // Starting 10% fast, easing back to as recorded: about 10.5 s of song.
        plan.lanes.push(Lane::new(Side::In, Param::Speed, &[(0.0, 1.1, Curve::Linear), (10.0, 1.0, Curve::Linear)]));
        let (from, to) = mix_in_span(&plan);
        assert_eq!(from, 5.0);
        assert!((to - 15.5).abs() < 0.01, "{to}");
    }

    fn matched_at(out_at: f64, length: f64) -> Transition {
        use crate::mix::{Curve, Lane, Param, Side};
        let mut plan = Transition::fade(length);
        plan.out_at = Some(out_at);
        plan.in_from = 10.0;
        plan.lanes.push(Lane::new(Side::In, Param::Speed, &[(0.0, 1.02, Curve::Linear), (length, 1.02, Curve::Linear)]));
        plan
    }

    #[test]
    fn a_late_start_picks_the_mix_up_on_the_beat() {
        let plan = matched_at(100.0, 16.0);
        let late = from_part_way(&plan, 2.0);
        assert!((late.out_at.unwrap() - 102.0).abs() < 1e-6);
        assert!((late.in_from - 12.04).abs() < 1e-3, "{}", late.in_from);
        assert_eq!(late.length, 14.0);
        // Each lane carries on from where it had got to.
        for (old, new) in plan.lanes.iter().zip(&late.lanes) {
            assert!((old.value(2.0).unwrap() - new.value(0.0).unwrap()).abs() < 1e-6);
            assert!((old.value(10.0).unwrap() - new.value(8.0).unwrap()).abs() < 1e-6);
        }
    }

    #[test]
    fn a_tick_past_the_downbeat_still_beat_matches() {
        let planned = (Settings::preset(Preset::Blend), matched_at(100.0, 16.0));
        let tick = |position| Tick {
            position,
            duration: 200.0,
            mixing: Mixing::Mix(8.0),
            follows: true,
            plan: Some(&planned),
            next: Next::Ready,
        };
        match decide(&tick(100.6)) {
            Action::Start { plan, .. } => {
                // Handed over a moment ahead of the playhead, on the beat.
                assert!((plan.out_at.unwrap() - 101.1).abs() < 1e-3);
                assert!((plan.in_from - (10.0 + 1.1 * 1.02)).abs() < 1e-3);
            }
            other => panic!("{other:?}"),
        }
        // Far too late: a fade over the end instead, which the band shows.
        assert_eq!(decide(&tick(110.0)), Action::Wait);
        assert_eq!(mix_span_at(200.0, 110.0, &planned.1), Some((184.0, 200.0)));
        assert_eq!(mix_span_at(200.0, 90.0, &planned.1), Some((100.0, 116.0)));
    }

    #[test]
    fn a_plan_about_to_play_is_not_swapped() {
        let mut cache = PlanCache::default();
        let mix = Mixing::Mix(8.0);
        let first = |at| move || Some((Settings::preset(Preset::Blend), matched_at(at, 16.0)));
        cache.plan_at("a", "b", mix, Some((10.0, 200.0)), first(100.0));
        // Ten seconds from the mix, the song's analysis comes in: it stays.
        replan();
        let kept = cache.plan_at("a", "b", mix, Some((90.0, 200.0)), first(60.0)).unwrap();
        assert_eq!(kept.1.out_at, Some(100.0));
        // Long before it, a new plan that would start in five seconds
        // doesn't take over either.
        let mut cache = PlanCache::default();
        cache.plan_at("a", "b", mix, Some((10.0, 200.0)), first(100.0));
        replan();
        let kept = cache.plan_at("a", "b", mix, Some((50.0, 200.0)), first(55.0)).unwrap();
        assert_eq!(kept.1.out_at, Some(100.0));
        // One with time to make does.
        replan();
        let new = cache.plan_at("a", "b", mix, Some((50.0, 200.0)), first(120.0)).unwrap();
        assert_eq!(new.1.out_at, Some(120.0));
    }

    #[test]
    fn a_song_picked_in_a_mix_mixes_in_quickly_on_the_beat() {
        let (out, inn) = (steady(128.0, 0.4, 200.0), steady(126.0, 1.1, 180.0));
        let plan = hand_mix(Some(&out), Some(&inn), 200.0, 60.0).expect("matched");
        let at = plan.out_at.unwrap() as f32;
        assert!(at >= 60.5 && at < 63.0, "{at}");
        assert!(out.beats.iter().any(|&b| (b - at).abs() < 0.03));
        assert!((plan.length - 4.0 * HAND_MIX_BARS as f64 * 60.0 / 128.0).abs() < 0.2, "{}", plan.length);
        // Not analyzed, or too near the end: a plain fade instead.
        assert!(hand_mix(Some(&out), None, 200.0, 60.0).is_none());
        assert!(hand_mix(Some(&out), Some(&inn), 200.0, 196.0).is_none());
    }

    #[test]
    fn a_mix_opens_the_next_song_early() {
        assert_eq!(prepare_ahead(200.0, None, Mixing::Mix(8.0)), 180.0);
        assert_eq!(prepare_ahead(200.0, None, Mixing::Crossfade(8.0)), PREPARE_AHEAD);
    }

    #[test]
    fn the_band_shrinks_under_the_playhead_then_moves_on() {
        let mixing_in = Some((5.0, 15.0));
        let next = Some((180.0, 196.0));
        assert_eq!(seek_band(5.0, mixing_in, next), Some((5.0, 15.0)));
        assert_eq!(seek_band(10.0, mixing_in, next), Some((10.0, 15.0)));
        assert_eq!(seek_band(15.0, mixing_in, next), next);
        assert_eq!(seek_band(100.0, None, next), next);
        // Seeking back to the start forgets the mix it came in on.
        assert_eq!(seek_band(0.0, mixing_in, None), None);
    }
}
