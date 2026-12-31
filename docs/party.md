# Party

Plan for Tonearm's own version of a group listening session. A host starts a
**Party**, others join it by link or QR code, and everyone in it can add songs
to one shared queue that the host's device plays.

The feature is always called **Party** in the apps, the docs, the code and
commit messages. It is separate from joining a Spotify Jam
(`crates/tonearm-core/src/spotify_jam.rs`), which stays its own thing.

## What it should do

- **Start:** the host starts a Party from the queue (desktop or phone) or from
  Android Auto's Now playing. The Party gets a name ("Eli's Party"), a short
  code and a link.
- **Invite:** the join screen shows a QR code and a Copy link button. The QR
  holds the link, so a phone's own camera app can scan it and open the
  Tonearm app straight into the Party.
- **Join:** a guest opens the link (camera, a message, or pasted into the
  app), sees the Party's name, host and what is playing, and taps Join.
- **Share the queue:** everyone in the Party can add songs (Add to queue, Play
  next). Each queued song shows who added it.
- **Change what's playing:** with "Let others change what's playing" on (the
  host's switch, off by default), guests can also play, pause, skip and
  reorder. Off, they can only add songs.
- **Pause for everyone** (the host's switch, on by default, shown while
  guests can control): anyone's pause pauses the whole Party. Off, a guest
  listening on their own device pauses only that device, and play brings
  them back in at the host's place; the host's pause still pauses everyone.
  A guest on the host's speaker gets a note instead (pausing it would pause
  everyone). It travels in the host's `state` as `shared_pause` (missing =
  on), so the room needs no change; the host ignores a guest's `pause`
  while it is off, for guests on older versions and in a browser.
- **Party mode** (the host's pick, at any time while the Party runs): how the
  queue decides whose song is next (core `party_mode.rs`). *Normal* plays
  songs in the order they were added. *Take turns* gives nobody a second song
  before everyone waiting has had theirs: a new song goes after its adder's
  last one and before anyone's second since, and switching to it puts the
  waiting songs in turn. The host takes turns too: a song they pick to play
  anywhere joins the queue as their turn (`host_waits`), and the rest of the
  list already playing waits behind everyone's. A guest's Play next, pick or
  drag can't jump the turns. The host's Play next, drag and tap on a queued
  song can, and a mix's own play button and Tonearm DJ start at once.
  *Voting* plays the song with the most votes next (see "Voting"). It
  travels in the host's `state` as `mode` (unknown = normal, missing = as it
  was, which is normal to begin with), so the room needs no change, and the browser page says it over Up next. The host's settings changed on
  another of the account's devices go to the one playing the Party
  (`PartySetting`).
- **Turn order** (core `party_turns.rs`): in a mode that takes turns (Take
  turns, Karaoke, Party DJ) the host can drag the people in the member list,
  their own row too, which sets whose turn comes after whose and puts the
  queue in that order at once. Until then turns go first come, first served.
  - The order is a circle, starting after whoever added the song playing. Each
    round has one song from everyone with one waiting; anyone without is
    skipped, and has their place again when they add. A person's own songs keep
    their order. Songs nobody added count as the host's.
  - People who joined later come after the order, as the room lists them, and
    people who left with songs still waiting come at the very end of the circle.
  - The song playing and the list behind the queued songs aren't touched. A song
    added later goes after its adder's last one, where the fewest others are on
    the wrong side of it, and moves none of them: songs the host dragged one by
    one in the queue stay where they were put.
  - Every device lists the members in this order while the mode takes turns, and
    in the room's order in Normal and Voting. It is kept through a mode change
    and back, a restart (`party::Kept`), and a move to another of the host's
    devices, and starts afresh with each Party. It travels as `turns`, and as a
    `PartySetting`, as the mode does.
- **Karaoke** (a Party mode, core `party_karaoke.rs`): *Take turns*, where
  whoever added a song sings it, the host included. Each device works it out
  from the host's `state` alone. The singing of every song somebody chose is
  off where the Party's music plays (the host, and guests listening along),
  made ready as the song is opened ahead of its turn; the radio's, autoplay's
  and Tonearm DJ's songs, and a mix's preview, keep theirs. A song whose
  singing can't be turned down plays as it is. The Vocals slider moves the
  song playing alone and its own level is never touched (`karaoke.md`). The
  Party's line over the queue and the line over the big lyrics say whose turn
  it is and who is next, and a guest is told once when they are next and when
  it is their turn, in a browser too. The big lyrics open by themselves once,
  on the device playing the Party, as the mode is picked or with the first song
  after.
