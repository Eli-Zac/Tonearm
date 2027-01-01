//! Lyric lines drawn out of focus. Slint cannot blur, so the line is drawn
//! here with swash, blurred, and shown as an image the window stretches over
//! where its own text would be.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};
use swash::scale::{Render, ScaleContext, Source};
use swash::shape::ShapeContext;
use swash::zeno::Format;
use swash::FontRef;

/// The fonts lines are drawn in, first choice first. Figtree Bold is
/// the window's own lyric font, shipped with the app. Segoe UI Bold
/// covers what Figtree lacks. (Not the variable Segoe UI: swash gives
/// some of its letters, such as r, far too wide an advance. The image is
/// stretched to the window's own width of the line.) Neither has Korean,
/// Japanese or Chinese, so those come from the fonts Windows itself falls
/// back to for them, in bold.
fn fonts() -> &'static [Vec<u8>] {
    static DATA: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    DATA.get_or_init(|| {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()) + r"\Fonts\";
        // The window's lyric font first, so blurred lines match the sharp
        // one. Segoe UI stands in for anything it lacks.
        let mut fonts: Vec<Vec<u8>> = vec![include_bytes!("../ui/Figtree-Bold.ttf").to_vec()];
        fonts.extend(
            ["segoeuib.ttf", "SegUIVar.ttf"]
                .iter()
                .find_map(|name| std::fs::read(dir.clone() + name).ok()),
        );
        for name in ["malgunbd.ttf", "YuGothB.ttc", "msyhbd.ttc", "msjhbd.ttc", "seguisym.ttf"] {
            if let Ok(data) = std::fs::read(dir.clone() + name) {
                fonts.push(data);
            }
        }
        fonts
    })
}

/// Splits `text` into runs, each with the index of the first font in
/// `fonts` that has all its letters. Spaces and marks stay with the run
/// they are in, so a word is never split between fonts.
fn runs<'a>(text: &'a str, fonts: &[FontRef]) -> Vec<(usize, &'a str)> {
    let pick = |c: char| fonts.iter().position(|f| f.charmap().map(c) != 0);
    let mut runs: Vec<(usize, &str)> = Vec::new();
    let mut start = 0;
    let mut current: Option<usize> = None;
    for (at, c) in text.char_indices() {
        let neutral = c.is_whitespace() || (c.is_ascii_punctuation() && current.is_some());
        let font = if neutral { current } else { pick(c).or(current) };
        if let (Some(old), Some(new)) = (current, font) {
            if old != new {
                runs.push((old, &text[start..at]));
                start = at;
            }
        }
        if font.is_some() {
            current = font;
        }
    }
    runs.push((current.unwrap_or(0), &text[start..]));
    runs.retain(|(_, run)| !run.is_empty());
    runs
}

/// How wide `text` is drawn in bold, in sizes of its font: each letter's own
/// width, without the hair's breadth kerning takes off some pairs.
pub fn width(text: &str) -> f32 {
    static LETTERS: Mutex<BTreeMap<char, f32>> = Mutex::new(BTreeMap::new());
    let mut letters = LETTERS.lock().unwrap_or_else(|e| e.into_inner());
    text.chars().map(|c| *letters.entry(c).or_insert_with(|| letter_width(c))).sum()
}

fn letter_width(c: char) -> f32 {
    let found = fonts().iter().filter_map(|data| FontRef::from_index(data, 0)).find_map(|font| {
        let id = font.charmap().map(c);
        let bold = font.variations().normalized_coords([("wght", 700.0f32)]).collect::<Vec<_>>();
        (id != 0).then(|| font.glyph_metrics(&bold).scale(1.0).advance_width(id))
    });
    found.unwrap_or(1.0)
}

/// How bright words Clean takes out are, as `Cut.dim` in ui/lyrics.slint.
const CUT: f32 = 0.35;

/// Draws `text` white on clear at `px` physical pixels in bold, blurred by
/// about `radius` pixels, with the room `Letters` leaves around it. The
/// stretches of it in `cut` are dimmed.
pub fn render(text: &str, cut: &[Range<usize>], px: f32, radius: f32, margin: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let letters = letters(text, cut, px, margin)?;
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(letters.width as u32, letters.height as u32);
    for (out, a) in pixels.make_mut_slice().iter_mut().zip(letters.blurred(radius)) {
        // Premultiplied is not asked for: Slint takes plain RGBA here.
        *out = Rgba8Pixel { r: 255, g: 255, b: 255, a };
    }
    Some(pixels)
}

