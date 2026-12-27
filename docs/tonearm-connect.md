# Tonearm Connect

Plan for controlling playback across the devices signed in to one Tonearm
account: see what each device is playing, control it from another, and move
playback from one device to another without losing the queue or the place in
the song.

The feature is always called **Tonearm Connect**, in the apps, the docs, the
code and commit messages.

## What it should do

- **See:** every device on the account that is online, which one is playing,
  and what it is playing.
- **Control:** from any device, play, pause, skip, go back, seek, change
  volume, shuffle and repeat on the device that is playing, and play a song or
  add it to that device's queue.
- **Move:** send playback to another device. The queue, the song, the place in
  it, shuffle and repeat go with it; the old device stops.
- **Pick up:** a device that opens while another plays shows that playback,
  and can take it over with one tap.

It works as Spotify's does: one device is active, and every other online
device shows its playback and controls it. Starting playback on a device
makes it the active one, and the device that was active pauses and becomes
a remote. Each device has a "Tonearm Connect" switch (on the Tonearm account
page) for the rare times two devices should play separately: turned off,
that device doesn't connect and plays on its own.

## What exists already

- **Account server** (`server/`): a Cloudflare Worker with D1 at
  `api.tonearm.eli-zac.dev`. Email sign-in, pairing by code or QR, a device
  list (`GET /v1/devices`, with name, kind, model and last seen), and settings
  sync storage (`/v1/settings`, not used by the apps yet). Requests and
  answers only: nothing can be pushed to a device.
- **Core account client** (`crates/tonearm-core/src/account.rs`): sign-in,
  pairing, `devices()`, the device's token in the store.
- **`session::Session`** (`crates/tonearm-core/src/session.rs`): the queue
  (trimmed around the playing song), the index, the position, the volume,
  shuffle and repeat, with `serialize`. This is what a move carries.
- **`queue::Queue`** in core, used by Android; the desktop still has its own
  queue rules in `main.rs`.
- **Casting** on both apps: a Devices panel, and a mode where the player
  controls something else (a cast device). Tonearm Connect's remote mode
  follows the same pattern.
- **`listen::Listen`** and the services thread: Last.fm and Discord, per
  device.

## How it works

### The hub

A Durable Object per account, `ConnectHub`, holds the account's live
connections. Each device that is signed in and open keeps a WebSocket to it.

- `GET /v1/connect` upgrades to a WebSocket. The device's token goes in the
  `Authorization` header, checked as every other route checks it, and the
  Worker hands the socket to the account's hub (`idFromName(account_id)`).
- The hub uses the hibernation WebSocket API, so idle connections cost
  nothing while nobody is playing.
- The hub keeps, in memory and in its own storage: which devices are online,
  each online device's last reported state, and a move under way. A device
  that connects gets that at once, so it can show what is playing without
  waiting. A device's state is forgotten when it goes offline (it sends it
  again on reconnecting).
- The hub only passes messages along and keeps the latest state. Playback
  itself happens on the devices.

D1 stays the source of truth for accounts and devices. Removing a device
there also closes its socket in the hub.

### Messages

JSON, one object per WebSocket message, each with a `type`. Device ids are
the account server's.

From a device to the hub:

