//! The mini player: a small window over every other, with the song, its line
//! of lyrics and the buttons. It shows what the main window's player does,
//! copied across on each tick, and its buttons press the main window's.

use super::*;
use tonearm_core::karaoke::clean;
use slint::winit_030::{winit, WinitWindowAccessor};
use slint::PhysicalPosition;

type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

/// Where it was left, as "x y".
const PLACE: &str = "mini-window";
/// Rows of lyrics it has room for at once.
const LYRIC_ROWS: usize = 2;
/// How far from the screen's bottom right corner it first opens, clear of
/// the taskbar.
const FROM_CORNER: (f32, f32) = (24.0, 72.0);

pub struct Mini {
    pub(crate) window: MiniWindow,
    /// The song's colours its background was made from.
    backdrop_of: RefCell<Option<Pixels>>,
    /// Its place at the last tick, and the one kept.
    seen: Cell<PhysicalPosition>,
    kept: Cell<PhysicalPosition>,
    /// The song's lyrics as broken up to fit it.
    pieces: RefCell<Pieces>,
    /// Given its rounded corners, which takes the window being up.
    dressed: Cell<bool>,
}

#[derive(Default)]
struct Pieces {
    /// The lyrics' generation and layout they were made from, and whether
    /// Clean's words are dimmed in them.
    of: (u64, u64, bool),
    /// When each starts to be sung.
    starts: Vec<i32>,
}

/// `lines` in pieces of up to `LYRIC_ROWS` rows, each with its start. A
/// line too long for one goes on in the next as its words get there; one
/// without timed words is cut short. `clean` dims what Clean takes out.
fn pieces(lines: &[lyrics::Line], room: f32, clean: bool) -> Vec<(i32, MiniLyric)> {
    let row = |(text, syllables): &(String, Vec<lyrics::Syllable>), cut: bool| LyricRow {
        cut,
        text: text.trim_end().into(),
        syllables: syllable_data(syllables, clean),
        ..LyricRow::default()
    };
    let piece = |start: u32, rows: Vec<LyricRow>| (start as i32, MiniLyric { rows: ModelRc::new(VecModel::from(rows)) });
    let mut all = Vec::new();
    for line in lines {
        let cut = clean && clean::cuts_line(line);
        let mut rows = wrap(line, room);
        if line.syllables.is_empty() && rows.len() > LYRIC_ROWS {
            let rest: Vec<String> = rows.drain(LYRIC_ROWS - 1..).map(|(text, _)| text).collect();
            rows.push((rest.concat(), Vec::new()));
        }
        for (n, rows) in rows.chunks(LYRIC_ROWS).enumerate() {
            let sung = rows[0].1.first().filter(|_| n > 0);
            all.push(piece(sung.map_or(line.start, |s| s.start), rows.iter().map(|r| row(r, cut)).collect()));
        }
    }
    all
}

impl App {
    pub(crate) fn mini_open(&self) -> bool {
        self.mini.borrow().is_some()
    }

    /// Opens the mini player, or closes it.
    pub(crate) fn toggle_mini(self: &Rc<Self>) {
        if self.mini_open() {
            self.close_mini();
        } else if let Err(e) = self.open_mini() {
            self.toast(format!("Couldn't open the mini player: {e}"));
        }
    }

    fn close_mini(&self) {
        if let Some(mini) = self.mini.borrow_mut().take() {
            let _ = mini.window.hide();
        }
        self.ui.set_mini_open(false);
    }

