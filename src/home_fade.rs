//! Home's top fade over its picture. The shelves fade out into the
//! background as they scroll under the island's top edge; over the picture
//! that background is the picture, darkened as `HomeGlows` darkens it.
//! Slint fades no picture, and strips of it laid over each other made
//! scrolling lag, so this draws the 32 pixels of it at the edge, solid at
//! the top and clear at the bottom, as one small image.

use crate::{AppWindow, HomeBackdrop, Theme};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;

/// The fade's height, as the UI draws it.
const FADE: f32 = 32.0;

/// How much of the picture's height, at its bottom, HomeGlows fades into
/// the page colour over it.
const BOTTOM_FADE: f32 = 0.45;

/// The page colour, `Theme.island`: #131316.
const ISLAND: (f32, f32, f32) = (19.0, 19.0, 22.0);

/// The brightest Home's picture gets, as luma out of 255, before its
/// darkening: white text and the grey of "Show all" stay readable on it.
const BRIGHTEST: f32 = 105.0;

#[derive(Default)]
struct Source {
    /// The picture these pixels are of, to know when it changes.
    image: Option<Image>,
    pixels: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

thread_local! {
    static SOURCE: RefCell<Source> = RefCell::new(Source::default());
    /// Where the fade was last asked for, to draw it again over a new
    /// picture.
    static LAST: std::cell::Cell<Option<(f32, f32)>> = const { std::cell::Cell::new(None) };
}

pub fn install(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<HomeBackdrop>().on_fade_at(move |row, width| {
        if let Some(ui) = weak.upgrade() {
            LAST.with(|l| l.set(Some((row, width))));
            draw(&ui, row, width);
        }
    });
}

/// The picture changed: the fade, if one shows, is drawn again of it.
pub fn redraw(ui: &AppWindow) {
    if let Some((row, width)) = LAST.with(|l| l.get()) {
        draw(ui, row, width);
    }
}

/// Home's picture made smooth for showing: YouTube Music sends a small,
/// heavily compressed JPEG of blurred art, and stretched across the page
/// and darkened its compression shows as blocks and bands. Blurred (three
/// box passes each way, close to a Gaussian), then a faint grain, the same
/// on each channel so it adds no colour, which hides what banding the
/// screen's 256 steps would still show in its dark gradients.
pub fn smooth(mut pixels: SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    if w < 2 || h < 2 {
        return pixels;
    }
    let radius = (w / 160).max(2);
    let data = pixels.make_mut_slice();
    let mut channel = vec![0f32; w * h];
    let mut scratch = vec![0f32; w * h];
    for c in 0..3 {
        for (i, p) in data.iter().enumerate() {
            channel[i] = [p.r, p.g, p.b][c] as f32;
        }
        for _ in 0..3 {
            box_pass(&channel, &mut scratch, w, h, radius, true);
            box_pass(&scratch, &mut channel, w, h, radius, false);
        }
        for (i, p) in data.iter_mut().enumerate() {
            let v = channel[i].round().clamp(0.0, 255.0) as u8;
            match c {
                0 => p.r = v,
                1 => p.g = v,
                _ => p.b = v,
            }
        }
    }
    // A bright picture (Party's orange, say) is toned down until white text
    // reads on it: no pixel brighter than `BRIGHTEST`, its colour kept by
    // scaling all three channels alike. Dark pictures are left as they are.
    for p in data.iter_mut() {
        let luma = 0.2126 * p.r as f32 + 0.7152 * p.g as f32 + 0.0722 * p.b as f32;
        if luma > BRIGHTEST {
            let k = BRIGHTEST / luma;
            p.r = (p.r as f32 * k).round() as u8;
            p.g = (p.g as f32 * k).round() as u8;
            p.b = (p.b as f32 * k).round() as u8;
        }
    }
    // The darkening baked in, rather than a dark layer over the picture:
    // the two clipped at the island's rounded corners each smoothed their
    // edge there, and the picture showed through as a bright rim. Laid
    // out as HomeGlows has it (the picture filling the width, cut an
    // eighth top and bottom to its 0.8 of a height), row by row.
    let (ir, ig, ib) = ISLAND;
    for row in 0..h {
        let shown = (row as f32 + 0.5) / h as f32 * 1.25 - 0.125;
        let dark = darkening(shown.max(0.0));
        for p in &mut data[row * w..(row + 1) * w] {
            p.r = (p.r as f32 * (1.0 - dark) + ir * dark).round() as u8;
            p.g = (p.g as f32 * (1.0 - dark) + ig * dark).round() as u8;
            p.b = (p.b as f32 * (1.0 - dark) + ib * dark).round() as u8;
        }
    }
    let mut seed: u32 = 0x9e37_79b9;
    for p in data.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        // -2 to +2.
        let n = (seed % 5) as i16 - 2;
        let add = |v: u8| (v as i16 + n).clamp(0, 255) as u8;
        p.r = add(p.r);
        p.g = add(p.g);
        p.b = add(p.b);
    }
    pixels
}

