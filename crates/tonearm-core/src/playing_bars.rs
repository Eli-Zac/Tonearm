//! The bars over whatever is playing, for both apps: four of them, each
//! swelling and sinking in one smooth movement, one after another, so a wave
//! runs through them. Heights are shares of the tallest a bar gets.

/// How long until they are back where they were.
pub const LOOP_MS: u32 = 900;
/// Where they stand while paused.
pub const RESTING: Heights = [0.45, 0.8, 0.6, 0.35];
/// The least of a bar: a dot about as tall as it is wide.
const LEAST: f32 = 0.16;
/// When in the loop each is tallest, 0 to 1. No two together, nor in a row
/// from left to right, which would read as a wave rolling past.
const TALLEST: Heights = [0.39, 0.0, 0.82, 0.13];

pub type Heights = [f32; 4];

/// The bars `at` of the way through the loop, 0 to 1 and on.
pub fn heights(at: f32) -> Heights {
    TALLEST.map(|tallest| {
        let swell = 0.5 + 0.5 * ((at - tallest) * std::f32::consts::TAU).cos();
        LEAST + (1.0 - LEAST) * swell
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_has_no_seam_and_no_jump() {
        let steps = 60;
        for step in 0..steps {
            let (now, next) = (heights(step as f32 / steps as f32), heights((step + 1) as f32 / steps as f32));
            for (a, b) in now.iter().zip(next) {
                assert!((LEAST..=1.0).contains(a), "{a}");
                assert!((a - b).abs() < 0.05, "{a} to {b}");
            }
        }
        for (a, b) in heights(0.0).iter().zip(heights(1.0)) {
            assert!((a - b).abs() < 1e-4);
        }
    }
}
