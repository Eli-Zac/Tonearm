//! The Tonearm account page in Settings: sign in with an emailed code or a
//! pairing code, make a pairing code, list and remove the account's devices.
//! The calls are `tonearm_core::account`; each runs on its own thread, and the
//! page is updated from the event loop when it answers.

use super::*;
use crate::working::Doing;
use tonearm_core::account;

use tonearm_core::words::ago;

/// A pairing code's QR code as a picture: black on white, a blank border of
/// two modules, each module 8 pixels square.
fn qr_image(code: &str) -> Option<Image> {
    const QUIET: usize = 2;
    const SCALE: usize = 8;
    let qr = account::pair_qr(code)?;
    let side = (qr.size + QUIET * 2) * SCALE;
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side as u32, side as u32);
    let pixels = buffer.make_mut_slice();
    pixels.fill(slint::Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 });
    for y in 0..qr.size {
        for x in 0..qr.size {
            if !qr.dark[y * qr.size + x] {
                continue;
            }
            for py in 0..SCALE {
                let row = ((y + QUIET) * SCALE + py) * side + (x + QUIET) * SCALE;
                pixels[row..row + SCALE].fill(slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: 255 });
            }
        }
    }
    Some(Image::from_rgba8(buffer))
}

/// Asks the account whether Discord is linked; if that changed (it was
/// linked or unlinked on another device), the status is shown the new way
/// and the Discord page updated. Blocks: call off the event loop.
pub(crate) fn check_discord_link(services: &services::Services) {
    let before = tonearm_core::discord_link::linked();
    if tonearm_core::discord_link::refresh().is_ok_and(|link| link.linked != before) {
        services.send(services::Event::DiscordLinkChanged);
        on_ui(|app| app.show_services());
    }
}

/// Brings this computer in step with the account: its settings and pins, the
/// others' part of the listening history, and which Google account they use.
/// Blocks: call off the event loop, signed in.
fn sync_account(services: &services::Services) {
    use tonearm_core::{history, youtube_account};
    static ASKED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if account::hourly(&ASKED) {
        check_discord_link(services);
    }
    tonearm_core::analysis_share::share_backlog();
    if let Ok(changed) = tonearm_core::settings_sync::sync() {
        if !changed.is_empty() {
            on_ui(move |app| app.show_synced(&changed));
        }
    }
    if let Some(news) = history::elsewhere() {
        on_ui(move |app| {
            let text = {
                let mut taste = app.taste.borrow_mut();
                taste.take_in(news);
                taste.serialize()
            };
            app.disk.run(move || history::History::save(text));
        });
    }
    let question = youtube_account::to_ask();
    on_ui(move |app| {
        app.show_youtube_note();
        if let Some(question) = question {
            app.youtube_ask(question);
        }
    });
}

impl App {
    /// Shows who the Tonearm account is signed in as, or that it isn't. Reads
    /// the store only.
    pub(crate) fn show_tonearm_account(&self) {
        let email = account::current().map(|a| a.email).unwrap_or_default();
        if email.is_empty() {
            self.tonearm_devices.borrow_mut().clear();
            self.ui.set_tonearm_devices(ModelRc::new(VecModel::from(Vec::new())));
            self.ui.set_tonearm_pair_code("".into());
            self.tonearm_code_waiting();
        }
        self.ui.set_tonearm_email(email.into());
    }

    /// The page opened: shows the account and asks for its devices.
    pub(crate) fn tonearm_open(self: &Rc<Self>) {
        self.ui.set_tonearm_note("".into());
        self.show_tonearm_account();
        if account::current().is_some() {
            self.tonearm_refresh_devices();
        }
    }

