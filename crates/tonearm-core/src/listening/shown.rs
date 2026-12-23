//! The listening stats page as both apps show it: every number written out,
//! each bar's height, and the pictures and pages the plays don't name.

use super::*;
use crate::innertube::model::Kind;
use crate::lastfm_stats::{plays_text, thousands};
use crate::song_version::{same_artist, same_title};
use crate::youtube_songs;

/// Artists looked up at once for their pictures.
const AT_ONCE: usize = 5;

/// A number and what it counts.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct ShownBar {
    pub label: String,
    pub name: String,
    /// "48 min".
    pub time: String,
    /// Of the tallest bar's height, 0 to 1.
    pub share: f32,
}

#[derive(Clone, Debug)]
pub struct Row {
    /// Its second line is its `subtitle`: a song's or an album's artist, an
    /// artist's time.
    pub item: Item,
    pub plays: String,
}

#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub tiles: Vec<Tile>,
    pub bars: Vec<ShownBar>,
    /// Beside the chart while no bar is picked: "35 min a day".
    pub average: String,
    pub songs: Vec<Row>,
    pub artists: Vec<Row>,
    pub albums: Vec<Row>,
    /// Where the plays are from and since when.
    pub note: String,
}

/// The page over `period`: at once, then again with the artists' pictures
/// that were missing. Blocks.
pub fn show(client: &Client, period: Period, each: impl Fn(Shown)) {
    let first = stats(period);
    each(shown(&first));
    if get_pictures(client, &first.top_artists) {
        each(shown(&stats(period)));
    }
}

fn shown(stats: &Stats) -> Shown {
    let tile = |n: u64, one: &str, more: &str| Tile { value: thousands(n), label: if n == 1 { one } else { more }.into() };
    let rows = |tops: &[Top]| {
        tops.iter()
            .map(|top| {
                let mut item = top.item.clone();
                if item.kind == Kind::Artist {
                    item.subtitle = time_text(top.minutes);
                }
                Row { item, plays: plays_text(top.plays) }
            })
            .collect()
    };
    let tallest = stats.bars.iter().map(|b| b.minutes).max().unwrap_or(0).max(1) as f32;
    Shown {
        tiles: vec![
            tile(stats.minutes, "Minute", "Minutes"),
            tile(stats.plays, "Play", "Plays"),
            tile(stats.songs, "Song", "Songs"),
            tile(stats.artists, "Artist", "Artists"),
        ],
        bars: stats
            .bars
            .iter()
            .map(|b| ShownBar { label: b.label.clone(), name: b.name.clone(), time: time_text(b.minutes), share: b.minutes as f32 / tallest })
            .collect(),
        average: if stats.minutes == 0 { String::new() } else { format!("{} a day", time_text((stats.minutes as f64 / stats.days.max(1) as f64).round() as u64)) },
        songs: rows(&stats.top_songs),
        artists: rows(&stats.top_artists),
        albums: rows(&stats.top_albums),
        note: match scrobbles::getting() {
            Some(percent) => getting_note(percent, stats.since),
            None => note_of(stats.since, crate::account::token().is_some(), scrobbles::linked()),
        },
    }
}

/// While the numbers still go up.
fn getting_note(percent: u64, since: Option<u64>) -> String {
    let back = since.map(|since| format!(", back to {}", day_of(since).format("%-d %B %Y"))).unwrap_or_default();
    format!("Getting your Last.fm history: {percent}% so far{back}.")
}

fn note_of(since: Option<u64>, account: bool, lastfm: bool) -> String {
    let kept = match (account, lastfm) {
        (true, true) => "What you play on every device with your Tonearm account, and your Last.fm history",
        (true, false) => "What you play on every device with your Tonearm account",
        (false, true) => "What you play on this device, and your Last.fm history",
        (false, false) => "What you play on this device",
    };
    match since {
        Some(since) => format!("{kept}, since {}.", day_of(since).format("%-d %B %Y")),
        None => format!("{kept} shows up here."),
    }
}

/// "48 min", "3 hr 20 min", or "120 hr" once the minutes say little.
fn time_text(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, m) if h < 100 && m > 0 => format!("{h} hr {m} min"),
        (h, _) => format!("{} hr", thousands(h)),
    }
}

