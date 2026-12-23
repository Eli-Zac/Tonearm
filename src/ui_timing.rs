//! Where the window's thread spends its time. The slow parts are kept for
//! the log, to say what a freeze was (`take_held`). When
//! `TONEARM_UI_TIMING` names a file, each second also adds a line to it with
//! the frames drawn, the milliseconds spent drawing them, and the
//! milliseconds spent in each part timed with `time`.

use slint::winit_030::winit::event::WindowEvent;
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::time::{Duration, Instant};

struct Log {
    file: std::fs::File,
    started: Instant,
    since: Instant,
    frames: u32,
    drawing: Duration,
    parts: Vec<(&'static str, Duration)>,
}

thread_local! {
    static LOG: RefCell<Option<Log>> = const { RefCell::new(None) };
    static EVENT: Cell<Option<(&'static str, Instant)>> = const { Cell::new(None) };
    static HELD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Parts shorter than this aren't worth naming in a freeze.
const HELD_FROM: Duration = Duration::from_millis(50);

/// Keeps a part that held the window for `took`, if that is long.
pub fn held(took: Duration, part: impl FnOnce() -> String) {
    if took >= HELD_FROM {
        HELD.with_borrow_mut(|held| held.push(format!("{} {} ms", part(), took.as_millis())));
    }
}

/// The window is about to handle `event`, which ends when anything else
/// next runs (`event_over`): there is no word of it being done.
pub fn event(event: &WindowEvent) {
    event_over();
    let part = match event {
        WindowEvent::RedrawRequested => "drawing",
        WindowEvent::MouseInput { .. } => "a click",
        WindowEvent::KeyboardInput { .. } => "a key",
        WindowEvent::Resized(_) => "resizing",
        _ => "a window event",
    };
    EVENT.set(Some((part, Instant::now())));
}

pub fn event_over() {
    let Some((part, began)) = EVENT.take() else { return };
    let took = began.elapsed();
    held(took, || part.into());
    if part == "drawing" {
        LOG.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.drawing += took;
                log.frames += 1;
            }
        });
    }
}

/// The long parts since this was last asked, for the log.
pub fn take_held() -> String {
    event_over();
    let held = HELD.take();
    if held.is_empty() { "nothing timed".into() } else { held.join(", ") }
}

pub fn install() {
    let file = std::env::var_os("TONEARM_UI_TIMING").and_then(|path| std::fs::OpenOptions::new().create(true).append(true).open(path).ok());
    LOG.set(file.map(|file| Log { file, started: Instant::now(), since: Instant::now(), frames: 0, drawing: Duration::ZERO, parts: Vec::new() }));
}

/// Runs `work`, adding how long it took to `part`'s share of the second.
pub fn time<R>(part: &'static str, work: impl FnOnce() -> R) -> R {
    let _span = span(part);
    work()
}

/// Times from now until the returned value is dropped, for `part`.
pub fn span(part: &'static str) -> Span {
    Span(part, Instant::now())
}

pub struct Span(&'static str, Instant);

impl Drop for Span {
    fn drop(&mut self) {
        add(self.0, self.1.elapsed());
    }
}

fn add(part: &'static str, took: Duration) {
    held(took, || part.into());
    LOG.with(|l| {
        if let Some(log) = l.borrow_mut().as_mut() {
            match log.parts.iter_mut().find(|(name, _)| *name == part) {
                Some((_, total)) => *total += took,
                None => log.parts.push((part, took)),
            }
            write_due(log);
        }
    });
}

fn write_due(log: &mut Log) {
    if log.since.elapsed() < Duration::from_secs(1) {
        return;
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mut line = format!(
        "{:>5}s frames {} drawing {:.0} ms",
        log.started.elapsed().as_secs(),
        log.frames,
        ms(log.drawing)
    );
    for (name, total) in &log.parts {
        line += &format!(", {name} {:.0} ms", ms(*total));
    }
    let _ = writeln!(log.file, "{line}");
    log.since = Instant::now();
    log.frames = 0;
    log.drawing = Duration::ZERO;
    log.parts.iter_mut().for_each(|(_, total)| *total = Duration::ZERO);
}
