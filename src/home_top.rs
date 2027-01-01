//! Home's top: the greeting, what to carry on with and Quick access's
//! shortcuts, over the sky (`home_sky`). It is the page's first row, held
//! in place as a mood is picked, and drawn from the `HomeTop` global rather
//! than the page, so it is there before anything has loaded.

use super::*;
use crate::{blur, home_sky, HelloFrame, HomeTop, Opening};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tonearm_core::{daytime, hello, opening};

/// The row kind of Home's top: `style` is its rows of shortcuts.
pub(crate) const TOP: i32 = 22;

/// As many shortcuts as two rows hold on a wide page.
const TILES: usize = 8;
/// How often the clock is looked at.
const LOOK: Duration = Duration::from_secs(30);
/// The name last greeted, for a start before the account has answered.
const NAME: &str = "greeted-as";

/// Home's top, as it is now.
#[derive(Default)]
pub(crate) struct State {
    tiles: Vec<Item>,
    model: Rc<VecModel<ItemData>>,
    generation: u64,
    /// The last greeting asked for.
    said: String,
    /// The one showing, or on its way in, and the one to follow it.
    greeting: Option<Greeting>,
    next: Option<Greeting>,
    /// One is on its way in.
    changing: bool,
    timer: slint::Timer,
}

/// A greeting with the name, and without for one too long for the page.
#[derive(Clone)]
struct Greeting {
    named: Arc<Words>,
    plain: Arc<Words>,
}

impl Greeting {
    fn show(&self, global: &HomeTop) {
        global.set_hello(self.named.text.as_str().into());
        global.set_hello_plain(self.plain.text.as_str().into());
    }
}

/// A greeting, drawn at each of `hello::blurs`.
struct Words {
    text: String,
    width: usize,
    height: usize,
    /// The clear room around the letters.
    margin: usize,
    /// Its pixels to one of the page's.
    scale: f32,
    pictures: [Vec<u8>; hello::BLURS],
}

impl Words {
    fn draw(text: String, px: f32, scale: f32) -> Option<Words> {
        let blurs = hello::blurs(px);
        let margin = (blurs[hello::BLURS - 1] * 3.0).ceil() as u32 + 1;
        let letters = blur::letters(&text, &[], px, margin)?;
        let pictures = blurs.map(|blur| letters.blurred(blur));
        Some(Words { text, width: letters.width, height: letters.height, margin: margin as usize, scale, pictures })
    }

    /// How wide the letters are.
    fn wide(&self) -> usize {
        self.width - self.margin * 2
    }

    /// This greeting coming in, `at` of the way, in the place of `before`.
    fn frame(&self, before: Option<&Words>, at: f32) -> SharedPixelBuffer<Rgba8Pixel> {
        // One drawn for another screen's scale has no place in this one's picture.
        let before = before.filter(|b| b.height == self.height && b.margin == self.margin);
        let width = self.width.max(before.map_or(0, |b| b.width));
        let wide = (width - self.margin * 2).max(1) as f32;
        let looks: Vec<_> = (0..width)
            .map(|x| hello::look(at, ((x as f32 - self.margin as f32) / wide).clamp(0.0, 1.0), before.is_none()))
            .collect();
        let mut alpha = vec![0f32; width * self.height];
        for (words, coming) in before.map(|b| (b, false)).into_iter().chain([(self, true)]) {
            for (n, picture) in words.pictures.iter().enumerate() {
                let shares: Vec<f32> = looks[..words.width].iter().map(|(old, new)| if coming { new[n] } else { old[n] }).collect();
                if shares.iter().all(|s| *s <= 0.0) {
                    continue;
                }
                for (out, line) in alpha.chunks_mut(width).zip(picture.chunks(words.width)) {
                    for ((out, a), share) in out.iter_mut().zip(line).zip(&shares) {
                        *out += *a as f32 * share;
                    }
                }
            }
        }
        let mut out = SharedPixelBuffer::new(width as u32, self.height as u32);
        for (out, a) in out.make_mut_slice().iter_mut().zip(&alpha) {
            *out = Rgba8Pixel { r: 255, g: 255, b: 255, a: a.round().min(255.0) as u8 };
        }
        out
    }
}

/// The hour now, with its minutes as a fraction. TONEARM_TEST_HOUR=20.6 has
/// the app start then, to see a sky change.
fn hour() -> f32 {
    thread_local!(static STARTED: Option<(f32, Instant)> =
        std::env::var("TONEARM_TEST_HOUR").ok()?.parse().ok().map(|h| (h, Instant::now())));
    use chrono::Timelike;
    let now = chrono::Local::now();
    STARTED.with(|s| match s {
        Some((from, at)) => (from + at.elapsed().as_secs_f32() / 3600.0) % 24.0,
        None => now.num_seconds_from_midnight() as f32 / 3600.0,
    })
}