/// Fetches the pictures of the artists without one, to keep. Whether there
/// are new ones.
fn get_pictures(client: &Client, artists: &[Top]) -> bool {
    let missing: Vec<&Item> = artists.iter().map(|top| &top.item).filter(|item| item.thumb.is_empty()).collect();
    let mut found = Vec::new();
    for some in missing.chunks(AT_ONCE) {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = some
                .iter()
                .map(|item| scope.spawn(|| Some((fold(&item.title), youtube_songs::artist_picture(client, &item.title, item.browse_id.as_deref())?))))
                .collect();
            found.extend(jobs.into_iter().filter_map(|job| job.join().ok().flatten()));
        });
    }
    found.retain(|(_, picture)| !picture.is_empty());
    if found.is_empty() {
        return false;
    }
    with(|db| {
        for (artist, picture) in &found {
            db.execute("INSERT OR REPLACE INTO pictures (artist, url) VALUES (?1, ?2)", [artist, picture])?;
        }
        Ok(())
    })
    .is_some()
}

/// A row of the stats as it can be played or opened: itself, or for one
/// known only from Last.fm, what YouTube Music has it as. Blocks on that
/// search.
pub fn found(client: &Client, item: &Item) -> Result<Item, String> {
    if item.video_id.is_some() || item.browse_id.is_some() {
        return Ok(item.clone());
    }
    let by = artist(item);
    let first = |tab: usize, same: &dyn Fn(&Item) -> bool| {
        let page = client.search_in(&format!("{} {by}", item.title), tab)?;
        Ok::<_, String>(page.shelves.into_iter().flat_map(|shelf| shelf.items).find(|found| same(found)))
    };
    let found = match item.kind {
        Kind::Artist => youtube_songs::artist_named(client, &item.title)?.map(|id| Item { browse_id: Some(id), ..item.clone() }),
        Kind::Album => first(3, &|found| fold(&found.title) == fold(&item.title) && fold(&found.subtitle).contains(&fold(&by)))?,
        _ => {
            let seconds = item.duration_secs();
            let sure = if seconds > 0.0 { client.find_song(&item.title, &by, seconds).ok().flatten() } else { None };
            match sure {
                Some(song) => Some(song),
                None => first(1, &|found| found.video_id.is_some() && same_title(&item.title, &by, &found.title) && same_artist(&by, &artist(found)))?,
            }
        }
    };
    found.ok_or_else(|| format!("Couldn't find {} on YouTube Music", item.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_written_short() {
        assert_eq!(time_text(0), "0 min");
        assert_eq!(time_text(59), "59 min");
        assert_eq!(time_text(120), "2 hr");
        assert_eq!(time_text(200), "3 hr 20 min");
        assert_eq!(time_text(100 * 60 + 5), "100 hr");
    }

    #[test]
    fn bars_are_shares_of_the_tallest_and_the_average_is_a_day() {
        let bar = |minutes| Bar { label: String::new(), name: String::new(), minutes };
        let stats = Stats { minutes: 90, plays: 1, days: 3, bars: vec![bar(0), bar(30), bar(60)], ..Stats::default() };
        let shown = shown(&stats);
        assert_eq!(shown.bars.iter().map(|b| b.share).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
        assert_eq!(shown.average, "30 min a day");
        assert_eq!(shown.tiles[1], Tile { value: "1".into(), label: "Play".into() });
    }

    #[test]
    fn nothing_played_shows_empty_bars() {
        let stats = Stats { bars: vec![Bar { label: String::new(), name: String::new(), minutes: 0 }], ..Stats::default() };
        let shown = shown(&stats);
        assert_eq!(shown.bars[0].share, 0.0);
        assert_eq!(shown.average, "");
    }

    #[test]
    fn the_note_says_whose_plays_they_are() {
        assert_eq!(note_of(None, false, false), "What you play on this device shows up here.");
        assert!(note_of(Some(1_700_000_000), true, true).ends_with("Last.fm history, since 15 November 2023.") || note_of(Some(1_700_000_000), true, true).ends_with("since 14 November 2023."));
    }
}
