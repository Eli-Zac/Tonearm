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

/// A picture laid out on the page, to read its colour at a place there.
struct Laid<'a> {
    pixels: &'a Pixels,
    x: f32,
    y: f32,
    /// Its pixels to one of the page's.
    scale: f32,
}

impl Laid<'_> {
    /// Red, green, blue and how solid (0 to 1), smoothed between pixels.
    fn at(&self, x: f32, y: f32) -> [f32; 4] {
        let (w, h) = (self.pixels.width() as f32, self.pixels.height() as f32);
        let (x, y) = ((x - self.x) * self.scale - 0.5, (y - self.y) * self.scale - 0.5);
        if x < -0.5 || y < -0.5 || x > w - 0.5 || y > h - 0.5 {
            return [0.0; 4];
        }
        let (x, y) = (x.clamp(0.0, w - 1.0), y.clamp(0.0, h - 1.0));
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let data = self.pixels.as_slice();
        let mut out = [0.0; 4];
        for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let (px, py) = ((x0 + dx).min(w as usize - 1), (y0 + dy).min(h as usize - 1));
            let p = data[py * w as usize + px];
            for (o, v) in out.iter_mut().zip([p.r as f32, p.g as f32, p.b as f32, p.a as f32 / 255.0]) {
                *o += v * k;
            }
        }
        out
    }
}

/// Draws the top fade: the sky as it is `row` down from its top, on a page
/// `scrolled` that far.
fn draw_fade(ui: &AppWindow, row: f32, width: f32, scrolled: f32) {
    let global = ui.global::<HomeSky>();
    let island = ui.global::<crate::Theme>().get_island();
    let page = [island.red() as f32, island.green() as f32, island.blue() as f32];
    let scale = ui.window().scale_factor();
    let (w, h) = ((width * scale).round().max(1.0) as u32, (FADE * scale).round() as u32);
    // Laid out as the UI's HomeSkyView has them.
    let zoom = global.invoke_zoom(width);
    let foot = global.get_foot();
    let (behind, light) = (global.invoke_behind(scrolled), global.invoke_light(scrolled));
    let (trees, moon) = over();
    let size = global.get_moon_size();
    let mut out = Pixels::new(w, h);
    STATE.with_borrow(|state| {
        let sky = state.drawn.as_ref().map(|pixels| {
            let scale = pixels.width() as f32 / (global.get_units() * zoom);
            Laid { pixels, x: 0.0, y: foot - pixels.height() as f32 / scale + behind, scale }
        });
        let trees = Laid {
            pixels: trees,
            x: 0.0,
            y: foot - global.get_trees_up() * zoom,
            scale: trees.width() as f32 / (global.get_units() * zoom),
        };
        let moon = Laid { pixels: moon, x: global.invoke_moon_x(width), y: global.invoke_moon_y() + behind, scale: moon.width() as f32 / size };
        let moonlight = global.get_moonlight() * light;
        let layers = [(sky.as_ref(), light), (Some(&moon).filter(|_| moonlight > 0.0), moonlight), (Some(&trees), 1.0)];
        for (j, line) in out.make_mut_slice().chunks_mut(w as usize).enumerate() {
            let y = row + (j as f32 + 0.5) / scale;
            let alpha = ((1.0 - j as f32 / h as f32) * 255.0) as u8;
            for (i, out) in line.iter_mut().enumerate() {
                let mut c = page;
                if y < foot {
                    for (layer, shown) in layers.iter().filter_map(|(l, s)| Some((l.as_ref()?, s))) {
                        let p = layer.at((i as f32 + 0.5) / scale, y);
                        for (c, p3) in c.iter_mut().zip(p) {
                            *c += (p3 - *c) * p[3] * shown;
                        }
                    }
                }
                *out = Rgba8Pixel { r: c[0].round() as u8, g: c[1].round() as u8, b: c[2].round() as u8, a: alpha };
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
