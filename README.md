# Tonearm

A native client for YouTube Music on Windows and Android, written in Rust,
with an early, unstable version for the Mac.

Tonearm's interface uses no web view and no browser engine. The desktop app
draws its own UI with [Slint](https://slint.dev) and Skia, the phone app is
Kotlin and Jetpack Compose, and both run the same Rust core that talks to
YouTube Music over plain HTTPS. Only the Google and Spotify sign in pages
open in a web view.

**Website: [tonearm.eli-zac.dev](https://tonearm.eli-zac.dev)**

![Tonearm's Now playing view: a large album cover beside synced lyrics](assets/screenshots/now-playing.webp)

> [!IMPORTANT]
> Tonearm is an unofficial, independent project. It is not affiliated with,
> endorsed by or sponsored by Google, YouTube or Spotify. YouTube Music is a
> trademark of Google LLC, and Spotify is a trademark of Spotify AB. Using
> Tonearm may go against YouTube's Terms of Service, and you use it at your
> own risk.

## Features

* Home, Explore, search, and artist, album and playlist pages
* Your library, liked songs and playlists, once you sign in
* A queue you can drag to reorder, radio, smart shuffle, and autoplay when
  the queue runs out
* Automix, which lines up the tempo, key and bars of two songs, and a mix
  editor for making a transition yourself, taking a song's singing out of it if
  you like, and sharing it as a link
* Crossfade, volume levelling, an equaliser and a sleep timer that fades out
* Vocals: turn a song's singing down, or off, as it plays
* Tonearm DJ, which picks and mixes songs as it goes, and Tonearm Mixes, made
  for you each day
* Listening stats: your top songs, artists and albums, over a week or all time
* Party: friends join with a code or QR and add songs to one queue, from
  Tonearm or a browser
* Tonearm Connect: see what your other devices play, control them, and move
  the music between them
* Friends, and what they are listening to
* Casting to Chromecasts, Google TVs, Nest speakers and speaker groups,
  with mixes and crossfades intact
* Synced lyrics, timed by the syllable where the source allows, with duet
  sides and out of focus lines
* A Now playing panel with animated covers and Spotify Canvas clips
* Songs kept on your computer to play offline, and a cache so songs you
  play again start at once
* Picks up where you left off: the queue, the song and the position
* Windows media keys, the media flyout, and play controls under the
  taskbar preview
* Closes to the tray and keeps playing, if you want it to
* Discord Rich Presence and Last.fm scrobbling
* Your Spotify playlists in Library, and playlist sync between Spotify and
  YouTube Music
* Claude and other AI assistants can play music, change the queue, make
  playlists and mix songs together, if you let them
* A phone app for Android, with Android Auto and Galaxy Watch controls, and
  naming a song playing nearby
* A Tonearm account, so your settings and pins follow you from computer to
  phone
* In-app updates, on the computer and the phone

## Screenshots

| | |
|---|---|
| ![An artist page with a banner and a numbered list of popular songs](assets/screenshots/artist.webp) | ![Home, with the Now playing panel and its lyrics at the side](assets/screenshots/home.webp) |
| Artist pages | Home and the Now playing panel |
| ![Search results for an artist, with the top result and songs](assets/screenshots/search.webp) | ![Settings, with a row for each page](assets/screenshots/settings.webp) |
| Search | Settings |

Tonearm is young. Expect rough edges, and please report what breaks.

## Install

### Windows

Download `Tonearm-<version>-setup.exe` from the
[latest release](../../releases/latest) and run it. It installs just for
you, in `%LOCALAPPDATA%\Programs\Tonearm`, and needs no admin rights. You
can uninstall it from Settings > Apps like any other app.

The installer is not code signed, so Windows SmartScreen may warn the
first time. Pick "More info", then "Run anyway".

### Android

Download `Tonearm-<version>.apk` from the
[latest release](../../releases/latest) and open it. Android 8 or later.
Your browser or file manager asks to allow installing apps from it, the
first time only. The phone app
checks for a newer release at start and installs it from Settings.

### Mac (unstable)

The Mac app is new and barely tested. It needs a Mac with Apple silicon
and macOS 11 or later. Music videos, casting and media keys aren't there yet.

1. Download `Tonearm-<version>-mac.dmg` from the
   [latest release](../../releases/latest), open it and drag Tonearm onto
   Applications.
2. Open Tonearm. macOS blocks it, because it isn't signed with an Apple
   developer account.
3. Go to System Settings > Privacy & Security, scroll down to the message
   about Tonearm and choose "Open Anyway".

To uninstall it, drag Tonearm from Applications to the Bin.

### Updates

On the computer, Tonearm checks for a new release at start up and shows a note when one is
out. Settings has an Updates card too. Installing downloads the new
installer, checks its SHA-256 against the digest GitHub publishes, then
closes Tonearm, installs the update and starts it again. On a Mac it opens
the new disk image instead, and you drag Tonearm onto Applications again.

## Sign in

Setup asks for two sign ins the first time Tonearm opens, on the computer
and the phone alike:

1. **Your Tonearm account.** Enter your email address and the code sent to
   it, or pair with a device that is already signed in. You can continue
   without one: Tonearm DJ, Tonearm Connect, friends and starting a Party
   need it, and you can sign in later in Settings.
2. **YouTube Music.** Google's own sign in page opens in a window, which
   closes by itself once you are signed in.

Spotify is offered after that, and you can skip it.

If the Google window doesn't work on your computer, open your account page
and choose "Advanced: paste a cookie instead", which has the steps.

> [!WARNING]
> That cookie gives full access to your Google account. Never share it or
> paste it anywhere else.

On Windows, Tonearm encrypts the YouTube Music sign in with DPAPI, so only
your Windows account can read it. On a Mac it is locked with a key kept in the
Keychain. On Android it is in the app's private storage. It is never sent to
Tonearm's server.

## How playback works

YouTube has no public API that hands out audio streams. Tonearm asks
YouTube's own InnerTube `player` endpoint for a stream link, the way
YouTube's apps do, and picks the AAC audio. Some links come locked with a
challenge from YouTube's player script, so Tonearm runs that script in an
embedded QuickJS with [yt-dlp's ejs solver](https://github.com/yt-dlp/ejs).
Nothing else is downloaded or installed, and the computer and the phone
work the same way. YouTube changes how this works every so often, and
the clients Tonearm asks as follow the ones yt-dlp uses.

The resolver lives behind one trait in `crates/tonearm-core/src/resolver.rs`. Set
`TONEARM_TEST_STREAM` to any M4A URL to test the audio path without it.

## Casting

The cast button by the sleep timer lists the Google Cast devices on your
network. The device plays Tonearm's own output as a live stream from your
computer, so crossfades, mixes and offline songs all carry over. Pausing is
heard at once, skips and seeks within about a second, and the computer has to stay on.

The device fetches the stream from your computer, so Windows Firewall asks
the first time you cast. If casting fails with "couldn't reach this
computer", allow Tonearm in that prompt, or set your network to private in
Windows settings: Windows blocks incoming connections on public networks.

`tonearm --probe cast` lists the devices found and what each is running,
without changing anything on them.

Speakers play through Google's Default Media Receiver. Devices with a
screen can use Tonearm's own receiver instead, `receiver/public/index.html`,
which shows each song's cover, title, artist and progress. It is Cast app
`79497171`, served from `https://tonearm-cast.eli-zac.dev/` by a Cloudflare
Worker (`cd receiver && npx wrangler deploy` to update it). A build uses it
unless `TONEARM_CAST_APP` (in `keys.env` or the environment) names another id.
Devices that can't open it fall back to Google's receiver.

To test casting without a TV, `python receiver/fake-cast/fake_cast.py`
(Windows) advertises a pretend Cast device with a screen on the network and
shows the receiver page in an Edge window, logging what Tonearm sends it.

## Lyrics

Tonearm asks these public lyric services in order, and stops at the first
one that has the track.

1. lrc.red, syllable timed
2. BetterLyrics, syllable timed
3. LRCLIB, line timed
4. The captions a video's uploader wrote, line timed
5. YouTube Music's own lyrics, plain text

A downloaded song's lyrics are saved with it, so they show offline too.

## Discord, Last.fm and Spotify

Open Settings, then Connections. Each service has its own card.

Release builds carry Tonearm's own Discord application and Last.fm keys,
so you only press Connect. Last.fm opens a page in your browser where you
approve Tonearm.

Discord can show what you play in two ways: through the Discord app on the
same device, or linked to your Tonearm account, which works from any of your
devices with no Discord app open.

Spotify is optional, and free accounts work. Sign in from its card and your
Spotify playlists show in Library, playlists can sync both ways, Canvas
clips play in place of the cover, and Discord and Last.fm get Spotify's
names for each song. It is Spotify's web player sign in, so it can stop
working when Spotify changes its web player; sign in again then.

A track scrobbles after it has played for half its length or four minutes,
as Last.fm asks.

## AI assistants

Tonearm is an MCP server, so Claude and other assistants that
support MCP can control it: search, play, change the queue, like, and make
or add to playlists. They can tell you a song's tempo, key and credits, put
songs in an order that mixes well, and make the transition between two
songs for you to hear. They can move the music to your phone, or to a Google
Cast speaker or TV, set the sleep timer, and open what the window shows. In
apps that show MCP Apps, such as Claude Desktop, answers from the computer
come with cards: a player, song lists, mixes. No tool deletes
songs or playlists, and a transition you made is only replaced if you ask.

Open Settings, Connections, AI assistants and turn it on. An assistant can
connect in two ways:

* **Through your Tonearm account.** Copy the address into the assistant and
  sign in. It reaches whichever of your devices is open, with the basic
  controls on the phone when no computer is. Settings lists what is
  connected, with a Disconnect button.
* **On your computer only.** Add puts Tonearm in Claude Desktop, and there is
  a command for Claude Code and a setup for other apps. It works while
  Tonearm is open, with a key only your Windows account can read.

What an assistant looks up, such as your queue or listening history, goes to
that assistant.

## Your data

Tonearm's server (`api.tonearm.eli-zac.dev`, a Cloudflare Worker in
`server/`) never gets your YouTube Music or Spotify sign in, or your music
files. For your account it keeps:

* your email address, and your signed-in devices (name, kind and model)
* the settings, pins and saved transitions that sync between them, and when
  you last played a playlist, album or artist
* what each device is playing, for Tonearm Connect, and your latest song,
  which friends see unless you turn that off, start a private session or
  use stealth mode
* the day's Tonearm Mixes
* the plays behind your listening stats, so every device shows the same ones
* your profile and friends, if you use them, and your Last.fm username
* your Discord link, if you make one, with its tokens encrypted
* the assistants you connect
* transitions you share, for 30 days, and mixes you report or rate

The computer also sends the tempo, key, beats and waveform it works out for
a song, and any device where the singing is in a song you turned the vocals
down on, so nobody else's has to. No sound can be got out of either. The
server notes which account sent it, to remove bad data, and never shows that.

On your own devices:

* Settings, the sign ins and service keys are in `%APPDATA%\tonearm` on
  Windows, all encrypted with DPAPI.
* Offline songs, the song cache and Canvas clips are in
  `%LOCALAPPDATA%\tonearm`.
* On a Mac, both are in `~/Library/Application Support/tonearm`, with the
  settings, sign ins and keys encrypted.
* Without a Tonearm account, your listening history stays on the device.
  Settings can clear it, on the device and the account.
* On Android, all of it is in the app's private storage.

Tonearm also talks to YouTube Music, the lyric services above, Apple Music
(for animated covers), GitHub (for updates), and Discord, Last.fm and
Spotify when you connect them. Naming a song playing nearby sends a
fingerprint of the sound to Shazam, not the recording.

Uninstalling on Windows or a Mac keeps your data, in case you come back.
Delete the folders above to remove it.

## Build

You need Windows and a recent stable Rust. The phone app also needs the
Android SDK and NDK, `cargo-ndk` and JDK 21: run `android\build-rust.ps1`
for the core, then `gradlew installDebug` in `android/`. Discord's Social
SDK is not in this repository: download it for Android and put
`discord_partner_sdk.aar` in `android/app/libs`.

```bash
cargo build --release
```

The binary lands in `target/release/tonearm.exe`. For quicker optimised
builds while working, `cargo build --profile fast` skips link time
optimisation.

To build the installer as well, install [NSIS](https://nsis.sourceforge.io)
and run this from the repository root.

```bash
makensis -DVERSION=0.31.1 installer/tonearm.nsi
```

It writes `Tonearm-0.31.1-setup.exe` next to `Cargo.toml`.

### Service keys

Tonearm's own Discord and Last.fm keys are not in this repository. The
build reads them from the environment, or from a `keys.env` file next to
`Cargo.toml` that git ignores:

```
TONEARM_DISCORD_APP=your application ID from discord.com/developers
TONEARM_LASTFM_KEY=your API key from last.fm/api/account/create
TONEARM_LASTFM_SECRET=the shared secret that comes with it
```

A build without them works too. Connections then asks for your own keys.

To sign the Android build with a key of your own, add it to the same file:

```
TONEARM_KEYSTORE=full path to the keystore
TONEARM_KEYSTORE_PASSWORD=its password
TONEARM_KEY_ALIAS=the key's alias
TONEARM_KEY_PASSWORD=the key's password
```

### Releases

Push a version tag such as `v0.31.1`. Three workflows run. Release builds
the Windows app and its installer and creates the GitHub release, reading
the three keys above from the repository secrets. Android release builds the
phone app and attaches `Tonearm-<version>.apk` to that release. It needs
`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`
and `ANDROID_KEY_PASSWORD`, the release key's details. A manual run of
Android release with publish off builds the APK as an artifact without
touching a release. Mac build attaches a DMG and a ZIP; run by hand it is a
quick check, or builds for the release it is given. The landing page in `site/` deploys by itself when a
change to it reaches `main`.

## Layout

`crates/tonearm-core` is everything that is not the window, and the desktop
app at the top and the phone app in `android/` (through
`crates/tonearm-android`) both use it.

| Path | What it holds |
| --- | --- |
| `ui/app.slint` | The windows; the files beside it are the parts they are made of |
| `src/main.rs` | App state and wiring |
| `src/blur.rs`, `src/images.rs` | Lyric lines drawn out of focus, and covers |
| `src/canvas.rs`, `src/motion.rs` | Spotify Canvas clips and animated covers |
| `src/casting.rs`, `src/downloading.rs` | The Devices panel, and download toasts and storage |
| `src/media_keys.rs`, `src/taskbar.rs`, `src/shell.rs` | Media keys, taskbar buttons, tray and Start menu shortcut |
| `src/update.rs` | In-app updates |
| `src/assistants.rs` | The MCP server for AI assistants |
| `src/assistant_card.html` | The cards it shows in the chat |
| `crates/tonearm-core/src/innertube/` | YouTube Music API client and parsers |
| `crates/tonearm-core/src/audio.rs`, `decode.rs` | Streaming download, decode and output |
| `crates/tonearm-core/src/mix.rs`, `transition.rs`, `analysis.rs` | Mixes, and the tempo and key analyzer |
| `crates/tonearm-core/src/resolver.rs` | Turns a song into an audio stream link |
| `crates/tonearm-core/src/lyrics.rs`, `lyrics_saved.rs` | Lyric services, and the lyrics kept with downloads |
| `crates/tonearm-core/src/services.rs`, `spotify.rs`, `syncing.rs` | Discord, Last.fm, Spotify and playlist sync |
| `crates/tonearm-core/src/offline.rs` | Offline songs and the song cache |
| `crates/tonearm-core/src/cast/` | Finding Cast devices and streaming to them |
| `crates/tonearm-core/src/history.rs`, `session.rs` | Listening history, and where you left off |
| `crates/tonearm-core/src/store.rs` | Encrypted storage for settings and secrets |
| `crates/tonearm-core/src/account.rs`, `settings_sync.rs` | The Tonearm account client, and syncing settings and pins with it |
| `crates/tonearm-android/` | The bridge the phone app calls the core through (UniFFI) |
| `android/` | The phone app: Kotlin and Jetpack Compose |
| `server/` | The Tonearm account server: a Cloudflare Worker with a D1 database |
| `site/` | The landing page, tonearm.eli-zac.dev |
| `receiver/` | Tonearm's own Cast receiver |
| `installer/tonearm.nsi` | The NSIS installer |

## Contributing

Bug reports and pull requests are welcome. For anything large, please open
an issue first so we can talk it through.

## Licence

Tonearm is free software under the GNU General Public License, version 3.
See [LICENSE](LICENSE).

Tonearm uses Slint under its GPLv3 licence. Bar starts are found with the
Beat This! model and singing with Spleeter's, both under the MIT licence, run
through ONNX Runtime; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The icons are from
[Phosphor](https://phosphoricons.com), under the MIT licence in
`ui/icons-LICENSE.txt`.
