//! Stealth mode: for a while, what you play is hidden from your friends,
//! from Discord and from Last.fm, as chosen. It is never on when the app
//! starts, and turns itself off once nothing has played for a while, as
//! Tonearm Connect lets go of a device (`connect::HOLD_MS`).

use crate::{friends, store};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What stealth mode hides, and how long without playing turns it off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub friends: bool,
    pub discord: bool,
    pub lastfm: bool,
    /// Minutes without playing before it turns off.
    pub off_after: u32,
}

/// The choices for `off_after`, in minutes.
pub const OFF_AFTER_CHOICES: [u32; 4] = [5, 10, 30, 60];

impl Default for Config {
    fn default() -> Self {
        Config { friends: true, discord: true, lastfm: true, off_after: (crate::connect::HOLD_MS / 60_000) as u32 }
    }
}

impl Config {
    fn from_json(v: &Value) -> Config {
        let d = Config::default();
        let flag = |name: &str, or: bool| v[name].as_bool().unwrap_or(or);
        let off_after = v["off_after"].as_u64().map(|m| m as u32).filter(|m| OFF_AFTER_CHOICES.contains(m)).unwrap_or(d.off_after);
        Config { friends: flag("friends", d.friends), discord: flag("discord", d.discord), lastfm: flag("lastfm", d.lastfm), off_after }
    }

    fn to_json(self) -> Value {
        json!({ "friends": self.friends, "discord": self.discord, "lastfm": self.lastfm, "off_after": self.off_after })
    }
}

/// The settings, under "stealth" in the store, synced with the account's
/// other devices (`settings_sync`).
pub fn config() -> Config {
    store::load("stealth").and_then(|t| serde_json::from_str::<Value>(&t).ok()).map_or_else(Config::default, |v| Config::from_json(&v))
}

pub fn set_config(config: Config) {
    store::save_soon("stealth", &config.to_json().to_string());
}

/// Whether stealth mode is on, and since when nothing has played.
struct State {
    on: bool,
    quiet_since: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { on: false, quiet_since: None });

pub fn on() -> bool {
    STATE.lock().unwrap().on
}

/// What is hidden right now: nothing while stealth mode is off.
pub fn hidden() -> Config {
    if on() { config() } else { Config { friends: false, discord: false, lastfm: false, ..config() } }
}

pub fn set_on(on: bool) {
    let mut state = STATE.lock().unwrap();
    state.on = on;
    state.quiet_since = None;
}

/// Called every second or so with whether music plays. True when stealth
/// mode turned itself off just now, after `off_after` minutes quiet.
pub fn tick(playing: bool, now: Instant) -> bool {
    let off_after = Duration::from_secs(config().off_after as u64 * 60);
    let mut state = STATE.lock().unwrap();
    turned_off(&mut state, playing, now, off_after)
}

fn turned_off(state: &mut State, playing: bool, now: Instant, off_after: Duration) -> bool {
    if !state.on {
        return false;
    }
    if playing {
        state.quiet_since = None;
        return false;
    }
    let since = *state.quiet_since.get_or_insert(now);
    if now.duration_since(since) >= off_after {
        state.on = false;
        state.quiet_since = None;
        return true;
    }
    false
}

/// A private session stealth mode started on the account, to end when the
/// app starts again in case it quit with stealth mode on.
pub fn note_private(set: bool) {
    if set {
        store::save_soon("stealth-private", "1");
    } else {
        store::clear("stealth-private");
    }
}

/// Whether the last run left a private session of stealth mode's.
pub fn left_private() -> bool {
    store::load("stealth-private").is_some()
}

/// Brings the account's private session, which hides it from friends, in
/// line with stealth mode. Blocks, and tries again while it can't get
/// through: friends would see what plays though stealth mode is on. `report`
/// gets the profile as changed, or the first failure.
pub fn tell_friends(report: impl Fn(Result<friends::Me, String>)) {
    keep_telling(|| hidden().friends, set_private, report, |tries| std::thread::sleep(Duration::from_secs(if tries < 5 { 10 } else { 60 })));
}

/// None signed out, or with no profile for friends to see.
fn set_private(on: bool) -> Result<Option<friends::Me>, String> {
    if crate::account::current().is_none() || friends::me()?.is_none() {
        return Ok(None);
    }
    let until = on.then(|| crate::party::now_ms() + PRIVATE_FOR_MS);
    friends::change(json!({ "private_until": until })).map(Some)
}