/// A line in bold, as how solid each pixel is: the line's advance plus a
/// margin on each side, and its ascent plus descent plus the margin above and
/// below. The margin should be about three times the widest blur, so it fits.
pub struct Letters {
    pub width: usize,
    pub height: usize,
    alpha: Vec<f32>,
}

impl Letters {
    /// Blurred by about `radius` pixels.
    pub fn blurred(&self, radius: f32) -> Vec<u8> {
        let mut alpha = self.alpha.clone();
        gaussian(&mut alpha, self.width, self.height, radius);
        alpha.iter().map(|a| (a * 255.0).round().clamp(0.0, 255.0) as u8).collect()
    }
}

/// The screen's gamma, as Windows draws light text by.
const GAMMA: f32 = 2.2;

/// Draws `text` at `px` physical pixels, dimmed in `cut`.
pub fn letters(text: &str, cut: &[Range<usize>], px: f32, margin: u32) -> Option<Letters> {
    let fonts: Vec<FontRef> = fonts()
        .iter()
        .filter_map(|data| FontRef::from_index(data, 0))
        .collect();
    if fonts.is_empty() {
        return None;
    }
    let weight = [("wght", 700.0f32)];

    // Shape each run in its own font, one after another along the line.
    let mut shape = ShapeContext::new();
    let mut glyphs = Vec::new();
    let mut pen = 0.0f32;
    let (mut ascent, mut descent) = (0f32, 0f32);
    for (index, run) in runs(text, &fonts) {
        let mut shaper = shape.builder(fonts[index]).size(px).variations(weight).build();
        let metrics = shaper.metrics();
        ascent = ascent.max(metrics.ascent);
        descent = descent.max(metrics.descent);
        shaper.add_str(run);
        let run_at = run.as_ptr() as usize - text.as_ptr() as usize;
        shaper.shape_with(|cluster| {
            let at = run_at + cluster.source.start as usize;
            let light = if cut.iter().any(|c| c.contains(&at)) { CUT.powf(GAMMA) } else { 1.0 };
            for glyph in cluster.glyphs {
                glyphs.push((index, glyph.id, pen + glyph.x, glyph.y, light));
                pen += glyph.advance;
            }
        });
    }

    let width = pen.ceil() as u32 + margin * 2;
    let line = (ascent + descent).ceil() as u32;
    let height = line + margin * 2;
    let baseline = margin as f32 + ascent;
    let mut alpha = vec![0f32; (width * height) as usize];

    let mut contexts: Vec<ScaleContext> = fonts.iter().map(|_| ScaleContext::new()).collect();
    let mut scalers: Vec<_> = contexts
        .iter_mut()
        .zip(&fonts)
        .map(|(context, font)| context.builder(*font).size(px).variations(weight).hint(false).build())
        .collect();
    let sources = [Source::Outline];
    for (index, id, x, y, light) in glyphs {
        let scaler = &mut scalers[index];
        let origin_x = margin as f32 + x;
        let origin_y = baseline - y;
        let mut render = Render::new(&sources);
        render
            .format(Format::Alpha)
            .offset(swash::zeno::Vector::new(origin_x.fract(), 0.0));
        let Some(image) = render.render(scaler, id) else { continue };
        let p = image.placement;
        let left = origin_x.floor() as i32 + p.left;
        let top = origin_y.round() as i32 - p.top;
        for row in 0..p.height as i32 {
            for col in 0..p.width as i32 {
                let (tx, ty) = (left + col, top + row);
                if tx < 0 || ty < 0 || tx >= width as i32 || ty >= height as i32 {
                    continue;
                }
                let a = image.data[(row * p.width as i32 + col) as usize] as f32 / 255.0 * light;
                let cell = &mut alpha[(ty as u32 * width + tx as u32) as usize];
                *cell = (*cell + a).min(1.0);
            }
        }
    }

    // Windows draws light text with its edges raised by the screen's gamma.
    // Left out here, a line would thin as it goes out of focus.
    for a in &mut alpha {
        *a = a.powf(1.0 / GAMMA);
    }
    Some(Letters { width: width as usize, height: height as usize, alpha })
}

