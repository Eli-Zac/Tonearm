//! Discord Rich Presence and Last.fm scrobbling.
//!
//! One background thread owns both, so slow network or a stuck Discord
//! pipe never touches the UI. Events arrive in order over a channel.
//!
//! When Spotify credentials are set, we look each track up on Spotify first
//! and report Spotify's title, artist and album. YouTube Music titles are
//! messy ("Artist - Song (Official Video)"), and Spotify's names match what
//! most Last.fm libraries already hold.

use crate::outbox::{self, Owed};
use serde_json::{json, Value};
#[cfg(not(target_os = "android"))]
use std::io::{Read, Write};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Tonearm's own keys, baked in at build time from the environment or from
/// `keys.env`. A build without them has empty strings here, and Settings
/// then asks for the user's own keys.
pub const DISCORD_APP: &str = baked(option_env!("TONEARM_DISCORD_APP"));
pub const LASTFM_KEY: &str = baked(option_env!("TONEARM_LASTFM_KEY"));
pub const LASTFM_SECRET: &str = baked(option_env!("TONEARM_LASTFM_SECRET"));

const fn baked(value: Option<&'static str>) -> &'static str {
    match value {
        Some(value) => value,
        None => "",
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Settings {
    /// "1" when the user turned Discord on with Tonearm's own application.
    pub discord_on: String,
    /// The user's own application ID. Overrides Tonearm's.
    pub discord_app: String,
    /// What Discord shows after "Listening to" in the member list:
    /// "artist" (also when empty), "song" or "app".
    pub discord_status: String,
    /// "1" to show a Listen along button on the status while this device
    /// hosts a Party, opening the Party's join link.
    pub discord_party_button: String,
    /// "1" to add the user's Last.fm play count to the text shown on
    /// hovering the cover on Discord. Off unless turned on.
    pub discord_plays: String,
    pub lastfm_key: String,
    pub lastfm_secret: String,
    pub lastfm_session: String,
    pub lastfm_user: String,
    /// "1" to love a song on Last.fm when it is liked here, and unlove it
    /// when the like is taken back. Off unless turned on.
    pub lastfm_love: String,
    pub spotify_id: String,
    pub spotify_secret: String,
    /// The sp_dc cookie of a Spotify web sign in. Only Canvas uses it.
    pub spotify_cookie: String,
}

const FIELDS: [&str; 13] = [
    "discord_on",
    "discord_app",
    "discord_status",
    "discord_party_button",
    "discord_plays",
    "lastfm_key",
    "lastfm_secret",
    "lastfm_session",
    "lastfm_user",
    "lastfm_love",
    "spotify_id",
    "spotify_secret",
    "spotify_cookie",
];

impl Settings {
    /// The Discord application to report as. Empty when Discord is off.
    pub fn discord_id(&self) -> &str {
        if !self.discord_app.is_empty() {
            &self.discord_app
        } else if self.discord_on == "1" {
            DISCORD_APP
        } else {
            ""
        }
    }

    /// The Last.fm API key and shared secret. The user's own when both are
    /// set, otherwise Tonearm's.
    pub fn lastfm_keys(&self) -> (&str, &str) {
        if !self.lastfm_key.is_empty() && !self.lastfm_secret.is_empty() {
            (&self.lastfm_key, &self.lastfm_secret)
        } else {
            (LASTFM_KEY, LASTFM_SECRET)
        }
    }

    fn slots(&mut self) -> [&mut String; 13] {
        [
            &mut self.discord_on,
            &mut self.discord_app,
            &mut self.discord_status,
            &mut self.discord_party_button,
            &mut self.discord_plays,
            &mut self.lastfm_key,
            &mut self.lastfm_secret,
            &mut self.lastfm_session,
            &mut self.lastfm_user,
            &mut self.lastfm_love,
            &mut self.spotify_id,
            &mut self.spotify_secret,
            &mut self.spotify_cookie,
        ]
    }

    pub fn load() -> Self {
        let mut settings = Settings::default();
        let saved =
            crate::store::load("services").and_then(|s| serde_json::from_str::<Value>(&s).ok());
        if let Some(saved) = saved {
            for (name, slot) in FIELDS.iter().zip(settings.slots()) {
                *slot = saved
                    .get(*name)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
        }
        settings
    }

    pub fn save(&self) -> Result<(), String> {
        let mut copy = self.clone();
        let map: serde_json::Map<String, Value> = FIELDS
            .iter()
            .zip(copy.slots())
            .map(|(name, slot)| (name.to_string(), json!(slot.as_str())))
            .collect();
        crate::store::save("services", &Value::Object(map).to_string())
    }
}

/// What we know about the playing track before any lookup.
#[derive(Clone, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    /// The first credited artist, the one Last.fm is told of.
    pub lead_artist: String,
    /// Empty when YouTube Music did not name one.
    pub album: String,
    pub seconds: f32,
    pub art: String,
    /// Seconds into the song when it was reported as started, so Discord's
    /// clock starts where the player's is.
    pub position: f32,
}

pub enum Event {
    Configure(Settings),
    Started(Track),
    /// The track up next: its names and play count are looked up ahead.
    Next(Track),
    /// The album of the track named `title`, found after it started without
    /// one (`song_version::album_of`). Ignored when another track plays now
    /// or it already has an album.
    Album {
        title: String,
        album: String,
    },
    /// The track has played long enough to count.
    Scrobble,
    /// A song was liked (`on`) or its like taken back: loved or unloved on
    /// Last.fm when that is turned on. The playing track is named as it was
    /// reported; another song by the names given.
    Love {
        title: String,
        artist: String,
        on: bool,
    },
    Paused,
    Resumed {
        position: f32,
    },
    Stopped,
    /// The account's Discord link was made or removed (or this device signed
    /// in or out): show the status the new way.
    DiscordLinkChanged,
    /// Stealth mode went on or off: Discord shows or hides the song.
    StealthChanged,
    /// Answers once every event before it is done (`stop_and_wait`).
    Flush(Sender<()>),
    /// Sends the scrobbles waiting now rather than at the next try, then
    /// answers.
    SendWaiting(Sender<()>),
}

/// How often a status shown through the account is sent again while it
/// plays. Discord drops a headless session 20 minutes after it was last set.
const ACCOUNT_KEEP_ALIVE: Duration = Duration::from_secs(5 * 60);
/// How long to wait before sending again after the server didn't take it.
const ACCOUNT_RETRY: Duration = Duration::from_secs(30);
/// A change waits this long before it goes to the server, so skipping
/// through songs sends only the one landed on.
const ACCOUNT_SETTLE: Duration = Duration::from_secs(1);
/// The least time between two sends. Discord takes about five status
/// changes in 20 seconds; past that it drops them, at times answering as
/// if it took them, and the last song of a quick run of skips never
/// showed until the next pause or play.
const ACCOUNT_GAP: Duration = Duration::from_secs(4);

/// The names we report. From Spotify when we found a match.
#[derive(Clone)]
struct Meta {
    title: String,
    artist: String,
    /// The first credited artist, which is what gets scrobbled.
    lead: String,
    album: String,
    seconds: f32,
    art: String,
}

/// As YouTube Music names it, where Spotify doesn't.
impl From<Track> for Meta {
    fn from(track: Track) -> Meta {
        Meta {
            title: track.title,
            lead: if track.lead_artist.is_empty() { track.artist.clone() } else { track.lead_artist },
            artist: track.artist,
            album: track.album,
            seconds: track.seconds,
            art: track.art,
        }
    }
}

/// The services thread's inbox. Clones send to the same thread, so another
/// thread can wait on it (`stop_and_wait`) without holding the app.
#[derive(Clone)]
pub struct Services(Sender<Event>);

impl Services {
    pub fn start(settings: Settings) -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("services".into())
            .spawn(move || {
                let mut worker = Worker {
                    http: crate::innertube::agent(Duration::from_secs(8)),
                    settings,
                    discord: None,
                    showing: None,
                    current: None,
                    started: 0,
                    via_account: false,
                    account_sent: None,
                    account_retry: None,
                    account_due: None,
                    account_tried: None,
                    party_shown: None,
                    given_title: String::new(),
                    started_hidden: false,
                    plays: std::collections::HashMap::new(),
                    next: None,
                    named: None,
                    // Scrobbles owed from before are sent once running.
                    scrobbles_due: Some(Instant::now()),
                };
                // The Discord SDK on Android runs its callbacks when asked,
                // and a status shown through the account is kept alive.
                let tick = if cfg!(target_os = "android") { Duration::from_millis(250) } else { Duration::from_secs(1) };
                loop {
                    // Woken in time for a status waiting to go out.
                    let wait = worker
                        .account_due
                        .map_or(tick, |due| due.saturating_duration_since(Instant::now()).min(tick));
                    match rx.recv_timeout(wait) {
                        Ok(event) => worker.handle(event),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    worker.idle();
                }
            })
            .expect("cannot start the services thread");
        Services(tx)
    }

    pub fn send(&self, event: Event) {
        let _ = self.0.send(event);
    }

    /// Sends the plays waiting for Last.fm and YouTube Music now, rather
    /// than at the next try. Blocks until both have gone or failed. The
    /// songs YouTube Music took.
    pub fn send_waiting(&self, client: &crate::innertube::Client) -> Vec<String> {
        let (done, finished) = std::sync::mpsc::channel();
        self.send(Event::SendWaiting(done));
        let sent = outbox::send_plays(client);
        let _ = finished.recv_timeout(Duration::from_secs(30));
        sent
    }

    /// Clears the status and waits, up to `wait`, until that is done: for an
    /// app shutting down. A status set through the account would otherwise
    /// stay on Discord until it expires; a Discord app clears it itself.
    pub fn stop_and_wait(&self, wait: Duration) {
        let (done, finished) = channel();
        self.send(Event::Stopped);
        self.send(Event::Flush(done));
        let _ = finished.recv_timeout(wait);
    }
}

struct Worker {
    http: ureq::Agent,
    settings: Settings,
    discord: Option<Discord>,
    /// When the track on Discord started, in Unix seconds. None while
    /// Discord shows nothing.
    showing: Option<u64>,
    current: Option<Meta>,
    started: u64,
    /// The status goes through the account (`discord_link`), not a Discord
    /// app on this device.
    via_account: bool,
    /// When the server last took this device's status.
    account_sent: Option<Instant>,
    /// When to try the server again after it didn't take the status.
    account_retry: Option<Instant>,
    /// When the status waiting to go to the server is sent (the newest,
    /// built then), or None when nothing waits.
    account_due: Option<Instant>,
    /// When a status last went to the server, taken or not.
    account_tried: Option<Instant>,
    /// The Listen along link the status last carried, to send it again
    /// when a Party starts or ends.
    party_shown: Option<String>,
    /// The title the playing track was started with, before any Spotify
    /// lookup renamed it: the name the app asks for its play count by.
    given_title: String,
    /// The playing track started while stealth mode hid Last.fm: it is
    /// never scrobbled, even if stealth mode ends before it counts.
    started_hidden: bool,
    /// The user's Last.fm play counts looked up lately, by lowercased artist
    /// and title, with when, so a song played again doesn't ask again.
    plays: std::collections::HashMap<(String, String), (u32, Instant)>,
    /// The track up next, and when to look it up.
    next: Option<(Track, Instant)>,
    /// The last one looked up, and its names from Spotify if it has it.
    named: Option<(Track, Option<Meta>)>,
    /// When to send the scrobbles owed (`outbox`) again, after Last.fm
    /// couldn't be reached; None while none wait on it.
    scrobbles_due: Option<Instant>,
}

/// How long after Last.fm couldn't be reached the scrobbles owed are sent
/// again.
const SCROBBLES_RETRY: Duration = Duration::from_secs(60);

/// The most scrobbles Last.fm takes in one call.
const SCROBBLE_BATCH: usize = 50;

/// Last.fm's error for a session it no longer knows: the scrobbles wait for
/// the user to sign in again rather than being let go.
const LASTFM_INVALID_SESSION: u64 = 9;

/// The playing track's Last.fm play count for the signed in user: the
/// title as the app started it, and the count. None until looked up.
static PLAYS: std::sync::Mutex<Option<(String, u32)>> = std::sync::Mutex::new(None);

/// The track up next is looked up once it has been so for this long, so
/// skipping through songs doesn't hold up what the one landed on reports.
const NEXT_SETTLE: Duration = Duration::from_secs(2);

/// How long a play count looked up is kept before asking Last.fm again.
const PLAYS_KEPT: Duration = Duration::from_secs(60 * 60);

/// How many times the signed in Last.fm user has played the song titled
/// `title`, if it is the one playing and Last.fm has said. Scrobbles made
/// while it plays are counted in.
pub fn lastfm_plays(title: &str) -> Option<u32> {
    PLAYS.lock().unwrap().as_ref().filter(|(t, _)| t == title).map(|(_, n)| *n)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Worker {
    fn handle(&mut self, event: Event) {
        match event {
            Event::Configure(settings) => {
                let discord_changed = settings.discord_id() != self.settings.discord_id();
                let status_changed = settings.discord_status != self.settings.discord_status
                    || settings.discord_party_button != self.settings.discord_party_button
                    || settings.discord_plays != self.settings.discord_plays;
                if discord_changed {
                    // Closing the pipe also clears the status on Discord.
                    self.discord = None;
                }
                // Another Last.fm user (or none): their counts, not these.
                if settings.lastfm_user != self.settings.lastfm_user {
                    self.plays.clear();
                    *PLAYS.lock().unwrap() = None;
                }
                self.settings = settings;
                if (discord_changed || status_changed) && self.showing.is_some() {
                    self.presence(self.showing);
                }
            }
            Event::Started(track) => {
                // Taken before the lookups below, which can take a while.
                let begun = unix_now();
                let position = track.position;
                *PLAYS.lock().unwrap() = None;
                self.given_title = track.title.clone();
                let ahead = self.named.take().filter(|(named, _)| named.title == track.title && named.artist == track.artist);
                let named = ahead.and_then(|(_, meta)| meta).or_else(|| self.spotify(&track));
                let meta = named.unwrap_or_else(|| track.into());
                self.started = begun;
                self.started_hidden = crate::stealth::hidden().lastfm;
                self.current = Some(meta.clone());
                let known = self.known_plays(&meta);
                if let Some(count) = known {
                    *PLAYS.lock().unwrap() = Some((self.given_title.clone(), count));
                }
                self.lastfm("track.updateNowPlaying", &meta);
                self.presence(Some(begun.saturating_sub(position.round() as u64)));
                // After the status, which shouldn't wait on it.
                if known.is_none() {
                    self.look_up_plays(&meta);
                }
            }
            Event::Next(track) => {
                let same = |known: &Track| known.title == track.title && known.artist == track.artist;
                let looked_up = self.named.as_ref().is_some_and(|(named, _)| same(named));
                if !looked_up && !self.next.as_ref().is_some_and(|(next, _)| same(next)) {
                    self.next = Some((track, Instant::now() + NEXT_SETTLE));
                }
            }
            Event::Album { title, album } => {
                let Some(meta) = self.current.as_mut() else { return };
                if meta.title != title || !meta.album.is_empty() || album.is_empty() {
                    return;
                }
                meta.album = album;
                let meta = meta.clone();
                self.lastfm("track.updateNowPlaying", &meta);
                // Shown again as it is: playing from where it started, or
                // paused.
                self.presence(self.showing);
            }
            Event::Scrobble if self.started_hidden || crate::stealth::hidden().lastfm => {}
            Event::Scrobble => {
                let Some(meta) = self.current.clone() else { return };
                if !self.lastfm_signed_in() {
                    return;
                }
                // Every scrobble goes by way of the outbox, so one made
                // offline goes later with the time it was played.
                let owed = Owed::Scrobble {
                    artist: meta.lead.clone(),
                    track: meta.title.clone(),
                    album: meta.album.clone(),
                    duration: meta.seconds as u32,
                    at: self.started,
                };
                outbox::add(owed.clone());
                if self.send_scrobbles().contains(&owed) {
                    self.count_play(&meta);
                }
            }
            Event::Love { title, artist, on } => {
                if self.settings.lastfm_love != "1" {
                    return;
                }
                // The playing track by the names it was scrobbled with.
                let meta = match &self.current {
                    Some(meta) if title == self.given_title => meta.clone(),
                    _ => Meta { title, lead: artist.clone(), artist, album: String::new(), seconds: 0.0, art: String::new() },
                };
                let method = if on { "track.love" } else { "track.unlove" };
                self.lastfm(method, &Meta { album: String::new(), seconds: 0.0, ..meta });
            }
            Event::Paused => self.presence(None),
            Event::Resumed { position } => {
                self.presence(Some(unix_now().saturating_sub(position.round() as u64)));
            }
            Event::Stopped => {
                self.current = None;
                self.presence(None);
            }
            Event::DiscordLinkChanged | Event::StealthChanged => self.presence(self.showing),
            Event::SendWaiting(done) => {
                self.send_scrobbles();
                let _ = done.send(());
            }
            Event::Flush(done) => {
                // Quitting: what waits goes now (clearing the status), not
                // after the gap.
                if self.via_account && self.account_due.is_some() {
                    self.send_to_account();
                }
                let _ = done.send(());
            }
        }
    }

    // ------------------------------------------------------------ Spotify

    /// The song as Spotify names it (title, every artist, album, cover),
    /// for Discord and Last.fm, found with the Spotify sign in. None when
    /// not signed in to Spotify or no result is this song: the YouTube
    /// Music names are used then.
    fn spotify(&mut self, track: &Track) -> Option<Meta> {
        let cookie = self.settings.spotify_cookie.clone();
        if cookie.is_empty() {
            return None;
        }
        let token = crate::spotify_token::web_token(&self.http, &cookie).ok()?;
        let words = format!("{} {}", clean_title(&track.title, &track.artist), track.artist);
        let found = crate::spotify::search_tracks(&self.http, &token, &words, 5).ok()?;
        pick(&found, track)
    }

    // ------------------------------------------------------------ Last.fm

    fn lastfm_signed_in(&self) -> bool {
        !self.settings.lastfm_keys().0.is_empty() && !self.settings.lastfm_session.is_empty()
    }

    /// Sends a signed call about `meta` for the signed in user: what is
    /// playing, or a like. What doesn't go is let go.
    fn lastfm(&self, method: &str, meta: &Meta) {
        // Stealth mode keeps what plays off Last.fm; a like is meant.
        if method == "track.updateNowPlaying" && crate::stealth::hidden().lastfm {
            return;
        }
        if !self.lastfm_signed_in() {
            return;
        }
        let s = &self.settings;
        let (key, secret) = s.lastfm_keys();
        let mut params = vec![
            ("method".to_string(), method.to_string()),
            ("api_key".to_string(), key.to_string()),
            ("sk".to_string(), s.lastfm_session.clone()),
        ];
        params.extend(track_params(&meta.lead, &meta.title, &meta.album, meta.seconds as u32, ""));
        let _ = lastfm_call(&self.http, secret, params);
    }

    /// Sends the scrobbles owed, oldest first, in batches as Last.fm takes
    /// them; those it can't be reached for wait for [`SCROBBLES_RETRY`].
    /// The ones Last.fm took.
    fn send_scrobbles(&mut self) -> Vec<Owed> {
        self.scrobbles_due = None;
        let mut taken = Vec::new();
        if !self.lastfm_signed_in() {
            return taken;
        }
        let (key, secret) = self.settings.lastfm_keys();
        loop {
            let batch = outbox::scrobbles(SCROBBLE_BATCH, unix_now());
            if batch.is_empty() {
                return taken;
            }
            let mut params = vec![
                ("method".to_string(), "track.scrobble".to_string()),
                ("api_key".to_string(), key.to_string()),
                ("sk".to_string(), self.settings.lastfm_session.clone()),
            ];
            for (i, owed) in batch.iter().enumerate() {
                let Owed::Scrobble { artist, track, album, duration, at } = owed else { continue };
                let at_index = format!("[{i}]");
                params.extend(track_params(artist, track, album, *duration, &at_index));
                params.push((format!("timestamp{at_index}"), at.to_string()));
            }
            match lastfm_call(&self.http, secret, params) {
                Ok(_) => {
                    outbox::settled(&batch);
                    taken.extend(batch);
                }
                Err(LastfmError::Unreachable(_)) => {
                    self.scrobbles_due = Some(Instant::now() + SCROBBLES_RETRY);
                    return taken;
                }
                Err(LastfmError::Said { code: LASTFM_INVALID_SESSION, .. }) => return taken,
                // Refused for what they are: sending them again won't help.
                Err(LastfmError::Said { message, .. }) => {
                    crate::audio::note(&format!("Last.fm refused {} scrobbles: {message}", batch.len()));
                    outbox::settled(&batch);
                }
            }
        }
    }

    /// Asks Last.fm how many times the signed in user has played the
    /// track, for Now playing. Read with Tonearm's key, which has Pro, even
    /// when the user scrobbles with their own; a count kept from the last
    /// hour is used again. Nothing is shown when Last.fm doesn't say (not
    /// signed in, the track unknown there, or Pro lapsed: error 33).
    fn look_up_plays(&mut self, meta: &Meta) {
        let Some(count) = self.plays_of(meta) else { return };
        // Still the same track: another may have started meanwhile.
        if self.current.as_ref().is_some_and(|current| current.title == meta.title && current.lead == meta.lead) {
            *PLAYS.lock().unwrap() = Some((self.given_title.clone(), count));
            self.show_plays_on_discord();
        }
    }

    fn plays_key(meta: &Meta) -> (String, String) {
        (meta.lead.to_lowercase(), meta.title.to_lowercase())
    }

    /// A count kept from the last hour.
    fn known_plays(&self, meta: &Meta) -> Option<u32> {
        let (count, when) = self.plays.get(&Self::plays_key(meta))?;
        (when.elapsed() < PLAYS_KEPT).then_some(*count)
    }

    fn plays_of(&mut self, meta: &Meta) -> Option<u32> {
        let user = &self.settings.lastfm_user;
        if user.is_empty() || self.settings.lastfm_session.is_empty() {
            return None;
        }
        if let Some(count) = self.known_plays(meta) {
            return Some(count);
        }
        let api_key = if LASTFM_KEY.is_empty() { self.settings.lastfm_keys().0 } else { LASTFM_KEY };
        let count = lastfm_user_plays(&self.http, api_key, user, &meta.lead, &meta.title)?;
        self.plays.insert(Self::plays_key(meta), (count, Instant::now()));
        Some(count)
    }

    /// Looks up the track up next, once it has settled.
    fn look_ahead(&mut self) {
        let Some((track, _)) = self.next.take_if(|(_, due)| Instant::now() >= *due) else { return };
        let named = self.spotify(&track);
        let meta = named.clone().unwrap_or_else(|| track.clone().into());
        self.plays_of(&meta);
        self.named = Some((track, named));
    }

    /// The play count came or changed: Discord's hover text gets it, when
    /// that is on and a song shows.
    fn show_plays_on_discord(&mut self) {
        if self.settings.discord_plays == "1" && self.showing.is_some() {
            self.presence(self.showing);
        }
    }

    /// The track was scrobbled: one more play, shown at once.
    fn count_play(&mut self, meta: &Meta) {
        let key = (meta.lead.to_lowercase(), meta.title.to_lowercase());
        if let Some((count, _)) = self.plays.get_mut(&key) {
            *count += 1;
        }
        let counted = {
            let mut plays = PLAYS.lock().unwrap();
            match plays.as_mut() {
                Some((title, count)) if *title == self.given_title => {
                    *count += 1;
                    true
                }
                _ => false,
            }
        };
        if counted {
            self.show_plays_on_discord();
        }
    }

    // ------------------------------------------------------------ Discord

    /// Shows the current track on Discord as started at `start`, or clears
    /// the status when `start` is None.
    fn presence(&mut self, start: Option<u64>) {
        self.showing = start.filter(|_| self.current.is_some());
        self.party_shown = self.party_button();
        // Linked through the account: the server sets it, from whichever
        // device plays. A Discord app here as well would show it twice.
        // It goes a moment later, and not sooner than ACCOUNT_GAP after
        // the last, as whatever is current then.
        if crate::discord_link::linked() {
            self.discord = None;
            self.via_account = true;
            let now = Instant::now();
            let soonest = self.account_tried.map_or(now, |tried| tried + ACCOUNT_GAP);
            self.account_due = Some((now + ACCOUNT_SETTLE).max(soonest));
            return;
        }
        if self.via_account {
            self.via_account = false;
            self.account_sent = None;
            self.account_retry = None;
            self.account_due = None;
        }
        let presence = self.shown();
        let app = self.settings.discord_id();
        if app.is_empty() {
            return;
        }
        if self.discord.is_none() {
            self.discord = Discord::connect(app);
        }
        let Some(discord) = self.discord.as_mut() else {
            return;
        };
        if discord.set(presence.as_ref()).is_none() {
            self.discord = None; // Discord closed. We reconnect on the next track.
        }
    }

    /// What Discord should show now: the current track from when it
    /// started, or None while nothing shows.
    fn shown(&self) -> Option<Presence> {
        // Hidden by stealth mode: nothing, which clears what shows.
        if crate::stealth::hidden().discord {
            return None;
        }
        // Which line Discord repeats in the member list: 0 is the
        // application name, 1 is the state line, 2 is the details line.
        let display = match self.settings.discord_status.as_str() {
            "app" => 0,
            "song" => 2,
            _ => 1,
        };
        let party = self.party_button();
        // With the setting on, the user's Last.fm play count, as the hover
        // text of a small Last.fm badge on the cover. (Discord shows the
        // cover's own hover text, the album, as a line of the card.)
        let plays = (self.settings.discord_plays == "1")
            .then(|| lastfm_plays(&self.given_title))
            .flatten()
            .filter(|n| *n > 0)
            .map(|n| if n == 1 { "1 scrobble on Last.fm".to_string() } else { format!("{n} scrobbles on Last.fm") });
        self.current.as_ref().zip(self.showing).map(|(m, start)| Presence {
            title: pad(&m.title),
            artist: pad(&m.artist),
            album: if m.album.is_empty() { String::new() } else { pad(&m.album) },
            art: if m.art.starts_with("https://") { m.art.clone() } else { String::new() },
            // The badge sits on the cover, so only with one.
            plays: plays.filter(|_| m.art.starts_with("https://")),
            start,
            end: (m.seconds > 0.0).then(|| start + m.seconds as u64),
            display,
            party,
        })
    }

    /// The Party join link for the Listen along button: while this device
    /// hosts a Party, with the setting on.
    fn party_button(&self) -> Option<String> {
        if self.settings.discord_party_button != "1" {
            return None;
        }
        crate::party::hosting_link()
    }

    /// Sends the current status to the account server, which shows it on
    /// Discord.
    fn send_to_account(&mut self) {
        use crate::discord_link::Sent;
        self.account_due = None;
        self.account_tried = Some(Instant::now());
        let presence = self.shown();
        match crate::discord_link::send(presence.as_ref()) {
            Sent::Shown => {
                self.account_sent = Some(Instant::now());
                self.account_retry = None;
            }
            Sent::Failed => self.account_retry = Some(Instant::now() + ACCOUNT_RETRY),
            // The link went: show it through a Discord app here instead.
            Sent::Unlinked => {
                self.via_account = false;
                self.account_sent = None;
                self.account_retry = None;
                self.presence(self.showing);
            }
        }
    }

    /// Between events: gives the Discord SDK on Android its turn to run
    /// callbacks, and keeps a status shown through the account alive (or
    /// tries again after a failure).
    fn idle(&mut self) {
        if self.scrobbles_due.is_some_and(|due| Instant::now() >= due) {
            self.send_scrobbles();
        }
        #[cfg(target_os = "android")]
        if let Some(discord) = &self.discord {
            discord.run_callbacks();
        }
        // A Party started or ended while a song shows: the Listen along
        // button comes or goes.
        if self.showing.is_some() && self.party_button() != self.party_shown {
            self.presence(self.showing);
        }
        self.look_ahead();
        if !self.via_account {
            return;
        }
        let now = Instant::now();
        let due = match (self.account_due, self.account_retry) {
            // A change waiting goes first; a retry waits for it.
            (Some(at), _) => now >= at,
            (None, Some(at)) => now >= at,
            (None, None) => self.showing.is_some() && self.account_sent.is_some_and(|t| t.elapsed() >= ACCOUNT_KEEP_ALIVE),
        };
        if due {
            self.send_to_account();
        }
    }
}

/// What Discord shows, whichever way it gets there.
pub(crate) struct Presence {
    pub title: String,
    pub artist: String,
    /// Empty when the album is not known.
    pub album: String,
    /// An https cover URL, or empty for none.
    pub art: String,
    /// Unix seconds.
    pub start: u64,
    pub end: Option<u64>,
    /// 0 repeats the application name in the member list, 1 the state
    /// line (the artist), 2 the details line (the song).
    pub display: u8,
    /// A Party join link, shown as a Listen along button, or None.
    pub party: Option<String>,
    /// "481 scrobbles on Last.fm", the hover text of a small Last.fm badge
    /// on the cover; None for no badge.
    pub plays: Option<String>,
}

/// The Last.fm badge on the cover, from Tonearm's site (Discord takes an
/// image by its address).
pub(crate) const LASTFM_BADGE: &str = "https://tonearm.eli-zac.dev/lastfm.png";

/// The Listen along button's label. The phone's Discord sets its own.
#[cfg(not(target_os = "android"))]
pub(crate) const PARTY_BUTTON: &str = "Listen along";

/// Discord rejects text shorter than two characters.
fn pad(s: &str) -> String {
    let trimmed: String = s.chars().take(120).collect();
    if trimmed.chars().count() < 2 {
        format!("{trimmed} ")
    } else {
        trimmed
    }
}

/// "Artist - Song (Official Video)" becomes "Song".
fn clean_title(title: &str, artist: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1i32).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out.trim();
    let prefix = format!("{} - ", artist.to_lowercase());
    let stripped = if out.to_lowercase().starts_with(&prefix) {
        &out[prefix.len().min(out.len())..]
    } else {
        out
    };
    if stripped.is_empty() {
        title.to_string()
    } else {
        stripped.trim().to_string()
    }
}

fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The Spotify result that is this song. We need the artist to match, and
/// we prefer the title and length to match too. No match means we report
/// the YouTube Music names rather than a wrong song.
fn pick(found: &[crate::spotify::Track], track: &Track) -> Option<Meta> {
    let wanted_title = fold(&clean_title(&track.title, &track.artist));
    let wanted_artist = fold(&track.artist);
    let mut best: Option<(i32, Meta)> = None;
    for item in found {
        let artist_match = item.artists.iter().any(|a| {
            let a = fold(a);
            !a.is_empty() && (wanted_artist.contains(&a) || a.contains(&wanted_artist))
        });
        if !artist_match && !wanted_artist.is_empty() {
            continue;
        }
        let seconds = item.duration_ms as f32 / 1000.0;
        let folded = fold(&clean_title(&item.title, ""));
        let mut score = 0;
        if folded == wanted_title {
            score += 4;
        } else if folded.contains(&wanted_title) || wanted_title.contains(&folded) {
            score += 2;
        } else {
            continue;
        }
        if track.seconds > 0.0 && (seconds - track.seconds).abs() <= 3.0 {
            score += 2;
        }
        let art = if item.thumb.starts_with("https://") { item.thumb.clone() } else { track.art.clone() };
        // Spotify itself scrobbles the first credited artist, and shows
        // them all on Discord: "Artist 1, Artist 2".
        let first = item.artists.first().cloned().unwrap_or_else(|| track.artist.clone());
        let all = if item.artists.is_empty() { track.artist.clone() } else { item.artists.join(", ") };
        let meta = Meta { title: item.title.clone(), lead: first, artist: all, album: item.album.clone(), seconds, art };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, meta));
        }
    }
    best.map(|(_, meta)| meta)
}

