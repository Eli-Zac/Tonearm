# Sharing a transition

Plan for sharing a mix between two songs as a link: one you made in the
transition editor, or one Auto mix played. The link opens a web page that
plays the mix as a short clip, with Open in Tonearm to hear it in the app.

It started from a friend wanting to show a mix they'd heard: a screen
recording was too big to send. A link is small, plays anywhere, and opens in
Tonearm for anyone who has it.

## What it should do

- **Share.** Share transition makes a link,
  `https://tonearm.eli-zac.dev/t/<id>`, and opens the system's share sheet
  with it (copied to the clipboard on Windows). It's offered:
  - on Now playing's mix band, for the mix that is playing or just played
    (Auto mix's or one of yours), until the next song is well under way;
  - in the transition editor, for the mix being edited, as it sounds now.
- **The page.** The two covers side by side with their titles and artists,
  who shared it, and a player: play/pause and the clip's sound wave to seek
  on, with the mix's span marked. Each song has its cover's colour, and
  through the mix every bar is shared between the two by the plan's volume
  lanes, so you see one take over from the other. The page works the wave
  out from the clip, so older links have it too. Beside Play, Open in
  Tonearm and Download, which saves the clip (`/t/<id>.mp3`, from the
  site's Worker) named after both songs. Pasted into Discord or a chat, the link shows the covers and
  titles, and plays inline where the app allows it (an `og:audio` and an
  `og:video` page that is only the player).
- **Open in Tonearm.** The link opens the app (an app link on Android, as
  Party links are, and `tonearm://t/<id>` from the page's button on
  Windows). It plays the first song from a few seconds before the mix, mixes
  into the second exactly as shared, and plays on from there: the real
  songs, at full quality, not the clip.
- **Your shares.** Settings > Account lists the links you've made, with
  Delete. Links last 30 days, then the clip and the link are gone.

## How it works

- **The clip is made on the device.** A web page can't mix the two songs
  itself: YouTube's stream links expire and belong to the device that asked
  for them. So the app renders the mix through its own mixer, offline, as
  `render_mix` in `mix.rs` does in its test: from 8 s before the mix starts,
  through it, to 8 s after it ends, about 40 s, capped at 60. Faster than
  real time, while the music plays on.
- **MP3, through LAME.** 128 kbps stereo, under 1 MB for 40 s. MP3 plays in
  every browser and in Discord. LAME is LGPL, which a GPL-3.0 app can use,
  and its C source builds for Windows and Android alike.
- **The recipe goes with it.** Both songs (video id, title, artist, cover,
  length) and the plan, `mix::Transition::to_json`, as Tonearm Connect
  already sends a transition for remote play. Open in Tonearm plays the
  recipe; the page plays the clip.
- **The server.** `POST /v1/transitions` (signed in: the account's token)
  takes the recipe and the MP3, keeps the MP3 in R2 and the recipe in D1,
  and answers the id. `GET /t/<id>` is the page, `GET /t/<id>.mp3` the clip,
  `GET /v1/transitions/<id>` the recipe, `DELETE /v1/transitions/<id>` for
  the one who shared it. A daily cron deletes what is over 30 days old.
- **Limits.** Signed in only, so shares can be counted: 20 a day each, a
  clip at most 2 MB. Opening a link needs nothing.

## Rights

The clips are short pieces of commercial songs, kept on the Tonearm server.
To keep that modest: links are unlisted (random ids, nothing lists them),
clips are capped at 60 s, and everything goes after 30 days.

## Phases

1. **The clip.** Core: render a planned mix to PCM through the real mixer,
   and encode it as MP3. A test renders a share clip from two saved songs.
2. **The server.** R2 bucket, D1 table, the routes, the page, the cron.
   Deployed only after asking.
3. **Share in the apps.** The mix band and the editor's Share, on Windows
   and the phone: render, upload, share sheet. Settings' list of shares.
4. **Open in Tonearm.** App links and `tonearm://t/`, playing the recipe.

## Status

Planned 2026-12-08. Phase 1 built: `tonearm_core::transition_share`
renders a clip through the mixer and encodes it with LAME (a 26 s clip of
two cached songs rendered in 0.2 s, 410 kB). LAME comes from a patched copy
of mp3lame-sys in `third_party/` so it builds on Windows for Android, as CI
does. A plan with no `out_at` must be given the moment it started before it
is rendered or shared.

Phase 2 deployed 2026-12-08: `server/src/transitions.ts` (R2 bucket
`tonearm-transitions`, D1 migration 0010, daily cron at 04:17 UTC), and
the page, `site/public/transition.html`, filled in for link previews by
`site/src/index.ts`. The app uploads in two steps: `POST /v1/transitions`
with the recipe answers the id and link, then `PUT
/v1/transitions/<id>/clip` with the MP3. Whether Discord plays the clip
inline from the page's `og:audio` and Twitter player tags is untested.
Clips of an account that is deleted stay in R2 until a sweep for them is
added.
