//! Report last mix (docs/mix-reports.md): the dialog from the playing
//! song's menu, for the last mix heard, sent to the account server; and
//! Mixes to fix, the sidebar page where developers hear and fix them.

use crate::{on_ui, voice_page, App, FixMix, ReportReason, Target};
use slint::{Image, Model, ModelRc, VecModel};
use std::rc::Rc;
use tonearm_core::innertube::model::Item;
use tonearm_core::mix_report;
use tonearm_core::transition::Settings;

// The line each reason's chip sits on, in mix_report::REASONS' order, so
// the rows fit the dialog's width.
const ROWS: [i32; 9] = [0, 0, 1, 1, 1, 2, 3, 2, 3];

impl App {
    pub(crate) fn open_mix_report(self: &Rc<Self>) {
        let Some(last) = mix_report::last() else {
            self.toast("There's no mix to report yet");
            return;
        };
        if tonearm_core::account::current().is_none() {
            self.toast("Sign in to your Tonearm account to report a mix");
            return;
        }
        let name = |s: &mix_report::Side| if s.title.is_empty() { "Unknown song".to_string() } else { s.title.clone() };
        let ui = &self.ui;
        ui.set_report_from(name(&last.from).into());
        ui.set_report_from_artist(last.from.artist.as_str().into());
        ui.set_report_to(name(&last.to).into());
        ui.set_report_to_artist(last.to.artist.as_str().into());
        ui.set_report_when(mix_report::when(&last).into());
        // Covers from the queue, where both songs usually still are; else,
        // as for another device's mix, the song's own.
        let covers: Vec<String> = {
            let player = self.player.borrow();
            let items = player.queue.items();
            [&last.from, &last.to]
                .iter()
                .map(|s| {
                    let queued = items.iter().find(|i| i.video_id.as_deref() == Some(s.video_id.as_str()));
                    queued.map(|i| i.thumb.clone()).or_else(|| s.item().map(|i| i.thumb)).unwrap_or_default()
                })
                .collect()
        };
        let from_art = self.thumb(&covers[0], 40, crate::Target::ReportCover { to: false });
        let to_art = self.thumb(&covers[1], 40, crate::Target::ReportCover { to: true });
        ui.set_report_from_art(from_art.unwrap_or_default());
        ui.set_report_to_art(to_art.unwrap_or_default());
        let reasons: Vec<ReportReason> = mix_report::REASONS
            .iter()
            .zip(ROWS)
            .map(|((_, label), row)| ReportReason { label: (*label).into(), picked: false, row })
            .collect();
        ui.set_report_reasons(ModelRc::new(VecModel::from(reasons)));
        ui.set_report_note("".into());
        ui.set_report_busy(false);
        ui.set_report_open(true);
    }

    pub(crate) fn toggle_report_reason(&self, i: i32) {
        let model = self.ui.get_report_reasons();
        if let Some(mut r) = model.row_data(i as usize) {
            r.picked = !r.picked;
            model.set_row_data(i as usize, r);
        }
    }

    pub(crate) fn send_mix_report(self: &Rc<Self>) {
        let model = self.ui.get_report_reasons();
        let reasons: Vec<String> = mix_report::REASONS
            .iter()
            .enumerate()
            .filter(|(i, _)| model.row_data(*i).is_some_and(|r| r.picked))
            .map(|(_, (key, _))| key.to_string())
            .collect();
        let note = self.ui.get_report_note().to_string();
        self.ui.set_report_busy(true);
        self.api.run(move || {
            let sent = mix_report::send(&reasons, &note);
            on_ui(move |app| {
                app.ui.set_report_busy(false);
                match sent {
                    Ok(()) => {
                        app.ui.set_report_open(false);
                        app.toast_icon(crate::ToastIcon::Done, "Thanks, sent");
                    }
                    Err(e) => app.toast_problem(format!("Couldn't send the report: {e}")),
                }
            });
        });
    }

    /// Plays a reported mix as Auto plans it now, from a little before it
    /// starts, to hear whether it still sounds off: the dashboard's
    /// Open in Tonearm (`tonearm://mix/<from>/<to>`). A link that carries the
    /// songs' names (a verified mix, which has no report) plays the mix as it
    /// is saved; one without looks the pair up among the reports, which the
    /// server shows to developers only, and plays Auto's.
    pub(crate) fn open_reported_mix(self: &Rc<Self>, from: mix_report::Side, to: mix_report::Side) {
        if !from.title.is_empty() && !to.title.is_empty() {
            self.hear_sides(&from, &to, false);
            return;
        }
        let (from, to) = (from.video_id, to.video_id);
        self.api.run(move || {
            // A link can come long after the list was fetched, if it ever was.
            let found = match mix_report::find(&from, &to) {
                Some(r) => Ok(r),
                None => mix_report::reported().and_then(|_| mix_report::find(&from, &to).ok_or_else(|| "It has no open reports".to_string())),
            };
            on_ui(move |app| match found {
                Ok(r) => app.hear_reported(&r),
                Err(e) => app.toast_problem(format!("Couldn't open the mix: {e}")),
            });
        });
    }

