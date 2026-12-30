//! Home's top on the phone, as the desktop's: the sky for the time of day
//! and the greeting over it, from the core's `daytime`.

use tonearm_core::{daytime, hello, opening, store};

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
    /// The longest one of the day, which they are all sized to.
    pub longest: String,
    /// Both without the name, for one too long to fit.
    pub plain: String,
    pub plain_longest: String,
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
        longest: daytime::longest(&name),
        plain: daytime::greeting(hour, ""),
        plain_longest: daytime::longest(""),
    }
}

/// How long Home takes to come in as Tonearm opens, and how long it waits for
/// its sky before it just shows, in milliseconds.
#[derive(uniffi::Record)]
pub struct HomeOpens {
    pub whole: u32,
    pub patience: u32,
}

#[uniffi::export]
pub fn home_opens() -> HomeOpens {
    HomeOpens { whole: opening::WHOLE, patience: opening::PATIENCE }
}

/// How far in a thing on Home is, as the core's `opening::come`.
#[uniffi::export]
pub fn home_come(now: f32, across: f32, down: f32) -> f32 {
    opening::come(now, across, down)
}

/// The blurs a greeting is drawn at, as standard deviations for letters of
/// `size`, and how many milliseconds it comes in over.
#[derive(uniffi::Record)]
pub struct HelloLook {
    pub blurs: Vec<f32>,
    pub time: u32,
}

#[uniffi::export]
pub fn hello_look(size: f32) -> HelloLook {
    HelloLook { blurs: hello::blurs(size).to_vec(), time: hello::TIME }
}

/// How solid each picture is at `places` even steps along the words, 0 to
/// 255: every blur of the greeting before, then of the one coming.
#[uniffi::export]
pub fn hello_shares(at: f32, places: u32, first: bool) -> Vec<u8> {
    let last = (places.max(2) - 1) as f32;
    let looks: Vec<_> = (0..places).map(|i| hello::look(at, i as f32 / last, first)).collect();
    let byte = |share: f32| (share * 255.0).round() as u8;
    let before = (0..hello::BLURS).flat_map(|n| looks.iter().map(move |l| byte(l.0[n])));
    before.chain((0..hello::BLURS).flat_map(|n| looks.iter().map(move |l| byte(l.1[n])))).collect()
}
