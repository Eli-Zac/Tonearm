//! Settings, as the desktop's settings pages have them: the YouTube Music
//! account, Last.fm and Spotify, crossfade and levelling, the Now Playing
//! cover and lyrics translation, and the song cache and history. Read and
//! saved through the core's `settings`, `services` and `offline`, the same
//! way the desktop does.

use crate::{Tonearm, TonearmError};
use std::sync::atomic::Ordering;
use tonearm_core::settings as core;
use tonearm_core::{history, innertube, offline, season, services, suggest};

/// A dropdown: what it offers, and which is picked.
#[derive(uniffi::Record)]
pub struct Choices {
    pub names: Vec<String>,
    pub selected: u32,
}

/// A music video's picture to play: the link, and the user agent it must be
/// fetched with.
#[derive(uniffi::Record)]
pub struct VideoStream {
    pub url: String,
    pub user_agent: String,
}

/// Background style as last read or set: 0 not read yet, 1 Flowing, 2 Mesh.
/// Asked for every frame of the background, so it is kept here rather than
/// read from disk each time.
static MESH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether Now Playing's background moves as a mesh.
pub fn mesh_backdrop() -> bool {
    let known = MESH.load(Ordering::Relaxed);
    if known != 0 {
        return known == 2;
    }
    let mesh = tonearm_core::store::load_switch("backdrop-style", false);
    MESH.store(if mesh { 2 } else { 1 }, Ordering::Relaxed);
    mesh
}

pub(crate) fn choices(names: &[&str], selected: usize) -> Choices {
    Choices {
        names: names.iter().map(|n| n.to_string()).collect(),
        selected: selected.min(names.len().saturating_sub(1)) as u32,
    }
}

/// The signed-in YouTube Music account.
#[derive(uniffi::Record, Clone)]
pub struct Account {
    pub name: String,
    /// Its @handle. Empty when it has none.
    pub handle: String,
    /// A link to its picture. Empty when it has none.
    pub photo: String,
}

/// Where Last.fm and Spotify stand, for Connections.
#[derive(uniffi::Record)]
pub struct Connections {
    /// Empty while Last.fm is not linked.
    pub lastfm_user: String,
    /// This build has Last.fm keys of its own, so none need entering.
    pub lastfm_builtin: bool,
    pub lastfm_key: String,
    pub lastfm_secret: String,
    /// Waiting for the user to approve Tonearm on Last.fm.
    pub lastfm_waiting: bool,
    /// Liking a song loves it on Last.fm. Off unless turned on.
    pub lastfm_love: bool,
    /// The sp_dc cookie of a Spotify web sign in is set.
    pub canvas_linked: bool,
    /// Discord shows what is playing.
    pub discord_on: bool,
    /// This build has a Discord application of its own.
    pub discord_builtin: bool,
    /// What Discord shows after "Listening to": 0 the artist, 1 the song, 2 Tonearm.
    pub discord_status: u32,
    /// A Listen along button on the status while this phone hosts a Party.
    pub discord_party_button: bool,
    /// The Last.fm play count in Discord's cover hover text.
    pub discord_plays: bool,
    /// The Tonearm account has Discord linked: the status shows from any
    /// device, without the Discord app (as last heard; see `discord_link_refresh`).
    pub discord_account_linked: bool,
    /// The Discord account's name, while linked through the account.
    pub discord_account_name: String,
    /// This phone is signed in to the Tonearm account, so Discord can be
    /// linked there.
    pub tonearm_signed_in: bool,
}

/// The song cache sizes Settings offers, as the desktop's dropdown.
const CACHE_NAMES: [&str; 5] = ["Off", "512 MB", "1 GB", "2 GB", "5 GB"];

#[uniffi::export]
impl Tonearm {
    // ------------------------------------------------------------- account