    fn hear_reported(self: &Rc<Self>, r: &mix_report::Reported) {
        self.hear_sides(&r.from, &r.to, true);
    }

    /// Plays two songs known by name and id alone into each other: with
    /// `auto` the mix Auto makes of them, whatever is saved, as a report's
    /// Auto is what is being judged; else the mix saved for them. Each song
    /// is looked up by its id for its own cover. A report's stand-in picture
    /// is a video frame, which would have the player open as a video and
    /// shrink to a song once it knows better, so a song not found, or found
    /// as a video, plays with no picture.
    fn hear_sides(self: &Rc<Self>, from: &mix_report::Side, to: &mix_report::Side, auto: bool) {
        let (Some(from), Some(to)) = (from.item(), to.item()) else {
            self.toast_problem("Couldn't open the mix: a song is missing");
            return;
        };
        let client = self.client.clone();
        self.api.run(move || {
            let song = |named: Item| {
                let id = named.video_id.clone().unwrap_or_default();
                match client.song(&id).filter(|found| !tonearm_core::innertube::wide_art(found)) {
                    Some(found) => found,
                    None => Item { thumb: String::new(), ..named },
                }
            };
            let (from, to) = (song(from), song(to));
            on_ui(move |app| app.hear_mix_as(from, to, auto));
        });
    }
}

// ------------------------------------------------------------ Mixes to fix

impl App {
    /// Asks the server whether this account is a developer, who gets Mixes
    /// to fix in the sidebar. At start and whenever the account changes.
    pub(crate) fn check_developer(self: &Rc<Self>) {
        if tonearm_core::account::current().is_none() {
            self.set_developer(false);
            return;
        }
        self.api.run(|| {
            let developer = mix_report::is_developer();
            on_ui(move |app| app.set_developer(developer));
        });
    }

    fn set_developer(self: &Rc<Self>, developer: bool) {
        self.ui.set_developer(developer);
        if developer {
            self.fetch_shared_mixes();
        }
        // Signed out on such a page: it goes, back to the page under it.
        if !developer {
            self.voice_stop();
            if matches!(self.ui.get_nav(), 7 | voice_page::NAV) {
                self.back();
            }
        }
    }

    /// The sidebar's Mixes to fix: the page, with the open reports fetched
    /// again.
    pub(crate) fn fix_open(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        self.ui.set_nav(7);
        self.ui.set_fix_loading(true);
        self.ui.set_fix_note("".into());
        self.api.run(|| {
            let list = mix_report::reported();
            on_ui(move |app| {
                app.ui.set_fix_loading(false);
                match list {
                    Ok(list) => app.show_fix_list(&list),
                    Err(e) => app.ui.set_fix_note(format!("Couldn't fetch the reported mixes: {e}").into()),
                }
            });
        });
    }

    fn show_fix_list(self: &Rc<Self>, list: &[mix_report::Reported]) {
        let name = |s: &mix_report::Side| if s.title.is_empty() { s.video_id.clone() } else { s.title.clone() };
        let cover = |s: &mix_report::Side| {
            let thumb = s.item().map(|i| i.thumb).unwrap_or_default();
            let video_id = <[u8; 11]>::try_from(s.video_id.as_bytes()).ok()?;
            self.thumb(&thumb, 40, Target::FixCover { video_id })
        };
        let rows: Vec<FixMix> = list
            .iter()
            .map(|r| {
                let count = if r.reports == 1 { "1 report".to_string() } else { format!("{} reports", r.reports) };
                let about = std::iter::once(count).chain(r.reasons.iter().map(|(label, n)| format!("{label} {n}"))).collect::<Vec<_>>().join(" • ");
                FixMix {
                    from_id: r.from.video_id.as_str().into(),
                    to_id: r.to.video_id.as_str().into(),
                    from: name(&r.from).into(),
                    from_artist: r.from.artist.as_str().into(),
                    from_art: cover(&r.from).unwrap_or_default(),
                    to: name(&r.to).into(),
                    to_artist: r.to.artist.as_str().into(),
                    to_art: cover(&r.to).unwrap_or_default(),
                    about: about.into(),
                    note: r.notes.first().cloned().unwrap_or_default().into(),
                    busy: false,
                }
            })
            .collect();
        self.ui.set_fix_mixes(ModelRc::new(VecModel::from(rows)));
    }

