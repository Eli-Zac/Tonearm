//! The line under the player bar's seek bar, as the phone's Now playing has
//! it: Buffering, Mixing, Analysing, or the quality the song plays at. It
//! fades out, swaps, and fades back in place.

use crate::App;
use slint::ComponentHandle;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often the line is worked out.
const EVERY: Duration = Duration::from_millis(250);
/// How long it takes to fade out before the words change.
const FADE_OUT: Duration = Duration::from_millis(200);

#[derive(Default)]
pub(crate) struct PlayStatus {
    checked: Option<Instant>,
    /// The last reading, so a status only shows once read twice running: a
    /// song found at once doesn't flash Buffering.
    last: String,
    swapping: bool,
}

impl App {
    /// What the line says now: a Party guest's is the host's, a Tonearm
    /// Connect remote's the playing device's.
    fn play_status_now(&self) -> String {
        if let Some(status) = self.party_remote_status() {
            return status;
        }
        if let Some(status) = self.connect_remote_status() {
            return status;
        }
        if !self.ui.get_has_track() {
            return String::new();
        }
        let id = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
        self.connect_status(id.as_deref())
    }

    /// Brings the line up to date, a few times a second, from the tick.
    pub(crate) fn tick_play_status(self: &Rc<Self>) {
        let now = {
            let mut s = self.play_status.borrow_mut();
            if s.checked.is_some_and(|at| at.elapsed() < EVERY) || s.swapping {
                return;
            }
            s.checked = Some(Instant::now());
            let now = self.play_status_now();
            let last = std::mem::replace(&mut s.last, now.clone());
            if now != last {
                return;
            }
            now
        };
        let ui = &self.ui;
        let on = ui.get_play_status_on();
        // As `show` split it: "Downloaded" alone has no words after it.
        let shown = if ui.get_play_status_downloaded() {
            let words = ui.get_play_status();
            if words.is_empty() { "Downloaded".to_string() } else { format!("Downloaded · {words}") }
        } else {
            ui.get_play_status().to_string()
        };
        if now == shown && on == !now.is_empty() {
            return;
        }
        if !on {
            show(ui, &now);
            return;
        }
        // Out, then the new words in.
        ui.set_play_status_on(false);
        self.play_status.borrow_mut().swapping = true;
        let weak = ui.as_weak();
        let app = Rc::downgrade(self);
        slint::Timer::single_shot(FADE_OUT, move || {
            let (Some(ui), Some(app)) = (weak.upgrade(), app.upgrade()) else { return };
            show(&ui, &now);
            app.play_status.borrow_mut().swapping = false;
        });
    }
}

/// Puts `status` on the line: a song downloaded by hand gets the download
/// mark rather than the word, as on the phone.
fn show(ui: &crate::AppWindow, status: &str) {
    let rest = status.strip_prefix("Downloaded");
    ui.set_play_status_downloaded(rest.is_some());
    let words = rest.map_or(status, |r| r.trim_start_matches(" · "));
    ui.set_play_status(words.into());
    ui.set_play_status_on(!status.is_empty());
}
