//! Errors in plain words. The core keeps technical ones (a link, an HTTP
//! status, a parser's complaint), which its own checks read, such as
//! `innertube::unreachable`; each app passes what it is about to show
//! through [`plain`]. The original goes to the log.

/// How a request that never got an answer starts, and who didn't answer.
const UNREACHED: [(&str, &str); 13] = [
    ("network error: ", "YouTube Music"),
    ("network: ", "YouTube"),
    ("couldn't reach the tonearm server: ", "Tonearm's server"),
    ("could not reach spotify: ", "Spotify"),
    ("spotify refused the sign in: ", "Spotify"),
    ("could not fetch the spotify secret list: ", "Spotify"),
    ("could not open the jam link: ", "Spotify"),
    ("could not reach github: ", "GitHub"),
    ("last.fm is unreachable: ", "Last.fm"),
    ("download failed: ", "the download"),
    ("stream failed: dns", "YouTube"),
    ("stream failed: connection", "YouTube"),
    ("stream failed: network", "YouTube"),
];

/// How an answer that was no use starts, and whose it was. Checked after
/// `UNREACHED`, so what is left of "Stream failed" is YouTube refusing.
const REFUSED: [(&str, &str); 14] = [
    ("youtube music answered with http ", "YouTube Music"),
    ("youtube answered with http ", "YouTube"),
    ("github answered with http ", "GitHub"),
    ("the server answered ", "Tonearm's server"),
    ("spotify would not ", "Spotify"),
    ("spotify answered ", "Spotify"),
    ("spotify's ", "Spotify"),
    ("stream failed: ", "YouTube"),
    ("player answered http ", "YouTube"),
    ("link answered http ", "YouTube"),
    ("bad response: ", "YouTube Music"),
    ("bad answer from github: ", "GitHub"),
    ("failed to read json: ", ""),
    ("cannot decode this track: ", "YouTube"),
];

/// What only a library or the system would say.
const TECHNICAL: [&str; 12] = [
    "http://", "https://", "status code ", "os error ", "dns failed", "connection failed", "network error", "bad status",
    "timed out", "tls", "io error", "at line ",
];

/// A device's own reason, in brackets after words that say enough.
const BRACKETED: [&str; 5] =
    ["cannot reach the device", "refused a secure connection", "lost the connection", "couldn't start the player", "couldn't play the stream"];

/// How a message says the network could not be reached.
const NETWORK: [&str; 14] = [
    "network error", "dns failed", "unable to resolve", "timed out", "timeout", "unreachable", "connection refused",
    "connection reset", "could not reach", "couldn't reach", "can't reach", "no address associated", "failed to connect", "network is",
];

pub fn is_network(message: &str) -> bool {
    let low = message.to_ascii_lowercase();
    NETWORK.iter().any(|says| low.contains(says))
}

/// What stands in the place of a page that couldn't load, over Try again.
#[derive(Clone, PartialEq, Debug)]
pub struct CannotLoad {
    pub title: &'static str,
    pub line: String,
    /// Offers Downloads too, as they play without a connection.
    pub downloads: bool,
}

pub fn cannot_load(message: &str, online: bool) -> CannotLoad {
    if online {
        return CannotLoad { title: "Couldn't load this page", line: plain(message), downloads: is_network(message) };
    }
    CannotLoad {
        title: "You're offline",
        line: "Check your connection. This page loads by itself once you're back online, and songs you've downloaded still play.".into(),
        downloads: true,
    }
}

/// `message` as people can read it. What already is comes back as it was,
/// and so does anything before the technical part: "Couldn't rename the
/// playlist: Network error: https://…" keeps its start.
pub fn plain(message: &str) -> String {
    let said = put_plainly(message);
    if said != message {
        crate::audio::note(&format!("shown as \"{said}\": {}", without_queries(message)));
    }
    said
}

/// A failed song's reason in the little room under the seek bar: what
/// happened, without what follows from it or what to do.
pub fn short(message: &str) -> &str {
    let first = message.split(". ").next().unwrap_or(message);
    let first = first.split(", so ").next().unwrap_or(first).trim_end_matches('.');
    if first.is_empty() { "Couldn't play this song" } else { first }
}

