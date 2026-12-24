# Voice maps

The Singing slider turns a song's singing down as it plays (core `karaoke`).
To do that it needs to know how much of each frequency, at each moment, is the
voice: the song's voice map. Finding that takes a neural network. Using it
takes next to nothing, so a map is made once, on the first device to need it,
and every other device reads it.

## What a device does

When the slider is first turned down on a song:

1. A map kept in the cache is used, with no network.
2. Else, signed in, the server is asked for one, which is then kept.
3. Else the device makes it (fetching the model first, once), from the place the song is at, and
   once it is whole keeps it and sends it.
4. Else, on a device that can't run the model, the slider says the song isn't
   ready yet, and the song plays as recorded.

A better map takes over while the song plays: at once when this computer made
it, and otherwise from the server, which is asked at most once a minute, and
only while the song is heard with its singing down.

So only songs someone sings along to ever get a map. A device that falls
behind while making one stops, turns the singing back up and says so.

Maps count towards the cache's size and go like its songs do, the least
recently used first. With the cache off, none is kept. A lossless file of the
listener's own never makes or uses a shared map, as it is only loosely matched
to a video id.

## The file

`TVM1`, the sample rate its frames are counted at and the number of pieces
(both 32-bit, little endian), then each piece's size and the piece: a grey
JPEG, 1024 frequencies wide, a row for every second frame. About 0.7 to 1 MB
for four minutes, with an error 28 dB under the music. No sound can be got out
of it: it says where a voice is, not what it sounds like.

The digit is the version. 1 is the quick model's, made on any device. 2 is the
better model's, laid out alike, and replaces a 1. Older apps take a digit they
don't know for no map.

## The better maps

The better model (Mel-Band RoFormer, `karaoke/best.rs`) sounds better than the
quick one but needs a graphics card with 6 GB of its own memory: about a
fifth of the song's length on an RTX 3070. So developers make its maps, a
batch at a time, on the Enhanced vocals page (Windows, `src/voice_page.rs`), and
everyone's Vocals slider uses them.

- **Used by listeners** are the songs that only have a quick map, the newest
  first. **Your most played** comes from the account's listening stats, less
  the songs that have a better map.
- **Stop** shows at once. The card finishes the few seconds of music it is on,
  and a new start waits for that.
- The ticks are kept, so a batch stopped halfway goes on from the song it was
  on. A map that was made but couldn't be sent is kept and sent the next time.
- While a game or another app has the whole screen, even minimised, the model
  is dropped from the card's memory and the batch waits. So it does while
  other apps have that memory. A model Windows moved out to the computer's own
  memory, where it crawls, is loaded again.
- DirectML's graph fusion is off (`onnx::session_on_card`): with it the model
  asks for more than an 8 GB card has free, and took 11 s a pass, not 0.8.
- **Enhance songs while I'm away** (off at first) lets computers at home make
  them on demand: every ten minutes that Tonearm is open and nobody has used
  the computer for five, it starts on the songs used by listeners and the ticked
  ones. It pauses when someone is back, and skips a song that failed until the
  app is opened again. A batch keeps the computer awake, but a sleeping one isn't
  woken.
- Several computers can do that without knowing of each other. Each looks in its
  own two minutes of every ten and takes the songs in its own order, both worked
  out from its device id, and asks before each song whether it has a better map by
  now. Two can still make the same one, which only costs the time: the server
  keeps the first. With many computers the server should hand the songs out
  instead, in place of `voice_batch::next_song`.
- **Test this computer** makes the map of a made up four minute song and says
  how long that takes. A card with a heat or power problem is quick for the first
  half a minute, so it goes by the speed at the end. It needs no server and
  shares nothing.
- The model (464 MB) is fetched from where its makers put it the first time
  a batch or the test is run. Tonearm never passes it on, only the maps.
- **Before any of its maps are released:** the model's page says MIT, but not
  what it was trained on. That has to be settled first.

## Server

- `GET /v1/voice/<video id>` and `PUT /v1/voice/<video id>`, both signed in,
  the map as the body (`server/src/voice-maps.ts`).
- `GET /v1/models/vocals-1.onnx`, for anyone: the model, in R2 at
  `models/vocals-1.onnx`.
- The map is in R2 (`CLIPS`) at `voice/<video id>`. `voice_maps` in D1 keeps
  its version, size, and the account that sent it, only so bad ones can be
  found and removed.
- The first map of a song is kept; only a newer version replaces it, and only
  developers can send a version above 1.
- `GET /v1/voice/<video id>?above=1` answers 404 unless the map is better than
  that.
- For developers: `GET /v1/voice` lists the ids that only have a quick map, and
  `POST /v1/voice/better` says which of up to 500 ids have a better one.
- A map has to be whole and at most 4 MB (about 25 minutes). An account sends
  at most 200 a day, and all of them together take at most 6 GB, after which
  no more are kept.
- Apps check each piece's size before unpacking it, as it can come from anyone.