    /// The account signed in, as YouTube Music names it. Asks once, then
    /// remembers until the sign in changes. None signed out. Blocks.
    pub fn account(&self) -> Option<Account> {
        if !self.client.signed_in() {
            return None;
        }
        if let Some(known) = self.account.lock().unwrap().clone() {
            return Some(known);
        }
        let found = self.client.account().ok().flatten()?;
        if tonearm_core::youtube_account::arrived(&found) {
            crate::account::want_sync();
        }
        let account = Account { name: found.name, handle: found.handle, photo: found.photo };
        *self.account.lock().unwrap() = Some(account.clone());
        Some(account)
    }

    /// You, as the app shows you: the Tonearm profile, else the YouTube Music
    /// account, so changing Google accounts doesn't change you. None signed
    /// out of both. Blocks.
    pub fn you(&self) -> Option<Account> {
        match tonearm_core::friends::you() {
            Some(profile) => Some(Account {
                name: profile.display_name,
                handle: format!("@{}", profile.username),
                photo: profile.picture.unwrap_or_default(),
            }),
            None => self.account(),
        }
    }

    /// Whether a cookie (a whole `Cookie:` header, or a web view's cookie
    /// string for music.youtube.com) is a signed-in one: it has SAPISID.
    pub fn is_sign_in_cookie(&self, cookie: String) -> bool {
        innertube::normalize_cookie(&cookie).is_some()
    }

    // ------------------------------------------------------------ playback

    pub fn crossfade_choices(&self) -> Choices {
        choices(&core::CROSSFADE_NAMES, core::crossfade_choice())
    }

    pub fn set_crossfade(&self, choice: u32) {
        let seconds = core::set_crossfade_choice(choice as i32);
        self.crossfade.store(seconds, Ordering::SeqCst);
        self.forget_fade();
        self.analyze_when_needed();
    }

    /// The one Crossfade choice: Off, Basic or Automix (`CROSSFADE_TYPE_NAMES`).
    pub fn crossfade_type_choices(&self) -> Choices {
        choices(&core::CROSSFADE_TYPE_NAMES, core::crossfade_type())
    }

    pub fn set_crossfade_type(&self, choice: u32) {
        let seconds = core::set_crossfade_type(choice as usize);
        self.crossfade.store(seconds, Ordering::SeqCst);
        self.crossfade_automix.store(core::crossfade_automix(), Ordering::SeqCst);
        self.forget_fade();
        self.analyze_when_needed();
    }

    /// Whether a song changed by hand (skip, previous, another picked to
    /// play) crossfades with the length above, rather than cutting.
    pub fn crossfade_manual(&self) -> bool {
        self.crossfade_manual.load(Ordering::SeqCst)
    }

    pub fn set_crossfade_manual(&self, on: bool) {
        core::set_crossfade_manual(on);
        self.crossfade_manual.store(on, Ordering::SeqCst);
    }

    pub fn levelling_choices(&self) -> Choices {
        choices(&core::LEVELLING_NAMES, self.levelling.load(Ordering::SeqCst) as usize)
    }

    pub fn set_levelling(&self, choice: u32) {
        let choice = core::set_levelling(choice as i32);
        self.levelling.store(choice, Ordering::SeqCst);
        // The song playing takes the new level at once.
        self.gained.store(0, Ordering::SeqCst);
    }

    /// Music videos in the cover's place: Off, Wi-Fi only, Always. Shared
    /// with the computer through settings sync.
    pub fn music_videos_choices(&self) -> Choices {
        choices(&core::VIDEOS_NAMES, core::videos() as usize)
    }

    pub fn set_music_videos(&self, choice: u32) {
        core::set_videos(choice as i32);
    }

    /// Whether the playing song's music video should show now, on a
    /// connection that is `metered` (mobile data) or not.
    pub fn music_videos_now(&self, metered: bool) -> bool {
        core::videos_now(core::videos(), metered)
    }

