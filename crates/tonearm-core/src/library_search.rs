//! Your own playlists in search: the ones in your YouTube Music library and
//! your Spotify ones whose names match what was typed come first among the
//! results and in the list under the search box, whether or not the search
//! itself found them. A name typed exactly makes that playlist the top
//! result.
//!
//! The playlists are kept a few minutes, so typing does not ask for them
//! again, and forgotten when one is made, renamed or deleted.

use crate::innertube::model::{Item, Kind, Page, Shelf};
use crate::innertube::Client;
use crate::search_results::TOP;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(5 * 60);
/// Playlists added to one search, at most.
const SHOWN: usize = 6;

static CARDS: Mutex<Option<(Instant, Vec<Item>)>> = Mutex::new(None);
/// Browse ids of the playlists search has put in, so the list under the
/// search box can tell them from the search's own results.
static YOURS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Your playlists as cards: YouTube Music's library, then Spotify's when
/// it is connected. Blocks the first time and when they are old.
pub fn cards(client: &Client) -> Vec<Item> {
    if let Some((at, cards)) = CARDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < FRESH {
            return cards.clone();
        }
    }
    let spotify = std::thread::spawn(|| {
        let cookie = crate::services::Settings::load().spotify_cookie;
        if cookie.is_empty() {
            return Some(Vec::new());
        }
        let http = crate::innertube::agent(Duration::from_secs(10));
        crate::spotify::playlists_cached(&http, &cookie).ok().map(|lists| {
            let mut cards = crate::spotify::cards(&lists);
            for card in &mut cards {
                card.subtitle = "Playlist • Spotify".into();
            }
            cards
        })
    });
    let youtube = if client.signed_in() {
        client.browse("FEmusic_liked_playlists", None).ok().map(|page| {
            page.shelves
                .into_iter()
                .flat_map(|s| s.items)
                .filter(|i| i.video_id.is_none() && i.browse_id.as_deref().is_some_and(|id| id.starts_with("VL")))
                .map(|mut i| {
                    i.kind = Kind::Playlist;
                    i
                })
                .collect::<Vec<_>>()
        })
    } else {
        Some(Vec::new())
    };
    let spotify = spotify.join().ok().flatten();
    let complete = youtube.is_some() && spotify.is_some();
    let cards: Vec<Item> = youtube.into_iter().chain(spotify).flatten().collect();
    // A list that failed to come is asked for again next time.
    if complete {
        *CARDS.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), cards.clone()));
    }
    cards
}

/// Drops the kept playlists, after one is made, renamed or deleted.
pub fn forget() {
    *CARDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    crate::spotify::forget_playlists();
}

/// Whether search put this in as one of your playlists.
pub fn is_yours(item: &Item) -> bool {
    let yours = YOURS.lock().unwrap_or_else(|e| e.into_inner());
    item.browse_id.as_ref().is_some_and(|id| yours.as_ref().is_some_and(|y| y.contains(id)))
}

/// Lowercase words of letters and digits, with the common accents dropped.
fn words(s: &str) -> Vec<String> {
    let folded: String = s
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            'ý' | 'ÿ' => 'y',
            // An apostrophe joins: "Eli's" is "elis".
            '\'' | '\u{2019}' => '\0',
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
