//! The line under a card's title: the same rules for every card in both
//! apps, whichever page it came from, and for the rows of a list of every
//! kind (Home's shortcuts, pins, what the search box suggests). YouTube Music words the same album
//! as "Album • Eminem", "Single • 2026" or just "2025".
//!
//! | Card | Anywhere | On the artist's own page |
//! |---|---|---|
//! | Album, single, EP | Album • Eminem | Album • 2025 |
//! | Song | Song • Eminem | Eminem • 2.6B plays |
//! | Video | Video • Eminem | Video • 1.6B views |
//! | Playlist | Playlist • Owner | Playlist • Owner |
//! | Artist | Artist | Artist |
//!
//! Only what is shown: `Item::subtitle` keeps the whole line, for the lists
//! that show it and the code that reads years and counts from it.

use crate::innertube::kind_label;
use crate::innertube::model::{Item, Kind, Page, PageKind};

const DOT: &str = " • ";

/// Lines that already say what the playlist is.
const NAMED: [&str; 2] = ["Mix", "Auto playlist"];

fn parts(item: &Item) -> impl Iterator<Item = &str> {
    item.subtitle.split(DOT).map(str::trim)
}

fn year(item: &Item) -> Option<&str> {
    parts(item).filter(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit())).last()
}

/// Tonearm's own cards (its mixes, upcoming releases, the sign in ones)
/// come with the line they are meant to have.
fn ours(item: &Item) -> bool {
    item.browse_id.as_deref().is_some_and(|id| {
        id.starts_with("tonearm:") || id.starts_with(crate::upcoming::PREFIX) || id == crate::spotify::CONNECT
    })
}

pub fn of(item: &Item) -> String {
    let label = kind_label(item);
    if label.is_empty() || ours(item) || parts(item).next().is_some_and(|p| NAMED.contains(&p)) {
        return item.subtitle.clone();
    }
    if item.kind == Kind::Artist && label != "Profile" {
        return "Artist".into();
    }
    let by = Some(crate::history::artist_of(item)).filter(|by| !by.is_empty());
    // A download says how many of its songs are here instead of who made it.
    if by.is_none() && parts(item).any(|p| p.ends_with(" songs")) {
        return item.subtitle.clone();
    }
    let by = by.or_else(|| Some(item.artist_line()).filter(|by| !by.is_empty()));
    let count = parts(item).find(|p| p.ends_with(" plays") || p.ends_with(" views"));
    let year = year(item).filter(|_| item.kind == Kind::Album);
    let (first, second) = match (label, item.on_artist) {
        ("Song", true) if by.is_some() && count.is_some() => (by.as_deref().unwrap_or_default(), count),
        ("Video", true) => (label, count.or(by.as_deref())),
        ("Album" | "Single" | "EP", true) => (label, year.or(by.as_deref())),
        _ => (label, by.as_deref().or(year)),
    };
    second.map_or(first.to_string(), |second| format!("{first}{DOT}{second}"))
}

/// `item` as it is kept away from the page it was on: its line says whose it is.
pub(crate) fn kept(item: &Item) -> Item {
    Item { on_artist: false, ..item.clone() }
}

