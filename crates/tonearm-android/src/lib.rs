//! Tonearm's core for the Android app. UniFFI writes the Kotlin side from
//! what is exported here: one `Tonearm` object that searches YouTube Music
//! and plays a queue of songs through the core's own engine.
//!
//! Calls that reach the network block, so the app makes them off its main
//! thread. Before anything plays, the app calls `TonearmNative.init` with
//! its context (see `android`), which Android's audio needs.
//!
//! The queue moves on by itself when a song ends. The app reads where
//! things stand with `playback`, a few times a second.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tonearm_core::innertube::model::{Kind, PageKind};
use tonearm_core::queue::{Added, Queue, Repeat, Step};
use tonearm_core::{audio, history, innertube, liked_by, listen, offline, resolver, services, store, suggest};

mod account;
mod app_log;
mod artist_mix;
mod auto;
mod cast;
mod collab;
mod connect;
mod downloads;
mod equaliser;
mod friends;
mod home_top;
mod listening;
mod live_dj;
mod lyrics;
mod mix;
mod menu;
mod now_panel;
mod pages;
mod party;
mod playing;
mod playing_bars;
mod playing_from;
mod profile;
mod put_back;
mod queue_undo;
mod quick;
mod reorder;
mod resume;
mod search;
mod settings;
mod share;
mod mix_report;
mod sleep;
mod spotify_library;
mod status;
mod stealth;
mod undo;
mod updates;
mod version;
pub use cast::{CastDevice, CastKind, CastState};
pub use downloads::{DownloadMarks, DownloadProgress, DownloadStep, PageDownload};
pub use lyrics::{LyricLine, Lyrics, Syllable};
pub use mix::MixRow;
pub use menu::{Menu, MenuAction, MenuIcon, MenuLine, MenuPlace};
pub use pages::{Chip, Header, Item, ItemKind, Link, Page, Shelf, ShelfLayout};
pub use profile::{Profile, TopArtist};
pub use search::{SuggestedSearch, Suggestions};
pub use settings::{Account, Choices, Connections};
pub use spotify_library::SpotifyMatches;

uniffi::setup_scaffolding!();

/// Hears of each playlist that has a song, by its id.
#[uniffi::export(with_foreign)]
pub trait PlaylistFound: Send + Sync {
    fn found(&self, playlist_id: String);
}

/// Hears whether a song already on show is explicit.
#[uniffi::export(with_foreign)]
pub trait ExplicitFound: Send + Sync {
    fn found(&self, video_id: String, explicit: bool);
}

/// Hears Home as far as it is here, each time a section of it comes.
#[uniffi::export(with_foreign)]
pub trait HomeSoFar: Send + Sync {
    fn page(&self, page: Page);
}

static EXPLICIT: Mutex<Option<Arc<dyn ExplicitFound>>> = Mutex::new(None);

/// A playlist a song can be saved to, in the Add to playlist sheet.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SaveTarget {
    /// The playlist id; "LM" is Liked Music.
    pub id: String,
    pub title: String,
    /// Under the title, such as "101 songs".
    pub line: String,
    /// Its picture's link, or empty.
    pub art: String,
    /// Whether the song is in it already.
    pub contains: bool,
    /// A Spotify playlist, rather than YouTube Music's.
    pub spotify: bool,
}

/// A song found, as the app lists it.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Song {
    pub video_id: String,
    pub title: String,
    /// Its artists, joined with commas.
    pub artist: String,
    pub album: String,
    /// The cover's link, about 544 pixels square.
    pub cover: String,
    /// As YouTube Music shows it, such as "3:12". Empty when unknown.
    pub duration: String,
    /// Each credited artist and their page, for its menu.
    pub artists: Vec<Link>,
    pub album_id: Option<String>,
    /// A music video rather than a song: it plays its video in the cover's
    /// place, as Settings > Music videos allow. A song keeps its cover.
    #[uniffi(default = false)]
    pub is_video: bool,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum PlayState {
    /// Nothing loaded yet.
    Idle,
    /// Finding the song's stream, or the engine opening it.
    Loading,
    Playing,
    Paused,
    /// The queue played out.
    Ended,
    Failed,
}

/// Who may see a playlist.
#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum PlaylistPrivacy {
    Public,
    Unlisted,
    Private,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// A headed part of what is to come in the queue: its songs are the
/// queue's `start..end`.
#[derive(uniffi::Record)]
pub struct QueuePart {
    pub heading: String,
    pub start: u32,
    pub end: u32,
    /// Tonearm DJ's picks, which aren't shown: `dj_row` stands for them.
    #[uniffi(default = false)]
    pub dj: bool,
}

/// Where playback stands, for the app to poll.
#[derive(uniffi::Record)]
pub struct Playback {
    pub state: PlayState,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Why it failed, when it did.
    pub error: String,
    /// The song playing's place in the queue.
    pub index: u32,
    /// Changes whenever the queue or the song playing does, so the app
    /// knows to read them again.
    pub version: u64,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    /// Smart shuffle: shuffle that also mixes in suggested songs.
    pub smart: bool,
    /// "In Eli's Party" while this phone is a guest in a Party, "Playing on
    /// Eli's laptop" while it is a Tonearm Connect remote: the song, queue
    /// and place are the other device's, and the buttons go to it. Empty
    /// otherwise.
    pub party: String,
    /// A Tonearm Connect remote: shuffle and repeat reach the active device
    /// too (a Party guest's are out of reach).
    pub connect: bool,
    /// Off for a Party guest where only the host skips and seeks.
    pub can_move: bool,
    /// Off for a Party guest with nothing of their own to pause.
    pub can_pause: bool,
}

/// In Kotlin, a `TonearmException` whose message says what went wrong.
#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum TonearmError {
    Failed { message: String },
}

impl std::fmt::Display for TonearmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TonearmError::Failed { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for TonearmError {}

impl From<String> for TonearmError {
    fn from(message: String) -> Self {
        // Kotlin shows it as it comes.
        TonearmError::Failed { message: tonearm_core::plain::plain(&message) }
    }
}

#[derive(uniffi::Object)]
pub struct Tonearm {
    client: innertube::Client,
    resolver: Arc<dyn resolver::Resolver>,
    audio: audio::Audio,
    queue: Mutex<Queue<Song>>,
    /// What Tonearm DJ keeps while it plays. Locked after `queue`.
    desk: Mutex<tonearm_core::dj::live::Desk>,
    /// Counts songs loaded, so the engine can tell them apart.
    generation: AtomicU64,
    /// Counts requests to play a song. A request that finds a newer one
    /// when its stream arrives lets it be.
    request: AtomicU64,
    /// Held while the queue moves on, and while a song found for it starts:
    /// presses run on threads of their own, and one overtaken by a newer
    /// must not start its song over it. Locked before `queue`.
    turn: Mutex<()>,
    /// A stream is being found.
    loading: AtomicBool,
    /// Why the last song couldn't start. Cleared by the next.
    note: Mutex<String>,
    /// Bumped when the queue or the song playing changes.
    version: AtomicU64,
    /// The queue's radio is being looked for.
    topping: AtomicBool,
    /// The last song whose radio was asked for, so it is asked once.
    topped_for: Mutex<String>,
    /// Songs `top_up` added past the end of the list played, so Now playing
    /// says "Based on" the list once one of them plays, not "Playing from".
    topped: Mutex<std::collections::HashSet<String>>,
    /// Whether songs are liked, by video id, as last read or set.
    liked: Mutex<HashMap<String, bool>>,
    /// Where a seek sent the song, reported until the engine catches up.
    seek_hold: audio::SeekHold,
    /// Play or pause just asked for, reported until the engine takes it.
    play_hold: audio::PlayHold,
    /// What the search box was offered, by what was typed.
    suggest: Mutex<suggest::Cache>,
    /// Recent searches, read from disk the first time they are wanted.
    recent: Mutex<Option<Vec<String>>>,
    /// Crossfade length in seconds, zero for off, and the levelling choice,
    /// as saved in Settings.
    crossfade: AtomicU32,
    /// Songs changed by hand crossfade too, not only where one ends.
    crossfade_manual: AtomicBool,
    /// The crossfade mode is Automix: plain crossfades use the analysis.
    crossfade_automix: AtomicBool,
    /// The current queue came from a playlist with mix mode on.
    mix_mode: AtomicBool,
    /// Settings and timing for an editor preview queue.
    preview_mix: Mutex<Option<PreviewMix>>,
    /// The queue set aside while the editor's preview plays its pair alone.
    held: Mutex<Option<mix::Held>>,
    /// The queue the last play replaced, to put back.
    put_back: Mutex<put_back::PutBack>,
    /// The next `start_list` is the editor's preview (see `held`).
    preview_start: AtomicBool,
    /// The editor's preview plays on the device this one controls.
    preview_on_remote: AtomicBool,
    /// The transition into the next song, worked out once per pair.
    plans: Mutex<tonearm_core::next_song::PlanCache>,
    /// Where the mix into the next song starts, in seconds of the song
    /// playing (by its video id), for the shine on the seek bar. Mixes
    /// only, as on the computer.
    mix_mark: Mutex<Option<(String, (f32, f32))>>,
    /// The stretch of the song coming in that its mix takes (by its video
    /// id), so the shine carries on over it once that song has the bar.
    mix_in: Mutex<Option<(String, (f32, f32))>>,
    /// The song the engine plays now, by video id. The queue moves on to a
    /// song picked by hand before it sounds, so a quick mix into it needs
    /// to know what is still playing.
    sounding: Mutex<Option<String>>,
    /// The playlist the current queue came from, if any.
    playlist_origin: Mutex<Option<String>>,
    /// Where the queue came from, for Now playing's top line, and the
    /// line said for the next play (see `playing_from`).
    from: Mutex<Option<playing_from::PlayingFrom>>,
    from_next: Mutex<Option<playing_from::PlayingFrom>>,
    levelling: AtomicI32,
    /// Songs' loudness as YouTube measures it, by video id. None once
    /// asked for and not known.
    loudness: Mutex<HashMap<String, Option<f32>>>,
    /// The generation whose levelling gain was last sent.
    gained: AtomicU64,
    /// The next song, opened ahead to crossfade or follow into.
    fade: Mutex<Option<playing::FadeNext>>,
    fade_token: AtomicU64,
    /// Last.fm and Spotify, and what they are told.
    services: services::Services,
    service_settings: Mutex<services::Settings>,
    /// A Last.fm sign in waiting for the user to approve it.
    lastfm_token: Mutex<String>,
    /// How long the song playing has played, for scrobbling and history.
    listen: Mutex<listen::Listen>,
    /// What Discord was last told, so it can be kept true: the start it was
    /// given for the song (Unix seconds; None while it shows nothing), and
    /// when that was.
    presence: Mutex<(Option<u64>, std::time::Instant)>,
    /// What was played and opened, kept on the phone.
    taste: Mutex<history::History>,
    /// The account signed in, once asked for.
    account: Mutex<Option<Account>>,
    /// The song put back from last time, by video id, and how many
    /// milliseconds in it starts. Taken by the first song to load.
    resume_at: Mutex<Option<(String, u64)>>,
    /// The last song picked up again after its sound ran out early, so
    /// each gets one go.
    picked_up: Mutex<Option<String>>,
    /// When the session was last saved.
    saved: Mutex<resume::Saved>,
    /// The last mix into a song, for Now Playing's mix animation.
    mixing: Mutex<Option<MixShown>>,
    sleep: Mutex<tonearm_core::sleep::Timer>,
    /// How many times the sleep timer has stopped the music.
    sleep_stops: AtomicU64,
    /// Spotify playlists being matched, and the one playing.
    spotify: Mutex<spotify_library::Spotify>,
    /// Video ids of the songs smart shuffle mixed in, to take out again.
    suggested: Mutex<std::collections::HashSet<String>>,
}

/// A mix into a song: under which generation, when it started, how long.
pub(crate) struct MixShown {
    pub generation: u64,
    pub started: std::time::Instant,
    pub length_ms: u64,
    /// A mix proper, with Now playing's mix animation; else an Automix
    /// crossfade, which only says Mixing.
    pub animate: bool,
    /// The tempo and key of the song going out and the one coming in.
    pub songs: (Option<tonearm_core::library::Summary>, Option<tonearm_core::library::Summary>),
}

/// A mix under way, as `mix_shown` reports it.
/// An album found for a song: its name and page.
#[derive(uniffi::Record)]
pub struct AlbumRef {
    pub name: String,
    pub id: String,
}

#[derive(uniffi::Record)]
pub struct MixState {
    pub length_ms: u64,
    pub elapsed_ms: u64,
}

pub(crate) struct PreviewMix {
    pub from: String,
    pub to: String,
    pub settings: tonearm_core::transition::Settings,
    pub out_start: f64,
    pub in_from: f64,
    pub speed: f64,
    pub left: f64,
    pub right: f64,
}

/// Saved beside `session` when the phone's own web view made it.
/// The longest an artist's page waits for the liked songs to be read, so that
/// the way to them is there as it opens or not at all.
const LIKED_WAIT: Duration = Duration::from_millis(1500);
const OWN_SESSION: &str = "session-own";

/// The web's copy of a cover that went with its removed download.
#[uniffi::export]
pub fn gone_cover(thumb: String) -> Option<String> {
    tonearm_core::offline::gone_cover(&thumb)
}

/// Whether the last search for a song's lyrics couldn't ask every source.
#[uniffi::export]
pub fn lyrics_unsure(video_id: String) -> bool {
    tonearm_core::lyrics::unsure(&video_id)
}

/// The seconds to wait before each new search for such a song's lyrics.
#[uniffi::export]
pub fn lyrics_search_again() -> Vec<u32> {
    tonearm_core::lyrics::SEARCH_AGAIN.iter().map(|s| *s as u32).collect()
}

#[uniffi::export]
impl Tonearm {
    /// Starts the core, keeping its settings and data under `home`: the
    /// app's own files folder.
    #[uniffi::constructor]
    pub fn new(home: String) -> Result<Arc<Self>, TonearmError> {
        // Testing against a copy of the account server (the emulator reaches
        // the computer's at http://10.0.2.2:8787): the address in this file,
        // which only adb on a debuggable build can put there.
        if let Ok(server) = std::fs::read_to_string(std::path::Path::new(&home).join("test-account-server.txt")) {
            if !server.trim().is_empty() && std::env::var_os("TONEARM_ACCOUNT_SERVER").is_none() {
                std::env::set_var("TONEARM_ACCOUNT_SERVER", server.trim());
            }
        }
        app_log::install(std::path::Path::new(&home));
        store::set_home(home.into());
        // Analysis is enabled only while something uses it: see
        // `analyze_when_needed`.
        tonearm_core::analysis::set_enabled(false);
        let service_settings = services::Settings::load();
        let resolver = resolver::default().ok_or_else(|| "no way to find song links".to_string())?;
        audio::set_note(crate::playing::log);
        let tonearm = Arc::new(Tonearm {
            client: innertube::Client::new(),
            resolver: Arc::from(resolver),
            audio: audio::Audio::new(),
            queue: Mutex::new(Queue::default()),
            generation: AtomicU64::new(0),
            request: AtomicU64::new(0),
            turn: Mutex::new(()),
            loading: AtomicBool::new(false),
            note: Mutex::new(String::new()),
            version: AtomicU64::new(0),
            topping: AtomicBool::new(false),
            spotify: Default::default(),
            topped_for: Mutex::new(String::new()),
            topped: Mutex::default(),
            liked: Mutex::new(HashMap::new()),
            seek_hold: audio::SeekHold::default(),
            play_hold: audio::PlayHold::default(),
            suggest: Mutex::new(suggest::Cache::default()),
            recent: Mutex::new(None),
            crossfade: AtomicU32::new(tonearm_core::settings::crossfade()),
            crossfade_manual: AtomicBool::new(tonearm_core::settings::crossfade_manual()),
            crossfade_automix: AtomicBool::new(tonearm_core::settings::crossfade_automix()),
            mix_mode: AtomicBool::new(false),
            preview_mix: Mutex::new(None),
            held: Mutex::new(None),
            put_back: Mutex::default(),
            preview_start: AtomicBool::new(false),
            preview_on_remote: AtomicBool::new(false),
            plans: Mutex::new(Default::default()),
            mix_mark: Mutex::new(None),
            mix_in: Mutex::new(None),
            sounding: Mutex::new(None),
            playlist_origin: Mutex::new(None),
            from: Mutex::new(None),
            from_next: Mutex::new(None),
            levelling: AtomicI32::new(tonearm_core::settings::levelling()),
            loudness: Mutex::new(HashMap::new()),
            gained: AtomicU64::new(0),
            fade: Mutex::new(None),
            fade_token: AtomicU64::new(0),
            services: services::Services::start(service_settings.clone()),
            service_settings: Mutex::new(service_settings),
            lastfm_token: Mutex::new(String::new()),
            listen: Mutex::new(listen::Listen::default()),
            presence: Mutex::new((None, std::time::Instant::now())),
            taste: Mutex::new(history::History::load()),
            account: Mutex::new(None),
            resume_at: Mutex::new(None),
            picked_up: Mutex::new(None),
            saved: Mutex::new(resume::Saved::default()),
            mixing: Mutex::new(None),
            sleep: Mutex::default(),
            sleep_stops: AtomicU64::new(0),
            suggested: Mutex::new(std::collections::HashSet::new()),
            desk: Mutex::default(),
        });
        // The session's cookies change as it is used and rotated: keep the
        // newest, here and for the resolver, or the saved one falls behind
        // and is signed out.
        {
            let resolver = tonearm.resolver.clone();
            tonearm.client.on_cookie_change(move |cookie| {
                if let Err(e) = store::save("session", cookie) {
                    eprintln!("saving the refreshed sign in: {e}");
                }
                resolver.set_cookie(Some(cookie.to_string()));
            });
        }
        // Signed in as last time, as the desktop app starts. Marked as made
        // in the phone's own web view (see `apply`).
        if let Some(cookie) = store::load("session") {
            tonearm.apply(&cookie, store::load(OWN_SESSION).is_some());
        }
        // What played last, back in the player, paused.
        tonearm.restore();
        // On from the start when the crossfade mode is Automix.
        tonearm.analyze_when_needed();
        // Tonearm Connect, when signed in to a Tonearm account.
        connect::remember(Arc::downgrade(&tonearm));
        let me = Arc::downgrade(&tonearm);
        tonearm_core::analysis_share::name_songs_with(move |id| {
            me.upgrade().and_then(|t| tonearm_core::analysis_share::look_up_name(&t.client, id))
        });
        connect::begin();
        friends::begin();
        stealth::begin();
        watch(Arc::downgrade(&tonearm));
        downloads::listen();
        std::thread::spawn(tonearm_core::library::freeze_saved_mixes);
        Ok(tonearm)
    }

