//! Settings both apps keep the same way: what each choice in Settings
//! means, and how it is read from and saved to the store. The apps show
//! the choices in the same order as these lists.

use crate::store;

/// Crossfade lengths offered in Settings, in seconds. Zero is off.
pub const CROSSFADE_CHOICES: [u32; 9] = [0, 1, 2, 3, 4, 6, 8, 10, 12];
/// Their names in the dropdown.
pub const CROSSFADE_NAMES: [&str; 9] = ["Off", "1 s", "2 s", "3 s", "4 s", "6 s", "8 s", "10 s", "12 s"];

/// The crossfade length saved in Settings, in seconds. Off when none is.
pub fn crossfade() -> u32 {
    store::load("crossfade")
        .and_then(|text| text.trim().parse().ok())
        .filter(|seconds| CROSSFADE_CHOICES.contains(seconds))
        .unwrap_or(0)
}

/// Which of `CROSSFADE_CHOICES` is saved.
pub fn crossfade_choice() -> usize {
    let seconds = crossfade();
    CROSSFADE_CHOICES.iter().position(|&c| c == seconds).unwrap_or(0)
}

/// Saves one of `CROSSFADE_CHOICES`, giving its length in seconds.
pub fn set_crossfade_choice(choice: i32) -> u32 {
    let seconds = CROSSFADE_CHOICES.get(choice.max(0) as usize).copied().unwrap_or(0);
    keep_crossfade();
    store::save_soon("crossfade", &seconds.to_string());
    keep_crossfade();
    seconds
}

/// Remembers the saved length, unless crossfade is off, so turning it on
/// again brings it back. Called on both sides of a change to the setting,
/// made here or by a sync. This device's alone: it doesn't sync.
pub(crate) fn keep_crossfade() {
    let seconds = crossfade();
    if seconds > 0 {
        store::save_soon("crossfade-last", &seconds.to_string());
    }
}

/// Which of `CROSSFADE_CHOICES` turning crossfade on brings back: the last
/// length it had, or 6 s if it never had one.
pub fn crossfade_last_choice() -> usize {
    store::load("crossfade-last")
        .and_then(|text| text.trim().parse::<u32>().ok())
        .and_then(|seconds| CROSSFADE_CHOICES.iter().position(|&c| c == seconds))
        .filter(|&choice| choice > 0)
        .unwrap_or(5)
}

/// Whether a song changed by hand (skip, previous, picking another to play)
/// crossfades with the length above rather than cutting. Off when not saved.
pub fn crossfade_manual() -> bool {
    store::load_switch("crossfade-manual", false)
}

/// Saves whether songs changed by hand crossfade.
pub fn set_crossfade_manual(on: bool) {
    store::save_switch("crossfade-manual", on);
}

/// The crossfade modes. Basic fades the same way every time; Automix mixes
/// like a DJ, as a playlist in mix mode does (`next_song::mixing`).
pub const CROSSFADE_MODE_NAMES: [&str; 2] = ["Basic", "Automix"];

/// The one Crossfade choice in Settings: off, or on as Basic or Automix.
/// Kept as the crossfade length (0 off, `crossfade`) and the mode
/// (`crossfade_automix`), which sync on their own, so older versions read
/// it as before.
pub const CROSSFADE_TYPE_NAMES: [&str; 3] = ["Off", "Basic", "Automix"];

/// Which of `CROSSFADE_TYPE_NAMES` is saved.
pub fn crossfade_type() -> usize {
    if crossfade() == 0 {
        0
    } else if crossfade_automix() {
        2
    } else {
        1
    }
}

/// Saves one of `CROSSFADE_TYPE_NAMES`. Turned on, crossfade gets back the
/// length it last had. Gives the length in seconds, 0 for off.
pub fn set_crossfade_type(choice: usize) -> u32 {
    if choice == 0 {
        return set_crossfade_choice(0);
    }
    set_crossfade_automix(choice == 2);
    if crossfade() == 0 {
        set_crossfade_choice(crossfade_last_choice() as i32)
    } else {
        crossfade()
    }
}

