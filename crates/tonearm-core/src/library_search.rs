//! Your own playlists in search: the ones in your YouTube Music library and
//! your Spotify ones whose names match what was typed come first among the
//! results and in the list under the search box, whether or not the search
//! itself found them. A name typed exactly makes that playlist the top
//! result.
//!
//! The playlists come from `my_playlists`, which keeps them a few minutes,
//! so typing does not ask for them again.

use crate::innertube::model::{Item, Page, Shelf};
use crate::search_results::TOP;
use std::collections::HashSet;
use std::sync::Mutex;

/// Playlists added to one search, at most.
const SHOWN: usize = 6;

/// Browse ids of the playlists search has put in, so the list under the
/// search box can tell them from the search's own results.
static YOURS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Whether search put this in as one of your playlists.
pub fn is_yours(item: &Item) -> bool {
    let yours = YOURS.lock().unwrap_or_else(|e| e.into_inner());
    item.browse_id.as_ref().is_some_and(|id| yours.as_ref().is_some_and(|y| y.contains(id)))
}

/// A song title's `words`, without what is in brackets.
pub(crate) fn title_words(s: &str) -> Vec<String> {
    words(&split_brackets(s).0)
}

/// A title without what is in brackets, and what is in them.
pub(crate) fn split_brackets(s: &str) -> (String, String) {
    let mut depth = 0i32;
    let (mut bare, mut inside) = (String::new(), String::new());
    for c in s.chars() {
        match c {
            '(' | '[' | '（' | '【' => {
                depth += 1;
                inside.push(' ');
            }
            ')' | ']' | '）' | '】' => depth = (depth - 1).max(0),
            _ if depth == 0 => bare.push(c),
            _ => inside.push(c),
        }
    }
    (bare, inside)
}