    /// Signs in with a YouTube Music `Cookie:` header and keeps it for next
    /// time. False when the cookie isn't a signed-in one.
    pub fn sign_in(&self, cookie: String) -> Result<bool, TonearmError> {
        let Some(cookie) = innertube::normalize_cookie(&cookie) else {
            return Ok(false);
        };
        // Checking the account may already save refreshed cookies of the
        // new sign in. Put the old one back if it fails.
        let old = store::load("session");
        let old_own = store::load(OWN_SESSION).is_some();
        if !self.apply(&cookie, true) {
            return Ok(false);
        }
        tonearm_core::youtube_account::arriving();
        // YouTube Music has to know the account, else the cookie is no good.
        *self.account.lock().unwrap() = None;
        if self.account().is_none() {
            // Not reached is no reason to call the sign in bad.
            let unreached = self.client.account().err().filter(|why| innertube::unreachable(why));
            self.client.set_cookie(None);
            self.resolver.set_cookie(None);
            match old {
                Some(old) => {
                    let _ = store::save("session", &old);
                    self.apply(&old, old_own);
                    tonearm_core::youtube_account::stayed();
                }
                None => store::clear("session"),
            }
            return unreached.map_or(Ok(false), |why| Err(why.into()));
        }
        // The newest cookie, which checking the account may have refreshed.
        let cookie = self.client.cookie().unwrap_or(cookie);
        store::save("session", &cookie)?;
        // Made in the phone's own web view, whose copy is cleared after, so
        // the session is Tonearm's alone and may be rotated.
        let _ = store::save(OWN_SESSION, "1");
        self.liked.lock().unwrap().clear();
        account::want_sync();
        Ok(true)
    }

    pub fn sign_out(&self) {
        *self.account.lock().unwrap() = None;
        self.liked.lock().unwrap().clear();
        // Signed out first, so a refresh under way cannot save it again.
        self.client.set_cookie(None);
        tonearm_core::youtube_account::left();
        store::clear("session");
        store::clear(OWN_SESSION);
        self.resolver.set_cookie(None);
        account::want_sync();
    }

    pub fn signed_in(&self) -> bool {
        store::load("session").is_some()
    }

    /// Songs matching `query`, best first.
    pub fn search(&self, query: String) -> Result<Vec<Song>, TonearmError> {
        let page = self.client.search(&query)?;
        Ok(page
            .shelves
            .iter()
            .flat_map(|shelf| shelf.items.iter())
            .filter(|item| item.kind == Kind::Song)
            .filter_map(song)
            .collect())
    }

    // ---------------------------------------------------------------- pages

    /// Home as the desktop lays it out: Jump back in, Made for you, Recently
    /// played and New releases, then YouTube Music's own shelves.
    pub fn home(&self) -> Result<Page, TonearmError> {
        let parts = tonearm_core::home::fetch(&self.client);
        let composed = tonearm_core::home::compose(parts, &mut self.taste.lock().unwrap())?;
        Ok(pages::page(&composed))
    }

    /// Home's Tonearm Mixes row on its own, with today's mixes once made: Home
    /// swaps it in where the card for the mixes being made was. Blocks on
    /// the network the first time.
    pub fn dj_shelf(&self) -> Option<pages::Shelf> {
        let mixes = tonearm_core::dj::mixes(&self.client);
        tonearm_core::dj::shelf(&mixes).map(|s| pages::shelf(&s))
    }

    /// Explore: new releases, the region's top songs as a numbered list,
    /// and YouTube Music's other shelves. Moods and genres are on Search.
    pub fn explore(&self) -> Result<Page, TonearmError> {
        Ok(pages::page(&tonearm_core::explore::fetch(&self.client)?))
    }

    /// The signed-in user's library: every playlist, recent ones first,
    /// then albums and artists.
    pub fn library(&self) -> Result<Page, TonearmError> {
        Ok(pages::page(&tonearm_core::my_playlists::library_page(&self.client)?))
    }

    /// Library's Sort by: the orders' names.
    pub fn library_orders(&self) -> Vec<String> {
        tonearm_core::list_order::NAMES.map(String::from).to_vec()
    }

    /// Library's rows in one of `library_orders`: for each place, which of
    /// `items` goes there.
    pub fn library_sorted(&self, items: Vec<Item>, order: u32) -> Vec<u32> {
        let order = tonearm_core::list_order::ORDERS.get(order as usize).copied().unwrap_or_default();
        let mut sorted: Vec<_> = items.iter().map(pages::core_item).collect();
        // Its place rides along in a field no card uses.
        for (i, item) in sorted.iter_mut().enumerate() {
            item.set_video_id = Some(i.to_string());
        }
        tonearm_core::list_order::sort(&mut sorted, order);
        sorted.iter().filter_map(|item| item.set_video_id.as_deref()?.parse().ok()).collect()
    }

    /// The album (name, browse id) of a song that came without one: Home's
    /// cards and search rows name none, but its up-next list does. Blocks
    /// on the network the first time a song is asked about.
    pub fn album_of(&self, item: Item) -> Option<AlbumRef> {
        tonearm_core::song_version::album_of(&self.client, &pages::core_item(&item))
            .map(|(name, id)| AlbumRef { name, id })
    }

    /// The page behind a link to a person known only by name, as a song's
    /// credits have them; any other link is a page's own already.
    pub fn person_page(&self, link: String) -> Result<String, TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        Ok(tonearm_core::now_panel::person_page(&self.client, &http, &self.spotify_cookie(), &link)?)
    }

    /// Any page by its browse id: an album, artist, playlist, a mood.
    pub fn browse(&self, id: String, params: Option<String>) -> Result<Page, TonearmError> {
        if id.starts_with(tonearm_core::spotify::PREFIX) {
            return self.spotify_page(&id);
        }
        // A Tonearm mix: today's, kept since Home asked for them.
        if tonearm_core::dj::is_dj(&id) {
            return Ok(pages::page(&tonearm_core::dj::page(&id)?));
        }
        if id.starts_with(liked_by::PREFIX) {
            return Ok(pages::page(&liked_by::open(&self.client, &id)?));
        }
        let is_artist = id.starts_with("UC") && params.is_none() && self.client.signed_in();
        let reading_liked = is_artist.then(|| liked_by::read_ahead(&self.client)).flatten();
        // With an artist's next release, and its own page.
        let page = tonearm_core::offline::lists::browse(&self.client, &id, params.as_deref()).map_err(|error| {
            if error != tonearm_core::upcoming::GONE {
                return error;
            }
            if let Some(why) = tonearm_core::youtube_account::why_empty(&self.client) {
                return why.to_string();
            }
            // Forgotten, so Home stops offering it.
            self.forget_page(&id);
            error
        })?;
        // What Quick access and the history kept of this page takes its
        // name, cover and song count as they are now. Home reads Quick
        // access again when it is shown.
        if let Some(header) = page.header.as_ref().filter(|_| params.is_none() || id.starts_with("MPREb")) {
            tonearm_core::quick_access::note_page(header, &id);
            let text = {
                let mut taste = self.taste.lock().unwrap();
                taste.freshen(&id, header).then(|| taste.serialize())
            };
            if let Some(text) = text {
                std::thread::spawn(move || history::History::save(text));
            }
        }
        let mut shown = pages::page(&page);
        // YouTube says whether an artist is followed even signed out, when
        // following can't work.
        if let Some(header) = shown.header.as_mut().filter(|_| !self.client.signed_in()) {
            header.followed = None;
        }
        let artist = page.header.as_ref().filter(|h| h.kind == PageKind::Artist && self.client.signed_in());
        if let (Some(artist), Some(header)) = (artist, shown.header.as_mut()) {
            header.know_liked(liked_by::page_of(artist));
            if let Some(reading) = reading_liked.filter(|_| header.liked_count == 0) {
                let _ = reading.recv_timeout(LIKED_WAIT);
                header.know_liked(liked_by::page_of(artist));
            }
        }
        Ok(shown)
    }

