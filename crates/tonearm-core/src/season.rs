//! Holiday themes: Tonearm dresses up by itself for a holiday and back
//! again after it, by this device's own clock. The website does the same
//! (site/public/season.js).

use crate::store;
use chrono::{Datelike, NaiveDate};

/// Where the switch is kept, in the store and in the account.
pub const KEY: &str = "holiday-themes";

/// Whether Tonearm may dress up for holidays. On unless turned off.
pub fn themes() -> bool {
    store::load_switch(KEY, true)
}

pub fn set_themes(on: bool) {
    store::save_switch(KEY, on);
}

/// Whether to be dressed for Christmas now. Cheap, so an app can ask again
/// whenever it comes back into view and catch the day changing.
pub fn christmas() -> bool {
    themes() && is_christmas(chrono::Local::now().date_naive())
}

/// All of December.
fn is_christmas(day: NaiveDate) -> bool {
    day.month() == 12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn christmas_is_december() {
        let on = |month, day| is_christmas(NaiveDate::from_ymd_opt(2026, month, day).unwrap());
        assert!(!on(11, 30));
        assert!(on(12, 1));
        assert!(on(12, 25));
        assert!(on(12, 31));
        assert!(!on(1, 1));
    }
}
