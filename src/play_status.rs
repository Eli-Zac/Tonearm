//! The line under the player bar's seek bar, as the phone's Now playing has
//! it: Buffering, Mixing, Analysing, or the quality the song plays at. Each
//! thing it says has a place of its own, so one changes without the rest.

use crate::{App, DevSwitch, MixHeard, StatusPart};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tonearm_core::{play_status, settings};

/// How often the line is worked out.
const EVERY: Duration = Duration::from_millis(250);
/// How long new words must last before they show: a song found at once
/// doesn't flash Buffering.
const HOLD: Duration = Duration::from_millis(200);
/// How long what leaves takes to fade where it is, before the line closes up.
const FADE_OUT: Duration = Duration::from_millis(210);
/// The places on the line, and after it for the Status line page's part: the
/// last one takes what is over.
const PLACES: usize = 4;
const DETAIL_PLACES: usize = 2;

#[derive(Default)]
pub(crate) struct PlayStatus {
    checked: Option<Instant>,
    /// The last reading, and since when it has said so.
    last: (String, String),
    since: Option<Instant>,
    /// A percentage is on its way up, and is read on every tick.
    pub(crate) counting: bool,
    /// Something is fading away, and what comes after it waits.
    leaving: bool,
}

/// What the line is to show.
struct Shown {
    /// The download mark a song downloaded by hand gets rather than the
    /// word, as on the phone.
    marked: bool,
    places: Vec<StatusPart>,
    busy: bool,
    /// The whole line in words.
    full: String,
    /// The line at its widest, to measure.
    widest: String,
}

impl Shown {
    /// With `tempo`, the tempo and key follow Mixing.
    fn new(line: &str, details: &str, tempo: bool) -> Self {
        let full = [line, details].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" • ");
        let rest = line.strip_prefix("Downloaded");
        let line = if tempo { "Mixing:" } else { rest.map_or(line, |r| r.trim_start_matches(" • ")) };
        let mut places = places(line, PLACES);
        places[0].mix = tempo;
        places.extend(self::places(details, DETAIL_PLACES));
        let mut widest = String::new();
        for place in places.iter_mut().filter(|p| says_something(p)) {
            place.led = !widest.is_empty();
            if place.led {
                widest.push_str(" • ");
            }
            widest.push_str(&widest_words(place));
            place.so_far = widest.as_str().into();
        }
        Shown { marked: rest.is_some(), places, busy: play_status::is_busy(line) || play_status::is_busy(details), full, widest }
    }
}

