//! Stealth mode on Windows: the top bar menu's switch and its Settings page
//! (core `stealth`). It is on or off for the whole account: turned here,
//! the other devices follow through the Tonearm Connect hub, and this
//! computer follows theirs. Hiding from friends is the account's private
//! session, started and ended by the device that turns it; Discord and
//! Last.fm are held back by each device's services thread.

use crate::{on_ui, App};
use std::rc::Rc;
use std::time::Instant;
use tonearm_core::services;
use tonearm_core::stealth::{self, Config, OFF_AFTER_CHOICES};

impl App {
    /// At start: always off, and a private session the last run left on
    /// (it quit with stealth mode on) ended.
    pub(crate) fn stealth_begin(self: &Rc<Self>) {
        stealth::set_on(false);
        if stealth::left_private() {
            self.stealth_private();
        }
        self.show_stealth();
    }

    pub(crate) fn show_stealth(&self) {
        let config = stealth::config();
        let ui = &self.ui;
        ui.set_stealth_on(stealth::on());
        ui.set_stealth_line(stealth::line(stealth::on(), config).into());
        ui.set_stealth_friends(config.friends);
        ui.set_stealth_discord(config.discord);
        ui.set_stealth_lastfm(config.lastfm);
        ui.set_stealth_off_choice(stealth::off_after_choice(config) as i32);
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
        self.stealth_apply(before, true);
        self.connect_set_stealth(on);
    }

    /// Another device turned it on or off for the account.
    pub(crate) fn stealth_follow(self: &Rc<Self>, on: bool) {
        if stealth::on() == on {
            return;
        }
        let before = stealth::hidden();
        stealth::set_on(on);
        self.stealth_apply(before, false);
        self.toast(if on { "Stealth mode turned on from another device" } else { "Stealth mode turned off from another device" });
    }

    /// Brings friends, Discord and Last.fm in line with what is hidden now,
    /// after `before`. `lead`: this computer turned it, so it ends the
    /// account's private session; a device following another leaves that to
    /// the one that turned it, but starts one, as it may have ended its own
    /// at its start.
    fn stealth_apply(self: &Rc<Self>, before: Config, lead: bool) {
        let now = stealth::hidden();
        if now.friends != before.friends {
            if lead || now.friends {
                self.stealth_private();
            } else {
                stealth::note_private(false);
            }
        }
        if now.discord != before.discord {
            self.services.send(services::Event::StealthChanged);
        }
        self.show_stealth();
    }

    /// Starts or ends the private session that hides it from friends.
    fn stealth_private(self: &Rc<Self>) {
        std::thread::spawn(|| stealth::tell_friends(|told| on_ui(move |app| app.friends_changed(told))));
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
        self.stealth_apply(before, true);
    }

    pub(crate) fn stealth_off_changed(self: &Rc<Self>, choice: i32) {
        let mut config = stealth::config();
        config.off_after = OFF_AFTER_CHOICES.get(choice as usize).copied().unwrap_or(config.off_after);
        stealth::set_config(config);
        self.show_stealth();
    }

    /// From the app's tick: off once nothing has played on any of the
    /// account's devices for long enough.
    pub(crate) fn stealth_tick(self: &Rc<Self>) {
        if !stealth::on() {
            return;
        }
        let playing = self.ui.get_playing() || self.connect_others_playing();
        let before = stealth::hidden();
        if stealth::tick(playing, Instant::now()) {
            self.stealth_apply(before, true);
            self.connect_set_stealth(false);
            self.toast(stealth::turned_off_note());
        }
    }
}
