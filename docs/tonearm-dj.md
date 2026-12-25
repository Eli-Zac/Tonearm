# Tonearm Mixes: themed mixes

Tonearm Mixes used to be five moods (Chill, Feel good, ...) scored only
on a song's energy and tempo, so a slow rap song and a bedroom pop song
landed in the same "Chill" mix. Now that song analyses are shared by the
whole community (docs/community-analysis.md), a mix no longer has to be
built from what one device happened to analyse, and can be built around a
**scene**: artists that listeners treat as one sound, like Clairo, Faye
Webster and The Marias. Every mix is still put in an order that mixes, each
song into the next at a matched tempo and a nearby key, a mix made by hand
first where there is one, and plays in mix
mode.

## The mixes

- **Themed mixes**, up to 5: one per scene you play enough of. A big scene
  splits by energy when it has songs enough for both ("Dreamy Bedroom Pop"
  and "Upbeat Bedroom Pop"), so a mix is one scene and one mood, and its
  name is always true; every scene gets its mix before any splits. 20
  songs each.
- **Tonearm Radio**, always one: anything from your listening, drifting
  gradually from scene to scene through songs that bridge them, so the whole
  set flows and covers all your taste. 30 songs.

The old five mood mixes go.

## Scenes

- Your listening over the last **90 days**, recent plays weighted more.
- Your artists are grouped by **YouTube Music's related artists**; each
  group's **Last.fm tags** name it and weed out songs that don't belong.
- Artist tags and related artists are read from the server's cache first
  (kept warm by the box, below), and fetched by the device when missing.

## Songs

- About **two-thirds songs you've played**, one-third **new songs** from
  YouTube Music's radio of the scene's songs. Tonearm Radio too.
- **Only songs that already have an analysis**, yours or the shared
  database, so every transition beat-matches the first time. A scene that
  can't reach 8 analysed songs makes no mix that day.
- A song in a day's mixes **rests for 3 days**, unless a scene is too small
  to fill otherwise.
- New songs leave out sped up / slowed / nightcore edits, live and remix
  versions, songs you've disliked, and music videos (the song version is
  used instead).

## Order

Each song into the next at a tempo the mixer can match and a key next to its
own on the Camelot wheel, as now. Energy follows the mix's mood: calm mixes
stay level, high-energy ones build through the mix and ease off at the end.

## Look

Like YouTube Music's own mixes: a cover collage of the mix's artists with
**"Tonearm Mixes 01"** on it, a **vibe title** ("Dreamy Bedroom Pop"), and the
**artists underneath**. Titles are made by rules in the app, the scene's main
tag plus an energy word (Dreamy, Upbeat, Late night, High-energy); no AI
requests. A scene keeps its number from day to day while you keep playing
it; only its songs change. Tonearm Radio has its own cover.

### The cover: strips

Chosen from mock-ups in [dj-covers/index.html](dj-covers/index.html) (style P).

- Three of the mix's artists side by side in vertical strips with a thin gap
  in the scene's deep colour. Each photo is cropped on the face (face
  detection on the device, or a crop kept with the shared artist data) and
  turned into a duotone: shadows the scene's deep colour, highlights
  alternating light, mid, light across the strips. No artist names on it.
- The number big and white, top right under the menu button; "Radio" smaller.
- In the playlist header the page draws a line just above the title:
  the Tonearm bars (the logo without its disc) then "TONEARM MIX · SCENE"
  in small spaced capitals ("TONEARM · EVERYTHING" for Tonearm Radio). The
  bottom of the art stays clear for the fade.
- Moving, in the playlist header only: each strip drifts up and down without
  ever pausing, all the same way at the same pace, each a beat behind the
  one before (7 s each way, 1.6 s apart, started part-way so it looks
  already running). Still everywhere else (Home cards, mini player, Android
  Auto, Discord), and still when moving covers are off in Settings or the
  phone asks for less motion.

## Making them

Remade daily by **whichever device opens Home first**, shared through the
account as now (the server keeps the first sent for a day). The phone no
longer waits for a computer, since analyses come from the shared database.
Signed out, a device makes its own.

