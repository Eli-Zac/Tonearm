//! The listening stats page, as the desktop's: `tonearm_core::listening` for
//! Kotlin.

use crate::pages::{self, Item};
use crate::Tonearm;
use std::sync::Arc;
use tonearm_core::lastfm_stats::Period;
use tonearm_core::listening::{self, Row, Shown};

/// A number written out and what it counts.
#[derive(uniffi::Record, Clone, Debug)]
pub struct StatText {
    pub value: String,
    pub label: String,
}

/// A bar of the chart: its label under it ("" for none), what it is called
/// in full, its time, and its height as a share of the tallest.
#[derive(uniffi::Record, Clone, Debug)]
pub struct StatBar {
    pub label: String,
    pub name: String,
    pub time: String,
    pub share: f32,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct StatRow {
    pub item: Item,
    pub plays: String,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct ListeningStats {
    pub tiles: Vec<StatText>,
    pub bars: Vec<StatBar>,
    pub average: String,
    pub songs: Vec<StatRow>,
    pub artists: Vec<StatRow>,
    pub albums: Vec<StatRow>,
    pub note: String,
}

fn rows(rows: Vec<Row>) -> Vec<StatRow> {
    rows.into_iter().map(|row| StatRow { item: pages::item(&row.item), plays: row.plays }).collect()
}

impl From<Shown> for ListeningStats {
    fn from(shown: Shown) -> ListeningStats {
        ListeningStats {
            tiles: shown.tiles.into_iter().map(|t| StatText { value: t.value, label: t.label }).collect(),
            bars: shown.bars.into_iter().map(|b| StatBar { label: b.label, name: b.name, time: b.time, share: b.share }).collect(),
            average: shown.average,
            songs: rows(shown.songs),
            artists: rows(shown.artists),
            albums: rows(shown.albums),
            note: shown.note,
        }
    }
}

/// The page while it is open.
#[uniffi::export(with_foreign)]
pub trait ListeningPage: Send + Sync {
    fn show(&self, stats: ListeningStats);
    /// Plays came from another device or Last.fm: ask for the stats again.
    fn more(&self);
}

#[uniffi::export]
impl Tonearm {
    /// Shows the stats over a period (0 week, 1 month, 2 year, 3 all time):
    /// at once, then again with artists' pictures that were missing. Blocks.
    pub fn listening_show(&self, period: u32, page: Arc<dyn ListeningPage>) {
        listening::show(&self.client, Period::from_index(period), |shown| page.show(shown.into()));
    }

    /// Brings in what the account's other devices and Last.fm have. Blocks.
    pub fn listening_catch_up(&self, page: Arc<dyn ListeningPage>) {
        listening::catch_up(|| page.more());
    }

    /// A row's song to play, or its artist or album to open; None when
    /// YouTube Music has none. Blocks for one only Last.fm knows of.
    pub fn listening_found(&self, item: Item) -> Option<Item> {
        listening::found(&self.client, &pages::core_item(&item)).map(|found| pages::item(&found))
    }
}
