# Voice maps

The Singing slider turns a song's singing down as it plays (core `karaoke`).
To do that it needs to know how much of each frequency, at each moment, is the
voice: the song's voice map. Finding that takes a neural network and a
computer's speed. Using it takes next to nothing, so a map is made once, on a
computer, and every other device reads it.

**Not on yet.** `voice_share::ON` is false in every build but one made with
the `TONEARM_VOICE_MAPS` environment variable set. Before it goes on, the
model's licence has to be settled, and the server deployed with migration
0022.

## What a device does

When the slider is first turned down on a song:

1. A map kept in the cache is used, with no network.
2. Else, signed in, the server is asked for one, which is then kept.
3. Else a computer with the model makes it, from the place the song is at, and
   once it is whole keeps it and sends it.
4. Else the slider says the song isn't ready yet, and the song plays as
   recorded.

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

A better model or another layout gets the next digit, and replaces what is
there. Older apps take a digit they don't know for no map.

## Server

- `GET /v1/voice/<video id>` and `PUT /v1/voice/<video id>`, both signed in,
  the map as the body (`server/src/voice-maps.ts`).
- The map is in R2 (`CLIPS`) at `voice/<video id>`. `voice_maps` in D1 keeps
  its version, size, and the account that sent it, only so bad ones can be
  found and removed.
- The first map of a song is kept; only a newer version replaces it.
- A map has to be whole and at most 4 MB (about 25 minutes). An account sends
  at most 200 a day, and all of them together take at most 6 GB, after which
  no more are kept.
- Apps check each piece's size before unpacking it, as it can come from anyone.
