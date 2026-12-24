//! The equaliser's page in Settings: `tonearm_core::equaliser` shown, and its
//! switch, presets and bands.

use crate::{App, EqualiserBand, EqualiserView};
use slint::{ModelRc, SharedString, VecModel};
use tonearm_core::equaliser;

impl App {
    pub(crate) fn equaliser_show(&self) {
        let shown = equaliser::shown();
        self.ui.set_equaliser(EqualiserView {
            on: shown.on,
            presets: ModelRc::new(VecModel::from(shown.presets.into_iter().map(SharedString::from).collect::<Vec<_>>())),
            bands: ModelRc::new(VecModel::from(
                shown
                    .bands
                    .into_iter()
                    .map(|b| EqualiserBand { name: b.name.into(), at: b.at, value: b.value.into() })
                    .collect::<Vec<_>>(),
            )),
        });
        self.ui.set_equaliser_preset(shown.preset as i32);
    }

    pub(crate) fn equaliser_switched(&self, on: bool) {
        equaliser::set_on(on);
        self.equaliser_show();
    }

    pub(crate) fn equaliser_picked(&self, preset: i32) {
        equaliser::pick(preset.max(0) as usize);
        self.equaliser_show();
    }

    pub(crate) fn equaliser_moved(&self, band: i32, at: f32) {
        equaliser::move_band(band.max(0) as usize, at);
        self.equaliser_show();
    }
}