| type | what it carries |
| --- | --- |
| `hello` | app version, device kind, whether it can play (a device can be a remote only) |
| `state` | what this device plays: song (video id, title, artists, art, length), playing or paused, position and when it was measured, volume, shuffle, repeat, the next few songs. `null` once it plays nothing |
| `command` | `to` (a device id, required) and one of: `play`, `pause`, `next`, `previous`, `seek {ms}`, `volume {level}` or `volume {vocals}`, `shuffle {on}`, `repeat {mode}`, `play_item {item, list?, at?}` (a song picked from a list sends the list around it, up to 56 KB, which takes the queue's place), `add {item, next}` |
| `enhances` | `on`: whether this computer makes Enhanced vocals (`tonearm-lab.md`), shown to the others in the device list. Sent on each connection |
| `enhance` | `song`: wanted with Enhanced vocals. Kept until a computer that makes them has |
| `enhanced` | `id`, `problem` (empty when it went well): done with a song handed over |
| `transfer` | `from` and `to`: move what `from` plays to `to` |
| `hand_off` | the old device's answer to a transfer: the `Session`, playing or not, the position and when it was measured |

From the hub to a device:

| type | what it carries |
| --- | --- |
| `welcome` | on connecting: this device's id (`you`), the online devices, and what each one plays (`states`, by device id) |
| `devices` | the online devices. Sent on every change |
| `state` | what a device plays (`from`), passed on to everyone else; `null` once it plays nothing or goes offline |
| `command` | a command for this device to carry out, with `from` and `from_name` |
| `enhance` | `song`, for this computer to make Enhanced vocals of. May come again after reconnecting |
| `enhanced` | `id`, `title`, `problem`: how a song this device asked for went |
| `get_ready` | playback is about to move here: `video_id` is the song it will play, to get its stream meanwhile |
| `give_up` | this device is asked to hand off playback (a transfer away from it, `to` and `to_name`) |
| `take_over` | this device is to play the `hand_off` that came with it |
| `take_over_cancelled` | a move to this device fell through before it started playing |
| `released` | what this device played moved to `to`: stop |
| `carry_on` | a move away from this device fell through: play on as before |
| `removed` | this device was signed out or removed; the socket closes with 4001 |
| `error` | why something was refused, for example a transfer to a device that went offline |

Every message carries the server's `now`, and a `time {t0}` request is
answered at once, as in a Party, so devices share the server's clock
(`party_sync::ClockSync`). A device stamps its state with `at_srv`, and a
`hand_off` too, so the new device starts at the place plus the time the
move took (`connect::HandOff::start_ms`).

The state is the shape a Party host sends (`song`, `playing`,
`position_ms`, `duration_ms`, `next`), plus `volume`, `shuffle` and
`repeat`. A phone sends `volume: null`: its volume is set on the phone, so
a computer that is its remote greys its volume bar out, as Spotify does. A
computer's volume can be set from a phone, whose media session then hands
its volume keys, its volume slider and a watch's to the computer.

`vocals` is the Vocals slider (`karaoke.md`) as the playing device has it:
`level`, `badge`, `enhanced` and `trouble`, or null where it can't turn them
down. A remote's slider shows that and sets it with `volume {vocals}`, at most
every 300 ms through a drag. The level goes with a move too, as `vocals` in the
`hand_off`'s session, so the new device plays on with the vocals as they were.
In a Party's Karaoke, `level` is the song's own and `own` the slider's for every
other song, which is the one that moves.

`stream` is where the song plays from, for the Status line page's part of the line
under the seek bar: `source`, with `failed` and `trouble` or `switched` for the
8 s after an error or a switch, and empty before there is a source. It is null
unless one of those options is on, and changes about once a song. How much has
loaded is never sent, as each percent would be a message.

A device that plays sends `state` when something changes (song, play or
pause, a seek, volume, shuffle, repeat, the queue), and every 15 seconds
while playing. Remotes draw the progress bar from the position and its
timestamp, so nothing is sent every second.

### Moving playback

1. A remote (or either device) sends `transfer {from: A, to: B}`.
2. The hub sends `get_ready` to B, which starts getting the song's stream,
   and `give_up` to A.
3. A pauses, and answers `hand_off` with its `Session`, whether it was
   playing, and the position with its timestamp.
4. The hub sends `take_over` to B.
5. B loads the queue (in place of whatever it played), seeks to the
   position plus the time the move took, and plays if A was playing. It
   then sends `state`.
6. The hub sends `released` to A, which stops and plays nothing.

If B is offline or does not send `state` within about 10 seconds, the hub
tells A to carry on and sends `error` to whoever asked. Nothing is lost
before B confirms. One move at a time per account.

### The active device

The hub doesn't pick one; each device works it out the same way from the
states it has (`connect::active`). A device's state carries `since`, the
server's time it last started playing, and `paused_at`, the server's time it
stopped. Only a device that **holds** playback can be active: one that plays,
or stopped less than 10 minutes ago (`connect::HOLD_MS`). Among those, the
one with the latest `since` is active (ties go by device id, so every device
agrees). With none holding it, no device is active: each plays its own
until one starts playing, which takes it. So opening the app never takes
playback (a device that only opened holds nothing), and a laptop that
played this morning doesn't take over a phone opened again tonight.

A device keeps its hold across a restart: it saves `since` and until when
it played (`connect-hold` in the store, every 15 s while playing), so
quitting the app or swiping it away and opening it again within the 10
minutes finds it still the active device. Becoming a remote or moving
playback away clears it.

A device that isn't active sends a null state and shows the active one's.

So starting to play on the phone while the laptop plays makes the phone
active, and the laptop pauses on seeing the phone's newer `since`. A remote's
own buttons and picks go to the active device, so the only ways to make
another device active are to play there or to move playback there.

### Last.fm, Discord and history

Only a device that plays scrobbles, sets "now playing", adds to the
YouTube Music history and records listening. A remote does none of these
for what it controls, so nothing is counted twice.

Discord can only be shown from the desktop app. A desktop app that is a
remote for a phone can show the phone's song as its Discord status, from the
`state` it receives. This would cover the "Discord presence from the phone via
the account" item on the account plan. It is off unless the user turns it on.

## The apps

### Core (`crates/tonearm-core/src/connect.rs`)

Shared by both apps, as `account.rs` is. The live connection itself
(reconnecting, pings, the shared clock, the latest `state` sent again after
a reconnect) is `live.rs`, which a Party's `party::Live` uses too.

- A background thread that keeps the WebSocket open while the device is
  signed in: it connects, sends `hello`, reconnects with backoff (1 s up to
  15 s) when the connection drops or hears nothing back for 25 s (pings go
  every 10 s, so a connection that went quiet after a lost signal or a
  network change is noticed), and stops on sign-out.
- An event channel to the app: devices changed, state received, a command to
  carry out, give up, take over, an error.
- `send_state`, `command`, `transfer` and `hand_off` for the app to call.
- Message types with serde, and tests for encoding and decoding them.
- A WebSocket client that works on Windows and Android: `tungstenite` over the
  TLS the core already uses.

### Desktop

- **Devices panel:** a Tonearm Connect section above Cast. It lists the
  account's online devices with their phone or computer icon, marks the one
  playing, and moves playback to a device when it is clicked. Signed out, it
  says what Tonearm Connect is and links to the Tonearm account page.
- **Remote mode:** while another device plays, the player bar shows that
  device's song, cover, progress and buttons, with "Playing on <device>" under
  it, as casting does. Every button sends a `command`. The menu's Play next and
  Add to queue send `add`. Playing a song or a list from a page asks whether
  to play it here or on that device; the answer can be remembered.
- **Active mode:** the app sends `state` from the places that already update
  the player bar, the taskbar and Discord, and carries out commands through
  the same functions its own buttons call.
- **Cast:** casting is something a playing device does. A desktop that is
  casting still plays, and its `state` says it is casting to
  which speaker.

### Android

- **Devices panel:** the same Tonearm Connect section as the desktop.
- **Remote mode:** the mini player and Now playing show the remote device and
  send commands. The media notification shows the remote song too, so the
  lock screen and Bluetooth buttons control it.
- **Active mode:** as on the desktop, from the player's existing hooks.
- **Staying reachable:** Android closes the connections of apps in the
  background. While the phone is playing, the playback service is in the
  foreground, so the socket stays open. While the phone is idle in the
  background it is offline to Tonearm Connect, and the list shows it as such.
  So the phone can always control and take over, and can be sent playback
  while the app is open or playing. Waking an idle phone to play needs push
  messages (Firebase Cloud Messaging), which is a later phase, if wanted.

## Security and limits

- Every socket belongs to one device token, checked on connect. A hub only
  ever holds one account's devices, so messages cannot cross accounts.
- Signing out or removing a device closes its socket.
- Messages over 64 KB are refused, and each device is limited in how many
  messages it can send per second. A `hand_off` carries the trimmed session
  (at most 251 songs), which fits.
- The server keeps only the latest state. No history of what was played is
  stored.
- Cloudflare's free plan includes Durable Objects with SQLite storage. Check
  its request and duration limits before launch. With hibernation and state
  sent only on changes, one account's use should be small.

## Phases

Each phase can be used on its own and is tested before the next starts.

1. **Hub and core client.** `ConnectHub`, `/v1/connect`, the messages, and
   `connect.rs` with tests. Tried with two desktop copies under their own
   profiles (`TONEARM_PROFILE`) and a small command-line client in the core's
   examples: devices appear and disappear, state passes along, a transfer
   completes and times out correctly. **Built** (2026-11-29): `server/src/connect.ts`,
   `crates/tonearm-core/src/connect.rs` and `live.rs`, `examples/connect.rs`
   (and `examples/account.rs` `code`/`signin` for test profiles). Tried
   against `wrangler dev`, all but the 10-second timeout. Not deployed yet:
   it goes out with phase 2, when an app first uses it.
2. **Desktop.** The Devices panel section, playing mode (state and commands),
   remote mode, and moving playback. **Built** (2026-11-29):
   `src/tonearm_connect.rs`, the Devices panel's section, "Playing on
   <device>" in the player bar, and the switch on the Tonearm account page.
   Tried against `wrangler dev` with the pretend device: state both ways, a
   remote's buttons and picks, moves both ways while playing, commands
   carried out, the later start taking over, and the switch. Still to try:
   two real computers.
3. **Android.** The same on the phone, with the foreground service rules.
   Tried phone to PC, PC to phone (app open, then app playing in the
   background), and on the emulator.
4. **The rest.** Only a playing device scrobbles; Discord from a remote
   device; the "play here or there" question; error and offline messages;
   reconnecting after sleep and network changes.
5. **Later, if wanted.** Push messages to wake an idle phone; volume from the
   hardware buttons while a remote; a web remote.

Rough size: phase 1 about one session, phases 2 and 3 about one each,
phase 4 about one, plus testing on real devices throughout.

## Open questions

- Should a device that opens while another plays offer to take over (a bar at
  the bottom: "Playing on Pixel. Play here?"), or only show it? (For now it
  shows it, and the Devices panel moves it.)
- A song picked on a remote plays on the active device, as on Spotify. Only
  the song goes, not the list it was picked from.
- The old device keeps its own queue aside after a move and gets it back,
  paused, once no other device plays.
