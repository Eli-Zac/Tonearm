//! The line under the player bar's seek bar, as the phone's Now playing has
//! it: Buffering, Mixing, Analysing, or the quality the song plays at. It
//! fades out, swaps, and fades back in place.

use crate::App;
use slint::{ComponentHandle, Model};
use std::rc::Rc;
use std::sync::atomic::Ordering;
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
        self.connect_status(id.as_deref(), true)
    }

    /// The tempo and key this device's mix lets through now, as `Summary`
    /// shows them.
    fn mix_heard_now(&self) -> Option<(String, String)> {
        let status = &self.audio.status;
        if status.mix_length_ms.load(Ordering::SeqCst) == 0 {
            return None;
        }
        let heard = tonearm_core::mix::Heard::unpack(status.mix_heard.load(Ordering::SeqCst))?;
        let songs = self.outgoing.borrow().as_ref()?.songs;
        let song = if heard.incoming { songs.1 } else { songs.0 }?;
        Some(song.heard(heard.tempo, heard.pitch)).filter(|(bpm, _)| !bpm.is_empty())
    }

    /// Keeps the tempo and key beside Mixing up with the mix, each
    /// character in its own slot so it rolls on its own.
    fn tick_mix_heard(&self) {
        let ui = &self.ui;
        // A moment with no reading keeps the last: the line says Mixing
        // until the mix ends, and this with it.
        let Some((bpm, key)) = self.mix_heard_now() else {
            if ui.get_play_status() != "Mixing" {
                ui.set_mix_heard_on(false);
            }
            return;
        };
        let Ok(tempo) = bpm.trim_start_matches('~').parse::<f32>() else { return };
        ui.set_mix_heard_tenths((tempo * 10.0).round() as i32);
        ui.set_mix_heard_digits((tempo as i32).to_string().len() as i32);
        ui.set_mix_heard_wanders(bpm.starts_with('~'));
        let number = |s: &str| s.trim_end_matches(['A', 'B']).parse::<i32>().unwrap_or(0);
        let fill = |model: slint::ModelRc<slint::SharedString>, text: &str| -> Option<i32> {
            let chars: Vec<String> = text.chars().map(String::from).collect();
            let slots = if model.row_count() == 0 { None } else { model.as_any().downcast_ref::<slint::VecModel<slint::SharedString>>() };
            let was: String = slots.map(|m| m.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
            let Some(slots) = slots else { return None };
            while slots.row_count() < chars.len() {
                slots.insert(0, slint::SharedString::new());
            }
            let pad = slots.row_count() - chars.len();
            for i in 0..slots.row_count() {
                let c = if i < pad { "" } else { chars[i - pad].as_str() };
                if slots.row_data(i).as_deref() != Some(c) {
                    slots.set_row_data(i, c.into());
                }
            }
            Some(number(&was))
        };
        let model = |text: &str| slint::ModelRc::new(slint::VecModel::from(text.chars().map(|c| slint::SharedString::from(c.to_string())).collect::<Vec<_>>()));
        match fill(ui.get_mix_heard_key(), &key) {
            Some(was) if was != number(&key) => ui.set_mix_heard_key_up(number(&key) > was),
            Some(_) => {}
            None => ui.set_mix_heard_key(model(&key)),
        }
        ui.set_mix_heard_on(true);
    }

    /// Brings the line up to date, a few times a second, from the tick.
    pub(crate) fn tick_play_status(self: &Rc<Self>) {
        self.tick_mix_heard();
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