/// Whether the crossfade mode is Automix. Basic when not saved.
pub fn crossfade_automix() -> bool {
    store::load_switch("crossfade-mode", false)
}

/// Saves the crossfade mode: Automix when `on`, else Basic.
pub fn set_crossfade_automix(on: bool) {
    store::save_switch("crossfade-mode", on);
}

/// Whether this device takes part in Tonearm Connect while signed in to a
/// Tonearm account. On until turned off. This device's alone: it doesn't
/// sync, so two devices can be used separately.
pub fn connect_on() -> bool {
    store::load_switch("connect", true)
}

/// Saves whether this device takes part in Tonearm Connect.
pub fn set_connect_on(on: bool) {
    store::save_switch("connect", on);
}

/// Whether a new version downloads by itself, on a connection that isn't
/// metered. On until turned off. This device's alone.
pub fn auto_updates() -> bool {
    store::load_switch("auto-updates", true)
}

/// Saves whether a new version downloads by itself.
pub fn set_auto_updates(on: bool) {
    store::save_switch("auto-updates", on);
}

/// The account's AI assistants switch, which syncs (docs/assistants-cloud.md).
pub const ASSISTANTS: &str = "assistants";
/// A computer's own switch, kept for the local MCP server signed out.
const ASSISTANTS_HERE: &str = "mcp-on";

/// Whether AI assistants may control Tonearm: the account's switch when
/// signed in to a Tonearm account, this device's own when not. Off until
/// turned on.
pub fn assistants_on() -> bool {
    let key = if crate::account::token().is_some() { ASSISTANTS } else { ASSISTANTS_HERE };
    store::load_switch(key, false)
}

/// Turns AI assistants on or off: for every device of the account when
/// signed in (the next sync sends it), for this one alone when not.
pub fn set_assistants_on(on: bool) {
    if crate::account::token().is_some() {
        store::save_switch(ASSISTANTS, on);
    }
    // Kept as well, so signing out leaves the switch as it was.
    store::save_switch(ASSISTANTS_HERE, on);
}

/// After a sync: an account with no switch yet starts on when this device
/// had its own on before the switch was the account's. True if it did.
pub(crate) fn adopt_assistants_switch() -> bool {
    let had = store::load_switch(ASSISTANTS_HERE, false);
    if !had || store::load(ASSISTANTS).is_some() {
        return false;
    }
    store::save(ASSISTANTS, "1").is_ok()
}

/// What the TV shows when casting to Tonearm's receiver: lyrics, album
/// cover, song titles and the queue. Each is on until turned off, and
/// syncs through the account as "1" or "0".
pub const CAST_KEYS: [&str; 4] = ["cast-lyrics", "cast-cover", "cast-titles", "cast-queue"];

/// Whether a part of the cast screen (one of `CAST_KEYS`) shows.
pub fn cast_part(key: &str) -> bool {
    store::load_switch(key, true)
}

/// Saves whether a part of the cast screen shows.
pub fn set_cast_part(key: &str, on: bool) {
    if CAST_KEYS.contains(&key) {
        store::save_switch(key, on);
    }
}

/// Volume levelling choices in Settings: the loudness each aims for, in
/// LKFS, and how far it may lift a quiet song, in dB. Off is first.
pub const LEVELLING: [(f32, f32); 4] = [(0.0, 0.0), (-19.0, 0.0), (-14.0, 0.0), (-11.0, 4.0)];
pub const LEVELLING_NAMES: [&str; 4] = ["Off", "Quiet", "Normal", "Loud"];

/// The volume levelling choice saved in Settings. Off when none is (the
/// user's choice, on desktop and phone alike).
pub fn levelling() -> i32 {
    store::load("levelling")
        .and_then(|text| text.trim().parse().ok())
        .filter(|choice: &i32| (0..LEVELLING.len() as i32).contains(choice))
        .unwrap_or(0)
}

