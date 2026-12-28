//! Home's top: the greeting, what to carry on with and Quick access's
//! shortcuts, over the sky (`home_sky`). It is the page's first row, held
//! in place as a mood is picked, and drawn from the `HomeTop` global rather
//! than the page, so it is there before anything has loaded.

use super::*;
use crate::{blur, Hello, HomeTop};
use tonearm_core::daytime;

/// The row kinds of Home's top and of what stands in under it while the
/// rest loads: `style` is its rows of shortcuts, or the skeleton's.
pub(crate) const TOP: i32 = 22;
pub(crate) const BONES: i32 = 23;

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
    /// The greeting showing, or on its way in.
    said: String,
    timer: slint::Timer,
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
        let weak = Rc::downgrade(self);
        global.on_shuffle_likes(move || {
            if let Some(app) = weak.upgrade() {
                app.shuffle_likes();
            }
        });
        self.look_at_clock();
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

    /// Greets you for the hour. The words before go out as the new ones come
    /// in, once those are drawn out of focus too (`BlurText`).
    fn greet(self: &Rc<Self>, hour: f32) {
        let name = self.ui.get_you_name();
        let name = if name.is_empty() && self.client.signed_in() {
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
        let scale = self.ui.window().scale_factor();
        let px = self.ui.global::<HomeTop>().get_hello_size() * scale;
        std::thread::spawn(move || {
            // As the lyrics' own blurs, grown with the letters.
            let blurs = [1.5, 3.0, 5.6].map(|blur| blur * scale);
            let margin = (blurs[2] * 3.0).ceil() as u32 + 1;
            let drawn = blurs.map(|blur| blur::render(&says, px, blur, margin));
            on_ui(move |app| {
                if app.home_top.borrow().said != says {
                    return;
                }
                let mut hello = Hello { text: says.into(), ..Hello::default() };
                if let [Some(soft), Some(softer), Some(softest)] = drawn {
                    hello.pad = margin as f32 / scale;
                    hello.height = soft.height() as f32 / scale;
                    [hello.soft, hello.softer, hello.softest] = [soft, softer, softest].map(Image::from_rgba8);
                }
                let global = app.ui.global::<HomeTop>();
                // The first one has no other to take over from.
                let front = global.get_b_front();
                let b = if global.get_here() { !front } else { front };
                if b { global.set_hello_b(hello) } else { global.set_hello_a(hello) }
                global.set_b_front(b);
                app.home_arrives();
            });
        });
    }

    /// Lets Home's top come in, the first time, once it has all it shows.
    pub(crate) fn home_arrives(&self) {
        let global = self.ui.global::<HomeTop>();
        let greeted = !global.get_hello_a().text.is_empty() || !global.get_hello_b().text.is_empty();
        if greeted && self.sky_ready() {
            global.set_here(true);
        }
    }

    /// Home's top as a row of the page.
    pub(crate) fn home_top_row(&self) -> RowData {
        let tiles = self.home_top.borrow().tiles.len();
        RowData { kind: TOP, style: tiles.div_ceil(TILES / 2) as i32, ..RowData::default() }
    }

    /// Fills the shortcuts: Quick access as the Android build fills it,
    /// without the pins, which are in the side menu.
    pub(crate) fn fill_home_tiles(self: &Rc<Self>) {
        let recent = self.taste.borrow().recent_all(TILES * 6);
        let picks = quick_access::picks(&self.quick_access.borrow(), &quick_access::suggested(), recent, TILES, |_| TILES);
        let (generation, model) = {
            let mut top = self.home_top.borrow_mut();
            top.generation += 1;
            top.tiles = picks.clone();
            (top.generation, top.model.clone())
        };
        let tile = |(index, item)| self.item_data(item, index, 48, Target::HomeTile { generation, index });
        let tiles: Vec<ItemData> = picks.iter().enumerate().map(tile).collect();
        model.set_vec(tiles);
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
    use super::left;

    #[test]
    fn says_what_is_left_of_a_song() {
        assert_eq!(left("0:18", "4:08"), "3:50 left");
        assert_eq!(left("59:59", "1:02:03"), "2:04 left");
        assert_eq!(left("0:00", "0:00"), "");
        assert_eq!(left("", "4:08"), "");
    }
}