Making runs in the background (the first time, every artist's tags and
related artists are fetched), so Home never waits: it shows the last mixes
there were, led by a card saying what Tonearm Mixes is up to, a line that
changes every few seconds ("Digging through your crates…", "Beatmatching…",
"Pressing the covers…"). Home fetches itself again once they're made.

In the code: `crates/tonearm-core/src/dj.rs` (the mixes, the day, the
pages), `dj_scenes.rs` (artists, scenes, names, colours) and `dj_cover.rs`
(the covers and the header's strips). `--probe dj` prints what this
computer would make today, without sending it. The face crop is for now
where faces most often are in artist photos (across the middle, a third
down); face detection can replace it.

## Tonearm DJ: the live set

The first card of the shelf. It has no list: it picks each song as the one
before it plays, and the queue shows one row, "Picking as it goes", in
place of its picks. Songs you add to the queue show above that row and play
first; the set then picks from the last of them.

- **Starting**: opening the card asks for genres (Last.fm tags with songs
  enough, those you play most first) and how much is new: Familiar, Balanced
  or Discover. Its play button starts in the style last used. Familiar has
  no new songs and keeps to the ones you know: those you like, or have
  listened to about three times or more, on any of your devices or by
  Last.fm. An artist comes back after three songs rather than six, and
  while the ones you know well rest, or are all played, it picks from the
  songs you know best of the others.
- **Picking** (`dj/live.rs`): from the same songs as the daily mixes, with
  no AI. A pick weighs how much you like the song against how well the last
  one mixes into it, and looks a few songs ahead so it never paints itself
  into a corner. A pair with a mix made by hand, yours or the library's, is
  preferred where it suits the set.
- **Steering**: it keeps to one vibe for a while, then moves to the one most
  like it. Two skips in a row turn it sooner, and **Switch it up** (the
  queue's row, the player bar, Now playing on the phone) turns it at once.
- **For a Party**: Party DJ, one of the Party's modes, has the set suit
  everyone there and work in the songs they add (`docs/party.md`).
- **A voice, later**: every pick carries why it was made (`Because`), which
  is what a DJ who talks would say.
- **Accounts**: it needs a Tonearm account; signed out, the card explains
  and offers to sign in. As a set starts, the app asks the server
  (`GET /v1/live-dj`) whether the account may use it. `LIVE_DJ_OPEN` is the
  answer for everyone, and the dashboard's account page overrides it for
  one, so it can be limited or charged for later without an app update.
  With no answer the app goes by the last one it had.
- The daily mixes need no account.

## Later: the box

A spare PC at home, on Linux, as a background helper. **The app never
depends on it**: when it is off, songs are just analysed later, by devices.

- **Analyses songs the shared database is missing**, from a wanted list on
  the server, starting with the radio songs around people's scenes, so more
  new songs qualify for mixes. Fetches audio signed out; nobody's sign-in is
  on it.
- **Keeps artist info ready**: Last.fm tags and related artists for the
  artists people play, cached on the server.
- **Asks the server for work** over HTTPS and uploads results with its own
  analyser key; nothing on the home network is opened.
- Runs **around the clock, slowly** (a few songs a minute), so YouTube sees
  gentle use from the home address.
- Built to **scale by adding more**: any number of analysers, all alike,
  each with its own key (seen, and switched off, one by one). Work is
  **leased** (about 10 minutes): a song an analyser took and never finished
  goes back on the list, and two never take the same song. Uploads are
  **idempotent**, one analysis per song, and each carries the analyser's
  version so mixed versions never disagree. More capacity is one more copy
  started anywhere with a new key. The server stays on Cloudflare; its
  database code stays in one place, so songs can be split across several D1
  databases by song id if one ever fills. The real limit is YouTube, which
  blocks cloud addresses sooner than homes: scale with home-style boxes and,
  first of all, users' own devices, which analyse what they play.
- A small headless `tonearm-analyser` built from tonearm-core. Set up and
  fixed over key-only **SSH** from the laptop, and **updates itself** to each
  release.