- **Party DJ** (a Party mode, `dj/live/crowd.rs`): Tonearm DJ keeps the music
  going and mixes it, for everyone in the Party. The songs people add wait in
  turns, as in Take turns, and the DJ picks of its own accord only while
  nobody's song waits. When the song playing can't be beat matched into the
  song next, one of the DJ's that mixes with both leads into it; at most two
  of the DJ's play in all the time a song waits (`MOST_AHEAD`), and songs
  waiting already as the mode comes on play straight. Everyone counts the
  same however many songs they add: the host by their own DJ's taste, a guest
  by the artists of the songs they added here that weren't skipped, and
  whoever the last picks suited least a little more. Songs like the added
  ones (their radio, analysed already) are there to pick from too. Nobody's
  listening elsewhere is read or sent, and no AI is asked. Switching to it
  puts the list playing aside and switching away puts it back after the
  songs waiting; a DJ set playing already just carries on. A saved
  session, and one moved to another device, keeps that list and not the DJ's
  set, so a Party over by the time the app is back leaves the list; with the
  Party still on, it goes aside again. The picker says when this host can't use it (no Tonearm
  account, not allowed on it, too little listened to), and a DJ that runs out
  of songs hands back to Normal and says why.
- **Playing a list:** the songs people queued are never lost to it.
  - The host in Normal: the list plays at once, the queued songs stay next,
    then the rest of the list. A Party started while a list plays keeps it the
    same way.
  - The host in a mode where songs wait their turn: the song picked joins the
    queue as theirs, and the rest of its list takes the place of the list
    behind the queue, or of a Tonearm DJ set of the host's own. Under Party DJ
    the song joins and the DJ stays.
  - A guest: asked whether to add the first song or all of them (100 at most),
    or to play it now for everyone where they may (core `party_list`). One
    song tapped is only that song, added with nothing asked; its menu has
    Play now for everyone where they may. Five or
    more songs in a row from one person count as a list: single songs
    others add go before it.
  - Songs added while the host previews a mix (phone) go in the queue set aside
    for it, and are there when it comes back.
  - A song queued already isn't added again: the guest is told how far off it
    is, and in Voting it counts as their vote.
- **Clear:** the host's queue has a Clear button. With other people's songs
  waiting it asks whether they go too.
- **Whose songs:** the list behind the queued songs has its own heading and
  nobody's face. Guests can take out songs they queued themselves.
- **Members:** a list of everyone in the Party, host first, or in the order the
  host dragged them to (see "Turn order"). The host can
  remove a member, and is then asked whether to keep the songs they queued.
  Someone who leaves by themselves leaves their songs.
- **Leave and end:** a guest can leave. The host can end the Party, which
  ends it for everyone. A Party also ends when the host has been gone for a
  while (see "The server").

The host's device is the one that plays. Guests are remotes for it, the same
way a Tonearm Connect remote works (see `docs/tonearm-connect.md`).

## What exists already

- **Account server** (`server/`): a Cloudflare Worker with D1 at
  `api.tonearm.eli-zac.dev`. It has requests and answers only, with nothing
  pushed to a device yet. The Tonearm Connect plan already designs the first
  live piece (a Durable Object hub with WebSockets). A Party needs the same
  kind of piece, so whichever is built first sets the pattern for the other.
- **QR codes:** core `account::pair_qr` turns a pairing link into rows of
  modules, and both apps already draw it on their Device pairing pages. The
  phone can scan with Google's code scanner, which needs no camera permission
  (`account::pair_code_from_scan`).
- **Queue:** core `queue::Queue` on Android, and the desktop's own queue in
  `main.rs`. Both have Add to queue and Play next.
- **Android Auto:** `CarControls.kt` puts shuffle, repeat and like beside the
  transport through Media3 `CommandButton`s, and `AutoLibrary.kt` builds the
  browse tree the car shows.
- **Queue screens:** desktop `ui/app.slint` (the Queue panel, `QueueRow`),
  phone `QueueView.kt`.