/// Saves a levelling choice, giving it back in range.
pub fn set_levelling(choice: i32) -> i32 {
    let choice = choice.clamp(0, LEVELLING.len() as i32 - 1);
    store::save_soon("levelling", &choice.to_string());
    choice
}

/// The gain that brings a song YouTube measures at `lkfs` to what levelling
/// `choice` aims for. One while levelling is off or the loudness unknown.
pub fn levelling_gain(choice: i32, lkfs: Option<f32>) -> f32 {
    let Some(&(target, lift)) = LEVELLING.get(choice.max(0) as usize).filter(|_| choice > 0) else {
        return 1.0;
    };
    let Some(lkfs) = lkfs else {
        return 1.0;
    };
    let db = (target - lkfs).clamp(-20.0, lift);
    10f32.powf(db / 20.0)
}

/// Languages lyrics can be translated into in Settings, as the tag Google
/// Translate takes. The first, empty, is off.
pub const TRANSLATE_CHOICES: [&str; 13] = [
    "", "en", "es", "fr", "de", "it", "pt", "ru", "ja", "ko", "zh-CN", "zh-TW", "id",
];
/// Their names in the dropdown.
pub const TRANSLATE_NAMES: [&str; 13] = [
    "Off",
    "English",
    "Spanish",
    "French",
    "German",
    "Italian",
    "Portuguese",
    "Russian",
    "Japanese",
    "Korean",
    "Chinese (Simplified)",
    "Chinese (Traditional)",
    "Indonesian",
];

/// The language saved to translate lyrics into, as an index into
/// `TRANSLATE_CHOICES`. Off when none is saved.
pub fn translate() -> usize {
    store::load("translate")
        .and_then(|tag| TRANSLATE_CHOICES.iter().position(|&t| t == tag.trim()))
        .unwrap_or(0)
}

/// Saves a language choice, giving it back in range.
pub fn set_translate(choice: i32) -> usize {
    let index = (choice.max(0) as usize).min(TRANSLATE_CHOICES.len() - 1);
    store::save_soon("translate", TRANSLATE_CHOICES[index]);
    index
}

/// What can move in the cover's place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoverKind {
    /// The song's Spotify Canvas, only in the computer's side panel.
    Canvas,
    /// The album's moving cover from Apple Music.
    Animated,
}

/// What a phone's Now Playing shows, where the moving cover is all there is.
pub const COVER_NAMES: [&str; 2] = ["Animated cover", "Static cover"];

/// The kinds in use, the first a song has showing. With none it has, the
/// still cover does. The moving album cover alone when nothing is saved.
pub fn cover_order() -> Vec<CoverKind> {
    read_cover_order(&store::load("cover-choices").unwrap_or_default())
}

pub fn save_cover_order(order: &[CoverKind]) {
    store::save_soon("cover-choices", &write_cover_order(order));
}

/// Puts the moving cover last of those in use, or takes it out.
pub fn set_animated_cover(on: bool) {
    let mut order = cover_order();
    if on == order.contains(&CoverKind::Animated) {
        return;
    }
    if on {
        order.push(CoverKind::Animated);
    } else {
        order.retain(|kind| *kind != CoverKind::Animated);
    }
    save_cover_order(&order);
}

/// "0,1,ca": the order as letters, after the two numbers that versions
/// before 0.37 read, which chose for the side panel (Canvas, animated or
/// still) and for the expanded view (animated or still).
fn write_cover_order(order: &[CoverKind]) -> String {
    let panel = match order.first() {
        Some(CoverKind::Canvas) => 0,
        Some(CoverKind::Animated) => 1,
        None => 2,
    };
    let wide = i32::from(!order.contains(&CoverKind::Animated));
    let letters: String = order.iter().map(|kind| if *kind == CoverKind::Canvas { 'c' } else { 'a' }).collect();
    format!("{panel},{wide},{letters}")
}

