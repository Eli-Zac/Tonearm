# Mix reports

Listeners report a mix that sounded off; developers hear and correct the
reports; the corrections teach Auto. Agreed 2026-12-11. See
mix-timing-review.md for why corrections, not one-off fixes, drive Auto.

## Reporting (both apps)

- **Report last mix**: in the playing song's right-click menu on Windows
  (the seek bar's mix band, the mix still to come, offers Edit transition
  only), and Now playing's ••• menu on the phone, for
  the last mix heard. On a Tonearm Connect remote it means the playing
  device's last mix, which each device sends with its state (`last_mix`).
- Only mixes Tonearm made (Auto beat-matched mixes and plain crossfades),
  never one the listener dragged and saved.
- A Tonearm account is needed.
- A sheet with the two songs and "What was off?": Came in too early, Came in
  too late, Beats didn't line up, Too long, Too short, Vocals clashed, Bass
  sounded doubled or muddy, Volume jumped, Other (one line, 200 characters).
  Any number of reasons, or none. Send is always on; then "Thanks, sent".
- A report keeps the pair, what Tonearm chose (start, entry, length, style,
  timing way), the app version and system, and each song's analysis version.
  Not the analyses: the server has the shared copy.
- 30 reports a day per account; the same mix again updates the earlier one.
- Each reason points somewhere: early, late, long, short to timing; beats to
  the analysis; vocals to vocal clashes; bass and volume to the mixer.

## Counting mixes

Each app sends how many mixes it played each day, per app version, nothing
about which songs, so the dashboard shows reports per 100 mixes per release.

## Developers

A Developer switch on each account's page in the developer dashboard. The
server tells the apps whether the signed-in account is one, and refuses
everyone's reports to anyone else. The code being public changes nothing.

## Dashboard

A Mix reports page: a card per pair, most reported first, with the reasons
counted, each report (who, what was off, note, what Tonearm did, app, when),
and Open in Tonearm (`tonearm://mix/<from>/<to>`), Fixed and Dismiss; and
reports per 100 mixes by release.

## Review (Windows build, developers)

"Mixes to fix", under a Developer heading in the sidebar, lists the open
reports. Each card has:

- **Play**: the two songs from just before the mix, as Auto mixes them now.
- **Edit transition**: saving there resolves the report with the saved mix
  as its correction; saving it on Auto resolves it with none (a change to
  Auto fixed it).
- **Beats were wrong**: the analysis, not the timing, was at fault.
- **Dismiss**.

Any mix preview waits for both songs' analyses (asked of the community,
else worked out here), as where a mix starts comes from them.

## Tuning Auto

A correction fixes only that pair, for the developer who saved it. Auto
improves when the fix-mix skill reads every correction
(`GET /v1/mix-reports/corrections`, `PROBE_REPORTS=1` on its probe), groups
them by cause and adds a timing way for each cause.

## Keeping

A report is kept until resolved or dismissed, then 90 days; its Other text
goes with it. Corrections are kept for good.

## Later

Saves as exact seconds, then the tuner (mix-timing-review.md, Next).
