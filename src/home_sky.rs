//! The sky behind Home's top: a photograph for the time of day, with the
//! moon crossing it at night, behind a treeline in the page's own colour. As
//! the page scrolls it sinks behind the trees and goes dark.
//! Still but for the change from one sky to the next, which is worked out
//! here, picture by picture, off the UI thread: daylight rises from the
//! horizon and night comes down from the top.
//!
//! Slint fades no picture, so the fade the page's rows go out in under the
//! top edge is drawn here too, 32 pixels of the sky from solid to clear.

use crate::{on_ui, App, AppWindow, HomeSky};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tonearm_core::daytime::{self, Sky};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// How long one sky takes to become the next.
const CHANGE: Duration = Duration::from_millis(2400);
/// A frame of it.
const FRAME: Duration = Duration::from_micros(16_667);
/// The top fade's height, as the UI draws it.
const FADE: f32 = 32.0;

#[derive(Default)]
struct State {
    /// The sky up, or on its way in, with its pixels.
    sky: Option<(Sky, Pixels)>,
    /// What is drawn now, part way through a change too.
    drawn: Option<Pixels>,
    strip: Strip,
    changing: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    /// Where the top fade was last asked for, to draw it again on a new sky.
    static FADE_AT: Cell<Option<(f32, f32, f32)>> = const { Cell::new(None) };
}

fn file(sky: Sky) -> &'static [u8] {
    match sky {
        Sky::Night => include_bytes!("../assets/sky/night.webp"),
        Sky::Dawn => include_bytes!("../assets/sky/dawn.webp"),
        Sky::Morning => include_bytes!("../assets/sky/morn.webp"),
        Sky::Afternoon => include_bytes!("../assets/sky/aft.webp"),
        Sky::Golden => include_bytes!("../assets/sky/gold.webp"),
        Sky::Dusk => include_bytes!("../assets/sky/dusk.webp"),
    }
}

fn decode(bytes: &[u8]) -> Pixels {
    let picture = image::load_from_memory(bytes).expect("a picture shipped with the app").to_rgba8();
    Pixels::clone_from_slice(picture.as_raw(), picture.width(), picture.height())
}

/// The treeline and the moon, over every sky.
fn over() -> &'static (Pixels, Pixels) {
    static OVER: OnceLock<(Pixels, Pixels)> = OnceLock::new();
    OVER.get_or_init(|| (decode(include_bytes!("../assets/sky/trees.webp")), decode(include_bytes!("../assets/sky/moon.webp"))))
}

pub fn install(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<HomeSky>().on_fade_at(move |row, width, scrolled| {
        if let Some(ui) = weak.upgrade() {
            FADE_AT.set(Some((row, width, scrolled)));
            draw_fade(&ui, row, width, scrolled);
        }
    });
}

impl App {
    /// Shows the sky for `hour`: at once when no one is looking, changing
    /// over the whole sky when Home's top is on screen.
    pub(crate) fn show_sky(self: &Rc<Self>, hour: f32, seen: bool) {
        let next = daytime::sky(hour);
        let global = self.ui.global::<HomeSky>();
        let before = STATE.with_borrow(|s| if s.changing { None } else { Some(s.sky.clone()) });
        // Part way through a change: the next look catches up.
        let Some(before) = before else { return };
        if before.as_ref().is_some_and(|(up, _)| *up == next) {
            if next == Sky::Night {
                global.set_moon(daytime::moon(hour));
            }
            return;
        }
        if next == Sky::Night {
            global.set_moon(daytime::moon(hour));
        }
        STATE.with_borrow_mut(|s| s.changing = true);
        let _ = std::thread::Builder::new().name("sky".into()).spawn(move || {
            let to = decode(file(next));
            over();
            if let (Some((up, from)), true) = (before, seen) {
                let (from_night, to_night) = (up == Sky::Night, next == Sky::Night);
                play(CHANGE, |at| {
                    let frame = blend(&from, &to, at, !to_night);
                    // The moon goes before the daylight reaches it, and comes once it is dark.
                    let moonlight = if from_night { 1.0 - at * 2.2 } else if to_night { at * 2.0 - 1.0 } else { 0.0 }.clamp(0.0, 1.0);
                    move |app: &Rc<App>| app.draw_sky(frame, moonlight)
                });
            }
            on_ui(move |app| {
                app.draw_sky(to.clone(), f32::from(next == Sky::Night));
                STATE.with_borrow_mut(|s| {
                    s.sky = Some((next, to));
                    s.changing = false;
                });
                app.home_arrives();
            });
        });
    }