    /// What stands in for the page `id` of the artist `name` while it loads:
    /// `blank_page`, with the way to the listener's liked songs by them where
    /// those are known already.
    pub fn blank_artist(&self, id: String, name: String) -> Page {
        let signed_in = self.client.signed_in();
        let mut page = pages::blank_page(pages::Blank::Artist, signed_in);
        if let Some(header) = page.header.as_mut().filter(|_| signed_in) {
            header.know_liked(liked_by::page_id(&name, Some(id.trim_start_matches("MPLA")), None));
        }
        page
    }

    /// How many songs the page `page_id` of liked songs by an artist has,
    /// read now where that wasn't lately. None when they can't be read.
    /// Blocks.
    pub fn liked_count(&self, page_id: String) -> Option<u32> {
        liked_by::read(&self.client).ok()?;
        liked_by::find(&self.client, &page_id);
        liked_by::counted(&page_id).map(|n| n as u32)
    }

    /// The shelves after a page's `continuation`, as it is scrolled.
    pub fn more(&self, continuation: String) -> Result<Page, TonearmError> {
        Ok(pages::page(&self.client.more(&continuation)?))
    }

    // --------------------------------------------------------------- lyrics

    /// The song's lyrics, synced where any service has them timed. None
    /// when nobody has them. `seconds` is the song's length, which matches
    /// the right recording; zero takes it from the queue.
    pub fn lyrics(&self, video_id: String, title: String, artist: String, seconds: f32) -> Option<Lyrics> {
        let mut found = self.core_lyrics(video_id, title, artist, seconds)?;
        // The lyrics' own translation into the language picked in Settings.
        tonearm_core::lyrics::official_translations(&mut found.lines, translate_target());
        Some(Lyrics::from(&found))
    }

    /// The song's lyrics if they were found already, as `lyrics` and
    /// `translated_lyrics` give them. Asks nobody, so it answers at once.
    pub fn lyrics_known(&self, video_id: String) -> Option<Lyrics> {
        let target = translate_target();
        let mut found = tonearm_core::lyrics::cached(&video_id)?;
        let missing = tonearm_core::lyrics::official_translations(&mut found.lines, target);
        if !target.is_empty() {
            tonearm_core::lyrics::translate_known(&mut found.lines, &missing, target);
        }
        Some(Lyrics::from(&found))
    }

    /// The song's lyrics with every line translated into the language
    /// picked in Settings: their own translation where they have one, Google
    /// Translate's for the rest, as the desktop does. None when translation
    /// is off, or `lyrics` already had every line's. Blocks.
    pub fn translated_lyrics(&self, video_id: String) -> Option<Lyrics> {
        let target = translate_target();
        if target.is_empty() {
            return None;
        }
        let mut found = tonearm_core::lyrics::cached(&video_id)?;
        let missing = tonearm_core::lyrics::official_translations(&mut found.lines, target);
        if missing.is_empty() || !tonearm_core::lyrics::translate_missing(&mut found.lines, &missing, target) {
            return None;
        }
        Some(Lyrics::from(&found))
    }

    // -------------------------------------------------------- moving covers

    /// The album's moving cover from Apple Music, as the desktop shows in
    /// Now Playing: the path of a looping H.264 MP4 kept on disk, or None
    /// when the album has none (or none the core is sure of). Looks the
    /// song up in the queue by id, so its own album, title and artist are
    /// used: or, as a Tonearm Connect remote or a Party guest, among the
    /// other device's songs, which this phone's queue doesn't hold. Blocks.
    pub fn animated_cover(&self, video_id: String) -> Option<String> {
        let own = {
            let queue = self.queue.lock().unwrap();
            queue.items().iter().find(|s| s.video_id == video_id).cloned()
        };
        let song = own.or_else(|| self.remote_view()?.songs.into_iter().find(|s| s.video_id == video_id))?;
        let http = innertube::agent(Duration::from_secs(20));
        match tonearm_core::animated_art::fetch(&http, &song.album, &song.title, &song.artist) {
            Ok(path) => path.map(|p| p.to_string_lossy().into_owned()),
            Err(message) => {
                eprintln!("tonearm: animated cover: {message}");
                None
            }
        }
    }

    /// An album page's moving cover as a local MP4 path; None when the
    /// album has none. `first_song` helps find the right album. Blocks.
    pub fn album_motion(&self, album: String, artist: String, first_song: String) -> Option<String> {
        let http = innertube::agent(Duration::from_secs(20));
        match tonearm_core::animated_art::fetch(&http, &album, &first_song, &artist) {
            Ok(path) => path.map(|p| p.to_string_lossy().into_owned()),
            Err(message) => {
                eprintln!("tonearm: album motion: {message}");
                None
            }
        }
    }

    /// The moving picture of the artist whose page is `id`, square, as a
    /// local MP4 path; None when they have none. The `songs` on their page
    /// tell them from others of the same name. Blocks.
    pub fn artist_motion(&self, id: String, name: String, songs: Vec<Item>) -> Option<String> {
        let http = innertube::agent(Duration::from_secs(20));
        let songs: Vec<_> = songs.into_iter().filter(|s| s.video_id.is_some()).map(|s| (s.title, s.album)).collect();
        match tonearm_core::animated_art::fetch_artist(&http, &id, &name, &songs, false) {
            Ok(path) => path.map(|p| p.to_string_lossy().into_owned()),
            Err(message) => {
                eprintln!("tonearm: artist motion: {message}");
                None
            }
        }
    }

    // ------------------------------------------------- playing, as on desktop

    /// A song tapped in a list (an album's tracks, a playlist, search's
    /// songs): plays the list's songs, from that one.
    /// With `all` it is the list's own Play button, not one song tapped.
    pub fn play_list(&self, items: Vec<Item>, index: u32, all: bool) -> Result<(), TonearmError> {
        let index = index as usize;
        let start = items.iter().take(index).filter(|i| i.video_id.is_some()).count();
        let songs: Vec<Song> = items
            .iter()
            .map(pages::core_item)
            .filter_map(|i| song(&i))
            .collect();
        let playlist_id = items.iter().find_map(|item| item.playlist_id.clone());
        if !all && self.party_guest_tap(&songs, start) {
            return Ok(());
        }
        self.set_queue_from_playlist(songs, start as u32, playlist_id)
    }

    /// A song card tapped: plays the song, then its radio. A music video
    /// plays the album track it is of, so its radio is songs.
    pub fn play_radio(&self, item: Item) -> Result<(), TonearmError> {
        // A video plays as the video, as YouTube Music lists it.
        let core = pages::core_item(&item);
        let Some(first) = song(&core) else {
            return Err("Nothing to play".to_string().into());
        };
        let id = first.video_id.clone();
        self.set_queue(vec![first], 0)?;
        // A guest's song went to the Party; its radio is the host's to find.
        // A host's may only have joined the queue.
        if self.remote_view().is_some() || self.current_song().is_none_or(|s| s.video_id != id) {
            return Ok(());
        }
        // The radio comes after the song has started, which plays on (from
        // a download or the cache) even when the radio can't be had.
        let items = match self.client.queue(Some(&id), None) {
            Ok((items, _)) => items,
            Err(e) => {
                tonearm_core::audio::note(&format!("no radio for {id}: {e}"));
                return Ok(());
            }
        };
        let more: Vec<Song> = items.iter().filter_map(song).filter(|s| s.video_id != id).collect();
        let mut queue = self.queue.lock().unwrap();
        // Only songs people queued may follow it.
        if queue.queued_end() == queue.items().len() && queue.current().is_some_and(|s| s.video_id == id) {
            queue.extend_autoplay(more);
            drop(queue);
            self.changed();
        }
        Ok(())
    }

    /// A card's play button: an album, playlist or mix plays from its
    /// start, an artist plays the songs on their page, a song its radio.
    pub fn play_item(self: Arc<Self>, item: Item) -> Result<(), TonearmError> {
        if item.video_id.is_some() {
            return self.play_radio(item);
        }
        if let Some(id) = item.browse_id.clone().filter(|id| id.starts_with(tonearm_core::spotify::PREFIX)) {
            self.spotify_page(&id)?;
            return self.spotify_play(id, None, false);
        }
        // A Tonearm mix: its songs, kept here, in the order they mix,
        // played from the mix so they mix. YouTube Music has no such
        // playlist, and answered 400.
        let dj = [&item.browse_id, &item.playlist_id].into_iter().flatten().find(|id| tonearm_core::dj::is_dj(id));
        if dj.is_some_and(|id| id == tonearm_core::dj::live::ID) {
            return self.dj_begin(tonearm_core::dj::live::last_style(), false);
        }
        if let Some(id) = dj.cloned() {
            let page = tonearm_core::dj::page(&id)?;
            let songs: Vec<Song> = songs_of(&page).iter().filter_map(song).collect();
            return self.set_queue_from_playlist(songs, 0, Some(id));
        }
        // Its playlist's queue, or the songs listed on its page; an
        // upcoming album plays the songs already out.
        let items = tonearm_core::menu::card_songs(&self.client, &pages::core_item(&item))?;
        let songs: Vec<Song> = items.iter().filter_map(song).collect();
        if songs.is_empty() {
            return Err("Nothing to play".to_string().into());
        }
        tonearm_core::list_order::started(item.browse_id.as_deref(), None);
        self.set_queue_from_playlist(songs, 0, item.playlist_id.clone())
    }

    /// An artist's shuffle or radio button, as YouTube Music starts them.
    pub fn play_watch(&self, item: Item) -> Result<(), TonearmError> {
        let (items, _) = self.client.queue_with(
            item.video_id.as_deref(),
            item.playlist_id.as_deref(),
            item.params.as_deref(),
        )?;
        let songs: Vec<Song> = items.iter().filter_map(song).collect();
        if songs.is_empty() {
            return Err("Nothing to play".to_string().into());
        }
        self.set_queue_from_playlist(songs, 0, item.playlist_id.clone())
    }

    /// Plays `songs` from `index`, in place of the queue.
    pub fn set_queue(&self, songs: Vec<Song>, index: u32) -> Result<(), TonearmError> {
        // Asked for by voice or in the car, where a guest can't be asked
        // how much of the list to add.
        if self.party_guest_tap(&songs, index as usize) {
            return Ok(());
        }
        self.set_queue_from_playlist(songs, index, None)
    }

    fn set_queue_from_playlist(
        &self,
        songs: Vec<Song>,
        index: u32,
        playlist_id: Option<String>,
    ) -> Result<(), TonearmError> {
        let mixed = playlist_id
            .as_ref()
            .is_some_and(|id| tonearm_core::dj::mixed_playlists().contains(id));
        self.start_list(songs, index, playlist_id, false, mixed)
    }

