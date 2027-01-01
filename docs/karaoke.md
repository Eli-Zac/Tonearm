# Karaoke: turning the singing down

A button in the corner of the lyrics opens Vocals: a slider that turns
a song's singing down, or off, as it plays. The music plays on. On the phone it
is a sheet that leaves the lyrics in sight, with Share lyrics under the slider,
and a tap off it only closes it. On Windows it is a small card over the button,
and a click off it also does what it is on. Holding the button (a right click on
Windows, where the wheel moves the level too) turns the singing off, or back to
where it was. Under the title stands why a song's can't be turned down, when it
can't. Once a song is heard with the better model's voice map, the sparkle on
the button fills in and the title has an "Enhanced" tag. On the computer making
that map it says "Enhancing" until then, with a spinner and light passing over
the card. A computer that can make it (docs/voice-maps.md) says "Enhance" before
that, which a click starts, or "Waiting" while others were asked for before it.

While a Tonearm Connect remote, the slider is the playing device's, and the
level goes along when playback moves (`tonearm-connect.md`).

In a Party's Karaoke mode (`party.md`) a song somebody sings has a level of its
own, off until the slider is moved while it plays. The slider's level for every
other song is left alone, so nothing has to be put back after.

On Windows the card has presets under the slider (`karaoke/clean.rs`), for a song
played here: Original, Clean, Instrumental and Vocals only. Clean takes the
singing out only while a swear word is sung, by the time the lyrics give each
word; lyrics timed by the line lose the whole line, and the card says so. A
preset stays on for every song until Tonearm closes, as the level does. What
Clean takes out shows dimmed in the lyrics, before, while and after it is sung.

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
  mask isn't made yet the song plays as it is. With the singing down, a song
  waits up to 2 s to start for the first piece of its mask, so its first word
  isn't heard; one readied ahead does that before its turn.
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
