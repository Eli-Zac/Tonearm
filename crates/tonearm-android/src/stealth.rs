//! Stealth mode on the phone, as on Windows (core `stealth`): the sidebar
//! row's switch and its Settings page. It is on or off for the whole
//! account: turned here, the other devices follow through the Tonearm
//! Connect hub, and this phone follows theirs. Hiding from friends is the
//! account's private session, started and ended by the device that turns
//! it; Discord and Last.fm are held back by each device's services thread.

use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Instant;

use tonearm_core::services;
use tonearm_core::stealth::{self, Config, OFF_AFTER_CHOICES, PRIVATE_FOR_MS};

use crate::{PlayState, Tonearm};

/// A toast for the app to show once: stealth mode turned itself off.
static NOTE: Mutex<Option<String>> = Mutex::new(None);

/// Stealth mode as the sidebar and its Settings page show it.
#[derive(uniffi::Record)]
pub struct StealthView {
    pub on: bool,
    /// What it hides, under its name.
    pub line: String,
    pub friends: bool,
    pub discord: bool,
    pub lastfm: bool,
    /// Turn off after: its choices' names, and the one picked.
    pub off_after: Vec<String>,
    pub off_after_choice: u32,
}

#[uniffi::export]
impl Tonearm {
    pub fn stealth(&self) -> StealthView {
        let config = stealth::config();
        let on = stealth::on();
        StealthView {
            on,
            line: stealth::line(on, config),
            friends: config.friends,
            discord: config.discord,
            lastfm: config.lastfm,
            off_after: stealth::off_after_names(),
            off_after_choice: stealth::off_after_choice(config) as u32,
        }
    }

    /// Turns it on or off, from the sidebar's row or the Settings switch,
    /// for every device of the account.
    pub fn set_stealth(&self, on: bool) {
        let before = stealth::hidden();
        stealth::set_on(on);
        self.stealth_apply(before, true);
        crate::connect::send_stealth(on);
    }

    /// One of what it hides: 0 friends, 1 Discord, 2 Last.fm.
    pub fn set_stealth_hides(&self, which: u32, on: bool) {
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

    /// Turn off after: a choice of `StealthView::off_after`.
    pub fn set_stealth_off_after(&self, choice: u32) {
        let mut config = stealth::config();
        config.off_after = OFF_AFTER_CHOICES.get(choice as usize).copied().unwrap_or(config.off_after);
        stealth::set_config(config);
    }

    /// "Stealth mode turned off after 10 minutes without playing", once.
    pub fn take_stealth_note(&self) -> Option<String> {
        NOTE.lock().unwrap().take()
    }
}

impl Tonearm {
    /// Brings friends, Discord and Last.fm in line with what is hidden now,
    /// after `before`. `lead`: this phone turned it, so it starts or ends
    /// the account's private session; a device following another leaves
    /// that to the one that turned it.
    fn stealth_apply(&self, before: Config, lead: bool) {
        let now = stealth::hidden();
        if now.friends != before.friends {
            if lead {
                private(now.friends);
            } else if !now.friends {
                stealth::note_private(false);
            }
        }
        if now.discord != before.discord {
            self.services.send(services::Event::StealthChanged);
        }
    }

    /// Another device turned it on or off for the account.
    pub(crate) fn stealth_follow(&self, on: bool) {
        if stealth::on() == on {
            return;
        }
        let before = stealth::hidden();
        stealth::set_on(on);
        self.stealth_apply(before, false);
        *NOTE.lock().unwrap() =
            Some(if on { "Stealth mode turned on from another device" } else { "Stealth mode turned off from another device" }.into());
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// From the queue thread: off once nothing has played on any of the
    /// account's devices for long enough.
    pub(crate) fn stealth_tick(&self) {
        if !stealth::on() {
            return;
        }
        let playing = matches!(self.playback().state, PlayState::Playing) || crate::connect::others_playing();
        let before = stealth::hidden();
        if stealth::tick(playing, Instant::now()) {
            self.stealth_apply(before, true);
            crate::connect::send_stealth(false);
            *NOTE.lock().unwrap() = Some(stealth::turned_off_note());
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// At start: always off, and a private session the last run left on (it
/// quit with stealth mode on) ended.
pub(crate) fn begin() {
    stealth::set_on(false);
    if stealth::left_private() {
        private(false);
    }
}

/// Starts or ends the private session that hides it from friends, off the
/// caller's thread.
fn private(on: bool) {
    stealth::note_private(on);
    if tonearm_core::account::current().is_none() {
        return;
    }
    let until = on.then(|| tonearm_core::party::now_ms() + PRIVATE_FOR_MS);
    std::thread::spawn(move || crate::friends::set_private_until(until));
}