    /// Playback quality on Wi-Fi, or with `mobile` on mobile data: Low,
    /// Normal, High, Always high. Kept on this phone only.
    pub fn quality_choices(&self, mobile: bool) -> Choices {
        choices(&core::QUALITY_NAMES, core::quality(mobile) as usize)
    }

    pub fn set_quality(&self, mobile: bool, choice: u32) {
        core::set_quality(mobile, choice as i32);
    }

    /// Download quality: Low, Normal, High. Kept on this phone only.
    pub fn download_quality_choices(&self) -> Choices {
        choices(&core::DOWNLOAD_QUALITY_NAMES, core::download_quality() as usize)
    }

    pub fn set_download_quality(&self, choice: u32) {
        core::set_download_quality(choice as i32);
    }

    /// Android's guess at how fast the connection is, in kbps (0 when it
    /// has none): High drops to Normal on a slow one.
    pub fn set_link_speed(&self, kbps: u32) {
        core::set_link_speed(kbps);
    }

    /// Android says whether the connection is metered (mobile data), so a
    /// music video that wouldn't show plays as its song.
    pub fn set_metered(&self, metered: bool) {
        tonearm_core::song_version::set_metered(metered);
        offline::connection_changed();
        // Only once the connection is known, so nothing that waits for Wi-Fi
        // ever comes over mobile data.
        let metered = tonearm_core::song_version::metered;
        offline::begin(self.resolver.clone(), innertube::agent(std::time::Duration::from_secs(20)), metered);
        offline::lists::begin(&self.client, metered);
        tonearm_core::lyrics_saved::begin(&self.client, metered);
        tonearm_core::explicit::begin(|id, explicit| {
            if let Some(marks) = &*crate::EXPLICIT.lock().unwrap() {
                marks.found(id.into(), explicit);
            }
        });
    }

    /// `marks` hears of each song found to be explicit, or not, after it was
    /// shown.
    pub fn hear_explicit(&self, marks: std::sync::Arc<dyn crate::ExplicitFound>) {
        *crate::EXPLICIT.lock().unwrap() = Some(marks);
    }

    /// The user says whether a song is explicit. What to tell them.
    pub fn mark_explicit(&self, video_id: String, title: String, explicit: bool) -> String {
        tonearm_core::explicit::set(&video_id, explicit);
        tonearm_core::explicit::set_words(&title, explicit)
    }

    /// A music video's picture alone (no sound), to show in step with the
    /// song: its link and the user agent to fetch it with. None for a song
    /// with no music video, or none to be had. Blocks on the network.
    pub fn music_video(&self, video_id: String) -> Option<VideoStream> {
        // Only a music video's own entry: a song's video is its cover,
        // still, in the video's shape.
        self.now_playing().filter(|s| s.video_id == video_id && (s.is_video || self.connect_remote_video()))?;
        self.video_stream(&video_id, tonearm_core::resolver::VIDEO_HEIGHT)
    }

    /// The playing music video's picture up to 1080 lines, for fullscreen.
    /// None when no music video plays. Blocks on the network.
    pub fn music_video_full(&self) -> Option<VideoStream> {
        let song = self.now_playing().filter(|s| s.is_video || self.connect_remote_video())?;
        self.video_stream(&song.video_id, tonearm_core::resolver::FULLSCREEN_HEIGHT)
    }
}

impl Tonearm {
    fn video_stream(&self, video_id: &str, max_height: u32) -> Option<VideoStream> {
        let stream = self.resolver.resolve_video_up_to(video_id, max_height).ok()?;
        let user_agent = stream
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("user-agent"))
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        Some(VideoStream { url: stream.url, user_agent })
    }
}

#[uniffi::export]
impl Tonearm {
    // ---------------------------------------------------------- cast screen

    /// Whether a part of the cast screen shows: 0 lyrics, 1 album cover,
    /// 2 song titles, 3 up next.
    pub fn cast_part(&self, part: u32) -> bool {
        core::CAST_KEYS.get(part as usize).is_none_or(|key| core::cast_part(key))
    }

