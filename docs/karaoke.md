# Karaoke: turning the vocals down

A plan for later. Apple Music Sing's way: a slider that turns a song's
vocals down (not only off), with the lyrics up, on both apps.

## How

The voice has to be separated from the rest of the song. There are three
ways, and only the second is worth building:

1. **Centre cancel.** Left minus right takes out what is mixed in the
   middle, which is usually the voice, but also the kick, the bass and the
   snare, so the song goes thin; songs with stereo vocals barely change.
   An hour's work, and it sounds like it.
2. **Separation by a trained model**, as Apple does on the phone's neural
   engine: the song split into vocals and the rest, and the two played
   together at the levels the slider sets.
3. **Splitting on a server.** Costs compute for every song anyone plays.
   Not this.

## The plan for 2

- **Model.** An open source separation model run with ONNX Runtime:
  HTDemucs (best, about 80 MB) or a lighter MDX-Net / Open-Unmix one for
  2 stems (vocals, accompaniment). Check each one's licence before
  shipping it.
- **Desktop first.** Split ahead of time, as analysis is: the next song
  in the queue while the one before plays. On a laptop CPU a song takes
  roughly 10 to 60 seconds. Kept in a cache next to the analysis cache
  (vocals and the rest as compressed audio, or a mask), dropped like it.
- **Playback.** The deck plays the two stems in step, mixed at the
  slider's level (vocals 0 to 100%); transitions, key lock and the loop
  run on the sum, so automix is unchanged.
- **The phone.** Too slow to split a song on its CPU in time, and the
  neural chips differ by phone. At home it streams the split from the
  computer through Tonearm Connect, as lossless files already do; away
  from home, a lighter model on the phone or no karaoke.
- **UI.** A microphone button on Now playing and in the lyrics view, then
  a slider; the lyrics go full screen, as Apple's do. Waiting for the
  split shows on the button, never by moving anything.

## Size

Several days for the desktop (model, background splitting, cache, two
stem playback, slider), more again for the phone streaming it.