pub fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Base64 back to bytes, in either alphabet (`+/` or `-_`), padded or not.
/// None for anything else.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut bits = 0u32;
    let mut have = 0;
    let mut out = Vec::new();
    for c in input.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        bits = bits << 6 | v;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- Last.fm

/// Why a Last.fm call didn't go.
#[derive(Debug)]
enum LastfmError {
    /// Last.fm couldn't be reached: offline, most likely.
    Unreachable(String),
    /// Last.fm answered with an error.
    Said { code: u64, message: String },
}

impl From<LastfmError> for String {
    fn from(error: LastfmError) -> String {
        match error {
            LastfmError::Unreachable(message) | LastfmError::Said { message, .. } => message,
        }
    }
}

/// A track's parameters for a Last.fm call, each name followed by `index`
/// (`[0]` and on in a batch of scrobbles, empty for one track).
fn track_params(artist: &str, track: &str, album: &str, seconds: u32, index: &str) -> Vec<(String, String)> {
    let mut params = vec![(format!("artist{index}"), artist.to_string()), (format!("track{index}"), track.to_string())];
    if !album.is_empty() {
        params.push((format!("album{index}"), album.to_string()));
    }
    if seconds > 0 {
        params.push((format!("duration{index}"), seconds.to_string()));
    }
    params
}