/// Three box blurs one way and then the other come close to a Gaussian of
/// standard deviation `sigma`.
fn gaussian(buf: &mut [f32], width: usize, height: usize, sigma: f32) {
    if sigma <= 0.0 {
        return;
    }
    // Box sizes for three passes, from "Fast Almost-Gaussian Filtering".
    let ideal = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
    let mut low = ideal.floor() as i32;
    if low % 2 == 0 {
        low -= 1;
    }
    let high = low + 2;
    let m = ((12.0 * sigma * sigma - 3.0 * (low * low) as f32 - 12.0 * low as f32 - 9.0)
        / (-4.0 * low as f32 - 4.0))
        .round() as i32;
    let mut tmp = vec![0f32; buf.len()];
    for pass in 0..3 {
        let size = if pass < m { low } else { high };
        let r = ((size - 1) / 2).max(0) as usize;
        if r == 0 {
            continue;
        }
        box_pass(buf, &mut tmp, width, height, r, true);
        box_pass(&tmp, buf, width, height, r, false);
    }
}

/// A running-sum box blur of radius `r` along rows or columns, clear past
/// the edges.
fn box_pass(src: &[f32], dst: &mut [f32], width: usize, height: usize, r: usize, rows: bool) {
    let (lines, len) = if rows { (height, width) } else { (width, height) };
    let at = |line: usize, i: usize| if rows { line * width + i } else { i * width + line };
    let scale = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        let mut sum = 0.0f32;
        for i in 0..=r.min(len - 1) {
            sum += src[at(line, i)];
        }
        for i in 0..len {
            dst[at(line, i)] = sum * scale;
            if i + r + 1 < len {
                sum += src[at(line, i + r + 1)];
            }
            if i >= r {
                sum -= src[at(line, i - r)];
            }
        }
    }
}


#[cfg(test)]
mod tests {
    /// Each glyph sits right after the one before: no column of a word is
    /// left clear for more than a letter's gap.
    #[test]
    fn draws_words_without_gaps() {
        for text in ["harder", "really", "wrong"] {
            let img = super::render(text, &[], 24.0, 0.0, 2).expect("Segoe UI is installed");
            let (w, h) = (img.width() as usize, img.height() as usize);
            let px = img.as_slice();
            let inked: Vec<bool> = (0..w).map(|x| (0..h).any(|y| px[y * w + x].a > 60)).collect();
            let first = inked.iter().position(|&i| i).unwrap();
            let last = inked.iter().rposition(|&i| i).unwrap();
            let mut gap = 0;
            let mut widest = 0;
            for &i in &inked[first..=last] {
                gap = if i { 0 } else { gap + 1 };
                widest = widest.max(gap);
            }
            assert!(widest <= 4, "{text:?} has a {widest}px gap");
            assert!(last - first < 90, "{text:?} is {}px wide", last - first);
        }
    }

    #[test]
    fn a_cut_word_is_dimmed_and_the_rest_is_not() {
        let text = "one two one";
        let plain = super::render(text, &[], 24.0, 0.0, 2).unwrap();
        let cut = super::render(text, &[4..7], 24.0, 0.0, 2).unwrap();
        let most = |img: &slint::SharedPixelBuffer<slint::Rgba8Pixel>, part: std::ops::Range<u32>| {
            let w = img.width();
            let third = part.start * w / 11..part.end * w / 11;
            img.as_slice().iter().enumerate().filter(|(i, _)| third.contains(&(*i as u32 % w))).map(|(_, p)| p.a).max().unwrap()
        };
        assert_eq!((most(&plain, 0..3), most(&cut, 0..3)), (255, 255));
        assert_eq!((most(&plain, 5..6), most(&cut, 5..6)), (255, (255.0 * super::CUT).round() as u8));
    }

