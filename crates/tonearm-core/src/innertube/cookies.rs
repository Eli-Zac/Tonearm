//! Keeps a signed-in cookie header current.
//!
//! Google changes a session's cookies as it is used: answers carry
//! `Set-Cookie` headers, and a browser asks for fresh ones every ten
//! minutes or so (`RotateCookies`). A copy that never takes either in falls
//! behind and is signed out. This file holds the pure parts: merging
//! `Set-Cookie` headers into a `Cookie:` header, and building and reading
//! the rotation request. `Client` does the requests.
//!
//! The rotation is what music.youtube.com does in a hidden frame: it loads
//! `RotateCookiesPage`, reads the id the page starts its script with, and
//! posts it to `RotateCookies`. The answer's cookies replace the old ones,
//! and the answer says how long to wait before the next rotation.
//!
//! A session must only be rotated by its one holder. Two holders rotating
//! the same session sign each other out, so a cookie pasted from a browser
//! is never rotated, only one Tonearm signed in itself.

use std::time::Duration;

/// The page whose script starts a rotation, as music.youtube.com frames it.
pub const ROTATE_PAGE: &str =
    "https://accounts.youtube.com/RotateCookiesPage?origin=https://music.youtube.com&yt_pid=1";
/// Where the rotation is posted.
pub const ROTATE_URL: &str = "https://accounts.youtube.com/RotateCookies";
/// The origin the rotation is posted from.
pub const ROTATE_ORIGIN: &str = "https://accounts.youtube.com";

/// The least time between two rotations. Google answers a second rotation
/// within it with HTTP 429.
pub const ROTATE_EVERY: Duration = Duration::from_secs(10 * 60);
/// The longest wait after rotations that failed.
pub const ROTATE_MAX_WAIT: Duration = Duration::from_secs(60 * 60);

/// One `Set-Cookie` header, as far as a `Cookie:` header cares.
#[derive(Debug, PartialEq)]
struct SetCookie {
    name: String,
    value: String,
    /// Set to expire, or emptied: the cookie is to go.
    removed: bool,
}

/// Reads a `Set-Cookie` header. None for one that is not for YouTube,
/// such as a google.com cookie, or that cannot be read.
fn parse_set_cookie(line: &str, now: u64) -> Option<SetCookie> {
    let mut parts = line.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let value = value.trim().trim_matches('"');
    let mut removed = value.is_empty();
    for attribute in parts {
        let (key, attr) = attribute.split_once('=').unwrap_or((attribute, ""));
        let attr = attr.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = attr.trim_start_matches('.').to_ascii_lowercase();
                if domain != "youtube.com" && !domain.ends_with(".youtube.com") {
                    return None;
                }
            }
            "max-age" => {
                if attr.parse::<i64>().is_ok_and(|age| age <= 0) {
                    removed = true;
                }
            }
            "expires" => {
                if http_date(attr).is_some_and(|at| at <= now) {
                    removed = true;
                }
            }
            _ => {}
        }
    }
    Some(SetCookie {
        name: name.to_string(),
        value: value.to_string(),
        removed,
    })
}

/// Seconds since 1970 of an HTTP date: "Thu, 01-Jan-1970 00:00:10 GMT" or
/// "Thu, 01 Jan 1970 00:00:10 GMT".
fn http_date(text: &str) -> Option<u64> {
    let text = text.split_once(',').map_or(text, |(_, rest)| rest);
    let text = text.replace('-', " ");
    let mut words = text.split_whitespace();
    let day: u64 = words.next()?.parse().ok()?;
    let month = match words.next()?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = words.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let mut clock = words.next()?.split(':').map(|n| n.parse::<u64>().ok());
    let (h, m, s) = (clock.next()??, clock.next()??, clock.next()??);
    // Days from the civil date, after Howard Hinnant's algorithm.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().map(|d| d * 86_400 + h * 3600 + m * 60 + s)
}

