//! How Home's greeting comes in, and turns into the next as the hours do:
//! out of focus, with the blur moving along the words from the left ahead of
//! the sharp ones. Each greeting is drawn once at each of a few blurs, and
//! every place along it shows the two nearest the blur it is at, in shares
//! that add up to one, so the words are never brighter than at rest.

/// How many blurs a greeting is drawn at.
pub const BLURS: usize = 7;
/// How long it takes, in milliseconds.
pub const TIME: u32 = 1900;

/// The blurs, as standard deviations for letters of size 27.
const DRAWN: [f32; BLURS] = [0.0, 0.6, 1.3, 2.2, 3.4, 5.0, 7.0];
/// How much of the time each place takes, the first starting at once and
/// the last ending with it.
const EACH: f32 = 0.9;

/// The blurs to draw letters of `size` at, as standard deviations.
pub fn blurs(size: f32) -> [f32; BLURS] {
    DRAWN.map(|blur| blur * size / 27.0)
}

/// How much of each of a greeting's pictures shows.
pub type Shares = [f32; BLURS];

/// The greeting before and the one coming, `along` the words (0 to 1), `at`
/// of the way through (0 to 1). `first`: there is none before.
pub fn look(at: f32, along: f32, first: bool) -> (Shares, Shares) {
    let began = at * (1.0 + EACH) - along;
    let done = (began / EACH).clamp(0.0, 1.0);
    if first {
        let blur = (std::f32::consts::PI * (0.5 + 0.5 * eased(done))).sin();
        let shown = eased((began + along * 0.25) / 0.6);
        return ([0.0; BLURS], shares(blur, shown));
    }
    let blur = (std::f32::consts::PI * done).sin().max(0.0).powf(1.3);
    let next = eased((done - 0.3) / 0.4);
    (shares(blur, 1.0 - next), shares(blur, next))
}

/// The two pictures nearest a `blur` of 0 to 1, adding up to `shown`.
fn shares(blur: f32, shown: f32) -> Shares {
    let blur = blur.clamp(0.0, 1.0) * DRAWN[BLURS - 1];
    let above = DRAWN.iter().position(|&b| b >= blur).unwrap_or(BLURS - 1).max(1);
    let part = (blur - DRAWN[above - 1]) / (DRAWN[above] - DRAWN[above - 1]);
    let mut out = [0.0; BLURS];
    out[above - 1] = (1.0 - part) * shown;
    out[above] = part * shown;
    out
}

fn eased(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARP: Shares = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];

    fn close(a: Shares, b: Shares) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.001)
    }

    #[test]
    fn starts_and_ends_at_rest() {
        for along in [0.0, 0.3, 1.0] {
            let none = [0.0; BLURS];
            assert!(close(look(0.0, along, true).1, none));
            assert!(close(look(1.0, along, true).1, SHARP));
            assert!(close(look(0.0, along, false).0, SHARP) && close(look(0.0, along, false).1, none));
            assert!(close(look(1.0, along, false).0, none) && close(look(1.0, along, false).1, SHARP));
        }
    }

    #[test]
    fn is_never_brighter_than_at_rest() {
        for step in 0..=1000 {
            let (at, along) = ((step % 40) as f32 / 40.0, step as f32 / 1000.0);
            let sum = |first| {
                let (before, next) = look(at, along, first);
                before.iter().chain(&next).sum::<f32>()
            };
            assert!((sum(false) - 1.0).abs() < 0.001);
            assert!(sum(true) <= 1.001);
        }
    }

    #[test]
    fn sharpens_from_the_left() {
        let sharp = |along| look(0.6, along, true).1[0];
        assert!(sharp(0.0) > 0.99 && sharp(1.0) < 0.01);
    }
}
