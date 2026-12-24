# Automix plan

Where Auto mixing goes from here: mixes that sound right, taught by the
developer's fixes, while both apps stay lightweight. Agreed 2026-12-13.

Auto does three jobs, and each gets its own tool:

- **Hearing**: where a song's beats, bars, kicks, sections and singing are.
  Song analysis, shared through community analysis (`community-analysis.md`).
- **Choosing**: of the mixes a pair allows, which start, length and entry
  point sound best. Rules today; a learned scorer later.
- **Remembering**: a known good mix for a pair people actually play. The
  correction library.

## Principles

- **One curator's taste, for everyone.** Auto learns from the developer's
  fixes only. Other people's reports point at mixes to look at; they never
  decide one.
- **What plays for a pair**, first found wins: the listener's own saved mix,
  then the correction library, then Auto.
- **A change to Auto ships only when** the held-back score doesn't drop and a
  listening session passes. Mix reports per hour played is the long-run check.
  Until there are about 100 fixes, the listening session is the main gate and
  the held-back score a warning light: a third of 30 fixes is 10, and one mix
  moves it 10%.
- **Timing first.** Where a mix starts, how long it runs and where the new
  song comes in. Effects (EQ, filters, fades) come later, taught the same
  way; their choices are recorded from the start so the examples exist.
- **Lightweight apps.** No model is added to either app. The Windows build
  keeps the Beat This! bar finder it already ships (Foscarin, Schlüter and
  Widmer, ISMIR 2024): it analyses each song once and its analysis is shared,
  which Android downloads and prefers. Heavier work runs in improvement
  batches on the developer's own computer, when sitting down to improve
  things, never as a server that is always on.
- **Free plans.** Everything fits Cloudflare's free Workers, D1 and R2. The
  Worker never has a song's audio and runs ~10 ms of CPU a request, so no
  listening happens on the server. Workers Paid ($5 a month) is fine later if
  use outgrows the free limits.

## 1. Fixes at exact times

Today a saved mix is stored as shifts on top of Auto's plan (`out_shift`,
`in_shift` and the timing way `v` in `Settings::to_json`), so a change to
Auto or to a song's analysis can move it; the new song's start also snaps to
its nearest beat (`part.nearest_beat` in transition.rs), so no fix can be
smaller than a beat.

- A saved mix also stores exact song times: where the old song is when the
  mix starts, where the new song comes in, and how long it runs, with the
  analysis version each song had. New builds play those times.
- The shifts are still written alongside, as older Tonearm versions read the
  same synced JSON (`transition/<from>/<to>` in settings sync) and must keep
  playing the mix.
- Mixes saved before this are frozen once, at the times they play at then.
- Dragging in Edit transition snaps to beats as now; holding Shift on
  Windows, or a fine-tune control on the phone, moves in steps of about
  10 ms, for a mix that is "a tiny bit off".
- With fixes no longer resting on Auto, **Auto can change freely** between
  releases; timing ways stop being frozen forever.

## 2. Correction library

- The developer's saved mixes, played for everyone who hasn't saved their own
  for that pair. Rows in D1, served with the analyses an app already asks for.
- Only developer accounts add to it: the server checks the `developers` table,
  so a changed app can't. A trusted helper could be added there later.
- Edit transition shows developer accounts a **Share this fix** switch, on by
  default, off for taste experiments.
- At launch the developer picks which of their mixes saved so far to share.
- It mostly helps pairs that recur across people (popular songs, shared
  playlists); the long tail of each person's own pairs is the scorer's job.

## 3. Data from every listen

- Every fix records what Auto offered (its candidates and its choice) and
  what was picked, with both songs' analysis versions and the effects chosen.
- **One-tap ratings** for developer accounts after a mix plays: good, early,
  late, beats off. A good rating is a lesson too ("Auto was right"), and
  takes a second where a fix takes minutes.
- A fixed random third of fixes, chosen when saved, is held back: never
  trained or tuned on, only scored.