/// The cookie header with the `Set-Cookie` headers of an answer taken in:
/// cookies it sets again get their new value in place, new ones go at the
/// end, and ones it expires are dropped. `now` is seconds since 1970.
pub fn merge(cookie: &str, set_cookies: &[&str], now: u64) -> String {
    let mut pairs: Vec<(String, String)> = cookie
        .split(';')
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    for set in set_cookies.iter().filter_map(|line| parse_set_cookie(line, now)) {
        let at = pairs.iter().position(|(name, _)| *name == set.name);
        match (at, set.removed) {
            (Some(i), true) => {
                pairs.remove(i);
            }
            (Some(i), false) => pairs[i].1 = set.value,
            (None, false) => pairs.push((set.name, set.value)),
            (None, true) => {}
        }
    }
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The names of the cookies whose values differ between two headers, for
/// logs that must not show the values themselves.
pub fn changed_names(before: &str, after: &str) -> Vec<String> {
    let pairs = |c: &str| -> Vec<(String, String)> {
        c.split(';')
            .filter_map(|p| p.trim().split_once('=').map(|(n, v)| (n.to_string(), v.to_string())))
            .collect()
    };
    let (before, after) = (pairs(before), pairs(after));
    let mut names: Vec<String> = after
        .iter()
        .filter(|pair| !before.contains(pair))
        .map(|(n, _)| n.clone())
        .collect();
    for (name, _) in &before {
        if !after.iter().any(|(n, _)| n == name) {
            names.push(format!("-{name}"));
        }
    }
    names
}

/// The id the rotation page starts its script with: `init('-1234...')`.
pub fn rotation_id(page: &str) -> Option<&str> {
    let start = page.find("init('")? + "init('".len();
    let rest = &page[start..];
    let end = rest.find('\'')?;
    let id = &rest[..end];
    let digits = id.strip_prefix('-').unwrap_or(id);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// The body of the rotation post: the page's id as the page's script sends
/// it. Without an id, the fixed body other clients send, which Google also
/// accepts.
pub fn rotation_body(id: Option<&str>) -> String {
    match id {
        Some(id) => format!("[null,\"{id}\",1]"),
        None => "[000,\"-0000000000000000000\"]".to_string(),
    }
}

/// How long the rotation answer says to wait before the next one. The
/// answer is JSON after a `)]}'` line: `[["identity.hfcr",600],...]`.
pub fn next_interval(answer: &str) -> Option<Duration> {
    let json = answer.trim_start().strip_prefix(")]}'").unwrap_or(answer);
    let value: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    let seconds = value.get(0)?.get(1)?.as_f64()?;
    (seconds > 0.0 && seconds.is_finite()).then(|| Duration::from_secs_f64(seconds))
}

/// The wait before the next rotation: what the answer asked for, never
/// below `ROTATE_EVERY`; after failures, doubling up to `ROTATE_MAX_WAIT`.
pub fn rotation_wait(asked: Option<Duration>, failures: u32) -> Duration {
    if failures > 0 {
        let doubled = ROTATE_EVERY.saturating_mul(1 << failures.min(6));
        return doubled.min(ROTATE_MAX_WAIT);
    }
    asked.unwrap_or(ROTATE_EVERY).clamp(ROTATE_EVERY, ROTATE_MAX_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-28 00:00:00 UTC.
    const NOW: u64 = 1_795_824_000;

    #[test]
    fn reads_http_dates() {
        assert_eq!(http_date("Thu, 01-Jan-1970 00:00:10 GMT"), Some(10));
        assert_eq!(http_date("Sat, 28 Nov 2026 00:00:00 GMT"), Some(NOW));
        assert_eq!(http_date("Sun, 29-Nov-26 00:00:01 GMT"), Some(NOW + 86_401));
        assert_eq!(http_date("soon"), None);
    }

    #[test]
    fn merging_updates_adds_and_drops() {
        let cookie = "SID=a; __Secure-1PSIDTS=old; SAPISID=s; SIDCC=c1; LOGIN_INFO=l";
        let merged = merge(
            cookie,
            &[
                "__Secure-1PSIDTS=new; Domain=.youtube.com; Path=/; Expires=Sun, 28-Nov-2027 00:00:00 GMT; Secure; HttpOnly",
                "__Secure-3PSIDTS=new3; Domain=.youtube.com; Path=/; Secure; HttpOnly; SameSite=none",
                "SIDCC=c2; expires=Sun, 28-Nov-2027 00:00:00 GMT; path=/; domain=.youtube.com",
                "LOGIN_INFO=; Max-Age=0; Domain=.youtube.com",
                "VISITOR_INFO1_LIVE=; Domain=.youtube.com; Expires=Thu, 01-Jan-1970 00:00:10 GMT",
            ],
            NOW,
        );
        assert_eq!(
            merged,
            "SID=a; __Secure-1PSIDTS=new; SAPISID=s; SIDCC=c2; __Secure-3PSIDTS=new3"
        );
    }

    #[test]
    fn expired_dates_drop_cookies_even_with_a_value() {
        let merged = merge(
            "SID=a; YSC=y",
            &["YSC=gone; Domain=.youtube.com; Expires=Thu, 01-Jan-1970 00:00:10 GMT"],
            NOW,
        );
        assert_eq!(merged, "SID=a");
    }

    #[test]
    fn cookies_for_other_sites_are_left_out() {
        let merged = merge(
            "SID=a",
            &[
                "SID=b; Domain=.google.com; Path=/",
                "NID=n; Domain=google.com",
                "PREF=p; Domain=music.youtube.com",
                "HSID=h",
            ],
            NOW,
        );
        assert_eq!(merged, "SID=a; PREF=p; HSID=h");
    }

    #[test]
    fn nothing_set_changes_nothing() {
        let cookie = "SID=a; SAPISID=s";
        assert_eq!(merge(cookie, &[], NOW), cookie);
        assert_eq!(merge(cookie, &["garbage", "=x"], NOW), cookie);
        assert_eq!(merge("SID=a;  SAPISID=s ; ", &[], NOW), cookie);
    }

    #[test]
    fn changed_names_hide_values() {
        let names = changed_names("SID=a; SIDCC=1; YSC=y", "SID=a; SIDCC=2; NEW=n");
        assert_eq!(names, vec!["SIDCC", "NEW", "-YSC"]);
    }

    #[test]
    fn finds_the_rotation_id() {
        let page = "<html><script nonce=\"x\">(function(){var a=1;})();init('-6823946287129832651', 'https://music.youtube.com', 600);</script>";
        assert_eq!(rotation_id(page), Some("-6823946287129832651"));
        assert_eq!(rotation_id("init('12345')"), Some("12345"));
        assert_eq!(rotation_id("init('abc')"), None);
        assert_eq!(rotation_id("<html></html>"), None);
    }

    #[test]
    fn builds_the_rotation_body() {
        assert_eq!(rotation_body(Some("-682")), "[null,\"-682\",1]");
        assert_eq!(rotation_body(None), "[000,\"-0000000000000000000\"]");
    }

    #[test]
    fn reads_the_next_interval() {
        let answer = ")]}'\n\n[[\"identity.hfcr\",600],[\"di\",42]]";
        assert_eq!(next_interval(answer), Some(Duration::from_secs(600)));
        assert_eq!(next_interval(")]}'\n[[\"identity.hfcr\",0]]"), None);
        assert_eq!(next_interval("not json"), None);
        assert_eq!(next_interval("[[\"identity.hfcr\",900]]"), Some(Duration::from_secs(900)));
    }

    #[test]
    fn rotations_wait_at_least_ten_minutes() {
        assert_eq!(rotation_wait(None, 0), ROTATE_EVERY);
        assert_eq!(rotation_wait(Some(Duration::from_secs(5)), 0), ROTATE_EVERY);
        assert_eq!(rotation_wait(Some(Duration::from_secs(900)), 0), Duration::from_secs(900));
        assert_eq!(rotation_wait(None, 1), Duration::from_secs(20 * 60));
        assert_eq!(rotation_wait(None, 2), Duration::from_secs(40 * 60));
        assert_eq!(rotation_wait(None, 9), ROTATE_MAX_WAIT);
    }
}