    /// As `set_queue_from_playlist`, with `in_order` keeping the list's
    /// order with shuffle on, and `mix` whether it plays mixed.
    pub(crate) fn start_list(
        &self,
        songs: Vec<Song>,
        index: u32,
        playlist_id: Option<String>,
        in_order: bool,
        mix: bool,
    ) -> Result<(), TonearmError> {
        let preview = self.preview_start.swap(false, Ordering::SeqCst);
        // A guest's pick goes to the Party. Their own queue stays as it is.
        if party::guest() {
            self.drop_playing_from(true);
            if preview || in_order {
                self.resume_at.lock().unwrap().take();
                return Err(tonearm_core::party_list::NO_MIX.to_string().into());
            }
            self.party_guest_list(songs, index as usize);
            return Ok(());
        }
        // Not a mix played from its own place, nor the DJ.
        let waits = !preview && !in_order && playlist_id.as_deref() != Some(tonearm_core::dj::live::ID);
        if waits && self.party_host_pick(&songs, index as usize, &playlist_id, mix) {
            return Ok(());
        }
        let first = songs.get(index as usize).map_or("", |s| s.title.as_str());
        tonearm_core::queue_log::note(&format!("picked here ({})", playlist_id.as_deref().unwrap_or("")), songs.len(), first);
        crate::playing::log(&format!("queue replaced: picked here, {} songs from {first}", songs.len()));
        let artist = songs.get(index as usize).and_then(|s| s.artists.first()).and_then(|a| a.id.as_deref());
        tonearm_core::list_order::started(playlist_id.as_deref(), artist);
        // Anything else played ends a preview, here or on a remote's device,
        // and a queue set aside for one: what was picked wins.
        self.preview_mix.lock().unwrap().take();
        let mut set_aside = None;
        if !preview {
            let keeps = party::hosts_here();
            let mut held = self.held.lock().unwrap();
            set_aside = held.take();
            if let Some(held) = &set_aside {
                let mut queue = self.queue.lock().unwrap();
                if keeps {
                    // The songs people queued in it stay next (`start_keeping`).
                    held.session.put_in(&mut queue, resume::from_saved);
                } else {
                    queue.repeat = held.session.repeat;
                }
            }
        }
        if self.connect_play_list(&songs, index as usize, None, mix, None, preview) {
            self.drop_playing_from(true);
            return Ok(());
        }
        if preview {
            self.hold_queue();
        } else {
            self.queue_replaced(set_aside);
        }
        self.take_playing_from();
        self.plans.lock().unwrap().forget();
        self.stop_spotify_filling();
        self.mix_mode.store(mix, Ordering::SeqCst);
        if mix {
            tonearm_core::analysis::set_enabled(true);
        }
        let dj = playlist_id.as_deref() == Some(tonearm_core::dj::live::ID);
        *self.playlist_origin.lock().unwrap() = playlist_id;
        self.analyze_when_needed();
        // Loading before the queue moves, so the new song is never shown at
        // the last one's place (see `step`).
        self.loading.store(true, Ordering::SeqCst);
        let hosts = !preview && party::hosts_here();
        // The same list played again gets its radio again.
        self.topped_for.lock().unwrap().clear();
        {
            let mut queue = self.queue.lock().unwrap();
            if hosts {
                queue.start_keeping(songs, index as usize, in_order, in_order, |a, b| a.video_id == b.video_id);
            } else if in_order {
                queue.replace(songs, index as usize);
            } else {
                queue.start(songs, index as usize);
            }
        }
        if dj {
            self.dj_took_over();
        }
        if hosts {
            self.party_list_started();
        }
        // A preview stops after its pair; `held` keeps the repeat mode.
        if self.held.lock().unwrap().is_some() {
            self.queue.lock().unwrap().repeat = Repeat::Off;
        }
        self.changed();
        self.play_current()
    }

    /// Plays the song at `index` in the queue.
    pub fn skip_to(&self, index: u32) -> Result<(), TonearmError> {
        if self.party_remote_skip(index as usize) || self.connect_remote_skip(index as usize) {
            return Ok(());
        }
        let index = self.party_bring(index as usize);
        self.step(|_| Some(Step::Play(index)))
    }

    pub fn next(&self) -> Result<(), TonearmError> {
        let status = &self.audio.status;
        crate::playing::log(&format!(
            "song change: next at {:.1} of {:.1} s",
            status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0,
            status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0
        ));
        if self.remote("next", serde_json::json!({})) {
            // A remote shows the skip at once (see the core's Link).
            self.changed();
            return Ok(());
        }
        self.step(|queue| Some(queue.next()))
    }

    pub fn previous(&self) -> Result<(), TonearmError> {
        if self.remote("previous", serde_json::json!({})) {
            self.changed();
            return Ok(());
        }
        let position = match self.waiting() {
            Some((_, ms)) => ms,
            // A song that never started (still loading, or failed) is at its
            // top: the engine's place is still the last song's, which made
            // Previous only restart this one instead of going back.
            None if !self.song_started() => 0,
            None => self.audio.status.position_ms.load(Ordering::SeqCst),
        };
        self.step(|queue| Some(queue.previous(position)))
    }

    /// The song before, however far into this one: a swipe back, where the
    /// previous button would start this one again. A remote asks the
    /// other device for the same (one too old to know does Previous).
    pub fn back(&self) -> Result<(), TonearmError> {
        if self.remote("previous", serde_json::json!({ "song": true })) {
            self.changed();
            return Ok(());
        }
        self.step(|queue| Some(queue.previous(0)))
    }

    /// The song Back goes to, for the covers and the mini player to show
    /// beside the song playing. A Tonearm Connect remote's comes from the
    /// active device; a Party guest's isn't known.
    pub fn song_before(&self) -> Option<Song> {
        if self.party_remote_view().is_some() {
            return None;
        }
        if self.connect_remote_view().is_some() {
            return self.connect_remote_before();
        }
        let queue = self.queue.lock().unwrap();
        match queue.previous(0) {
            Step::Play(at) if at != queue.index() => queue.items().get(at).cloned(),
            _ => None,
        }
    }

    /// Moves the song at `from` in the queue to `to`, as a row dragged in
    /// the queue view. The song playing carries on.
    pub fn move_in_queue(&self, from: u32, to: u32) {
        if self.party_remote_move(from as usize, to as usize) {
            return;
        }
        if self.connect_remote_view().is_some() {
            self.connect_remote_move(from as usize, to as usize);
            self.changed();
            return;
        }
        self.queue.lock().unwrap().move_item(from as usize, to as usize);
        self.changed();
    }

    /// The list playing was sorted, its songs now as in `songs`: the queue
    /// follows. Not a Party's or a remote's, which another device keeps.
    pub fn follow_order(&self, songs: Vec<Item>) {
        if self.remote_view().is_some() {
            return;
        }
        let songs = self.list_songs(songs);
        self.queue.lock().unwrap().follow_order(&songs, |song| song.video_id.clone());
        self.changed();
    }

    // ------------------------------------------------------ a song's menu

    /// Play next: right after the song playing, as on desktop. Gives what
    /// to tell the user, empty when the song simply starts.
    pub fn play_next(&self, item: Item) -> Result<String, TonearmError> {
        let song = song(&pages::core_item(&item)).ok_or_else(|| "Nothing to play".to_string())?;
        // A guest in a Party adds to the Party instead.
        if let Some(told) = self.party_guest_add(&song, true).or_else(|| self.connect_add(&song, true)) {
            return Ok(told);
        }
        // The votes say what is next.
        if party::by_votes() {
            return self.add_to_queue(item);
        }
        let (id, title) = (song.video_id.clone(), song.title.clone());
        let added = self.queue.lock().unwrap().play_next(song, |s| s.video_id == id);
        if matches!(added, Added::Started | Added::Added) {
            self.party_host_added(&id);
        }
        self.after_adding(added, format!("{title} plays next"), format!("{title} already plays next"))
    }

    /// Add to queue: after the songs queued before it, ahead of the rest of
    /// the list, unless it is queued already.
    pub fn add_to_queue(&self, item: Item) -> Result<String, TonearmError> {
        let song = song(&pages::core_item(&item)).ok_or_else(|| "Nothing to add".to_string())?;
        if let Some(told) = self.party_guest_add(&song, false).or_else(|| self.connect_add(&song, false)) {
            return Ok(told);
        }
        let (id, title) = (song.video_id.clone(), song.title.clone());
        let added = self.queue_by_hand(song, None, false);
        if added == Added::AlreadyQueued && self.party_vote_again(&id, None) {
            return Ok(tonearm_core::party_list::voted_for(&title));
        }
        self.after_adding(added, format!("Added {title} to the queue"), String::new())
    }

    /// What an item's long press offers, as the desktop's right click does.
    pub fn menu(&self, item: Item, place: menu::MenuPlace) -> menu::Menu {
        let playing = item.video_id.is_some()
            && self.queue.lock().unwrap().current().map(|s| &s.video_id) == item.video_id.as_ref();
        let context = tonearm_core::menu::Context {
            album_looked: place.album_looked,
            page: place.page.as_deref(),
            signed_in: self.client.signed_in(),
            playing,
            liked: item.video_id.as_ref().is_some_and(|id| self.liked.lock().unwrap().get(id) == Some(&true)),
            followed: place.followed,
            downloads: true,
            mix: playing && self.share_pair().is_some(),
            last_mix: playing && tonearm_core::mix_report::last().is_some(),
            enhances: tonearm_core::mix_lessons::is_developer(),
            party_now: self.party_guest_picks_now(),
            queued: place.queued,
            swap: place.queued && item.video_id.clone().is_some_and(|id| self.party_can_swap(id)),
            pinned: self.is_pinned(item.clone()),
            own: place.own,
            on_page: place.on_page,
            play_beside: place.on_page || place.on_card,
            // An artist's page has no shuffle button of its own.
            shuffle_beside: place.on_page && item.kind != ItemKind::Artist,
            // Nor a download one, and neither does a Spotify playlist's.
            download_beside: place.on_page
                && item.kind != ItemKind::Artist
                && !item.browse_id.as_ref().is_some_and(|id| id.starts_with(tonearm_core::spotify::PREFIX)),
            save_beside: place.on_page && item.library_playlist.is_some(),
            follow_beside: place.on_page,
            sound_sync: place.sound_sync,
        };
        menu::menu(&item, &context)
    }

    /// Whether a song is in any of the user's playlists, for the mini
    /// player's tick. False signed out, None when YouTube can't say.
    pub fn in_a_playlist(&self, video_id: String) -> Option<bool> {
        if !self.client.signed_in() {
            return Some(false);
        }
        self.client.in_a_playlist_read(&video_id).ok()
    }

    /// Whether the user has liked a song, for Now Playing's heart. Asks
    /// YouTube Music once per song. None signed out, or when it can't say.
    pub fn is_liked(&self, video_id: String) -> Option<bool> {
        if let Some(known) = self.liked.lock().unwrap().get(&video_id) {
            return Some(*known);
        }
        let liked = self.client.liked(&video_id).ok().flatten()?;
        let mut cache = self.liked.lock().unwrap();
        if cache.len() >= 200 {
            cache.clear();
        }
        // A like set meanwhile wins over what was read.
        Some(*cache.entry(video_id).or_insert(liked))
    }

    /// Likes a song, or takes the like back.
    pub fn set_liked(&self, video_id: String, like: bool) -> Result<(), TonearmError> {
        self.liked.lock().unwrap().insert(video_id.clone(), like);
        let result = self.client.rate(&video_id, like);
        if result.is_err() {
            self.liked.lock().unwrap().remove(&video_id);
        } else {
            self.lastfm_love(&video_id, like);
        }
        Ok(result?)
    }

    /// Tells Last.fm of a like or a like taken back, when that is on, for a
    /// song in the queue (the names come from there; the service checks
    /// the setting).
    fn lastfm_love(&self, video_id: &str, on: bool) {
        let song = {
            let queue = self.queue.lock().unwrap();
            queue.items().iter().find(|s| s.video_id == video_id).cloned()
        };
        let Some(song) = song else { return };
        let item = song_item(&song);
        self.services.send(services::Event::Love {
            title: song.title.clone(),
            artist: tonearm_core::listen::lead_artist(&item.artists, &song.artist),
            on,
        });
    }

    /// Likes a song on YouTube Music.
    pub fn like(&self, video_id: String) -> Result<(), TonearmError> {
        self.set_liked(video_id, true)
    }

    /// An album's or playlist's menu Play or Shuffle: all its songs.
    pub fn play_collection(&self, item: Item, shuffle: bool) -> Result<(), TonearmError> {
        let items = tonearm_core::menu::collection_songs(&self.client, &pages::core_item(&item))?;
        let songs: Vec<Song> = items.iter().filter_map(song).collect();
        if songs.is_empty() {
            return Err("There are no songs in it".to_string().into());
        }
        let songs = if shuffle { tonearm_core::queue::shuffled(songs) } else { songs };
        tonearm_core::list_order::started(item.browse_id.as_deref(), None);
        self.set_queue_from_playlist(songs, 0, item.playlist_id.clone())
    }

    /// An artist's shuffle or radio from their menu, as the desktop plays
    /// them: their page's own, or their top songs.
    pub fn play_artist(&self, artist_id: String, shuffle: bool) -> Result<(), TonearmError> {
        let items = tonearm_core::menu::artist_songs(&self.client, &artist_id, shuffle)?;
        let songs: Vec<Song> = items.iter().filter_map(song).collect();
        if songs.is_empty() {
            return Err("Nothing to play".to_string().into());
        }
        self.set_queue_from_playlist(songs, 0, None)
    }

    /// Saves an album or playlist to the library, or takes it out. Gives
    /// what to tell the user.
    pub fn set_saved(&self, playlist_id: String, save: bool, title: String) -> Result<String, TonearmError> {
        self.client.rate_playlist(&playlist_id, save)?;
        Ok(if save {
            format!("Saved {title} to your library")
        } else {
            format!("Removed {title} from your library")
        })
    }

    /// Follows an artist, or stops. Gives what to tell the user.
    pub fn follow(&self, channel_id: String, follow: bool, name: String) -> Result<String, TonearmError> {
        self.client.subscribe(&channel_id, follow)?;
        tonearm_core::now_panel::followed(&channel_id, follow);
        Ok(if follow { format!("Following {name}") } else { format!("Stopped following {name}") })
    }