    /// Korean, Japanese and Chinese come from fallback fonts rather than
    /// Segoe UI's empty box, which would draw every letter the same.
    #[test]
    fn draws_korean_japanese_and_chinese() {
        let inked = |text: &str| {
            let img = super::render(text, &[], 24.0, 0.0, 2).expect("fonts are installed");
            img.as_slice().iter().filter(|p| p.a > 60).count()
        };
        // Two different letters ink differently; two empty boxes do not.
        assert_ne!(inked("바"), inked("람"));
        assert_ne!(inked("あ"), inked("ぬ"));
        assert_ne!(inked("一"), inked("龍"));
        assert!(inked("Ah-oh 비로소") > inked("Ah-oh"));
    }
}
/// A very blurred copy of `src`, for the expanded Now playing view to fill
/// its background with. The work is the core's, which the Android app
/// shares (`tonearm_core::backdrop`).
pub fn backdrop(src: &SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
    let n = tonearm_core::backdrop::BASE as u32;
    let out = tonearm_core::backdrop::backdrop(src.as_bytes(), src.width() as usize, src.height() as usize);
    SharedPixelBuffer::clone_from_slice(&out, n, n)
}

/// Darkens a wash picture as the shade over it did (`Wash` in backdrop.slint):
/// black from 22% at the window's top to 44% at its bottom, the picture
/// filling a `canvas_w` by `canvas_h` window, cut to fit. Baked in rather
/// than drawn over it: two layers clipped at a rounded corner each smooth
/// their edge there, and the picture showed through as a bright rim.
pub fn shade(src: &mut SharedPixelBuffer<Rgba8Pixel>, canvas_w: f32, canvas_h: f32) {
    let (w, h) = (src.width() as usize, src.height() as usize);
    if w == 0 || h == 0 || canvas_w <= 0.0 || canvas_h <= 0.0 {
        return;
    }
    // The picture's height as drawn, and how much of it is cut off at the
    // top, filling the window.
    let k = (canvas_w / w as f32).max(canvas_h / h as f32);
    let (drawn, cut) = (h as f32 * k, (h as f32 * k - canvas_h) / 2.0);
    let (top, bottom) = (0x38 as f32 / 255.0, 0x70 as f32 / 255.0);
    let data = src.make_mut_slice();
    for row in 0..h {
        let y = ((row as f32 + 0.5) / h as f32 * drawn - cut) / canvas_h;
        let keep = 1.0 - (top + (bottom - top) * y.clamp(0.0, 1.0));
        for p in &mut data[row * w..(row + 1) * w] {
            p.r = (p.r as f32 * keep).round() as u8;
            p.g = (p.g as f32 * keep).round() as u8;
            p.b = (p.b as f32 * keep).round() as u8;
        }
    }
}

/// `a` and `b`, the same size, mixed: all `a` at `k` 0, all `b` at 1.
pub fn mix(a: &SharedPixelBuffer<Rgba8Pixel>, b: &SharedPixelBuffer<Rgba8Pixel>, k: f32) -> SharedPixelBuffer<Rgba8Pixel> {
    let k = (k.clamp(0.0, 1.0) * 256.0) as u32;
    let bytes: Vec<u8> = a
        .as_bytes()
        .iter()
        .zip(b.as_bytes())
        .map(|(&a, &b)| ((a as u32 * (256 - k) + b as u32 * k + 128) >> 8) as u8)
        .collect();
    SharedPixelBuffer::clone_from_slice(&bytes, b.width(), b.height())
}

/// `base`, a backdrop, flowing like liquid at `t` seconds, ready to show,
/// as the core works it out (`tonearm_core::backdrop`).
pub fn wave(base: &SharedPixelBuffer<Rgba8Pixel>, t: f32) -> SharedPixelBuffer<Rgba8Pixel> {
    let n = tonearm_core::backdrop::SHOWN as u32;
    let out = tonearm_core::backdrop::wave_shown(base.as_bytes(), base.width() as usize, base.height() as usize, t);
    SharedPixelBuffer::clone_from_slice(&out, n, n)
}

/// The mesh of `base`, a backdrop, at `t` seconds: colours and places for
/// the window to draw (`tonearm_core::backdrop::mesh_look`).
pub fn mesh(base: &SharedPixelBuffer<Rgba8Pixel>, t: f32) -> tonearm_core::backdrop::MeshLook {
    tonearm_core::backdrop::mesh_look(base.as_bytes(), base.width() as usize, base.height() as usize, t)
}