/// Signs and sends one Last.fm call. The signature is the MD5 of every
/// parameter in name order, followed by the shared secret.
fn lastfm_call<K: Into<String>>(http: &ureq::Agent, secret: &str, params: Vec<(K, String)>) -> Result<Value, LastfmError> {
    let mut params: Vec<(String, String)> = params.into_iter().map(|(k, v)| (k.into(), v)).collect();
    params.sort_by(|a, b| a.0.cmp(&b.0));
    let mut signature = String::new();
    for (name, value) in &params {
        signature.push_str(name);
        signature.push_str(value);
    }
    signature.push_str(secret);
    params.push(("api_sig".into(), format!("{:x}", md5::compute(signature))));
    params.push(("format".into(), "json".into()));
    let form: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let send = |http: &ureq::Agent| http.post("https://ws.audioscrobbler.com/2.0/").send_form(&form);
    let response = match send(http) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        // The network may have changed under a kept connection: once more on a fresh one.
        Err(ureq::Error::Transport(_)) => match send(&crate::innertube::agent(Duration::from_secs(8))) {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(LastfmError::Unreachable(format!("Last.fm is unreachable: {e}"))),
        },
    };
    // An answer cut off on the way is the network's doing too.
    let json: Value = response.into_json().map_err(|e| LastfmError::Unreachable(e.to_string()))?;
    match (json.get("error").and_then(Value::as_u64), json.get("message").and_then(Value::as_str)) {
        (Some(code), message) => Err(LastfmError::Said { code, message: format!("Last.fm: {}", message.unwrap_or("error")) }),
        _ => Ok(json),
    }
}

