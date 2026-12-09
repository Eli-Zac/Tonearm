//! Stealth mode on Windows: the top bar menu's switch and its Settings page
//! (core `stealth`). Hiding from friends is the account's private session;
//! Discord and Last.fm are held back by the services thread.

use crate::App;
use std::rc::Rc;
use std::time::Instant;
use tonearm_core::services;
use tonearm_core::stealth::{self, Config, OFF_AFTER_CHOICES};

/// How long a private session stealth mode starts lasts on the account, in
/// case this computer never gets to end it: it ends it when it turns off,
/// or when the app starts again.
const PRIVATE_FOR_MS: u64 = 24 * 60 * 60 * 1000;

impl App {
    /// At start: always off, and a private session the last run left on
    /// (it quit with stealth mode on) ended.
    pub(crate) fn stealth_begin(self: &Rc<Self>) {
        stealth::set_on(false);
        if stealth::left_private() {
            self.stealth_private(false);
        }
        self.show_stealth();
    }

    pub(crate) fn show_stealth(&self) {
        let config = stealth::config();
        let ui = &self.ui;
        ui.set_stealth_on(stealth::on());
        ui.set_stealth_line(line(stealth::on(), config).into());
        ui.set_stealth_friends(config.friends);
        ui.set_stealth_discord(config.discord);
        ui.set_stealth_lastfm(config.lastfm);
        ui.set_stealth_off_choice(OFF_AFTER_CHOICES.iter().position(|&m| m == config.off_after).unwrap_or(1) as i32);
    }

    /// The menu's row, or the switch on its Settings page.
    pub(crate) fn stealth_toggle(self: &Rc<Self>) {
        let on = !stealth::on();
        self.stealth_set(on);
        self.toast(if on { "Stealth mode on" } else { "Stealth mode off" });
    }

    fn stealth_set(self: &Rc<Self>, on: bool) {
        let before = stealth::hidden();
        stealth::set_on(on);
        self.stealth_apply(before);
    }

    /// Brings friends, Discord and Last.fm in line with what is hidden now,
    /// after `before`.
    fn stealth_apply(self: &Rc<Self>, before: Config) {
        let now = stealth::hidden();
        if now.friends != before.friends {
            self.stealth_private(now.friends);
        }
        if now.discord != before.discord {
            self.services.send(services::Event::StealthChanged);
        }
        self.show_stealth();
    }

    /// Starts or ends the private session that hides it from friends.
    fn stealth_private(self: &Rc<Self>, on: bool) {
        stealth::note_private(on);
        if tonearm_core::account::current().is_none() {
            return;
        }
        let until = on.then(|| tonearm_core::party::now_ms() + PRIVATE_FOR_MS);
        self.friends_change(serde_json::json!({ "private_until": until }));
    }

    /// One of what it hides: 0 friends, 1 Discord, 2 Last.fm.
    pub(crate) fn stealth_hide(self: &Rc<Self>, which: i32, on: bool) {
        let before = stealth::hidden();
        let mut config = stealth::config();
        match which {
            0 => config.friends = on,
            1 => config.discord = on,
            _ => config.lastfm = on,
        }
        stealth::set_config(config);
        self.stealth_apply(before);
    }

    pub(crate) fn stealth_off_changed(self: &Rc<Self>, choice: i32) {
        let mut config = stealth::config();
        config.off_after = OFF_AFTER_CHOICES.get(choice as usize).copied().unwrap_or(config.off_after);
        stealth::set_config(config);
        self.show_stealth();
    }

    /// From the app's tick: off once nothing has played for long enough.
    pub(crate) fn stealth_tick(self: &Rc<Self>) {
        let playing = self.ui.get_playing();
        let before = stealth::hidden();
        if stealth::tick(playing, Instant::now()) {
            self.stealth_apply(before);
            self.toast(format!("Stealth mode turned off after {} without playing", minutes(stealth::config().off_after)));
        }
    }
}

fn minutes(m: u32) -> String {
    match m {
        60 => "an hour".to_string(),
        m => format!("{m} minutes"),
    }
}

/// The line under Stealth mode: what it hides, and when it turns off.
fn line(on: bool, config: Config) -> String {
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
}