    /// The ids of the playlists the user made: `Client::own_playlists`.
    pub fn own_playlists(&self) -> Result<Vec<String>, TonearmError> {
        Ok(self.client.own_playlists()?)
    }

    /// Makes an empty playlist on YouTube Music, and gives its id.
    pub fn create_playlist(&self, name: String, privacy: PlaylistPrivacy) -> Result<String, TonearmError> {
        let privacy = match privacy {
            PlaylistPrivacy::Public => "PUBLIC",
            PlaylistPrivacy::Unlisted => "UNLISTED",
            PlaylistPrivacy::Private => "PRIVATE",
        };
        Ok(self.client.create_seen_by(&name, "", privacy, &[])?)
    }

    /// Adds a song to one of the user's playlists, giving its place there
    /// (`set_video_id`, for taking it out again), or None when it was in
    /// the playlist already. A Spotify playlist gets the Spotify song.
    pub fn add_to_playlist(&self, playlist_id: String, item: Item) -> Result<Option<String>, TonearmError> {
        Ok(self.client.add_song_placed(&playlist_id, &pages::core_item(&item))?)
    }

    /// Where a song can be saved, for the Add to playlist sheet: the
    /// core's `save_choices`, Liked Music and the user's playlists of both
    /// services, ticked where a YouTube song is already. Blocking.
    pub fn save_targets(&self, item: Item) -> Result<Vec<SaveTarget>, TonearmError> {
        Ok(self
            .client
            .save_choices(&pages::core_item(&item))?
            .into_iter()
            .map(|t| SaveTarget {
                spotify: tonearm_core::spotify::is_playlist(&t.id),
                id: t.id,
                title: t.title,
                line: t.line,
                art: t.art,
                contains: t.contains,
            })
            .collect())
    }

    /// Tells `found` each of `targets` (as `save_targets` gave them), of
    /// either service, that has the song, as they are read: Spotify doesn't
    /// say with the list, and for a music-only track neither does YouTube.
    /// Blocking.
    pub fn playlists_holding(&self, item: Item, targets: Vec<SaveTarget>, found: std::sync::Arc<dyn PlaylistFound>) {
        let targets: Vec<tonearm_core::innertube::SaveTarget> = targets
            .into_iter()
            .map(|t| tonearm_core::innertube::SaveTarget {
                id: t.id,
                title: t.title,
                line: t.line,
                art: t.art,
                contains: t.contains,
            })
            .collect();
        self.client.playlists_holding(&pages::core_item(&item), &targets, |id| found.found(id));
    }

    /// Takes every copy of a song out of one of the user's playlists, of
    /// either service.
    pub fn remove_song_from_playlist(&self, playlist_id: String, item: Item) -> Result<(), TonearmError> {
        Ok(self.client.take_out_of_playlist(&playlist_id, &pages::core_item(&item))?)
    }

    /// "Recommended" under a playlist of the user's own, as the desktop's:
    /// up to ten songs like the playlist's `songs` (video ids), leaving out
    /// those and the ones `shown` before. Blocking: call it off the main
    /// thread.
    pub fn recommended(&self, songs: Vec<String>, shown: Vec<String>) -> Vec<Item> {
        let shown: std::collections::HashSet<String> = shown.into_iter().collect();
        // An empty playlist: songs like what was played lately instead.
        let songs = if songs.is_empty() {
            let taste = self.taste.lock().unwrap();
            taste.recent(true, 8).into_iter().filter_map(|i| i.video_id).collect()
        } else {
            songs
        };
        tonearm_core::recommend::pick(&self.client, &songs, &shown).iter().map(pages::item).collect()
    }

    /// Takes a song row out of one of the user's playlists, as the
    /// desktop's "Remove from playlist": the copy the row is. Gives what to
    /// tell the user.
    pub fn remove_from_playlist(&self, playlist_id: String, item: Item) -> Result<String, TonearmError> {
        // A Spotify song's place is enough; it may not be matched yet.
        let Some(set) = item.set_video_id.as_deref() else {
            return Err("That song can't be taken out here".to_string().into());
        };
        self.client.remove_from_playlist(&playlist_id, item.video_id.as_deref().unwrap_or_default(), set)?;
        Ok(format!("Removed {} from the playlist", item.title))
    }

    /// The queue, or for a guest the Party's: the host's song, then what
    /// plays next there.
    pub fn queue(&self) -> Vec<Song> {
        if let Some(remote) = self.remote_view() {
            return remote.songs;
        }
        self.queue.lock().unwrap().items().to_vec()
    }

    /// What is still to come, in its headed parts, by place in `queue`.
    /// Empty for another of the account's devices, whose queue comes without
    /// them.
    pub fn queue_parts(&self) -> Vec<QueuePart> {
        let (from, parts) = if let Some(host) = self.party_host_queue() {
            (None, host.parts())
        } else if self.remote_view().is_some() {
            return Vec::new();
        } else {
            (self.playing_from().map(|f| f.name), self.queue.lock().unwrap().parts())
        };
        parts
            .into_iter()
            .map(|(part, places)| QueuePart {
                heading: part.heading(from.as_deref()),
                start: places.start as u32,
                end: places.end as u32,
                dj: part == tonearm_core::queue::Part::Dj,
            })
            .collect()
    }

    /// The song playing, or the one the queue is on. A guest's is the host's.
    pub fn now_playing(&self) -> Option<Song> {
        if let Some(remote) = self.remote_view() {
            return remote.songs.into_iter().next();
        }
        self.current_song()
    }

    /// Shuffle on mixes the songs after the one playing; off puts the
    /// queue back in its order.
    pub fn set_shuffle(&self, on: bool) {
        if self.connect_remote_shuffle(on) || self.remote_view().is_some() {
            return;
        }
        if !on {
            self.take_out_suggestions();
        }
        self.queue.lock().unwrap().set_shuffle(on, |a, b| a.video_id == b.video_id);
        self.changed();
    }

    pub fn set_repeat(&self, mode: RepeatMode) {
        let repeat = match mode {
            RepeatMode::Off => Repeat::Off,
            RepeatMode::All => Repeat::All,
            RepeatMode::One => Repeat::One,
        };
        if self.connect_remote_repeat(repeat) || self.remote_view().is_some() {
            return;
        }
        self.repeat_here(repeat);
    }

    /// Pauses, or for a guest asks the host to.
    pub fn pause(&self) {
        if self.remote("pause", serde_json::json!({})) {
            return;
        }
        // A song still being found, or waiting for a connection, waits too.
        if self.remote_view().is_none() {
            self.stand_down();
        } else {
            self.pause_here();
        }
    }

    /// Pauses this phone's own player for a call, another app's sound or
    /// unplugged headphones. A song still being found waits too, or it would
    /// start over the other app.
    pub fn give_way(&self) {
        if self.remote_view().is_none() {
            self.stand_down();
        }
    }

    /// The phone's audio outputs changed: a car, earbuds or headphones
    /// connected or left. The song moves onto the output in use now.
    pub fn audio_devices_changed(&self) {
        self.audio.reopen_output();
    }

    /// Sends the plays waiting for Last.fm and YouTube Music now. Blocks
    /// until both have gone or failed.
    pub fn send_waiting(&self) {
        if let Some(last) = self.services.send_waiting(&self.client).last() {
            self.history_top_is(last);
        }
    }

    pub fn resume(self: Arc<Self>) {
        if self.remote("play", serde_json::json!({})) {
            return;
        }
        // The engine holds the host's song, which the host isn't playing: not for this phone to start.
        if self.party_engine_borrowed() {
            return;
        }
        // The song put back from last time opens now, at its place.
        if self.play_waiting() {
            return;
        }
        self.play_hold.set(true);
        self.audio.play();
    }

    pub fn seek(&self, seconds: f32) {
        if self.remote("seek", serde_json::json!({ "ms": (seconds.max(0.0) * 1000.0) as u64 })) {
            return;
        }
        // A song put back and not opened yet moves its starting place.
        if let Some((song, _)) = self.waiting() {
            *self.resume_at.lock().unwrap() = Some((song.video_id, (seconds.max(0.0) * 1000.0) as u64));
            self.changed();
            return;
        }
        let ms = (seconds.max(0.0) * 1000.0) as u64;
        if self.seek_hold.move_start(ms) {
            self.changed();
            return;
        }
        self.seek_hold.set(ms);
        self.audio.seek(seconds);
    }

    /// The mix into the song playing, while it is still going: how long it
    /// runs and how far in it is, both in milliseconds. Zero length when
    /// the song didn't come in by a mix, or another has come on since.
    pub fn mix_shown(&self) -> MixState {
        // A Tonearm Connect remote: the active device's mix, as it says.
        if let Some(mix) = self.connect_remote_mix_in() {
            return mix;
        }
        // A Party guest: the host's mix, which this phone may be playing too.
        if let Some(mix) = self.party_mix_in() {
            return mix;
        }
        self.mix_under_way(true)
    }

    /// `mix_shown`, or with `animated` false any mix or Automix crossfade
    /// under way, for the status line's Mixing.
    pub(crate) fn mix_under_way(&self, animated: bool) -> MixState {
        let shown = self.mixing.lock().unwrap();
        // How far the engine has got through the mix: none until the old
        // song reaches it, standing still while paused.
        let status = &self.audio.status;
        let length_ms = status.mix_length_ms.load(Ordering::SeqCst);
        let elapsed_ms = status.mix_elapsed_ms.load(Ordering::SeqCst);
        let ours = |m: &&MixShown| m.generation == self.generation.load(Ordering::SeqCst) && (m.animate || !animated);
        match shown.as_ref().filter(ours) {
            Some(_) if length_ms > 0 && elapsed_ms < length_ms => MixState { length_ms, elapsed_ms },
            // Handed over, the engine waiting for the old song's downbeat
            // (a second or so at most): as good as begun.
            Some(m) if length_ms == 0 && m.started.elapsed() < std::time::Duration::from_millis(2500) => {
                MixState { length_ms: m.length_ms, elapsed_ms: 0 }
            }
            _ => MixState { length_ms: 0, elapsed_ms: 0 },
        }
    }

    /// The song's place to the millisecond, as Tonearm Connect and a Party
    /// send it: for the lyrics and the seek bar, which Media3's own clock
    /// can leave a second or more off (it runs on from the last state it
    /// was given, through stalls the core waits out).
    pub fn position_now_ms(&self) -> u64 {
        let playback = self.playback();
        if self.remote_view().is_none() && playback.state == PlayState::Playing {
            playback.position_ms + self.audio.status.position_age_ms()
        } else {
            playback.position_ms
        }
    }

    /// Where playback stands. A guest's is the host's song, as the host
    /// last told it and run on since.
    pub fn playback(&self) -> Playback {
        if let Some(remote) = self.remote_view() {
            return Playback {
                state: if remote.clock.playing && !remote.muted { PlayState::Playing } else { PlayState::Paused },
                position_ms: remote.clock.position_ms(),
                duration_ms: remote.clock.duration_ms(),
                error: String::new(),
                index: 0,
                version: self.version.load(Ordering::SeqCst),
                repeat: repeat_mode(remote.repeat),
                shuffle: remote.shuffle,
                smart: false,
                party: remote.line,
                connect: remote.connect,
                can_move: remote.reach.moves,
                can_pause: remote.reach.pauses,
            };
        }
        let status = &self.audio.status;
        if let Some((song, ms)) = self.waiting().filter(|_| !self.loading.load(Ordering::SeqCst)) {
            let queue = self.queue.lock().unwrap();
            return Playback {
                state: PlayState::Paused,
                position_ms: ms,
                duration_ms: (lyrics::seconds_of(&song.duration) * 1000.0) as u64,
                error: String::new(),
                index: queue.index() as u32,
                version: self.version.load(Ordering::SeqCst),
                repeat: repeat_mode(queue.repeat),
                shuffle: queue.shuffle(),
                smart: queue.smart(),
                party: String::new(),
                connect: false,
                can_move: true,
                can_pause: true,
            };
        }
        let note = self.note.lock().unwrap().clone();
        let state = if self.loading.load(Ordering::SeqCst) {
            PlayState::Loading
        } else if !note.is_empty() {
            PlayState::Failed
        } else {
            match self.play_hold.apply(status.state.load(Ordering::SeqCst)) {
                audio::LOADING => PlayState::Loading,
                audio::PLAYING => PlayState::Playing,
                audio::PAUSED => PlayState::Paused,
                audio::ENDED => PlayState::Ended,
                audio::FAILED => PlayState::Failed,
                _ => PlayState::Idle,
            }
        };
        let refused = state == PlayState::Failed && !note.is_empty();
        let error = if note.is_empty() {
            status.error.lock().map(|e| tonearm_core::plain::plain(&e)).unwrap_or_default()
        } else {
            note
        };
        let queue = self.queue.lock().unwrap();
        // While the next song's stream is found, or when there was none, the
        // engine still holds the last song's place; the new one starts from
        // the top.
        let loading = state == PlayState::Loading || refused;
        // Until the engine has the song open (a song restored at start, one
        // still loading), its length is the one the song's row lists, and a
        // restored song's place is where it will start.
        let current = queue.current();
        let listed_ms = current.map_or(0, |s| (lyrics::seconds_of(&s.duration) * 1000.0) as u64);
        let engine_ms = status.duration_ms.load(Ordering::SeqCst);
        let resume_ms = self
            .resume_at
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(id, _)| current.is_some_and(|s| s.video_id == *id))
            .map(|(_, ms)| *ms);
        Playback {
            state,
            position_ms: match resume_ms {
                Some(ms) if state == PlayState::Idle => ms,
                // Loading: where it will start, if part way in.
                _ if loading => self.seek_hold.apply(0, false),
                _ => self
                    .seek_hold
                    .apply(status.position_ms.load(Ordering::SeqCst).saturating_sub(self.cast_lag_ms()), state == PlayState::Playing),
            },
            duration_ms: if loading || engine_ms == 0 { listed_ms } else { engine_ms },
            error,
            index: queue.index() as u32,
            version: self.version.load(Ordering::SeqCst),
            repeat: repeat_mode(queue.repeat),
            shuffle: queue.shuffle(),
            smart: queue.smart(),
            party: String::new(),
            connect: false,
            can_move: true,
            can_pause: true,
        }
    }
}