/// How many times Last.fm `user` has played `title` by `artist`, from
/// track.getInfo (unsigned; Last.fm corrects common misspellings). None
/// when Last.fm doesn't say.
fn lastfm_user_plays(http: &ureq::Agent, api_key: &str, user: &str, artist: &str, title: &str) -> Option<u32> {
    if api_key.is_empty() {
        return None;
    }
    let response = http
        .get("https://ws.audioscrobbler.com/2.0/")
        .query("method", "track.getInfo")
        .query("api_key", api_key)
        .query("username", user)
        .query("artist", artist)
        .query("track", title)
        .query("autocorrect", "1")
        .query("format", "json")
        .call();
    let json: Value = response.ok()?.into_json().ok()?;
    let plays = &json.get("track")?["userplaycount"];
    plays.as_u64().or_else(|| plays.as_str()?.parse().ok()).map(|n| n as u32)
}

/// Step one of the Last.fm sign in. Returns the token and the page the
/// user must approve in their browser.
pub fn lastfm_begin(key: &str, secret: &str) -> Result<(String, String), String> {
    let http = crate::innertube::agent(Duration::from_secs(8));
    let json = lastfm_call(
        &http,
        secret,
        vec![("method", "auth.getToken".into()), ("api_key", key.into())],
    )?;
    let token = json
        .get("token")
        .and_then(Value::as_str)
        .ok_or("Last.fm sent no token")?
        .to_string();
    let url = format!("https://www.last.fm/api/auth/?api_key={key}&token={token}");
    Ok((token, url))
}