    /// Switches a part of the cast screen, on the TV too if casting.
    pub fn set_cast_part(&self, part: u32, on: bool) {
        if let Some(key) = core::CAST_KEYS.get(part as usize) {
            core::set_cast_part(key, on);
            self.cast_parts_changed();
        }
    }

    // ------------------------------------------------------- customization

    /// How Now Playing's background moves: Flowing or Mesh. This phone's
    /// own, as each computer's is, under the desktop's name for it.
    pub fn backdrop_style_choices(&self) -> Choices {
        choices(&["Flowing", "Mesh"], usize::from(mesh_backdrop()))
    }

    pub fn set_backdrop_style(&self, choice: u32) {
        let mesh = choice == 1;
        MESH.store(if mesh { 2 } else { 1 }, Ordering::Relaxed);
        tonearm_core::store::save_switch("backdrop-style", mesh);
    }

    /// What Now Playing shows for the cover: the desktop's choice for
    /// expanded Now playing, which a phone's Now Playing is.
    pub fn cover_choices(&self) -> Choices {
        choices(&core::WIDE_NAMES, core::cover_choices().1 as usize)
    }

    pub fn set_cover(&self, choice: u32) {
        let (panel, _) = core::cover_choices();
        core::save_cover_choices((panel, (choice as i32).clamp(0, 1)));
    }

    /// Whether Now Playing shows the album's moving cover when it has one.
    pub fn animated_covers(&self) -> bool {
        core::cover_choices().1 == core::WIDE_ANIMATED
    }

    pub fn translate_choices(&self) -> Choices {
        choices(&core::TRANSLATE_NAMES, core::translate())
    }

    pub fn set_translate(&self, choice: u32) {
        core::set_translate(choice as i32);
    }

    /// Whether a fullscreen music video shows the line being sung along its
    /// foot. Synced with the account, as on the desktop.
    pub fn video_lyrics(&self) -> bool {
        core::video_lyrics()
    }

    pub fn set_video_lyrics(&self, on: bool) {
        core::set_video_lyrics(on);
    }

    /// Whether Tonearm dresses up for holidays by itself. Synced with the
    /// account, as on the desktop.
    pub fn holiday_themes(&self) -> bool {
        season::themes()
    }

    pub fn set_holiday_themes(&self, on: bool) {
        season::set_themes(on);
    }

    /// Whether to be dressed for Christmas now.
    pub fn christmas(&self) -> bool {
        season::christmas()
    }

    /// Whether the full screen cover pulses with the bass. Synced with the
    /// account, as on the desktop.
    pub fn cover_pulse(&self) -> bool {
        core::cover_pulse()
    }

    pub fn set_cover_pulse(&self, on: bool) {
        core::set_cover_pulse(on);
    }

    // ------------------------------------------------- storage and history

    pub fn cache_choices(&self) -> Choices {
        choices(&CACHE_NAMES, offline::cache_choice())
    }

    /// The choice turning the cache on brings back.
    pub fn cache_last(&self) -> u32 {
        offline::cache_last_choice() as u32
    }

    pub fn set_cache(&self, choice: u32) {
        offline::set_cache_limit_mb(offline::choice_mb(choice as i32));
    }

    /// The storage line, as the desktop's: "Cache 120 MB of 1 GB •
    /// Downloads 0 MB".
    pub fn storage_note(&self) -> String {
        offline::storage_note()
    }

    pub fn clear_cache(&self) {
        offline::clear_cache();
    }

    pub fn clear_history_title(&self) -> String {
        tonearm_core::listening::CLEAR_TITLE.into()
    }

    pub fn clear_history_about(&self) -> String {
        tonearm_core::listening::clear_about()
    }

    /// Forgets what was played and opened, and the recent searches, as the
    /// desktop's Clear does.
    pub fn clear_history(&self) {
        self.taste.lock().unwrap().clear();
        history::History::delete_file();
        tonearm_core::listening::clear();
        *self.recent.lock().unwrap() = Some(Vec::new());
        suggest::save_recent("");
    }