    fn open_mini(self: &Rc<Self>) -> Result<(), slint::PlatformError> {
        let window = MiniWindow::new()?;
        window.global::<Season>().set_christmas(season::christmas());
        macro_rules! on {
            ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                window.$setter(move |$($arg),*| {
                    if let Some($app) = weak.upgrade() {
                        $body;
                    }
                });
            }};
        }
        on!(on_toggle_play, |app| app.ui.invoke_toggle_play());
        on!(on_previous, |app| app.ui.invoke_previous());
        on!(on_next, |app| app.ui.invoke_next());
        on!(on_seek, |app, to| app.ui.invoke_seek(to));
        on!(on_open_app, |app| app.show_window());
        on!(on_drag, |app| app.drag_mini());
        // After its own click has been handled: closing drops the window.
        on!(on_dismiss, |app| Timer::single_shot(Duration::ZERO, move || app.close_mini()));
        let weak = Rc::downgrade(self);
        window.window().on_close_requested(move || {
            let weak = weak.clone();
            Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = weak.upgrade() {
                    app.close_mini();
                }
            });
            slint::CloseRequestResponse::HideWindow
        });
        let place = self.mini_place(&window).unwrap_or_default();
        window.window().set_position(place);
        window.show()?;
        *self.mini.borrow_mut() = Some(Mini {
            window,
            backdrop_of: RefCell::new(None),
            seen: Cell::new(place),
            kept: Cell::new(place),
            pieces: RefCell::default(),
            dressed: Cell::new(false),
        });
        self.ui.set_mini_open(true);
        self.load_lyrics();
        Ok(())
    }

    /// Where to open it: where it was left, if that is still on a screen,
    /// else the corner of the main window's.
    fn mini_place(&self, mini: &MiniWindow) -> Option<PhysicalPosition> {
        self.ui
            .window()
            .with_winit_window(|main| {
                let (width, height) = (mini.get_full_width(), mini.get_full_height());
                let kept = store::load(PLACE).and_then(|text| {
                    let (x, y) = text.split_once(' ')?;
                    Some(PhysicalPosition::new(x.parse().ok()?, y.parse().ok()?))
                });
                let on_a_screen = |at: &PhysicalPosition| {
                    main.available_monitors().any(|m| {
                        let (from, size, scale) = (m.position(), m.size(), m.scale_factor() as f32);
                        let middle = (at.x + (width * scale / 2.0) as i32, at.y + (height * scale / 2.0) as i32);
                        (from.x..from.x + size.width as i32).contains(&middle.0)
                            && (from.y..from.y + size.height as i32).contains(&middle.1)
                    })
                };
                kept.filter(on_a_screen).or_else(|| {
                    let monitor = main.current_monitor()?;
                    let (from, size, scale) = (monitor.position(), monitor.size(), monitor.scale_factor() as f32);
                    Some(PhysicalPosition::new(
                        from.x + size.width as i32 - ((width + FROM_CORNER.0) * scale) as i32,
                        from.y + size.height as i32 - ((height + FROM_CORNER.1) * scale) as i32,
                    ))
                })
            })
            .flatten()
    }

    fn drag_mini(&self) {
        if let Some(mini) = self.mini.borrow().as_ref() {
            mini.window.window().with_winit_window(|w| w.drag_window());
        }
    }

    /// Shows the player as it is now.
    pub(crate) fn mini_tick(&self) {
        let mini = self.mini.borrow();
        let Some(mini) = mini.as_ref() else { return };
        let (from, to) = (&self.ui, &mini.window);
        to.set_has_track(from.get_has_track());
        to.set_track_title(from.get_track_title());
        to.set_track_artist(from.get_track_artist());
        to.set_track_art(from.get_track_thumb());
        to.set_track_has_art(from.get_track_has_art());
        to.set_track_song(from.get_track_song());
        to.set_playing(from.get_playing());
        to.set_buffering(from.get_buffering());
        to.set_dj_picking(from.get_dj_picking());
        to.set_can_move(from.get_can_move());
        to.set_can_pause(from.get_can_pause());
        to.set_progress(from.get_progress());
        to.set_fade_from(from.get_fade_from());
        to.set_fade_to(from.get_fade_to());
        if !self.lyrics.borrow().synced {
            to.set_lyrics_on(false);
            to.set_lyrics_gap(-1.0);
        }
        self.mini_backdrop(mini);
        if !mini.dressed.get() {
            mini.dressed.set(to.window().with_winit_window(dress).is_some());
        }
        // Kept once it has come to rest, not all along a drag.
        let at = to.window().position();
        if mini.seen.replace(at) == at && mini.kept.replace(at) != at {
            self.disk.run(move || {
                store::save_soon(PLACE, &format!("{} {}", at.x, at.y));
            });
        }
    }

    /// Moves its lyrics on to `now`. Whether the piece shown changed.
    pub(crate) fn mini_lyrics(&self, lyrics: &LyricsState, now: i32, gap: f32) -> bool {
        let mini = self.mini.borrow();
        let (Some(mini), Some(found)) = (mini.as_ref(), lyrics.found.as_ref()) else { return false };
        let to = &mini.window;
        let of = (lyrics.generation, lyrics.layout, self.dims_cuts.get());
        if mini.pieces.borrow().of != of {
            let (starts, shown): (Vec<i32>, Vec<MiniLyric>) = pieces(&found.lines, to.get_lyrics_room(), of.2).into_iter().unzip();
            *mini.pieces.borrow_mut() = Pieces { of, starts };
            to.set_lyrics(ModelRc::new(VecModel::from(shown)));
            to.set_lyrics_space(self.ui.get_lyrics_space());
        }
        to.set_lyrics_gap(gap);
        let line = mini.pieces.borrow().starts.iter().rposition(|start| *start <= now);
        let (on, line) = (line.is_some(), line.unwrap_or(0) as i32);
        let moved = to.get_lyrics_on() != on || to.get_lyrics_line() != line;
        to.set_lyrics_on(on);
        to.set_lyrics_line(line);
        moved
    }

    pub(crate) fn mini_lyrics_time(&self, now: i32) {
        if let Some(mini) = self.mini.borrow().as_ref() {
            mini.window.set_lyrics_time(now);
        }
    }

    /// The song's colours behind it, as behind the player bar but still.
    fn mini_backdrop(&self, mini: &Mini) {
        let base = self.backdrop_base.borrow().clone().filter(|_| self.ui.get_performance_choice() == 0);
        let same = |a: &Option<Pixels>| a.as_ref().map(|p| p.as_bytes().as_ptr()) == base.as_ref().map(|p| p.as_bytes().as_ptr());
        if same(&mini.backdrop_of.borrow()) {
            return;
        }
        *mini.backdrop_of.borrow_mut() = base.clone();
        let Some(base) = base else {
            mini.window.set_backdrop(Image::default());
            return;
        };
        let canvas = (mini.window.get_full_width(), mini.window.get_full_height());
        flow::make(flow::Job { base, last: None, t: 0.0, canvas, fades: Default::default() }, move |frame| {
            on_ui(move |app| {
                if let Some(mini) = app.mini.borrow().as_ref() {
                    mini.window.set_backdrop(Image::from_rgba8(frame.wash));
                }
            });
        });
    }
}

/// Rounded corners, as a window with a frame has, and no
/// button on the taskbar beside the main window's.
fn dress(window: &winit::window::Window) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{CornerPreference, WindowExtWindows};
        window.set_corner_preference(CornerPreference::Round);
        window.set_skip_taskbar(true);
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_goes_on_in_the_next_piece() {
        let word = |n: u32| lyrics::Syllable { start: n * 100, end: n * 100 + 90, text: "word ".into() };
        let timed = lyrics::Line { start: 0, end: 1000, syllables: (0..10).map(word).collect(), ..Default::default() };
        let whole = lyrics::Line { start: 2000, end: 3000, text: "word ".repeat(10), ..Default::default() };
        let made = pieces(&[timed, whole], 5.6, false);
        let starts: Vec<i32> = made.iter().map(|(start, _)| *start).collect();
        assert_eq!(starts, [0, 400, 800, 2000]);
        assert!(made.iter().all(|(_, piece)| piece.rows.row_count() <= LYRIC_ROWS));
        let last = made[3].1.rows.row_data(1).unwrap();
        assert_eq!(last.text.split(' ').count(), 8);
    }
}
