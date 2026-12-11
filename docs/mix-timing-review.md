# Mix timing: how fixes add up

A review (2026-12-11) of how `/fix-mix` improves Auto's timing, and how to
keep improving it without one fix undoing another.

## How it works today

- Each fix starts from a mix the user dragged and saved, and becomes a new
  timing way (`TIMING`, now 8), gated by `version >= N` in `transition.rs`.
- A dragged mix keeps the way it was dragged in, because its shifts count
  from that way's points. So every old way has to keep running exactly as it
  did, forever.
- A mix left on Auto follows the newest way.

## What holds up

- Versioning means a new way never moves a mix the user dragged: those are
  planned by their own way.
- Each cause has a synthetic test, so the rule behind each fix keeps working.
- Fixes so far still hold: Sexy to Someone -> Real Life and No Pole -> LV Bag
  come out exactly where they were saved.

## What doesn't

1. **The evidence is thrown away.** Putting a pair back to Auto deletes its
   saved mix, and that is what happened to every pair fixed before. A later
   fix could undo an earlier one and nothing would show it.
2. **The check in step 3 was hollow.** "Every other saved mix's saved line
   unchanged" can't fail: saved mixes are planned by their frozen way. It
   proves the old ways weren't touched, not that Auto still finds what the
   user chose.
3. **Old ways pile up.** 8 ways and 16 version branches so far, all kept for
   good, in a 2,800-line file. Each new fix has to thread through all of them.
4. **Fixes are fitted to one pair.** Nothing measured how Auto does across all
   of the user's mixes, so a fix that helps one pair and hurts three wouldn't
   show.

## Done today

- `mix_judgements`: every mix saved by hand is kept for good, even after the
  pair goes back to Auto (seeded from today's saved mixes). Made outside the
  numbered migrations so older builds still open the library.
- `probe_book`: scores Auto against every judgement plus `mix-pins.txt`
  (results confirmed by ear whose save has gone), and fails if a pair in the
  baseline stops matching. `/fix-mix` step 3 now requires it.
- Scoreboard now: Auto matches 3 of 9 judgements. 11 more were dragged on a
  4-bar mix before Auto chose lengths, so they are shown but not counted.

## Next, in order

1. **Save dragged mixes as places, not shifts.** Keep the seconds the user
   chose (start, entry, length) alongside the shifts. Then a dragged mix no
   longer needs its old way to play, the old ways can be retired a release
   later, and a re-analysis can't move a mix the user set by ear.
2. **Score closeness, not just matches.** Track the total beats off across
   the book each fix, so a fix that helps one pair by 32 beats and costs
   another 4 is weighed, not hidden.
3. **Keep some pairs back.** Fix from most pairs, but check new ways against
   a few never used to design one, to see whether a rule fits music in
   general or just the pair it came from.
4. **Open pairs waiting in the book**: A2vGqoSB35Q > BTyzwZEVJe8 (chose 8 bars,
   Auto 16), WKBXFqxLNMc > CmSRd6S9Gx4, VjS8SdF1Usg > F8aBdhWhNNs, UrzgtqDyAq0 >
   KSgKKSny0Qo (entry 64 beats apart), -GOV2xYJ04M > Q-UZygeboOc,
   5Y3rAfAafcQ > 4ujBQOzs6Lw (start 8 bars apart).