    fn draw_sky(&self, pixels: Pixels, moonlight: f32) {
        let global = self.ui.global::<HomeSky>();
        if !global.get_ready() {
            let (trees, moon) = over();
            global.set_trees(Image::from_rgba8(trees.clone()));
            global.set_moon_picture(Image::from_rgba8(moon.clone()));
        }
        global.set_moonlight(moonlight);
        global.set_sky(Image::from_rgba8(pixels.clone()));
        global.set_ready(true);
        STATE.with_borrow_mut(|s| s.drawn = Some(pixels));
        if let Some((row, width, scrolled)) = FADE_AT.get() {
            draw_fade(&self.ui, row, width, scrolled);
        }
    }

    pub(crate) fn sky_ready(&self) -> bool {
        self.ui.global::<HomeSky>().get_ready()
    }
}

/// Plays a change `over` a time, off the UI thread: `frame` works out how it
/// is part way (0 to 1) and gives what shows that. Each comes once the one
/// before is on screen, so a slow computer gets fewer rather than a queue.
pub(crate) fn play<S: FnOnce(&Rc<App>) + Send + 'static>(over: Duration, frame: impl Fn(f32) -> S) {
    let start = Instant::now();
    let (shown, wait) = std::sync::mpsc::channel();
    loop {
        let begun = Instant::now();
        let at = start.elapsed().as_secs_f32() / over.as_secs_f32();
        if at >= 1.0 {
            return;
        }
        let show = frame(at);
        let shown = shown.clone();
        on_ui(move |app| {
            show(app);
            let _ = shown.send(());
        });
        if wait.recv_timeout(Duration::from_secs(1)).is_err() {
            return;
        }
        std::thread::sleep(FRAME.saturating_sub(begun.elapsed()));
    }
}

/// `from` part way (`at`, 0 to 1) to `to`, from the horizon `up` or from the
/// top down, softly over the whole height. Mixed as light rather than as
/// the screen's numbers, which would go dull half way, and with a grain
/// finer than one step of colour, so no bands show.
fn blend(from: &Pixels, to: &Pixels, at: f32, up: bool) -> Pixels {
    let (w, h) = (to.width() as usize, to.height() as usize);
    let mut out = Pixels::new(w as u32, h as u32);
    let (a, b) = (from.as_slice(), to.as_slice());
    let workers = 4;
    let rows = h.div_ceil(workers);
    std::thread::scope(|scope| {
        for (part, out) in out.make_mut_slice().chunks_mut(rows * w).enumerate() {
            scope.spawn(move || {
                for (i, line) in out.chunks_mut(w).enumerate() {
                    let y = part * rows + i;
                    let down = (y as f32 + 0.5) / h as f32;
                    let t = share(at, if up { 1.0 - down } else { down });
                    let (a, b) = (&a[y * w..(y + 1) * w], &b[y * w..(y + 1) * w]);
                    if t <= 0.0 || t >= 1.0 {
                        line.copy_from_slice(if t <= 0.0 { a } else { b });
                        continue;
                    }
                    for (x, ((o, a), b)) in line.iter_mut().zip(a).zip(b).enumerate() {
                        let grain = grain(x, y) * (4.0 * t * (1.0 - t)) + 0.5;
                        let mix = |a: u8, b: u8| {
                            let (a, b) = (a as f32, b as f32);
                            ((a * a * (1.0 - t) + b * b * t).sqrt() + grain) as u8
                        };
                        *o = Rgba8Pixel { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: 255 };
                    }
                }
            });
        }
    });
    out
}

