//! Your playlists, from one place for the whole app: every one in your
//! YouTube Music library, in all the batches YouTube Music sends them in,
//! then your Spotify ones when Spotify is connected. Library, Add to
//! playlist, search and the assistants all read them here.
//!
//! YouTube Music's are kept a few minutes, as Spotify's are, and forgotten
//! when a playlist is made, renamed or deleted. Library always asks afresh.

use crate::innertube::model::{Item, Kind, Page, Shelf};
use crate::innertube::Client;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(5 * 60);
/// Batches followed at most, so a list that keeps naming a next batch
/// still ends.
const BATCHES: usize = 50;

static YOUTUBE: Mutex<Option<(Instant, Vec<Item>)>> = Mutex::new(None);

/// Every item of a list YouTube Music sends in batches: the first page's,
/// then each next batch's, as `more` fetches it.
pub fn every_batch(first: Page, mut more: impl FnMut(&str) -> Result<Page, String>) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    let mut page = first;
    for _ in 0..BATCHES {
        items.extend(page.shelves.into_iter().flat_map(|s| s.items));
        match page.continuation {
            Some(token) => page = more(&token)?,
            None => break,
        }
    }
    Ok(items)
}

fn is_playlist(item: &Item) -> bool {
    item.video_id.is_none() && item.browse_id.as_deref().is_some_and(|id| id.starts_with("VL"))
}

/// Asks YouTube Music for all your playlists, and keeps them.
fn fetch_youtube(client: &Client) -> Result<Vec<Item>, String> {
    let first = client.browse("FEmusic_liked_playlists", None)?;
    let lists: Vec<Item> = every_batch(first, |token| client.more(token))?
        .into_iter()
        .filter(is_playlist)
        .map(|mut item| {
            item.kind = Kind::Playlist;
            item
        })
        .collect();
    *YOUTUBE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), lists.clone()));
    Ok(lists)
}

/// Your YouTube Music playlists as cards, Liked Music among them. None
/// when signed out.
pub fn youtube(client: &Client) -> Result<Vec<Item>, String> {
    if !client.signed_in() {
        return Ok(Vec::new());
    }
    if let Some((at, lists)) = YOUTUBE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < FRESH {
            return Ok(lists.clone());
        }
    }
    fetch_youtube(client)
}

/// Your Spotify playlists as cards: none when Spotify isn't connected,
/// None when they would not come.
fn spotify() -> Option<Vec<Item>> {
    let cookie = crate::services::Settings::load().spotify_cookie;
    if cookie.is_empty() {
        return Some(Vec::new());
    }
    let http = crate::innertube::agent(Duration::from_secs(10));
    let lists = crate::spotify::playlists_cached(&http, &cookie).ok()?;
    let mut cards = crate::spotify::cards(&lists);
    for card in &mut cards {
        card.subtitle = "Playlist • Spotify".into();
    }
    Some(cards)
}

/// Both services' playlists as cards, YouTube Music's first. A service
/// whose list would not come is left out.
pub fn cards(client: &Client) -> Vec<Item> {
    std::thread::scope(|scope| {
        let spotify = scope.spawn(spotify);
        let mut cards = youtube(client).unwrap_or_default();
        cards.extend(spotify.join().ok().flatten().unwrap_or_default());
        cards
    })
}

/// Drops the kept playlists, after one is made, renamed or deleted.
pub fn forget() {
    *YOUTUBE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    crate::spotify::forget_playlists();
}

/// Library's YouTube Music part: every playlist of yours, the ones used
/// lately first, in the order YouTube Music's library shows them, then the
/// rest; under them the artists, albums and the like in your library.
pub fn library_page(client: &Client) -> Result<Page, String> {
    let (landing, lists) = std::thread::scope(|scope| {
        let lists = scope.spawn(|| fetch_youtube(client));
        let landing = client.browse("FEmusic_library_landing", None).and_then(|first| {
            let title = first.title.clone();
            let shelf = first.shelves.first().cloned().unwrap_or_default();
            Ok((title, shelf, every_batch(first, |token| client.more(token))?))
        });
        (landing, lists.join().ok().and_then(Result::ok).unwrap_or_default())
    });
    let (title, shelf, recent) = landing?;
    Ok(Page { title, shelves: library_shelves(recent, lists, shelf), ..Page::default() })
}

/// Library's shelves from its recent items and all your playlists, each
/// shelf drawn as `like` is: the playlists, recent ones first, then what
/// else the library holds.
fn library_shelves(recent: Vec<Item>, lists: Vec<Item>, like: Shelf) -> Vec<Shelf> {
    let mut seen = HashSet::new();
    let (mut playlists, others): (Vec<Item>, Vec<Item>) = recent
        .into_iter()
        .filter(|item| item.browse_id.as_ref().is_none_or(|id| seen.insert(id.clone())))
        .partition(is_playlist);
    playlists.extend(lists.into_iter().filter(|item| item.browse_id.as_ref().is_some_and(|id| seen.insert(id.clone()))));
    let mut shelves = vec![Shelf { items: playlists, more: None, ..like.clone() }];
    if !others.is_empty() {
        shelves.push(Shelf { title: "Artists and albums".into(), items: others, more: None, ..like });
    }
    shelves
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(id: &str) -> Item {
        Item { title: id.into(), browse_id: Some(format!("VL{id}")), ..Item::default() }
    }

    fn batch(ids: &[&str], next: Option<&str>) -> Page {
        Page {
            shelves: vec![Shelf { items: ids.iter().map(|id| list(id)).collect(), ..Shelf::default() }],
            continuation: next.map(str::to_string),
            ..Page::default()
        }
    }

    fn titles(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn every_batch_follows_each_next_batch() {
        let mut asked = Vec::new();
        let items = every_batch(batch(&["a", "b"], Some("2")), |token| {
            asked.push(token.to_string());
            Ok(match token {
                "2" => batch(&["c"], Some("3")),
                _ => batch(&["d"], None),
            })
        })
        .unwrap();
        assert_eq!(titles(&items), ["a", "b", "c", "d"]);
        assert_eq!(asked, ["2", "3"]);
    }

    #[test]
    fn every_batch_stops_on_a_list_that_never_ends() {
        let items = every_batch(batch(&["a"], Some("again")), |_| Ok(batch(&["a"], Some("again")))).unwrap();
        assert_eq!(items.len(), BATCHES);
    }

    #[test]
    fn library_puts_recent_playlists_first_then_the_rest_then_artists() {
        let artist = Item { title: "artist".into(), browse_id: Some("UC1".into()), ..Item::default() };
        let recent = vec![list("b"), artist, list("b")];
        let all = vec![list("a"), list("b"), list("c")];
        let shelves = library_shelves(recent, all, Shelf { title: String::new(), carousel: true, ..Shelf::default() });
        assert_eq!(titles(&shelves[0].items), ["b", "a", "c"]);
        assert!(shelves[0].carousel);
        assert_eq!(shelves[1].title, "Artists and albums");
        assert_eq!(titles(&shelves[1].items), ["artist"]);
    }
}
