//! Small pieces of text both apps show the same way: a song's clock and how
//! long ago something happened.

/// A length or place in a song as "m:ss", from milliseconds: "3:05",
/// "61:00". Negative is read as 0.
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// [`clock`] from seconds, as the desktop counts them.
pub fn clock_seconds(seconds: f32) -> String {
    clock((seconds.max(0.0) * 1000.0) as i64)
}

/// A song's listed length, "3:12" or "1:02:03", in whole seconds: the
/// other way from [`clock`]. None when it isn't a length.
pub fn clock_parse(text: &str) -> Option<u32> {
    text.trim()
        .split(':')
        .try_fold(0u32, |total, part| part.trim().parse::<u32>().ok().map(|n| total * 60 + n))
}

/// "just now", "5 minutes ago", "1 hour ago", "3 days ago", from a time in
/// milliseconds since 1970.
pub fn ago(millis: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    ago_seconds(((now - millis) / 1000).max(0))
}

/// [`ago`] from how many seconds have passed.
pub fn ago_seconds(seconds: i64) -> String {
    let count = |n: i64, word: &str| format!("{n} {word}{} ago", if n == 1 { "" } else { "s" });
    match seconds {
        ..=89 => "just now".to_string(),
        90..=3599 => count(seconds / 60, "minute"),
        3600..=86399 => count(seconds / 3600, "hour"),
        _ => count(seconds / 86400, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(-5000), "0:00");
        assert_eq!(clock(65_999), "1:05");
        assert_eq!(clock(3_660_000), "61:00");
        assert_eq!(clock_seconds(321.7), "5:21");
        assert_eq!(clock_seconds(-1.0), "0:00");
    }

    #[test]
    fn clocks_read_back() {
        assert_eq!(clock_parse("3:12"), Some(192));
        assert_eq!(clock_parse(" 1:02:03 "), Some(3723));
        assert_eq!(clock_parse("45"), Some(45));
        assert_eq!(clock_parse(""), None);
        assert_eq!(clock_parse("Live"), None);
    }

    #[test]
    fn agos() {
        assert_eq!(ago_seconds(0), "just now");
        assert_eq!(ago_seconds(89), "just now");
        assert_eq!(ago_seconds(90), "1 minute ago");
        assert_eq!(ago_seconds(300), "5 minutes ago");
        assert_eq!(ago_seconds(3600), "1 hour ago");
        assert_eq!(ago_seconds(7300), "2 hours ago");
        assert_eq!(ago_seconds(86400), "1 day ago");
        assert_eq!(ago_seconds(3 * 86400), "3 days ago");
    }
}
