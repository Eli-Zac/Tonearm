//! The All search tab, grouped. YouTube Music sends it as a top result and
//! then one long list with songs, videos, artists, albums and playlists
//! mixed together, so what you want is hard to pick out. Both apps group
//! it here the same way: the top result alone, then Songs and Videos as
//! lists, then artists, albums, playlists and the rest as rows of cards.

use crate::innertube::kind_label;
use crate::innertube::model::{Item, Layout, Page, Shelf};

/// The shelf with YouTube Music's pick.
pub const TOP: &str = "Top result";
/// What fits no group, listed last as it came.
pub const OTHER: &str = "More results";

/// Songs listed before the rest are left to the Songs tab.
const SONGS_SHOWN: usize = 6;
/// Videos listed: the rest are mostly slowed and sped up uploads.
const VIDEOS_SHOWN: usize = 4;

/// The groups, as titled, and whether each is a row of cards.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Songs,
    Videos,
    Artists,
    Albums,
    Playlists,
    Podcasts,
    Profiles,
    Other,
}

impl Group {
    fn of(item: &Item) -> Group {
        match kind_label(item) {
            "Song" => Group::Songs,
            "Video" => Group::Videos,
            "Artist" => Group::Artists,
            "Album" | "Single" | "EP" => Group::Albums,
            "Playlist" => Group::Playlists,
            "Episode" | "Podcast" => Group::Podcasts,
            "Profile" => Group::Profiles,
            _ => Group::Other,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Group::Songs => "Songs",
            Group::Videos => "Videos",
            Group::Artists => "Artists",
            Group::Albums => "Albums",
            Group::Playlists => "Playlists",
            Group::Podcasts => "Podcasts",
            Group::Profiles => "Profiles",
            Group::Other => OTHER,
        }
    }

    fn cards(self) -> bool {
        !matches!(self, Group::Songs | Group::Videos | Group::Other)
    }
}

/// Whether a shelf of the grouped page mixes kinds, so its rows should say
/// what each one is ("Song • …", "Album • …"). In the other groups the
/// heading already says.
pub fn is_mixed(title: &str) -> bool {
    title == TOP || title == OTHER || title.is_empty()
}

/// Groups the first page of All results, after `history::tailor_results`
/// has put what you play first. The top result keeps only its first item;
/// the songs and videos YouTube Music listed under it join their groups.
/// Songs come first, then the other groups in the order their best result
/// came, so what YouTube Music ranks higher stays higher.
pub fn group(page: &mut Page, query: &str) {
    let mut top = None;
    let mut rest = Vec::new();
    for shelf in std::mem::take(&mut page.shelves) {
        let mut items = shelf.items.into_iter();
        if shelf.title == TOP && top.is_none() {
            top = items.next();
        }
        rest.extend(items);
    }
    // A song can be listed several times: the album's song, the official
    // video, a live session. The top result is the best of them, whichever
    // YouTube Music (or your history) picked: the song itself before any
    // video of it, then the one most played or watched.
    if let Some(pick) = top.take() {
        let best = rest
            .iter()
            .enumerate()
            .filter(|(_, i)| version_of(i, &pick) && !is_variant(&i.title, query))
            .max_by_key(|(_, i)| rank(i))
            .filter(|(_, i)| rank(i) > rank(&pick))
            .map(|(n, _)| n);
        top = Some(match best {
            Some(n) => {
                let better = rest.remove(n);
                rest.insert(0, pick);
                better
            }
            None => pick,
        });
    }
    let mut groups: Vec<(Group, Vec<Item>)> = Vec::new();
    for item in rest {
        // The same thing listed twice, as the top result and in the list.
        if top.as_ref().is_some_and(|t| same(t, &item)) {
            continue;
        }
        let group = Group::of(&item);
        match groups.iter_mut().find(|(g, _)| *g == group) {
            Some((_, items)) => items.push(item),
            None => groups.push((group, vec![item])),
        }
    }
    // Songs first; the rest keep the order of their first result, and
    // what fits nowhere goes last.
    groups.sort_by_key(|(g, _)| match g {
        Group::Songs => 0,
        Group::Other => 2,
        _ => 1,
    });
    if let Some(top) = top {
        page.shelves.push(Shelf { title: TOP.into(), items: vec![top], ..Default::default() });
    }
    for (group, mut items) in groups {
        if matches!(group, Group::Songs | Group::Videos) {
            tidy_list(&mut items, query);
            items.truncate(if group == Group::Songs { SONGS_SHOWN } else { VIDEOS_SHOWN });
        }
        // The heading says what they are, so "Video • " need not. Albums
        // keep "Single" and "EP", which the heading does not say.
        if group != Group::Other {
            for item in &mut items {
                if let Some((first, rest)) = item.subtitle.split_once(" • ") {
                    if first == kind_label(item) && first != "Single" && first != "EP" {
                        item.subtitle = rest.to_string();
                    }
                }
            }
        }
        page.shelves.push(Shelf {
            title: group.title().into(),
            carousel: group.cards(),
            layout: Layout::Cards,
            items,
            more: None,
        });
    }
}

