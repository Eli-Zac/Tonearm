//! The better of the two voice models (RoFormer: Lu et al., ISMIR 2023; Wang
//! et al., 2023), for a computer with a good graphics card. It hears a whole
//! song at once and gives back the voice itself, which is then written down
//! as the same map the quick model makes.

use super::map::{self, Map};
use super::{Spectrum, BINS, FRAME, HOP, PIECE};
use crate::analysis::{hann, Fft};
use crate::decode::Track;
use rodio::Source;

const RATE: usize = 44_100;
/// The model's own spectrogram: its frame and hop, and what it reads at once.
const SIZE: usize = 2048;
const STEP: usize = 441;
const FREQS: usize = SIZE / 2 + 1;
/// What it hears at a time, how far on the next time starts, and how long
/// one fades into the other.
const HEARS: usize = 8 * RATE;
const APART: usize = 4 * RATE;
const FADE: usize = RATE * 4 / 5;
const FRAMES: usize = HEARS / STEP + 1;
/// The shape of what it reads.
pub(crate) const SHAPE: [usize; 4] = [1, 4, FREQS, FRAMES];
/// The longest song whose map the server takes.
const LONGEST: usize = 25 * 60 * RATE;

/// A whole song, both channels, as the model hears it.
pub(crate) fn read(bytes: Vec<u8>) -> Result<Vec<f32>, String> {
    let track = Track::open(Box::new(std::io::Cursor::new(bytes)), RATE as u32)?;
    let mono = track.channels() == 1;
    let sound: Vec<f32> = track.take(2 * LONGEST + 1).collect();
    let sound = if mono { sound.iter().flat_map(|s| [*s; 2]).collect() } else { sound };
    match sound.len() {
        0 => Err("there is no sound in it".into()),
        n if n > 2 * LONGEST => Err("it's too long".into()),
        _ => Ok(sound),
    }
}

/// How many stretches a song of `seconds` is heard in.
pub(crate) fn passes(seconds: usize) -> usize {
    starts(seconds * RATE).count()
}

fn starts(length: usize) -> impl Iterator<Item = usize> {
    (0..(length + APART).saturating_sub(HEARS).max(1)).step_by(APART)
}

/// Something to hear, `seconds` long, for testing how fast it goes.
pub(crate) fn made_up(seconds: usize) -> Vec<f32> {
    (0..seconds * RATE).flat_map(|i| [(i as f32 * 0.03).sin() * 0.3; 2]).collect()
}

/// The map of `sound`, whose voice `separate` finds a stretch of `HEARS` at
/// a time. `going` is told how much is done, and stops it by saying false.
pub(crate) fn map_of(
    sound: &[f32],
    mut separate: impl FnMut(Vec<f32>) -> Result<Vec<f32>, String>,
    mut going: impl FnMut(f32) -> bool,
) -> Result<Option<Vec<u8>>, String> {
    let length = sound.len() / 2;
    let starts: Vec<usize> = starts(length).collect();
    let mut voice = vec![0.0f32; 2 * (length + HEARS)];
    let mut weight = vec![0.0f32; length + HEARS];
    let mut model = Model::new();
    for (done, &at) in starts.iter().enumerate() {
        if !going(done as f32 / starts.len() as f32) {
            return Ok(None);
        }
        let heard = separate(model.spectrogram(&sound[2 * at..]))?;
        for (i, pair) in model.sound(&heard)?.chunks_exact(2).enumerate() {
            let edge = i.min(HEARS - 1 - i) as f32 / FADE as f32;
            let w = edge.clamp(1e-3, 1.0);
            voice[2 * (at + i)] += pair[0] * w;
            voice[2 * (at + i) + 1] += pair[1] * w;
            weight[at + i] += w;
        }
    }
    for (pair, w) in voice.chunks_exact_mut(2).zip(&weight) {
        pair[0] /= w.max(1e-8);
        pair[1] /= w.max(1e-8);
    }
    voice.truncate(sound.len());
    let pieces = (0..(length / HOP + 1).div_ceil(PIECE)).map(|piece| map::pack(&shares(sound, &voice, piece))).collect::<Result<_, _>>()?;
    Ok(Some(Map { version: map::BEST, rate: RATE as u32, pieces }.write()))
}

/// The voice's share of each bin over one piece of the map.
fn shares(sound: &[f32], voice: &[f32], piece: usize) -> Vec<u8> {
    let (mut all, mut sung) = (Spectrum::new(), Spectrum::new());
    let mut out = Vec::with_capacity(PIECE * BINS);
    for frame in piece * PIECE..(piece + 1) * PIECE {
        let at = (frame * HOP) as isize - FRAME as isize / 2;
        all.read(sound, 2, at);
        sung.read(voice, 2, at);
        out.extend((0..BINS).map(|bin| {
            let ((l, r), (vl, vr)) = (all.strength(bin), sung.strength(bin));
            (((vl + vr) / (l + r).max(1e-6)).clamp(0.0, 1.0) * 255.0).round() as u8
        }));
    }
    out
}

