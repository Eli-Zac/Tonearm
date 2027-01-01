//! The line under an item's title, in every list, card and tile of both
//! apps. YouTube Music words the same thing many ways ("Album • Eminem",
//! "Single • 2026", "2025"; a song's plays now before its album, now after),
//! so its line is read once, into `Parts`, and each `Place` names the parts
//! it shows, in order. What a place shows is changed in `Place::shows`,
//! never by cutting a line up where it is drawn. Finding and comparing songs
//! takes what a line says from `Parts` too; the builds refuse code of its own.
//!
//! | `Place` | Song | Video | Album, single, EP | Playlist | Artist |
//! |---|---|---|---|---|---|
//! | `Card` | Song • Eminem | Video • Eminem | Album • Eminem | Playlist • Owner | Artist |
//! | `Card`, on the artist's own page | Eminem • 2.6B plays | Video • 1.6B views | Album • 2025 | Playlist • Owner | Artist |
//! | `Row` | Eminem • 2.6B plays • Recovery | Video • Eminem • 1.6B views | its whole line | its whole line | its whole line |
//!
//! `Item::subtitle` keeps the whole line as it came.

use crate::innertube::kind_label;
use crate::innertube::model::{Item, Kind, Page, PageKind, Shelf};

const DOT: &str = " • ";

/// Lines that already say what the playlist is.
const NAMED: [&str; 2] = ["Mix", "Auto playlist"];

/// Where a line is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A card, or a row in a list of every kind (Home's shortcuts, pins, what
    /// the search box suggests).
    Card,
    /// A row of a list.
    Row,
    /// The same with its plays in a column of their own.
    RowBesidePlays,
    /// The same with its album in one, beside them.
    RowBesideAlbum,
    /// The same on a phone, which has no room for a song's album too.
    ShortRow,
    /// A row of an artist's own top songs, whose name the page says.
    TopSong,
    /// The same with its plays in a column of their own.
    TopSongBesidePlays,
}

/// How a list is headed, which its rows needn't say again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum List {
    #[default]
    Songs,
    /// Nothing but videos.
    Videos,
    /// Songs, albums, artists and the rest together: each says what it is.
    Kinds,
}

impl List {
    pub fn of(shelf: &Shelf) -> List {
        let videos = shelf.title.ends_with("ideos") || shelf.items.len() > 1 && shelf.items.iter().all(|i| kind_label(i) == "Video");
        if videos { List::Videos } else { List::Songs }
    }
}

/// One of the things a line says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Kind,
    By,
    /// Its plays, or a video's views.
    Plays,
    Album,
    Year,
    /// What it says besides, as YouTube Music words it.
    Rest,
}

/// What an item's line says, taken apart.
#[derive(Debug, Default, PartialEq)]
pub struct Parts {
    /// "Song", "Video", "Album", "Single"...; empty when it can't be told.
    pub kind: &'static str,
    /// Its artists as the line has them, or a playlist's owner.
    pub by: String,
    /// "2.6B plays" or "1.6B views".
    pub plays: String,
    pub album: String,
    pub year: String,
    /// Whether the line names the album, or only the song itself does.
    album_said: bool,
    /// "3:04", where the line gives it.
    length: String,
    rest: Vec<String>,
}

fn is_count(part: &str) -> bool {
    [" plays", " play", " views", " view"].iter().any(|end| part.ends_with(end))
}

fn is_length(part: &str) -> bool {
    part.contains(':') && part.chars().all(|c| c.is_ascii_digit() || c == ':')
}

fn is_year(part: &str) -> bool {
    part.len() == 4 && part.bytes().all(|b| b.is_ascii_digit())
}

/// The number in "2.6B plays"; 0 when there is none.
pub fn count(said: &str) -> f64 {
    let number = said.split(' ').next().unwrap_or_default().replace(',', "");
    let (digits, times) = match number.chars().last() {
        Some('K') => (&number[..number.len() - 1], 1e3),
        Some('M') => (&number[..number.len() - 1], 1e6),
        Some('B') => (&number[..number.len() - 1], 1e9),
        _ => (number.as_str(), 1.0),
    };
    digits.parse::<f64>().map_or(0.0, |n| n * times)
}

/// The pieces of an item's line, as they came.
pub fn said(item: &Item) -> impl Iterator<Item = &str> {
    pieces(&item.subtitle)
}

/// The pieces of any line written that way, as a page's heading.
pub fn pieces(line: &str) -> impl Iterator<Item = &str> {
    line.split(DOT).map(str::trim).filter(|p| !p.is_empty())
}

