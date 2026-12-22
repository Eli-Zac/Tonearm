---
name: fix-mix
description: Improve Auto's mix timing from bad automixes the user fixed by hand, one saved as Custom or the Mixes to fix corrections.
disable-model-invocation: true
---

The user heard a bad Auto mix, dragged it to sound right in the Edit transition panel, and saved it (the chip says Custom). Their saved mix is the **ground truth**: the job is to make Auto find it on its own, for that pair and every pair like it, without moving any other saved mix.

## 1. Find the pair

Run the probe, newest saved first:

```
PROBE_LATEST=3 cargo test -p tonearm-core --lib probe_saved -- --ignored --nocapture
```

Pick the pair by the BPMs or titles the user gave (screenshots show both). Done when you have both video ids and the saved vs auto `out_at`, `in_from` and length.

When the user points at **Mixes to fix** (reported mixes fixed from any device) rather than one mix, run the probe on the server's corrections instead, which prints each pair's report reasons and notes and lists the "beats were wrong" ones first:

```
PROBE_REPORTS=1 cargo test -p tonearm-core --lib probe_saved -- --ignored --nocapture
```

Group the pairs whose saved and auto differ by cause (step 2) and fix the biggest group first; one timing way usually covers a group. "Beats were wrong" pairs are the analyser's beat tracking, not timing: list them for the user rather than fixing them here.

If saved and auto already match, the user's build is older than the code, or the mix was saved after a change: say so and stop.

## 2. Diagnose

Turn the difference into a cause in the songs' data, in beats and bars. Read each number against the **local grid** (`Analysis::local` around the point) rather than the song's global grid; the probe prints both. Extend the probe's dump with whatever the case needs (sections, edges, local grids, found downbeats); it is a scratch tool.

Causes found so far, as a starting checklist:

- **Drift**: the song's tempo there differs from its overall bpm, so its bars sit off the global grid by part of a beat. Snapping by the nearest *beat* then lands on beat 2. Snap to `nearest_downbeat` of the local part.
- **Quiet intro**: beats tracked before `structure::edges(a).start` put `grid_start` a beat or two off the music's bars. Count from `music_downbeat`.
- **Found downbeats every 2 beats**: the tracker's `downbeats` can be half bars; trust the local grid's phase over them.
- **Section at the start vs the end**: the user often starts the mix right as the old song's last strong section begins (`section_at`), where Auto only scored the end.
- **Longest length first**: Auto took 16 bars whenever it fit, even when that meant starting half a minute early; a shorter mix finishing later in the old song is what the user keeps (`latest_ending`). The probe prints way N at 16 and at 8 bars for each pair.
- **Long ridden mix**: songs further apart in tempo than a plain match stretches (13%: 145 vs 128 bpm) get the tempo ridden, and Auto made it 16 bars finishing half a minute before the old song's end, both songs drifting off their own tempo all the while. The user keeps 8 bars, as late as the old song allows. Way 14 does that (`tempo_ridden`, `RIDDEN_BARS`, `RIDDEN_LATE`); the exact start can still land a beat or two off, because which section start to take is a taste call `probe_where` doesn't explain with one rule.
- **Intro skipped**: the new song's beats run on its bars from its very top, a whole number of bars before its music's first downbeat, and the user brings it in from the top so the mix ends as its next part begins (`intro_top`). Check `new sections first 90 s` against in_from + length × speed.
- **Half a beat off**: loud off-beat hats (house) pull the tracker onto the off-beats for half a minute at a time while the kick never moves, so no whole-beat drag fixes it. Way 7 puts such songs back (`Analysis::straightened`); `probe_slips` lists them. If a pair still sounds half a beat apart, check the kicks against the beats in the audio: a slip under 6% of the song, or a kick too weak against the bass, is left alone.
- **Stray downbeat**: one tracked downbeat on beat 3 near the mix sets the whole local grid's bars, so the mix starts 1-2 beats off the bar while the local grid says it is on one. Count where the downbeats within half a minute vote (probe_reports prints the bar beat). Way 9 does that (voted_bar).
- **Quiet intro under a long mix**: the new song's bass only comes in after bars of near silence, and Auto took 16 bars with that silence under the old song, the bass landing at some odd point. The user lands the new song's bass halfway, where Blend swaps the bass, or right as the mix ends, and of lengths ending together keeps the shorter. Way 8 does that (`bass_entry`, `bass_halfway`); `probe_bass` lists each saved mix's new song bass entry and where in the mix it lands.
- **Bars found every beat or two**: in a stretch of the song (a half bar's snare, a busy outro) the found downbeats come every 1-2 beats, so `voted_bar` finds no majority and the mix lands on whichever is nearest. Way 12 carries the count of four through such stretches (`Analysis::steady_bars`); `probe_bar_runs` (analysis.rs, `PROBE_ID=` for one song's bars) lists them.
- **The saved mix is the mistake**: before building a rule from a fix, check it holds against the beat lines (`fix_check::probe_fix_check`, `probe_bar_offsets PAIRS=`). Two fixes that sat half a bar and a beat off every finder's bars turned out, played back to the user, to be accidental; their real fix landed on Tonearm's bars. A saved loop (`looping`) also makes the old song's bars meaningless there.
- **Stray downbeat at the bass**: the grid of the stretch a mix covers takes its bars from the tracked downbeat nearest its middle, and when that is the bass coming in on a stray bar a beat (or half a bar) off, the halfway landing put the new song's intro on beat 2. `bass_halfway` counts bars from `music_downbeat` instead, the first at or after halfway so the bass is in as the basses swap. The probe prints `new bass_entry` with that stretch's grid; compare its `downbeat` with `music_downbeat` plus whole bars.
- **Speed tilted by ragged beats**: the mix starts right and slides apart. A few bars tracked raggedly inside the mix tilt the speed way 17 fits to them, though both songs hold one tempo (`probe_tempo` over the whole song shows it). Way 18 takes the speed from a longer stretch where the drums then slide less (`held`); `probe_slide` lists the slide of each saved pair.