## How it works

### Links and codes

- A Party has a code of 6 letters and digits without look-alikes (no 0/O,
  1/I/L), shown as `K7Q-M4P`.
- The link is `https://tonearm.eli-zac.dev/party/K7Q-M4P`. The QR code holds
  that link.
- **On a phone with Tonearm installed,** the link opens the app through an
  Android App Link. The site serves `/.well-known/assetlinks.json` naming the
  app's package and its signing certificate's SHA-256, and the manifest gets
  an `autoVerify` intent filter for `https://tonearm.eli-zac.dev/party/*`.
  The camera app then shows "Open in Tonearm". `assetlinks.json` lists both
  signing certificates, so release and debug builds both open links:
  - release (CI, `CN=Tonearm, O=Eli-Zac`):
    `90:BA:81:04:25:B4:87:00:25:D4:04:9A:97:D3:5E:07:F2:C0:F6:A4:2B:C0:4B:E2:BB:5D:DA:78:ED:78:EE:44`
  - debug (this PC's `~/.android/debug.keystore`):
    `1F:E9:35:DF:8C:7C:D3:9C:E2:C3:5E:18:3D:41:78:30:D2:0D:55:67:A6:11:02:B8:3A:7C:03:8C:4E:A9:F6:98`
- **On a phone without Tonearm,** the same link opens a small web page with the
  Party's name and what is playing, and a link to download the APK from the
  GitHub releases page.
- **On the desktop,** the installer registers `tonearm://` for the current user
  (in HKCU, so no admin rights). The web page has an "Open in Tonearm" button
  that opens `tonearm://party/K7Q-M4P`. Pasting the link or the code into the
  app's Join box works everywhere. The desktop app started with a Party
  link as its argument joins it (registering `tonearm://` in the installer
  is still to do, and a link given while Tonearm already runs only brings
  that copy forward).
- The phone's in-app scanner also accepts party links, next to pairing links.

### The server

One Durable Object per Party, `PartyRoom`, found by `idFromName(code)`. It
holds the Party's live WebSockets, using the hibernation API, as the Tonearm
Connect hub does.

Routes:

| route | what it does |
| --- | --- |
| `POST /v1/party` | start a Party (signed in). Returns the code, link and a host token |
| `GET /v1/party/{code}` | public summary: name, host, now playing, member count. Used by the join screen and the web page |
| `POST /v1/party/{code}/join` | join with a display name. Returns a member token |
| `GET /v1/party/{code}/live` | WebSocket upgrade, with the host or member token |
| `DELETE /v1/party/{code}` | end it (host only) |
| `GET /party/{code}` | the web page for people without the app |
| `GET /.well-known/assetlinks.json` | the App Link proof for Android |

Messages over the socket are JSON objects with a `type`, as in Tonearm
Connect.

From the host: `state`:

```json
{ "song": {...}, "playing": true, "position_ms": 61000, "duration_ms": 197373,
  "at": 1795850850313, "next": [{..., "added_by": "Sam"}, ...],
  "people": { "<member id>": { "name": "Sam 2", "colour": 3 }, ... },
  "turns": ["<member id>", ...] }
```

`people` is what everyone is shown as, in the member list and the queue
alike: the members, and those gone whose songs are in the state. The device
playing the Party gives each a name (the one they joined with, numbered when
somebody has it) and one of six avatar colours, the least used, which stay
theirs as others come and go (core `party_people`). From an older host, which
doesn't send it, each device works them out itself.

`turns` is the order the host dragged the members into (see "Turn order"),
their own id among them. Left out until they drag someone, and by an older
host; a state without it changes nothing on a device that knows an order.

`at` is when the host measured `position_ms` (milliseconds since 1970).
Each song carries `added_by` when a Party member added it, or the host's
name when the host queued it or played the list it is from, and
`added_by_id`, their member id, which is what tells two of one name apart
(an older host sends the name alone). A name stays with its member's songs
when a namesake leaves. The next 30
songs are sent. The host sends it when anything other than the place in
the song changes, when the place jumps (a seek), and every 15 seconds
(core `party::Pacer`). `queued` is how many of `next` somebody queued, with
Party DJ's song leading into them; the rest are the list behind them.

Also from the host: `added {member, count}`, once a guest's songs are in the
queue, for the member list. One message counts a whole list; without `count`
it is one song.

From a guest: `add {item, items, next}` (`items` for part of a list, whose
first is `item`), `search {id, query}`, `take_out {item}` (a song they queued
themselves, which the host checks) and `vote {video_id, skip, on}`, and when
allowed `play`, `pause`, `next`,
`previous`, `seek {ms}`, `move {from, to, video_id}` and `play_item {item,
index}`. `from`, `to` and `index` are places among the next songs (0 is the
song after the one playing); the host checks the song there is still the
one the guest saw (`video_id`, or the item's) before acting. `play_item`
without a matching `index` (a song picked anywhere else in the app) plays
the song next, then skips to it. `next` and `seek` may carry the `video_id`
of the song they were pressed on, and the host ignores one for a song no
longer playing, so two people pressing Next together skip one song. One guest
pressing it quickly names the song after each time, and skips them all. The room
refuses everything but `add`,
`search`, `take_out` and `vote` while the host doesn't let others change
what's playing.

An `add` with `instead` (a song, as `item`) is Swap song: the host puts `item`
in the exact place of that song, if it is waiting and the guest's own, and the
two change places if the guest queued both (not in Voting). Somebody else's song
stays where it is. With the old song gone the new one is added as any other. A
host too old to know `instead` adds it too, and the guest, seeing both songs of
theirs in the next state, sends one `take_out` for the old one.

From the room: `state` (passed on to the guests), `members` (on every join
and leave), `command` (a guest's request, passed to the host), `removed` (to
a member the host removed), `ended`.

The room keeps only the latest state and the members. Nothing about what was
played is stored after the Party ends. If the host's socket is gone for 30
minutes the room tells everyone `ended` and deletes itself. A host whose
connection died without closing counts as gone once nothing, not even a
ping, has come from it for 90 seconds, and the 30 minutes run from when it
was last heard. The room looks whenever something else wakes it, and by
itself about every 30 minutes. A Party ends after 12 hours whatever happens.
A guest adding songs while the host is away is told nothing was added.
Songs sent as the host's connection dies are lost, so a guest's app sends
them again until the host's queue shows them, or once the host is back.

### Voting

While the mode is *Voting*, every waiting song has a vote button with its
count, in both apps' queues and on the browser page, and "Vote to skip • 1 of
2" sits beside Now playing. The host's device keeps the votes and decides
everything (core `party_votes.rs`); the others show their own press at once
and take the count from its next state.

- One vote per person per song, for as many songs as they like, taken back
  by pressing again. The host votes too. Voting doesn't need "Let others
  change what's playing".
- **A song starts with its adder's vote**, which they can take back: adding
  a song says you want it. Everyone's songs start level, so it favours
  nobody, and a song nobody wants any more sinks under the rest.
- The most voted plays next; ties play in the order they were added. Votes
  order the songs people queued. A vote for a song further on, in the list
  or autoplay, brings it up among them.
- **Skipping takes more than half of the people here**, the host included:
  2 of 2, 2 of 3, 3 of 4. Someone away counts on neither side, and nor does
  their vote to skip. Alone, the host sees no button.
- A song's votes end when it plays, leaves the queue or the mode changes,
  and votes to skip end with the song. Whoever leaves or is removed takes
  their votes with them.
- The votes alone order the queue, so nobody drags it, and Play next adds to
  it like any other song. The host can still tap a song to play it now, and
  skip outright; so can guests, where "Let others change what's playing" lets
  them skip.
- In the state, each song voted on has `voters` (the first 8 characters of
  each member's id) and the whole has `skip_votes {voters, needed}`.
- An app or page too old for it shows the queue as Normal and can still add
  songs. An older server refuses `vote`: guests see a note saying so and
  their vote goes back, while the host's own votes still count.
- The host's vote from another of the account's devices goes to the one
  playing the Party, as the settings do.

### The host's device

- Carries out guests' commands through the same functions its own buttons
  call. Adds land after the songs other people added, before the rest of
  the queue, as Spotify does it (phone and desktop alike).
- Sends `state` when something changes, and every 15 seconds.
- Remembers who added each song, and sends it with the queue so guests
  show the same avatars.
- Only the host scrobbles and records history. Guests do neither for songs
  they did not play themselves.

### A guest's device

A guest's player is a remote for the host's, once the host's first state
has come:

- The player bar, Now playing and the queue show the host's song, its
  progress and the host's queue, with the adders' avatars, and "In Eli's
  Party" under the song in the accent colour, as casting names the device.
  The progress runs on a clock between states (core `party::Clock`): a state
  passed on at once is taken as it arrives, and the one in a welcome (kept
  by the room, up to 15 seconds old) has the time since `at` added on.
- Play, pause, next, previous, seek, tapping a queued song and dragging one
  go to the host. While allowed, play, pause, seek and drags show at once;
  a refusal puts back the host's last state and says why.
- With "Let others change what's playing" off, the queue is to look at
  (no drag handles, taps do nothing) and only adding songs works.
- Add to queue and Play next anywhere in the app go to the Party. Picking a
  song to play anywhere in the app plays it in the Party, or, while the host
  only lets others add songs, adds it to the Party's queue with a note.
- Shuffle and repeat are faint and do nothing.
- The guest's own music stops on joining. Their queue is left as it was
  and comes back on leaving, paused at the same place.
- On the phone the bridge's `playback`, `queue` and `now_playing` answer with
  the Party, so the notification, lock screen and car follow too. A guest's
  player holds no audio focus and doesn't pause for calls or unplugged
  headphones, which would pause the whole Party. On the desktop the host's
  songs stand in for the queue while the guest's own is put aside, and
  nothing of the Party is saved as the session.
- **Where a guest listens** (phone). Joining is asked first, as Spotify asks
  before a Jam, however the code came (the Join box, a QR scan or a link):
  the app looks the Party up (`party_look`, the core's `party::summary`),
  then a sheet shows the host's avatar (the others as plain circles, since
  their names aren't known before joining) and "Join Eli's Party?", with
  two choices: "Play from Eli's speaker" (the default) or "Play on this
  phone". Join joins and applies the choice; Not now, Back or a tap outside
  joins nothing. A bad code or an ended Party gives the error joining would
  have, and no sheet, and so does a link opened while in a Party already. It
  can change any time from the Party's ⋯ menu ("Play on this phone"), and is
  kept for when the app reopens during the Party, silent until play is pressed. Listening here, the core's `party_follow` (on the Party's
  thread) opens the host's song in the guest's own engine, past the queue,
  at the host's place, and keeps it playing or paused as the host is,
  seeking when it drifts more than 2.5 seconds. The queue thread leaves the
  queue's upkeep (advancing, saving the session, history) alone meanwhile.
  This phone then holds audio focus like a player, but a call, another app
  or unplugged headphones only silence this phone (`party_mute`), never the
  host, and also while the host is paused, so their next play stays silent
  here. Leaving puts the guest's own song back, paused at the place it was
  left. When the host doesn't let others change what's playing, a guest's
  play and pause on this phone are this phone's own.
- **Desktop** does the same. Joining, from the Join box or a link, first
  opens the same card (ui/app.slint, `party-ask-open`; `party_join` looks the
  Party up, `party_ask_join` joins), and the Party's ⋯ menu has "Play on this
  computer".
  `party_follow` in src/party.rs runs on the Party's 250 ms timer and opens
  the host's song in the engine under a generation far above the player's
  (`LOCAL_GENERATION`), so `tick`'s song-end, crossfade, history and cast
  code, which run only for the player's own generation, never see it. The
  stream is found off the UI thread and opened at the host's place as it is
  when the lookup ends. Leaving stops the engine and puts the guest's own
  queue back as before.
- Not yet: the confirmation "Add to the Party's queue?" when a guest picks a
  song to play and the host doesn't let others change what's playing (a
  note says it was added instead).

### Staying in step

A guest who listens on their own device (see "Where a guest listens") plays
the host's song from its own stream, so the two must be kept together. This
is done the way multiroom players such as Snapcast do it, in
`crates/tonearm-core/src/party_sync.rs`:

- **One clock for both.** Each device asks the room server for the time
  (`{"type":"time","t0":<our steady clock>}`; the server answers with `t0`
  and its own `now`) and works out its offset NTP style: the server's stamp
  sits halfway through the trip, so the error is at most half the round
  trip. A slow trip is usually a lopsided one, so of the last 8 samples the
  quickest decides (`ClockSync`). The core's `Live` does this on its own
  thread, 5 times in the first few seconds and then every 15 seconds, and
  stamps the arrival time of the answer where the message is read.
- **The host stamps its state** with the server's time (`at_srv`, added by
  `Live::send_state`), next to `position_ms`. A guest adds the time since
  that stamp by the same server's clock (`Clock::of_at`), so the network
  delay drops out, for a fresh state and for the room's kept copy alike
  (capped at 30 s). Without both clocks (an older server, or no answer yet)
  it falls back to the old way: a fresh state as it comes, a kept one aged
  by the wall clocks.
- **The engine's place to the millisecond.** The mixer stamps its place
  with the time each time it is pulled (`Status::position_at_ms`), and the
  host's state and the guest's readings both use `position_now_ms`, which
  adds the time since. Without it, the copy the apps read was up to 50 ms
  old on both sides, so two identical phones never quite met.
- **A steady hand on the engine** (`Governor`). The guest takes the median
  of the last 5 gaps and acts on it: under 35 ms it leaves things alone (a
  nudge once started runs on until the gap is under 10 ms); up to 500 ms it
  plays a hair faster or slower, at most 1%, aiming to close the gap in
  about 4 seconds, which is not audible; from 500 ms it seeks, at most once
  in 2 seconds, and for 1.2 seconds afterwards trusts no reading. Just
  after a seek or a new song (the first 6 seconds once settled) it jumps
  from 150 ms instead, at most twice: the host itself takes a moment to
  really play from its new place, so a guest often lands 200 to 400 ms off,
  which a 1% nudge would leave as an echo for half a minute. Speed is
  `Audio::speed`, a `rodio::Sink::set_speed`, and goes back to normal on a
  new song, a pause and a seek. The nudge is sent again each beat while it
  lasts, because a new output (Bluetooth coming or going) starts at normal.
- When the guest's stream has been found (which can take seconds), it opens
  at the host's place as it is then, not as it was when the song changed.
- **Housekeeping the follower does.** A song's stream is found on a thread of
  its own (never on the Party's thread, which must keep reading the host's
  states). While it is found, the song before the host's skip is paused. A
  song that failed is asked for again after 5 seconds with its cached link
  thrown away. A copy that ended or stopped while the host is still in the
  song is opened again after 2 seconds. If something else takes the engine,
  the follower opens the host's song again. The phone gives the host's songs
  engine generations from 1<<62 up, the queue thread leaves the engine alone
  while it holds the host's song, and leaving the Party or turning the
  option off is serialised with a load in flight. Anything that pauses this
  device's sound here (the sleep timer, a call) mutes it, so the follower
  doesn't start it again. Pressing play on a muted device while the host
  plays on only unmutes it.
- **Bluetooth on the phone** (`OutputLatency.kt`, `party_output_latency`).
  Bluetooth headphones add 100 to 300 ms after the engine that it can't see,
  so a guest on them would hear the song that much after the host's own
  speaker. The phone measures it: a short silent `AudioTrack` whose
  playback timestamps include the Bluetooth delay, less its own buffer.
  It measures when the service starts and 2.5 s after an output comes or
  goes. On the built-in speaker the result is kept as the baseline; on any
  other output the guest aims that much more (capped at 600 ms) ahead of
  the host, and the `Governor` starts over when the figure changes. Galaxy
  Buds measured 240 ms over the speaker, but against the 30 ms the speaker
  was assumed to take before it was first measured; the S22 Ultra's speaker
  measures 68 ms, so the Buds are nearer 200 ms over it.
- **A host on Bluetooth.** The host sends its own figure as `out_ms` in its
  state, and a guest aims that much behind the host's place
  (`party::listen_aim`: host place + own figure − host's figure). Before
  this, a phone hosting on Buds was heard ~250 ms after a guest following
  its engine.
- Each guest writes the gap it sees to the log every 3 seconds (`party:
  gap … ms`), for checking over adb.
- **Not done:** the same on the desktop, where rodio can't tell the
  output's delay (`OUT_MS` is 0 there). A guest on Bluetooth there still
  hears the song late, and a desktop host on Bluetooth is heard late too.
- **Server:** `server/src/party.ts` answers `time` before anything else.
  It must be deployed (`wrangler deploy` in `server/`) for guests to get
  the shared clock. Until then the apps work as before: an older server
  answers "unknown message time", which the client takes as "stop asking"
  and doesn't show.

### A Party belongs to the account

With Tonearm Connect on, a Party is the account's, not one device's, as a
Jam is on Spotify: whichever of the account's devices starts or joins it,
all of them are in it, and it carries on when playback moves.

- **The seat.** The account's Connect hub (`server/src/connect.ts`) keeps
  the account's seat in the Party: its code, name, member id, token,
  whether it hosts, and the device that plays it. A device that starts,
  joins, leaves or ends a Party sends `{"type": "party", "party": seat}`
  (null for none); the hub keeps it and passes it to the account's other
  devices, and its `welcome` carries it to devices that come online later,
  including after the app restarts.
- **Following it.** Each device joins the Party's room with the account's
  ticket (`connect_link::Todo::Party`), so the account is one member
  however many devices it has. When the seat goes, a device leaves without
  telling the room: the device that left already did. Ending, being
  removed, or finding the Party over sets it to none for all.
- **Hosting.** One device does the host's part (sends the state, carries
  out the guests' requests, answers their searches):
  `connect_link::Link::holds_party`. That is the device that plays for the
  account (Connect's active device), which claims the seat when it starts
  playing or playback moves to it; while none plays, the one that last
  did; once that one has been offline for a minute, the online device that
  can play with the lowest id. The others are Connect remotes for it as without a Party,
  keep the Party header, and pick up who added each song from the room's
  state, so the avatars move with playback. They also keep what guests add
  for a couple of minutes: when the playing device was offline, it is handed
  those once it is back, or the device that takes over uses them.
- **As a guest.** Every device shows the host's songs, so none sends a
  Connect state or becomes another's remote. Listening along stays each
  device's own choice.
- **Without Tonearm Connect** (off, or not signed in), a Party is the
  device's alone, as before.

### Who can join

- The host needs a Tonearm account (starting a Party is a signed-in request).
- Guests do not. Joining asks for a name, filled in from the Tonearm account
  or the YouTube Music profile when there is one. The member token from
  `join` lasts for that Party only.
- Anyone with the link can join while the Party lasts. The host can remove
  people, and can make a new link (a new code) if one has spread too far.

## The apps

### Desktop and phone: the queue

At the top of the Queue panel (desktop) and the queue sheet (phone), above
Now playing, as in Spotify's Jam. On the phone the queue is a full-screen
sheet over Now playing (same flowing backdrop, a slim player along the
bottom), and the Party header, Now playing and Next up are one scrolling
list, so the header scrolls away and the songs get the screen.

**No Party:** a "Start a Party" row with a short line under it ("Listen
together. Friends add songs from their phones."), and a "Join a Party" button
that opens the Join box (paste a link or code; on the phone also Scan).

**In a Party (host):**

```
(avatars) Eli's Party          [Invite]  [⋯]
          3 people                        ├ Members
                                          └ End the Party

┌ Invite friends to your Party ──────────── × ┐
│ Copy and share the link, or ask them to     │
│ scan the QR code.                           │
│                                             │
│   [Copy link]                ┌─────────┐    │
│                              │   QR    │    │
│   K7Q-M4P                    └─────────┘    │
└─────────────────────────────────────────────┘
Let others change what's playing          (o)   one slim row, small switch

Now playing
...
Next from: Liked Songs   (rows show the adder's avatar)
```

- The invite card shows once when the Party starts and after that only when
  Invite is pressed. Its × closes it.
- The avatars are the first few members. Tapping them or the name, or
  Members in ⋯, opens the member list (name, avatar, "Host", the host can
  remove).
- Queue rows show the adder's avatar for songs somebody in the Party chose,
  the host too, never the radio's or autoplay's.

**In a Party (guest):** the same row with the Party's name and what the host
plays under it, Invite (so guests can pass it on), and ⋯ for Members and
Leave the Party. No switch.

Everything that loads (avatars, the QR) keeps its final size from the start,
with a skeleton in its place, so nothing in the queue moves.

### Android Auto

Spotify shows its Jam QR full screen because its car app runs on the Car App
Library's media templates. Tonearm can't do that: Android Auto only runs
Car App Library apps installed from a trusted store such as Google Play, and
its "Unknown sources" developer setting doesn't cover them. Tonearm installs
from GitHub, so it stays a plain media app (a Media3 session with a browse
tree), which that setting does cover.

Built as a prototype with a pretend Party (`PartyDemo.kt`) and tried on the
Desktop Head Unit against a real phone:

- **The button:** on Now playing, right of repeat (`CarControls.kt`). An
  outline people icon, "Start a Party"; a filled one while a Party runs,
  "View Party". A button can only send the app a command, not open a page,
  so pressing it shows a short note on the car's screen: "Party started.
  It's at the top of Home." (a `SessionError` with `INFO_CANCELLED`, which
  Android Auto shows as a banner, not a failure).
- **On Home:** while a Party runs, a row titled with the Party's name sits at
  the top of the Home tab, and goes when it ends. It can't be a tab of its
  own: Android Auto reads the tabs once per connection and shows four at
  most, and Tonearm has four. The row has three tiles:
  - **Scan to join:** the QR code as the tile's picture (black on white with a
    four-module quiet border, drawn by `PartyArt.kt`), the code under it.
    Opening it lists the code and the link as text.
  - **Members:** everyone in the Party with a letter avatar, "Host" or "Added
    3 songs". A guest opens a page with **Remove**.
  - **End Party.**
- **Actions:** End Party and Remove are playable items. Picking one does the
  action and hands the car back the queue as it is (`TonearmPlayer.keepQueue`),
  so the music carries on without a break (checked: same song, still
  playing, position moving on). Android Auto then shows Now playing.
- **Live updates:** Home and Members change in place as the Party does,
  through `notifyChildrenChanged`. This needed `onSubscribe` in
  `PlaybackService`: Media3's default looked each page up with `onGetItem`,
  which Tonearm doesn't answer, so every subscription was refused and no
  change ever reached the car.

Known rough edges: a removed member's own page shows "No items" until the
car goes back; and the QR tile's size is the car's choice (about a quarter
of the screen's width on the head unit), still to be tried with a phone
camera in a real car.

## Security and limits

- Codes come from a cryptographic random source. 6 characters from 31 gives
  about 887 million codes, and joining is rate limited per address.
- Member tokens are only good for one Party, and a removed member's token
  stops working at once.
- A guest can never see the host's account, devices or history. A guest
  only sees the Party's songs and the members' names and avatars.
- Messages over 64 KB are refused, and each member is limited in how many
  messages they can send per second.
- Durable Objects with SQLite storage are on Cloudflare's free plan.
  Hibernation keeps idle Parties close to free.

## Phases

Each phase works on its own and is tested before the next starts.

1. **Server and core client.** `PartyRoom`, the routes, the web page and
   `assetlinks.json`. Core `party.rs`: start, look up, join, the socket thread
   (reconnecting with backoff), message types with tests, `party_qr`, and the
   link and code parsing. Tried with a command-line client in the core's
   examples: start, join from a second profile, add, members, end, and the
   host disappearing.
2. **Desktop.** The Party header in the Queue panel, invite card, members,
   host and guest modes, `tonearm://` in the installer. Tried with two
   desktop copies under their own profiles.
3. **Phone.** The same in the queue sheet, the App Link, Scan in the Join box.
   Tried phone and desktop together, and scanning the desktop's QR with the
   phone's own camera app.
4. **The Party in the car.** Built ahead as a prototype on a pretend Party
   (see "Android Auto"). What's left is swapping `PartyDemo` for the real
   Party, then trying it in the car, scanning the screen with a phone.
5. **Later, if wanted.** Listen along: each guest's own device plays the
   Party's song in step with the host, for Parties where people aren't in the
   same room.

Rough size: phase 1 about one session, phases 2 and 3 about one each, phase
4 a little, plus testing on real devices.

## Decided

- The host's device plays and guests are remotes. Listening along on your
  own device comes later (phase 5).
- Android Auto stays a plain media app (templates need a Play install), with
  the Party as a row at the top of Home.
- Guests need the Tonearm app but not a Tonearm account. Only the host signs
  in.
- Party is built first. Its live server piece (a Durable Object with
  hibernating WebSockets) sets the pattern that Tonearm Connect's hub reuses.