fn keep_telling<T>(wanted: impl Fn() -> bool, set: impl Fn(bool) -> Result<Option<T>, String>, report: impl Fn(Result<T, String>), wait: impl Fn(u32)) {
    // One at a time, each with what is wanted by then, so the last to reach
    // the server is never an older wish.
    static TELLING: Mutex<()> = Mutex::new(());
    for tries in 1.. {
        let telling = TELLING.lock().unwrap_or_else(|e| e.into_inner());
        let on = wanted();
        if on {
            note_private(true);
        }
        match set(on) {
            Ok(changed) => {
                if !on {
                    note_private(false);
                }
                drop(telling);
                return changed.map_or((), |me| report(Ok(me)));
            }
            Err(e) if tries == 1 => report(Err(e)),
            // Not ended, the next start ends it.
            Err(_) if !on && tries >= 5 => return,
            Err(_) => {}
        }
        drop(telling);
        wait(tries);
    }
}

/// How long a private session stealth mode starts lasts on the account, in
/// case this device never gets to end it: it ends it when it turns off, or
/// when the app starts again.
const PRIVATE_FOR_MS: u64 = 24 * 60 * 60 * 1000;

/// The line under Stealth mode: what it hides.
pub fn line(on: bool, config: Config) -> String {
    let mut from = Vec::new();
    if config.friends {
        from.push("friends");
    }
    if config.discord {
        from.push("Discord");
    }
    if config.lastfm {
        from.push("Last.fm");
    }
    let what = match from.as_slice() {
        [] => return "Hides nothing: pick what in Settings".to_string(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    if on {
        format!("Hidden from {what}")
    } else {
        format!("Hide from {what}")
    }
}

/// The names of `OFF_AFTER_CHOICES`, as the Turn off after setting lists them.
pub fn off_after_names() -> Vec<String> {
    OFF_AFTER_CHOICES.iter().map(|&m| minutes(m)).collect()
}

/// Where the saved `off_after` is in `OFF_AFTER_CHOICES`.
pub fn off_after_choice(config: Config) -> usize {
    OFF_AFTER_CHOICES.iter().position(|&m| m == config.off_after).unwrap_or(1)
}

/// The toast when it turned itself off.
pub fn turned_off_note() -> String {
    format!("Stealth mode turned off after {} without playing", minutes(config().off_after))
}

fn minutes(m: u32) -> String {
    match m {
        60 => "an hour".to_string(),
        m => format!("{m} minutes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_what_is_hidden() {
        let all = Config { friends: true, discord: true, lastfm: true, off_after: 10 };
        assert_eq!(line(false, all), "Hide from friends, Discord and Last.fm");
        assert_eq!(line(true, Config { discord: false, ..all }), "Hidden from friends and Last.fm");
        assert_eq!(line(true, Config { friends: false, lastfm: false, off_after: 60, ..all }), "Hidden from Discord");
        assert_eq!(line(false, Config { friends: false, discord: false, lastfm: false, ..all }), "Hides nothing: pick what in Settings");
    }

    #[test]
    fn it_turns_off_after_a_quiet_while_and_playing_keeps_it_on() {
        let off_after = Duration::from_secs(600);
        let start = Instant::now();
        let mut state = State { on: true, quiet_since: None };
        assert!(!turned_off(&mut state, false, start, off_after));
        // Playing again starts the quiet over.
        assert!(!turned_off(&mut state, true, start + Duration::from_secs(500), off_after));
        assert!(!turned_off(&mut state, false, start + Duration::from_secs(550), off_after));
        assert!(!turned_off(&mut state, false, start + Duration::from_secs(1100), off_after));
        assert!(turned_off(&mut state, false, start + Duration::from_secs(1150), off_after));
        assert!(!state.on);
        // Off, it stays off.
        assert!(!turned_off(&mut state, false, start + Duration::from_secs(3000), off_after));
    }

    #[test]
    fn friends_are_told_until_it_gets_through_and_then_what_is_wanted_by_then() {
        use std::cell::{Cell, RefCell};
        let (wanted, sent, said) = (Cell::new(true), RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let set = |on| {
            sent.borrow_mut().push(on);
            if sent.borrow().len() < 8 { Err("offline".to_string()) } else { Ok(Some(on)) }
        };
        let wait = |tries| if tries == 7 { wanted.set(false) };
        keep_telling(|| wanted.get(), set, |r| said.borrow_mut().push(r), wait);
        assert_eq!(*sent.borrow(), [true, true, true, true, true, true, true, false]);
        assert_eq!(*said.borrow(), [Err("offline".to_string()), Ok(false)]);
        assert!(!left_private());
    }

    #[test]
    fn settings_read_back_and_odd_times_fall_back() {
        let c = Config { friends: false, discord: true, lastfm: false, off_after: 30 };
        assert_eq!(Config::from_json(&c.to_json()), c);
        assert_eq!(Config::from_json(&json!({ "off_after": 7 })).off_after, Config::default().off_after);
        assert_eq!(Config::default().off_after, 10);
    }
}