    // --------------------------------------------------------- connections

    /// The account's AI assistants switch (docs/assistants-cloud.md): with
    /// no Windows computer online, assistants use this phone's basic controls.
    pub fn assistants_on(&self) -> bool {
        tonearm_core::settings::assistants_on()
    }

    /// Then Kotlin syncs settings, so the account takes it up.
    pub fn set_assistants_on(&self, on: bool) {
        tonearm_core::settings::set_assistants_on(on);
    }

    pub fn connections(&self) -> Connections {
        let s = self.service_settings.lock().unwrap();
        let link = tonearm_core::discord_link::cached();
        Connections {
            discord_account_linked: link.linked,
            discord_account_name: link.username,
            tonearm_signed_in: tonearm_core::account::current().is_some(),
            lastfm_user: s.lastfm_user.clone(),
            lastfm_builtin: !services::LASTFM_KEY.is_empty() && !services::LASTFM_SECRET.is_empty(),
            lastfm_key: s.lastfm_key.clone(),
            lastfm_secret: s.lastfm_secret.clone(),
            lastfm_waiting: !self.lastfm_token.lock().unwrap().is_empty(),
            lastfm_love: s.lastfm_love == "1",
            canvas_linked: !s.spotify_cookie.is_empty(),
            discord_on: !s.discord_id().is_empty(),
            discord_builtin: !services::DISCORD_APP.is_empty(),
            discord_status: match s.discord_status.as_str() {
                "song" => 1,
                "app" => 2,
                _ => 0,
            },
            discord_party_button: s.discord_party_button == "1",
            discord_plays: s.discord_plays == "1",
        }
    }

    /// Starts linking Discord to the Tonearm account: the Discord page to
    /// open in a browser. Then poll `discord_link_refresh`. Blocks.
    pub fn discord_link_begin(&self) -> Result<String, TonearmError> {
        Ok(tonearm_core::discord_link::begin()?)
    }

    /// Asks the account server whether Discord is linked, and switches how
    /// the status is shown if that changed. Blocks.
    pub fn discord_link_refresh(&self) -> Result<bool, TonearmError> {
        let before = tonearm_core::discord_link::linked();
        let link = tonearm_core::discord_link::refresh()?;
        if link.linked != before {
            self.services.send(services::Event::DiscordLinkChanged);
        }
        Ok(link.linked)
    }

    /// Unlinks Discord from the Tonearm account, for every device. Blocks.
    pub fn discord_unlink(&self) -> Result<(), TonearmError> {
        tonearm_core::discord_link::unlink()?;
        self.services.send(services::Event::DiscordLinkChanged);
        Ok(())
    }

    /// Turns Discord on or off. `app` is the user's own application ID, for
    /// a build without one of its own, and is ignored when turning off.
    pub fn discord_toggle(&self, app: String) -> Result<(), TonearmError> {
        {
            let mut s = self.service_settings.lock().unwrap();
            if s.discord_id().is_empty() {
                let app = app.trim().to_string();
                if services::DISCORD_APP.is_empty() && app.parse::<u64>().is_err() {
                    return Err("Enter your Discord application ID first.".to_string().into());
                }
                s.discord_on = "1".into();
                s.discord_app = if services::DISCORD_APP.is_empty() { app } else { String::new() };
            } else {
                s.discord_on.clear();
                s.discord_app.clear();
            }
        }
        self.apply_services();
        Ok(())
    }

