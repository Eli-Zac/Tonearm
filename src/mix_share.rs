//! The correction library from a developer account (docs/automix-plan.md,
//! step 2): verifying a mix from Edit transition's Save menu, and Share
//! saved mixes, where the mixes saved so far are put in or taken out of the
//! library.

use crate::{on_ui, App, SharedMix};
use slint::{Model, ModelRc, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use tonearm_core::{library, mix_library};

impl App {
    /// Which pairs are in the library, fetched once the account is known to
    /// be a developer's, for the editor's switch.
    pub(crate) fn fetch_shared_mixes(self: &Rc<Self>) {
        self.api.run(|| {
            if let Err(e) = mix_library::fetch_shared() {
                eprintln!("fetching the shared mixes: {e}");
            }
        });
    }

    /// Verifies the pair's mix kept here (the correction library plays it
    /// for everyone who hasn't kept their own), or with `verify` false takes
    /// the pair out of the verified mixes. Developer accounts only. The
    /// chips and the editor show it once the server has.
    pub(crate) fn verify_mix(self: &Rc<Self>, from: &str, to: &str, verify: bool) {
        if !self.ui.get_developer() {
            return;
        }
        let (from, to) = (from.to_string(), to.to_string());
        self.api.run(move || {
            let done = mix_library::share(&from, &to, verify);
            on_ui(move |app| {
                match done {
                    Ok(()) if verify => {
                        app.studio_verified(&from, &to);
                        app.toast("Verified");
                    }
                    Ok(()) => app.toast("Removed from the verified mixes"),
                    Err(e) => app.toast_problem(format!("Couldn't update the verified mix: {e}")),
                }
                app.show_mix_rows();
                app.refresh_save_menu();
            });
        });
    }

    /// Share saved mixes: every mix saved here, each with whether it's in
    /// the library. Names come from listening history, else YouTube Music.
    pub(crate) fn open_share_picker(self: &Rc<Self>) {
        let ui = &self.ui;
        ui.set_share_open(true);
        ui.set_share_loading(true);
        ui.set_share_note("".into());
        ui.set_share_mixes(ModelRc::new(VecModel::from(Vec::<SharedMix>::new())));
        let mut names: HashMap<String, (String, String)> = HashMap::new();
        for item in self.taste.borrow().recent_all(100_000) {
            if let Some(id) = item.video_id.clone() {
                names.entry(id).or_insert_with(|| (item.title.clone(), tonearm_core::history::artist_of(&item)));
            }
        }
        self.api.run(move || {
            let shared = mix_library::fetch_shared();
            let pairs = library::transitions();
            for (from, to, _) in &pairs {
                for id in [from, to] {
                    if !names.contains_key(id) {
                        if let Some(name) = tonearm_core::analysis_share::name_of(id) {
                            names.insert(id.clone(), name);
                        }
                    }
                }
            }
            on_ui(move |app| {
                app.ui.set_share_loading(false);
                let shared = match shared {
                    Ok(shared) => shared,
                    Err(e) => {
                        app.ui.set_share_note(crate::plain(&format!("Couldn't fetch the shared mixes: {e}")).into());
                        return;
                    }
                };
                let name = |id: &String| names.get(id).cloned().unwrap_or_else(|| (id.clone(), String::new()));
                let rows: Vec<SharedMix> = pairs
                    .iter()
                    .map(|(from, to, _)| {
                        let (a, a_artist) = name(from);
                        let (b, b_artist) = name(to);
                        SharedMix {
                            from_id: from.as_str().into(),
                            to_id: to.as_str().into(),
                            from: a.into(),
                            from_artist: a_artist.into(),
                            to: b.into(),
                            to_artist: b_artist.into(),
                            shared: shared.contains(&(from.clone(), to.clone())),
                        }
                    })
                    .collect();
                if rows.is_empty() {
                    app.ui.set_share_note("No mixes saved yet. Save one in Edit transition first.".into());
                }
                app.ui.set_share_mixes(ModelRc::new(VecModel::from(rows)));
            });
        });
    }

    /// A row's switch: the pair goes in or out at once, back as it was if
    /// the server refuses.
    pub(crate) fn share_toggle(self: &Rc<Self>, index: usize, on: bool) {
        let model = self.ui.get_share_mixes();
        let Some(mut row) = model.row_data(index) else { return };
        row.shared = on;
        model.set_row_data(index, row.clone());
        let (from, to) = (row.from_id.to_string(), row.to_id.to_string());
        self.api.run(move || {
            if let Err(e) = mix_library::share(&from, &to, on) {
                on_ui(move |app| {
                    app.set_share_row(&from, &to, !on);
                    app.toast_problem(format!("Couldn't update the shared mix: {e}"));
                });
            }
        });
    }

    /// Share all: every saved mix not in the library yet, in one go.
    pub(crate) fn share_all(self: &Rc<Self>) {
        let model = self.ui.get_share_mixes();
        let pairs: Vec<(String, String)> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .filter(|r| !r.shared)
            .map(|r| (r.from_id.to_string(), r.to_id.to_string()))
            .collect();
        for (from, to) in &pairs {
            self.set_share_row(from, to, true);
        }
        self.api.run(move || {
            for (from, to) in pairs {
                if let Err(e) = mix_library::share(&from, &to, true) {
                    on_ui(move |app| {
                        app.set_share_row(&from, &to, false);
                        app.toast_problem(format!("Couldn't share every mix: {e}"));
                    });
                    return;
                }
            }
        });
    }

    fn set_share_row(&self, from: &str, to: &str, shared: bool) {
        let model = self.ui.get_share_mixes();
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i) {
                if row.from_id == from && row.to_id == to {
                    row.shared = shared;
                    model.set_row_data(i, row);
                }
            }
        }
    }
}
