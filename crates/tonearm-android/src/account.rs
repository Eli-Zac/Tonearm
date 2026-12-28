//! The Tonearm account (not the YouTube Music one, which `settings.rs` has):
//! sign in with an emailed code or a pairing code, see and remove the
//! account's devices, and make a pairing code for another device. All of it
//! is `tonearm_core::account`; every call here blocks on the network, so the
//! app calls them off the main thread.

use crate::{Tonearm, TonearmError};
use std::sync::atomic::{AtomicBool, Ordering};
use tonearm_core::{account, youtube_account};

static SYNC_WANTED: AtomicBool = AtomicBool::new(false);

/// Synced settings changed, on another device or here: the app syncs now.
pub(crate) fn want_sync() {
    SYNC_WANTED.store(true, Ordering::SeqCst);
}

/// The Tonearm account this phone is signed in to.
#[derive(uniffi::Record, Clone)]
pub struct TonearmAccount {
    pub email: String,
}

/// One device of the account.
#[derive(uniffi::Record, Clone)]
pub struct AccountDevice {
    pub id: String,
    pub name: String,
    /// "phone", "tablet" or "computer".
    pub kind: String,
    /// Make and model. Empty when unknown.
    pub model: String,
    /// Milliseconds since 1970.
    pub last_seen: i64,
    /// This phone.
    pub current: bool,
}

/// Asked when this phone uses another Google account than the account's
/// other devices.
#[derive(uniffi::Record, Clone)]
pub struct YouTubeQuestion {
    pub title: String,
    pub about: String,
}

/// An AI assistant connected to the account through the cloud.
#[derive(uniffi::Record, Clone)]
pub struct ConnectedAssistant {
    pub id: String,
    /// Such as "Claude".
    pub name: String,
    /// "Connected 3 days ago • last used 5 minutes ago"
    pub about: String,
}

/// A code for another device to join with, `XXXX-XXXX`.
#[derive(uniffi::Record, Clone)]
pub struct Pairing {
    pub code: String,
    pub expires_in: u32,
}

/// A QR code: `size` by `size` modules, row by row, true where dark.
#[derive(uniffi::Record, Clone)]
pub struct QrMatrix {
    pub size: u32,
    pub dark: Vec<bool>,
}

fn of(account: account::Account) -> TonearmAccount {
    TonearmAccount { email: account.email }
}

#[uniffi::export]
impl Tonearm {
    /// Gives the core this phone's name and model ("Galaxy S22 Ultra",
    /// "Samsung SM-S908E") for the account's device list. Call at start.
    pub fn account_set_device(&self, name: String, model: String) {
        account::set_device(&name, &model);
    }

    /// Gives the core the app's version ("0.25.1"), which the account
    /// server is told along with each request. Call at start.
    pub fn account_set_app_version(&self, version: String) {
        account::set_app_version(&version);
    }

    /// The Tonearm account signed in on this phone, if any. Reads the store only.
    pub fn tonearm_account(&self) -> Option<TonearmAccount> {
        account::current().map(of)
    }

    /// Emails a sign-in code.
    pub fn account_request_code(&self, email: String) -> Result<(), TonearmError> {
        Ok(account::request_code(&email)?)
    }

    /// The address a code was sent to that still works.
    pub fn account_code_waiting(&self) -> Option<String> {
        account::code_waiting()
    }

    /// Signs in with the emailed code.
    pub fn account_sign_in(&self, email: String, code: String) -> Result<TonearmAccount, TonearmError> {
        let signed_in = of(account::sign_in(&email, &code, "")?);
        crate::connect::begin();
        crate::friends::begin();
        Ok(signed_in)
    }

    /// Signs in with a pairing code another device made.
    pub fn account_pair_claim(&self, code: String) -> Result<TonearmAccount, TonearmError> {
        let signed_in = of(account::pair_claim(&code, "")?);
        crate::connect::begin();
        crate::friends::begin();
        Ok(signed_in)
    }

    /// Makes a pairing code for another device to join this account with.
    pub fn account_pair_start(&self) -> Result<Pairing, TonearmError> {
        let made = account::pair_start()?;
        Ok(Pairing { code: made.code, expires_in: made.expires_in })
    }

    /// The QR code for a pairing code, for another device to scan.
    pub fn account_pair_qr(&self, code: String) -> Option<QrMatrix> {
        account::pair_qr(&code).map(|qr| QrMatrix { size: qr.size as u32, dark: qr.dark })
    }

    /// The QR code for a Party: its link, for a phone's camera to open.
    pub fn party_qr(&self, code: String) -> Option<QrMatrix> {
        tonearm_core::party::qr(&code).map(|qr| QrMatrix { size: qr.size as u32, dark: qr.dark })
    }

    /// A Party's link, for Copy link and the car's join page.
    pub fn party_link(&self, code: String) -> String {
        tonearm_core::party::link(&code)
    }

    /// The pairing code in what a QR scan read, or None if it isn't one.
    pub fn account_scan_code(&self, text: String) -> Option<String> {
        account::pair_code_from_scan(&text)
    }