fn read_cover_order(text: &str) -> Vec<CoverKind> {
    let mut parts = text.trim().split(',');
    let panel = parts.next().and_then(|p| p.parse().ok()).unwrap_or(1);
    let wide = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let mut order = Vec::new();
    // Saved by an older version: animated in either view keeps it in use.
    let letters = parts.next().unwrap_or(match (panel, wide) {
        (0, 0) => "ca",
        (0, _) => "c",
        (1, _) | (_, 0) => "a",
        _ => "",
    });
    for letter in letters.chars() {
        let kind = match letter {
            'c' => CoverKind::Canvas,
            'a' => CoverKind::Animated,
            _ => continue,
        };
        if !order.contains(&kind) {
            order.push(kind);
        }
    }
    order
}

/// Music videos in the cover's place, in Settings: off, only on Wi-Fi (on
/// the computer: a connection that isn't metered, such as a phone's
/// hotspot), or always.
pub const VIDEOS_OFF: i32 = 0;
pub const VIDEOS_WIFI: i32 = 1;
pub const VIDEOS_ALWAYS: i32 = 2;
pub const VIDEOS_NAMES: [&str; 3] = ["Off", "Wi-Fi only", "Always"];

/// The music videos choice. Wi-Fi only when none is saved.
pub fn videos() -> i32 {
    store::load("music-videos")
        .and_then(|text| text.trim().parse().ok())
        .filter(|choice: &i32| (VIDEOS_OFF..=VIDEOS_ALWAYS).contains(choice))
        .unwrap_or(VIDEOS_WIFI)
}

/// Saves the music videos choice, giving it back in range.
pub fn set_videos(choice: i32) -> i32 {
    let choice = choice.clamp(VIDEOS_OFF, VIDEOS_ALWAYS);
    store::save_soon("music-videos", &choice.to_string());
    choice
}

/// Whether a fullscreen music video shows the sung line of the lyrics
/// along its bottom. On unless turned off.
pub fn video_lyrics() -> bool {
    store::load_switch("video-lyrics", true)
}

/// Saves whether a fullscreen music video shows the lyrics.
pub fn set_video_lyrics(on: bool) {
    store::save_switch("video-lyrics", on);
}

/// Whether a fullscreen music video shows the song's cover, title and
/// artist above its controls. On unless turned off.
pub fn video_info() -> bool {
    store::load_switch("video-info", true)
}

/// Saves whether a fullscreen music video shows the song's cover and names.
pub fn set_video_info(on: bool) {
    store::save_switch("video-info", on);
}

/// Whether the full screen cover pulses with the bass. Off unless turned on.
pub fn cover_pulse() -> bool {
    store::load_switch("cover-pulse", false)
}

/// Saves whether the full screen cover pulses with the bass.
pub fn set_cover_pulse(on: bool) {
    store::save_switch("cover-pulse", on);
}

/// Whether album, artist and Tonearm mix pages move the picture at their top.
pub const MOVING_PAGES: &str = "moving-pages";

pub fn moving_pages() -> bool {
    store::load_switch(MOVING_PAGES, true)
}

pub fn set_moving_pages(on: bool) {
    store::save_switch(MOVING_PAGES, on);
}

/// Whether list pages show their songs in the Compact view, a line each,
/// rather than the List, with their art.
pub fn list_compact() -> bool {
    store::load_switch("list-compact", false)
}

/// Saves the view list pages show their songs in.
pub fn set_list_compact(on: bool) {
    store::save_switch("list-compact", on);
}

/// Whether to show a music video now, under `choice`, on a connection that
/// is (`metered`) or isn't paid by the amount.
pub fn videos_now(choice: i32, metered: bool) -> bool {
    choice == VIDEOS_ALWAYS || (choice == VIDEOS_WIFI && !metered)
}

/// Playback quality, in Settings, one for Wi-Fi and one for mobile data
/// (on the computer: a connection that is or isn't metered). The stream is
/// AAC: Low is 48 kbps, Normal 128 kbps, and High the best there is
/// (256 kbps where YouTube offers it, else 128). High drops to Normal on a
/// connection too slow for it; Always high never does.
pub const QUALITY_LOW: i32 = 0;
pub const QUALITY_NORMAL: i32 = 1;
pub const QUALITY_HIGH: i32 = 2;
pub const QUALITY_ALWAYS_HIGH: i32 = 3;
pub const QUALITY_NAMES: [&str; 4] = ["Low", "Normal", "High", "Always high"];

