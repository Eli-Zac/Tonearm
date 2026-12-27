//! The small word before a song's line saying which recording it is: REMIX,
//! LIVE or COVER, as YouTube Music's app marks some uploads. The web service
//! doesn't send those, so it is read from the title, where nearly every such
//! song says so, and from its album ("MTV Unplugged in New York").
//!
//! The same words name songs of their own ("Live Forever", "Cover Me Up"), so
//! they only count in a note on the title: in brackets, after a dash, or as
//! "Live at …".

use crate::innertube::model::{Item, Kind};

/// The song's mark, or "" for the usual recording and anything not a song.
pub fn version(item: &Item) -> &'static str {
    if item.kind != Kind::Song || item.episode {
        return "";
    }
    let marked = of_title(&item.title);
    let live_album = || item.album.as_ref().is_some_and(|(name, _)| is_live_album(name));
    if marked.is_empty() && live_album() { "LIVE" } else { marked }
}

fn of_title(title: &str) -> &'static str {
    let (main, notes) = notes_of(title);
    let any = |is: fn(&[&str], bool) -> bool| notes.iter().any(|note| is(&words(&note.text), note.bracketed));
    let main = main.to_lowercase();
    let main = words(&main);
    if any(is_remix) || title.to_lowercase().starts_with("nightcore ") || main.len() > 1 && matches!(main.last(), Some(&"remix" | &"rmx" | &"refix" | &"refixed")) {
        "REMIX"
    } else if any(is_cover) || main.len() > 2 && is_cover(&main, false) {
        "COVER"
    } else if any(is_live) || main.windows(2).skip(1).any(|w| matches!(w, ["live", "at" | "from"])) {
        "LIVE"
    } else {
        ""
    }
}

struct Note {
    text: String,
    bracketed: bool,
}

/// A title's own words, and its notes in lower case: what is in brackets, and
/// what follows a dash.
fn notes_of(title: &str) -> (String, Vec<Note>) {
    let mut main = String::new();
    let mut notes = Vec::new();
    let mut inside = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                inside.push(' ');
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    notes.push(Note { text: std::mem::take(&mut inside).to_lowercase(), bracketed: true });
                }
            }
            _ if depth > 0 => inside.push(c),
            _ => main.push(c),
        }
    }
    let main = main.replace(['–', '—'], "-");
    let mut parts = main.split(" - ").map(str::to_string);
    let first = parts.next().unwrap_or_default();
    let tails: Vec<String> = parts.collect();
    notes.extend(tails.iter().map(|text| Note { text: text.to_lowercase(), bracketed: false }));
    // "Artist - Song remix" has its own words after the dash.
    (tails.last().cloned().unwrap_or(first), notes)
}

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’').filter(|w| !w.is_empty()).collect()
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

fn is_remix(note: &[&str], bracketed: bool) -> bool {
    if note.contains(&"remix") || note.contains(&"remixed") || note.contains(&"rmx") {
        // "Remix to Ignition" after a dash is a song's own name.
        return bracketed || note.last().is_some_and(|w| w.starts_with("rem") || *w == "rmx") || note.first() != Some(&"remix");
    }
    // The song made slower or faster by someone else, or into another.
    let says = |phrase: &[&str]| note.windows(phrase.len()).any(|w| w == phrase);
    const WORDS: [&str; 7] = ["slowed", "nightcore", "mashup", "bootleg", "refix", "refixed", "choppednotslopped"];
    const PHRASES: [&[&str]; 6] =
        [&["mash", "up"], &["sped", "up"], &["speed", "up"], &["chopped", "screwed"], &["chopped", "and", "screwed"], &["chopped", "not", "slopped"]];
    if WORDS.iter().any(|w| note.contains(w)) || PHRASES.iter().any(|p| says(p)) {
        return true;
    }
    // Someone's mix, but not the song's own in another cut or sound.
    const OWN: [&str; 22] = [
        "original", "radio", "album", "extended", "single", "stereo", "mono", "main", "the", "video", "full", "atmos", "clean",
        "explicit", "short", "long", "live", "tv", "film", "movie", "12", "7",
    ];
    matches!(note, [.., by, "mix" | "edit" | "flip" | "rework"] if bracketed && !OWN.contains(by) && !is_number(by))
}

fn is_cover(note: &[&str], bracketed: bool) -> bool {
    const NOT: [&str; 11] = ["my", "your", "the", "a", "under", "for", "take", "album", "his", "her", "our"];
    let Some(at) = note.iter().position(|w| *w == "cover") else {
        let says = |phrase: &[&str]| note.windows(phrase.len()).any(|w| w == phrase);
        return bracketed
            && (says(&["originally", "performed", "by"]) || says(&["in", "the", "style", "of"]) || says(&["made", "famous", "by"]));
    };
    let before = at.checked_sub(1).map(|i| note[i]);
    if before.is_some_and(|w| NOT.contains(&w)) {
        return false;
    }
    match note.get(at + 1) {
        None => bracketed || before.is_some(),
        Some(next) => matches!(*next, "by" | "of" | "version" | "song"),
    }
}

