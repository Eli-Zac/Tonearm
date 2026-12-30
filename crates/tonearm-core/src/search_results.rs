//! The All search tab, grouped. YouTube Music sends it as a top result and
//! then one long list with songs, videos, artists, albums and playlists
//! mixed together, so what you want is hard to pick out. Both apps group
//! it here the same way: the top result alone, then Songs and Videos as
//! lists, then artists, albums, playlists and the rest as rows of cards.

use crate::innertube::kind_label;
use crate::item_line::Parts;
use crate::library_search::{is_yours, split_brackets, title_words as plain_words, words};
use crate::innertube::model::{Item, Layout, Page, Shelf};
use std::cmp::Reverse;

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
    let search = Search::new(query, page.shelves.iter().flat_map(|s| &s.items));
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
        items.sort_by_key(|i| !is_yours(i));
    }
    groups.sort_by_key(|(g, items)| match g {
        Group::Songs => 0,
        _ if items.first().is_some_and(is_yours) => 1,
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
            // A search none of them answers, as a line of lyrics, keeps
            // YouTube Music's order.
            let answered = items.iter().any(|i| search.fit(i).is_some());
            if answered {
                tidy_list(&mut items, query);
            }
            // Listed once: the best known version, which tidy_list put first.
            let mut kept: Vec<Item> = Vec::new();
            for item in items.drain(..) {
                if kept.iter().any(|k| same(k, &item)) {
                    continue;
                }
                match kept.iter().position(|k| bare_copy(k, &item)) {
                    Some(n) if popularity(&item) > popularity(&kept[n]) => kept[n] = item,
                    Some(_) => {}
                    None => kept.push(item),
                }
            }
            items = kept;
            // What fits the search better first, then hits before uploads
            // hardly anyone played, in YouTube Music's order within the same
            // size of following; remakes still last. A live take needs ten
            // times the plays to pass the song itself.
            if answered {
                items.sort_by_cached_key(|i| {
                    let (original, fit, main, ..) = search.order(i);
                    (Reverse((original, fit)), Reverse(reach(i) - u32::from(!main)), !main)
                });
            }
            items.truncate(if group == Group::Songs { SONGS_SHOWN } else { VIDEOS_SHOWN });
        }
        // The heading says what they are, so "Video • " need not. Albums
        // keep "Single" and "EP", which the heading does not say, a podcast
        // and its episodes theirs, as they are together, and a profile its
        // word: nothing else tells its card from an artist's.
        if group != Group::Other {
            for item in &mut items {
                if let Some((first, rest)) = item.subtitle.split_once(" • ") { // rewrites the line
                    if first == kind_label(item) && !matches!(first, "Single" | "EP" | "Profile" | "Episode" | "Podcast") {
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
    let search = Search::new(query, top.iter().chain(&rest));
    // Nothing here is called what was typed, as with a line of lyrics:
    // YouTube Music knows best what was meant.
    if !search.answered {
        return (top, rest);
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
            .then(|| {
                rest.iter().position(|i| {
                    kind_label(i) == "Song"
                        && song_of_video(i, &pick)
                        && !is_variant(&i.title, query)
                        && !other_take(&i.title, query)
                        // "halo live" wants the live video, not the song.
                        && search.order(i) >= search.order(&pick)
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
    // An artist whose name is not what was typed makes way for a song
    // everyone knows that starts with it: "bohemian" is Bohemian
    // Rhapsody, not the artist Bohemia.
    if let Some(pick) = top.take() {
        let typed = query.trim().to_lowercase();
        let song = (kind_label(&pick) == "Artist" && !search.whole(&pick))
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
    // What is on top makes way for a song that fits the search better: one
    // asked for by title and artist, whatever is on top, else over a song or
    // video the most played, about as known. Signed in, YouTube Music can
    // top "industry baby" with the same artist's MONTERO.
    if let Some(pick) = top.take() {
        let played = matches!(kind_label(&pick), "Song" | "Video");
        let song = (!search.whole(&pick))
            .then(|| {
                let theirs = search.order(&pick);
                rest.iter()
                    .enumerate()
                    .filter(|(_, i)| kind_label(i) == "Song" && !is_variant(&i.title, query))
                    .map(|(n, i)| (n, i, search.order(i)))
                    .filter(|(_, i, order)| {
                        let Some((_, named)) = order.1 else { return false };
                        *order > theirs && (named || played && popularity(i) > 0 && reach(i) + 1 >= reach(&pick))
                    })
                    .max_by_key(|(n, i, order)| (*order, popularity(i), Reverse(*n)))
                    .map(|(n, _, _)| n)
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
    // A song makes way for a far better known one of the title typed:
    // "hello" is Adele's, not a song by a band called Hello.
    if let Some(pick) = top.take() {
        let theirs = popularity(&pick);
        let named = search.fit(&pick).is_some_and(|f| f.1);
        // "mariah carey christmas" asks for All I Want for Christmas Is You as
        // much as for "Christmas (Baby Please Come Home)", which has more to it.
        let in_part = plain_words(&pick.title) != words(&pick.title);
        let as_much = |i: &Item| in_part && first_artist(i) == first_artist(&pick) && search.fit(i).is_some_and(|f| f.0 == Reverse(0));
        let known = (theirs > 0 && matches!(kind_label(&pick), "Song" | "Video") && (!named || in_part))
            .then(|| {
                rest.iter()
                    .enumerate()
                    .filter(|(_, i)| kind_label(i) == "Song" && !is_variant(&i.title, query) && !other_take(&i.title, query))
                    .filter(|(_, i)| (!named && search.titles(i) || as_much(i)) && popularity(i) / FAR_BETTER_KNOWN >= theirs)
                    .max_by_key(|(n, i)| (popularity(i), Reverse(*n)))
                    .map(|(n, _)| n)
            })
            .flatten();
        top = Some(match known {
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

/// Puts the song most of the suggested searches name on top, over a result
/// none of them name: they all say "slice of heaven" for "slice", which
/// YouTube Music tops with Take A Slice. What is called exactly what was
/// typed stays.
pub(crate) fn lead_with_suggested(page: &mut Page, query: &str, suggested: &[String]) {
    let typed = words(query);
    let suggested: Vec<Vec<String>> = suggested.iter().map(|s| words(s)).filter(|s| s.len() > typed.len() || s.concat().len() > typed.concat().len()).collect();
    let naming = |item: &Item| {
        let title = core_words(&item.title);
        suggested.iter().filter(|s| s.starts_with(&title)).count()
    };
    let Some(top) = page.shelves.iter().find(|s| s.title == TOP).and_then(|s| s.items.first()) else { return };
    if typed.is_empty() || core_words(&top.title) == typed || naming(top) > 0 {
        return;
    }
    let best = page
        .shelves
        .iter()
        .enumerate()
        .flat_map(|(s, shelf)| shelf.items.iter().enumerate().map(move |(n, item)| (s, n, item)))
        .filter(|(_, _, i)| kind_label(i) == "Song" && !is_variant(&i.title, query) && !other_take(&i.title, query))
        .filter(|(_, _, i)| {
            let title = core_words(&i.title);
            title != typed && title.join(" ").starts_with(&typed.join(" ")) && naming(i) * 2 > suggested.len()
        })
        .max_by_key(|(s, n, i)| (popularity(i), Reverse((*s, *n))))
        .map(|(s, n, _)| (s, n));
    if let Some((shelf, n)) = best {
        let song = page.shelves[shelf].items.remove(n);
        if let Some(top) = page.shelves.iter_mut().find(|s| s.title == TOP) {
            top.items.insert(0, song);
        }
    }
}

/// How many times more a song is played to be the one meant by a title.
const FAR_BETTER_KNOWN: u64 = 10;

/// A tab of results other than All (Songs, Videos and the rest): what fits
/// the search best first, whatever your history put above it, the main
/// version of each song before its others, and remakes last. An album,
/// artist or playlist of exactly the name typed leads, after your own
/// playlists. A search nothing here answers keeps YouTube Music's order.
pub fn tidy_tab(page: &mut Page, query: &str) {
    for shelf in page.shelves.iter_mut().filter(|s| !s.carousel) {
        let search = Search::new(query, &shelf.items);
        if !search.answered {
            continue;
        }
        tidy_list(&mut shelf.items, query);
        shelf.items.sort_by_cached_key(|i| {
            (!is_yours(i), Reverse((i.video_id.is_none() && search.whole(i), search.order(i))))
        });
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
    Parts::of(item).played() as u64
}

/// Writes a song's or video's line one way, whichever part of the results
/// it came from: "Artist • 251M plays", or the album where the plays are
/// not given, and no length. YouTube Music's own rows say the plays,
/// the songs found through YouTube say the album and length, and some
/// rows left the artist out.
fn uniform_line(item: &mut Item) {
    let parts = Parts::of(item);
    let second = if parts.plays.is_empty() { parts.album } else { parts.plays };
    item.subtitle = [parts.by, second].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" • ");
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

/// How well a result fits a search, better being greater. None when some of
/// what was typed is not in its title and artists; else fewer misspelt words
/// first, then whether it was asked for by its whole title and its artist.
type Fit = Option<(Reverse<usize>, bool)>;

/// A search and what its results as a whole say of it.
pub(crate) struct Search {
    query: String,
    typed: Vec<String>,
    /// A result is called exactly what was typed, so the search is a title
    /// and none of it an artist: "love me" is not "Love" by Me.
    titled: bool,
    /// Some result has everything typed in its title and artists.
    pub(crate) answered: bool,
    /// The last word is taken as half typed with a slip in it, as nothing
    /// answers the search otherwise and something does this way.
    half_slip: bool,
    /// Nothing has everything typed, but something its whole title and its
    /// artist, so the words left over say more about it: "slice of heaven
    /// dave dobbyn footrot flats".
    left_over: bool,
}

impl Search {
    pub(crate) fn new<'a>(query: &str, items: impl IntoIterator<Item = &'a Item>) -> Search {
        let items: Vec<&Item> = items.into_iter().collect();
        let mut search = Search { query: query.to_string(), typed: typed_words(query), titled: false, answered: false, half_slip: false, left_over: false };
        for item in &items {
            search.answered |= search.whole(item) || search.found(&names_of(item)).is_some();
            search.titled |= matches!(kind_label(item), "Song" | "Album" | "Single" | "EP" | "Artist")
                && core_words(&item.title).concat() == search.typed.concat();
        }
        if !search.answered {
            search.half_slip = true;
            search.answered = items.iter().any(|i| search.found(&names_of(i)).is_some());
            search.half_slip = search.answered;
        }
        if !search.answered {
            search.left_over = items.iter().any(|i| search.title_and_artist(i));
            search.answered = search.left_over;
        }
        search
    }

    /// Whether the whole title and artist of a song or video were typed, each
    /// in one piece.
    fn title_and_artist(&self, item: &Item) -> bool {
        let places = |name: &[String]| -> Vec<std::ops::Range<usize>> {
            let count = name.len().max(1);
            self.typed.windows(count).enumerate().filter(|(_, typed)| *typed == name).map(|(at, _)| at..at + count).collect()
        };
        let titles = places(&core_words(&item.title));
        item.video_id.is_some()
            && artists_of(item).iter().flat_map(|artist| places(artist)).any(|a| titles.iter().any(|t| t.end <= a.start || a.end <= t.start))
    }

    /// Whether `item` is the song typed before a "from", what follows being
    /// the film or album it is from: "shallow from a star is born".
    fn from_elsewhere(&self, item: &Item) -> bool {
        let Some(from) = self.typed.iter().position(|w| w == "from") else { return false };
        let (song, source) = (&self.typed[..from], &self.typed[from + 1..]);
        item.video_id.is_some()
            && !self.titled
            && !source.is_empty()
            // "halo from glastonbury live" wants that take.
            && !source.iter().any(|w| TAKES.contains(&w.as_str()))
            && (song.concat() == core_words(&item.title).concat() || self.title_and_artist(item))
    }

    fn found(&self, names: &[Vec<String>]) -> Option<usize> {
        found(&self.typed, names, self.half_slip)
    }

    /// Whether `item` is called what was typed, no more and no less.
    pub(crate) fn whole(&self, item: &Item) -> bool {
        let typed = words(&self.query).concat();
        let raw = self.query.trim().to_lowercase();
        // A name of symbols alone, as "÷", has no words.
        !typed.is_empty() && words(&item.title).concat() == typed || !raw.is_empty() && item.title.trim().to_lowercase() == raw
    }

    /// Whether the title alone is what was typed, a long one give or take a
    /// slip: "i got a feeling" is I Gotta Feeling.
    fn titles(&self, item: &Item) -> bool {
        let (typed, title) = (self.typed.concat(), core_words(&item.title).concat());
        typed == title || typed.chars().count() >= 8 && near(&typed, &title)
    }

    fn fit(&self, item: &Item) -> Fit {
        if self.left_over {
            return self.title_and_artist(item).then_some((Reverse(0), true));
        }
        // As good as a cover with the film in its title.
        if self.from_elsewhere(item) {
            return Some((Reverse(0), self.title_and_artist(item)));
        }
        let Some(slips) = self.found(&names_of(item)) else {
            // Behind whatever has every word.
            return (!self.titled && self.title_and_artist(item)).then_some((Reverse(usize::MAX), true));
        };
        let title = core_words(&item.title);
        // Neither the title nor the artists alone are all that was typed.
        let named = !self.titled
            && self.has_title(&title)
            && self.found(&[title]).is_none()
            && self.found(&artists_of(item)).is_none();
        Some((Reverse(slips), named))
    }

    /// Whether the whole of `title` was typed.
    fn has_title(&self, title: &[String]) -> bool {
        let typed = &self.typed;
        let (joined, count) = (title.concat(), typed.len());
        !title.is_empty()
            && (title.iter().all(|t| JOINERS.contains(&t.as_str()) || typed.iter().any(|w| w == t || near(w, t)))
                && title.iter().any(|t| typed.iter().any(|w| w == t || near(w, t)))
                || (0..count).any(|from| (from + 1..=count).any(|to| typed[from..to].concat() == joined)))
    }

    /// Where `item` belongs among the results, better being greater: remakes
    /// nobody asked for last, then by its fit, then a live take of the song
    /// typed after the song itself, then one by the artist typed before a
    /// cover that has the name in its title.
    pub(crate) fn order(&self, item: &Item) -> (bool, Fit, bool, bool) {
        let take = other_take(&item.title, &self.query) && self.has_title(&core_words(&item.title));
        let theirs = !self.titled && self.title_and_artist(item);
        (!is_variant(&item.title, &self.query), self.fit(item), !take, theirs)
    }
}

/// The words of a search, those in brackets only when there are no others.
fn typed_words(query: &str) -> Vec<String> {
    Some(plain_words(query)).filter(|w| !w.is_empty()).unwrap_or_else(|| words(query))
}

/// The names of who made `item`: those with a link, and its line's, which
/// also has the ones without.
fn artists_of(item: &Item) -> Vec<Vec<String>> {
    let line = crate::history::artist_of(item);
    item.artists.iter().map(|(name, _)| words(name)).chain([words(&line)]).collect()
}

/// Everything a search can find `item` by. Its title counts with and without
/// what is in brackets: "Timeless (with Playboi Carti)".
fn names_of(item: &Item) -> Vec<Vec<String>> {
    let mut names = artists_of(item);
    names.extend([plain_words(&item.title), words(&item.title)]);
    names
}

/// Words a search joins names with, which the result may write otherwise
/// ("&") or not at all.
const JOINERS: [&str; 8] = ["and", "x", "vs", "feat", "ft", "featuring", "by", "with"];
/// Words often typed around a name that may be in none of the result's. One
/// that has them fits better: "video games" is not "Games".
const FILLERS: [&str; 9] = ["the", "from", "song", "music", "official", "video", "audio", "lyrics", "lyric"];

/// Whether all the searched words are in `names`, and if so how many only by
/// a near spelling, or left out as `FILLERS`. A word counts when it starts one of a name: "levitat"
/// matches Levitating, not Unstoppable. Words written together on one side
/// match too: "after party" and AFTERPARTY. With `half_slip` the last word
/// also counts when it starts one by a near spelling: "levtat".
fn found(typed: &[String], names: &[Vec<String>], half_slip: bool) -> Option<usize> {
    let half = |at: usize, w: &str| half_slip && at + 1 == typed.len() && near_start(&typed[at], w);
    let starts = |text: &str| {
        names.iter().any(|name| {
            (0..name.len()).any(|n| name[n..].concat().starts_with(text))
                // Japanese and Chinese put no spaces between words.
                || text.chars().all(unspaced) && name.concat().contains(text)
        })
    };
    let (mut at, mut slips, mut any) = (0, 0, false);
    while at < typed.len() {
        // The searched words from `at` that together start words of a name.
        let run = (at + 1..=typed.len()).take_while(|&end| starts(&typed[at..end].concat())).count();
        if run > 0 {
            any = true;
        } else if names.iter().flatten().any(|w| near(&typed[at], w) || half(at, w)) {
            any = true;
            slips += 1;
        } else if FILLERS.contains(&typed[at].as_str()) {
            slips += 1;
        } else if !JOINERS.contains(&typed[at].as_str()) {
            return None;
        }
        at += run.max(1);
    }
    any.then_some(slips)
}

/// Whether `c` is Japanese kana or a Chinese character.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}

/// Whether two words of four letters or more are one slip apart: a letter
/// missed, added, changed, or swapped with the next. Numbers are never near.
fn near(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().min(b.len()) < 4 || a.len().abs_diff(b.len()) > 1 || a.iter().chain(&b).any(|c| c.is_ascii_digit()) {
        return false;
    }
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => *a == b[1..],
        std::cmp::Ordering::Greater => a[1..] == *b,
        std::cmp::Ordering::Equal => {
            a.is_empty() || a[1..] == b[1..] || a.len() > 1 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]
        }
    }
}

/// Whether `typed`, of five letters or more, is `near` the start of the
/// longer `word`. Their first and last letters must agree: "stars" is as
/// likely another word as the start of "started" gone wrong.
fn near_start(typed: &str, word: &str) -> bool {
    let (typed_letters, letters): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.chars().collect());
    let count = typed_letters.len();
    count >= 5
        && typed_letters.first() == letters.first()
        && (count - 1..=count + 1).any(|n| {
            n < letters.len()
                && typed_letters.last() == letters.get(n - 1)
                && near(typed, &letters[..n].iter().collect::<String>())
        })
}

/// Whether everything searched for is in the song's title and artists.
pub fn answers(query: &str, item: &Item) -> bool {
    item.video_id.is_some() && found(&typed_words(query), &names_of(item), false).is_some()
}

/// Whether the search asks for this very song: its whole title, and the rest
/// of what was typed its artist. Spelling slips are let pass, though not in a
/// word half typed: that is too little to go by for one song alone.
pub(crate) fn asks_for(query: &str, item: &Item) -> bool {
    answers(query, item) && Search::new(query, [item]).fit(item).is_some_and(|(_, named)| named)
}

/// Words that name an edition of the same song after a dash: "Hotel
/// California - 2013 Remaster".
const EDITION: [&str; 13] = [
    "remaster", "remastered", "live", "acoustic", "version", "radio", "edit", "single", "album", "original", "mix",
    "mono", "stereo",
];

/// The words of the song's own name: no brackets, featured artists or
/// edition after a dash.
fn core_words(title: &str) -> Vec<String> {
    let year = |w: &String| w.len() == 4 && w.chars().all(|c| c.is_ascii_digit());
    let edition = |tail: &str| {
        let tail = words(tail);
        tail.iter().all(|w| EDITION.contains(&w.as_str()) || year(w)) && !tail.iter().all(year)
    };
    let bare = split_brackets(title).0.replace(['–', '—'], "-");
    let mut core = match bare.trim().rsplit_once(" - ") {
        Some((head, tail)) if edition(tail) => words(head),
        _ => words(&bare),
    };
    if let Some(n) = core.iter().skip(1).position(|w| matches!(w.as_str(), "feat" | "ft" | "featuring")) {
        core.truncate(n + 1);
    }
    if core.is_empty() {
        words(title)
    } else {
        core
    }
}

/// Whether `video` is a video of `song`: the song's title is in the
/// video's, and so is its artist unless the video is by one of its artists.
fn song_of_video(song: &Item, video: &Item) -> bool {
    let title = plain_words(&song.title);
    let in_video = plain_words(&video.title);
    let has = |words: &[String]| !words.is_empty() && in_video.windows(words.len()).any(|w| w == words);
    if !has(&title) {
        return false;
    }
    let by = first_artist(video);
    song.artists.iter().any(|(name, _)| by.as_ref() == Some(&name.to_lowercase()))
        || has(&plain_words(&first_artist(song).unwrap_or_default()))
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
pub fn bare_copy(a: &Item, b: &Item) -> bool {
    let artist = |i: &Item| first_artist(i).or_else(|| Some(Parts::of(i).by.to_lowercase()).filter(|by| !by.is_empty()));
    Group::of(a) == Group::Songs
        && Group::of(b) == Group::Songs
        && (popularity(a) == 0) != (popularity(b) == 0)
        // "Halo (Live)" is no copy of "Halo", whatever was searched for.
        && [a, b].iter().all(|i| !is_variant(&i.title, "") && !other_take(&i.title, ""))
        && !plain_words(&a.title).is_empty()
        && plain_words(&a.title) == plain_words(&b.title)
        && artist(a).is_some()
        && artist(a) == artist(b)
}

fn first_artist(item: &Item) -> Option<String> {
    item.artists.first().map(|(name, _)| name.to_lowercase())
}

/// Words that mark an upload as a remake of a song rather than the song.
const VARIANTS: [&str; 7] = ["slowed", "reverb", "sped up", "speed up", "nightcore", "8d", "bass boosted"];
/// More of them, which a song's own name can start with: "Cover Me Up".
const LATER_VARIANTS: [&str; 9] = [
    "lyrics", "karaoke", "instrumental", "cover", "remix", "tribute", "made famous", "in the style of", "originally performed",
];
/// The artist's own other takes of a song.
const TAKES: [&str; 2] = ["live", "acoustic"];

/// Whether `title` is a remake of a song, as "she's my collar (slowed +
/// reverbed)", when the search did not ask for one. A search naming any
/// kind of remake wants them, so none counts then.
pub(crate) fn is_variant(title: &str, query: &str) -> bool {
    // From the start of a word: "reverbed", but not the "cover" in "Discover".
    let says = |said: &[String], kinds: &[&str]| {
        let said = format!(" {}", said.join(" "));
        kinds.iter().any(|k| said.contains(&format!(" {k}")))
    };
    let (title, query) = (words(title), words(query));
    !says(&query, &VARIANTS)
        && !says(&query, &LATER_VARIANTS)
        && (says(&title, &VARIANTS) || says(title.get(1..).unwrap_or_default(), &LATER_VARIANTS))
}

/// Whether `title` is a live or acoustic take, said in brackets or after a
/// dash, when the search did not ask for one. "Live Forever" is not.
fn other_take(title: &str, query: &str) -> bool {
    let take = |w: &String| TAKES.contains(&w.as_str());
    if words(query).iter().any(take) {
        return false;
    }
    let (bare, inside) = split_brackets(title);
    if words(&inside).iter().any(take) {
        return true;
    }
    let bare = bare.replace(['–', '—'], "-");
    let Some((_, tail)) = bare.trim().rsplit_once(" - ") else { return false };
    let tail = words(tail);
    let place = ["at", "from", "in", "on", "version", "session", "sessions", "video", "performance", "acoustic"];
    tail.first().is_some_and(take) && tail.get(1).is_none_or(|w| place.contains(&w.as_str()))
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
    fn the_song_the_suggested_searches_name_comes_first() {
        let by = |title: &str, plays: &str| item(Kind::Song, title, &format!("Song • Somebody • {plays}"), title);
        let page = |top: &str| Page {
            shelves: vec![
                Shelf { title: TOP.into(), items: vec![by(top, "20M plays")], ..Default::default() },
                Shelf { items: vec![by("Slice", "2.1M plays"), by("Slice of Heaven (feat. Herbs)", "9.8M plays"), by("Slice of Life", "50M plays")], ..Default::default() },
            ],
            ..Default::default()
        };
        let first = |top: &str, typed: &str, suggested: &[&str]| {
            let mut page = page(top);
            lead_with_suggested(&mut page, typed, &suggested.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            top_and_rest(page.shelves, typed).0.unwrap().title
        };
        let heaven = ["slice", "slice of heaven", "slice of heaven dave dobbyn", "slice of heaven dom dolla"];
        assert_eq!(first("Take A Slice", "slice", &heaven), "Slice of Heaven (feat. Herbs)");
        assert_eq!(first("Slice", "slice", &heaven), "Slice");
        assert_eq!(first("Take A Slice", "slice", &["slice of heaven", "slice of life", "slice by five for fighting"]), "Take A Slice");
        assert_eq!(first("Take A Slice", "take a slice", &heaven), "Take A Slice");
    }

    /// What the suggested searches change, for each of `TONEARM_QUERIES`
    /// (separated by `|`). Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn live_suggested_first() {
        let client = crate::innertube::Client::new();
        let queries = std::env::var("TONEARM_QUERIES").unwrap_or_else(|_| "slice|halo|good d".into());
        let queries: Vec<&str> = queries.split('|').collect();
        for some in queries.chunks(3) {
            std::thread::scope(|scope| {
                for query in some {
                    let client = &client;
                    scope.spawn(move || {
                        let (before, suggested) = match (crate::youtube_songs::search_in(client, query, 0), client.suggest(query)) {
                            (Ok(before), Ok((suggested, _))) => (before, suggested),
                            (before, suggested) => return println!("{query:?}: failed, {:?} {:?}", before.err(), suggested.err()),
                        };
                        let mut after = before.clone();
                        lead_with_suggested(&mut after, query, &suggested);
                        let top = |page: Page| top_and_rest(page.shelves, query).0.map(|i| format!("{} | {}", i.title, i.subtitle)).unwrap_or_default();
                        let (before, after) = (top(before), top(after));
                        println!("{} {query:?}: {before}{}\n      {suggested:?}", if before == after { "same" } else { "NEW " }, if before == after { String::new() } else { format!("  ->  {after}") });
                    });
                }
            });
        }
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

    fn by(title: &str, line: &str, artist: &str) -> Item {
        Item { artists: vec![(artist.into(), None)], ..item(Kind::Song, title, line, &format!("{title} {artist}")) }
    }

    fn listed(items: &[Item]) -> Page {
        Page { shelves: vec![Shelf { items: items.to_vec(), ..Default::default() }], ..Default::default() }
    }

    /// The titles of a tab's list, as the app shows it.
    fn tab(items: &[Item], query: &str) -> Vec<String> {
        let mut page = listed(items);
        tidy_tab(&mut page, query);
        page.shelves[0].items.iter().map(|i| i.title.clone()).collect()
    }

    /// The top result of All, the first item being YouTube Music's pick.
    fn top(items: &[Item], query: &str) -> String {
        let mut page = listed(&items[1..]);
        page.shelves.insert(0, Shelf { title: TOP.into(), items: vec![items[0].clone()], ..Default::default() });
        group(&mut page, query);
        page.shelves[0].items[0].title.clone()
    }

    #[test]
    fn a_spelling_slip_still_finds_the_song() {
        let songs = [
            by("Party With The Boys", "Song • Don Toliver • 900M plays", "Don Toliver"),
            by("After Party", "Don Toliver", "Don Toliver"),
        ];
        assert_eq!(tab(&songs, "afer party don tolivr")[0], "After Party");
        assert_eq!(top(&songs, "afer party don tolivr"), "After Party");
        assert!(answers("beyonse halo", &by("Halo", "", "Beyoncé")));
        assert!(answers("blindign lights", &by("Blinding Lights", "", "The Weeknd")));
        // Short words and numbers match exactly, and one slip is the most.
        assert!(!answers("yoi", &by("You", "", "Someone")));
        assert!(!answers("1988", &by("1989", "", "Taylor Swift")));
        assert!(!answers("beyonnnse", &by("Halo", "", "Beyoncé")));
    }

    #[test]
    fn a_slip_in_a_half_typed_word_still_finds_the_song() {
        let songs = [
            by("Unstoppable", "Song • Sia • 900M plays", "Sia"),
            by("Levitating", "Song • Dua Lipa • 800M plays", "Dua Lipa"),
        ];
        // A letter missed, added, changed and swapped with the next.
        for typed in ["levtat", "levvita", "levotat", "leivtat", "dua lipa levtat"] {
            assert_eq!(tab(&songs, typed)[0], "Levitating", "{typed}");
            assert_eq!(top(&songs, typed), "Levitating", "{typed}");
        }
    }

    #[test]
    fn a_half_typed_slip_counts_only_where_nothing_else_answers() {
        // "house" is spelt right: Horseman is no better an answer than before.
        let songs = [
            by("Something Else", "Song • A • 900M plays", "A"),
            by("Horseman", "Song • B • 900M plays", "B"),
            by("House", "Song • C • 900M plays", "C"),
        ];
        assert_eq!(tab(&songs, "house"), ["House", "Something Else", "Horseman"]);
        // Too short, ending on another letter, two slips, or not the last
        // word: YouTube Music's order stays.
        for (typed, title) in [("lvit", "Levitating"), ("stars", "Started"), ("lvtat", "Levitating"), ("levtat b", "Levitating")] {
            let songs = [by("Unstoppable", "Song • A • 1K plays", "A"), by(title, "Song • B • 900M plays", "B")];
            assert_eq!(tab(&songs, typed), ["Unstoppable", title], "{typed}");
            assert_eq!(top(&songs, typed), "Unstoppable", "{typed}");
        }
        // One song alone isn't taken for the one meant.
        assert!(!answers("halo beyocn", &by("Halo", "", "Beyoncé")));
        assert!(!asks_for("halo beyocn", &by("Halo", "", "Beyoncé")));
        assert!(asks_for("halo beyonse", &by("Halo", "", "Beyoncé")));
    }

    #[test]
    fn an_exact_word_beats_a_near_one() {
        let songs = [by("Light", "Song • A • 900M plays", "A"), by("Night", "Song • B • 200M plays", "B")];
        assert_eq!(tab(&songs, "night"), ["Night", "Light"]);
        assert_eq!(top(&songs, "night"), "Night");
        let mut all = listed(&songs);
        group(&mut all, "night");
        assert_eq!(all.shelves[0].items[0].title, "Night");
    }

    #[test]
    fn a_title_is_not_split_into_a_song_and_an_artist() {
        let songs = [
            by("Love Me", "Song • Lil Wayne • 300M plays", "Lil Wayne"),
            by("Love", "Song • Meghan • 1K plays", "Meghan"),
        ];
        assert_eq!(top(&songs, "love me"), "Love Me");
        assert_eq!(tab(&songs, "love me"), ["Love Me", "Love"]);
        // An artist's name alone asks for no song of theirs called part of it.
        let songs = [
            by("Style", "Song • Taylor Swift • 900M plays", "Taylor Swift"),
            by("Taylor", "Song • Taylor Swift • 1K plays", "Taylor Swift"),
        ];
        assert_eq!(top(&songs, "taylor swift"), "Style");
        assert_eq!(tab(&songs, "taylor swift"), ["Style", "Taylor"]);
    }

    #[test]
    fn a_half_typed_artist_still_tops_the_song_over_the_artist() {
        let results = [
            item(Kind::Artist, "Don Toliver", "Artist • 40M monthly audience", "UCdon"),
            by("No Pole", "Song • Don Toliver • 251M plays", "Don Toliver"),
            by("After Party", "Song • Don Toliver • 700M plays", "Don Toliver"),
        ];
        assert_eq!(top(&results, "after party don tol"), "After Party");
        // The artist's own name keeps them on top.
        assert_eq!(top(&results, "don toliver"), "Don Toliver");
    }

    #[test]
    fn the_main_version_leads_unless_a_kind_was_named() {
        let songs = [
            by("Timeless (Remix)", "Song • The Weeknd • 90M plays", "The Weeknd"),
            by("Timeless (with Playboi Carti)", "Song • The Weeknd • 800M plays", "The Weeknd"),
        ];
        assert_eq!(tab(&songs, "timeless weeknd carti")[0], "Timeless (with Playboi Carti)");
        assert_eq!(top(&songs, "timeless weeknd carti"), "Timeless (with Playboi Carti)");
        assert_eq!(tab(&songs, "timeless remix")[0], "Timeless (Remix)");

        let songs = [
            by("No Pole (Live)", "Song • Don Toliver • 9M plays", "Don Toliver"),
            by("No Pole (slowed)", "Song • Don Toliver • 90M plays", "Don Toliver"),
            by("No Pole - Acoustic", "Song • Don Toliver • 1M plays", "Don Toliver"),
            by("No Pole", "Song • Don Toliver • 251M plays", "Don Toliver"),
        ];
        assert_eq!(tab(&songs, "no pole"), ["No Pole", "No Pole (Live)", "No Pole - Acoustic", "No Pole (slowed)"]);
        assert_eq!(top(&songs, "no pole"), "No Pole");
        for (kind, first) in [("live", 0), ("slowed", 1), ("acoustic", 2)] {
            assert_eq!(tab(&songs, &format!("no pole {kind}"))[0], songs[first].title);
            assert_eq!(top(&songs, &format!("no pole don toliver {kind}")), songs[first].title);
        }
    }

    #[test]
    fn a_songs_own_name_is_not_taken_for_a_kind() {
        assert!(!is_variant("Discover", ""));
        assert!(!is_variant("Cover Me Up", ""));
        assert!(is_variant("Halo (Cover)", ""));
        assert!(!other_take("Oasis - Live Forever", ""));
        assert!(!other_take("Alive", ""));
        assert!(other_take("Halo - Live at Wembley", ""));
        assert_eq!(core_words("Hotel California - 2013 Remaster"), ["hotel", "california"]);
        assert_eq!(core_words("Timeless feat. Playboi Carti"), ["timeless"]);
        assert_eq!(core_words("Taylor Swift - 1989"), ["taylor", "swift", "1989"]);
    }

    #[test]
    fn a_live_take_is_no_copy_of_the_song() {
        let songs = [by("Halo (Live)", "Beyoncé", "Beyoncé"), by("Halo", "Song • Beyoncé • 900M plays", "Beyoncé")];
        assert!(!bare_copy(&songs[0], &songs[1]));
        assert_eq!(top(&songs, "halo live"), "Halo (Live)");
    }

    #[test]
    fn names_joined_another_way_are_found() {
        assert!(answers("sound of silence simon and garfunkel", &by("The Sound of Silence", "", "Simon & Garfunkel")));
        assert!(answers("halo by beyonce", &by("Halo", "", "Beyoncé")));
        assert!(answers("timeless weeknd x carti", &by("Timeless", "Song • The Weeknd & Playboi Carti", "The Weeknd")));
        assert!(!answers("and", &by("Halo", "", "Beyoncé")));
    }

    #[test]
    fn words_around_a_name_dont_hide_the_song() {
        let songs = [
            by("Dave Dobbyn VS Dom Dolla", "Video • DJ2045 • 14K views", "DJ2045"),
            by("Love You Like I Should", "Song • Dave Dobbyn", "Dave Dobbyn"),
            by("Nuclear Waste", "Song • Herbs", "Herbs"),
            by("Slice of Heaven (feat. Herbs)", "Song • Dave Dobbyn", "Dave Dobbyn"),
        ];
        for around in ["with herbs", "official audio", "song", "footrot flats", "from the movie footrot flats"] {
            let typed = format!("slice of heaven dave dobbyn {around}");
            assert_eq!(top(&songs, &typed), songs[3].title, "{typed}");
            assert_eq!(tab(&songs, &typed)[0], songs[3].title, "{typed}");
        }
        // The words count where a result has them.
        let songs = [by("Games", "Song • A • 900M plays", "A"), by("Video Games", "Song • Lana Del Rey • 1M plays", "Lana Del Rey")];
        assert_eq!(tab(&songs, "video games")[0], "Video Games");
        // A name typed once is not both the title and the artist.
        let songs = [by("Something", "Song • A", "A"), by("Herbs", "Song • Herbs", "Herbs")];
        assert_eq!(tab(&songs, "growing herbs indoors")[0], "Something");
    }

    #[test]
    fn a_song_typed_with_the_film_or_album_it_is_from_is_on_top() {
        let mut shallow = by("Shallow", "Song • Lady Gaga & Bradley Cooper • 2.7B plays", "Lady Gaga");
        shallow.artists.push(("Bradley Cooper".into(), None));
        let film = "Shallow (from A Star Is Born) (Official Music Video)";
        let songs = [
            Item { artists: vec![("Bradley Cooper".into(), None)], ..item(Kind::Song, film, "Video • Bradley Cooper • 1.9B views", "v") },
            by("Always Remember Us This Way", "Song • Lady Gaga • 1.4B plays", "Lady Gaga"),
            by("Shallow (From A Star Is Born)", "Song • Covers • 121 plays", "Covers"),
            shallow,
        ];
        assert_eq!(top(&songs, "shallow from a star is born"), "Shallow");
        assert_eq!(top(&songs, "shallow from a star is born live"), film);

        let opera = Item { artists: vec![("Queen".into(), None)], ..item(Kind::Album, "A Night At The Opera", "Album • Queen • 1975", "a") };
        let songs = [
            opera,
            by("Death On Two Legs", "Song • Queen • 11M plays", "Queen"),
            by("Bohemian Rhapsody", "Song • Queen • 2.7B plays", "Queen"),
            by("Queen - Bohemian Rhapsody (A Night At The Opera)", "Video • Fan • 9K views", "Fan"),
        ];
        assert_eq!(top(&songs, "bohemian rhapsody by queen from a night at the opera"), "Bohemian Rhapsody");
        assert_eq!(top(&songs, "a night at the opera"), "A Night At The Opera");
    }

    #[test]
    fn a_title_typed_is_the_far_better_known_song() {
        let songs = [
            by("Biarkan Berlalu", "Song • Hello • 19M plays", "Hello"),
            by("Hello", "Song • Hawk Nelson • 1.8M plays", "Hawk Nelson"),
            by("Hello", "Song • Adele • 3.5B plays", "Adele"),
        ];
        assert_eq!(top_and_rest(vec![Shelf { title: TOP.into(), items: songs.to_vec(), ..Default::default() }], "hello").0.unwrap().subtitle, songs[2].subtitle);
        let songs = [
            by("I've Got a Feeling", "Song • Elenco • 149M plays", "Elenco"),
            by("I Gotta Feeling", "Song • The Black Eyed Peas • 1.8B plays", "The Black Eyed Peas"),
        ];
        assert_eq!(top(&songs, "i got a feeling"), songs[1].title);
        let songs = [
            by("Christmas (Baby Please Come Home)", "Song • Mariah Carey • 68M plays", "Mariah Carey"),
            by("All I Want for Christmas Is You", "Song • Mariah Carey • 2.6B plays", "Mariah Carey"),
        ];
        assert_eq!(top(&songs, "mariah carey christmas"), songs[1].title);
        assert_eq!(top(&songs, "mariah carey christmas baby please come home"), songs[0].title);
        // One named with its artist stays, however little known.
        let songs = [by("Hello", "Song • Oasis • 15M plays", "Oasis"), by("Hello", "Song • Adele • 3.5B plays", "Adele")];
        assert_eq!(top_and_rest(vec![Shelf { title: TOP.into(), items: songs.to_vec(), ..Default::default() }], "hello oasis").0.unwrap().subtitle, songs[0].subtitle);
    }

    #[test]
    fn a_tribute_goes_after_the_song() {
        let songs = [
            by("Sweet Child O' Mine (Made Famous by Guns N' Roses)", "Song • The Rock Stars • 353K plays", "The Rock Stars"),
            by("Sweet Child O' Mine", "Song • Guns N' Roses • 3.2B plays", "Guns N' Roses"),
        ];
        assert_eq!(top(&songs, "sweet child o mine guns n roses"), songs[1].title);
        assert!(!is_variant("Tribute", ""));
        let songs = [
            by("One Dance (feat. Aubrey Graham Drake)", "Song • Mar Ortega • 2M plays", "Mar Ortega"),
            by("One Dance", "Song • Drake • 3.9B plays", "Drake"),
        ];
        assert_eq!(top(&songs, "one dance drake"), songs[1].title);
    }

    #[test]
    fn lyrics_keep_youtube_musics_order() {
        // Words of the line, plays and remakes that would each move a song.
        let songs = [
            by("Blinding Lights", "Song • The Weeknd • 1K plays", "The Weeknd"),
            by("Call Me Maybe", "Song • Carly Rae Jepsen • 2B plays", "Carly Rae Jepsen"),
            by("Blinding Lights (Live)", "Song • The Weeknd • 5M plays", "The Weeknd"),
            by("Trying (Remix)", "Song • Someone • 3M plays", "Someone"),
            by("Own", "Song • Someone • 90M plays", "Someone"),
        ];
        let titles: Vec<String> = songs.iter().map(|i| i.title.clone()).collect();
        let line = "ive been trying to call ive been on my own";
        assert_eq!(tab(&songs, line), titles);
        assert_eq!(top(&songs, line), titles[0]);
        let mut all = listed(&songs);
        group(&mut all, line);
        assert_eq!(all.shelves[0].items.iter().map(|i| i.title.clone()).collect::<Vec<_>>(), titles);
    }

    #[test]
    fn other_scripts_and_symbols_are_found() {
        assert!(answers("夜に駆ける yoasobi", &by("夜に駆ける", "", "YOASOBI")));
        assert!(answers("駆ける", &by("夜に駆ける", "", "YOASOBI")));
        assert!(answers("좋은날 아이유", &by("좋은 날", "", "아이유")));
        assert!(answers("группа крови кино", &by("Группа крови", "", "Кино")));
        assert!(answers("praise the lord asap rocky", &by("Praise The Lord", "", "A$AP Rocky")));
        assert!(answers("pink so what", &by("So What", "", "P!nk")));
        assert!(answers("acdc thunderstruck", &by("Thunderstruck", "", "AC/DC")));
        assert!(answers("mood 24k goldn", &by("Mood", "", "24kGoldn")));
    }

    #[test]
    fn an_exact_name_leads_the_albums_artists_and_playlists() {
        let first = |kind: Kind, names: [&str; 3], query: &str| {
            tab(&names.map(|n| item(kind, n, "", &format!("exact {n}"))), query)[0].clone()
        };
        assert_eq!(first(Kind::Album, ["Octane (Deluxe)", "Octane Nights", "OCTANE"], "octane"), "OCTANE");
        assert_eq!(first(Kind::Artist, ["Rocky", "A$AP Rocky Type Beat", "A$AP Rocky"], "asap rocky"), "A$AP Rocky");
        assert_eq!(first(Kind::Playlist, ["Gym Hits 2026", "Best Gym Hits", "Gym Hits"], "gym hits"), "Gym Hits");
        assert_eq!(first(Kind::Album, ["Divide", "Plus", "÷"], "÷"), "÷");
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