    /// A cover came in: shown on every card with that song.
    pub(crate) fn show_fix_cover(&self, video_id: &str, image: Image) {
        self.update_fix_rows(|row| {
            let (from, to) = (row.from_id == video_id, row.to_id == video_id);
            if from {
                row.from_art = image.clone();
            }
            if to {
                row.to_art = image.clone();
            }
            from || to
        });
    }

    /// Changes the cards `change` says it changed.
    fn update_fix_rows(&self, mut change: impl FnMut(&mut FixMix) -> bool) {
        let model = self.ui.get_fix_mixes();
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i) {
                if change(&mut row) {
                    model.set_row_data(i, row);
                }
            }
        }
    }

    fn fix_row(&self, i: i32) -> Option<mix_report::Reported> {
        let row = self.ui.get_fix_mixes().row_data(usize::try_from(i).ok()?)?;
        mix_report::find(&row.from_id, &row.to_id)
    }

    pub(crate) fn fix_play(self: &Rc<Self>, i: i32) {
        if let Some(r) = self.fix_row(i) {
            self.hear_reported(&r);
        }
    }

    pub(crate) fn fix_edit(self: &Rc<Self>, i: i32) {
        let Some(r) = self.fix_row(i) else { return };
        if let (Some(from), Some(to)) = (r.from.item(), r.to.item()) {
            self.edit_from_report.set(true);
            self.open_editor(usize::MAX, &from, usize::MAX, &to);
        }
    }

    /// Dismissed, or marked fixed as the beats were tracked wrong, which no
    /// drag in the editor fixes.
    pub(crate) fn fix_settle(self: &Rc<Self>, i: i32, beats_wrong: bool) {
        let Some(r) = self.fix_row(i) else { return };
        let done = if beats_wrong { "Marked as wrong beats" } else { "Dismissed" };
        self.settle_report(r.from.video_id, r.to.video_id, beats_wrong, None, beats_wrong, done);
    }

    /// A transition saved in the editor: a reported pair is marked fixed
    /// with it (None, Auto as it plans now, after a change to Auto itself).
    pub(crate) fn settle_saved_mix(self: &Rc<Self>, from: &str, to: &str, settings: Option<Settings>) {
        if mix_report::find(from, to).is_some() {
            self.settle_report(from.to_string(), to.to_string(), true, settings, false, "Saved and marked fixed");
        }
    }

    fn settle_report(self: &Rc<Self>, from: String, to: String, fixed: bool, settings: Option<Settings>, beats_wrong: bool, done: &'static str) {
        let pair = |row: &FixMix| row.from_id == from.as_str() && row.to_id == to.as_str();
        self.update_fix_rows(|row| pair(row) && !std::mem::replace(&mut row.busy, true));
        self.api.run(move || {
            let result = mix_report::settle(&from, &to, fixed, settings.as_ref(), beats_wrong);
            on_ui(move |app| {
                let pair = |row: &FixMix| row.from_id == from.as_str() && row.to_id == to.as_str();
                match result {
                    Ok(()) => {
                        let model = app.ui.get_fix_mixes();
                        let rows: Vec<FixMix> = model.iter().filter(|row| !pair(row)).collect();
                        app.ui.set_fix_mixes(ModelRc::new(VecModel::from(rows)));
                        app.toast_icon(crate::ToastIcon::Done, done);
                    }
                    Err(e) => {
                        app.update_fix_rows(|row| pair(row) && std::mem::replace(&mut row.busy, false));
                        app.toast_problem(format!("Couldn't update the report: {e}"));
                    }
                }
            });
        });
    }
}

/// The two songs of a `tonearm://mix/<from>/<to>` link, with their names
/// when it carries them (`?ft=&fa=&tt=&ta=`, as the dashboard's Verified
/// mixes list makes it).
pub(crate) fn mix_link(link: &str) -> Option<(mix_report::Side, mix_report::Side)> {
    let rest = link.trim().strip_prefix("tonearm://mix/")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (from, to) = path.trim_end_matches('/').split_once('/')?;
    let id = |s: &str| (s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| s.to_string());
    let named = |key: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
            .map(percent_decoded)
            .unwrap_or_default()
    };
    Some((
        mix_report::Side { video_id: id(from)?, title: named("ft"), artist: named("fa") },
        mix_report::Side { video_id: id(to)?, title: named("tt"), artist: named("ta") },
    ))
}

/// `%XX` escapes in a link's text turned back into characters.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