fn repeat_mode(repeat: Repeat) -> RepeatMode {
    match repeat {
        Repeat::Off => RepeatMode::Off,
        Repeat::All => RepeatMode::All,
        Repeat::One => RepeatMode::One,
    }
}

impl Tonearm {
    /// The core's lyrics for a song, kept by the core once found.
    fn core_lyrics(&self, video_id: String, title: String, artist: String, seconds: f32) -> Option<tonearm_core::lyrics::Lyrics> {
        // The queue's own name for the song wins: the app's can still be
        // the last song's for a moment as the next one comes on, which
        // would find the wrong song's lyrics.
        // A Party guest's or a Tonearm Connect remote's song is in the other
        // device's queue, not this phone's. Without its length the services
        // that time each syllable can't tell recordings apart.
        let remote = self.remote_view();
        let queued = {
            let queue = self.queue.lock().unwrap();
            queue.items().iter().find(|s| s.video_id == video_id).cloned()
        }
        .or_else(|| remote.as_ref()?.songs.iter().find(|s| s.video_id == video_id).cloned());
        let (title, artist) = match &queued {
            Some(song) => (song.title.clone(), song.artist.clone()),
            None => (title, artist),
        };
        let playing_there = remote.as_ref().filter(|r| r.songs.first().is_some_and(|s| s.video_id == video_id));
        let video = queued.as_ref().is_some_and(|s| s.is_video);
        let seconds = if seconds > 0.0 {
            seconds
        } else {
            queued
                .map(|s| lyrics::seconds_of(&s.duration))
                .filter(|s| *s > 0.0)
                .or_else(|| playing_there.map(|r| r.clock.duration_ms() as f32 / 1000.0))
                .unwrap_or(0.0)
        };
        let query = tonearm_core::lyrics::Query {
            video_id: &video_id,
            title: &title,
            artist: &artist,
            seconds,
            video,
        };
        tonearm_core::lyrics::fetch(&self.client, &query)
    }

    /// Searches and finds links as the cookie's owner. False when it isn't
    /// a signed-in cookie. `own` is a session made in the phone's web view,
    /// which the core rotates as a browser would. A session copied in from
    /// elsewhere (a desktop's pasted cookie) is never rotated, or the copies
    /// would sign each other out.
    fn apply(&self, cookie: &str, own: bool) -> bool {
        let ok = self.client.set_session(Some(cookie), own);
        if ok {
            self.resolver.set_cookie(Some(cookie.to_string()));
        }
        ok
    }

    /// What a Party guest or a Tonearm Connect remote shows in place of
    /// this phone's own player. None while it shows its own.
    /// Forgets a page that is gone (a playlist deleted): out of the history,
    /// Quick access and YouTube Music's picks, so Home stops showing it.
    pub(crate) fn forget_page(&self, id: &str) {
        let text = {
            let mut taste = self.taste.lock().unwrap();
            taste.forget(id).then(|| taste.serialize())
        };
        if let Some(text) = text {
            std::thread::spawn(move || history::History::save(text));
        }
        tonearm_core::quick_access::forget(id);
    }

    pub(crate) fn remote_view(&self) -> Option<party::Remote> {
        self.party_remote_view().or_else(|| self.connect_remote_view())
    }

    /// As a Party guest or a Tonearm Connect remote, sends `command` to the
    /// other device instead of doing it here. False when this phone plays
    /// its own.
    pub(crate) fn remote(&self, command: &str, args: serde_json::Value) -> bool {
        self.party_remote(command, args.clone()) || self.connect_remote(command, args)
    }

