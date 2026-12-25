//! Holiday themes: Tonearm dresses up by itself for a holiday and back
//! again after it, by the server's clock and this device's time zone, so
//! turning the device's clock doesn't bring one on. The website goes by the
//! visitor's own (site/public/season.js).

use crate::store;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Utc};

/// Where the switch is kept, in the store and in the account.
pub const KEY: &str = "holiday-themes";

/// How many seconds the server's clock is ahead of this device's, kept only
/// where the two are apart.
const AHEAD: &str = "clock-ahead";

/// Clocks this close, in seconds, count as the same.
const CLOSE: i64 = 600;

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
    themes() && is_christmas((Utc::now() + ahead()).with_timezone(&Local).date_naive())
}

fn ahead() -> Duration {
    store::load(AHEAD).and_then(|s| s.parse().ok()).and_then(Duration::try_seconds).unwrap_or_default()
}

/// Takes the time from a server's answer, so the season needs no request of
/// its own. Until one comes, and offline, the device's clock does.
pub(crate) fn note_time(answer: &ureq::Response) {
    let Some(ahead) = answer.header("date").and_then(|date| seconds_ahead(date, Utc::now())) else { return };
    let known = store::load(AHEAD).and_then(|s| s.parse().ok()).unwrap_or(0);
    if (ahead - known).abs() <= CLOSE {
        return;
    }
    if ahead.abs() <= CLOSE {
        store::clear(AHEAD);
    } else {
        let _ = store::save(AHEAD, &ahead.to_string());
    }
}

fn seconds_ahead(date: &str, here: DateTime<Utc>) -> Option<i64> {
    Some((DateTime::parse_from_rfc2822(date).ok()?.with_timezone(&Utc) - here).num_seconds())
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

    #[test]
    fn a_turned_clock_is_told_by_the_servers() {
        let turned = "2026-12-20T03:00:00Z".parse().unwrap();
        let ahead = seconds_ahead("Mon, 20 Jul 2026 03:00:00 GMT", turned).unwrap();
        let real = turned + Duration::seconds(ahead);
        assert!(!is_christmas(real.date_naive()));
        assert_eq!(seconds_ahead("not a date", turned), None);
    }
}
