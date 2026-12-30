//! The playing bars on the phone, from the core's `playing_bars`.

use tonearm_core::playing_bars;

/// Their movement once through, for the phone to draw between.
#[derive(uniffi::Record)]
pub struct PlayingBarsLook {
    pub loop_ms: u32,
    /// The four heights at each of as many even steps of the loop.
    pub steps: Vec<Vec<f32>>,
    pub resting: Vec<f32>,
}

const STEPS: usize = 60;

#[uniffi::export]
pub fn playing_bars() -> PlayingBarsLook {
    PlayingBarsLook {
        loop_ms: playing_bars::LOOP_MS,
        steps: (0..STEPS).map(|i| playing_bars::heights(i as f32 / STEPS as f32).to_vec()).collect(),
        resting: playing_bars::RESTING.to_vec(),
    }
}