/// The first piece of a line that can be a name. For an artist, its own.
fn first_name(item: &Item) -> String {
    const LABELS: [&str; 10] =
        ["Song", "Video", "Single", "Album", "EP", "Playlist", "Episode", "Podcast", "Profile", "Mixed playlist"];
    const COUNTS: [&str; 4] = [" likes", " audience", " subscribers", " songs"];
    if item.kind == Kind::Artist {
        return item.title.clone();
    }
    said(item)
        .find(|p| {
            // An artist's page lists their albums by the year alone.
            !(item.kind == Kind::Album && is_year(p))
                && !LABELS.contains(p)
                && !is_count(p)
                && !COUNTS.iter().any(|c| p.ends_with(c))
                && !is_length(p)
        })
        .unwrap_or_default()
        .to_string()
}

/// Who an item is by, for matching and for other services: its artists, or
/// the one its line names.
pub fn credit(item: &Item) -> String {
    let names: Vec<&str> = item.artists.iter().map(|(name, _)| name.as_str()).collect();
    if names.is_empty() { Parts::of(item).by } else { names.join(", ") }
}

impl Parts {
    pub fn of(item: &Item) -> Parts {
        let kind = kind_label(item);
        let names: Vec<&str> = item.artists.iter().map(|(name, _)| name.trim()).filter(|n| !n.is_empty()).collect();
        let by = said(item)
            .find(|p| names.first().is_some_and(|n| p.contains(n)) && !is_count(p) && item.kind != Kind::Artist)
            .map(str::to_string)
            .unwrap_or_else(|| first_name(item));
        let mut parts = Parts { kind, by, ..Parts::default() };
        let named = item.album.as_ref().map(|(name, _)| name.trim()).unwrap_or_default();
        let mut by_said = false;
        for part in said(item) {
            if part == kind && !kind.is_empty() {
            } else if !by_said && part == parts.by {
                by_said = true;
            } else if parts.plays.is_empty() && is_count(part) {
                parts.plays = part.into();
            } else if part == named {
                parts.album = part.into();
                parts.album_said = true;
            } else if item.kind != Kind::Song && is_year(part) {
                parts.year = part.into();
            } else if is_length(part) {
                parts.length = part.into();
            } else {
                parts.rest.push(part.into());
            }
        }
        // An album with no link of its own: what a song's line says next.
        let song = item.kind == Kind::Song && !matches!(kind, "Video" | "Episode");
        if song && named.is_empty() && parts.rest.first().is_some_and(|p| !is_year(p)) {
            parts.album = parts.rest.remove(0);
            parts.album_said = true;
        }
        if !by_said && parts.by.is_empty() {
            parts.by = item.artist_line();
        }
        if parts.album.is_empty() {
            parts.album = named.into();
        }
        parts
    }

    /// How many times it was played or watched; 0 when the line doesn't say.
    pub fn played(&self) -> f64 {
        count(&self.plays)
    }

    /// The length its line gives, in seconds.
    pub fn seconds(&self) -> Option<f32> {
        let probe = Item { duration: self.length.clone(), ..Item::default() };
        Some(probe.duration_secs()).filter(|s| *s > 0.0)
    }

    fn part(&self, part: Part) -> String {
        match part {
            Part::Kind => self.kind.into(),
            Part::By => self.by.clone(),
            Part::Plays => self.plays.clone(),
            Part::Album => self.album.clone(),
            Part::Year => self.year.clone(),
            Part::Rest => self.rest.join(DOT),
        }
    }

    fn line(&self, shown: &[Part]) -> String {
        shown.iter().map(|part| self.part(*part)).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(DOT)
    }
}

impl Place {
    /// The parts of a song or video it shows, after what it is.
    fn shows(self) -> &'static [Part] {
        use Part::*;
        match self {
            Place::Card => &[By],
            Place::Row => &[By, Plays, Album, Rest],
            Place::RowBesidePlays => &[By, Album, Rest],
            Place::RowBesideAlbum | Place::ShortRow => &[By],
            Place::TopSong => &[Album, Plays],
            Place::TopSongBesidePlays => &[Album],
        }
    }
}

/// Tonearm's own cards (its mixes, upcoming releases, the sign in ones)
/// come with the line they are meant to have.
fn ours(item: &Item) -> bool {
    item.browse_id.as_deref().is_some_and(|id| {
        id.starts_with("tonearm:") || id.starts_with(crate::upcoming::PREFIX) || id == crate::spotify::CONNECT
    })
}

