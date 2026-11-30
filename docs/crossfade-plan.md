# One crossfade scheduler for both apps (built 2026-12-01)

The desktop (`src/main.rs`, around `crossfade_check`) and the phone
(`crates/tonearm-android/src/playing.rs`) each decide when to get the next
song ready, when to arm a gapless start and when to start a crossfade or a
mix. This plan moves that deciding into one pure module in tonearm-core,
`next_song.rs`. Loading audio, starting the fade in the engine and the
screens stay in each app.

## How the two differ today

Line numbers are from 2026-11-30.

1. **Plain crossfade on the phone ignores the song analysis.**
   - The desktop (`main.rs:3768-3796`) uses three things the phone doesn't:
     - a saved transition for the pair of songs;
     - skipping the next song's silent start;
     - starting earlier when the song ends on a quiet tail.
   - The phone (`playing.rs:196`) uses a fixed crossfade with no analysis.
   - Keep the desktop's way: no dead air from intros, and no fading over silence.
2. **Getting the next song ready ahead of time** works out the same on both,
   given the same plan. The only real difference comes from item 1.
3. **"Crossfade 0 in mix mode means 8 s"** is written five times: `main.rs:3744`,
   `playing.rs:302`, phone `mix.rs` (three places) and desktop `mixing.rs:665`.
   It should move to core.
4. **Previewing a transition.** The phone always mixes a preview. The desktop
   only does when the playlist is mixed, so with crossfade at 0 a desktop
   preview plays gapless. That looks like a desktop bug; check it by ear.
5. **Working out the transition.** The desktop works it out once per pair and
   keeps it. The phone reads the analysis and saved transitions from disk on
   every tick. Keep the desktop's way, in core.
6. **Song length.** When the engine hasn't stated the length yet, the desktop
   uses the one the lookup gave. The phone waits for the engine, so it does
   no crossfade until then. Keep the desktop's way.
7. **Loudness before a gapless start.** The desktop looks it up first; the
   phone corrects it a moment later. Both work.
8. **When the mix animation shows.** The desktop shows it in mix mode only.
   The phone shows it for any crossfade of 2 s or more.
9. **The "mix starts here" marker** on the seek bar exists on the desktop
   only. Core could give the phone its position too.
10. **A song you pick by hand mid-song** gets the same fade on both. Only the
    deciding should be shared.

## Decided (2026-11-30)
- **Saved pair transitions apply in mix mode only.** Outside mix mode a pair
  gets the plain crossfade (or gapless), on both apps. This changes the
  desktop, which applied them everywhere.
- **A preview always mixes** (item 4). The desktop's gapless preview with
  crossfade at 0 is a bug to fix.
- **The mix animation shows in mix mode only** (item 8), as the desktop
  does. The phone stops showing it for plain crossfades; `decide` returns
  `show_mix` true only for `Mixing::Mix`.
- **Plain crossfade uses the analysis on both apps** (item 1): silent
  intros are skipped, and a quiet ending starts the fade early. This is the
  change you'll hear on the phone (step 4).

## Decided (2026-12-01)
- **Crossfade mode: Basic / Automix**, a new synced setting on both apps,
  Basic by default. It replaces "plain crossfade uses the analysis on both
  apps" above:
  - Basic is the fixed crossfade, with no analysis (the phone's way today).
  - Automix uses the analysis: silent intros skipped, a quiet ending starts
    the fade early. On the phone it also runs the analyzer outside mix mode
    while crossfade is on, which it otherwise keeps off to spare the battery.
  - Mix mode and previews always use the analysis, whatever this says.
  - The desktop used the analysis everywhere, so with Basic as the default
    its plain crossfades change until Automix is picked.
  - Added in step 4, on both apps.

## Core API (sketch)
```rust
pub enum Mixing { Gapless, Crossfade(f32), Mix(f32) }
pub fn mixing(crossfade_s: u32, mix_mode_or_preview: bool) -> Mixing;
pub fn plan_next(m: Mixing, pair: &Pair, duration: f32) -> Option<(Settings, Transition)>;
pub struct PlanCache { .. }  // per pair, cleared by an epoch on edits and analysis
pub enum Action { Wait, Drop, Prepare, Follow, Start { plan: Transition, show_mix: bool } }
pub fn decide(tick: &Tick) -> Action;  // position, duration, plan, next song opened/armed
pub fn prepare_ahead(duration: f32, plan: Option<&Transition>, m: Mixing) -> f32;
pub fn mix_start(duration: f32, plan: &Transition) -> Option<f32>;
pub fn hand_fade_seconds(..) -> Option<f32>;  pub fn hand_plan(duration: f32, seconds: f32) -> Transition;
```
Each app's tick works out which song follows, whether it is opened or armed,
and the plan from its cache, then carries out the action `decide` returns.
Positions are the mixer's own, never the Cast-adjusted time.

## Steps (both apps keep working after each one; all done 2026-12-01)
1. **Add the core module and its unit tests, with no callers yet.** It copies the desktop's behaviour.
2. **The desktop calls it.** This should change nothing. By ear:
   - a gapless live album;
   - a 6 s crossfade;
   - a beat-matched mix playlist;
   - a seek past the mix point;
   - a Cut transition;
   - repeat one, and the sleep timer's "end of song".
3. **The phone's mix path calls it, with the cache.** This should change nothing. By ear:
   - the same mix checks as step 2;
   - editing a transition while that pair plays.
4. **The phone's plain crossfade switches to the desktop's way.** This is the change you'll hear. By ear:
   - songs with long silent intros;
   - songs with fade-out tails;
   - gapless with crossfade at 0.
5. **Hand-picked fades on both apps use core.** By ear:
   - a skip mid-song;
   - a skip with under 1 s left;
   - a skip on a slow network (the 8 s fallback).
6. **Apply the decisions and delete the duplicated constants and helpers.**
   - Saved pairs in mix mode only: `plan_next` takes `saved` only for `Mixing::Mix`.
   - A preview always mixes.
   - The animation shows in mix mode only.

## Risks
- **Quiet tails.** On the phone, plain crossfades may begin earlier before a quiet ending. Some listeners will hear that as the song being cut off.
- **Stale plans on the phone.** With the cache, every save and preview in the mix editor must clear it, or the old transition plays.
- **Gapless arming.** It must still happen once only, and the arm must be undone when the next song changes. Otherwise a removed song plays, or one plays when repeat one is on.
- **Party, Tonearm Connect and Cast.** Run the scheduler only where the audio actually plays, and feed it the mixer's position.