/// A tab of results other than All (Songs, Videos and the rest): the main
/// version of each song before its others, and remakes last.
pub fn tidy_tab(page: &mut Page, query: &str) {
    for shelf in page.shelves.iter_mut().filter(|s| !s.carousel) {
        tidy_list(&mut shelf.items, query);
    }
}

/// Orders a list of songs or videos: where a song is listed more than
/// once, the most watched or played version takes the first of their
/// places, and slowed, sped up and the like go after the real thing,
/// unless that is what was searched for.
fn tidy_list(items: &mut [Item], query: &str) {
    let keys: Vec<Option<(String, String)>> = items.iter().map(song_key).collect();
    let mut done = vec![false; items.len()];
    for start in 0..items.len() {
        let Some(key) = keys[start].as_ref().filter(|_| !done[start]) else {
            continue;
        };
        let places: Vec<usize> = (start..items.len()).filter(|&n| keys[n].as_ref() == Some(key)).collect();
        for &n in &places {
            done[n] = true;
        }
        if places.len() < 2 {
            continue;
        }
        let mut versions: Vec<Item> = places.iter().map(|&n| items[n].clone()).collect();
        versions.sort_by_key(|i| std::cmp::Reverse(popularity(i)));
        for (&n, item) in places.iter().zip(versions) {
            items[n] = item;
        }
    }
    let mut ordered = items.to_vec();
    ordered.sort_by_key(|i| is_variant(&i.title, query));
    items.clone_from_slice(&ordered);
}

/// A song's title and first artist, lowercased, which its versions share.
fn song_key(item: &Item) -> Option<(String, String)> {
    item.video_id.as_ref()?;
    Some((item.title.trim().to_lowercase(), first_artist(item)?))
}

/// Whether `item` is another version of the song `of`.
fn version_of(item: &Item, of: &Item) -> bool {
    song_key(item).is_some() && song_key(item) == song_key(of)
}

/// How a version of a song ranks for the top result: the song, from an
/// album, before a video of it; then by plays or views. A song from your
/// history carries no count, so YouTube Music's own listing of it wins.
fn rank(item: &Item) -> (bool, u64) {
    (kind_label(item) == "Song" && item.album.is_some() || item.subtitle.starts_with("Song • "), popularity(item))
}

/// How many times a song was played or a video watched, from its line:
/// "31M views", "4.2M plays". Zero when the line does not say.
pub fn popularity(item: &Item) -> u64 {
    item.subtitle
        .split(" • ")
        .find_map(|part| {
            let number = part.strip_suffix(" views").or_else(|| part.strip_suffix(" plays"))?;
            let number = number.trim().replace(',', "");
            let (digits, times) = match number.chars().last()? {
                'K' => (&number[..number.len() - 1], 1e3),
                'M' => (&number[..number.len() - 1], 1e6),
                'B' => (&number[..number.len() - 1], 1e9),
                _ => (number.as_str(), 1.0),
            };
            Some((digits.parse::<f64>().ok()? * times) as u64)
        })
        .unwrap_or(0)
}

/// Whether two results are the same thing: the same id, or for songs, the
/// same title by the same artist, as YouTube Music lists a song twice
/// under two ids (the top result's and the Songs list's).
fn same(a: &Item, b: &Item) -> bool {
    match (&a.video_id, &b.video_id) {
        (Some(x), Some(y)) => {
            x == y
                || (Group::of(a) == Group::Songs
                    && Group::of(b) == Group::Songs
                    && a.title.trim().eq_ignore_ascii_case(b.title.trim())
                    && first_artist(a).is_some()
                    && first_artist(a) == first_artist(b))
        }
        (None, None) => a.browse_id.is_some() && a.browse_id == b.browse_id,
        _ => false,
    }
}

fn first_artist(item: &Item) -> Option<String> {
    item.artists.first().map(|(name, _)| name.to_lowercase())
}

/// Words that mark an upload as a remake of a song rather than the song.
const VARIANTS: [&str; 12] = [
    "slowed", "reverb", "sped up", "speed up", "nightcore", "8d", "bass boosted", "lyrics", "karaoke",
    "instrumental", "cover", "remix",
];

