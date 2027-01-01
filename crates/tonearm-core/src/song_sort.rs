//! A song list's sorts, both apps': a playlist or album's songs put in
//! order by a column, or left in the list's own order.

use crate::innertube::model::Item;

/// The sort that puts the songs in the order that mixes best (`mix_places`),
/// which `order` can't, as it takes the songs themselves, not a key each.
pub const MIX: i32 = 7;

/// By who added each song, only offered where they are shown.
pub const ADDED_BY: i32 = 8;

/// By how often YouTube Music says each song was played, only offered where
/// that is shown.
pub const PLAYS: i32 = 9;

/// By tempo, and by key in the order of the Camelot wheel. Like `MIX` they
/// read each song's analysis (`worked_out`).
pub const BPM: i32 = 10;
pub const KEY: i32 = 11;

/// The sorts, in their menu's order: the column number both apps keep and
/// its name. 0 is the list's own order, named by `own_order_name`; the order
/// that mixes best comes right after it.
const SORTS: [(i32, &str); 10] = [
    (0, ""),
    (MIX, "DJ order"),
    (1, "Title"),
    (6, "Artist"),
    (2, "Album"),
    (5, "Duration"),
    (PLAYS, "Plays"),
    (BPM, "BPM"),
    (KEY, "Key"),
    (ADDED_BY, "Added by"),
];

/// The sorts a list offers. `adders`: it shows who added each song. The one
/// by who added them is last, so the rest keep their places. `plays`: it shows
/// each song's plays. `tempo`: the app can sort by tempo and key, which the
/// Android build can't yet.
pub fn sorts(adders: bool, plays: bool, tempo: bool) -> Vec<(i32, &'static str)> {
    let offered = |column| match column {
        ADDED_BY => adders,
        PLAYS => plays,
        BPM | KEY => tempo,
        _ => true,
    };
    SORTS.into_iter().filter(|(column, _)| offered(*column)).collect()
}

/// Whether a sort starts with the highest: the most played come first.
pub fn falls_first(column: i32) -> bool {
    column == PLAYS
}

/// Whether a sort reads the songs' analyses, so is for `worked_out`.
pub fn reads_analysis(column: i32) -> bool {
    matches!(column, MIX | BPM | KEY)
}

/// `order` for the sorts that read each song's analysis, so not for the
/// thread that draws. Songs not analysed go last.
pub fn worked_out(songs: &[Item], column: i32, descending: bool) -> Vec<usize> {
    if column == MIX {
        return mix_places(songs);
    }
    let ids: Vec<String> = songs.iter().filter_map(|song| song.video_id.clone()).collect();
    let known = crate::library::summaries(&ids);
    let keys: Vec<String> = songs
        .iter()
        .map(|song| song.video_id.as_ref().and_then(|id| known.get(id)).map(|summary| analysis_key(column, summary)).unwrap_or_default())
        .collect();
    order(&keys, column, descending)
}

/// What a song sorts by in `BPM` or `KEY`, as its row shows them.
fn analysis_key(column: i32, summary: &crate::library::Summary) -> String {
    let (bpm, camelot) = summary.shown();
    match column {
        BPM if !bpm.is_empty() => format!("{:0>4}", bpm.trim_start_matches('~')),
        KEY if !camelot.is_empty() => format!("{camelot:0>3}"),
        _ => String::new(),
    }
}

/// What a song sorts by in `PLAYS`.
pub fn plays_key(song: &Item) -> String {
    song.plays().map(|plays| format!("{:020.0}", crate::item_line::count(plays))).unwrap_or_default()
}

/// The places of a list's `songs` in the order that mixes best: each song
/// the one that best follows the one before, by tempo, key and sound, or
/// that has a mix made by hand from it, starting with the list's first; then the songs not analysed yet, which
/// can't be placed, in the list's own order. Reads each song's analysis and
/// may ask the Tonearm account for its verified mixes, so not for the thread that draws.
pub fn mix_places(songs: &[Item]) -> Vec<usize> {
    let (mut order, unknown) = crate::dj::order_places(songs, false);
    order.extend(unknown);
    order
}

/// The list's own order by name: an album's, or a playlist's own.
pub fn own_order_name(album: bool) -> &'static str {
    if album {
        "Album order"
    } else {
        "Custom order"
    }
}

/// A sort's name, as its menu has it.
pub fn name(column: i32, album: bool) -> &'static str {
    SORTS.iter().find(|(sort, _)| *sort == column && *sort != 0).map_or(own_order_name(album), |(_, name)| name)
}

/// What a song sorts by in a column: its words in lowercase, or its length
/// ("3:08", "1:02:10") as seconds padded to sort as numbers. Empty when it
/// has none. `adders`: who added it (`Item::adders`).
pub fn key<'a>(
    column: i32,
    title: &str,
    artist: &str,
    album: &str,
    duration: &str,
    adders: impl Iterator<Item = &'a str>,
) -> String {
    match column {
        1 => title.to_lowercase(),
        6 => artist.to_lowercase(),
        2 => album.to_lowercase(),
        5 => crate::words::clock_parse(duration).map(|n| format!("{n:010}")).unwrap_or_default(),
        ADDED_BY => adders.collect::<Vec<_>>().join(", ").to_lowercase(),
        _ => String::new(),
    }
}