/// Step two. Returns the session key and the user name.
pub fn lastfm_finish(key: &str, secret: &str, token: &str) -> Result<(String, String), String> {
    let http = crate::innertube::agent(Duration::from_secs(8));
    let params = vec![
        ("method", "auth.getSession".into()),
        ("api_key", key.into()),
        ("token", token.into()),
    ];
    let json = lastfm_call(&http, secret, params)?;
    let session = json
        .get("session")
        .ok_or("Approve Tonearm on the Last.fm page first")?;
    let field = |name: &str| {
        session
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Ok((field("key"), field("name")))
}

pub fn open_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

// ---------------------------------------------------------------- Discord

#[cfg(target_os = "android")]
use crate::discord_android::Discord;

/// Discord's local IPC. A frame is an opcode, a length, then JSON.
#[cfg(not(target_os = "android"))]
struct Discord(Box<dyn ReadWrite>);

#[cfg(not(target_os = "android"))]
trait ReadWrite: Read + Write + Send {}
#[cfg(not(target_os = "android"))]
impl<T: Read + Write + Send> ReadWrite for T {}

#[cfg(not(target_os = "android"))]
impl Discord {
    fn connect(app: &str) -> Option<Self> {
        let pipe = (0..10).find_map(open_pipe)?;
        let mut discord = Discord(pipe);
        discord.send(0, &json!({"v": 1, "client_id": app}))?;
        Some(discord)
    }

    /// Shows the track, or clears the status when `presence` is None.
    fn set(&mut self, presence: Option<&Presence>) -> Option<()> {
        let activity = presence.map(|p| {
            let mut activity = json!({
                "type": 2,
                "status_display_type": p.display,
                "details": p.title,
                "state": p.artist,
                "timestamps": {"start": p.start * 1000},
            });
            if let Some(end) = p.end {
                activity["timestamps"]["end"] = json!(end * 1000);
            }
            if !p.art.is_empty() {
                activity["assets"] = json!({"large_image": p.art});
                if !p.album.is_empty() {
                    activity["assets"]["large_text"] = json!(p.album);
                }
                if let Some(plays) = &p.plays {
                    activity["assets"]["small_image"] = json!(LASTFM_BADGE);
                    activity["assets"]["small_text"] = json!(plays);
                }
            }
            if let Some(link) = &p.party {
                activity["buttons"] = json!([{"label": PARTY_BUTTON, "url": link}]);
            }
            activity
        });
        let frame = json!({
            "cmd": "SET_ACTIVITY",
            "args": {"pid": std::process::id(), "activity": activity},
            "nonce": unix_now().to_string(),
        });
        self.send(1, &frame)
    }

    /// Writes one frame and reads the reply, which keeps the pipe drained.
    fn send(&mut self, opcode: u32, body: &Value) -> Option<()> {
        let payload = body.to_string();
        let mut frame = Vec::with_capacity(payload.len() + 8);
        frame.extend_from_slice(&opcode.to_le_bytes());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload.as_bytes());
        self.0.write_all(&frame).ok()?;
        let mut header = [0u8; 8];
        self.0.read_exact(&mut header).ok()?;
        let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let mut reply = vec![0u8; length.min(64 * 1024)];
        self.0.read_exact(&mut reply).ok()?;
        // Opcode 2 means Discord closed the connection, for example on a bad application id.
        (u32::from_le_bytes([header[0], header[1], header[2], header[3]]) != 2).then_some(())
    }
}