fn is_live(note: &[&str], bracketed: bool) -> bool {
    // "(SiriusXM Session)": played for a station. "Sessions" names albums too.
    if note.contains(&"unplugged") || bracketed && note.len() > 1 && note.last() == Some(&"session") {
        return true;
    }
    note.iter().enumerate().filter(|(_, w)| **w == "live").any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| note[i]);
        let plain_before = before.is_none_or(|w| {
            is_number(w) || matches!(w, "acoustic" | "official" | "unplugged" | "recorded" | "performed" | "video" | "version" | "hd" | "4k" | "hq" | "and")
        });
        match (note.get(at + 1), note.get(at + 2)) {
            (None, _) => plain_before,
            (Some(next), after) => match *next {
                "at" | "from" | "version" | "session" | "sessions" | "performance" | "performed" | "acoustic" | "video" | "edit" | "mtv" | "bbc"
                | "recording" | "concert" | "audio" | "unplugged" | "tour" | "official" | "hd" | "4k" | "hq" | "remastered" | "medley" => true,
                // "Live in Paris", not "Live in the Moment".
                "in" | "on" => bracketed && after.is_some() || after.is_some_and(|w| !matches!(*w, "the" | "my" | "a" | "your" | "me")),
                next => is_number(next),
            },
        }
    })
}

fn is_live_album(name: &str) -> bool {
    let lower = name.to_lowercase();
    let all = words(&lower);
    let (_, notes) = notes_of(name);
    all == ["live"]
        || all.contains(&"unplugged")
        || matches!(all.as_slice(), ["live", "at" | "from", ..])
        || all.windows(2).any(|w| matches!(w, ["live", "at" | "from"]))
        || notes.iter().any(|note| is_live(&words(&note.text), note.bracketed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(mark: &str, titles: &[&str]) {
        for title in titles {
            assert_eq!(of_title(title), mark, "{title}");
        }
    }

    #[test]
    fn notes_on_a_title_mark_it() {
        all("REMIX", &[
            "Blinding Lights (Chromatics Remix) (feat. Chromatics)",
            "The Weeknd - Blinding Lights (2duds Remix) | 4K",
            "Ignition (Remix)",
            "One Dance - Remix",
            "Kendrick Lamar - Humble | DJ Discretion Remix",
            "Blinding lights remix",
            "Midnight City (Eric Prydz Private Remix)",
            "Closer (Skrillex Mix)",
            "strangers (slowed + reverb)",
            "Space Song [Slowed & Reverbed]",
            "Heat Waves - Slowed",
            "Sweater Weather (Sped Up)",
            "Nightcore - Angel With A Shotgun",
            "Bad Guy x Blue (Mashup)",
            "Too many nights + Ransom (Mash-up)",
            "Hide and Seek (Fred Falke Edit)",
            "Glue (DJ Seinfeld Flip)",
            "Too Many Nights (ChoppedNotSlopped) (feat. Don Toliver)",
            "Sicko Mode (Chopped & Screwed)",
            "Too many nights x NYPD | IMPECTXR Refixed",
        ]);
        all("LIVE", &[
            "Hotel California (Live)",
            "Hotel California (Live From The Forum, Inglewood, CA, 9/12, 14, 15/2018)",
            "Layla (Acoustic; Live at MTV Unplugged, Bray Film Studios, Windsor, England)",
            "The Man Who Sold The World (MTV Unplugged)",
            "Eagles - Hotel California Live at 1998 Hall of Fame Induction",
            "Everlong - Live at Wembley Stadium",
            "Hotel California - Live",
            "Creep (Acoustic Live)",
            "Yellow (Live in Buenos Aires)",
            "Hotel California (Live 1977) [HD]",
            "Linger (SiriusXM Session)",
            "Too Many Nights - LIVE (Metro Boomin, Future, Don Toliver) Performed By Don Toliver",
        ]);
        all("COVER", &[
            "Creep (Acoustic cover)",
            "Hallelujah (Cover)",
            "Creep - Radiohead Cover",
            "Zombie (The Cranberries cover)",
            "Fast Car (Cover by Someone)",
            "Fast Car (Originally Performed by Luke Combs) [Instrumental]",
            "Hallelujah (Live Cover)",
        ]);
    }

    #[test]
    fn songs_named_with_those_words_stay_plain() {
        all("", &[
            "Live Forever",
            "Oasis - Live Forever",
            "Live and Let Die",
            "Live Your Life (feat. Rihanna)",
            "Portugal. The Man - Live In The Moment",
            "Long Live (Taylor's Version)",
            "Taylor Swift - Long Live",
            "The Way I Live (Clean)",
            "Cover Me Up",
            "Cover Me (In Sunshine)",
            "Under Cover of Darkness",
            "Bruce Springsteen - Cover Me",
            "Remix to Ignition",
            "Levels (Original Mix)",
            "Strobe (Radio Mix)",
            "Come Together (2019 Mix)",
            "Titanium (Radio Edit)",
            "One More Time (Short Edit)",
            "Insomnia (12\" Mix)",
            "Slowed Down",
            "Speed Up",
            "In the Mix",
            "Alive",
        ]);
    }

    #[test]
    fn a_live_album_marks_its_songs() {
        for album in ["MTV Unplugged In New York", "Live at Leeds", "Unplugged (Live)", "LIVE", "Alive 2007 (Live)"] {
            assert!(is_live_album(album), "{album}");
        }
        for album in ["Live Through This", "Definitely Maybe", "Live, Love, A$AP", "Alive", "Speak Now"] {
            assert!(!is_live_album(album), "{album}");
        }
    }
}