fn put_plainly(message: &str) -> String {
    // Only ASCII changes case, so places in one are places in the other.
    let low = message.to_ascii_lowercase();
    // Android's words for it, then Windows'.
    if ["no space left on device", "not enough space on the disk"].iter().any(|full| low.contains(full)) {
        return "Your storage is full. Free up some space, then try again.".into();
    }
    if low.contains("(os error 5)") || low.contains("(os error 13)") {
        return "Tonearm can't save to its folder. Check that it's allowed to change files there, then try again.".into();
    }
    if low.contains("invalid peer certificate") && ["expired", "not valid yet", "notvalidyet"].iter().any(|why| low.contains(why)) {
        return "Couldn't connect securely. Check that this device's date and time are right.".into();
    }
    if let Some((at, end, who)) = first(&low, &UNREACHED) {
        let said = match status(&low[end..]) {
            Some(_) if low[at..].starts_with("spotify refused") => "Spotify refused the sign in. Connect it again in Settings.".into(),
            Some(code) => not_working(who, code),
            None => format!("Couldn't reach {who}. Check your internet connection."),
        };
        return after(&message[..at], &said);
    }
    if let Some((at, end, who)) = first(&low, &REFUSED).filter(|&(at, end, who)| who != "Spotify" || spotify_failed(&low[at..], end - at)) {
        return after(&message[..at], &not_working(who, number(&low[end..]).unwrap_or(0)));
    }
    if let Some(says) = BRACKETED.iter().find_map(|says| low.find(says).map(|at| at + says.len())) {
        if low[says..].starts_with(" (") {
            return format!("{}.", &message[..says]);
        }
    }
    if let Some(at) = TECHNICAL.iter().filter_map(|t| find_word(&low, t)).min() {
        // Back to the start of the sentence the technical part is in.
        let from = low[..at].rfind(": ").map_or(0, |i| i + 2);
        return after(&message[..from], "Something went wrong. Try again in a moment.");
    }
    message.to_string()
}

/// "Spotify's" and "Spotify answered" also start plain sentences: only the
/// ones with a status or a query's own failure are technical.
fn spotify_failed(text: &str, skip: usize) -> bool {
    let rest = &text[skip..];
    number(rest).is_some()
        || rest.contains(" answered ")
        || rest.contains(" failed: ")
        || rest.contains(" sent nothing")
        || rest.contains("not json")
        || rest.ends_with(')')
}