fn quality_key(metered: bool) -> &'static str {
    if metered {
        "quality-mobile"
    } else {
        "quality-wifi"
    }
}

/// The playback quality chosen for Wi-Fi, or with `metered` for mobile
/// data. High on Wi-Fi and Normal on mobile data when none is saved.
pub fn quality(metered: bool) -> i32 {
    store::load(quality_key(metered))
        .and_then(|text| text.trim().parse().ok())
        .filter(|choice: &i32| (QUALITY_LOW..=QUALITY_ALWAYS_HIGH).contains(choice))
        .unwrap_or(if metered { QUALITY_NORMAL } else { QUALITY_HIGH })
}

/// Saves a playback quality choice, giving it back in range.
pub fn set_quality(metered: bool, choice: i32) -> i32 {
    let choice = choice.clamp(QUALITY_LOW, QUALITY_ALWAYS_HIGH);
    store::save_soon(quality_key(metered), &choice.to_string());
    choice
}

/// Whether the connection is too slow for High, as the app last said.
static SLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The app says how fast the connection is, in kbps as the system guesses
/// (0 when it doesn't know).
pub fn set_link_speed(kbps: u32) {
    SLOW.store(kbps > 0 && kbps < 1_000, std::sync::atomic::Ordering::Relaxed);
}

/// Download quality, in Settings: Low, Normal or High, as for playback.
pub const DOWNLOAD_QUALITY_NAMES: [&str; 3] = ["Low", "Normal", "High"];

/// The download quality chosen. High when none is saved.
pub fn download_quality() -> i32 {
    store::load("quality-download")
        .and_then(|text| text.trim().parse().ok())
        .filter(|choice: &i32| (QUALITY_LOW..=QUALITY_HIGH).contains(choice))
        .unwrap_or(QUALITY_HIGH)
}

/// Saves the download quality, giving it back in range.
pub fn set_download_quality(choice: i32) -> i32 {
    let choice = choice.clamp(QUALITY_LOW, QUALITY_HIGH);
    store::save_soon("quality-download", &choice.to_string());
    choice
}

