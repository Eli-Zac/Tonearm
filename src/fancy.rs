//! Ctrl+6 then Ctrl+7, a hidden extra: the playing song's lyrics in fancy,
//! old-fashioned English, by swapping words and phrases for their
//! Shakespearean ones. All here, so it is instant and works offline.

/// Phrases, longest first, as lowercase words, and what they become.
const PHRASES: &[(&[&str], &str)] = &[
    (&["are", "you"], "art thou"),
    (&["do", "you"], "dost thou"),
    (&["did", "you"], "didst thou"),
    (&["have", "you"], "hast thou"),
    (&["will", "you"], "wilt thou"),
    (&["can", "you"], "canst thou"),
    (&["you", "are"], "thou art"),
    (&["you", "were"], "thou wert"),
    (&["you", "have"], "thou hast"),
    (&["you", "do"], "thou dost"),
    (&["you", "will"], "thou wilt"),
    (&["it", "is"], "'tis"),
    (&["come", "here"], "come hither"),
    (&["oh", "my", "god"], "good heavens"),
];

/// Single words, lowercase, and what they become.
const WORDS: &[(&str, &str)] = &[
    ("you're", "thou art"),
    ("youre", "thou art"),
    ("you've", "thou hast"),
    ("you'll", "thou wilt"),
    ("you'd", "thou wouldst"),
    ("your", "thy"),
    ("yours", "thine"),
    ("yourself", "thyself"),
    ("ya", "thee"),
    ("i'm", "I am"),
    ("im", "I am"),
    ("it's", "'tis"),
    ("don't", "do not"),
    ("dont", "do not"),
    ("can't", "cannot"),
    ("won't", "shall not"),
    ("ain't", "is not"),
    ("gonna", "shall"),
    ("wanna", "wish to"),
    ("gotta", "must"),
    ("yeah", "yea"),
    ("yes", "aye"),
    ("hello", "good morrow"),
    ("hey", "hark"),
    ("hi", "good morrow"),
    ("okay", "very well"),
    ("ok", "very well"),
    ("has", "hath"),
    ("does", "doth"),
    ("before", "ere"),
    ("often", "oft"),
    ("nothing", "naught"),
    ("why", "wherefore"),
    ("maybe", "perchance"),
    ("really", "verily"),
    ("very", "most"),
    ("girl", "fair maiden"),
    ("girls", "fair maidens"),
    ("boy", "young lord"),
    ("guys", "good sirs"),
    ("baby", "my sweet"),
    ("babe", "my sweet"),
    ("bae", "my sweet"),
    ("money", "coin"),
    ("cash", "gold"),
    ("party", "revelry"),
    ("house", "manor"),
    ("home", "abode"),
    ("car", "carriage"),
    ("cars", "carriages"),
    ("phone", "letter"),
    ("friend", "companion"),
    ("friends", "companions"),
    ("crazy", "mad"),
    ("cool", "splendid"),
    ("lit", "most splendid"),
    ("kids", "younglings"),
    ("tonight", "this eve"),
    ("everybody", "all ye"),
    ("everyone", "all ye"),
    ("y'all", "ye all"),
];

/// After these, "you" is the one something is done to: thee, not thou.
const OBJECT_AFTER: &[&str] = &[
    "love", "need", "want", "miss", "tell", "see", "give", "call", "know", "for", "to", "with", "at", "on", "about",
    "like", "hold", "kiss", "make", "let", "take", "show", "get", "got", "keep", "leave", "without", "and", "from",
    "into", "than", "help", "hear", "feel", "find", "meet", "choose", "loved", "needed", "wanted", "missed",
];

/// A line of lyrics in fancy English.
pub fn fancy(line: &str) -> String {
    // Words (letters, digits and apostrophes) and what lies between them.
    let mut parts: Vec<(bool, String)> = Vec::new();
    for c in line.chars() {
        let word = c.is_alphanumeric() || c == '\'' || c == '\u{2019}';
        match parts.last_mut() {
            Some((is_word, text)) if *is_word == word => text.push(c),
            _ => parts.push((word, c.to_string())),
        }
    }
    let words: Vec<usize> = (0..parts.len()).filter(|&i| parts[i].0).collect();
    let lower = |i: usize| parts[words[i]].1.replace('\u{2019}', "'").to_lowercase();
    let mut out = String::new();
    let mut next_part = 0;
    let mut w = 0;
    let mut previous = String::new();
    while w < words.len() {
        // What lies before this word, as it was.
        while next_part < words[w] {
            out.push_str(&parts[next_part].1);
            next_part += 1;
        }
        let original = parts[words[w]].1.clone();
        let phrase = PHRASES.iter().find(|(from, _)| {
            w + from.len() <= words.len()
                && from.iter().enumerate().all(|(k, f)| lower(w + k) == *f)
                // A phrase only runs across plain spaces, not a comma.
                && (1..from.len()).all(|k| parts[words[w + k] - 1].1.trim().is_empty())
        });
        let (swap, used) = match phrase {
            Some((from, to)) => (Some(to.to_string()), from.len()),
            None => {
                let word = lower(w);
                let swap = match word.as_str() {
                    "you" if OBJECT_AFTER.contains(&previous.as_str()) => Some("thee".to_string()),
                    "you" | "u" => Some("thou".to_string()),
                    _ => WORDS.iter().find(|(from, _)| *from == word).map(|(_, to)| to.to_string()),
                };
                (swap, 1)
            }
        };
        match swap {
            Some(to) => out.push_str(&cased_like(&original, &to)),
            None => out.push_str(&original),
        }
        previous = lower(w + used - 1);
        next_part = words[w + used - 1] + 1;
        w += used;
    }
    while next_part < parts.len() {
        out.push_str(&parts[next_part].1);
        next_part += 1;
    }
    out
}

/// `to` in the case `from` was written in: all capitals, a capital first,
/// or as it is. "I" stays a capital either way.
fn cased_like(from: &str, to: &str) -> String {
    let letters: Vec<char> = from.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return to.to_uppercase();
    }
    if letters.first().is_some_and(|c| c.is_uppercase()) {
        // Past a leading apostrophe, as in 'tis.
        let at = to.find(|c: char| c.is_alphabetic()).unwrap_or(0);
        let mut out = to[..at].to_string();
        let mut rest = to[at..].chars();
        if let Some(first) = rest.next() {
            out.extend(first.to_uppercase());
        }
        out.extend(rest);
        return out;
    }
    to.to_string()
}

#[cfg(test)]
mod tests {
    use super::fancy;

    #[test]
    fn swaps_words_and_phrases_keeping_the_rest() {
        assert_eq!(fancy("Are you coming home tonight?"), "Art thou coming abode this eve?");
        assert_eq!(fancy("I need you, baby"), "I need thee, my sweet");
        assert_eq!(fancy("You're my girl"), "Thou art my fair maiden");
        assert_eq!(fancy("It's a party"), "'Tis a revelry");
        assert_eq!(fancy("YOUR LOVE"), "THY LOVE");
        assert_eq!(fancy("No matter what you do"), "No matter what thou dost");
    }

    #[test]
    fn a_phrase_never_runs_across_a_comma() {
        assert_eq!(fancy("If you are, you know"), "If thou art, thou know");
        assert_eq!(fancy("Are, you"), "Are, thou");
    }
}
