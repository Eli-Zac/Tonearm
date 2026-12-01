//! Library > New > Mix on the phone, as on the desktop: the artists YouTube
//! Music suggests, the Adjust choices, and making the mix. The calls are the
//! core's (`tonearm_core::artist_mix`).

use crate::{Tonearm, TonearmError};
use std::sync::Mutex;
use tonearm_core::artist_mix::{MixArtist, DISCOVERY, FILTERS};

/// An artist the Mix page offers.
#[derive(uniffi::Record, Clone, Debug)]
pub struct MixArtistChoice {
    pub code: String,
    pub name: String,
    pub thumb: String,
}

/// A choice on Adjust: its name, its code ("" for Blend), and its group
/// (one per group at a time). Group 0 is Music discovery; the rest filters.
#[derive(uniffi::Record, Clone, Debug)]
pub struct MixStyle {
    pub name: String,
    pub code: String,
    pub group: u32,
}

/// Adjust's choices: Music discovery first, then the filters.
#[uniffi::export]
pub fn mix_styles() -> Vec<MixStyle> {
    let discovery = DISCOVERY.iter().map(|s| MixStyle { name: s.name.into(), code: s.code.into(), group: 0 });
    let filters = FILTERS.iter().enumerate().flat_map(|(g, styles)| {
        styles.iter().map(move |s| MixStyle { name: s.name.into(), code: s.code.into(), group: g as u32 + 1 })
    });
    discovery.chain(filters).collect()
}

/// The artists last offered, with what their mixes can take.
static OFFERED: Mutex<Vec<MixArtist>> = Mutex::new(Vec::new());

#[uniffi::export]
impl Tonearm {
    /// The artists the Mix page offers. The first time takes some seconds
    /// while their names are found. Blocks.
    pub fn mix_artists(&self) -> Result<Vec<MixArtistChoice>, TonearmError> {
        let artists = self.client.mix_artists()?;
        let shown = artists
            .iter()
            .map(|a| MixArtistChoice {
                code: a.code.clone(),
                name: a.name.clone(),
                thumb: if a.thumb.starts_with("//") { format!("https:{}", a.thumb) } else { a.thumb.clone() },
            })
            .collect();
        *OFFERED.lock().unwrap() = artists;
        Ok(shown)
    }

    /// Makes the mix of the artists `codes` (of those last offered) with
    /// `styles` (style codes), and gives its playlist id, to play as any
    /// mix. Blocks.
    pub fn make_mix(&self, codes: Vec<String>, styles: Vec<String>) -> Result<String, TonearmError> {
        let artists: Vec<MixArtist> =
            OFFERED.lock().unwrap().iter().filter(|a| codes.contains(&a.code)).cloned().collect();
        let styles: Vec<&str> = styles.iter().map(String::as_str).collect();
        Ok(self.client.make_mix(&artists, &styles)?)
    }
}
