//! How Home comes in as Tonearm opens, for both apps: the greeting first
//! (`hello`), then everything under it, fading in down the window. When a
//! thing comes goes by where it is alone, so whatever is on the page, and in
//! whatever order, takes its turn.

/// How long it all takes, in milliseconds.
pub const WHOLE: u32 = 1000;
/// Without a sky or a greeting to begin with by now, everything just shows.
pub const PATIENCE: u32 = 2500;
/// The greeting's start, alone.
const ALONE: f32 = 180.0;
/// How long each thing takes.
const EACH: f32 = 400.0;
/// How far down the last to wait its turn is: anything lower comes with it.
const FOOT: f32 = 900.0;

/// How far in a thing is, 0 to 1, whose top is `down` the window, `now`
/// milliseconds after it began.
pub fn come(now: f32, down: f32) -> f32 {
    let turn = (down / FOOT).clamp(0.0, 1.0) * (WHOLE as f32 - ALONE - EACH);
    let at = ((now - ALONE - turn) / EACH).clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_in_down_the_window_and_all_of_it_by_the_end() {
        for down in [-50.0, 0.0, 300.0, 900.0, 5000.0] {
            assert_eq!(come(0.0, down), 0.0);
            assert_eq!(come(WHOLE as f32, down), 1.0);
        }
        for now in (0..WHOLE).step_by(20) {
            let shown = [100.0, 300.0, 500.0, 800.0].map(|down| come(now as f32, down));
            assert!(shown.is_sorted_by(|a, b| a >= b), "{shown:?}");
        }
    }
}
