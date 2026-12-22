//! The line under the player bar's seek bar, as the phone's Now playing has
//! it: Buffering, Mixing, Analysing, or the quality the song plays at. Each
//! thing it says has a place of its own, so one changes without the rest.

use crate::{App, DevSwitch, StatusPart};
use slint::{Model, ModelRc, VecModel};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tonearm_core::{play_status, settings};

/// How often the line is worked out.
const EVERY: Duration = Duration::from_millis(250);
/// How long new words must last before they show: a song found at once
/// doesn't flash Buffering.
const HOLD: Duration = Duration::from_millis(200);
/// The places on the line, and after it for Developer options' part: the
/// last one takes what is over.
const PLACES: usize = 4;
const DETAIL_PLACES: usize = 2;

#[derive(Default)]
pub(crate) struct PlayStatus {
    checked: Option<Instant>,
    /// The last reading, and since when it has said so.
    last: (String, String),
    since: Option<Instant>,
    mixing: bool,
    /// A percentage is on its way up, and is read on every tick.
    pub(crate) counting: bool,
}

impl App {
    /// What the line says now, and Developer options' part of it: a Party
    /// guest's is the host's, a Tonearm Connect remote's the playing
    /// device's.
    fn play_status_now(&self) -> (String, String) {
        if let Some(status) = self.party_remote_status().or_else(|| self.connect_remote_status()) {
            return (status, String::new());
        }
        if !self.ui.get_has_track() {
            return Default::default();
        }
        let id = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
        let line = self.connect_status(id.as_deref(), play_status::Viewer::Here);
        let dev = settings::dev_status_all().contains(&true);
        let details = id.filter(|_| dev).map(|id| play_status::details(&id, self.ui.get_buffering()));
        (line, details.unwrap_or_default())
    }

    /// Developer options' switches for the line, as saved.
    pub(crate) fn show_dev_status(&self) {
        let rows = settings::DEV_STATUS.iter().zip(settings::dev_status_all());
        let rows = rows.map(|((_, title, about), on)| DevSwitch { title: (*title).into(), about: (*about).into(), on });
        self.ui.set_dev_status(ModelRc::new(VecModel::from(rows.collect::<Vec<_>>())));
    }

    pub(crate) fn set_dev_status(&self, index: usize, on: bool) {
        let rows = self.ui.get_dev_status();
        if let Some(row) = rows.row_data(index) {
            rows.set_row_data(index, DevSwitch { on, ..row });
        }
        self.disk.run(move || settings::set_dev_status(index, on));
        self.sync_settings_soon();
    }

    /// The tempo and key this device's mix lets through now, as `Summary`
    /// shows them.
    fn mix_heard_now(&self) -> Option<(String, String)> {
        let status = &self.audio.status;
        if status.mix_length_ms.load(Ordering::SeqCst) == 0 {
            return None;
        }
        let heard = status.mix_heard()?;
        heard.shown(self.outgoing.borrow().as_ref()?.songs)
    }

    /// Keeps the tempo and key beside Mixing up with the mix, each
    /// character in its own slot so it rolls on its own.
    fn tick_mix_heard(&self) {
        let ui = &self.ui;
        let mixing = self.play_status.borrow().mixing;
        // A moment with no reading keeps the last: the line says Mixing
        // until the mix ends, and this with it.
        let Some((bpm, key)) = self.mix_heard_now() else {
            ui.set_mix_heard_on(ui.get_mix_heard_on() && mixing);
            return;
        };
        let Ok(tempo) = bpm.parse::<f32>() else { return };
        ui.set_mix_heard_tenths((tempo * 10.0).round() as i32);
        ui.set_mix_heard_digits((tempo as i32).to_string().len() as i32);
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
        ui.set_mix_heard_on(mixing);
    }

    /// Brings the line up to date, a few times a second, from the tick.
    pub(crate) fn tick_play_status(&self) {
        self.tick_mix_heard();
        let mut s = self.play_status.borrow_mut();
        if !s.counting && s.checked.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        let at = Instant::now();
        s.checked = Some(at);
        let (line, details) = self.play_status_now();
        if !play_status::same_but_numbers(&line, &s.last.0) || !play_status::same_but_numbers(&details, &s.last.1) {
            s.since = Some(at);
        }
        s.counting = play_status::is_busy(&details);
        if s.since.is_none_or(|since| at - since >= HOLD) {
            show(&self.ui, &line, &details);
            s.mixing = line == "Mixing";
        }
        s.last = (line, details);
    }
}

/// Puts `words` in their places: what each says is set where it is, so the
/// rest stay as they are.
fn fill(model: ModelRc<StatusPart>, words: &str, places: usize, led: &mut bool) -> Option<ModelRc<StatusPart>> {
    let blank = StatusPart { percent: -1, ..Default::default() };
    // Empty at first, for the words to come into.
    if model.row_count() != places {
        return Some(ModelRc::new(VecModel::from(vec![blank; places])));
    }
    let mut things = words.splitn(places, " • ").filter(|s| !s.is_empty());
    for row in 0..places {
        let mut place = blank.clone();
        if let Some(thing) = things.next() {
            place.led = std::mem::replace(led, true);
            match play_status::parts(thing).as_slice() {
                [part, tail @ ..] if tail.len() < 2 && part.percent.is_some() => {
                    place.text = part.text.as_str().into();
                    place.percent = part.percent.map_or(-1, |n| n as i32);
                    place.tail = tail.first().map_or("", |t| t.text.as_str()).into();
                }
                _ => place.text = thing.into(),
            }
        }
        if model.row_data(row).as_ref() != Some(&place) {
            model.set_row_data(row, place);
        }
    }
    None
}

/// Puts the line up: a song downloaded by hand gets the download mark rather
/// than the word, as on the phone.
fn show(ui: &crate::AppWindow, line: &str, details: &str) {
    let rest = line.strip_prefix("Downloaded");
    ui.set_play_status_downloaded(rest.is_some());
    let line = rest.map_or(line, |r| r.trim_start_matches(" • "));
    let mut led = false;
    if let Some(places) = fill(ui.get_play_status_parts(), line, PLACES, &mut led) {
        ui.set_play_status_parts(places);
    }
    if let Some(places) = fill(ui.get_play_status_details(), details, DETAIL_PLACES, &mut led) {
        ui.set_play_status_details(places);
    }
    ui.set_play_status_busy(play_status::is_busy(line) || play_status::is_busy(details));
}
