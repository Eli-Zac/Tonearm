//! Edit order on the phone: where the songs stand after the drags so far,
//! and Save, which puts the playlist in its new order on YouTube Music.

use tonearm_core::reorder;

use crate::{Tonearm, TonearmError};

/// One drag in Edit order: a song taken from one place to another (from 0).
#[derive(uniffi::Record, Clone, Debug)]
pub struct ReorderDrag {
    pub from: u32,
    pub to: u32,
}

/// Edit order after the drags so far, as the desktop's.
#[derive(uniffi::Record, Clone, Debug)]
pub struct ReorderState {
    /// The song at each place, by its place when editing began.
    pub order: Vec<u32>,
    /// For each place, the song's place when editing began (from 0) when
    /// it was dragged and isn't back there, for "was N"; -1 otherwise.
    pub was: Vec<i32>,
    /// How many songs show "was N".
    pub moved: u32,
}

/// Where `count` songs stand after `drags`, oldest first.
#[uniffi::export]
pub fn reorder_state(count: u32, drags: Vec<ReorderDrag>) -> ReorderState {
    let drags: Vec<(usize, usize)> = drags.iter().map(|d| (d.from as usize, d.to as usize)).collect();
    let d = reorder::after_drags(count as usize, &drags);
    ReorderState {
        order: d.order.iter().map(|&i| i as u32).collect(),
        was: d.was.iter().map(|w| w.map_or(-1, |w| w as i32)).collect(),
        moved: d.moved as u32,
    }
}

#[uniffi::export]
impl Tonearm {
    /// Saves Edit order: the songs' places in the playlist (`setVideoId`s)
    /// as the page has them and as they should be. Only the songs that have
    /// to move are sent. Blocks on the network.
    pub fn reorder_playlist(&self, playlist_id: String, before: Vec<String>, after: Vec<String>) -> Result<u32, TonearmError> {
        Ok(self.client.reorder_playlist(&playlist_id, &before, &after)? as u32)
    }
}