/// An artist's page leaves their name off their albums, as the page says it.
/// Their lines get it, as Search words them ("Album • Eminem • 2025"), so
/// one kept from there still says whose it is.
pub(crate) fn name_artist(page: &mut Page) {
    let Some(header) = page.header.as_ref().filter(|h| h.kind == PageKind::Artist) else { return };
    let artist = (header.title.clone(), header.channel_id.clone());
    for item in page.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
        item.on_artist = true;
        if item.kind != Kind::Album || !item.artists.is_empty() || !crate::history::artist_of(item).is_empty() {
            continue;
        }
        let line = [Some(kind_label(item)), Some(artist.0.as_str()), year(item)];
        item.subtitle = line.into_iter().flatten().collect::<Vec<_>>().join(DOT);
        item.artists = vec![artist.clone()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::innertube::model::{Header, Shelf};

    fn item(kind: Kind, line: &str) -> Item {
        let song = kind == Kind::Song;
        Item {
            kind,
            subtitle: line.into(),
            video_id: song.then(|| "v".into()),
            browse_id: (!song).then(|| "b".into()),
            ..Item::default()
        }
    }

    #[test]
    fn a_card_reads_the_same_whichever_page_it_came_from() {
        for (kind, line, shown) in [
            (Kind::Album, "Album • Eminem • 2002", "Album • Eminem"),
            (Kind::Album, "Single • Cavetown & Simi", "Single • Cavetown & Simi"),
            (Kind::Album, "2025", "Album • 2025"),
            (Kind::Song, "Song • Eminem • 2.6B plays", "Song • Eminem"),
            (Kind::Song, "Eminem • 2.6B plays", "Song • Eminem"),
            (Kind::Song, "Wisp • 1.5M views", "Video • Wisp"),
            (Kind::Playlist, "Eli Zac • 843 tracks", "Playlist • Eli Zac"),
            (Kind::Playlist, "Playlist • Eli Zac • 843 tracks", "Playlist • Eli Zac"),
            (Kind::Playlist, "KATSEYE, Olivia Dean", "Playlist • KATSEYE, Olivia Dean"),
            (Kind::Playlist, "Mix • YouTube Music", "Mix • YouTube Music"),
            (Kind::Playlist, "Auto playlist", "Auto playlist"),
            (Kind::Playlist, "", "Playlist"),
            (Kind::Artist, "561K monthly audience", "Artist"),
            (Kind::Other, "", ""),
            // Downloads.
            (Kind::Playlist, "Playlist • 12 of 42 songs", "Playlist • 12 of 42 songs"),
            (Kind::Album, "Album • 9 songs", "Album • 9 songs"),
        ] {
            assert_eq!(of(&item(kind, line)), shown, "{line}");
        }
    }

    #[test]
    fn a_line_with_no_one_in_it_names_the_items_artists() {
        let by = |names: &[&str]| {
            of(&Item { artists: names.iter().map(|n| (n.to_string(), None)).collect(), ..item(Kind::Song, "Song • 3:32") })
        };
        assert_eq!(by(&[]), "Song");
        assert_eq!(by(&["A"]), "Song • A");
        assert_eq!(by(&["A", "B", "C"]), "Song • A, B & C");
    }

    #[test]
    fn tonearms_own_cards_keep_their_lines() {
        for (id, line) in [("tonearm:dj:x", "Wisp, Clairo and more"), ("upcoming:1", "Album • Out 5 Jan")] {
            let card = Item { browse_id: Some(id.into()), ..item(Kind::Playlist, line) };
            assert_eq!(of(&card), line);
        }
    }

    #[test]
    fn on_the_artists_page_a_card_says_what_the_page_does_not() {
        let mut page = Page {
            header: Some(Header { kind: PageKind::Artist, title: "Eminem".into(), channel_id: Some("UC1".into()), ..Header::default() }),
            shelves: vec![Shelf {
                items: vec![
                    item(Kind::Album, "2025"),
                    item(Kind::Album, "Single • 2026"),
                    item(Kind::Song, "Eminem • 2.6B plays"),
                    item(Kind::Song, "Eminem • 1.6B views"),
                    item(Kind::Song, "Song • Eminem"),
                    item(Kind::Playlist, "Playlist • EminemMusic • 24M views"),
                    item(Kind::Artist, "93.5K subscribers"),
                ],
                ..Shelf::default()
            }],
            ..Page::default()
        };
        name_artist(&mut page);
        let items = &page.shelves[0].items;
        let lines: Vec<String> = items.iter().map(of).collect();
        assert_eq!(
            lines,
            [
                "Album • 2025",
                "Single • 2026",
                "Eminem • 2.6B plays",
                "Video • 1.6B views",
                "Song • Eminem",
                "Playlist • EminemMusic",
                "Artist",
            ],
        );
        assert_eq!(of(&super::kept(&items[3])), "Video • Eminem");
        // Kept from there, as Jump back in and Quick access do.
        let kept = Item::from_json(&items[0].to_json());
        assert_eq!(kept.subtitle, "Album • Eminem • 2025");
        assert_eq!(of(&kept), "Album • Eminem");
        assert_eq!(kept.artists, [("Eminem".to_string(), Some("UC1".to_string()))]);
    }
}
