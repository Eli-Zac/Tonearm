# Community song analysis

Analysing a song (tempo, beats, bars, key, waveform) takes a while, and
every user who plays a song would otherwise work out the same thing. So the
server keeps one analysis per song for everyone: once anyone's computer has
analysed a song, every other user gets it straight away, and the phone never
has to fall back to its rougher analysis.

## What goes in

- **One analysis per YouTube video id.** Songs from a lossless library on
  the computer aren't shared: they are matched to YouTube songs loosely, so
  sharing them could pair the wrong audio.
- **Only the computer app's analyses**, made with the neural network for bar
  starts (analyzer version 4 and up). The phone's rougher version 3 never
  goes in.
- **The first one is kept.** Only an analysis from a newer analyzer replaces
  it. Until then the older one keeps being served, so the database upgrades
  itself song by song as computers on the new analyzer play them.
- **Everyone contributes**, with no setting. An analysis holds nothing about
  the person. The server keeps which account sent each song, only so bad
  data from one account can be found and removed; no other user ever sees
  it. Only the developer dashboard (server/src/admin.ts) shows it, to its
  allowed GitHub accounts, beside each song.

## Guards

- Each upload has to make sense: beats and bars in order and inside the
  song, tempo between 50 and 220 BPM, a sensible length.
- Each account adds at most 1,000 songs a day (new songs, or newer versions).
- An upload that isn't kept (already shared, odd, from the phone) is still
  answered 200 with `kept: false`, so an app sharing its backlog carries on.
  The backlog stops at the daily limit (429), offline or on a server fault,
  and tries again at the next start; at the account's limit of saves a
  minute it waits a minute and goes on; any other refusal (too large, say)
  skips that song, so one song never holds up the rest. An analysis can be
  up to 2 MB, enough for an hour-long mix's waveform.

## Mix timing doesn't need re-analysis

AutoMix's mix timing (`transition::TIMING`) is worked out fresh from the
stored analysis each time, so a change to it never needs songs analysed
again. Only a change to the analysis itself (`analysis::ANALYZER_VERSION`)
does, and that is rare.

## Server

- The analysis JSON is in R2 (the `CLIPS` bucket, beside the shared
  transitions) at `analysis/<video id>.json`.
- `community_analyses` in D1 (migration 0011) keeps each song's analyzer
  version, the account that sent it, when, and its size.
- `PUT /v1/analysis/<video id> {version, data}` adds one;
  `GET /v1/analysis?ids=a,b,c` reads up to 50. These are the same addresses
  the per-account sharing used, so older apps share with everyone without
  updating.
- The per-account `analyses` table (migration 0007) isn't written any more.
  A song the community hasn't got but some account shared before is brought
  over, checked, the first time anyone asks for it.

## Apps (core `analysis_share`)

- Both apps ask the server before analysing: songs coming up in the queue
  are asked about together ahead of their turn, and the analyser skips a
  song that turns up meanwhile. A computer uses what comes back only when
  it's from its own analyzer version or newer; the phone uses any shared one.
- The computer uploads each analysis it makes, and its older ones once
  (`share_backlog`).