/// One box blur pass `radius` either side, along rows or down columns,
/// the edges held.
fn box_pass(from: &[f32], to: &mut [f32], w: usize, h: usize, radius: usize, rows: bool) {
    let (lines, len) = if rows { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| if rows { line * w + i } else { i * w + line };
    let span = (2 * radius + 1) as f32;
    for line in 0..lines {
        let get = |i: isize| from[at(line, i.clamp(0, len as isize - 1) as usize)];
        let mut sum: f32 = (-(radius as isize)..=radius as isize).map(get).sum();
        for i in 0..len {
            to[at(line, i)] = sum / span;
            sum += get(i as isize + radius as isize + 1) - get(i as isize - radius as isize);
        }
    }
}

/// The darkening over the picture, as `HomeGlows` has it: the page colour
/// at this alpha, `at` from its top (0) to its bottom (1).
fn darkening(at: f32) -> f32 {
    let stops = [(0.0, 0.15), (0.48, 0.4), (0.98, 1.0)];
    if at <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let ((a, va), (b, vb)) = (pair[0], pair[1]);
        if at <= b {
            return va + (vb - va) * (at - a) / (b - a);
        }
    }
    1.0
}

fn draw(ui: &AppWindow, row: f32, width: f32) {
    let backdrop = ui.global::<HomeBackdrop>();
    let front = if backdrop.get_b_front() { backdrop.get_b() } else { backdrop.get_a() };
    let island = ui.global::<Theme>().get_island();
    let (ir, ig, ib) = (island.red() as f32, island.green() as f32, island.blue() as f32);
    let scale = ui.window().scale_factor();
    let (w, h) = ((width * scale).round().max(1.0) as u32, (FADE * scale).round().max(1.0) as u32);
    // As HomeGlows lays it out: this tall, the picture covering it.
    let tall = (width * 844.0 / 1500.0 * 0.8).min(440.0);
    SOURCE.with(|source| {
        let mut source = source.borrow_mut();
        if source.image.as_ref() != Some(&front) {
            source.pixels = front.to_rgba8();
            source.image = Some(front.clone());
        }
        let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        let pixels = source.pixels.as_ref();
        // The picture's cover fit: scaled to fill the width and height,
        // centred, the rest cut off.
        let fit = pixels.map(|p| {
            let (pw, ph) = (p.width() as f32, p.height() as f32);
            let k = (width / pw).max(tall / ph);
            (k, (pw * k - width) / 2.0, (ph * k - tall) / 2.0)
        });
        let data = out.make_mut_slice();
        for j in 0..h {
            let y = row + j as f32 / scale;
            let alpha = 1.0 - j as f32 / h as f32;
            for i in 0..w {
                let x = i as f32 / scale;
                let (mut r, mut g, mut b) = (ir, ig, ib);
                // The picture comes darkened already (see `smooth`).
                if let (Some(p), Some((k, ox, oy))) = (pixels, fit) {
                    if y >= 0.0 && y < tall {
                        let sx = (((x + ox) / k) as u32).min(p.width() - 1);
                        let sy = (((y + oy) / k) as u32).min(p.height() - 1);
                        let px = p.as_slice()[(sy * p.width() + sx) as usize];
                        (r, g, b) = (px.r as f32, px.g as f32, px.b as f32);
                        // HomeGlows' fade over its last part, into the page
                        // colour, as the UI draws it.
                        let fade = tall * BOTTOM_FADE;
                        let a = ((y - (tall - fade)) / fade).clamp(0.0, 1.0);
                        r = r * (1.0 - a) + ir * a;
                        g = g * (1.0 - a) + ig * a;
                        b = b * (1.0 - a) + ib * a;
                    }
                }
                data[(j * w + i) as usize] = Rgba8Pixel { r: r as u8, g: g as u8, b: b as u8, a: (alpha * 255.0) as u8 };
            }
        }
        backdrop.set_fade(Image::from_rgba8(out));
    });
}