impl App {
    /// What the line says now, and the Status line page's part of it: a Party
    /// guest's is the host's, a Tonearm Connect remote's the playing
    /// device's.
    fn play_status_now(&self) -> (String, String) {
        if let Some(status) = self.party_remote_status() {
            return (status, String::new());
        }
        if let Some(lines) = self.connect_remote_status() {
            return lines;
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

    /// The Status line page's switches for the line, as saved.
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

    /// Keeps the tempo and key after Mixing up with the mix, each character
    /// in its own slot so it rolls on its own. False with no reading.
    fn tick_mix_heard(&self) -> bool {
        let ui = self.ui.global::<MixHeard>();
        let Some((bpm, key)) = self.mix_heard_now() else { return false };
        let Ok(tempo) = bpm.parse::<f32>() else { return false };
        ui.set_tenths((tempo * 10.0).round() as i32);
        ui.set_digits((tempo as i32).to_string().len() as i32);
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
        match fill(ui.get_key(), &key) {
            Some(was) if was != number(&key) => ui.set_key_up(number(&key) > was),
            Some(_) => {}
            None => ui.set_key(model(&key)),
        }
        true
    }

    /// Brings the line up to date, a few times a second, from the tick.
    pub(crate) fn tick_play_status(self: &Rc<Self>) {
        let heard = self.tick_mix_heard();
        let mut s = self.play_status.borrow_mut();
        if s.leaving || !s.counting && s.checked.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        let at = Instant::now();
        s.checked = Some(at);
        let (line, details) = self.play_status_now();
        if !play_status::same_but_numbers(&line, &s.last.0) || !play_status::same_but_numbers(&details, &s.last.1) {
            s.since = Some(at);
        }
        s.counting = play_status::is_busy(&details);
        let shown = s.since.is_none_or(|since| at - since >= HOLD).then(|| {
            // With its tempo in the same go, so the line slides once. A
            // moment with no reading keeps the last.
            let had = || self.ui.get_play_status_parts().row_data(0).is_some_and(|p| p.mix);
            let tempo = line == "Mixing" && (heard || had());
            Shown::new(&line, &details, tempo)
        });
        s.last = (line, details);
        drop(s);
        let Some(shown) = shown else { return };
        if !fade_away(&self.ui, &shown) {
            show(&self.ui, shown);
            return;
        }
        self.play_status.borrow_mut().leaving = true;
        let app = Rc::downgrade(self);
        slint::Timer::single_shot(FADE_OUT, move || {
            let Some(app) = app.upgrade() else { return };
            app.play_status.borrow_mut().leaving = false;
            show(&app.ui, shown);
        });
    }
}

fn says_something(place: &StatusPart) -> bool {
    place.percent >= 0 || !place.text.is_empty()
}

/// What a place says with its number at its widest, so that nothing comes or
/// goes from the line as the number moves.
fn widest_words(place: &StatusPart) -> String {
    let number = if place.percent >= 0 { "100" } else { "" };
    let tempo = if place.mix { " 000.0 BPM 00A" } else { "" };
    format!("{}{number}{}{tempo}", place.text, place.tail)
}

/// `words` in `count` places, the ones over left empty.
fn places(words: &str, count: usize) -> Vec<StatusPart> {
    let things = words.splitn(count, " • ").filter(|s| !s.is_empty());
    let mut places: Vec<_> = things
        .map(|thing| match play_status::parts(thing).as_slice() {
            [part, tail @ ..] if tail.len() < 2 && part.percent.is_some() => StatusPart {
                text: part.text.as_str().into(),
                percent: part.percent.map_or(-1, |n| n as i32),
                tail: tail.first().map_or("", |t| t.text.as_str()).into(),
                ..Default::default()
            },
            _ => StatusPart { text: thing.into(), percent: -1, ..Default::default() },
        })
        .collect();
    places.resize(count, StatusPart { percent: -1, ..Default::default() });
    places
}

/// Every place on the line, by its model and row.
fn rows(ui: &crate::AppWindow) -> Vec<(ModelRc<StatusPart>, usize)> {
    let models = [(ui.get_play_status_parts(), PLACES), (ui.get_play_status_details(), DETAIL_PLACES)];
    models.into_iter().flat_map(|(model, count)| (0..count).map(move |row| (model.clone(), row))).collect()
}

/// Starts what `next` doesn't keep fading where it is; false when it keeps
/// everything. A percentage that moves is kept: it turns in place.
fn fade_away(ui: &crate::AppWindow, next: &Shown) -> bool {
    ui.set_play_status_downloaded_out(ui.get_play_status_downloaded() && !next.marked);
    let mut fading = ui.get_play_status_downloaded_out();
    for ((model, row), next) in rows(ui).into_iter().zip(&next.places) {
        let Some(mut place) = model.row_data(row) else { continue };
        let same = place.text == next.text && place.tail == next.tail && place.mix == next.mix && (place.percent >= 0) == (next.percent >= 0);
        place.out = says_something(&place) && !same;
        place.dot_out = place.led && !next.led;
        if place.out || place.dot_out {
            model.set_row_data(row, place);
            fading = true;
        }
    }
    fading
}

/// Puts the line up: what each place says is set where it is, so the rest
/// stay as they are.
fn show(ui: &crate::AppWindow, shown: Shown) {
    // Empty at first, for the words to come into.
    if ui.get_play_status_parts().row_count() == 0 {
        ui.set_play_status_parts(ModelRc::new(VecModel::from(places("", PLACES))));
        ui.set_play_status_details(ModelRc::new(VecModel::from(places("", DETAIL_PLACES))));
        return;
    }
    for ((model, row), place) in rows(ui).into_iter().zip(shown.places) {
        if model.row_data(row).as_ref() != Some(&place) {
            model.set_row_data(row, place);
        }
    }
    ui.set_play_status_downloaded(shown.marked);
    ui.set_play_status_downloaded_out(false);
    ui.set_play_status_busy(shown.busy);
    if let Some(level) = tonearm_core::play_status::level(&shown.full) {
        ui.set_playing_quality(level.into());
    }
    ui.set_play_status_full(shown.full.into());
    ui.set_play_status_widest(shown.widest.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_place_is_measured_with_what_is_before_it() {
        let shown = Shown::new("Downloaded • Quality: Normal", "Stream: Here • Loaded: 7%", false);
        let so_far: Vec<_> = shown.places.iter().filter(|p| says_something(p)).map(|p| (p.led, p.so_far.to_string())).collect();
        let said = |led, words: &str| (led, words.to_string());
        assert_eq!(so_far, [
            said(false, "Quality: Normal"),
            said(true, "Quality: Normal • Stream: Here"),
            said(true, "Quality: Normal • Stream: Here • Loaded:\u{a0}100%"),
        ]);
        assert_eq!(shown.widest, so_far[2].1);
    }
}