Done when you can say, with numbers from the probe, why Auto's point is off and why the user's is right (for example "6.03 s is the first downbeat on the local grid after the music starts; Auto's 9.63 is beat 3").

## 3. Fix as a new timing way

Saved mixes keep the `timing` they were dragged in and are planned by it forever. So:

- If `TIMING` is already released, bump it and gate every behaviour change on `version >= TIMING`, keeping older ways exactly as they were. Check with `git tag --contains` / the last release whether the current way shipped; if it hasn't, still check the probe for mixes the user saved in it today, and bump if any exist.
- Update the doc comment on `TIMING` with what the new way does.
- Add a test in `transition.rs` built from synthetic analyses (`song`, `steady`) that reproduces the cause and fails without the fix.

Done when `cargo test -p tonearm-core --lib` passes, the probe shows auto = saved for the pair, and the **book** still holds:

```
PROBE_BASELINE="$LOCALAPPDATA/Tonearm/mix-book-baseline.txt" cargo test -p tonearm-core --lib probe_book -- --ignored --nocapture
```

`probe_book` scores Auto against every mix the user ever saved by hand (`mix_judgements`, kept even after a pair goes back to Auto) plus `mix-pins.txt`, and fails if a pair in the baseline stops matching. The `saved` lines of probe_saved staying put only shows the old ways are untouched; the book is what shows the new way didn't undo an earlier fix. A pair the fix moves off its match needs the fix narrowed, never the baseline edited.

## 4. Put it in front of the user

Build the laptop app per the project's build memory and swap it in, then tell the user which pair to replay and, in plain words, what Auto got wrong. The phone gets it with the next phone build. Add the pair's line to `mix-pins.txt` in the data folder (`from>to out_at in_from length`, Auto's new result) and rerun probe_book with `PROBE_WRITE=1` so the baseline holds it. Record the cause in the automix-progress memory; add a new cause to the checklist in step 2 of this skill.
