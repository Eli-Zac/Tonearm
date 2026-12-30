//! A frame counter for measuring how smoothly the window draws, on only
//! when `TONEARM_FRAMES` names a file. The window then redraws without
//! stop (backdrop.slint's `Frames`), and each second adds a line to the file:
//! the frames drawn, the longest gap between two, and how many gaps were
//! over 8 and over 16 ms (each a frame a 120 or 60 Hz screen would miss).

use slint::ComponentHandle;
use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::{AppWindow, Frames};

#[derive(Default)]
struct Second {
    last: Option<Instant>,
    frames: u32,
    longest: Duration,
    over_8: u32,
    over_16: u32,
}

pub fn install(ui: &AppWindow) {
    let Some(path) = std::env::var_os("TONEARM_FRAMES") else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else { return };
    let second = Rc::new(RefCell::new(Second::default()));
    let counting = second.clone();
    let frames = ui.global::<Frames>();
    frames.on_frame(move || {
        let mut s = counting.borrow_mut();
        let now = Instant::now();
        if let Some(last) = s.last {
            let gap = now - last;
            s.longest = s.longest.max(gap);
            s.over_8 += (gap > Duration::from_millis(8)) as u32;
            s.over_16 += (gap > Duration::from_millis(16)) as u32;
        }
        s.last = Some(now);
        s.frames += 1;
    });
    frames.set_on(true);
    let timer = Box::leak(Box::new(slint::Timer::default()));
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
        let mut s = second.borrow_mut();
        let _ = writeln!(
            file,
            "{} fps, longest {:.1} ms, {} over 8 ms, {} over 16 ms",
            s.frames,
            s.longest.as_secs_f64() * 1000.0,
            s.over_8,
            s.over_16
        );
        *s = Second { last: s.last, ..Second::default() };
    });
}