/// Lowercase words of letters and digits, with the common accents dropped
/// and a symbol written for a letter read as it: "A$AP" is "asap", "P!nk"
/// is "pink".
pub(crate) fn words(s: &str) -> Vec<String> {
    let chars: Vec<char> = s
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            // Full-width letters, as Japanese titles write "ＹＯＡＳＯＢＩ".
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            c => c,
        })
        .collect();
    let letter = |n: Option<usize>| n.and_then(|n| chars.get(n)).is_some_and(char::is_ascii_alphabetic);
    let folded: String = chars
        .iter()
        .enumerate()
        .map(|(n, &c)| match c {
            '$' if letter(n.checked_sub(1)) || letter(Some(n + 1)) => 's',
            '!' if letter(n.checked_sub(1)) && letter(Some(n + 1)) => 'i',
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ñ' | 'ń' | 'ň' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'ý' | 'ÿ' => 'y',
            'š' | 'ś' | 'ş' | 'ș' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ł' => 'l',
            'ğ' => 'g',
            'ř' => 'r',
            // Russian is mostly typed without the dots.
            'ё' => 'е',
            // An apostrophe joins: "Eli's" is "elis". So does an accent
            // written as a mark of its own after its letter.
            '\'' | '\u{2018}' | '\u{2019}' | '\u{300}'..='\u{36f}' | '\u{3099}' | '\u{309a}' => '\0',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .filter(|&c| c != '\0')
        .collect();
    folded.split_whitespace().map(str::to_string).collect()
}

/// How well a playlist's name matches what was typed, best first: 3 the
/// name itself, 2 the start of it, 1 the start of each of its words typed,
/// 0 every word somewhere in it. None when some word is missing.
pub fn score(name: &str, query: &str) -> Option<u8> {
    let typed = words(query);
    let name = words(name);
    if typed.is_empty() || name.is_empty() {
        return None;
    }
    let (joined_typed, joined_name) = (typed.concat(), name.concat());
    if joined_typed == joined_name {
        return Some(3);
    }
    // A single letter matches too much to be what was meant.
    if joined_typed.chars().count() < 2 {
        return None;
    }
    if name.join(" ").starts_with(&typed.join(" ")) {
        return Some(2);
    }
    let mut best = 1;
    for word in &typed {
        if name.iter().any(|n| n.starts_with(word.as_str())) {
            continue;
        }
        // Inside a word ("rias" in "Marias") only for a few letters or more.
        if word.chars().count() >= 3 && joined_name.contains(word.as_str()) {
            best = 0;
            continue;
        }
        return None;
    }
    Some(best)
}

/// Puts your playlists that match `query` into a search's results: first
/// after the top result, where `search_results::group` makes them the
/// Playlists group right after Songs, or as the top result when the name
/// was typed whole. The search's own copies of them go, so each shows once.
pub fn add_to_search(page: &mut Page, cards: &[Item], query: &str) {
    let mut found: Vec<(u8, &Item)> = cards.iter().filter_map(|c| Some((score(&c.title, query)?, c))).collect();
    // Best first; equals keep your library's order.
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.truncate(SHOWN);
    if found.is_empty() {
        return;
    }
    let ids: HashSet<&str> = found.iter().filter_map(|(_, c)| c.browse_id.as_deref()).collect();
    {
        let mut yours = YOURS.lock().unwrap_or_else(|e| e.into_inner());
        yours.get_or_insert_with(HashSet::new).extend(ids.iter().map(|id| id.to_string()));
    }
    for shelf in &mut page.shelves {
        shelf.items.retain(|i| !i.browse_id.as_deref().is_some_and(|id| ids.contains(id)));
    }
    page.shelves.retain(|s| !s.items.is_empty() || s.title != TOP);
    let mut rest: Vec<Item> = found.iter().map(|(_, c)| (*c).clone()).collect();
    if found[0].0 == 3 {
        let mine = rest.remove(0);
        let before = match page.shelves.iter_mut().find(|s| s.title == TOP) {
            Some(top) => std::mem::replace(&mut top.items, vec![mine]),
            None => {
                page.shelves.insert(0, Shelf { title: TOP.into(), items: vec![mine], ..Shelf::default() });
                Vec::new()
            }
        };
        // What was on top leads the rest, after your playlists.
        rest.extend(before);
    }
    if rest.is_empty() {
        return;
    }
    match page.shelves.iter().position(|s| s.title != TOP) {
        Some(n) => {
            page.shelves[n].items.splice(0..0, rest);
        }
        None => page.shelves.push(Shelf { items: rest, ..Shelf::default() }),
    }
}

/// The Playlists tab: your playlists on YouTube Music and Spotify that match
/// `query` lead its list, best match first, and the search's own copies of
/// them go. Shown even when the search found nothing.
pub fn add_to_tab(page: &mut Page, cards: &[Item], query: &str) {
    let mut found: Vec<(u8, &Item)> = cards.iter().filter_map(|c| Some((score(&c.title, query)?, c))).collect();
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    if found.is_empty() {
        return;
    }
    let ids: HashSet<&str> = found.iter().filter_map(|(_, c)| c.browse_id.as_deref()).collect();
    {
        let mut yours = YOURS.lock().unwrap_or_else(|e| e.into_inner());
        yours.get_or_insert_with(HashSet::new).extend(ids.iter().map(|id| id.to_string()));
    }
    for shelf in &mut page.shelves {
        shelf.items.retain(|i| !i.browse_id.as_deref().is_some_and(|id| ids.contains(id)));
    }
    let mine = found.iter().map(|(_, c)| (*c).clone());
    match page.shelves.iter_mut().find(|s| !s.carousel) {
        Some(shelf) => {
            shelf.items.splice(0..0, mine);
        }
        None => page.shelves.insert(0, Shelf { title: "Playlists".into(), items: mine.collect(), ..Shelf::default() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::innertube::model::Kind;

    #[test]
    fn the_playlists_tab_leads_with_yours() {
        let mut page = Page {
            shelves: vec![Shelf {
                title: "Community playlists".into(),
                items: vec![card("NCS Top 50", "VLa"), card("Best of NCS", "VLmine")],
                ..Shelf::default()
            }],
            ..Page::default()
        };
        let cards = [card("Best of NCS", "VLmine"), card("Gym", "VLgym"), card("best of ncs 2", "spotify:playlist:x")];
        add_to_tab(&mut page, &cards, "best of ncs");
        let titles: Vec<&str> = page.shelves[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Best of NCS", "best of ncs 2", "NCS Top 50"]);
        let mut empty = Page::default();
        add_to_tab(&mut empty, &cards, "best of ncs");
        assert_eq!(empty.shelves[0].items.len(), 2);
    }

    #[test]
    fn words_keep_other_scripts_and_symbols_written_for_letters() {
        assert_eq!(words("A$AP Rocky"), ["asap", "rocky"]);
        assert_eq!(words("$uicideboy$"), ["suicideboys"]);
        assert_eq!(words("P!nk"), ["pink"]);
        assert_eq!(words("So What!"), ["so", "what"]);
        assert_eq!(words("2 MUCH $"), ["2", "much"]);
        assert_eq!(words("AC/DC"), ["ac", "dc"]);
        assert_eq!(words("24kGoldn"), ["24kgoldn"]);
        assert_eq!(words("夜に駆ける"), ["夜に駆ける"]);
        assert_eq!(words("ＹＯＡＳＯＢＩ「アイドル」"), ["yoasobi", "アイドル"]);
        assert_eq!(words("좋은 날"), ["좋은", "날"]);
        assert_eq!(words("Ёлка"), words("елка"));
        assert_eq!(words("Ame\u{301}lie"), ["amelie"]);
        assert_eq!(title_words("アイドル（Live）"), ["アイドル"]);
    }

    fn card(title: &str, id: &str) -> Item {
        Item { kind: Kind::Playlist, title: title.into(), browse_id: Some(id.into()), ..Item::default() }
    }

    fn song(title: &str) -> Item {
        Item { kind: Kind::Song, title: title.into(), video_id: Some(title.into()), ..Item::default() }
    }

    #[test]
    fn scores_names_by_how_much_of_them_was_typed() {
        assert_eq!(score("DON NO SKIPS", "don no skips"), Some(3));
        assert_eq!(score("Eli's Music", "elis music"), Some(3));
        assert_eq!(score("Best of The Marias", "best of"), Some(2));
        assert_eq!(score("Tuff golf gti subwoofer songs", "golf sub"), Some(1));
        assert_eq!(score("Best of The Marias", "rias"), Some(0));
        assert_eq!(score("Best of The Marias", "beyonce"), None);
        assert_eq!(score("tuff", "t"), None);
        assert_eq!(score("Beyoncé hits", "beyonce"), Some(2));
    }

    #[test]
    fn a_name_typed_whole_tops_the_results_and_others_lead_the_rest() {
        let mut page = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![song("Tuff")], ..Shelf::default() },
                Shelf { title: "Songs".into(), items: vec![song("Other"), card("tuff", "VLyt")], ..Shelf::default() },
            ],
            ..Page::default()
        };
        let cards = [card("tuff", "VLyt"), card("Tuff golf gti", "spotify:playlist:a"), card("Chill", "VLc")];
        add_to_search(&mut page, &cards, "tuff");
        assert_eq!(page.shelves[0].items.len(), 1);
        assert_eq!(page.shelves[0].items[0].browse_id.as_deref(), Some("VLyt"));
        let rest: Vec<&str> = page.shelves[1].items.iter().map(|i| i.title.as_str()).collect();
        // The search's own copy of the playlist is gone.
        assert_eq!(rest, ["Tuff golf gti", "Tuff", "Other"]);
        assert!(is_yours(&cards[1]));
    }

    #[test]
    fn adding_twice_lists_each_playlist_once() {
        let mut page = Page {
            shelves: vec![Shelf { title: "Songs".into(), items: vec![song("A")], ..Shelf::default() }],
            ..Page::default()
        };
        let cards = [card("Road trip", "VLr"), card("road trip mix", "VLm")];
        add_to_search(&mut page, &cards, "road trip");
        add_to_search(&mut page, &cards, "road trip");
        let titles: Vec<&str> = page.shelves.iter().flat_map(|s| &s.items).map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Road trip", "road trip mix", "A"]);
    }
}