    /// Clears what Discord shows, for when playback is being shut down: the
    /// status would otherwise stay on the last song. Waits for the clear to
    /// reach the Discord app, or the account server when Discord is linked
    /// there, before the process can end (at most two seconds, as this runs
    /// on the main thread).
    pub fn end_presence(&self) {
        *self.presence.lock().unwrap() = (None, std::time::Instant::now());
        if tonearm_core::discord_link::linked() {
            self.services.stop_and_wait(std::time::Duration::from_secs(2));
        } else {
            self.services.send(services::Event::Stopped);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }

    /// Picks what Discord shows after "Listening to": 0 the artist, 1 the
    /// song, 2 Tonearm.
    pub fn set_discord_status(&self, choice: u32) {
        self.service_settings.lock().unwrap().discord_status = match choice {
            1 => "song",
            2 => "app",
            _ => "artist",
        }
        .to_string();
        self.apply_services();
    }

    /// Turns the Listen along button for a hosted Party on or off.
    pub fn set_discord_party_button(&self, on: bool) {
        self.service_settings.lock().unwrap().discord_party_button = if on { "1" } else { "" }.to_string();
        self.apply_services();
    }

    /// Turns the Last.fm play count in Discord's cover hover text on or off.
    pub fn set_discord_plays(&self, on: bool) {
        self.service_settings.lock().unwrap().discord_plays = if on { "1" } else { "" }.to_string();
        self.apply_services();
    }

    /// Turns loving liked songs on Last.fm on or off, on this phone only
    /// (with its Last.fm sign in).
    pub fn set_lastfm_love(&self, on: bool) {
        self.service_settings.lock().unwrap().lastfm_love = if on { "1" } else { "" }.to_string();
        self.apply_services();
    }

    /// Starts linking Last.fm: gives the page to open, where the user
    /// approves Tonearm. `lastfm_finish` then asks whether they have.
    /// `key` and `secret` are the user's own, for a build without its own.
    pub fn lastfm_begin(&self, key: String, secret: String) -> Result<String, TonearmError> {
        let (key, secret) = {
            let mut s = self.service_settings.lock().unwrap();
            let (key, secret) = (key.trim().to_string(), secret.trim().to_string());
            if key != s.lastfm_key || secret != s.lastfm_secret {
                // New keys cannot reuse the old sign in.
                s.lastfm_session.clear();
                s.lastfm_user.clear();
            }
            s.lastfm_key = key;
            s.lastfm_secret = secret;
            let (key, secret) = s.lastfm_keys();
            (key.to_string(), secret.to_string())
        };
        if key.is_empty() || secret.is_empty() {
            return Err("Enter your Last.fm API key and shared secret first.".to_string().into());
        }
        let (token, url) = services::lastfm_begin(&key, &secret)?;
        *self.lastfm_token.lock().unwrap() = token;
        Ok(url)
    }

    /// Whether the user has approved Tonearm on Last.fm yet: the name it
    /// linked as, or None while it waits. Blocks.
    pub fn lastfm_finish(&self) -> Option<String> {
        let token = self.lastfm_token.lock().unwrap().clone();
        if token.is_empty() {
            return None;
        }
        let (key, secret) = {
            let s = self.service_settings.lock().unwrap();
            let (key, secret) = s.lastfm_keys();
            (key.to_string(), secret.to_string())
        };
        let (session, user) = services::lastfm_finish(&key, &secret, &token).ok()?;
        // A newer attempt took over, or it was given up on.
        if *self.lastfm_token.lock().unwrap() != token {
            return None;
        }
        self.lastfm_token.lock().unwrap().clear();
        {
            let mut s = self.service_settings.lock().unwrap();
            s.lastfm_session = session;
            s.lastfm_user = user.clone();
        }
        self.apply_services();
        Some(user)
    }

    /// Stops waiting for Last.fm, as when the user leaves without approving.
    pub fn lastfm_cancel(&self) {
        self.lastfm_token.lock().unwrap().clear();
    }

    pub fn lastfm_unlink(&self) {
        {
            let mut s = self.service_settings.lock().unwrap();
            s.lastfm_session.clear();
            s.lastfm_user.clear();
        }
        self.lastfm_token.lock().unwrap().clear();
        self.apply_services();
    }

    /// Takes the sp_dc cookie of a Spotify web sign in from a web view's
    /// cookies for open.spotify.com. False when they have none.
    pub fn spotify_sign_in(&self, cookies: String) -> bool {
        let found = cookies
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(name, _)| *name == "sp_dc")
            .map(|(_, value)| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let Some(cookie) = found else { return false };
        self.service_settings.lock().unwrap().spotify_cookie = cookie;
        self.apply_services();
        self.forget_spotify();
        true
    }

    /// Forgets the Spotify web sign in.
    pub fn canvas_unlink(&self) {
        self.service_settings.lock().unwrap().spotify_cookie.clear();
        self.forget_spotify();
        self.apply_services();
    }

    /// The setup screen's pages still due (docs/onboarding.md), as numbers:
    /// 0 Welcome, 1 the Tonearm account, 2 YouTube Music, 3 Spotify, 4 the
    /// mix choices, 5 done. Empty when the phone is ready.
    pub fn onboarding_steps(&self) -> Vec<u32> {
        use tonearm_core::onboarding::{steps, State};
        let state = State {
            account: tonearm_core::account::current().is_some(),
            youtube: self.signed_in(),
            spotify: !self.service_settings.lock().unwrap().spotify_cookie.is_empty(),
        };
        steps(state).into_iter().map(|step| ONBOARDING.iter().position(|s| *s == step).unwrap_or(0) as u32).collect()
    }

    /// The page Back goes to from `now`, if any. Going back to a sign
    /// in's page asks for it again.
    pub fn onboarding_back(&self, now: u32) -> Option<u32> {
        let before = self.onboarding_before(now)?;
        tonearm_core::onboarding::ask_again(ONBOARDING[before as usize]);
        Some(before)
    }

    /// The page Back would go to from `now`, going nowhere.
    pub fn onboarding_before(&self, now: u32) -> Option<u32> {
        let steps: Vec<_> = self.onboarding_steps().into_iter().map(|s| ONBOARDING[s as usize]).collect();
        let before = tonearm_core::onboarding::before(*ONBOARDING.get(now as usize)?, &steps)?;
        ONBOARDING.iter().position(|s| *s == before).map(|at| at as u32)
    }

    /// Continue without the sign in the page `now` asks for.
    pub fn onboarding_without(&self, now: u32) {
        if let Some(step) = ONBOARDING.get(now as usize) {
            tonearm_core::onboarding::go_without(*step);
        }
    }

    /// Notes Spotify (3) or the mix choices (4) as done.
    pub fn onboarding_finish(&self, step: u32) {
        if let Some(step) = ONBOARDING.get(step as usize) {
            tonearm_core::onboarding::finish(*step);
        }
    }

    pub fn spotify_linked(&self) -> bool {
        !self.service_settings.lock().unwrap().spotify_cookie.is_empty()
    }
}

/// The setup screen's pages, by the numbers the app knows them by.
const ONBOARDING: [tonearm_core::onboarding::Step; 6] = {
    use tonearm_core::onboarding::Step::*;
    [Welcome, Account, YouTube, Spotify, Setup, Finished]
};

impl Tonearm {
    /// Saves the services' settings and hands them to the services thread.
    /// The Discord settings changed on another device: taken up here, from
    /// what the sync saved.
    pub(crate) fn discord_settings_synced(&self) {
        let saved = services::Settings::load();
        {
            let mut s = self.service_settings.lock().unwrap();
            s.discord_status = saved.discord_status;
            s.discord_party_button = saved.discord_party_button;
            s.discord_plays = saved.discord_plays;
        }
        self.apply_services();
    }

    fn apply_services(&self) {
        let settings = self.service_settings.lock().unwrap().clone();
        if let Err(message) = settings.save() {
            eprintln!("tonearm: could not save the connections: {message}");
        }
        self.services.send(services::Event::Configure(settings));
    }
}
