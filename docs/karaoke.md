# Karaoke: turning the singing down

A slider in Lyrics turns a song's singing down, or off, as it plays. The
music plays on. In the Windows build; the Android build has none of it yet.

## How

- **The model.** Spleeter's two stem model, its voice half only
  (`vocals.onnx`, 20 MB), run with ONNX Runtime on the processor. Tried on
  three songs, the mask from the voice half alone was 31 to 44 dB from the
  one both halves make together, so the other half isn't needed.
- **The mask.** `karaoke.rs` in the core reads the song a second time on a
  thread of its own and has the model say how much of each frequency, at
  each moment, is voice. It starts at the place playing, goes on to the end,
  then does what came before. On the laptop the first piece (9 s of song)
  takes 0.3 s and a whole song 3 to 4 s. Nothing runs until the slider is
  first moved, and nothing is kept once the song is gone.
- **Playback.** `VoiceDown` takes the voice off the song's own samples as
  `decode::Track` decodes them, before its speed, key and any mix, so those
  work as ever. At 100% the samples pass through untouched, and where the
  mask isn't made yet the song plays as it is.
- **Streaming.** The mask's reader follows the song's download and never
  starts one of its own, so it can only get as far as the download has.

## Before it goes in a release

- **The licence.** Spleeter's code is MIT, but nothing states what the
  trained weights are under. Until that is settled the model isn't in the
  repo or the builds: the control shows only where a copy lies in the data
  folder, as `models/vocals.onnx`.
- **Getting the model.** 20 MB is best fetched the first time it is wanted
  rather than put in the installer.

## The phone

ONNX Runtime comes for Android, and the core code is the same, so the phone
could make its own mask. How long that takes there isn't measured.