    pub(crate) fn changed(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// The song this phone's own queue is on, whatever a Party shows.
    pub(crate) fn current_song(&self) -> Option<Song> {
        self.queue.lock().unwrap().current().cloned()
    }

    /// Pauses this phone's own player, never a Party's host.
    pub(crate) fn pause_here(&self) {
        self.play_hold.set(false);
        self.audio.pause();
        // A guest listening here is not started again by the Party's next beat.
        self.party_paused_here();
    }

    /// Stops as another device plays. A song still being found doesn't start
    /// here after all, and waits at its place.
    pub(crate) fn stand_down(&self) {
        {
            let _turn = self.turn.lock().unwrap();
            if self.loading.load(Ordering::SeqCst) || self.audio.status.state.load(Ordering::SeqCst) == audio::LOADING {
                self.new_request();
                let place = self.seek_hold.apply(0, false);
                *self.resume_at.lock().unwrap() = self.queue.lock().unwrap().current().map(|s| (s.video_id.clone(), place));
                self.seek_hold.clear();
                self.audio.stop();
                self.loading.store(false, Ordering::SeqCst);
            }
        }
        self.pause_here();
    }

    /// Says what came of adding a song to the queue, and starts it when the
    /// queue was empty.
    pub(crate) fn after_adding(&self, added: Added, done: String, next: String) -> Result<String, TonearmError> {
        self.changed();
        Ok(match added {
            Added::Started => {
                self.play_current()?;
                String::new()
            }
            Added::Added => done,
            Added::Playing => "That is playing now".into(),
            Added::AlreadyNext => next,
            Added::AlreadyQueued => "That is already in the queue".into(),
        })
    }

    /// This phone's own queue repeats so. Autoplay's songs may have gone, so
    /// it can ask for them again.
    pub(crate) fn repeat_here(&self, repeat: Repeat) {
        self.queue.lock().unwrap().set_repeat(repeat);
        self.topped_for.lock().unwrap().clear();
        self.changed();
    }

    /// Whether `top_up` has something to do: the queue wants autoplay and
    /// the last song's radio is not asked for yet. Cheap, for the queue
    /// thread to check often.
    fn wants_top_up(&self) -> bool {
        // Nothing joins a preview's pair (`held`): it ends there.
        if self.spotify_filling() || self.held.lock().unwrap().is_some() {
            return false;
        }
        let queue = self.queue.lock().unwrap();
        queue.wants_autoplay()
            && queue
                .items()
                .last()
                .is_some_and(|last| *self.topped_for.lock().unwrap() != last.video_id)
    }

    /// Adds the last song's radio as autoplay once the queue runs low, so
    /// the music keeps going, as the desktop does. Each last song is asked
    /// about once.
    fn top_up(&self) {
        let last = {
            let queue = self.queue.lock().unwrap();
            if !queue.wants_autoplay() {
                return;
            }
            let Some(last) = queue.items().last().cloned() else { return };
            last
        };
        {
            let mut asked = self.topped_for.lock().unwrap();
            if *asked == last.video_id {
                return;
            }
            *asked = last.video_id.clone();
        }
        // The radio YouTube Music gives for the song or video itself.
        let Ok((items, _)) = self.client.queue(Some(&last.video_id), None) else {
            // Asked again, but not at once: this thread is the only one asking.
            std::thread::sleep(Duration::from_secs(5));
            let mut asked = self.topped_for.lock().unwrap();
            if *asked == last.video_id {
                asked.clear();
            }
            return;
        };
        let mut queue = self.queue.lock().unwrap();
        // Only onto the same queue, still ending with that song, and not one
        // set to repeat meanwhile.
        if queue.repeat != Repeat::Off || queue.items().last().map(|s| &s.video_id) != Some(&last.video_id) {
            return;
        }
        let known: std::collections::HashSet<String> = queue.items().iter().map(|s| s.video_id.clone()).collect();
        let more: Vec<Song> = items.iter().filter_map(song).filter(|s| !known.contains(&s.video_id)).collect();
        if !more.is_empty() {
            self.topped.lock().unwrap().extend(more.iter().map(|s| s.video_id.clone()));
            queue.extend_autoplay(more);
            drop(queue);
            self.changed();
        }
    }

    /// Takes the step `pick` finds in the queue, or none.
    pub(crate) fn step(&self, pick: impl FnOnce(&Queue<Song>) -> Option<Step>) -> Result<(), TonearmError> {
        let turn = self.turn.lock().unwrap();
        let Some(step) = pick(&self.queue.lock().unwrap()) else { return Ok(()) };
        match step {
            Step::Play(index) => {
                // Loading first: between the queue moving on and the new
                // stream loading, the engine still reports the last song's
                // place, which the app would show (and run lyrics from) as
                // the new song's.
                self.dj_leaving(index);
                self.loading.store(true, Ordering::SeqCst);
                self.queue.lock().unwrap().go(index);
                let request = self.new_request();
                drop(turn);
                self.changed();
                self.start_current(request)
            }
            // A song that failed has nothing loaded to go back over: it is
            // opened again, from the phone if it is saved there.
            Step::Restart if !self.song_started() => {
                drop(turn);
                self.play_current()
            }
            Step::Restart => {
                self.audio.seek(0.0);
                self.audio.play();
                Ok(())
            }
            Step::Stop => {
                self.dj_hurry();
                Ok(())
            }
        }
    }

    /// Whether the queue's song is loaded in the engine: not still being
    /// found, and not failed.
    pub(crate) fn song_started(&self) -> bool {
        !self.loading.load(Ordering::SeqCst)
            && self.note.lock().unwrap().is_empty()
            && self.audio.status.state.load(Ordering::SeqCst) != audio::FAILED
    }

    fn new_request(&self) -> u64 {
        self.request.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The turn to start the song found for `request`, unless a newer one
    /// has overtaken it.
    pub(crate) fn turn_for(&self, request: u64) -> Option<std::sync::MutexGuard<'_, ()>> {
        let turn = self.turn.lock().unwrap();
        (self.request.load(Ordering::SeqCst) == request).then_some(turn)
    }

    /// Finds the stream of the queue's song and plays it. A newer request
    /// made meanwhile wins.
    fn play_current(&self) -> Result<(), TonearmError> {
        let request = self.new_request();
        self.start_current(request)
    }

    fn start_current(&self, request: u64) -> Result<(), TonearmError> {
        // The Party's thread reads on while the song is found. The queue has
        // moved already, so requests keep their order and the newest wins.
        if party::on_party_thread() {
            if let Some(me) = connect::core() {
                self.loading.store(true, Ordering::SeqCst);
                std::thread::spawn(move || {
                    if let Err(e) = me.start_current(request) {
                        eprintln!("tonearm: the Party's next song didn't start: {e}");
                    }
                });
                return Ok(());
            }
        }
        let Some(song) = self.queue.lock().unwrap().current().cloned() else {
            self.loading.store(false, Ordering::SeqCst);
            return Ok(());
        };
        // The queue has moved on since: that song is the newer request's.
        if self.request.load(Ordering::SeqCst) != request {
            return Ok(());
        }
        // A song put back from last time starts where it was left.
        let start = self
            .resume_at
            .lock()
            .unwrap()
            .take()
            .filter(|(id, _)| *id == song.video_id)
            .map(|(_, ms)| ms);
        // Shown from the first while it loads, never 0 (see `playback`).
        self.seek_hold.clear();
        self.note.lock().unwrap().clear();
        // A song changed by hand while another plays crossfades into it,
        // when Settings say so. Not a song put back, which has a place.
        let fade = if start.is_some() { None } else { self.manual_fade_seconds() };
        // Fading, the song playing still takes the seeks.
        if fade.is_none() {
            self.seek_hold.open_at(start.unwrap_or(0));
        }
        self.loading.store(true, Ordering::SeqCst);
        // A downloaded or cached copy needs no link and no network, so a
        // download plays with no connection at all.
        let input = match offline::local_file(&song.video_id) {
            Some(path) => audio::Input::File(path),
            None => {
                // Skipping through many songs: wait a beat, and let go of
                // this one when a newer request has already moved on, so
                // the skipped songs are never looked up at all.
                std::thread::sleep(Duration::from_millis(150));
                if self.request.load(Ordering::SeqCst) != request {
                    return Ok(());
                }
                // A music video that wouldn't show plays as its song.
                let song = match self.song_instead(&song) {
                    Some(instead) if self.request.load(Ordering::SeqCst) == request => {
                        if self.swap_version(None, &song.video_id, &instead) {
                            self.changed();
                        }
                        instead
                    }
                    Some(_) => return Ok(()),
                    None => song,
                };
                // A lossless file on a computer at home, when one has it
                // and answers now.
                if let Some((url, headers, _)) = tonearm_core::library_share::song(&song.video_id) {
                    audio::Input::Http { url, headers, cache_as: None }
                } else {
                let mut found = self.resolver.resolve(&song.video_id);
                // No connection: still loading, the song waits for one and
                // then plays, as on Spotify, rather than failing at once.
                // Another song picked meanwhile (one saved on the phone,
                // say) takes over.
                while found.is_err() && !offline::online() {
                    // The last song would go on under this one's name.
                    let Some(turn) = self.turn_for(request) else { return Ok(()) };
                    self.audio.stop();
                    drop(turn);
                    loop {
                        std::thread::sleep(Duration::from_secs(2));
                        if self.request.load(Ordering::SeqCst) != request {
                            return Ok(());
                        }
                        if offline::online() {
                            break;
                        }
                    }
                    found = self.resolver.resolve(&song.video_id);
                }
                if self.request.load(Ordering::SeqCst) != request {
                    return Ok(());
                }
                if let Ok(stream) = &found {
                    status::note_stream(&song.video_id, &stream.url);
                }
                match found {
                    Ok(stream) => audio::Input::Http {
                        url: stream.url,
                        headers: stream.headers,
                        cache_as: Some(song.video_id.clone()),
                    },
                    Err(message) => {
                        let Some(turn) = self.turn_for(request) else { return Ok(()) };
                        // The last song plays on until the next one loads.
                        self.audio.stop();
                        *self.note.lock().unwrap() = message.clone();
                        self.seek_hold.clear();
                        self.loading.store(false, Ordering::SeqCst);
                        drop(turn);
                        let dj = self.queue.lock().unwrap().dj();
                        if dj && tonearm_core::innertube::player::only_this_song(&message) {
                            return self.step(|queue| Some(queue.next()));
                        }
                        return Err(message.into());
                    }
                }
                }
            }
        };
        let input = match fade {
            Some(seconds) => match self.fade_into(input, seconds, request) {
                playing::Faded::Done | playing::Faded::Superseded => return Ok(()),
                // It could not mix (the old song ran out, or the new one
                // would not open in time): it starts the plain way.
                playing::Faded::Cut(input) => input,
            },
            None => input,
        };
        let Some(_turn) = self.turn_for(request) else { return Ok(()) };
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let start = self.seek_hold.take_start();
        // A seek held for the last song is not this one's place.
        self.seek_hold.clear();
        // Any song opened ahead was for the last one.
        self.fade.lock().unwrap().take();
        self.audio.load(input, generation);
        // The queue's song: a video swapped for its song is that song.
        *self.sounding.lock().unwrap() = self.queue.lock().unwrap().current().map(|s| s.video_id.clone());
        // Commands run in order, so the seek lands once the song is open.
        if let Some(ms) = start {
            self.seek_hold.set(ms);
            self.audio.seek(ms as f32 / 1000.0);
        }
        self.loading.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// The song to play in place of `song` when it is a music video that
    /// wouldn't show now (see `tonearm_core::song_version`). Blocks on the
    /// network the first time a video is asked about.
    pub(crate) fn song_instead(&self, song: &Song) -> Option<Song> {
        if !song.is_video {
            return None;
        }
        let item = innertube::model::Item {
            video_id: Some(song.video_id.clone()),
            title: song.title.clone(),
            subtitle: format!("{} • Video", song.artist),
            duration: song.duration.clone(),
            ..Default::default()
        };
        tonearm_core::song_version::instead_of(&self.client, &item).as_ref().and_then(crate::song)
    }

    /// The song playing has run out: what the queue says comes next.
    fn song_ended(&self) {
        let status = &self.audio.status;
        let (at, length) = (status.position_ms.load(Ordering::SeqCst), status.duration_ms.load(Ordering::SeqCst));
        crate::playing::log(&format!("song change: ended at {:.1} of {:.1} s", at as f32 / 1000.0, length as f32 / 1000.0));
        // Sound that ran out well before the song's end is a stream that
        // stopped short: picked up, not skipped.
        if audio::ended_early(at, length) && self.pick_up(at) {
            return;
        }
        // The sleep timer stops after this song, so nothing follows it.
        if self.sleeps_after_song() {
            self.sleep_done();
            return;
        }
        let step = self.queue.lock().unwrap().ended();
        let result = match step {
            // The engine has let go of an ended song, so it loads again.
            Step::Restart => self.play_current(),
            _ => self.step(|queue| Some(queue.next())),
        };
        if let Err(e) = result {
            eprintln!("tonearm: the next song didn't start: {e}");
        }
    }
}

impl Tonearm {
    /// Plays the song again from `position_ms` on a fresh link, after its
    /// sound ran out before its end. Once per song: false when it has had
    /// its go, and the queue moves on.
    fn pick_up(&self, position_ms: u64) -> bool {
        let Some(id) = self.current_song().map(|s| s.video_id) else {
            return false;
        };
        if self.picked_up.lock().unwrap().replace(id.clone()).as_deref() == Some(id.as_str()) {
            return false;
        }
        crate::playing::log(&format!("song change: none, picking {id} up again at {:.1} s", position_ms as f32 / 1000.0));
        self.resolver.forget(&id);
        // A cached copy that ran out is cut short: the next play streams.
        if let Some(path) = offline::saved_file(&id) {
            offline::discard_broken(&path);
        }
        *self.resume_at.lock().unwrap() = Some((id, position_ms));
        match self.play_current() {
            Ok(()) => true,
            Err(e) => {
                eprintln!("tonearm: the song didn't pick up again: {e}");
                false
            }
        }
    }
}

/// Moves the queue on when a song ends, for as long as the app holds the
/// core.
fn watch(tonearm: Weak<Tonearm>) {
    std::thread::Builder::new()
        .name("queue".into())
        .spawn(move || {
            // Only a song seen playing can end: a song just loaded can
            // still show the last one's state for a moment.
            let mut played = 0;
            let mut handled = 0;
            // The song and queue the next songs were last got ready for.
            let mut readied = (0, 0);
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let Some(tonearm) = tonearm.upgrade() else { return };
                // A guest listening here plays the host's songs, not this
                // phone's queue: nothing of the queue's upkeep applies.
                let guest = tonearm.party_engine_borrowed();
                if !guest {
                    tonearm.tick();
                }
                tonearm.sleep_tick();
                tonearm.stealth_tick();
                if guest {
                    continue;
                }
                tonearm.dj_for_party();
                tonearm.dj_check();
                let status = &tonearm.audio.status;
                tonearm.save_session(status.state.load(Ordering::SeqCst));
                let generation = status.generation.load(Ordering::SeqCst);
                match status.state.load(Ordering::SeqCst) {
                    audio::PLAYING | audio::PAUSED => {
                        played = generation;
                        let key = (generation, tonearm.version.load(Ordering::SeqCst));
                        if key != readied {
                            readied = key;
                            tonearm.ready_next();
                        }
                        // Near the end of the queue: its radio joins it,
                        // asked for on a thread of its own.
                        if tonearm.wants_top_up() && !tonearm.topping.swap(true, Ordering::SeqCst) {
                            let worker = tonearm.clone();
                            std::thread::spawn(move || {
                                worker.top_up();
                                worker.topping.store(false, Ordering::SeqCst);
                            });
                        }
                    }
                    audio::ENDED if generation == played && generation != handled => {
                        handled = generation;
                        tonearm.song_ended();
                    }
                    // A song from a computer at home that stopped coming
                    // (out the door mid song): played on from where it got
                    // to, streamed, as the computer no longer answers.
                    audio::FAILED if generation == played && generation != handled => {
                        handled = generation;
                        let Some(song) = tonearm.current_song() else { continue };
                        if tonearm_core::library_share::played_from_home(&song.video_id) {
                            tonearm_core::library_share::streamed(&song.video_id);
                            let at = status.position_ms.load(Ordering::SeqCst);
                            *tonearm.resume_at.lock().unwrap() = Some((song.video_id, at));
                            let worker = tonearm.clone();
                            std::thread::spawn(move || {
                                let _ = worker.play_current();
                            });
                        } else if offline::is_downloaded(&song.video_id) {
                            // A download that won't play is streamed instead.
                            let worker = tonearm.clone();
                            let at = status.position_ms.load(Ordering::SeqCst);
                            std::thread::spawn(move || worker.pick_up(at));
                        }
                    }
                    _ => {}
                }
            }
        })
        .expect("cannot start the queue thread");
}

#[uniffi::export]
impl Tonearm {
    /// The shuffle button, as the desktop's: off, then shuffle, then smart
    /// shuffle, which mixes in songs like the queue, then off again.
    pub fn cycle_shuffle(self: Arc<Self>) {
        // A Tonearm Connect remote's goes to the active device. A guest's
        // shuffle would only stir their own queue, out of sight.
        if self.connect_remote_cycle_shuffle() || self.remote_view().is_some() {
            return;
        }
        let (shuffle, smart) = {
            let queue = self.queue.lock().unwrap();
            // Tonearm DJ's picks have no order to shuffle.
            if queue.dj() {
                return;
            }
            (queue.shuffle(), queue.smart())
        };
        if shuffle && !smart {
            self.queue.lock().unwrap().set_smart(true);
            self.changed();
            let me = self.clone();
            std::thread::spawn(move || me.mix_in_suggestions());
        } else {
            self.set_shuffle(!shuffle);
        }
    }
}

impl Tonearm {
    /// Mixes songs like the queue into what is still to come, one after
    /// every few, as the desktop's smart shuffle does: the playing song's
    /// radio, less what the queue has already.
    fn mix_in_suggestions(&self) {
        let Some(playing) = self.current_song() else { return };
        // The radio YouTube Music gives for the song or video itself.
        let Ok((items, _)) = self.client.queue(Some(&playing.video_id), None) else { return };
        let mut queue = self.queue.lock().unwrap();
        // Only into the same queue, still on that song, still smart.
        if !queue.smart() || queue.current().map(|s| &s.video_id) != Some(&playing.video_id) {
            return;
        }
        let picks = queue.smart_picks(items.iter().filter_map(song), |a, b| a.video_id == b.video_id);
        if picks.is_empty() {
            return;
        }
        self.suggested.lock().unwrap().extend(picks.iter().map(|s| s.video_id.clone()));
        queue.mix_in(picks);
        drop(queue);
        self.changed();
    }

