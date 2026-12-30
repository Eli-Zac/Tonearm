//! How Home comes in as Tonearm opens, for both apps: the greeting first
//! (`hello`), then everything under it, fading in from the top left of the
//! window to the bottom right. When a thing comes goes by where it is alone,
//! so whatever is on the page, and in whatever order, takes its turn.

/// How long it all takes, in milliseconds.
pub const WHOLE: u32 = 1200;
/// Without a sky or a greeting to begin with by now, everything just shows.
pub const PATIENCE: u32 = 2500;
/// The greeting's start, alone.
const ALONE: f32 = 180.0;
/// How long each thing takes.
const EACH: f32 = 400.0;
/// How much of the wait is for being down the window. The rest is for being
/// across it, so rows of cards come in on a slant.
const DOWN: f32 = 0.55;

/// How far in a thing is, 0 to 1, `now` milliseconds after it began, by where
/// its top left is `across` and `down` the window, as shares of it. Anything
/// past the end comes with the last.
pub fn come(now: f32, across: f32, down: f32) -> f32 {
    let place = DOWN * down.clamp(0.0, 1.0) + (1.0 - DOWN) * across.clamp(0.0, 1.0);
    let turn = place * (WHOLE as f32 - ALONE - EACH);
    let at = ((now - ALONE - turn) / EACH).clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_in_on_a_slant_and_all_of_it_by_the_end() {
        for down in [-0.1, 0.0, 0.3, 1.0, 5.0] {
            assert_eq!(come(0.0, down, down), 0.0);
            assert!(come(WHOLE as f32, down, down) > 0.9999);
        }
        for now in (0..WHOLE).step_by(20) {
            for shown in [
                [0.1, 0.3, 0.6, 0.9].map(|down| come(now as f32, 0.1, down)),
                [0.1, 0.3, 0.6, 0.9].map(|across| come(now as f32, across, 0.2)),
            ] {
                assert!(shown.is_sorted_by(|a, b| a >= b), "{shown:?}");
            }
        }
    }
}