thread_local! {
    /// A quality that this thread's resolves take instead of the playback
    /// one: a download's.
    static QUALITY_HERE: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with this thread's resolves at `quality` (Low, Normal, High).
pub fn with_quality<R>(quality: i32, f: impl FnOnce() -> R) -> R {
    let before = QUALITY_HERE.with(|q| q.replace(Some(quality)));
    let result = f();
    QUALITY_HERE.with(|q| q.set(before));
    result
}

/// Whether what this thread resolves is to be the best there is, however
/// long that takes to find: a download at High.
pub fn best_wanted() -> bool {
    QUALITY_HERE.with(|q| q.get()) == Some(QUALITY_HIGH)
}

/// The quality to stream at now: Low, Normal or High.
pub fn quality_now() -> i32 {
    if let Some(quality) = QUALITY_HERE.with(|q| q.get()) {
        return quality;
    }
    let metered = crate::song_version::metered();
    quality_for(quality(metered), SLOW.load(std::sync::atomic::Ordering::Relaxed))
}

fn quality_for(choice: i32, slow: bool) -> i32 {
    match choice {
        QUALITY_ALWAYS_HIGH => QUALITY_HIGH,
        QUALITY_HIGH if slow => QUALITY_NORMAL,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cover_order_reads_back_and_older_choices_carry_over() {
        use CoverKind::{Animated, Canvas};
        for order in [vec![Canvas, Animated], vec![Animated, Canvas], vec![Canvas], vec![Animated], vec![]] {
            assert_eq!(read_cover_order(&write_cover_order(&order)), order);
        }
        assert_eq!(read_cover_order(""), [Animated]);
        assert_eq!(read_cover_order("0,0"), [Canvas, Animated]);
        assert_eq!(read_cover_order("2,0"), [Animated]);
        assert_eq!(read_cover_order("1,1"), [Animated]);
        assert_eq!(read_cover_order("2,1"), []);
        assert_eq!(write_cover_order(&[Canvas]), "0,1,c");
    }

    #[test]
    fn high_gives_way_on_a_slow_connection() {
        use super::*;
        assert_eq!(quality_for(QUALITY_HIGH, false), QUALITY_HIGH);
        assert_eq!(quality_for(QUALITY_HIGH, true), QUALITY_NORMAL);
        assert_eq!(quality_for(QUALITY_ALWAYS_HIGH, true), QUALITY_HIGH);
        assert_eq!(quality_for(QUALITY_LOW, false), QUALITY_LOW);
    }

    use super::*;

    #[test]
    fn videos_follow_the_connection() {
        assert!(!videos_now(VIDEOS_OFF, false));
        assert!(videos_now(VIDEOS_WIFI, false));
        assert!(!videos_now(VIDEOS_WIFI, true));
        assert!(videos_now(VIDEOS_ALWAYS, true));
    }

    #[test]
    fn names_match_choices() {
        assert_eq!(CROSSFADE_NAMES.len(), CROSSFADE_CHOICES.len());
        assert_eq!(TRANSLATE_NAMES.len(), TRANSLATE_CHOICES.len());
        assert_eq!(LEVELLING_NAMES.len(), LEVELLING.len());
    }

    #[test]
    fn levelling_gain_is_capped() {
        assert_eq!(levelling_gain(0, Some(-30.0)), 1.0);
        assert_eq!(levelling_gain(2, None), 1.0);
        // Normal aims for -14: a song at -8 comes down 6 dB.
        assert!((levelling_gain(2, Some(-8.0)) - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
        // Normal never lifts; Loud lifts at most 4 dB.
        assert_eq!(levelling_gain(2, Some(-30.0)), 1.0);
        assert!((levelling_gain(3, Some(-30.0)) - 10f32.powf(4.0 / 20.0)).abs() < 1e-6);
    }
}

/// What the Status line page can add to the status line under the seek bar
/// (`play_status`). Each is off until turned on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DevStatus {
    Source,
    Errors,
    Switches,
    Progress,
}

/// Each switch's key, title and what it says under it, in `DevStatus`' and
/// the page's order.
pub const DEV_STATUS: [(&str, &str, &str); 4] = [
    ("dev-status-source", "Source", "Where the song plays from: the YouTube source selected, your downloads or the cache."),
    ("dev-status-errors", "Mid-stream errors", "What went wrong when a stream fails partway through a song, and where."),
    (
        "dev-status-switches",
        "Always show source switches",
        "Shows a change of source even when you can't hear it, and what it changed from.",
    ),
    ("dev-status-progress", "Download progress", "How much of the song has loaded, and of the next song while it downloads."),
];

/// Read several times a second, so kept here once read.
static DEV_STATUS_ON: std::sync::Mutex<Option<[bool; 4]>> = std::sync::Mutex::new(None);

pub fn dev_status_all() -> [bool; 4] {
    let mut known = DEV_STATUS_ON.lock().unwrap_or_else(|e| e.into_inner());
    *known.get_or_insert_with(|| DEV_STATUS.map(|(key, ..)| store::load_switch(key, false)))
}

pub fn dev_status(which: DevStatus) -> bool {
    dev_status_all()[which as usize]
}

/// Saves one of the switches, by its place in `DEV_STATUS`.
pub fn set_dev_status(index: usize, on: bool) {
    if let Some((key, ..)) = DEV_STATUS.get(index) {
        store::save_switch(key, on);
        reread(key);
    }
}

/// A setting was saved, here or by a sync: what is kept of it goes.
pub(crate) fn reread(key: &str) {
    if DEV_STATUS.iter().any(|(k, ..)| *k == key) {
        *DEV_STATUS_ON.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
