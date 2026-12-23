# Karaoke: turning the singing down

A button in the corner of the lyrics stretches up into a tall slider that
turns a song's singing down, or off, as it plays (`LevelButton` in both apps).
The music plays on. Beside it stands why a song's can't be, when it can't.
Once a song is heard with the better model's voice map, the sparkle on the
button fills in and an "Enhanced" tag stands under the open slider.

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
  first moved. The finished mask is kept as a voice map (docs/voice-maps.md).
- **Playback.** `VoiceDown` takes the voice off the song's own samples as
  `decode::Track` decodes them, before its speed, key and any mix, so those
  work as ever. At 100% the samples pass through untouched, and where the
  mask isn't made yet the song plays as it is.
- **Streaming.** The mask's reader follows the song's download and never
  starts one of its own, so it can only get as far as the download has.

## The model

It isn't in the repo or the installer. The first song that needs it downloads
its 20 MB from Tonearm's server, checks it, and keeps it in the data folder as
`models/vocals.onnx`. The slider says so while that happens.

Spleeter's paper (JOSS, 2020) puts its code and its trained models under the
MIT licence; the notice is in `THIRD_PARTY_NOTICES.md`.

## The phone

The phone makes its masks as a computer does: the Android app carries ONNX
Runtime (34 MB of it) and downloads the same model. On a Galaxy S22 Ultra the
first piece of a song takes 0.5 s and a song of three minutes 7 s, with 205 MB
of memory; on its four slowest cores alone, 2.6 s and 38 s. A phone that falls
behind stops, turns the singing back up and says so.
