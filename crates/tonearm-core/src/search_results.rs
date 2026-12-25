//! The All search tab, grouped. YouTube Music sends it as a top result and
//! then one long list with songs, videos, artists, albums and playlists
//! mixed together, so what you want is hard to pick out. Both apps group
//! it here the same way: the top result alone, then Songs and Videos as
//! lists, then artists, albums, playlists and the rest as rows of cards.

use crate::innertube::kind_label;
use crate::library_search::title_words as plain_words;
use crate::innertube::model::{Item, Layout, Page, Shelf};
use crate::youtube_songs::names;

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
    let (top, rest) = top_and_rest(std::mem::take(&mut page.shelves), query);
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
    // Your own playlists that match lead their group, right after Songs.
    for (_, items) in &mut groups {
        items.sort_by_key(|i| !crate::library_search::is_yours(i));
    }
    groups.sort_by_key(|(g, items)| match g {
        Group::Songs => 0,
        _ if items.first().is_some_and(crate::library_search::is_yours) => 1,
        Group::Other => 3,
        _ => 2,
    });
    if let Some(mut top) = top {
        // A song on top reads as the rest do, after what it is:
        // "Song • Queen • 2.7B plays".
        if kind_label(&top) == "Song" {
            uniform_line(&mut top);
            top.subtitle = format!("Song • {}", top.subtitle);
        }
        page.shelves.push(Shelf { title: TOP.into(), items: vec![top], ..Default::default() });
    }
    for (group, mut items) in groups {
        if matches!(group, Group::Songs | Group::Videos) {
            tidy_list(&mut items, query);
            // Listed once: the best known version, which tidy_list put first.
            let mut kept: Vec<Item> = Vec::new();
            for item in items.drain(..) {
                if kept.iter().any(|k| same(k, &item)) {
                    continue;
                }
                match kept.iter().position(|k| bare_copy(k, &item, query)) {
                    Some(n) if popularity(&item) > popularity(&kept[n]) => kept[n] = item,
                    Some(_) => {}
                    None => kept.push(item),
                }
            }
            items = kept;
            // What matches more of the search first, then hits before uploads
            // hardly anyone played, in YouTube Music's order within the same
            // size of following; remakes still last.
            items.sort_by_key(|i| (is_variant(&i.title, query), std::cmp::Reverse(matched(query, i)), std::cmp::Reverse(reach(i))));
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
        if matches!(group, Group::Songs | Group::Videos) {
            items.iter_mut().for_each(uniform_line);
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

/// The top result of a page of All results, and everything else in the
/// page's order.
pub fn top_and_rest(shelves: Vec<Shelf>, query: &str) -> (Option<Item>, Vec<Item>) {
    let mut top = None;
    let mut rest = Vec::new();
    for shelf in shelves {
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
    // A video on top makes way for the song it is of: "Good Days
    // (Official Video)" for SZA's Good Days, "Macky Gee - Tour" for Tour.
    if let Some(pick) = top.take() {
        let song = (kind_label(&pick) == "Video")
            .then(|| rest.iter().position(|i| kind_label(i) == "Song" && song_of_video(i, &pick) && !is_variant(&i.title, query)))
            .flatten();
        top = Some(match song {
            Some(n) => {
                let song = rest.remove(n);
                rest.insert(0, pick);
                song
            }
            None => pick,
        });
    }
    // An artist whose name is not what was typed makes way for a song
    // everyone knows that starts with it: "bohemian" is Bohemian
    // Rhapsody, not the artist Bohemia.
    if let Some(pick) = top.take() {
        let typed = query.trim().to_lowercase();
        let song = (kind_label(&pick) == "Artist" && pick.title.trim().to_lowercase() != typed)
            .then(|| {
                rest.iter().position(|i| {
                    kind_label(i) == "Song" && i.title.to_lowercase().starts_with(&typed) && popularity(i) >= WELL_KNOWN
                })
            })
            .flatten();
        top = Some(match song {
            Some(n) => {
                let song = rest.remove(n);
                rest.insert(0, pick);
                song
            }
            None => pick,
        });
    }
    // A song or video on top that leaves some of what was typed out makes
    // way for the most played song, about as known, that has it all: signed
    // in, YouTube Music can top "industry baby" with the same artist's
    // MONTERO. An artist on top stays, as the steps above leave it.
    if let Some(pick) = top.take() {
        let typed = plain_words(query).len();
        let played = matches!(kind_label(&pick), "Song" | "Video");
        let song = (typed > 0 && played && matched(query, &pick) < typed)
            .then(|| {
                rest.iter()
                    .enumerate()
                    .filter(|(_, i)| kind_label(i) == "Song" && matched(query, i) == typed && !is_variant(&i.title, query))
                    // One asked for by its whole title and more needs no plays.
                    .filter(|(_, i)| {
                        let named = names(query, i) && plain_words(&i.title).len() < typed;
                        named || popularity(i) > 0 && reach(i) + 1 >= reach(&pick)
                    })
                    .max_by_key(|(_, i)| popularity(i))
                    .map(|(n, _)| n)
            })
            .flatten();
        top = Some(match song {
            Some(n) => {
                let song = rest.remove(n);
                rest.insert(0, pick);
                song
            }
            None => pick,
        });
    }
    (top, rest)
}

/// A tab of results other than All (Songs, Videos and the rest): the songs
/// with everything searched for first, whatever your history put above them,
/// the main version of each song before its others, and remakes last.
pub fn tidy_tab(page: &mut Page, query: &str) {
    for shelf in page.shelves.iter_mut().filter(|s| !s.carousel) {
        tidy_list(&mut shelf.items, query);
        shelf.items.sort_by_key(|i| is_variant(&i.title, query) || !answers(query, i));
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

/// Writes a song's or video's line one way, whichever part of the results
/// it came from: "Artist • 251M plays", or the album where the plays are
/// not given, and no length. YouTube Music's own rows say the plays,
/// the songs found through YouTube say the album and length, and some
/// rows left the artist out.
fn uniform_line(item: &mut Item) {
    let parts: Vec<&str> = item.subtitle.split(" • ").map(str::trim).filter(|p| !p.is_empty()).collect();
    let count = |p: &str| p.ends_with(" plays") || p.ends_with(" views");
    let length = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || c == ':') && p.contains(':');
    let plays = parts.iter().find(|p| count(p)).map(|p| p.to_string());
    let names: Vec<&str> = item.artists.iter().map(|(n, _)| n.trim()).filter(|n| !n.is_empty()).collect();
    // The artists as the line wrote them (so their links still find
    // them), else as listed.
    let artist = parts
        .iter()
        .find(|p| names.first().is_some_and(|n| p.contains(n)))
        .map(|p| p.to_string())
        .or_else(|| (!names.is_empty()).then(|| names.join(", ")))
        .or_else(|| parts.iter().find(|p| !count(p) && !length(p) && **p != "Song" && **p != "Video").map(|p| p.to_string()));
    let album = item
        .album
        .as_ref()
        .map(|(name, _)| name.clone())
        .or_else(|| {
            parts
                .iter()
                .find(|p| !count(p) && !length(p) && **p != "Song" && **p != "Video" && Some(p.to_string()) != artist)
                .map(|p| p.to_string())
        });
    let second = plays.or(album);
    item.subtitle = [artist, second].into_iter().flatten().collect::<Vec<_>>().join(" • ");
    item.duration.clear();
}

/// Plays above which a song counts as one everyone knows.
const WELL_KNOWN: u64 = 100_000_000;

/// How widely a song or video is known, as the number of digits in its
/// plays or views. One that does not say counts as about a million, so a
/// song from your history, which carries no count, is not sunk.
fn reach(item: &Item) -> u32 {
    match popularity(item) {
        0 => 7,
        n => n.ilog10() + 1,
    }
}

/// How many of the searched words start a word of the title or artist:
/// "levitat" matches Levitating, not Unstoppable. Words written together on
/// one side match too: "after party" and AFTERPARTY.
fn matched(query: &str, item: &Item) -> usize {
    let mut names = vec![plain_words(&item.title)];
    names.extend(item.artists.iter().map(|(name, _)| plain_words(name)));
    let typed = plain_words(query);
    // The searched words from `at` that together start words of a name.
    let run = |at: usize| {
        let starts = |text: &str| names.iter().any(|name| (0..name.len()).any(|n| name[n..].concat().starts_with(text)));
        (at + 1..=typed.len()).take_while(|&end| starts(&typed[at..end].concat())).count()
    };
    let (mut at, mut count) = (0, 0);
    while at < typed.len() {
        let found = run(at);
        count += found;
        at += found.max(1);
    }
    count
}

/// Whether everything searched for is in the song's title and artists.
pub fn answers(query: &str, item: &Item) -> bool {
    let typed = plain_words(query).len();
    typed > 0 && item.video_id.is_some() && matched(query, item) == typed
}

/// Whether `video` is a video of `song`: the song's title is in the
/// video's, and so is its artist unless the two share the artist.
fn song_of_video(song: &Item, video: &Item) -> bool {
    let title = plain_words(&song.title);
    let in_video = plain_words(&video.title);
    let has = |words: &[String]| !words.is_empty() && in_video.windows(words.len()).any(|w| w == words);
    if !has(&title) {
        return false;
    }
    let artist = first_artist(song).unwrap_or_default();
    first_artist(video).is_some_and(|a| a == artist) || has(&plain_words(&artist))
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

/// Whether two songs are one song listed twice, once without its plays:
/// "VOGUE" beside "VOGUE (feat. Tame Impala & FKA Twigs)" with 10M plays.
pub fn bare_copy(a: &Item, b: &Item, query: &str) -> bool {
    let artist = |i: &Item| {
        first_artist(i).or_else(|| {
            i.subtitle.split(" • ").map(str::trim).find(|p| !matches!(*p, "" | "Song" | "Video")).map(str::to_lowercase)
        })
    };
    Group::of(a) == Group::Songs
        && Group::of(b) == Group::Songs
        && (popularity(a) == 0) != (popularity(b) == 0)
        && !is_variant(&a.title, query)
        && !is_variant(&b.title, query)
        && !plain_words(&a.title).is_empty()
        && plain_words(&a.title) == plain_words(&b.title)
        && artist(a).is_some()
        && artist(a) == artist(b)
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
        // The more watched first; the slowed upload after the others.
        let videos: Vec<&str> = page.shelves[2].items.iter().map(|i| i.video_id.as_deref().unwrap()).collect();
        assert_eq!(videos, ["d", "b", "c"]);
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

    /// Live: the All tab as the app shows it, signed out, for each search in
    /// `TONEARM_QUERIES` (separated by `|`): the top result and the songs.
    /// Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn live_all_tab() {
        let client = crate::innertube::Client::new();
        let queries = std::env::var("TONEARM_QUERIES").unwrap_or_else(|_| "blinding|espresso|not like us".into());
        for query in queries.split('|') {
            let mut page = match crate::youtube_songs::search_in(&client, query, std::env::var("TONEARM_TAB").ok().and_then(|t| t.parse().ok()).unwrap_or(0)) {
                Ok(page) => page,
                Err(e) => {
                    println!("{query:?}: error {e}");
                    continue;
                }
            };
            if std::env::var_os("TONEARM_RAW").is_some() {
                for shelf in &page.shelves {
                    for item in shelf.items.iter().take(8) {
                        println!("  raw [{}] {} | {} | artists {:?} | album {:?} | {}", shelf.title, item.title, item.subtitle, item.artists, item.album, item.thumb);
                    }
                }
            }
            // With `TONEARM_HISTORY`, tailored to the profile's history first,
            // as the app does.
            if std::env::var_os("TONEARM_HISTORY").is_some() {
                crate::history::tailor_results(&crate::history::History::load(), query, &mut page, true);
                for shelf in &page.shelves {
                    for item in shelf.items.iter().take(8) {
                        println!("  tailored [{}] {} | {}", shelf.title, item.title, item.subtitle);
                    }
                }
            }
            group(&mut page, query);
            println!("== {query:?}");
            for shelf in page.shelves.iter().filter(|s| s.title == TOP || s.title == "Songs") {
                for item in shelf.items.iter().take(8) {
                    println!("  {:<10} {} | {} | artists {:?} | dur {:?} | album {:?}", shelf.title, item.title, item.subtitle, item.artists.iter().map(|a| &a.0).collect::<Vec<_>>(), item.duration, item.album.as_ref().map(|a| &a.0));
                }
            }
        }
    }

    #[test]
    fn a_top_result_not_typed_makes_way_for_the_song_that_was() {
        let by = |title: &str, line: &str, id: &str, artist: &str| {
            let mut i = item(Kind::Song, title, line, id);
            i.artists = vec![(artist.into(), None)];
            i
        };
        let montero = by("MONTERO: Call Me By Your Name (SATAN'S EXTENDED VERSION)", "Song • Lil Nas X • 1.6B plays", "m", "Lil Nas X");
        let baby = by("INDUSTRY BABY", "Song • Lil Nas X & Jack Harlow • 1.8B plays", "i", "Lil Nas X");
        let cover = by("Industry Baby", "Song • Bombs Away & Dixie • 11K plays", "c", "Bombs Away");
        let mut page = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![montero.clone()], ..Default::default() },
                Shelf { items: vec![cover.clone(), baby.clone()], ..Default::default() },
            ],
            ..Default::default()
        };
        group(&mut page, "industry baby");
        assert_eq!(page.shelves[0].items[0].title, "INDUSTRY BABY");
        // What was typed in full stays on top: "montero" is MONTERO.
        let mut page = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![montero], ..Default::default() },
                Shelf { items: vec![baby], ..Default::default() },
            ],
            ..Default::default()
        };
        group(&mut page, "montero");
        assert!(page.shelves[0].items[0].title.starts_with("MONTERO"));
    }

    #[test]
    fn a_song_asked_for_by_name_and_artist_comes_first() {
        let by = |title: &str, line: &str, artist: &str| {
            let mut i = item(Kind::Song, title, line, title);
            i.artists = vec![(artist.into(), None)];
            i
        };
        let songs = [
            by("Party With The Boys", "Song • Don Toliver • 900M plays", "Don Toliver"),
            by("Private Landing", "Don Toliver", "Don Toliver"),
            by("AFTERPARTY", "KILL SCRIPT", "KILL SCRIPT"),
            by("After Party", "Don Toliver", "Don Toliver"),
        ];
        let mut tab = Page { shelves: vec![Shelf { items: songs.to_vec(), ..Default::default() }], ..Default::default() };
        tidy_tab(&mut tab, "after party don toliver");
        assert_eq!(tab.shelves[0].items[0].title, "After Party");
        let mut all = Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![songs[0].clone()], ..Default::default() },
                Shelf { items: songs[1..].to_vec(), ..Default::default() },
            ],
            ..Default::default()
        };
        group(&mut all, "after party don toliver");
        assert_eq!(all.shelves[0].items[0].title, "After Party");
    }

    #[test]
    fn words_match_however_they_are_joined_or_accented() {
        let by = |title: &str, artist: &str| Item { title: title.into(), video_id: Some("v".into()), artists: vec![(artist.into(), None)], ..Item::default() };
        assert!(answers("after party kill", &by("AFTERPARTY", "KILL SCRIPT")));
        assert!(answers("afterparty don", &by("After Party", "Don Toliver")));
        assert!(answers("beyonce halo", &by("Halo", "Beyoncé")));
        assert!(answers("dont start now", &by("Don't Start Now", "Dua Lipa")));
        assert!(!answers("after party don toliver", &by("Party With The Boys", "Don Toliver")));
    }

    #[test]
    fn every_song_line_reads_the_same() {
        let mut found = item(Kind::Song, "VOGUE", "Don Toliver • OCTANE • 3:08", "v");
        found.artists = vec![("Don Toliver".into(), None)];
        found.duration = "3:08".into();
        uniform_line(&mut found);
        assert_eq!(found.subtitle, "Don Toliver • OCTANE");
        assert!(found.duration.is_empty());
        let mut bare = item(Kind::Song, "Company Pt. 4", "1.5M plays", "c");
        bare.artists = vec![("Don Toliver".into(), None)];
        uniform_line(&mut bare);
        assert_eq!(bare.subtitle, "Don Toliver • 1.5M plays");
        let mut listed = item(Kind::Song, "No Pole", "Don Toliver • 251M plays", "n");
        listed.artists = vec![("Don Toliver".into(), None)];
        uniform_line(&mut listed);
        assert_eq!(listed.subtitle, "Don Toliver • 251M plays");
    }

    #[test]
    fn a_bare_copy_gives_way_to_the_one_with_plays() {
        let mut bare = item(Kind::Song, "VOGUE", "Don Toliver", "v1");
        bare.artists = vec![("Don Toliver".into(), None)];
        let mut full = item(Kind::Song, "VOGUE (feat. Tame Impala & FKA Twigs)", "Song • Don Toliver • 10M plays", "v2");
        full.artists = vec![("Don Toliver".into(), None)];
        let mut other = item(Kind::Song, "Call Back", "Song • Don Toliver • 23M plays", "c");
        other.artists = vec![("Don Toliver".into(), None)];
        let mut page = Page {
            shelves: vec![Shelf { items: vec![other, bare, full], ..Default::default() }],
            ..Default::default()
        };
        group(&mut page, "vogue don");
        let titles: Vec<&str> = page.shelves.iter().flat_map(|s| &s.items).map(|i| i.title.as_str()).collect();
        assert!(titles.contains(&"VOGUE (feat. Tame Impala & FKA Twigs)"), "{titles:?}");
        assert!(!titles.contains(&"VOGUE"), "{titles:?}");
    }
}