/// The line under `item`'s title in a row of `list`, or on a card.
pub fn line(item: &Item, place: Place, list: List) -> String {
    let parts = Parts::of(item);
    match (place, parts.kind) {
        (Place::Card, _) => card(item, &parts),
        // A song not matched or not out yet has no kind of its own.
        (_, kind) if matches!(kind, "Song" | "Video") || kind.is_empty() && item.kind == Kind::Song => {
            let own = matches!(place, Place::TopSong | Place::TopSongBesidePlays);
            // A video says so: only its picture's shape would tell.
            let says = list == List::Kinds || list == List::Songs && parts.kind == "Video" && !own;
            let mut shown = if says { vec![Part::Kind] } else { Vec::new() };
            // A video has no album, so a phone has room for all it says.
            let place = if place == Place::ShortRow && parts.kind == "Video" { Place::Row } else { place };
            shown.extend(place.shows());
            // A single's album is only its own name again.
            let single = parts.album.trim().to_lowercase() == item.title.trim().to_lowercase();
            if !own && (!parts.album_said || single) {
                shown.retain(|part| *part != Part::Album);
            }
            match parts.line(&shown) {
                none if none.is_empty() && own => line(item, Place::ShortRow, list),
                none if none.is_empty() => item.subtitle.clone(),
                line => line,
            }
        }
        _ => {
            let whole = crate::dj::mixed_subtitle(item).unwrap_or_else(|| item.subtitle.clone());
            let already = parts.kind.is_empty() || said(item).next() == Some(parts.kind) || whole.starts_with("Mixed playlist");
            match (list, already) {
                (List::Kinds, false) if whole.is_empty() => parts.kind.into(),
                (List::Kinds, false) => format!("{}{DOT}{whole}", parts.kind),
                _ => whole,
            }
        }
    }
}

/// The line on a card.
pub fn of(item: &Item) -> String {
    card(item, &Parts::of(item))
}

