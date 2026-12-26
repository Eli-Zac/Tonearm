//! The order lists of your music are shown in, for the whole app: Library's
//! Sort by, and Add to playlist. Recently played goes by when each playlist,
//! album and artist last started a queue, noted here as it happens, kept in
//! the library database and shared over the account (`settings_sync`).

use crate::innertube::model::Item;
use crate::library;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Order {
    /// Last played first, then the rest as their service lists them.
    #[default]
    Recent,
    Name,
    /// By who made it: the artist, or the playlist's maker.
    Creator,
}

/// The orders as Sort by lists them.
pub const ORDERS: [Order; 3] = [Order::Recent, Order::Name, Order::Creator];
pub const NAMES: [&str; 3] = ["Recently played", "A to Z", "Creator"];

const LIBRARY_ORDER: &str = "library-order";

/// Which of `ORDERS` Library was left in on this device.
pub fn library_choice() -> usize {
    let kept = crate::store::load(LIBRARY_ORDER).and_then(|text| text.trim().parse().ok());
    kept.filter(|&choice| choice < ORDERS.len()).unwrap_or(0)
}

pub fn set_library_choice(choice: usize) {
    crate::store::save_soon(LIBRARY_ORDER, &choice.to_string());
}

/// Puts cards or rows in `order`, smart downloads ahead of them all.
pub fn sort(items: &mut [Item], order: Order) {
    match order {
        Order::Recent => recent(items, &times()),
        Order::Name => items.sort_by_cached_key(|item| item.title.to_lowercase()),
        Order::Creator => items.sort_by_cached_key(|item| creator(item).to_lowercase()),
    }
    items.sort_by_key(|item| item.browse_id.as_deref() != Some(crate::offline::smart::ID));
}

/// Puts playlists to pick from in order: Liked Music, Spotify's Liked
/// Songs, then those `has`
/// says already hold the song, then the rest, each part as `Order::Recent`.
pub fn sort_choices<T>(lists: &mut [T], id: impl Fn(&T) -> &str, has: impl Fn(&T) -> bool) {
    choices(lists, id, has, &times());
}

/// Notes a queue started from `from` (a page's id or its playlist's). From
/// anything that isn't a list of its own (a song, a radio), it is the
/// `artist` of the song picked that was played.
pub fn started(from: Option<&str>, artist: Option<&str>) {
    if let Some(key) = from.and_then(key).or_else(|| artist.and_then(key)) {
        library::set_page_played(key, None);
    }
}

/// The id a page's plays are kept under, from its page's id or its
/// playlist's: None for what isn't a playlist, album, artist or podcast.
fn key(id: &str) -> Option<&str> {
    let bare = id.strip_prefix("VL").unwrap_or(id);
    let youtube = ["PL", "OLAK5uy_", "MPREb_", "MPSP", "UC"];
    // A song's id is 11 letters, and may start like any of these.
    let listed = (bare.len() > 11 && youtube.iter().any(|start| bare.starts_with(start))) || matches!(bare, "LM" | "SE");
    let spotify = bare.starts_with(crate::spotify::PREFIX)
        && bare != crate::spotify::CONNECT
        && !bare.starts_with("spotify:track:");
    (listed || spotify).then_some(bare)
}

/// When each was last played, in unix seconds. A play on Spotify itself
/// counts as one here.
fn times() -> HashMap<String, i64> {
    note_earlier_plays();
    let mut played = library::pages_played();
    for (id, at) in crate::spotify::playlists_played() {
        let kept = played.entry(id).or_default();
        *kept = at.max(*kept);
    }
    played
}

/// 0 when never played.
fn last(id: &str, played: &HashMap<String, i64>) -> i64 {
    key(id).and_then(|key| played.get(key)).copied().unwrap_or(0)
}

fn recent(items: &mut [Item], played: &HashMap<String, i64>) {
    items.sort_by_key(|item| {
        // An album is known by its page in one place and by the playlist
        // behind it in another.
        let behind = item.library.as_ref().map(|(playlist, _)| playlist);
        let ids = [item.browse_id.as_ref(), item.playlist_id.as_ref(), behind];
        Reverse(ids.into_iter().flatten().map(|id| last(id, played)).max().unwrap_or(0))
    });
}

fn choices<T>(lists: &mut [T], id: impl Fn(&T) -> &str, has: impl Fn(&T) -> bool, played: &HashMap<String, i64>) {
    lists.sort_by_key(|list| (id(list) != "LM", id(list) != crate::spotify::LIKED, !has(list), Reverse(last(id(list), played))));
}

/// The artist, else the part of the line under the title after its kind
/// ("Playlist • Eli" gives "Eli").
fn creator(item: &Item) -> String {
    if !item.artists.is_empty() {
        return item.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ");
    }
    item.subtitle.split(" • ").nth(1).unwrap_or(&item.subtitle).to_string()
}