#[cfg(all(windows, not(target_os = "android")))]
fn open_pipe(index: u32) -> Option<Box<dyn ReadWrite>> {
    let path = format!(r"\\.\pipe\discord-ipc-{index}");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()?;
    Some(Box::new(file))
}

#[cfg(all(unix, not(target_os = "android")))]
fn open_pipe(index: u32) -> Option<Box<dyn ReadWrite>> {
    let folder = std::env::var("XDG_RUNTIME_DIR")
        .or_else(|_| std::env::var("TMPDIR"))
        .unwrap_or_else(|_| "/tmp".into());
    let stream =
        std::os::unix::net::UnixStream::connect(format!("{folder}/discord-ipc-{index}")).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    Some(Box::new(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b"id:secret"), "aWQ6c2VjcmV0");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn spotify_pick_cleans_video_titles_and_checks_the_artist() {
        let song = |title: &str, artists: &[&str], album: &str, ms: u64, thumb: &str| crate::spotify::Track {
            title: title.into(),
            artists: artists.iter().map(|a| a.to_string()).collect(),
            album: album.into(),
            thumb: thumb.into(),
            duration_ms: ms,
            ..crate::spotify::Track::default()
        };
        let found = vec![
            song("Get Lucky", &["Someone Else"], "Covers", 248000, ""),
            song(
                "Get Lucky (feat. Pharrell Williams and Nile Rodgers)",
                &["Daft Punk", "Pharrell Williams"],
                "Random Access Memories",
                369000,
                "https://i.scdn.co/image/x",
            ),
        ];
        let track = Track {
            title: "Daft Punk - Get Lucky (Official Audio)".into(),
            artist: "Daft Punk".into(),
            album: String::new(),
            seconds: 369.0,
            art: String::new(),
            ..Track::default()
        };
        let meta = pick(&found, &track).unwrap();
        // Every artist for Discord, as Spotify lists them...
        assert_eq!(meta.artist, "Daft Punk, Pharrell Williams");
        // ...and only the first scrobbled.
        assert_eq!(meta.lead, "Daft Punk");
        assert_eq!(meta.album, "Random Access Memories");
        assert_eq!(meta.art, "https://i.scdn.co/image/x");
        assert_eq!(
            meta.title,
            "Get Lucky (feat. Pharrell Williams and Nile Rodgers)"
        );
    }
}
