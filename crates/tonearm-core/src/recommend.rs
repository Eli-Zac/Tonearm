//! "Recommended" under a playlist of the user's own: songs like the ones in
//! it, each with a button that adds it, and Refresh for more. The picking
//! lives here so both apps suggest the same way; each app draws the
//! section.

use crate::innertube::model::Item;
use crate::innertube::Client;
use std::collections::HashSet;

/// How many songs show at a time.
pub const SHOWN: usize = 10;
/// How many songs of the playlist the suggestions are drawn from. Each one
/// is a radio fetched, so a few, picked afresh each refresh.
pub const SEEDS: usize = 3;

/// Songs for the section, from the playlist's `songs` (their video ids):
/// the radios of a few of them picked at random, taken in turns so no one
/// song leads, leaving out the playlist's own songs and `shown` (those
/// suggested before). Blocking: run it off the window's thread.
pub fn pick(client: &Client, songs: &[String], shown: &HashSet<String>) -> Vec<Item> {
    let seeds: Vec<String> = crate::queue::shuffled(songs.to_vec()).into_iter().take(SEEDS).collect();
    let radios: Vec<Vec<Item>> = seeds
        .iter()
        .filter_map(|id| client.queue(Some(id), None).ok())
        .map(|(items, _)| items)
        .collect();
    let mut seen: HashSet<String> = shown.iter().chain(songs).cloned().collect();
    take_turns(&radios, &mut seen)
}

/// Up to [`SHOWN`] songs, the first of each radio, then the second of each
/// and so on, each once, leaving out those in `seen` (and adding the picks
/// to it).
fn take_turns(radios: &[Vec<Item>], seen: &mut HashSet<String>) -> Vec<Item> {
    let mut picks = Vec::new();
    let longest = radios.iter().map(Vec::len).max().unwrap_or(0);
    'all: for i in 0..longest {
        for radio in radios {
            let Some(item) = radio.get(i) else { continue };
            let Some(id) = item.video_id.clone() else { continue };
            if seen.insert(id) {
                picks.push(item.clone());
                if picks.len() == SHOWN {
                    break 'all;
                }
            }
        }
    }
    picks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &[&str]) -> Vec<Item> {
        ids.iter().map(|id| Item { video_id: Some(id.to_string()), ..Item::default() }).collect()
    }

    #[test]
    fn radios_take_turns_and_nothing_shows_twice() {
        let radios = vec![songs(&["a", "b", "c"]), songs(&["x", "a", "y"])];
        let mut seen: HashSet<String> = ["b".to_string()].into();
        let picks: Vec<String> = take_turns(&radios, &mut seen).into_iter().filter_map(|i| i.video_id).collect();
        assert_eq!(picks, ["a", "x", "c", "y"]);
    }

    #[test]
    fn no_more_than_shown() {
        let ids: Vec<String> = (0..40).map(|n| n.to_string()).collect();
        let radio = songs(&ids.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(take_turns(&[radio], &mut HashSet::new()).len(), SHOWN);
    }
}