    /// A device came or went on Tonearm Connect while a pairing code shows:
    /// one signed in with it is listed, and the used code goes.
    pub(crate) fn tonearm_devices_changed(self: &Rc<Self>) {
        if self.ui.get_tonearm_pair_code().is_empty() {
            return;
        }
        std::thread::spawn(|| {
            let Ok(list) = account::devices() else { return };
            on_ui(move |app| {
                if list.iter().any(|d| !app.tonearm_devices.borrow().contains(&d.id)) {
                    app.ui.set_tonearm_pair_code("".into());
                    app.tonearm_refresh_devices();
                }
            });
        });
    }

    fn tonearm_refresh_devices(self: &Rc<Self>) {
        self.tonearm_refresh_devices_for(None);
    }

    /// Fetches the devices, and the button that changed them stays busy until
    /// then.
    fn tonearm_refresh_devices_for(self: &Rc<Self>, doing: Option<Doing>) {
        std::thread::spawn(move || {
            let result = account::devices();
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(list) => {
                        *app.tonearm_devices.borrow_mut() = list.iter().map(|d| d.id.clone()).collect();
                        let rows: Vec<AccountDevice> = list
                            .into_iter()
                            .map(|d| AccountDevice {
                                id: d.id.into(),
                                name: d.name.into(),
                                kind: d.kind.into(),
                                model: d.model.into(),
                                seen: ago(d.last_seen).into(),
                                current: d.current,
                            })
                            .collect();
                        app.ui.set_tonearm_devices(ModelRc::new(VecModel::from(rows)));
                    }
                    Err(message) => {
                        // A 401 signed this computer out; show that.
                        app.show_tonearm_account();
                        if tonearm_core::account::current().is_none() {
                            app.connect_end();
                        }
                        app.ui.set_tonearm_note(crate::plain(&message).into());
                    }
                }
            });
        });
    }

    /// Emails a sign in code.
    pub(crate) fn tonearm_request_code(self: &Rc<Self>, email: String) {
        if self.working("tonearm-") || email.trim().is_empty() {
            return;
        }
        let again = self.ui.get_tonearm_code_sent();
        let Some(doing) = self.begin(if again { "tonearm-code-again" } else { "tonearm-code" }) else { return };
        self.ui.set_tonearm_note("".into());
        std::thread::spawn(move || {
            let result = account::request_code(&email);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(()) => {
                        app.ui.set_tonearm_code_sent(true);
                        app.ui.set_tonearm_note("Code sent. It works for 10 minutes.".into());
                    }
                    Err(message) => {
                        app.tonearm_code_waiting();
                        app.ui.set_tonearm_note(crate::plain(&message).into());
                    }
                }
            });
        });
    }

    /// Shows the box for a code sent before the app was closed, or whose
    /// answer was lost.
    fn tonearm_code_waiting(&self) {
        if let Some(email) = account::code_waiting() {
            self.ui.set_tonearm_code_sent(true);
            self.ui.set_setup_mail_text(email.into());
        }
    }

    /// Signs in with the emailed code.
    pub(crate) fn tonearm_sign_in(self: &Rc<Self>, email: String, code: String) {
        self.tonearm_join("tonearm-sign-in", move || account::sign_in(&email, &code, ""));
    }

    /// Joins with a pairing code another device made.
    pub(crate) fn tonearm_pair_claim(self: &Rc<Self>, code: String) {
        self.tonearm_join("tonearm-pair-join", move || account::pair_claim(&code, ""));
    }

    fn tonearm_join(
        self: &Rc<Self>,
        button: &str,
        work: impl FnOnce() -> Result<account::Account, String> + Send + 'static,
    ) {
        if self.working("tonearm-") {
            return;
        }
        let Some(doing) = self.begin(button) else { return };
        self.ui.set_tonearm_note("".into());
        std::thread::spawn(move || {
            let result = work();
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(_) => {
                        app.ui.set_tonearm_code_sent(false);
                        app.show_tonearm_account();
                        app.check_developer();
                        app.tonearm_refresh_devices();
                        app.sync_settings_soon();
                        app.connect_begin();
                        app.friends_begin();
                        app.assistants_follow();
                    }
                    Err(message) => app.ui.set_tonearm_note(crate::plain(&message).into()),
                }
            });
        });
    }

    /// Brings this computer's shared settings and pins in step with the
    /// account's, a moment from now so a change just made is on disk first.
    /// Does nothing signed out.
    pub(crate) fn sync_settings_soon(&self) {
        if account::current().is_none() {
            return;
        }
        let services = self.services.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            sync_account(&services);
        });
    }

    /// Syncs at start, then every few minutes while the app is open.
    /// Pins' covers are brought up to date after the first sync, on the same
    /// worker, so the two never write Quick access at once.
    pub(crate) fn start_settings_sync(self: &Rc<Self>) {
        let client = self.client.clone();
        let signed_in = account::current().is_some();
        let services = self.services.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            if signed_in {
                sync_account(&services);
            }
            if tonearm_core::quick_access::refresh(&client) {
                on_ui(|app| {
                    *app.quick_access.borrow_mut() = tonearm_core::quick_access::QuickAccess::load();
                    app.show_quick_access();
                    app.sync_settings_soon();
                });
            }
        });
        let weak = Rc::downgrade(self);
        self.settings_timer.start(TimerMode::Repeated, Duration::from_secs(300), move || {
            if let Some(app) = weak.upgrade().filter(|_| !account::resting()) {
                app.sync_settings_soon();
            }
        });
    }

    /// Shows what a sync changed: the settings it reached and the pins.
    fn show_synced(self: &Rc<Self>, keys: &[String]) {
        use tonearm_core::settings;
        for key in keys {
            match key.as_str() {
                "discord-status" | "discord-party-button" | "discord-plays" => {
                    let saved = tonearm_core::services::Settings::load();
                    {
                        let mut s = self.settings.borrow_mut();
                        s.discord_status = saved.discord_status;
                        s.discord_party_button = saved.discord_party_button;
                        s.discord_plays = saved.discord_plays;
                    }
                    self.apply_services("");
                }
                "stealth" => self.show_stealth(),
                tonearm_core::settings::ASSISTANTS => self.assistants_follow(),
                "crossfade" => {
                    self.crossfade.set(settings::crossfade());
                    self.ui.set_crossfade_choice(settings::crossfade_choice() as i32);
                    self.ui.set_crossfade_type_choice(settings::crossfade_type() as i32);
                    self.forget_plan();
                }
                "crossfade-manual" => {
                    self.crossfade_manual.set(settings::crossfade_manual());
                    self.ui.set_crossfade_manual_choice(i32::from(settings::crossfade_manual()));
                }
                "crossfade-mode" => {
                    self.crossfade_automix.set(settings::crossfade_automix());
                    self.ui.set_crossfade_type_choice(settings::crossfade_type() as i32);
                    self.forget_plan();
                }
                "levelling" => {
                    self.levelling.set(settings::levelling());
                    self.ui.set_levelling_choice(settings::levelling());
                    let generation = self.player.borrow().generation;
                    self.apply_gain(generation);
                }
                "translate" => {
                    self.translate.set(settings::translate());
                    self.ui.set_translate_choice(settings::translate() as i32);
                    self.translate_lyrics();
                }
                key if settings::CAST_KEYS.contains(&key) => {
                    self.show_cast_parts();
                    self.cast_parts_changed();
                }
                key if settings::DEV_STATUS.iter().any(|(k, ..)| *k == key) => self.show_dev_status(),
                season::KEY => self.show_season(),
                "video-lyrics" => {
                    self.ui.set_video_lyrics(settings::video_lyrics());
                }
                "cover-pulse" => {
                    self.ui.set_cover_pulse(settings::cover_pulse());
                }
                settings::MOVING_PAGES => self.show_moving_pages(settings::moving_pages()),
                "music-videos" => {
                    self.ui.set_videos_choice(settings::videos());
                    self.restart_canvas();
                }
                "cover-choices" => {
                    let order = settings::cover_order();
                    if order != *self.cover_order.borrow() {
                        self.set_cover_order(order);
                    }
                }
                _ => {}
            }
        }
        if keys.iter().any(|k| k.starts_with("pin/") || k == "quick-access-layout") {
            *self.quick_access.borrow_mut() = tonearm_core::quick_access::QuickAccess::load();
            self.show_quick_access();
        }
        // Transitions and mix mode made on another device: the playlist on
        // screen shows them, and the next mix is planned again.
        let mix = keys.iter().any(|k| k.starts_with("mix/"));
        let transitions = keys.iter().any(|k| k.starts_with("transition/"));
        if mix {
            *self.mixed_playlists.borrow_mut() = tonearm_core::dj::mixed_playlists();
            let mut header = self.ui.get_header();
            let playlist = header.can_mix;
            self.show_mix_header(&mut header, playlist);
            self.ui.set_header(header);
        }
        if mix || transitions {
            self.forget_plan();
            self.refresh_mix_rows();
        }
    }

    /// Makes a pairing code for another device. It is shown until it runs out.
    pub(crate) fn tonearm_pair_start(self: &Rc<Self>) {
        let Some(doing) = self.begin("tonearm-pair-code") else { return };
        std::thread::spawn(move || {
            let result = account::pair_start();
            drop(doing);
            on_ui(move |app| match result {
                Ok(made) => {
                    let generation = app.tonearm_pair.get() + 1;
                    app.tonearm_pair.set(generation);
                    if let Some(image) = qr_image(&made.code) {
                        app.ui.set_tonearm_pair_qr(image);
                    }
                    app.ui.set_tonearm_pair_code(made.code.into());
                    app.ui.set_tonearm_pair_note(
                        format!(
                            "Enter this on the other device within {} minutes. It works once.",
                            made.expires_in / 60
                        )
                        .into(),
                    );
                    let weak = Rc::downgrade(app);
                    Timer::single_shot(Duration::from_secs(made.expires_in as u64), move || {
                        if let Some(app) = weak.upgrade() {
                            if app.tonearm_pair.get() == generation {
                                app.ui.set_tonearm_pair_code("".into());
                            }
                        }
                    });
                }
                Err(message) => app.ui.set_tonearm_note(crate::plain(&message).into()),
            });
        });
    }

    pub(crate) fn tonearm_sign_out(self: &Rc<Self>) {
        let Some(doing) = self.begin("tonearm-sign-out") else { return };
        let services = self.services.clone();
        std::thread::spawn(move || {
            // A status this computer set through the account would stay on
            // Discord until it expires: clear it while still signed in.
            if tonearm_core::discord_link::linked() {
                services.stop_and_wait(Duration::from_secs(3));
            }
            // Signed out, the AI assistants switch is this computer's own,
            // kept as the account's was.
            let assistants = tonearm_core::settings::assistants_on();
            account::sign_out();
            tonearm_core::settings::set_assistants_on(assistants);
            services.send(services::Event::DiscordLinkChanged);
            on_ui(move |app| {
                drop(doing);
                app.assistants_follow();
                app.show_services();
                app.ui.set_tonearm_note("".into());
                app.show_tonearm_account();
                app.check_developer();
                app.connect_end();
                app.party_signed_out();
                app.friends_clear();
                app.show_youtube_note();
            });
        });
    }

    /// Signs the device at `index` in the list out of the account.
    pub(crate) fn tonearm_remove_device(self: &Rc<Self>, index: usize) {
        let Some(id) = self.tonearm_devices.borrow().get(index).cloned() else { return };
        let Some(doing) = self.begin(format!("tonearm-device/{id}")) else { return };
        std::thread::spawn(move || {
            let result = account::remove_device(&id);
            on_ui(move |app| {
                if let Err(message) = result {
                    app.ui.set_tonearm_note(crate::plain(&message).into());
                }
                app.tonearm_refresh_devices_for(Some(doing));
            });
        });
    }
}