/// Whether `title` is a remake of a song, as "she's my collar (slowed +
/// reverbed)", when the search did not ask for one. A search naming any
/// kind of remake wants them, so none counts then.
fn is_variant(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    let query = query.to_lowercase();
    !VARIANTS.iter().any(|w| query.contains(w)) && VARIANTS.iter().any(|w| title.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::innertube::model::Kind;

    fn item(kind: Kind, title: &str, subtitle: &str, id: &str) -> Item {
        let video = matches!(kind, Kind::Song).then(|| id.to_string());
        let browse = (!matches!(kind, Kind::Song)).then(|| id.to_string());
        Item { kind, title: title.into(), subtitle: subtitle.into(), video_id: video, browse_id: browse, ..Default::default() }
    }

    #[test]
    fn a_mixed_list_is_grouped_with_songs_first() {
        let mut page = Page {
            shelves: vec![
                Shelf {
                    title: TOP.into(),
                    items: vec![
                        item(Kind::Song, "She's My Collar", "Song • Gorillaz • 3:30", "a"),
                        item(Kind::Song, "Gorillaz - She's my Collar - Live", "Damon • 689K views • 3:44", "b"),
                        item(Kind::Song, "she's my collar (slowed + reverbed)", "ramona • 1M views", "c"),
                    ],
                    ..Default::default()
                },
                Shelf {
                    items: vec![
                        item(Kind::Song, "Gorillaz - She's My Collar [HQ]", "Video • Salva • 4.1M views", "d"),
                        item(Kind::Artist, "Gorillaz", "Artist • 85.7M monthly audience", "e"),
                        item(Kind::Song, "Tranz", "Song • Gorillaz • 142M plays", "f"),
                        item(Kind::Album, "Cracker Island", "Album • Gorillaz • 2023", "g"),
                        item(Kind::Song, "She's My Collar", "Song • Gorillaz • 3:30", "a"),
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        group(&mut page, "she's my collar");
        let titles: Vec<&str> = page.shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, [TOP, "Songs", "Videos", "Artists", "Albums"]);
        assert_eq!(page.shelves[0].items.len(), 1);
        // The top result is not listed again.
        assert_eq!(page.shelves[1].items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Tranz"]);
        // The slowed upload goes after the others.
        let videos: Vec<&str> = page.shelves[2].items.iter().map(|i| i.video_id.as_deref().unwrap()).collect();
        assert_eq!(videos, ["b", "d", "c"]);
        assert!(page.shelves[3].carousel && !page.shelves[1].carousel);
    }

    #[test]
    fn a_song_listed_twice_under_two_ids_is_shown_once() {
        let mut top = item(Kind::Song, "Bags", "Song • Clairo", "x");
        top.artists = vec![("Clairo".into(), None)];
        let mut again = item(Kind::Song, "Bags", "Song • Clairo • 90M plays", "y");
        again.artists = vec![("Clairo".into(), None)];
        let mut other = item(Kind::Song, "Bags", "Song • Someone else", "z");
        other.artists = vec![("Someone else".into(), None)];
        let mut page = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![top], ..Default::default() },
                Shelf { items: vec![again, other], ..Default::default() },
            ],
            ..Default::default()
        };
        group(&mut page, "bags");
        let songs: Vec<&str> = page.shelves[1].items.iter().map(|i| i.video_id.as_deref().unwrap()).collect();
        assert_eq!(songs, ["z"]);
    }

    #[test]
    fn plays_and_views_are_read_from_the_line() {
        let count = |s: &str| popularity(&item(Kind::Song, "x", s, "a"));
        assert_eq!(count("Video • Clairo • 31M views"), 31_000_000);
        assert_eq!(count("Song • Clairo • 4.2M plays"), 4_200_000);
        assert_eq!(count("skyemane • 1.9K plays"), 1_900);
        assert_eq!(count("Song • Clairo • 3:30"), 0);
    }

    #[test]
    fn the_top_result_is_the_best_known_version() {
        let with = |mut i: Item, artist: &str| {
            i.artists = vec![(artist.into(), None)];
            i
        };
        let mut page = Page {
            shelves: vec![
                Shelf {
                    title: TOP.into(),
                    // A session you played, from your history: no count.
                    items: vec![with(item(Kind::Song, "Bags", "Clairo", "session"), "Clairo")],
                    ..Default::default()
                },
                Shelf {
                    items: vec![
                        with(item(Kind::Song, "Bags", "Video • Clairo • 31M views", "official"), "Clairo"),
                        with(item(Kind::Song, "Bags", "Song • Clairo • 4.2M plays", "song"), "Clairo"),
                        with(item(Kind::Song, "Bags (slowed)", "Song • x • 90M plays", "slow"), "x"),
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        group(&mut page, "bags");
        // The song, though its video has more views.
        assert_eq!(page.shelves[0].items[0].video_id.as_deref(), Some("song"));
        // The session from your history is the same song, so not listed.
        let listed: Vec<&str> = page.shelves.iter().skip(1).flat_map(|s| &s.items).filter_map(|i| i.video_id.as_deref()).collect();
        assert!(!listed.contains(&"session"), "{listed:?}");
    }

    #[test]
    fn a_remake_stays_put_when_it_was_searched_for() {
        assert!(is_variant("collar (slowed + reverb)", "she's my collar"));
        assert!(!is_variant("collar (slowed + reverb)", "she's my collar slowed"));
    }
}