fn card(item: &Item, parts: &Parts) -> String {
    if parts.kind.is_empty() || ours(item) || said(item).next().is_some_and(|p| NAMED.contains(&p)) {
        return item.subtitle.clone();
    }
    if item.kind == Kind::Artist {
        return if parts.kind == "Profile" { "Profile" } else { "Artist" }.into();
    }
    // A download says how many of its songs are here instead of who made it.
    if parts.by.is_empty() && said(item).any(|p| p.ends_with(" songs")) {
        return item.subtitle.clone();
    }
    use Part::{By, Kind as What, Plays, Year};
    let (by, year) = (!parts.by.is_empty(), !parts.year.is_empty());
    parts.line(match (parts.kind, item.on_artist) {
        ("Song", true) if by && !parts.plays.is_empty() => &[By, Plays],
        ("Video", true) if !parts.plays.is_empty() => &[What, Plays],
        ("Album" | "Single" | "EP", true) if year => &[What, Year],
        _ if by => &[What, By],
        _ => &[What, Year],
    })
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
        if item.kind != Kind::Album || !item.artists.is_empty() || !first_name(item).is_empty() {
            continue;
        }
        let year = Parts::of(item).year;
        let line = [Some(kind_label(item)), Some(artist.0.as_str()), Some(year.as_str()).filter(|y| !y.is_empty())];
        item.subtitle = line.into_iter().flatten().collect::<Vec<_>>().join(DOT);
        item.artists = vec![artist.clone()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::innertube::model::Header;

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
            (Kind::Artist, "Profile • @wisp", "Profile"),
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
    fn a_row_says_the_same_things_in_the_same_order_however_they_came() {
        let song = |line: &str| Item {
            artists: vec![("Eminem".into(), None)],
            album: Some(("Recovery".into(), "b".into())),
            ..item(Kind::Song, line)
        };
        for came in ["Eminem • 2.6B plays • Recovery", "Eminem • Recovery • 2.6B plays", "Song • Eminem • Recovery • 4:18 • 2.6B plays"] {
            let row = |place, list| line(&song(came), place, list);
            assert_eq!(row(Place::Row, List::Songs), "Eminem • 2.6B plays • Recovery");
            assert_eq!(row(Place::Row, List::Kinds), "Song • Eminem • 2.6B plays • Recovery");
            assert_eq!(row(Place::RowBesidePlays, List::Songs), "Eminem • Recovery");
            assert_eq!(row(Place::RowBesideAlbum, List::Songs), "Eminem");
            assert_eq!(row(Place::ShortRow, List::Songs), "Eminem");
            assert_eq!(row(Place::ShortRow, List::Kinds), "Song • Eminem");
            assert_eq!(row(Place::TopSong, List::Songs), "Recovery • 2.6B plays");
            assert_eq!(row(Place::TopSongBesidePlays, List::Songs), "Recovery");
            let single = Item { title: "recovery".into(), ..song(came) };
            assert_eq!(line(&single, Place::Row, List::Songs), "Eminem • 2.6B plays");
        }
    }

    #[test]
    fn a_line_gives_its_plays_length_and_album() {
        let parts = |line: &str| Parts::of(&item(Kind::Song, line));
        for (line, plays) in [
            ("Hannah Ponce • 182K views • 2:57", 182e3),
            ("Muse • The Resistance • 5:05 • 1.9M plays", 1.9e6),
            ("Luqman • Altered Thinking • 2:06 • 273 plays", 273.0),
            ("A • 1,204 plays", 1204.0),
            ("Muse • The Resistance", 0.0),
        ] {
            assert_eq!(parts(line).played(), plays, "{line}");
        }
        assert_eq!(parts("Muse • The Resistance • 5:05 • 300M plays").seconds(), Some(305.0));
        assert_eq!(parts("Muse • 1:02:03").seconds(), Some(3723.0));
        assert_eq!(parts("Muse • The Resistance").seconds(), None);
        // Whichever comes first, and never a video's date.
        assert_eq!(parts("Muse • 1.9M plays • The Resistance").album, "The Resistance");
        assert_eq!(parts("Video • MrSuicideSheep • Jan 28, 2018").album, "");
        let dated = Item { artists: vec![("Lofi Girl".into(), None)], ..item(Kind::Song, "Dec 31, 2021 • Lofi Girl") };
        assert_eq!(Parts::of(&dated).by, "Lofi Girl");
    }

    #[test]
    fn a_video_says_it_is_one_but_where_the_list_does() {
        for came in ["otuka • 4.6M views", "Video • otuka • 4.6M views • 1:51"] {
            let row = |place, list| line(&item(Kind::Song, came), place, list);
            assert_eq!(row(Place::Row, List::Songs), "Video • otuka • 4.6M views");
            assert_eq!(row(Place::ShortRow, List::Songs), "Video • otuka • 4.6M views");
            assert_eq!(row(Place::RowBesideAlbum, List::Songs), "Video • otuka");
            assert_eq!(row(Place::Row, List::Videos), "otuka • 4.6M views");
        }
        let shelf = |title: &str, lines: &[&str]| Shelf {
            title: title.into(),
            items: lines.iter().map(|l| item(Kind::Song, l)).collect(),
            ..Shelf::default()
        };
        assert_eq!(List::of(&shelf("Videos", &["A • 1 view"])), List::Videos);
        assert_eq!(List::of(&shelf("", &["A • 1 view", "B • 2 views"])), List::Videos);
        assert_eq!(List::of(&shelf("Song mixes", &["A • 1 view", "B • 2 plays"])), List::Songs);
    }

    #[test]
    fn anything_else_in_a_row_keeps_its_whole_line() {
        for (kind, came, among) in [
            (Kind::Album, "Album • Eminem • 2002", "Album • Eminem • 2002"),
            (Kind::Playlist, "YouTube Music • 36 songs", "Playlist • YouTube Music • 36 songs"),
            (Kind::Artist, "256M monthly audience", "Artist • 256M monthly audience"),
            (Kind::Artist, "", "Artist"),
        ] {
            assert_eq!(line(&item(kind, came), Place::Row, List::Songs), came);
            assert_eq!(line(&item(kind, came), Place::Row, List::Kinds), among);
        }
        // An episode's line names its show and day.
        let episode = item(Kind::Song, "Episode • It's Blanko • Jul 15, 2024");
        assert_eq!(line(&episode, Place::Row, List::Songs), episode.subtitle);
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
        assert_eq!(of(&kept(&items[3])), "Video • Eminem");
        // Kept from there, as Jump back in and Quick access do.
        let kept = Item::from_json(&items[0].to_json());
        assert_eq!(kept.subtitle, "Album • Eminem • 2025");
        assert_eq!(of(&kept), "Album • Eminem");
        assert_eq!(kept.artists, [("Eminem".to_string(), Some("UC1".to_string()))]);
    }
}