/// "3:50 left" of a song `position` in, from the clocks the player shows.
fn left(position: &str, duration: &str) -> String {
    let seconds = |clock: &str| clock.split(':').try_fold(0u32, |sum, part| Some(sum * 60 + part.parse::<u32>().ok()?));
    match (seconds(position), seconds(duration)) {
        (Some(at), Some(whole)) if whole > at => format!("{} left", tonearm_core::words::clock_seconds((whole - at) as f32)),
        _ => String::new(),
    }
}

/// Before the window is up: how Home comes in.
pub(crate) fn opening(ui: &AppWindow) {
    let global = ui.global::<Opening>();
    global.set_whole(opening::WHOLE as f32);
    // The same pace in any window: a large one's shares.
    global.on_come(|now, across, down| opening::come(now, across / 1600.0, down / 900.0));
}

/// Home is just there, all of it, as anyone does something.
pub(crate) fn opened(ui: &AppWindow) {
    ui.global::<Opening>().set_over(true);
}

impl App {
    /// Once the window is up: the sky and the greeting, then the clock.
    pub(crate) fn home_top_begin(self: &Rc<Self>) {
        let global = self.ui.global::<HomeTop>();
        global.on_left(|position, duration| left(&position, &duration).into());
        global.set_tiles(ModelRc::from(self.home_top.borrow().model.clone()));
        let weak = Rc::downgrade(self);
        global.on_tile_open(move |i| {
            let Some(app) = weak.upgrade() else { return };
            let Some(item) = app.home_tile(i as usize) else { return };
            app.open_item(item);
        });
        let weak = Rc::downgrade(self);
        global.on_tile_play(move |i| {
            let Some(app) = weak.upgrade() else { return };
            let Some(item) = app.home_tile(i as usize) else { return };
            app.play_shortcut(item);
        });
        self.look_at_clock();
        let ui = self.ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(opening::PATIENCE.into()), move || {
            if let Some(ui) = ui.upgrade().filter(|ui| !ui.global::<HomeTop>().get_here()) {
                opened(&ui);
            }
        });
        let weak = Rc::downgrade(self);
        self.home_top.borrow().timer.start(TimerMode::Repeated, LOOK, move || {
            if let Some(app) = weak.upgrade() {
                app.look_at_clock();
            }
        });
    }

    pub(crate) fn look_at_clock(self: &Rc<Self>) {
        let hour = hour();
        self.show_sky(hour, self.home_top_seen());
        self.greet(hour);
    }

    /// Whether Home's top is on screen for someone to see it change.
    fn home_top_seen(&self) -> bool {
        self.ui.get_nav() == 0
            && self.ui.get_header().kind == 0
            && !self.ui.get_np_expanded()
            && !self.hidden.get()
            && !self.out_of_sight.get()
            && self.ui.get_ro_scroll() > -self.ui.global::<HomeSky>().get_foot()
    }

    /// Greets you for the hour, once the words are drawn at each blur they
    /// come in through (`tonearm_core::hello`).
    fn greet(self: &Rc<Self>, hour: f32) {
        let name = self.ui.get_you_name();
        // TONEARM_TEST_NAME greets someone else, to see a long name.
        let name = if let Ok(name) = std::env::var("TONEARM_TEST_NAME") {
            name
        } else if name.is_empty() && self.client.signed_in() {
            store::load(NAME).unwrap_or_default()
        } else {
            if store::load(NAME).unwrap_or_default() != name.as_str() {
                store::save_soon(NAME, &name);
            }
            name.to_string()
        };
        let says = daytime::greeting(hour, &name);
        if self.home_top.borrow().said == says {
            return;
        }
        self.home_top.borrow_mut().said = says.clone();
        let global = self.ui.global::<HomeTop>();
        global.set_hello_longest(daytime::longest(&name).into());
        global.set_hello_plain_longest(daytime::longest("").into());
        let plain = daytime::greeting(hour, "");
        let scale = self.ui.window().scale_factor();
        let px = global.get_hello_size() * scale;
        std::thread::spawn(move || {
            let (Some(named), Some(plain)) = (Words::draw(says, px, scale), Words::draw(plain, px, scale)) else { return };
            let greeting = Greeting { named: Arc::new(named), plain: Arc::new(plain) };
            on_ui(move |app| {
                app.home_top.borrow_mut().next = Some(greeting);
                app.home_arrives();
                app.greet_next();
            });
        });
    }

    /// Brings the next greeting in: at once when no one is looking.
    fn greet_next(self: &Rc<Self>) {
        let global = self.ui.global::<HomeTop>();
        if !global.get_here() || self.home_top.borrow().changing {
            return;
        }
        let (before, next) = {
            let mut top = self.home_top.borrow_mut();
            let Some(next) = top.next.take() else { return };
            (top.greeting.replace(next.clone()), next)
        };
        if before.is_some() && !self.home_top_seen() {
            next.show(&global);
            return;
        }
        self.home_top.borrow_mut().changing = true;
        // As the page has room for.
        let pick = |greeting: Greeting| if global.get_hello_named() { greeting.named } else { greeting.plain };
        let (words, before) = (pick(next.clone()), before.map(pick));
        std::thread::spawn(move || {
            home_sky::play(Duration::from_millis(hello::TIME.into()), |at| {
                let frame = words.frame(before.as_deref(), at);
                let (words, next) = (words.clone(), next.clone());
                move |app: &Rc<App>| {
                    let global = app.ui.global::<HomeTop>();
                    global.set_hello_frame(HelloFrame {
                        width: frame.width() as f32 / words.scale,
                        height: frame.height() as f32 / words.scale,
                        pad: words.margin as f32 / words.scale,
                        words: words.wide() as f32 / words.scale,
                        text: words.text.as_str().into(),
                        picture: Image::from_rgba8(frame),
                    });
                    next.show(&global);
                }
            });
            on_ui(move |app| {
                let global = app.ui.global::<HomeTop>();
                global.set_hello_frame(HelloFrame::default());
                next.show(&global);
                app.home_top.borrow_mut().changing = false;
                app.greet_next();
            });
        });
    }

    /// Lets Home's top come in, the first time, once it has all it shows.
    pub(crate) fn home_arrives(self: &Rc<Self>) {
        let global = self.ui.global::<HomeTop>();
        if !global.get_here() && self.home_top.borrow().next.is_some() && self.sky_ready() {
            global.set_here(true);
            self.greet_next();
        }
    }

    /// Home's top as a row of the page.
    pub(crate) fn home_top_row(&self) -> RowData {
        let tiles = self.home_top.borrow().tiles.len();
        RowData { kind: TOP, style: tiles.div_ceil(TILES / 2) as i32, ..RowData::default() }
    }

    /// Fills the shortcuts, as the Android build fills the first page of
    /// Quick access.
    pub(crate) fn fill_home_tiles(self: &Rc<Self>) {
        let picks = quick_access::picks(&self.quick_access.borrow(), &self.taste.borrow(), &quick_access::suggested(), TILES);
        let (generation, model) = {
            let mut top = self.home_top.borrow_mut();
            top.generation += 1;
            top.tiles = picks.clone();
            (top.generation, top.model.clone())
        };
        let tile = |(index, item)| self.mixed_kinds_data(item, index, Target::HomeTile { generation, index });
        let tiles: Vec<ItemData> = picks.iter().enumerate().map(tile).collect();
        model.set_vec(tiles);
    }

    /// A shelf of Home as it goes under the shortcuts.
    pub(crate) fn under_shortcuts(&self, shelves: Vec<Shelf>) -> Vec<Shelf> {
        let above = self.home_top.borrow().tiles.iter().filter_map(quick_access::name_of).collect();
        shelves.into_iter().filter_map(|shelf| home::under_shortcuts(shelf, &above)).collect()
    }

    pub(crate) fn home_tile(&self, index: usize) -> Option<Item> {
        self.home_top.borrow().tiles.get(index).cloned()
    }

    pub(crate) fn home_tile_art(&self, generation: u64, index: usize, image: Image) {
        let top = self.home_top.borrow();
        if top.generation != generation {
            return;
        }
        if let Some(mut data) = top.model.row_data(index) {
            data.art = image;
            data.has_art = true;
            top.model.set_row_data(index, data);
        }
    }

    pub(crate) fn has_home_tiles(&self) -> bool {
        !self.home_top.borrow().tiles.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{left, Words};

    #[test]
    fn a_greeting_ends_as_its_own_sharp_picture() {
        let words = |text: &str| Words::draw(text.into(), 30.0, 1.0).expect("a font");
        let (before, next) = (words("Good afternoon, Ada"), words("Good evening, Ada"));
        let row = |words: &Words, y: usize| words.pictures[0][y * words.width..(y + 1) * words.width].to_vec();
        let same = |frame: slint::SharedPixelBuffer<slint::Rgba8Pixel>, words: &Words| {
            let wide = frame.width() as usize;
            (0..words.height).all(|y| {
                let line = &frame.as_slice()[y * wide..][..words.width];
                line.iter().zip(row(words, y)).all(|(p, a)| p.a.abs_diff(a) <= 1)
            })
        };
        assert!(same(next.frame(Some(&before), 0.0), &before));
        assert!(same(next.frame(Some(&before), 1.0), &next));
        assert!(same(next.frame(None, 1.0), &next));
        assert!(next.frame(None, 0.0).as_slice().iter().all(|p| p.a == 0));
    }

    #[test]
    fn says_what_is_left_of_a_song() {
        assert_eq!(left("0:18", "4:08"), "3:50 left");
        assert_eq!(left("59:59", "1:02:03"), "2:04 left");
        assert_eq!(left("0:00", "0:00"), "");
        assert_eq!(left("", "4:08"), "");
    }
}