/// Sound to the model's spectrogram and back. Both channels go through one
/// transform, as its real and imaginary parts.
struct Model {
    fft: Fft,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Model {
    fn new() -> Model {
        Model { fft: Fft::new(SIZE), window: hann(SIZE), re: vec![0.0; SIZE], im: vec![0.0; SIZE] }
    }

    /// The first `HEARS` of `sound`, silent past its end: the left channel's
    /// real and imaginary parts, then the right's, each by frequency.
    fn spectrogram(&mut self, sound: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; 4 * FREQS * FRAMES];
        for frame in 0..FRAMES {
            for i in 0..SIZE {
                // Mirrored at both ends.
                let at = ((frame * STEP + i) as isize - SIZE as isize / 2).unsigned_abs();
                let at = if at >= HEARS { 2 * (HEARS - 1) - at } else { at };
                let pair = sound.get(2 * at..2 * at + 2).unwrap_or(&[0.0; 2]);
                self.re[i] = pair[0] * self.window[i];
                self.im[i] = pair[1] * self.window[i];
            }
            self.fft.run(&mut self.re, &mut self.im);
            for k in 0..FREQS {
                let mirror = (SIZE - k) % SIZE;
                let (a, b, c, d) = (self.re[k], self.im[k], self.re[mirror], self.im[mirror]);
                for (part, value) in [a + c, b - d, b + d, c - a].into_iter().enumerate() {
                    out[(part * FREQS + k) * FRAMES + frame] = value / 2.0;
                }
            }
        }
        out
    }

    /// The sound of a spectrogram laid out as [`Model::spectrogram`]'s.
    fn sound(&mut self, spectrogram: &[f32]) -> Result<Vec<f32>, String> {
        if spectrogram.len() != 4 * FREQS * FRAMES {
            return Err("the voice model gave something else".into());
        }
        let mut out = vec![0.0f32; 2 * (HEARS + SIZE)];
        let mut weight = vec![0.0f32; HEARS + SIZE];
        for frame in 0..FRAMES {
            for k in 0..FREQS {
                let part = |part: usize| spectrogram[(part * FREQS + k) * FRAMES + frame];
                let (lr, li, rr, ri) = (part(0), part(1), part(2), part(3));
                // The lowest and the highest are their own mirrors.
                let (li, ri) = if k % (SIZE / 2) == 0 { (0.0, 0.0) } else { (li, ri) };
                (self.re[k], self.im[k]) = (lr - ri, li + rr);
                let mirror = (SIZE - k) % SIZE;
                (self.re[mirror], self.im[mirror]) = (lr + ri, rr - li);
            }
            // The transform back is the same one with the parts swapped.
            self.fft.run(&mut self.im, &mut self.re);
            for i in 0..SIZE {
                let (at, w) = (frame * STEP + i, self.window[i]);
                out[2 * at] += self.re[i] * w / SIZE as f32;
                out[2 * at + 1] += self.im[i] * w / SIZE as f32;
                weight[at] += w * w;
            }
        }
        for (pair, w) in out.chunks_exact_mut(2).zip(&weight) {
            pair[0] /= w.max(1e-8);
            pair[1] /= w.max(1e-8);
        }
        Ok(out[SIZE..SIZE + 2 * HEARS].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, i: usize) -> f32 {
        (2.0 * std::f32::consts::PI * hz * i as f32 / RATE as f32).sin() * 0.3
    }

    #[test]
    fn a_spectrogram_turns_back_into_its_sound() {
        let sound: Vec<f32> = (0..HEARS).flat_map(|i| [tone(220.0, i), tone(3000.0, i)]).collect();
        let mut model = Model::new();
        let heard = model.spectrogram(&sound);
        let back = model.sound(&heard).unwrap();
        assert!(back.iter().zip(&sound).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn a_map_says_where_the_voice_is() {
        // Ten seconds of a low tone and a high one, the high one the voice.
        let sound: Vec<f32> = (0..10 * RATE).flat_map(|i| [tone(200.0, i) + tone(3000.0, i); 2]).collect();
        let high = |mut heard: Vec<f32>| {
            let cut = 1000 * SIZE / RATE;
            heard.chunks_exact_mut(FREQS * FRAMES).for_each(|part| part[..cut * FRAMES].fill(0.0));
            Ok(heard)
        };
        let bytes = map_of(&sound, high, |_| true).unwrap().unwrap();
        let map = Map::read(&bytes).unwrap();
        assert_eq!((map.version, map.rate, map.pieces.len()), (map::BEST, RATE as u32, 2));
        let first = map::unpack(&map.pieces[0]).unwrap();
        let share = |frame: usize, hz: usize| first[frame * BINS + hz * FRAME / RATE];
        for frame in [50, 200, 350] {
            assert!(share(frame, 3000) > 235 && share(frame, 200) < 20, "{} {}", share(frame, 3000), share(frame, 200));
        }
        assert!(map_of(&sound, high, |done| done < 0.3).unwrap().is_none(), "told to stop");
    }
}
