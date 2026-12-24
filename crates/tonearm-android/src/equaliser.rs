//! The equaliser's page, as the desktop's: `tonearm_core::equaliser` for
//! Kotlin.

use tonearm_core::equaliser;

#[derive(uniffi::Record, Clone, Debug)]
pub struct EqualiserBand {
    pub name: String,
    /// Where its knob sits: 0 at the bottom, 1 at the top.
    pub at: f32,
    pub value: String,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct EqualiserView {
    pub on: bool,
    pub presets: Vec<String>,
    pub preset: u32,
    pub bands: Vec<EqualiserBand>,
}

#[uniffi::export]
pub fn equaliser_view() -> EqualiserView {
    let shown = equaliser::shown();
    EqualiserView {
        on: shown.on,
        presets: shown.presets.into_iter().map(str::to_string).collect(),
        preset: shown.preset as u32,
        bands: shown.bands.into_iter().map(|b| EqualiserBand { name: b.name.to_string(), at: b.at, value: b.value }).collect(),
    }
}

#[uniffi::export]
pub fn equaliser_switch(on: bool) {
    equaliser::set_on(on);
}

#[uniffi::export]
pub fn equaliser_pick(preset: u32) {
    equaliser::pick(preset as usize);
}

/// Heard at once; `equaliser_save` when the band is let go.
#[uniffi::export]
pub fn equaliser_move(band: u32, at: f32) {
    equaliser::move_band(band as usize, at);
}

#[uniffi::export]
pub fn equaliser_save() {
    equaliser::save();
}