/// The list's songs in a sort, as their places in its own order, given
/// each one's `key`. Songs with nothing to sort by (no album) go last
/// either way, and songs alike keep their own order.
pub fn order(keys: &[String], column: i32, descending: bool) -> Vec<usize> {
    let mut places: Vec<usize> = (0..keys.len()).collect();
    places.sort_by(|&a, &b| {
        let (ka, kb) = (&keys[a], &keys[b]);
        let order = if column == 0 { a.cmp(&b) } else { ka.cmp(kb) };
        let order = if descending { order.reverse() } else { order };
        let blank = if column == 0 { std::cmp::Ordering::Equal } else { ka.is_empty().cmp(&kb.is_empty()) };
        blank.then(order).then(a.cmp(&b))
    });
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(column: i32, songs: &[(&str, &str, &str, &str)]) -> Vec<String> {
        songs.iter().map(|(t, a, al, d)| key(column, t, a, al, d, std::iter::empty())).collect()
    }

    #[test]
    fn durations_sort_as_numbers() {
        let songs = [("a", "", "", "10:00"), ("b", "", "", "9:59"), ("c", "", "", "1:00:00")];
        assert_eq!(order(&keys(5, &songs), 5, false), vec![1, 0, 2]);
        assert_eq!(order(&keys(5, &songs), 5, true), vec![2, 0, 1]);
    }

    #[test]
    fn songs_without_an_album_go_last_either_way() {
        let songs = [("a", "", "", ""), ("b", "", "Zed", ""), ("c", "", "alpha", "")];
        assert_eq!(order(&keys(2, &songs), 2, false), vec![2, 1, 0]);
        assert_eq!(order(&keys(2, &songs), 2, true), vec![1, 2, 0]);
    }

    #[test]
    fn songs_sort_by_who_added_them() {
        let by = |people: &'static [&str]| key(ADDED_BY, "", "", "", "", people.iter().copied());
        let keys = [by(&["Sam"]), by(&[]), by(&["alex"]), by(&["Sam"]), by(&["Alex", "Sam"])];
        assert_eq!(order(&keys, ADDED_BY, false), vec![2, 4, 0, 3, 1]);
        assert_eq!(order(&keys, ADDED_BY, true), vec![0, 3, 4, 2, 1]);
        assert!(sorts(true, false, false).iter().any(|(column, _)| *column == ADDED_BY));
        assert_eq!(sorts(false, false, false), &sorts(true, false, false)[..6]);
        assert_eq!(sorts(true, true, true), SORTS);
    }

    #[test]
    fn alike_songs_keep_their_own_order() {
        let songs = [("x", "B", "", ""), ("y", "a", "", ""), ("z", "b", "", "")];
        assert_eq!(order(&keys(6, &songs), 6, false), vec![1, 0, 2]);
        assert_eq!(order(&keys(0, &songs), 0, false), vec![0, 1, 2]);
    }

    #[test]
    fn songs_that_cant_be_placed_stay_in_the_lists_order() {
        let songs: Vec<Item> = ["a", "b", "c"].iter().map(|t| Item { title: t.to_string(), ..Item::default() }).collect();
        assert_eq!(mix_places(&songs), vec![0, 1, 2]);
        assert!(mix_places(&[]).is_empty());
        // Sorted by its key like any other column it leaves the order alone.
        assert_eq!(order(&[String::new(), String::new()], MIX, false), vec![0, 1]);
    }

    #[test]
    fn plays_sort_as_numbers() {
        let played = |line: &str| plays_key(&Item { subtitle: line.into(), ..Item::default() });
        let keys = [played("Eminem • 950M plays"), played("Eminem"), played("Eminem • 2.6B plays"), played("Eminem • 12K plays")];
        assert_eq!(order(&keys, PLAYS, true), vec![2, 0, 3, 1]);
        assert_eq!(order(&keys, PLAYS, false), vec![3, 0, 2, 1]);
    }

    #[test]
    fn tempos_and_keys_sort_as_shown() {
        let of = |bpm, steady, key| crate::library::Summary { bpm, steady, key, key_confidence: 0.9 };
        // 8B, 8A and 3B.
        let songs = [of(128.2, true, Some(0)), of(98.0, false, Some(21)), of(0.0, true, None), of(174.0, true, Some(1))];
        let sorted = |column, falling| order(&songs.iter().map(|s| analysis_key(column, s)).collect::<Vec<_>>(), column, falling);
        assert_eq!(sorted(BPM, false), vec![1, 0, 3, 2]);
        assert_eq!(sorted(BPM, true), vec![3, 0, 1, 2]);
        assert_eq!(sorted(KEY, false), vec![3, 1, 0, 2]);
    }

    #[test]
    fn names() {
        assert_eq!(name(0, true), "Album order");
        assert_eq!(name(0, false), "Custom order");
        assert_eq!(name(6, false), "Artist");
        assert_eq!(name(MIX, false), "DJ order");
    }
}
