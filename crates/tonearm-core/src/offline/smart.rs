//! Smart downloads: the songs you are most likely to want with no
//! connection, picked from what you play and like, downloaded by themselves
//! and picked again each day. They are one of the `lists`.

use super::lists;
use crate::history::History;
use crate::innertube::model::{Item, Kind};
use crate::innertube::Client;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

/// The page they open as.
pub const ID: &str = "tonearm:smart-downloads";
/// How many songs Settings offers, after Off.
const SIZES: [usize; 8] = [25, 50, 100, 200, 500, 1000, 2000, 5000];
pub const NAMES: [&str; 9] =
    ["Off", "25 songs", "50 songs", "100 songs", "200 songs", "500 songs", "1000 songs", "2000 songs", "5000 songs"];
/// The choice of `NAMES` that turning them on for the first time makes.
const USUAL: usize = 3;
/// A song played in this many days counts for how lately it was.
const LATELY: u64 = 90;
/// Longer than this, in seconds, is a mix or an episode rather than a song.
const LONGEST: f32 = 20.0 * 60.0;

pub fn on() -> bool {
    crate::store::load_switch("smart-downloads", false)
}

pub(super) fn switch_off() {
    crate::store::save_switch("smart-downloads", false);
}

fn remember() {
    lists::add_smart(Item { kind: Kind::Playlist, title: "Smart downloads".into(), browse_id: Some(ID.into()), ..Item::default() });
}

/// Which of `NAMES` is chosen.
pub fn choice() -> usize {
    if on() { last_choice() } else { 0 }
}

/// The choice turning them on brings back: the last one they had.
pub fn last_choice() -> usize {
    crate::store::load("smart-downloads-size")
        .and_then(|text| text.trim().parse::<usize>().ok())
        .and_then(|size| SIZES.iter().position(|&s| s == size))
        .map_or(USUAL, |at| at + 1)
}

/// Turned on or to another size, they are picked at once. Turned off, those
/// nothing else keeps go. Blocks.
pub fn set_choice(client: &Client, choice: usize) {
    let Some(size) = choice.checked_sub(1).and_then(|at| SIZES.get(at)) else {
        lists::forget(ID);
        return;
    };
    crate::store::save_soon("smart-downloads-size", &size.to_string());
    crate::store::save_switch("smart-downloads", true);
    refresh(client);
}

/// Picks them again and downloads the new ones. Blocks.
pub(super) fn refresh(client: &Client) {
    static PICKING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = PICKING.lock().unwrap_or_else(PoisonError::into_inner);
    if client.signed_in() {
        let _ = crate::liked_by::read(client);
    }
    let history = History::load();
    let picked = pick(
        &history.songs_since(LATELY),
        |song| history.listens(song),
        &crate::listening::most_played(),
        &crate::liked_by::liked_songs(),
        &lists::songs_of(ID),
        SIZES[last_choice() - 1],
    );
    // It can have been turned off meanwhile.
    if on() {
        remember();
        lists::changed(ID, picked);
    }
}

/// The `size` songs most worth having: how much each was played lately
/// counts most, then how often ever, then that it is liked. One `kept` from
/// the last pick stays unless others are clearly ahead, so that songs near
/// the end of the list don't come and go every day.
fn pick(lately: &[Item], listens: impl Fn(&Item) -> f64, ever: &[(Item, u64)], liked: &[Item], kept: &[String], size: usize) -> Vec<Item> {
    let mut scores: HashMap<&str, (f64, &Item)> = HashMap::new();
    let mut add = |song, score: f64| {
        if let Some(id) = whole_song(song) {
            scores.entry(id).or_insert((0.0, song)).0 += score;
        }
    };
    for song in lately {
        add(song, 3.0 * listens(song));
    }
    for (song, plays) in ever {
        add(song, (1.0 + *plays as f64).ln());
    }
    for (n, song) in liked.iter().enumerate() {
        // The newest likes ahead of the oldest.
        add(song, 1.0 + 0.5 / (1.0 + n as f64 / 50.0));
    }
    let kept: HashSet<&str> = kept.iter().map(String::as_str).collect();
    let mut ranked: Vec<(f64, &Item)> =
        scores.into_iter().map(|(id, (score, song))| (if kept.contains(id) { score * 1.25 } else { score }, song)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.video_id.cmp(&b.1.video_id)));
    // Once each, whichever edition is ahead.
    let mut names = HashSet::new();
    ranked.into_iter().filter(|(_, song)| names.insert(crate::listening::song_name(song))).take(size).map(|(_, song)| song.clone()).collect()
}

fn whole_song(song: &Item) -> Option<&str> {
    song.video_id.as_deref().filter(|_| !song.episode && !song.unreleased && song.duration_secs() <= LONGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Item {
        Item { title: id.into(), subtitle: format!("{id} band"), video_id: Some(id.into()), ..Item::default() }
    }

    fn picked(songs: &[Item]) -> Vec<&str> {
        songs.iter().map(|song| song.title.as_str()).collect()
    }

    #[test]
    fn what_is_played_now_comes_before_old_favourites_and_likes() {
        let lately = [song("now"), song("once")];
        let ever = [(song("old"), 30), (song("now"), 4)];
        let liked = [song("liked"), song("old")];
        let listens = |s: &Item| if s.title == "now" { 4.0 } else { 0.2 };
        assert_eq!(picked(&pick(&lately, listens, &ever, &liked, &[], 3)), ["now", "old", "liked"]);
    }

    #[test]
    fn a_song_from_last_time_is_not_swapped_for_one_as_good() {
        let ever = [(song("a"), 10), (song("b"), 9)];
        assert_eq!(picked(&pick(&[], |_| 0.0, &ever, &[], &[], 1)), ["a"]);
        assert_eq!(picked(&pick(&[], |_| 0.0, &ever, &[], &["b".into()], 1)), ["b"]);
        let ever = [(song("a"), 90), (song("b"), 9)];
        assert_eq!(picked(&pick(&[], |_| 0.0, &ever, &[], &["b".into()], 1)), ["a"]);
    }

    #[test]
    fn every_size_has_its_name() {
        assert_eq!(NAMES.len(), SIZES.len() + 1);
        assert!(SIZES.iter().zip(&NAMES[1..]).all(|(size, name)| *name == format!("{size} songs")));
    }

    #[test]
    fn episodes_and_hour_long_mixes_are_left_out() {
        let liked = [
            Item { episode: true, ..song("episode") },
            Item { duration: "1:02:00".into(), ..song("mix") },
            Item { duration: "3:20".into(), ..song("song") },
        ];
        assert_eq!(picked(&pick(&[], |_| 0.0, &[], &liked, &[], 5)), ["song"]);
    }
}
