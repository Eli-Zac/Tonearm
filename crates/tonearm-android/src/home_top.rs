//! Home's top on the phone, as the desktop's: the sky for the time of day
//! and the greeting over it, from the core's `daytime`.

use tonearm_core::innertube::model;
use tonearm_core::{daytime, store};

use crate::pages::{self, Item};

/// The name last greeted, for a start before the account has answered.
const NAME: &str = "greeted-as";

/// Home's top at an hour of the day.
#[derive(uniffi::Record)]
pub struct HomeDay {
    /// The sky's picture, in assets/sky.
    pub sky: String,
    /// How far over the moon is, 0 to 1. None by day.
    pub moon: Option<f32>,
    pub greeting: String,
}

/// Home's top at `hour` (0 to 24, minutes as its fraction). `name` is whose
/// it is: empty signed out, None while that isn't known.
#[uniffi::export]
pub fn home_day(hour: f32, name: Option<String>) -> HomeDay {
    let before = store::load(NAME).unwrap_or_default();
    let name = match name {
        Some(name) => {
            if name != before {
                store::save_soon(NAME, &name);
            }
            name
        }
        None => before,
    };
    let sky = daytime::sky(hour);
    let picture = match sky {
        daytime::Sky::Night => "night.webp",
        daytime::Sky::Dawn => "dawn.webp",
        daytime::Sky::Morning => "morn.webp",
        daytime::Sky::Afternoon => "aft.webp",
        daytime::Sky::Golden => "gold.webp",
        daytime::Sky::Dusk => "dusk.webp",
    };
    HomeDay {
        sky: picture.into(),
        moon: (sky == daytime::Sky::Night).then(|| daytime::moon(hour)),
        greeting: daytime::greeting(hour, &name),
    }
}

/// The listener's liked songs, for "Shuffle your likes".
#[uniffi::export]
pub fn liked_songs() -> Item {
    pages::item(&model::Item {
        kind: model::Kind::Playlist,
        title: "Liked Music".into(),
        browse_id: Some("VLLM".into()),
        playlist_id: Some("LM".into()),
        ..model::Item::default()
    })
}
