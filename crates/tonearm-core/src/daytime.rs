//! The time of day on Home: which sky is up, where the moon is, and how you
//! are greeted. Hours run from 0 to 24, minutes as their fraction.

/// The skies of a day, in their order from midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    Night,
    Dawn,
    Morning,
    Afternoon,
    Golden,
    Dusk,
}

/// When night falls and ends.
const NIGHT_FROM: f32 = 20.65;
const NIGHT_TO: f32 = 5.75;

pub fn sky(hour: f32) -> Sky {
    match hour {
        h if !(NIGHT_TO..NIGHT_FROM).contains(&h) => Sky::Night,
        h if h < 7.45 => Sky::Dawn,
        h if h < 12.0 => Sky::Morning,
        h if h < 17.0 => Sky::Afternoon,
        h if h < 19.0 => Sky::Golden,
        _ => Sky::Dusk,
    }
}

/// How far the moon is on its way over the night, 0 to 1. By day it is where
/// it went out or comes in.
pub fn moon(hour: f32) -> f32 {
    let night = NIGHT_TO + 24.0 - NIGHT_FROM;
    let since = (hour - NIGHT_FROM).rem_euclid(24.0);
    if since <= night { since / night } else { f32::from(hour < 13.0) }
}

/// "Good evening, Eli", by the first of `name`'s words, or without it.
pub fn greeting(hour: f32, name: &str) -> String {
    let (says, end) = match hour {
        h if !(4.5..22.0).contains(&h) => ("Still up", "?"),
        h if h < 12.0 => ("Good morning", ""),
        h if h < 17.0 => ("Good afternoon", ""),
        _ => ("Good evening", ""),
    };
    match name.split_whitespace().next() {
        Some(first) => format!("{says}, {first}{end}"),
        None => format!("{says}{end}"),
    }
}

/// The longest greeting `name` gets: they are all sized to fit as it does,
/// so none is of another size than the one before.
pub fn longest(name: &str) -> String {
    greeting(13.0, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sky_has_its_hours() {
        let at = |h: f32| sky(h);
        assert_eq!([at(0.0), at(5.74), at(23.99), at(20.65)], [Sky::Night; 4]);
        assert_eq!([at(5.75), at(7.45), at(12.0)], [Sky::Dawn, Sky::Morning, Sky::Afternoon]);
        assert_eq!([at(17.0), at(19.0), at(20.6)], [Sky::Golden, Sky::Dusk, Sky::Dusk]);
    }

    #[test]
    fn the_moon_crosses_the_night_once() {
        assert_eq!(moon(20.65), 0.0);
        assert!((moon(1.2) - 0.5).abs() < 0.01);
        assert!((moon(5.75) - 1.0).abs() < 0.001);
        // Where it went out, and where it comes in.
        assert_eq!((moon(9.0), moon(18.0)), (1.0, 0.0));
    }

    #[test]
    fn no_greeting_is_longer_than_the_longest() {
        for name in ["", "Ada"] {
            assert!((0..24).all(|h| greeting(h as f32, name).len() <= longest(name).len()));
        }
    }

    #[test]
    fn greets_by_first_name() {
        assert_eq!(greeting(9.0, "Ada Lovelace"), "Good morning, Ada");
        assert_eq!(greeting(14.0, ""), "Good afternoon");
        assert_eq!(greeting(19.0, "Ada"), "Good evening, Ada");
        assert_eq!(greeting(22.0, "Ada"), "Still up, Ada?");
        assert_eq!(greeting(4.4, " "), "Still up?");
    }
}