    /// Takes out the songs smart shuffle mixed in that are still to come.
    fn take_out_suggestions(&self) {
        let suggested = std::mem::take(&mut *self.suggested.lock().unwrap());
        if suggested.is_empty() {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        queue.set_smart(false);
        if queue.take_out(|s| suggested.contains(&s.video_id)) {
            drop(queue);
            self.changed();
        }
    }
}

impl Tonearm {
    /// Gets the next songs ready while this one plays, as the desktop's
    /// `prefetch_next` does: the next song fetched whole into the song
    /// cache, so it starts at once and plays on through a dropped
    /// connection, and the one after it given its stream link. With the
    /// cache off, the next song gets its link only. The next song's lyrics
    /// are found too, with their translation, its Last.fm play count, and
    /// what the cards under the player show, so they are there as it starts.
    fn ready_next(self: &Arc<Self>) {
        let (playing, next, after) = {
            let queue = self.queue.lock().unwrap();
            let id = |n: usize| queue.items().get(n).map(|s| s.video_id.clone());
            // The song that follows, as `next` picks it: the first again at
            // the end under repeat all.
            let next = queue.follows().unwrap_or(queue.index() + 1);
            (queue.current().map(|s| s.video_id.clone()), id(next), id(next + 1))
        };
        // A song taken out or moved back stops downloading, and loses its
        // place at the front of the analyzer, so the song next now isn't
        // kept waiting behind it.
        let keep: Vec<&str> = [playing.as_deref(), next.as_deref()].into_iter().flatten().collect();
        offline::keep_ahead(&keep);
        tonearm_core::analysis::keep_soon(&keep);
        let resolver = self.resolver.clone();
        if let Some(song) = next.as_deref().and_then(|id| self.queue.lock().unwrap().items().iter().find(|s| s.video_id == id).cloned()) {
            self.services.send(tonearm_core::services::Event::Next(playing::service_track(&song, 0.0, 0.0)));
            self.ready_panel(&song);
            // Not a video's: lining those up fetches the video and its song whole.
            if !song.is_video {
                let me = self.clone();
                let _ = std::thread::Builder::new().name("next-lyrics".into()).spawn(move || {
                    tonearm_core::lyrics::prepare(
                        &me.client,
                        &tonearm_core::lyrics::Query {
                            video_id: &song.video_id,
                            title: &song.title,
                            artist: &song.artist,
                            seconds: lyrics::seconds_of(&song.duration),
                            video: false,
                        },
                    );
                });
            }
        }
        std::thread::Builder::new()
            .name("ready-next".into())
            .spawn(move || {
                if let Some(id) = next.filter(|id| !id.is_empty()) {
                    if offline::cache_limit_mb() > 0 {
                        offline::fetch_ahead(resolver.as_ref(), &id);
                    } else if !offline::has_local(&id) {
                        resolver.prefetch(&id);
                    }
                }
                if let Some(id) = after.filter(|id| !id.is_empty() && !offline::has_local(id)) {
                    resolver.prefetch(&id);
                }
            })
            .expect("cannot start the ready-next thread");
    }
}

/// Now Playing's background from the cover's RGBA pixels: a soft wash of
/// its colours, `BASE` pixels a side, as on the desktop.
#[uniffi::export]
pub fn backdrop(rgba: Vec<u8>, width: u32, height: u32) -> Vec<u8> {
    tonearm_core::backdrop::backdrop(&rgba, width as usize, height as usize)
}

/// One frame of the background moving, `t` seconds in: `FRAME` pixels a
/// side, from what `backdrop` gave. Flowing, or as a mesh, as Settings >
/// Appearance > Background style says (`settings::mesh_backdrop`).
#[uniffi::export]
pub fn backdrop_wave(base: Vec<u8>, t: f32) -> Vec<u8> {
    let n = tonearm_core::backdrop::BASE;
    if settings::mesh_backdrop() {
        tonearm_core::backdrop::mesh(&base, n, n, t)
    } else {
        tonearm_core::backdrop::wave(&base, n, n, t)
    }
}

/// How long after the song's place its sound is heard, in ms, as the output
/// stream measures it; 0 until it has.
#[uniffi::export]
pub fn heard_delay_ms() -> u32 {
    tonearm_core::audio::heard_delay_ms()
}

/// The Vocals slider for the song playing (`tonearm_core::karaoke`).
#[derive(uniffi::Record)]
pub struct SingingShown {
    /// How loud the singing is, 0 to 1 as recorded.
    pub level: f32,
    /// Why it can't be turned down, or nothing.
    pub trouble: String,
    /// The badge by the slider, or nothing.
    pub badge: String,
}

/// None where the singing can't be turned down: on the device this phone is a
/// remote for, while casting, or for a Party guest who hears the host's
/// speaker, whose sound isn't made here.
#[uniffi::export]
pub fn singing_shown(video_id: Option<String>) -> Option<SingingShown> {
    let vocals = match connect::remote_vocals() {
        _ if party::heard_elsewhere() => None,
        Some(remote) => remote,
        None if cast::is_casting() => None,
        None => tonearm_core::karaoke::vocals(video_id.as_deref()),
    };
    vocals.map(|v| SingingShown { level: v.level, trouble: v.trouble, badge: v.badge })
}

/// Turns the singing off, or back to where it was.
#[uniffi::export]
pub fn toggle_singing() {
    if !connect::with_remote(|link| link.remote_toggle_vocals()) {
        tonearm_core::karaoke::toggle();
    }
}

#[uniffi::export]
pub fn set_singing_level(level: f32) {
    if !connect::with_remote(|link| link.remote_vocals(level)) {
        tonearm_core::karaoke::set_level(level);
    }
}

/// An output played through, for Sound sync (`tonearm_core::sound_sync`).
#[derive(uniffi::Record)]
pub struct SoundOutput {
    pub name: String,
    pub extra_ms: i32,
    /// When it was last played through, in ms since 1970.
    pub used_millis: i64,
}

/// The outputs played through, the latest first.
#[uniffi::export]
pub fn sound_outputs() -> Vec<SoundOutput> {
    tonearm_core::sound_sync::outputs()
        .into_iter()
        .map(|o| SoundOutput { name: o.name, extra_ms: o.extra_ms, used_millis: o.used as i64 * 1000 })
        .collect()
}

/// The extra delays Sound sync can set, in ms, from the earliest.
#[uniffi::export]
pub fn sound_sync_steps() -> Vec<i32> {
    tonearm_core::sound_sync::steps()
}

/// What each of them reads.
#[uniffi::export]
pub fn sound_sync_labels() -> Vec<String> {
    tonearm_core::sound_sync::labels()
}

/// `name` is the output the phone plays through now.
#[uniffi::export]
pub fn use_sound_output(name: String) {
    tonearm_core::sound_sync::use_output(&name, playing::unix_now());
}

#[uniffi::export]
pub fn set_sound_sync(name: String, ms: i32) {
    tonearm_core::sound_sync::set_extra(&name, ms);
}

/// The extra delay set for the output playing now, in ms.
#[uniffi::export]
pub fn sound_sync_ms() -> i32 {
    tonearm_core::sound_sync::extra_ms()
}

/// A play waiting to be told to Last.fm or YouTube Music.
#[derive(uniffi::Record)]
pub struct WaitingPlay {
    pub title: String,
    /// Its artist and how long ago it was played.
    pub line: String,
    pub lastfm: bool,
}

/// Every play waiting to be told, the latest first.
#[uniffi::export]
pub fn waiting_plays() -> Vec<WaitingPlay> {
    tonearm_core::outbox::waiting(playing::unix_now())
        .into_iter()
        .map(|w| WaitingPlay { line: w.line(), title: w.title, lastfm: w.lastfm })
        .collect()
}

/// How many plays wait for each service, in words.
#[uniffi::export]
pub fn waiting_line() -> String {
    tonearm_core::outbox::waiting_line(&tonearm_core::outbox::waiting(playing::unix_now()))
}

/// A song's bass hits for the pulsing cover, as seconds and strength (0 to
/// 1) one after the other; empty until the song is analysed, which this asks
/// for.
#[uniffi::export]
pub fn bass_hits(video_id: String) -> Vec<f32> {
    tonearm_core::analysis::request(&video_id);
    tonearm_core::library::analysis(&video_id).map_or_else(Vec::new, |a| a.bass_hits().into_iter().flat_map(|(t, s)| [t, s]).collect())
}

/// What Tonearm Mixes is up to while it makes today's mixes ("Beatmatching…"),
/// changing every few seconds; None when it isn't making them. Home's
/// Tonearm Mixes card reads it each second while it shows.
#[uniffi::export]
pub fn dj_making() -> Option<String> {
    tonearm_core::dj::making()
}

/// How Tonearm Mixes' making of today's mixes is going: the part, 0 to 4
/// (your music, radios, checking new artists, mixing, covers), and for a
/// part that counts, how many are done of how many (of 0: not counted).
#[derive(uniffi::Record)]
pub struct DjProgress {
    pub part: u8,
    pub done: u32,
    pub of: u32,
}

#[uniffi::export]
pub fn dj_progress() -> Option<DjProgress> {
    tonearm_core::dj::progress().map(|(part, done, of)| DjProgress { part, done, of })
}

/// Seconds until the next Tonearm Mixes, at midnight UTC.
#[uniffi::export]
pub fn dj_seconds_to_next() -> u64 {
    tonearm_core::dj::seconds_to_next()
}

/// The making's last line and the strip's two, when too little listening
/// made no mixes. Empty with mixes.
#[uniffi::export]
pub fn dj_none_made() -> Vec<String> {
    let ((word, line), (strip, under)) = tonearm_core::dj::NONE_MADE;
    if tonearm_core::dj::any_made() { Vec::new() } else { [word, line, strip, under].map(String::from).to_vec() }
}

/// When the next mixes come, by the local clock: "today at 10 am",
/// "tomorrow".
#[uniffi::export]
pub fn dj_next_in_words() -> String {
    tonearm_core::dj::next_in_words()
}

/// What Tonearm Mixes says it's doing in a part: a playful word and the
/// plain line under it.
#[derive(uniffi::Record)]
pub struct DjLine {
    pub word: String,
    pub line: String,
}

#[uniffi::export]
pub fn dj_lines(part: u8) -> Vec<DjLine> {
    tonearm_core::dj::lines(part).iter().map(|(w, l)| DjLine { word: w.to_string(), line: l.to_string() }).collect()
}

/// Whether today's Tonearm Mixes aren't in yet: Home is fetched again
/// once this turns false after making.
#[uniffi::export]
pub fn dj_is_new_day() -> bool {
    tonearm_core::dj::is_new_day()
}

/// Whether a failure's words say the network could not be reached.
#[uniffi::export]
pub fn is_network_failure(message: String) -> bool {
    tonearm_core::plain::is_network(&message)
}

/// What stands in the place of a page that couldn't load, as on the desktop.
#[derive(uniffi::Record, Clone, Debug)]
pub struct CannotLoad {
    pub title: String,
    pub line: String,
    pub downloads: bool,
}

#[uniffi::export]
pub fn cannot_load(message: String, online: bool) -> CannotLoad {
    let now = tonearm_core::plain::cannot_load(&message, online);
    CannotLoad { title: now.title.into(), line: now.line, downloads: now.downloads }
}

/// How many times the next part of a long page is tried before Try again
/// shows, as on the desktop.
#[uniffi::export]
pub fn more_retries() -> u32 {
    tonearm_core::innertube::MORE_RETRIES
}

/// How long to wait before trying the next part of a page again after
/// `failures` failed tries: None once Try again should show instead.
#[uniffi::export]
pub fn more_retry_after_ms(failures: u32) -> Option<u64> {
    tonearm_core::innertube::more_retry_after(failures).map(|d| d.as_millis() as u64)
}

/// Whether a page's songs show who added them (`collab::shows_adders`).
#[uniffi::export]
pub fn shows_adders(page: Page) -> bool {
    let (members, listeners) = page.header.as_ref().map_or((0, 0), |h| (h.members.len(), h.listeners.len()));
    let items: Vec<_> = page.shelves.iter().flat_map(|s| &s.items).map(pages::core_item).collect();
    tonearm_core::collab::shows_adders(members, listeners, items.iter().flat_map(|i| i.adders()))
}

/// A place or length in a song as "m:ss", as the desktop shows it.
#[uniffi::export]
pub fn clock_text(ms: i64) -> String {
    tonearm_core::words::clock(ms)
}

/// "just now", "5 minutes ago", from a time in milliseconds since 1970, as
/// the desktop words it.
#[uniffi::export]
pub fn ago_text(millis: i64) -> String {
    tonearm_core::words::ago(millis)
}

/// A page of the library, whose artists are followed, by its browse id.
#[uniffi::export]
pub fn is_library_page(id: String) -> bool {
    tonearm_core::menu::is_library_page(&id)
}

use tonearm_core::menu::songs_of;

/// The language picked in Settings to translate lyrics into; empty for off.
fn translate_target() -> &'static str {
    tonearm_core::settings::TRANSLATE_CHOICES[tonearm_core::settings::translate()]
}

/// A queued song as the core's item, for the history.
fn song_item(song: &Song) -> innertube::model::Item {
    innertube::model::Item {
        kind: Kind::Song,
        title: song.title.clone(),
        subtitle: [song.artist.as_str(), song.album.as_str()]
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" • "),
        thumb: song.cover.clone(),
        duration: song.duration.clone(),
        video_id: Some(song.video_id.clone()),
        artists: song.artists.iter().map(|a| (a.name.clone(), a.id.clone())).collect(),
        album: song.album_id.clone().map(|id| (song.album.clone(), id)),
        ..innertube::model::Item::default()
    }
}

fn song(item: &innertube::model::Item) -> Option<Song> {
    let artist = if item.artists.is_empty() { tonearm_core::history::artist_of(item) } else { item.artist_line() };
    let cover = innertube::sized(&item.thumb, 544);
    Some(Song {
        video_id: item.video_id.clone()?,
        title: item.title.clone(),
        artist,
        album: item.album.as_ref().map(|(name, _)| name.clone()).unwrap_or_default(),
        cover: if cover.starts_with("//") { format!("https:{cover}") } else { cover },
        duration: item.duration.clone(),
        artists: pages::links(&item.artists),
        album_id: item.album.as_ref().map(|(_, id)| id.clone()),
        is_video: innertube::is_video(item),
    })
}

/// What Android's audio needs from Java before anything plays: the app's
/// Java VM and context. Kotlin calls it as `TonearmNative.init(context)`.
#[cfg(target_os = "android")]
mod android {
    use jni::objects::{JClass, JObject};
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_app_tonearm_TonearmNative_init(env: JNIEnv, _class: JClass, context: JObject) {
        static DONE: std::sync::Once = std::sync::Once::new();
        DONE.call_once(|| {
            let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) else {
                return;
            };
            let vm_pointer = vm.get_java_vm_pointer() as *mut std::ffi::c_void;
            let context_pointer = context.as_obj().as_raw() as *mut std::ffi::c_void;
            // The context stays referenced for as long as the app runs.
            std::mem::forget(context);
            unsafe { ndk_context::initialize_android_context(vm_pointer, context_pointer) };
        });
    }
}