- Other people's "Report last mix" reports land in Mixes to fix
  (`mix-reports.md`) as now, and count as weak hints (early, late, beats off).

Built (2026-12-14): each lesson goes to the server's `mix_lessons` table
(`POST /v1/mix-lessons`, developers only; batches page through
`GET /v1/mix-lessons?after=<id>`) with `transition::offer`: every length
Auto weighed (its timing, seconds of singing over singing, loop) and the
mix it plays, with the timing way and analysis versions. A fix is sent as
the editor saves (`library::keep_transition`), never for an assistant's
mix. The rating strip shows for 20 seconds after an Auto mix ends (not a
saved or library mix): under the song in the Windows player bar, above the
mini player on the phone. Held back is a third of pairs by a fixed hash of
the two songs (`mix_lessons::held_back`), not a stored random flag, so it
never changes and needs no syncing. A remote doesn't show the strip; the
device playing does.

The scoreboard is `probe_lessons` in transition.rs (`cargo test -p
tonearm-core --lib probe_lessons -- --ignored --nocapture`, signed in as a
developer): the newest lesson per pair and kind, a fix scored by its exact
times and a "good" rating by the mix rated, against Auto as it plans now,
trained and held back counted apart.

## 4. Better beat lines

A fix is a judgement by ear that two songs' beats meet at those times, which
no beat tracker has. So fixes grade grids:

- When a song's analysis changes, its fixes keep their exact times and are
  checked against the new grid: do both songs' beat lines meet where the fix
  put them? A grid that disagrees flags the fix for a re-listen.
- Improvement batches on the developer's computer re-analyse the most played
  songs (the server already counts them), with heavier beat and singing
  finders, and keep whichever method's beat lines agree with the most fixes.
  The better analyses are uploaded to community analysis; apps download a
  few KB.
- Batches fetch songs as the app streams them, a few at a time with pauses.
- Better grids mean better beat lines in Edit transition for anyone making a
  mix by hand, not only better Auto.

Tried on the fixes with both songs at hand, by how many the finder's lines hold
(`probe_fix_check`):

| Finder | Hears | Beats and bars | Beats alone |
|---|---|---|---|
| Tonearm's, as the app has it | the song | 11 of 12 | 11 |
| Tonearm's | the song without its vocals | 9 of 12 | 12 |
| Beat This! | the song without its vocals | 9 of 12 | 10 |
| madmom | the song without its vocals | 6 of 12 | 11 |

Whole songs had gone the same way before (17 fixes: Tonearm's 10, madmom 9, Beat
This! 7). So the app keeps its own finder. What the vocals hide is beats, not
bars: beats from the song without them, with the bars of the whole song, is the
one mix of the two left to try, once there are more fixes than twelve to tell a
gain of one from chance.

## 5. Learned scorer

- Auto lists a pair's possible mixes (each phrase line, length and entry
  point) and scores each by facts from the analyses: seconds of singing over
  singing, the new song's bass landing on a phrase line, kick strength there,
  how long the old song plays on.
- The scorer's weights are trained in a batch session on the developer's
  computer and shipped in the app as a small table of numbers, lighter than
  the hand-written rules it replaces.
- It ships only past the gate above, against the held-back fixes
  (`probe_score` in transition.rs is the start of that scoreboard).
- Until there is enough data, clear bugs keep being fixed as rules, measured
  on the held-back fixes.

## Known limits

- A scorer can only learn from what the analysis measures. Some pairs sound
  off to the ear while every measure says they meet (Hurts Me into Ride, a
  syncopated trap beat against a song with a hit on every beat): those stay
  saved fixes until hearing improves.
- Fixes come slowly at first (about 10 a night); one-tap ratings are what
  make the scorer possible within weeks rather than months.
- Android plans with its own lighter analysis until a song's shared one is
  there (signed out, offline, or no Windows app has analysed it yet).
