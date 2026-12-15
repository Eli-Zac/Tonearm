//! Where the window's thread spends its time, on only when
//! `TONEARM_UI_TIMING` names a file: each second adds a line with the
//! frames drawn, the milliseconds spent drawing them, and the milliseconds
//! spent in each part timed with `time`. Off, `time` just runs its work.

use slint::ComponentHandle;
use std::cell::RefCell;
use std::io::Write;
use std::time::{Duration, Instant};

use crate::AppWindow;

struct Log {
    file: std::fs::File,
    started: Instant,
    since: Instant,
    frames: u32,
    drawing: Duration,
    draw_began: Option<Instant>,
    parts: Vec<(&'static str, Duration)>,
}

thread_local! {
    static LOG: RefCell<Option<Log>> = const { RefCell::new(None) };
}

pub fn install(ui: &AppWindow) {
    let Some(path) = std::env::var_os("TONEARM_UI_TIMING") else { return };
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else { return };
    LOG.with(|l| {
        *l.borrow_mut() = Some(Log { file, started: Instant::now(), since: Instant::now(), frames: 0, drawing: Duration::ZERO, draw_began: None, parts: Vec::new() })
    });
    let hooked = ui.window().set_rendering_notifier(|state, _| {
        LOG.with(|l| {
            let mut l = l.borrow_mut();
            let Some(log) = l.as_mut() else { return };
            match state {
                slint::RenderingState::BeforeRendering => log.draw_began = Some(Instant::now()),
                slint::RenderingState::AfterRendering => {
                    if let Some(began) = log.draw_began.take() {
                        log.drawing += began.elapsed();
                        log.frames += 1;
                    }
                }
                _ => {}
            }
            write_due(log);
        })
    });
    if let Err(e) = hooked {
        eprintln!("tonearm: ui timing: no frame times: {e:?}");
    }
}

/// Runs `work`, adding how long it took to `part`'s share of the second.
pub fn time<R>(part: &'static str, work: impl FnOnce() -> R) -> R {
    let _span = span(part);
    work()
}

/// Times from now until the returned value is dropped, for `part`.
pub fn span(part: &'static str) -> Option<Span> {
    LOG.with(|l| l.borrow().is_some()).then(|| Span(part, Instant::now()))
}

pub struct Span(&'static str, Instant);

impl Drop for Span {
    fn drop(&mut self) {
        add(self.0, self.1.elapsed());
    }
}

fn add(part: &'static str, took: Duration) {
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
