//! Flowing's fades in Now playing: the cover's foot going into the wash
//! behind it, and what scrolls under the heading going the same way. Slint
//! has no alpha mask, so this draws each fade as one picture of just the wash
//! where it sits, solid at one end and clear at the other, from every frame
//! of the wash as it is made. Strips of the
//! wash at rising strengths did it before, but each copied the whole wash
//! to the graphics card, so they took only every fourth frame and lagged
//! behind the wash beside them.

use crate::{AppWindow, CoverFade};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;

/// How many fades there are, each with a picture of its own in `CoverFade`.
pub const SLOTS: usize = 3;

/// Where a fade sits, in the window's logical pixels, and how strongly it
/// shows. `solid`: how much of its top is solid, for one that clears towards
/// its foot, or 0 for one solid at the foot.
#[derive(Clone, Copy, PartialEq)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    solid: f32,
    strength: f32,
}

/// A fade to draw: its spot, and the window it is on.
#[derive(Clone, Copy, PartialEq)]
pub struct Place {
    spot: Spot,
    scale: f32,
    canvas: (f32, f32),
}

thread_local! {
    static SPOTS: RefCell<[Option<Spot>; SLOTS]> = const { RefCell::new([None; SLOTS]) };
    /// The wash's latest frame, to draw a fade that moves between frames.
    static FRAME: RefCell<Option<SharedPixelBuffer<Rgba8Pixel>>> = const { RefCell::new(None) };
}

pub fn install(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<CoverFade>().on_place(move |slot, x, y, w, h, solid, strength| {
        let Some(ui) = weak.upgrade() else { return };
        let slot = slot.clamp(0, SLOTS as i32 - 1) as usize;
        let spot = Spot { x, y, w, h, solid, strength };
        let changed = SPOTS.with(|s| {
            let mut s = s.borrow_mut();
            let changed = s[slot] != Some(spot);
            s[slot] = Some(spot);
            changed
        });
        if changed {
            FRAME.with(|f| {
                if let (Some(frame), Some(place)) = (f.borrow().as_ref(), place(&ui, slot)) {
                    set(&ui, slot, picture(&place, frame));
                }
            });
        }
    });
}

/// The fades showing now, for the next frame of the wash to be cut to.
pub fn places(ui: &AppWindow) -> [Option<Place>; SLOTS] {
    // Slot 1 is Now playing's, which leaves its place and strength behind.
    [place(ui, 0), place(ui, 1).filter(|_| ui.get_now_playing_expanded()), place(ui, 2)]
}

/// A new frame of the wash, with the fades `made` from it. One that has
/// moved since is drawn again where it is now.
pub fn show(ui: &AppWindow, frame: &SharedPixelBuffer<Rgba8Pixel>, made: [Option<(Place, SharedPixelBuffer<Rgba8Pixel>)>; SLOTS]) {
    FRAME.with(|f| *f.borrow_mut() = Some(frame.clone()));
    for (slot, (now, made)) in places(ui).into_iter().zip(made).enumerate() {
        let Some(now) = now else { continue };
        let picture = match made {
            Some((place, picture)) if place == now => picture,
            _ => picture(&now, frame),
        };
        set(ui, slot, picture);
    }
}

/// The wash has gone (no song, or Best performance).
pub fn clear() {
    FRAME.with(|f| *f.borrow_mut() = None);
}

/// Where fade `slot` is to be drawn, or None when it doesn't show.
fn place(ui: &AppWindow, slot: usize) -> Option<Place> {
    let spot = SPOTS.with(|s| s.borrow()[slot])?;
    let scale = ui.window().scale_factor();
    let window = ui.window().size().to_logical(scale);
    let canvas = (window.width, window.height);
    // (A fade taken off the window leaves its last place behind, at the
    // strength it had.)
    let shows = spot.strength > 0.0 && spot.w >= 1.0 && spot.h >= 1.0 && canvas.0 >= 1.0 && canvas.1 >= 1.0;
    shows.then_some(Place { spot, scale, canvas })
}

/// The fade at `place`, cut from `frame`, a frame of the wash.
pub fn picture(place: &Place, frame: &SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
    let Place { spot, scale, canvas: (cw, ch) } = *place;
    let (fw, fh) = (frame.width() as f32, frame.height() as f32);
    // The wash covers the window, as `Wash` lays it: scaled to fill both
    // ways, centred, the rest cut off.
    let k = (cw / fw).max(ch / fh);
    let (ox, oy) = ((fw * k - cw) / 2.0, (fh * k - ch) / 2.0);
    let (w, h) = ((spot.w * scale).round().max(1.0) as u32, (spot.h * scale).round().max(1.0) as u32);
    let src = frame.as_slice();
    let stride = frame.width() as usize;
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let data = out.make_mut_slice();
    // Where each column falls in the frame, worked out once.
    let columns: Vec<(usize, usize, f32)> = (0..w)
        .map(|i| {
            let x = spot.x + (i as f32 + 0.5) / scale;
            let sx = ((x + ox) / k - 0.5).clamp(0.0, fw - 1.0);
            let x0 = sx.floor() as usize;
            (x0, (x0 + 1).min(stride - 1), sx - x0 as f32)
        })
        .collect();
    let rows = frame.height() as usize;
    for j in 0..h {
        let y = spot.y + (j as f32 + 0.5) / scale;
        let sy = ((y + oy) / k - 0.5).clamp(0.0, fh - 1.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(rows - 1);
        let ty = sy - y0 as f32;
        // Eased at both ends, so it neither starts nor lands on an edge.
        let t = if spot.solid > 0.0 {
            1.0 - ((y - spot.y - spot.solid) / (spot.h - spot.solid).max(1.0)).clamp(0.0, 1.0)
        } else {
            (j as f32 + 1.0) / h as f32
        };
        let alpha = (spot.strength * t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0);
        let a = (alpha * 255.0).round() as u8;
        let (top, bottom) = (&src[y0 * stride..(y0 + 1) * stride], &src[y1 * stride..(y1 + 1) * stride]);
        let line = &mut data[(j * w) as usize..((j + 1) * w) as usize];
        for (p, &(x0, x1, tx)) in line.iter_mut().zip(&columns) {
            let mix = |c: fn(&Rgba8Pixel) -> u8| {
                let up = c(&top[x0]) as f32 * (1.0 - tx) + c(&top[x1]) as f32 * tx;
                let down = c(&bottom[x0]) as f32 * (1.0 - tx) + c(&bottom[x1]) as f32 * tx;
                (up * (1.0 - ty) + down * ty).round() as u8
            };
            *p = Rgba8Pixel { r: mix(|p| p.r), g: mix(|p| p.g), b: mix(|p| p.b), a };
        }
    }
    out
}

fn set(ui: &AppWindow, slot: usize, picture: SharedPixelBuffer<Rgba8Pixel>) {
    let fade = ui.global::<CoverFade>();
    let image = Image::from_rgba8(picture);
    match slot {
        0 => fade.set_a(image),
        1 => fade.set_b(image),
        _ => fade.set_c(image),
    }
}