/// The first of `starts` in `text`, at its start or after "x: " or "x. ":
/// where it is, where it ends, and whose it is.
fn first(text: &str, starts: &[(&str, &'static str)]) -> Option<(usize, usize, &'static str)> {
    starts
        .iter()
        .filter_map(|&(start, who)| {
            text.match_indices(start)
                .map(|(at, _)| at)
                .find(|&at| at == 0 || text[..at].ends_with(": ") || text[..at].ends_with(". "))
                .map(|at| (at, at + start.len(), who))
        })
        .min_by_key(|&(at, ..)| at)
}

/// `needle` not in the middle of a word, so "tls" isn't found in "Atlsson".
fn find_word(text: &str, needle: &str) -> Option<usize> {
    text.match_indices(needle)
        .map(|(at, _)| at)
        .find(|&at| !text[..at].ends_with(|c: char| c.is_alphanumeric()) && !text[at + needle.len()..].starts_with(|c: char| needle.ends_with(char::is_alphanumeric) && c.is_alphanumeric()))
}

fn status(text: &str) -> Option<u32> {
    number(&text[text.find("status code ")? + "status code ".len()..])
}

fn number(text: &str) -> Option<u32> {
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    text[..digits].parse().ok()
}

fn not_working(who: &str, code: u32) -> String {
    match (who, code) {
        ("", _) => "Something went wrong. Try again in a moment.".into(),
        ("the download", _) => "The download didn't work. Try again in a moment.".into(),
        (_, 429) => format!("{who} is busy. Try again in a minute."),
        _ => format!("{who} isn't answering properly. Try again in a moment."),
    }
}

/// `said` after what came before the technical part, as sentences.
fn after(before: &str, said: &str) -> String {
    let before = before.trim_end().trim_end_matches([':', '.']);
    if before.is_empty() { said.to_string() } else { format!("{before}. {said}") }
}

/// Links without what follows their "?": it can hold a key or a name.
fn without_queries(message: &str) -> String {
    message
        .split(' ')
        .map(|word| match word.split_once('?') {
            Some((link, rest)) if link.contains("://") => {
                format!("{link}{}", if rest.ends_with(':') { ":" } else { "" })
            }
            _ => word.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DNS: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false: Dns Failed: resolve dns name 'music.youtube.com:443': failed to lookup address information: No address associated with hostname";

    #[test]
    fn a_full_disk_is_named() {
        for says in ["No space left on device (os error 28)", "There is not enough space on the disk. (os error 112)"] {
            assert_eq!(put_plainly(says), "Your storage is full. Free up some space, then try again.");
        }
    }

    #[test]
    fn no_connection_says_who_and_what_to_do() {
        for (start, who) in [
            ("Network error: ", "YouTube Music"),
            ("Couldn't reach the Tonearm server: ", "Tonearm's server"),
            ("Could not reach Spotify: ", "Spotify"),
            ("Could not reach GitHub: ", "GitHub"),
            ("Last.fm is unreachable: ", "Last.fm"),
            ("Spotify refused the sign in: ", "Spotify"),
        ] {
            assert_eq!(put_plainly(&format!("{start}{DNS}")), format!("Couldn't reach {who}. Check your internet connection."));
        }
        assert_eq!(put_plainly("Stream failed: Dns Failed"), "Couldn't reach YouTube. Check your internet connection.");
        assert_eq!(put_plainly("Stream failed: the connection dropped (TimedOut)"), "YouTube isn't answering properly. Try again in a moment.");
    }

    #[test]
    fn what_came_before_stays() {
        assert_eq!(
            put_plainly(&format!("Could not copy Road trip: Network error: {DNS}")),
            "Could not copy Road trip. Couldn't reach YouTube Music. Check your internet connection."
        );
        assert_eq!(
            put_plainly("Couldn't download Hello: Stream failed: YouTube refused the link (403)"),
            "Couldn't download Hello. YouTube isn't answering properly. Try again in a moment."
        );
    }

    #[test]
    fn a_status_is_no_missing_connection() {
        assert_eq!(put_plainly("YouTube Music answered with HTTP 500"), "YouTube Music isn't answering properly. Try again in a moment.");
        assert_eq!(put_plainly("The server answered 429"), "Tonearm's server is busy. Try again in a minute.");
        assert_eq!(
            put_plainly("Network error: https://www.youtube.com/x: status code 403"),
            "YouTube Music isn't answering properly. Try again in a moment."
        );
        assert_eq!(put_plainly("Spotify refused the sign in: https://x.com: status code 401"), "Spotify refused the sign in. Connect it again in Settings.");
        assert_eq!(put_plainly("Spotify's profileAttributes answered 502"), "Spotify isn't answering properly. Try again in a moment.");
    }

    #[test]
    fn anything_technical_is_caught() {
        for raw in [
            DNS,
            "Failed to read JSON: expected value at line 1 column 1",
            "Bad response: EOF while parsing",
            "An existing connection was forcibly closed (os error 10054)",
        ] {
            let said = put_plainly(raw);
            assert!(said.ends_with("Try again in a moment."), "{said}");
            assert!(!said.contains("http") && !said.contains("os error") && !said.contains("line"), "{said}");
        }
        assert_eq!(put_plainly("Couldn't connect to TV: cannot reach the device (TimedOut)"), "Couldn't connect to TV: cannot reach the device.");
    }

    #[test]
    fn plain_words_stay_as_they_are() {
        for said in [
            "",
            "Added Timeout to the queue",
            "Added Network Errors to Road trip",
            "Saved Atlsson",
            "Spotify's playlists show in Library",
            "Can't reach YouTube. Check your internet connection.",
            "YouTube Music rejected the sign in. Sign in again in Settings.",
            "Last.fm: Invalid API key",
            "That username is taken",
        ] {
            assert_eq!(put_plainly(said), said);
        }
        // Twice changes nothing more.
        for raw in [format!("Network error: {DNS}"), "The server answered 500".into(), DNS.into(), "Download failed: x".into()] {
            let once = put_plainly(&raw);
            assert_eq!(put_plainly(&once), once);
        }
    }

    #[test]
    fn a_reason_is_cut_to_what_happened() {
        assert_eq!(short("Can't reach YouTube. Check your internet connection."), "Can't reach YouTube");
        assert_eq!(short("YouTube has an age limit on this song, so it can't play here."), "YouTube has an age limit on this song");
        assert_eq!(short("This song isn't available on YouTube."), "This song isn't available on YouTube");
        assert_eq!(short(""), "Couldn't play this song");
    }

    #[test]
    fn a_page_offers_downloads_without_a_connection() {
        assert_eq!(cannot_load("anything", false).title, "You're offline");
        assert!(cannot_load("anything", false).downloads);
        let unreached = cannot_load(&format!("Network error: {DNS}"), true);
        assert!(unreached.downloads && unreached.line.starts_with("Couldn't reach YouTube Music"));
        assert!(!cannot_load("The server answered 500", true).downloads);
    }

    #[test]
    fn the_log_keeps_no_keys() {
        let said = without_queries("Last.fm is unreachable: https://ws.audioscrobbler.com/2.0/?api_key=abc&user=me: Dns Failed");
        assert_eq!(said, "Last.fm is unreachable: https://ws.audioscrobbler.com/2.0/: Dns Failed");
    }
}