/// Once, notes the plays from before they were kept: the record of queues
/// started, and the listening history, which counts opening a page too.
fn note_earlier_plays() {
    const NOTED: &str = "earlier-plays-noted";
    static NOTING: Mutex<bool> = Mutex::new(false);
    let mut noted = NOTING.lock().unwrap_or_else(|e| e.into_inner());
    if *noted {
        return;
    }
    *noted = true;
    if crate::store::load(NOTED).is_some() {
        return;
    }
    let opened = crate::history::History::load().pages_at();
    let opened = opened.into_iter().map(|(id, at)| (id, at as i64));
    for (id, at) in queues_started(&crate::queue_log::read()).into_iter().chain(opened) {
        if let Some(key) = key(&id) {
            library::set_page_played(key, Some(at));
        }
    }
    crate::store::save_soon(NOTED, "yes");
}

/// What each queue picked here was started from, and when, out of
/// `queue_log`'s lines.
fn queues_started(log: &str) -> Vec<(String, i64)> {
    log.lines()
        .filter_map(|line| {
            let (at, rest) = line.split_once(" picked here (")?;
            Some((rest.split_once("): ")?.0.to_string(), at.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "PLaaaaaaaaaaaaaaaa";
    const B: &str = "PLbbbbbbbbbbbbbbbb";

    fn card(title: &str, browse: &str, subtitle: &str) -> Item {
        Item { title: title.into(), browse_id: Some(browse.into()), subtitle: subtitle.into(), ..Item::default() }
    }

    fn titles(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn playlists_to_pick_from_go_by_last_played_under_liked_music() {
        let spotify = crate::spotify::playlist_key("s");
        let played = HashMap::from([(B.to_string(), 10), (spotify.clone(), 20)]);
        let mut lists = vec![A, B, "LM", spotify.as_str()];
        choices(&mut lists, |id| id, |_| false, &played);
        assert_eq!(lists, ["LM", spotify.as_str(), B, A]);
    }

    #[test]
    fn playlists_holding_the_song_come_first_still_by_last_played() {
        let spotify = crate::spotify::playlist_key("s");
        let played = HashMap::from([(B.to_string(), 10), (spotify.clone(), 20)]);
        let mut lists = vec![A, B, "LM", spotify.as_str()];
        choices(&mut lists, |id| id, |id| *id == A || *id == B, &played);
        assert_eq!(lists, ["LM", B, A, spotify.as_str()]);
    }

    #[test]
    fn recently_played_finds_an_album_by_its_page_or_its_playlist() {
        let album = Item { playlist_id: Some("OLAK5uy_1234567".into()), ..card("album", "MPREb_123456", "") };
        let played = HashMap::from([("OLAK5uy_1234567".to_string(), 5), (B.to_string(), 9)]);
        let mut items = vec![card("never", "UCzzzzzzzzzzzzzzzzzzzzzz", ""), album, card("b", &format!("VL{B}"), "")];
        recent(&mut items, &played);
        assert_eq!(titles(&items), ["b", "album", "never"]);
    }

    #[test]
    fn names_and_creators_sort_without_regard_to_capitals() {
        let mut items = vec![card("b", A, "Playlist • zed"), card("C", A, "Playlist • Amy"), card("a", A, "Playlist • Bob")];
        sort(&mut items, Order::Name);
        assert_eq!(titles(&items), ["a", "b", "C"]);
        sort(&mut items, Order::Creator);
        assert_eq!(titles(&items), ["C", "a", "b"]);
    }

    #[test]
    fn smart_downloads_lead_whatever_the_order() {
        let mut items = vec![card("a", A, ""), card("smart", crate::offline::smart::ID, "")];
        sort(&mut items, Order::Name);
        assert_eq!(titles(&items), ["smart", "a"]);
    }

    #[test]
    fn only_lists_of_their_own_are_noted_as_played() {
        assert_eq!(key(&format!("VL{A}")), Some(A));
        assert!(key("MPREb_123456").is_some());
        assert!(key(&crate::spotify::playlist_key("s")).is_some());
        for other in ["", "dQw4w9WgXcQ", "UCabcdefghi", "RDAMVMdQw4w9WgXcQ", crate::spotify::CONNECT] {
            assert_eq!(key(other), None, "{other}");
        }
    }

    #[test]
    fn the_queue_log_says_what_was_started_and_when() {
        let log = "5 picked here (VLPL1): 3 songs from A (live): b\n6 moved here from Phone: 1 songs from B\n7 picked here (): 1 songs from C";
        assert_eq!(queues_started(log), [("VLPL1".to_string(), 5), (String::new(), 7)]);
    }
}