    /// The account's devices, oldest first.
    pub fn account_devices(&self) -> Result<Vec<AccountDevice>, TonearmError> {
        Ok(account::devices()?
            .into_iter()
            .map(|d| AccountDevice {
                id: d.id,
                name: d.name,
                kind: d.kind,
                model: d.model,
                last_seen: d.last_seen,
                current: d.current,
            })
            .collect())
    }

    /// Signs one device out of the account (this one too, if it is this one).
    pub fn account_remove_device(&self, id: String) -> Result<(), TonearmError> {
        Ok(account::remove_device(&id)?)
    }

    /// The assistants connected to the account, oldest first. Blocks.
    pub fn connected_assistants(&self) -> Result<Vec<ConnectedAssistant>, TonearmError> {
        use tonearm_core::words::ago;
        Ok(account::assistants()?
            .into_iter()
            .map(|a| ConnectedAssistant {
                about: format!("Connected {} • last used {}", ago(a.created), ago(a.last_used)),
                id: a.id,
                name: a.name,
            })
            .collect())
    }

    /// Disconnects an assistant: it has to sign in again. Blocks.
    pub fn disconnect_assistant(&self, id: String) -> Result<(), TonearmError> {
        Ok(account::disconnect_assistant(&id)?)
    }

    /// Brings the shared settings in step with the account's. Gives the keys
    /// that changed here (empty signed out, offline, or when nothing did).
    /// True once after another device changed synced settings, so the app
    /// syncs now (`Prefs.syncSoon`).
    pub fn take_sync_wanted(&self) -> bool {
        SYNC_WANTED.swap(false, Ordering::SeqCst)
    }

    /// The ones the engine holds are taken up at once. Blocks.
    pub fn sync_settings(&self) -> Vec<String> {
        // Discord linked or unlinked on another device: show the status the
        // new way here too.
        static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        let before = tonearm_core::discord_link::linked();
        if tonearm_core::account::hourly(&ASKED) && tonearm_core::discord_link::refresh().is_ok_and(|link| link.linked != before) {
            self.services.send(tonearm_core::services::Event::DiscordLinkChanged);
        }
        let changed = tonearm_core::settings_sync::sync().unwrap_or_default();
        for key in &changed {
            match key.as_str() {
                "crossfade" => {
                    self.crossfade.store(tonearm_core::settings::crossfade(), std::sync::atomic::Ordering::SeqCst);
                    self.forget_fade();
                    self.analyze_when_needed();
                }
                "crossfade-mode" => {
                    self.crossfade_automix
                        .store(tonearm_core::settings::crossfade_automix(), std::sync::atomic::Ordering::SeqCst);
                    self.forget_fade();
                    self.analyze_when_needed();
                }
                "crossfade-manual" => {
                    self.crossfade_manual
                        .store(tonearm_core::settings::crossfade_manual(), std::sync::atomic::Ordering::SeqCst);
                }
                "levelling" => {
                    self.levelling.store(tonearm_core::settings::levelling(), std::sync::atomic::Ordering::SeqCst);
                    self.gained.store(0, std::sync::atomic::Ordering::SeqCst);
                }
                key if tonearm_core::settings::CAST_KEYS.contains(&key) => self.cast_parts_changed(),
                "discord-status" | "discord-party-button" | "discord-plays" => self.discord_settings_synced(),
                _ => {}
            }
        }
        // Transitions or mix mode from another device: the next mix is
        // planned again, and the playlist playing mixes as it now says.
        if changed.iter().any(|k| k.starts_with("transition/") || k.starts_with("mix/")) {
            let origin = self.playlist_origin.lock().unwrap().clone();
            if let Some(id) = origin {
                let mixed = tonearm_core::dj::mixed_playlists().contains(&id);
                self.mix_mode.store(mixed, std::sync::atomic::Ordering::SeqCst);
            }
            self.plans.lock().unwrap().forget();
            self.forget_fade();
            self.analyze_when_needed();
        }
        // What the account's other devices played and opened counts here too.
        if let Some(news) = tonearm_core::history::elsewhere() {
            let text = {
                let mut taste = self.taste.lock().unwrap();
                taste.take_in(news);
                taste.serialize()
            };
            tonearm_core::history::History::save(text);
        }
        changed
    }

    /// Which Google account the account's other devices use, when this phone
    /// uses another or none: "Your other devices use Eli (@eli).". Else empty.
    pub fn youtube_note(&self) -> String {
        youtube_account::note()
    }

    /// The question which of the two to use here, while it is still to be
    /// asked. Blocks.
    pub fn youtube_question(&self) -> Option<YouTubeQuestion> {
        youtube_account::to_ask().map(|q| YouTubeQuestion { title: q.title.into(), about: q.about })
    }

    /// It was asked, whatever the answer.
    pub fn youtube_answered(&self) {
        youtube_account::answered();
        want_sync();
    }

    /// Signs this phone out of the Tonearm account.
    pub fn account_sign_out(&self) {
        crate::connect::end();
        crate::friends::clear();
        // A status this phone set through the account would stay on Discord
        // until it expires: clear it while still signed in.
        if tonearm_core::discord_link::linked() {
            self.services.stop_and_wait(std::time::Duration::from_secs(2));
        }
        account::sign_out();
        self.party_signed_out();
        self.services.send(tonearm_core::services::Event::DiscordLinkChanged);
    }
}