/// How far a row is into the change, `reach` (0 to 1) from where it starts.
fn share(at: f32, reach: f32) -> f32 {
    let t = (at * 1.55 - reach * 0.55).clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// An even grain of plus or minus 0.8 that stays where it is.
fn grain(x: usize, y: usize) -> f32 {
    let v = (x as f32 * 0.067_110_56 + y as f32 * 0.005_837_15).fract() * 52.982_918;
    (v.fract() - 0.5) * 1.6
}

/// A picture laid out on the page, for the top fade: read a row of the
/// window's pixels at a time, each of the picture's rows stretched to the
/// window's once and kept, as a scroll reads the same ones over and over.
#[derive(Default)]
struct Laid {
    pixels: Option<Pixels>,
    /// Where its left edge is, its pixels to one of the page's, and the
    /// window's pixels across and to one of the page's.
    across: (f32, f32, usize, f32),
    rows: Vec<Option<Stretched>>,
}

/// One row of a picture, a byte for each of a pixel's four: the colour times
/// how solid it is, and how much of what is behind shows, the same in all four.
struct Stretched {
    colour: Vec<u8>,
    clear: Vec<u8>,
}

/// `a` part way (`t`, 0 to 256) to `b`.
fn between(a: u8, b: u8, t: u16) -> u16 {
    (a as u16 * (256 - t) + b as u16 * t + 128) >> 8
}

/// `v` divided by 255, rounded.
fn by_255(v: u16) -> u16 {
    let v = v + 128;
    (v + (v >> 8)) >> 8
}

impl Laid {
    fn lay(&mut self, pixels: &Pixels, x: f32, scale: f32, wide: usize, window: f32) {
        let same = self.pixels.as_ref().is_some_and(|p| p.as_slice().as_ptr() == pixels.as_slice().as_ptr());
        if same && self.across == (x, scale, wide, window) {
            return;
        }
        *self = Laid { rows: (0..pixels.height()).map(|_| None).collect(), pixels: Some(pixels.clone()), across: (x, scale, wide, window) };
    }

    fn stretch(&mut self, row: usize) {
        let Some(pixels) = self.pixels.as_ref().filter(|_| self.rows[row].is_none()) else { return };
        let (left, scale, wide, window) = self.across;
        let w = pixels.width() as usize;
        let line = &pixels.as_slice()[row * w..(row + 1) * w];
        let mut out = Stretched { colour: vec![0; wide * 4], clear: vec![255; wide * 4] };
        for (i, (colour, clear)) in out.colour.chunks_exact_mut(4).zip(out.clear.chunks_exact_mut(4)).enumerate() {
            let x = ((i as f32 + 0.5) / window - left) * scale - 0.5;
            if x < -0.5 || x > w as f32 - 0.5 {
                continue;
            }
            let x = x.clamp(0.0, w as f32 - 1.0);
            let t = x.fract();
            let (a, b) = (line[x as usize], line[(x as usize + 1).min(w - 1)]);
            let (ka, kb) = ((1.0 - t) * a.a as f32 / 255.0, t * b.a as f32 / 255.0);
            for (o, (a, b)) in colour.iter_mut().zip([(a.r, b.r), (a.g, b.g), (a.b, b.b)]) {
                *o = (a as f32 * ka + b as f32 * kb + 0.5) as u8;
            }
            clear.fill((255.0 * (1.0 - ka - kb) + 0.5) as u8);
        }
        self.rows[row] = Some(out);
    }

    /// Draws it over `line`, the window's row `down` from its top, `shown`
    /// of it (0 to 1).
    fn over(&mut self, line: &mut [u8], down: f32, shown: f32) {
        let y = down * self.across.1 - 0.5;
        let last = self.rows.len() as f32 - 1.0;
        let shown = (shown * 256.0 + 0.5) as u16;
        if shown == 0 || y < -0.5 || y > last + 0.5 {
            return;
        }
        let y = y.clamp(0.0, last);
        let (top, t) = (y as usize, (y.fract() * 256.0 + 0.5) as u16);
        let below = (top + 1).min(self.rows.len() - 1);
        self.stretch(top);
        self.stretch(below);
        let (Some(a), Some(b)) = (&self.rows[top], &self.rows[below]) else { return };
        let colours = a.colour.iter().zip(&b.colour);
        let clears = a.clear.iter().zip(&b.clear);
        for (o, ((ca, cb), (ka, kb))) in line.iter_mut().zip(colours.zip(clears)) {
            let behind = 255 - ((255 - between(*ka, *kb, t)) * shown >> 8);
            *o = ((between(*ca, *cb, t) * shown >> 8) + by_255(*o as u16 * behind)).min(255) as u8;
        }
    }
}

/// The top fade's layers, from the back.
#[derive(Default)]
struct Strip {
    sky: Laid,
    moon: Laid,
    trees: Laid,
}

/// Draws the top fade: the sky as it is `row` down from its top, on a page
/// `scrolled` that far. Every step of a scroll asks for it, on the window's
/// thread, so it is made in whole rows of whole numbers.
fn draw_fade(ui: &AppWindow, row: f32, width: f32, scrolled: f32) {
    let global = ui.global::<HomeSky>();
    let island = ui.global::<crate::Theme>().get_island();
    let scale = ui.window().scale_factor();
    let (w, h) = ((width * scale).round().max(1.0) as usize, (FADE * scale).round() as usize);
    // Laid out as the UI's HomeSkyView has them.
    let zoom = global.invoke_zoom(width);
    let foot = global.get_foot();
    let (behind, light) = (global.invoke_behind(scrolled), global.invoke_light(scrolled));
    let across = global.get_units() * zoom;
    let (trees, moon) = over();
    let moon_scale = moon.width() as f32 / global.get_moon_size();
    let moonlight = global.get_moonlight() * light;
    let mut out = Pixels::new(w as u32, h as u32);
    STATE.with_borrow_mut(|state| {
        let State { drawn, strip, .. } = state;
        let sky_scale = drawn.as_ref().map_or(1.0, |sky| sky.width() as f32 / across);
        if let Some(sky) = drawn {
            strip.sky.lay(sky, 0.0, sky_scale, w, scale);
        }
        strip.moon.lay(moon, global.invoke_moon_x(width), moon_scale, w, scale);
        strip.trees.lay(trees, 0.0, trees.width() as f32 / across, w, scale);
        let sky_top = foot - strip.sky.rows.len() as f32 / sky_scale + behind;
        let moon_top = global.invoke_moon_y() + behind;
        let trees_top = foot - global.get_trees_up() * zoom;
        let mut line = vec![0u8; w * 4];
        for (j, out) in out.make_mut_slice().chunks_mut(w).enumerate() {
            let y = row + (j as f32 + 0.5) / scale;
            line.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&[island.red(), island.green(), island.blue(), 255]));
            if y < foot {
                strip.sky.over(&mut line, y - sky_top, light);
                strip.moon.over(&mut line, y - moon_top, moonlight);
                strip.trees.over(&mut line, y - trees_top, 1.0);
            }
            let a = ((1.0 - j as f32 / h as f32) * 255.0) as u8;
            for (o, c) in out.iter_mut().zip(line.chunks_exact(4)) {
                *o = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a };
            }
        }
    });
    global.set_fade(Image::from_rgba8(out));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(v: u8) -> Pixels {
        let mut p = Pixels::new(8, 100);
        p.make_mut_slice().fill(Rgba8Pixel { r: v, g: v, b: v, a: 255 });
        p
    }

    /// Its colour and how solid it is at a place, worked out by itself.
    fn plainly(p: &Pixels, x: f32, y: f32) -> [f32; 4] {
        let (w, h) = (p.width() as f32, p.height() as f32);
        if x < -0.5 || y < -0.5 || x > w - 0.5 || y > h - 0.5 {
            return [0.0; 4];
        }
        let (x, y) = (x.clamp(0.0, w - 1.0), y.clamp(0.0, h - 1.0));
        let mut out = [0.0; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let k = (if dx == 0 { 1.0 - x.fract() } else { x.fract() }) * if dy == 0 { 1.0 - y.fract() } else { y.fract() };
            let q = p.as_slice()[(y as usize + dy).min(h as usize - 1) * w as usize + (x as usize + dx).min(w as usize - 1)];
            let a = k * q.a as f32 / 255.0;
            for (o, v) in out.iter_mut().zip([q.r as f32 * a, q.g as f32 * a, q.b as f32 * a, a]) {
                *o += v;
            }
        }
        out
    }

    #[test]
    fn a_row_of_the_fade_is_the_picture_there() {
        for (picture, left, scale, wide, window) in [
            (decode(file(Sky::Golden)), 0.0, 1.11, 1945, 1.0),
            (over().0.clone(), 0.0, 1.85, 1945, 1.0),
            (over().1.clone(), 1300.0, 320.0 / 120.0, 2400, 1.25),
        ] {
            let mut laid = Laid::default();
            laid.lay(&picture, left, scale, wide, window);
            for (down, shown) in [(3.0, 1.0), (60.3, 0.7), (100.5, 0.31)] {
                let mut line = [19u8, 19, 22, 255].repeat(wide);
                laid.over(&mut line, down, shown);
                for (i, got) in line.chunks_exact(4).enumerate() {
                    let p = plainly(&picture, ((i as f32 + 0.5) / window - left) * scale - 0.5, down * scale - 0.5);
                    for (c, page) in [19.0, 19.0, 22.0].into_iter().enumerate() {
                        let want = p[c] * shown + page * (1.0 - p[3] * shown);
                        assert!((got[c] as f32 - want).abs() <= 3.0, "pixel {i} colour {c} at {down}: {} for {want}", got[c]);
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_starts_and_ends_exactly_on_its_skies() {
        let (night, day) = (plain(30), plain(120));
        assert_eq!(blend(&night, &day, 0.0, true).as_slice(), night.as_slice());
        assert_eq!(blend(&night, &day, 1.0, true).as_slice(), day.as_slice());
    }

    #[test]
    fn daylight_rises_and_night_comes_down() {
        let row = |p: &Pixels, y: usize| p.as_slice()[y * 8].r as i32;
        let dawn = blend(&plain(30), &plain(120), 0.4, true);
        assert!(row(&dawn, 95) > row(&dawn, 5) + 20);
        let night = blend(&plain(120), &plain(30), 0.4, false);
        assert!(row(&night, 5) < row(&night, 95) - 20);
        // Only ever one way down the sky: no bands.
        assert!((1..100).all(|y| row(&dawn, y) >= row(&dawn, y - 1) - 2));
    }

    #[test]
    fn the_pictures_ship_and_fit_each_other() {
        let sizes: Vec<_> = [Sky::Night, Sky::Dawn, Sky::Morning, Sky::Afternoon, Sky::Golden, Sky::Dusk]
            .map(|sky| decode(file(sky)))
            .iter()
            .map(|p| (p.width(), p.height()))
            .collect();
        assert!(sizes.iter().all(|s| *s == sizes[0]));
    }
}
