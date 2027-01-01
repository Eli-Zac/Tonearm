#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app_log;
mod artist_about;
mod artist_links;
mod artist_mix;
mod assistant_devices;
mod assistant_playback;
mod assistant_window;
mod assistants;
mod blur;
mod bones;
mod canvas;
mod fancy;
mod flow;
mod casting;
mod clips;
mod collab;
mod detail;
mod downloading;
mod fonts;
mod frames;
mod lab;
mod ui_timing;
mod cover_fade;
#[cfg(windows)]
mod covered;
mod home_parts;
mod home_sky;
mod home_top;
mod equaliser_page;
mod friends;
mod images;
mod list_page;
mod live_dj;
mod listening_page;
mod lyric_rows;
mod lyrics_clock;
mod local_files;
mod local_link;
#[cfg(windows)]
mod media_keys;
mod menu;
mod mini;
mod mixing;
mod party;
mod play_status;
mod put_back;
mod recommend;
mod reorder;
mod save_file;
mod share_transition;
mod mix_report;
mod mix_share;
mod mixes;
#[cfg(windows)]
mod shell;
mod stealth;
mod stream_deck;
mod stream_deck_keys;
mod stream_deck_plugin;
mod steps;
mod studio;
#[cfg(any(windows, target_os = "macos"))]
mod sign_in;
#[cfg(windows)]
mod single;
mod song_drag;
#[cfg(windows)]
mod frame;
#[cfg(windows)]
mod fullscreen;
mod full_screen;
#[cfg(windows)]
mod placement;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod touchpad;
mod tonearm_account;
mod tonearm_connect;
mod motion;
mod music_video;
#[cfg(windows)]
mod notify;
mod onboarding;
mod open_ahead;
mod online;
mod output_device;
mod update;
mod overscroll;
mod page_keep;
mod save_to;
mod working;
mod sound_sync_page;
mod waiting_page;
mod wheel;
mod you;

use tonearm_core::item_line::{self, List};
use tonearm_core::liked_by;
use tonearm_core::now_panel;
use tonearm_core::playing_bars;
pub(crate) use tonearm_core::plain::plain;
use tonearm_core::sleep;
use tonearm_core::settings::{
    crossfade as load_crossfade, levelling as load_levelling,
    translate as load_translate, CoverKind, CROSSFADE_CHOICES, TRANSLATE_CHOICES,
};
use tonearm_core::{
    analysis, animated_art, audio, cast, decode, history, home, innertube, library, lyrics, mix, next_song,
    offline, pool, quick_access, releases, resolver, search_results, season, services, session, spotify, spotify_token,
    store, suggest, syncing, transition,
};

// The window and its types, from the tonearm-ui crate.
pub use tonearm_ui::*;

use innertube::model::{Header, Item, Kind, Layout, Page, PageKind, Shelf, Trend};
use innertube::Client;
use steps::Mover;
use slint::{ComponentHandle, FilterModel, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use canvas::unix_now;
use tonearm_core::playing_from::PlayingFrom;

/// Whether a queue's `from` key is a YouTube Music page: a playlist, album
/// or artist.
fn is_page_key(key: &str) -> bool {
    !is_song_key(key) && ["VL", "MPRE", "UC"].iter().any(|start| key.starts_with(start))
}

/// A pinned song's key is its video id, whose letters could start as a
/// page's do.
fn is_song_key(key: &str) -> bool {
    key.len() == 11
}

/// The page a queue's `from` key opens, as `open_browse` takes it. None for
/// a radio, a search, a song or a Tonearm Connect mix.
fn page_of_key(key: &str) -> Option<String> {
    let starts = |with: &[&str]| with.iter().any(|start| key.starts_with(start));
    // Tonearm DJ has no list to open.
    let dj = tonearm_core::dj::is_dj(key) && key != live::ID;
    let own = key == DOWNLOADS_KEY || dj || starts(&[spotify::PREFIX, liked_by::PREFIX]);
    if own || is_page_key(key) {
        Some(key.to_string())
    } else if !is_song_key(key) && (key == "LM" || starts(&["PL", "RD", "OLAK"])) {
        // A card names its playlist without the page's "VL".
        Some(format!("VL{key}"))
    } else {
        None
    }
}

#[cfg(test)]
mod page_key_tests {
    use super::*;

    #[test]
    fn only_a_page_opens_from_its_key() {
        for key in ["VLPL9SWxTa8atqtXM16", "MPREb_R7HBcV9MBEN", "UCsfPXoStha2wqN8hB9dFR2g", "tonearm:dj:05", "spotify:playlist:1", "tonearm:downloads"] {
            assert_eq!(page_of_key(key).as_deref(), Some(key));
        }
        assert_eq!(page_of_key("PL9SWxTa8atqtXM16").as_deref(), Some("VLPL9SWxTa8atqtXM16"));
        for key in ["", "connect:mix", "PLxCnYPwtMi", "UCxCnYPwtMi"] {
            assert_eq!(page_of_key(key), None);
        }
    }
}

const SLOW_TICK: Duration = Duration::from_millis(250);
const FAST_TICK: Duration = Duration::from_millis(33);
/// How often the playing bars move. Each move redraws the whole window, so
/// they only go as often as the lyrics' words while those move anyway, and
/// step like a level meter in Performance mode.
const BEAT_TICK: Duration = Duration::from_millis(33);
const BEAT_WITH_WORDS: Duration = Duration::from_millis(16);
const BEAT_SPARING: Duration = Duration::from_millis(66);
/// How long the background takes to fade from one song's colours to the
/// next's.
const BACKDROP_FADE: Duration = Duration::from_millis(800);

/// How far a background fade begun at `at` is, eased in and out. None once
/// it is done.
fn faded(at: Instant) -> Option<f32> {
    let k = at.elapsed().as_secs_f32() / BACKDROP_FADE.as_secs_f32();
    (k < 1.0).then(|| k * k * (3.0 - 2.0 * k))
}
/// How long one song's lyrics take to fade out, and the next's to fade in
/// (`lyrics-leaving` in app.slint).
const LYRICS_SWAP: Duration = Duration::from_millis(300);
/// Links got ahead of a click at once. More would only crowd YouTube.
const WARM_AT_ONCE: usize = 2;

thread_local! {
    /// Songs whose music video was looked at: true where it is only the
    /// cover, square in the middle on black.
    static SQUARE_VIDEOS: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}
/// How often the playback session is saved while a song plays, so a
/// crash loses little of your place.
const SESSION_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone)]
enum Route {
    Home,
    Explore,
    Library,
    Browse { id: String, params: Option<String> },
    /// A search and its results tab: 0 all, then songs, albums, artists,
    /// playlists and podcasts.
    Search(String, usize),
    /// Songs saved on this computer. Opens with no connection.
    Downloads,
    /// A page that lies over the others (`covers_page`), by its `nav`. In
    /// the history only once another page is opened from it.
    Cover(i32),
}

/// Tonearm Mixes' card on Home while it makes today's mixes.
/// After `after`, places the pointer again where it already is. Windows
/// sends nothing when what is under a pointer that has not moved changes (a
/// window resizing, a view closing, a button hiding and showing again), so
/// hover would stay off a button till the mouse moved.
fn replay_pointer_of(weak: slint::Weak<AppWindow>, after: Duration) {
    #[cfg(windows)]
    slint::Timer::single_shot(after, move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(position) = fullscreen::pointer_in(ui.window()) {
            ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
        }
    });
    #[cfg(not(windows))]
    let _ = (weak, after);
}

/// Home's row of mood chips, the one each is picked for lit.
fn chip_row(chips: &[innertube::model::Chip]) -> RowData {
    let cards: Vec<ItemData> = chips
        .iter()
        .enumerate()
        .map(|(i, chip)| ItemData {
            id: i as i32,
            title: chip.title.as_str().into(),
            // Drawn lit up: the mood this page was opened with.
            explicit: chip.selected,
            ..ItemData::default()
        })
        .collect();
    RowData {
        kind: 12,
        cards: ModelRc::new(VecModel::from(cards)),
        ..RowData::default()
    }
}

/// How long Home and its chips' pages show as they were without being asked
/// for again. Older than this, they still show, and the new one is there the
/// next time: its picks differ each time, so it never swaps in under you.
const HOME_FRESH: Duration = Duration::from_secs(10 * 60);
/// Home older than this is a day out of date, and loads first.
const HOME_KEPT_FOR: Duration = Duration::from_secs(6 * 60 * 60);

thread_local! {
    /// Home ("") and each mood chip's page, by the chip's params, with
    /// when it was fetched.
    static HOME_PAGES: RefCell<HashMap<String, (Page, Instant)>> = RefCell::new(HashMap::new());
    /// Library as last shown, with when it was fetched: shown at once when
    /// Library opens again, while it is asked for afresh behind it.
    static LIBRARY_PAGE: RefCell<Option<(Page, Instant)>> = const { RefCell::new(None) };
}

/// Library fetched this recently isn't asked for again.
const LIBRARY_FRESH: Duration = Duration::from_secs(15);

pub(crate) fn forget_library_page() {
    LIBRARY_PAGE.with(|kept| kept.borrow_mut().take());
}

/// Library's rows, as YouTube Music's library page gives them, put one
/// kind to a row: your YouTube Music playlists, then artists, then albums,
/// then anything else the library holds.
fn library_rows(page: &mut Page) {
    use innertube::model::Kind;
    let is_artist = |i: &Item| i.kind == Kind::Artist || i.browse_id.as_deref().is_some_and(|id| id.starts_with("UC"));
    let is_album = |i: &Item| i.kind == Kind::Album || i.browse_id.as_deref().is_some_and(|id| id.starts_with("MPRE"));
    let mut rows = Vec::new();
    for mut shelf in std::mem::take(&mut page.shelves) {
        if shelf.title == "Artists and albums" {
            let items = std::mem::take(&mut shelf.items);
            let (artists, rest): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|i| is_artist(i));
            let (albums, rest): (Vec<Item>, Vec<Item>) = rest.into_iter().partition(|i| is_album(i));
            for (title, items) in [("Artists", artists), ("Albums", albums), ("More in your library", rest)] {
                if !items.is_empty() {
                    rows.push(innertube::model::Shelf { title: title.into(), items, ..shelf.clone() });
                }
            }
        } else {
            if shelf.carousel && shelf.layout == Layout::Cards && shelf.title.is_empty() {
                shelf.title = "YouTube Music".into();
            }
            rows.push(shelf);
        }
    }
    page.shelves = rows;
}

/// Library's page with each of its rows in the order picked in Sort by.
fn library_in_order(mut page: Page) -> Page {
    use tonearm_core::list_order;
    let order = list_order::ORDERS[list_order::library_choice()];
    for shelf in &mut page.shelves {
        list_order::sort(&mut shelf.items, order);
    }
    page
}

/// Library's card for signing in to YouTube Music, opened like a page.
const YTM_SIGN_IN: &str = "tonearm:ytm-sign-in";

/// Where Library's YouTube Music part goes while signed out of it: a card
/// that opens the sign in, as Spotify's "Connect Spotify" card does.
fn ytm_sign_in_shelf() -> innertube::model::Shelf {
    let mut shelf = spotify::connect_shelf();
    shelf.title = "YouTube Music".into();
    if let Some(card) = shelf.items.first_mut() {
        card.title = "Sign in to YouTube Music".into();
        card.subtitle = "Your library, playlists and liked songs here".into();
        card.browse_id = Some(YTM_SIGN_IN.into());
    }
    shelf
}

/// With whether it is recent enough to leave at that.
fn home_page_kept(key: &str) -> Option<(Page, bool)> {
    HOME_PAGES.with(|pages| {
        let pages = pages.borrow();
        let (page, at) = pages.get(key)?;
        (at.elapsed() < HOME_KEPT_FOR).then(|| (page.clone(), at.elapsed() < HOME_FRESH))
    })
}

/// Forgets every page kept: another account, or signed out.
fn forget_pages() {
    HOME_PAGES.with(|pages| pages.borrow_mut().clear());
    forget_library_page();
    page_keep::forget_all();
    menu::forget_own();
}

fn keep_home_page(key: String, page: &Page) {
    HOME_PAGES.with(|pages| pages.borrow_mut().insert(key, (page.clone(), Instant::now())));
}

/// Where a thumbnail goes once it has loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Page { generation: u64, id: usize },
    Queue { generation: u64, index: usize },
    Track { generation: u64 },
    /// Nowhere yet: the next song's cover, loaded ahead into the cache.
    Warm,
    Suggest { generation: u64, row: usize },
    /// The art at the top of a detail page.
    Hero { generation: u64 },
    /// The signed in account's picture.
    Account { picture: u64 },
    /// The account's picture at the top of the profile page.
    ProfilePhoto { picture: u64 },
    /// A row on Listening stats, by its place in all the lists together.
    Listening { generation: u64, id: usize },
    /// A song's cover in Tonearm Lab, by its place among all its lists.
    LabCover { generation: u64, id: usize },
    /// A song in the Mix studio, 0 the one going out.
    StudioSong { shown: u64, side: usize },
    /// A song offered for the Mix studio.
    StudioFound { generation: u64, id: usize },
    /// A song offered for Swap song in a Party.
    SwapFound { generation: u64, id: usize },
    /// A card under Played lately on the profile page.
    Profile { generation: u64, index: usize },
    /// An entry in Quick access, in the side menu.
    Pinned { generation: u64, index: usize },
    /// A cover on the Syncs page: its row, and 0 the source or 1 the
    /// destination.
    SyncRow { generation: u64, index: usize, side: u8 },
    /// Who added a page's song (or who a Blend has it for): its row, and
    /// which of its faces.
    AddedBy { generation: u64, id: usize, index: usize },
    /// A collaborative playlist's member, in the page's header.
    HeaderMember { generation: u64, index: usize },
    /// A Blend's or Taste match's listener, in the page's header.
    HeaderListener { generation: u64, index: usize },
    /// The people card's cover (`None`) or a person's face, for the card
    /// opened that time.
    People { generation: u64, index: Option<usize> },
    /// A member on the Collaborate panel.
    CollabMember { generation: u64, index: usize },
    /// The inviter on an invite to collaborate.
    Invite,
    /// An artist on the Mix panel.
    MixArtist { generation: u64, index: usize },
    /// A person on Now playing's Credits card, for the song that was playing
    /// that time (the player's generation).
    Credit { generation: u64, index: usize },
    /// A picture or song cover in Friends: the panel is drawn again.
    Friends { generation: u64 },
    /// A shortcut at Home's top.
    HomeTile { generation: u64, index: usize },
    /// A song cover on Report last mix: false the song mixed out of, true
    /// the song mixed into.
    ReportCover { to: bool },
    /// A song cover in Edit transition opened on songs not on the page: false
    /// the song mixed out of, true the one mixed into, with its video id so
    /// one that comes after the editor moved on is dropped.
    EditorCover { to: bool, video_id: [u8; 11] },
    /// A song cover on the Mixes to fix page, on every card with that song:
    /// its video id, eleven characters, kept as bytes so Target stays Copy.
    FixCover { video_id: [u8; 11] },
    /// A playlist's picture in Add to playlist: the list is drawn again.
    SaveTo { generation: u64 },
    /// The song's cover in a fullscreen video's info card.
    VideoInfo { generation: u64 },
    /// The picture on Now playing's About the artist, for the song that was
    /// playing that time (the player's generation).
    ArtistAbout { generation: u64 },
}

impl Target {
    /// What shows where a cover can't be had: a note on a plain tile. None
    /// for those that show something of their own without a picture, as a
    /// person's letter.
    fn stand_in(&self) -> Option<Image> {
        thread_local!(static NOTE: Image =
            Image::load_from_svg_data(include_bytes!("../ui/no-cover.svg")).unwrap_or_default());
        match self {
            Target::Page { .. }
            | Target::Queue { .. }
            | Target::Track { .. }
            | Target::Suggest { .. }
            | Target::Hero { .. }
            | Target::Listening { .. }
            | Target::LabCover { .. }
            | Target::StudioSong { .. }
            | Target::StudioFound { .. }
            | Target::SwapFound { .. }
            | Target::Profile { .. }
            | Target::Pinned { .. }
            | Target::SyncRow { .. }
            | Target::HomeTile { .. }
            | Target::ReportCover { .. }
            | Target::EditorCover { .. }
            | Target::FixCover { .. } => Some(NOTE.with(Image::clone)),
            Target::Warm
            | Target::Account { .. }
            | Target::ProfilePhoto { .. }
            | Target::AddedBy { .. }
            | Target::HeaderMember { .. }
            | Target::HeaderListener { .. }
            | Target::People { .. }
            | Target::CollabMember { .. }
            | Target::Invite
            | Target::MixArtist { .. }
            | Target::Credit { .. }
            | Target::Friends { .. }
            | Target::SaveTo { .. }
            | Target::VideoInfo { .. }
            | Target::ArtistAbout { .. } => None,
        }
    }
}

/// The entries Quick access shows in the side menu.
#[derive(Default)]
struct PinnedRows {
    /// Counts up each time the list is built, so art for an older one is
    /// dropped.
    generation: u64,
    /// Every pin, those in closed folders too, so opening or closing one
    /// only moves rows (their `PinRow::slot`) and the menu can ease them
    /// there: the rows stay the same rows.
    model: Rc<VecModel<ItemData>>,
    /// Beside `model`, row for row: which rows are folders, which pins sit
    /// inside one, and where each is shown.
    kinds: Rc<VecModel<PinRow>>,
    /// For each place shown, top to bottom, its row in `model`.
    at: Rc<VecModel<i32>>,
    /// What each place shown is. The menu speaks in these places.
    shown: Vec<Shown>,
    /// The folders opened in the side menu.
    open: std::collections::HashSet<String>,
}

/// Quick access's rows for the side menu, built top to bottom: every row,
/// and which of them show where.
#[derive(Default)]
struct PinsBuilt {
    data: Vec<ItemData>,
    kinds: Vec<PinRow>,
    at: Vec<i32>,
    shown: Vec<Shown>,
}

impl PinsBuilt {
    /// A row, shown as `what`, or with none a pin tucked under its closed
    /// folder, in the folder's place.
    fn add(&mut self, row: ItemData, mut kind: PinRow, what: Option<Shown>) {
        kind.shown = what.is_some();
        kind.slot = self.shown.len() as i32 - i32::from(what.is_none());
        if let Some(what) = what {
            self.at.push(self.data.len() as i32);
            self.shown.push(what);
        }
        self.data.push(row);
        self.kinds.push(kind);
    }
}

/// A row of Quick access in the side menu.
#[derive(Clone)]
pub(crate) enum Shown {
    /// A pin, by its place in the list.
    Pin(usize),
    Folder(String),
}

/// What the profile page shows, kept to act on clicks.
#[derive(Default)]
struct Profile {
    /// Counts up each time the page is built, so art for an older one is
    /// dropped.
    generation: u64,
    played: Vec<Item>,
    artists: Vec<String>,
    model: Option<Rc<VecModel<ItemData>>>,
}

/// What a row under the search bar does when picked.
#[derive(Clone)]
enum Pick {
    Query(String),
    Item(Item),
}

/// The list under the search bar.
#[derive(Default)]
struct Suggest {
    /// Bumped on every keystroke. Replies for older ones only fill the cache.
    generation: u64,
    picks: Vec<Pick>,
    rows: Rc<VecModel<SuggestData>>,
    /// Replies by lowercased query, so deleting a letter shows results at once.
    /// Each holds the suggested searches and the real search results, so
    /// the list shows the same items as the results page, and pressing
    /// Enter can open that page without asking again.
    cache: suggest::Cache,
}

/// A Spotify playlist's songs being matched to YouTube Music, a few at a
/// time in the background.
struct SpotifyJob {
    /// Set to stop the workers, once the playlist is neither open nor
    /// playing.
    cancel: Arc<AtomicBool>,
    /// Each song's answer as it comes in: Some(Some) matched, Some(None)
    /// not on YouTube Music, None still looking. By place in the playlist.
    results: Vec<Option<Option<Item>>>,
    /// Songs before this have all been answered and, when the queue plays
    /// from the playlist, added to it. Keeps added songs in order.
    cursor: usize,
}

enum Place {
    Row(usize),
    Card(Rc<VecModel<ItemData>>, usize),
    /// A row after the track list, such as a suggestion under a playlist.
    /// Not one of the page's songs: a click plays its radio.
    Extra(usize),
    /// A row taken off the page.
    Gone,
}

#[derive(Default)]
struct PageState {
    generation: u64,
    items: Vec<Item>,
    places: Vec<Place>,
    rows: Rc<VecModel<RowData>>,
    continuation: Option<String>,
    loading_more: bool,
    /// Tries at the next part of the page that failed in a row. Past
    /// `innertube::MORE_RETRIES` the list offers Try again.
    more_failures: u32,
    /// On search and home, a song click starts that song's radio. On an
    /// album or playlist it queues the page instead.
    radio_on_click: bool,
    /// What was searched for, on a results page. Results get tailored to
    /// the listening history.
    query: Option<String>,
    /// The hero of an artist, album or playlist page.
    header: Option<Header>,
    /// What the "Show all" buttons open, by `RowData.more_id`.
    mores: Vec<(String, Option<String>)>,
    /// Home's mood chips, by their place in the chip row.
    chips: Vec<innertube::model::Chip>,
    /// Tracks numbered so far, so a playlist's next page counts on.
    numbered: usize,
    /// What the track list is sorted by, from its column titles or its sort
    /// menu: 0 its own order, 1 title, 2 album, 5 length, 6 artist, or one of
    /// `song_sort`'s own; and whether it runs backwards.
    sort: (i32, bool),
    /// The songs' places in a sort that reads their analyses, and the sort,
    /// once worked out for the songs the list has now (`song_sort::worked_out`).
    mix_places: Option<((i32, bool), Vec<usize>)>,
    /// That order is being worked out, so it isn't asked for again.
    mix_busy: bool,
    /// Play was pressed before that order was ready: starts once it is.
    play_sorted: bool,
    /// An artist's top songs, all that have come of them: the page shows
    /// the first few. `None` while the first of them are on their way.
    top_songs: Option<Vec<Item>>,
    /// The song (its place in `items`) or, as `None`, the page asked to
    /// play before they came: starts once they do.
    play_top: Option<Option<usize>>,
    /// A sort was just picked, for the queue to follow (`sort_picked`).
    queue_follows: bool,
    /// What the search in the page looks for, lowercase; empty for all.
    find: String,
    /// What that search reads of each item, and whether it leaves it out.
    found: Vec<list_page::Found>,
    /// Add songs was clicked before the whole playlist was in.
    add_asked: bool,
    /// "Recommended" under a playlist of the user's own.
    recommend: Option<recommend::Recommend>,
    /// Home filling in section by section: the row each starts at.
    sections: Vec<(home::Section, usize)>,
}

/// What `App::shelf_rows` makes of a page's shelves, to go on it together.
#[derive(Default)]
struct Made {
    rows: Vec<RowData>,
    places: Vec<Place>,
    items: Vec<Item>,
    mores: Vec<(String, Option<String>)>,
    /// The next item's place among the page's, and the songs numbered so far.
    next_id: usize,
    numbered: usize,
}

/// The page a shelf is made for.
struct ShelfKind {
    kind: Option<PageKind>,
    /// Whose page it is: an album's artist, or the artist.
    byline: String,
    /// The page's only shelf, its cards wrapped.
    wrap: bool,
    first: bool,
    searching: bool,
}

/// How the track list of this kind of page looks: 1 numbered with no art for
/// albums, 2 numbered with art for playlists.
fn track_style(kind: Option<PageKind>) -> i32 {
    match kind {
        Some(PageKind::Album | PageKind::Single) => 1,
        Some(PageKind::Playlist | PageKind::Other) => 2,
        _ => 0,
    }
}

/// The rows a detail page starts with: its hero, then its list's column
/// titles. A single has a track or two, which need none.
fn head_rows(kind: PageKind, listed: bool) -> Vec<RowData> {
    let mut rows = vec![RowData { kind: 4, ..RowData::default() }];
    if listed && matches!(kind, PageKind::Album | PageKind::Playlist) {
        rows.push(RowData { kind: 6, style: track_style(Some(kind)), ..RowData::default() });
    }
    rows
}

/// The row under a list with more to come, laid out as what comes will be:
/// cards under a grid of them, or songs numbered on from `numbered`.
fn more_row(before: Option<RowData>, kind: Option<PageKind>, numbered: usize) -> RowData {
    let track = track_style(kind);
    let cards = before.is_some_and(|r| r.kind == 13);
    RowData {
        kind: 3,
        style: if cards { 1 } else if track == 1 { 2 } else { 0 },
        number: if track > 0 { numbered as i32 + 1 } else { 0 },
        ..RowData::default()
    }
}

#[derive(Default)]
struct Player {
    /// The songs lined up and the one playing, under the same rules as the
    /// phone's: tonearm-core's queue. As on Spotify, the songs queued by
    /// hand (Play next, Add to queue) sit right after the song playing,
    /// ahead of the rest of the list.
    queue: Queue<Item>,
    generation: u64,
    queue_generation: u64,
    duration: f32,
    liked: bool,
    model: Rc<VecModel<ItemData>>,
    /// The rows of `model` after the playing one, each part under a heading
    /// row: the queue panel's "Next up". One model for the app's life, so
    /// the list keeps its place.
    up_next: Rc<VecModel<ItemData>>,
    /// Each row of `up_next`'s place in the queue, -1 for a heading, or
    /// `DJ_ROW`.
    up_next_at: Rc<VecModel<i32>>,
    extending: bool,
    /// Where to start a song restored from the last run, by its video id
    /// and seconds. Used the first time that song plays.
    resume_at: Option<(String, f32)>,
    /// Video ids of the songs smart shuffle mixed in, to take out again.
    suggested: HashSet<String>,
}

impl Player {
    /// Add to queue: after the songs queued by hand, as one of them. A copy
    /// further on in the list (or played already) moves up instead of
    /// showing twice. What to tell the user when it doesn't go in.
    fn queue_by_hand(&mut self, item: Item, place: impl FnOnce(Option<&Item>, &[Item]) -> usize) -> Result<(), &'static str> {
        add_by_hand(&mut self.queue, item, place)
    }

    /// The row of "Next up" showing the song at queue place `index`.
    fn up_next_row(&self, index: usize) -> Option<usize> {
        self.up_next_at.iter().position(|at| at == index as i32)
    }

    /// The queue places a drag in "Next up" moves between, from its rows.
    /// Dropped on a heading, the song goes beside the nearest song on the
    /// way.
    fn up_next_places(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let at: Vec<i32> = self.up_next_at.iter().collect();
        let place = |row: usize| usize::try_from(*at.get(row)?).ok();
        let lands = if to > from { (from..=to).rev().find_map(place) } else { (to..=from).find_map(place) };
        Some((place(from)?, lands?))
    }
}

/// The background flow's own time, in seconds. It runs only while the flow
/// moves, so a hold leaves it where it stopped, and it comes back up to
/// speed gently rather than at once.
#[derive(Default)]
struct FlowClock {
    t: f32,
    /// The last tick while flowing; None while held.
    last: Option<Instant>,
    /// When it last started flowing again.
    resumed: Option<Instant>,
}

impl FlowClock {
    /// How long it takes to come back up to speed.
    const EASE: Duration = Duration::from_millis(700);

    fn hold(&mut self) {
        self.last = None;
    }

    fn tick(&mut self, now: Instant) {
        match self.last {
            Some(last) => {
                let k = self.resumed.map_or(1.0, |at| (now.duration_since(at).as_secs_f32() / Self::EASE.as_secs_f32()).min(1.0));
                // A late tick moves it on by a frame or so at most.
                self.t += now.duration_since(last).as_secs_f32().min(0.1) * k * k * (3.0 - 2.0 * k);
            }
            None => self.resumed = Some(now),
        }
        self.last = Some(now);
    }
}

thread_local! {
    static FLOW_CLOCK: RefCell<FlowClock> = RefCell::default();
}

/// Whether a queue entry is the song with this video id.
fn same_song(item: &Item, video_id: &str) -> bool {
    item.video_id.as_deref() == Some(video_id)
}

/// `Player::queue_by_hand`, for a queue set aside too.
fn add_by_hand(queue: &mut Queue<Item>, item: Item, place: impl FnOnce(Option<&Item>, &[Item]) -> usize) -> Result<(), &'static str> {
    let Some(id) = item.video_id.clone() else { return Err("Nothing to add") };
    match queue.add_where(item, |i| same_song(i, &id), place) {
        Added::Playing => Err("That is playing now"),
        Added::AlreadyQueued | Added::AlreadyNext => Err("That is already in the queue"),
        Added::Started | Added::Added => Ok(()),
    }
}

/// Whether two queue entries are the same song, for the core queue.
fn same_item(a: &Item, b: &Item) -> bool {
    a.video_id.is_some() && a.video_id == b.video_id
}

pub use session::Repeat;
use tonearm_core::dj::live;
use tonearm_core::karaoke::clean;
use tonearm_core::queue::{Added, Part, Queue, Step};

/// The row of "Next up" that stands for Tonearm DJ's picks.
const DJ_ROW: i32 = -2;

/// A row's or line's timed syllables for the view. `clean` marks those that
/// Clean takes out.
fn syllable_data(syllables: &[lyrics::Syllable], clean: bool) -> ModelRc<SyllableData> {
    // No space after a row's last word, so it lines up with the rows' edge
    // as the rest do.
    let last = syllables.len().saturating_sub(1);
    let cut = if clean { clean::cut(syllables) } else { Vec::new() };
    // A word starts after a space.
    let mut word_start = syllables.first().map_or(0, |s| s.start as i32);
    let data: Vec<SyllableData> = syllables
        .iter()
        .enumerate()
        .map(|(n, s)| {
            if n > 0 && syllables[n - 1].text.ends_with(' ') {
                word_start = s.start as i32;
            }
            SyllableData {
                text: s.text.trim_end().into(),
                start: s.start as i32,
                end: s.end as i32,
                space: s.text.ends_with(' ') && n < last,
                word_start,
                cut: cut.get(n).is_some_and(|&cut| cut),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(data))
}

/// Where in `row`'s text the words Clean takes out are.
fn cut_ranges(row: &LyricRow) -> Vec<Range<usize>> {
    let mut from = 0;
    let mut cuts = Vec::new();
    for s in row.syllables.iter() {
        let Some(at) = row.text[from..].find(s.text.as_str()) else { continue };
        let start = from + at;
        from = start + s.text.len();
        if s.cut {
            cuts.push(start..from);
        }
    }
    cuts
}

#[derive(Default)]
struct LyricsState {
    /// The player generation these lyrics belong to.
    generation: u64,
    /// Lyrics found while the last song's were still fading out, shown
    /// once they have.
    waiting: Option<Option<lyrics::Lyrics>>,
    synced: bool,
    /// Start, end, vertical offset and line number of every focusable row.
    rows: Vec<(i32, i32, f32, i32)>,
    /// Start and end of each long wait between lines, which gets the dots.
    gaps: Vec<(i32, i32)>,
    /// The lyrics as found, to break into rows again when the space for
    /// them changes width.
    found: Option<lyrics::Lyrics>,
    /// The rows on show, so their blurred images can be added once drawn.
    model: Option<Rc<VecModel<LyricRow>>>,
    /// The size their words are drawn at, in the screen's pixels.
    px: f32,
    /// Counts the times the rows were laid out, so blurred images drawn
    /// for an older layout are dropped.
    layout: u64,
    /// The language the lyrics on show are translated into, or being
    /// translated into. Empty for none.
    translated_to: &'static str,
}

impl LyricsState {
    /// How far through a long wait between lines `now` is, or below 0
    /// outside one.
    fn gap_at(&self, now: i32) -> f32 {
        self.gaps
            .iter()
            .find(|(start, end)| (*start..*end).contains(&now))
            .map_or(-1.0, |(start, end)| (now - start) as f32 / (end - start).max(1) as f32)
    }
}


/// A song opened ahead so the playing one can crossfade into it.
struct FadeNext {
    /// Names it to the audio engine.
    token: u64,
    /// The player generation of the song it follows.
    generation: u64,
    /// Its queue position and video id, to notice the queue changing.
    index: usize,
    video_id: String,
    /// Its length as the stream lookup gave it, in seconds. Zero when unknown.
    duration: f32,
    /// With crossfade off: the engine was told to start it the moment
    /// the playing song ends.
    armed: bool,
}

/// A song chosen by hand, being opened in the background to crossfade into.
struct HandFade {
    /// Names it to the audio engine: the same token `fade_next` holds.
    token: u64,
    /// Its place in the queue as it was asked for (see `hand_fade_place`).
    index: usize,
    video_id: String,
    /// When it was asked for, to give up on it and cut instead.
    since: Instant,
}

/// Whether closing the window keeps Tonearm playing in the tray.
fn load_close_to_tray() -> bool {
    store::load_switch("close-to-tray", true)
}

/// Which service a playlist is on, for its badge: 1 YouTube Music, 2
/// Spotify, 0 when it is not a playlist, or is one of Tonearm's own pages.
fn service_of(browse_id: Option<&str>, playlist: bool) -> i32 {
    match browse_id {
        Some(id) if spotify::is_playlist(id) => 2,
        Some(id) if id.starts_with(spotify::PREFIX) || id.starts_with(syncing::PREFIX) || id.starts_with(liked_by::PREFIX) || tonearm_core::dj::is_dj(id) => 0,
        Some(id) if playlist || id.starts_with("VL") => 1,
        _ => 0,
    }
}

/// When synced playlists sync: a minute after Tonearm starts, so starting
/// up is not slowed, then every 15 minutes.
const SYNC_FIRST: Duration = Duration::from_secs(60);
const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
/// How often to look for a new day's Tonearm Mixes.
const DJ_CHECK: Duration = Duration::from_secs(15 * 60);
/// How often a Tonearm left open looks for a new version.
const UPDATE_CHECK: Duration = Duration::from_secs(6 * 60 * 60);
/// How often synced playlists are checked for changes, which then sync.
const SYNC_CHECK: Duration = Duration::from_secs(60);
/// How long after a change made in Tonearm its pair syncs.
const SYNC_SOON: Duration = Duration::from_secs(2);


struct Cover {
    generation: u64,
    frames: Vec<motion::Frame>,
    index: usize,
    due: Instant,
}

/// A looping clip in place of the cover: a Spotify Canvas or Apple's
/// moving cover, and which views it shows in.
struct Motion {
    /// Unique to this clip, so frames from one stopped since are dropped.
    id: u64,
    clip: canvas::Clip,
    /// What it plays, empty for a music video, and how wide it is decoded.
    path: std::path::PathBuf,
    width: u32,
    /// Shows in the Now playing panel.
    panel: bool,
    /// Shows in expanded Now playing.
    wide: bool,
}

/// The song going out during a crossfade. Its moving cover or Canvas keeps
/// playing while it fades out under the new song's.
struct Outgoing {
    cover: Option<Cover>,
    /// The one of them that shows through the change.
    canvas: Option<Motion>,
    /// The song coming in has the same clip, which plays on for both.
    shared: bool,
    /// The song going out, for the pulse on its row's transition line.
    video_id: String,
    started: Instant,
    until: Instant,
    /// A mix (with the mix animation), not a plain crossfade: Now playing's
    /// status on a Connect remote says Mixing.
    mix: bool,
    /// The tempo and key of the song going out and the one coming in.
    songs: (Option<tonearm_core::library::Summary>, Option<tonearm_core::library::Summary>),
}

/// Another device's time into the song shown here under `generation`, whether
/// it plays, and when that was read.
#[derive(Clone, Copy)]
struct RemoteTime {
    generation: u64,
    ms: u64,
    playing: bool,
    at: Instant,
}

struct App {
    ui: AppWindow,
    client: Arc<Client>,
    api: pool::Pool,
    /// What a song waits for to sound. Its own threads, so nothing else the
    /// app is fetching holds up play.
    play: pool::Pool,
    /// What is shown of the song playing and got ready of the next one
    /// (`for_song`).
    songs: pool::Pool,
    art: pool::Pool,
    /// Covers read from disk (a download's), which never wait behind the web
    /// ones in `art`.
    local_art: pool::Pool,
    http: ureq::Agent,
    resolver: Option<Arc<dyn resolver::Resolver>>,
    audio: audio::Audio,
    cache: RefCell<images::Cache>,
    pending: RefCell<HashMap<String, Vec<Target>>>,
    history: RefCell<Vec<Route>>,
    /// Pages gone back from, the latest last, for Forward. A new page
    /// opened clears them, as in a browser.
    forward: RefCell<Vec<Route>>,
    page: RefCell<PageState>,
    /// Collaborative playlists: the Collaborate panel, invites, new ones.
    collab: RefCell<collab::CollabUi>,
    /// Edit order, while it is open.
    reorder: RefCell<Option<reorder::Edit>>,
    reorder_left: RefCell<reorder::Left>,
    /// Library's New > Mix: the artists offered and what is picked.
    artist_mix: RefCell<artist_mix::MixUi>,
    taste: RefCell<history::History>,
    quick_access: RefCell<quick_access::QuickAccess>,
    /// Home as it loads, section by section.
    home_parts: RefCell<home_parts::State>,
    /// When the page's stand-ins were put up, and the time its own rows have
    /// to fade in (`App::arrive`).
    stood_in: Cell<Option<Instant>>,
    arriving: slint::Timer,
    home_top: RefCell<home_top::State>,
    /// A mood chip was just picked: the page it opens keeps the scroll.
    chip_picked: Cell<bool>,
    spots: page_keep::Spots,
    pinned_rows: RefCell<PinnedRows>,
    profile: RefCell<Profile>,
    listening: RefCell<listening_page::ListeningPage>,
    lab: RefCell<lab::LabPage>,
    studio: RefCell<studio::Studio>,
    party_picker: RefCell<party::Picker>,
    song_drag: RefCell<song_drag::SongDrags>,
    /// The link to the signed in account's picture.
    account_photo: RefCell<String>,
    /// Who the account button and the profile page show (`you`).
    you: RefCell<you::You>,
    /// Counts its pictures, so one that comes in late isn't shown.
    you_picture: Cell<u64>,
    /// One thread, so history saves land in the order they were made.
    disk: pool::Pool,
    /// When the playback session was last saved while a song played.
    session_saved: Cell<Instant>,
    /// Gets stream links ahead of a click. Its own threads, as a link can
    /// take many seconds and must not hold up pages.
    warm: pool::Pool,
    /// The last song a failed stream was retried for, so it retries once.
    retried: RefCell<Option<String>>,
    /// Songs whose links are being got ahead right now.
    warming: Rc<RefCell<HashSet<String>>>,
    /// Where the queue was started from. Its key lights up that card's play
    /// button while it plays; its name heads Now playing and the queue.
    playing_from: RefCell<PlayingFrom>,
    /// What asked for the next change of song, and when, for the log.
    change_asked: Cell<Option<(&'static str, Instant)>>,
    player: RefCell<Player>,
    /// Spotify songs being matched, by the page key of their playlist.
    spotify_jobs: RefCell<HashMap<String, SpotifyJob>>,
    /// A Spotify playlist whose card's play button was pressed: it starts
    /// playing as soon as one of its songs is matched.
    spotify_autoplay: RefCell<Option<PlayingFrom>>,
    /// Spotify playlists being copied to YouTube Music, by browse id, so
    /// one is not copied twice at once.
    spotify_copying: RefCell<HashSet<String>>,
    /// A sync is under way, so a second does not start on top of it.
    syncing: Cell<bool>,
    /// Syncs every pair now and then, while Tonearm is open.
    sync_timer: Timer,
    dj_timer: Timer,
    update_timer: Timer,
    /// Watches the mixes being made while Home shows them (`mixes`).
    mixes_timer: Timer,
    /// Brings the shared settings and pins in step with the Tonearm account.
    settings_timer: Timer,
    /// Looks for changed playlists every minute.
    check_timer: Timer,
    /// Waits a moment after a change made in Tonearm.
    soon_timer: Timer,
    /// Ticks an upcoming release's countdown while its page is up.
    countdown_timer: Timer,
    /// Pairs to sync once the sync under way is done.
    sync_waiting: RefCell<HashSet<String>>,
    /// The pair syncing now, by Spotify browse id, for its row's line.
    sync_running: RefCell<Option<String>>,
    /// The Syncs page's rows, and which filling of them covers belong to.
    sync_rows: Rc<VecModel<SyncRowData>>,
    sync_generation: Cell<u64>,
    lyrics: RefCell<LyricsState>,
    cover: RefCell<Option<Cover>>,
    /// The clip looping as the cover: in the panel, or in both views when
    /// they show the same one.
    canvas: RefCell<Option<Motion>>,
    /// The video playing before a restart at another size, kept showing
    /// until the new one's first frame, so the picture never stops.
    handover: RefCell<Option<Motion>>,
    /// Fancy lyrics on: the song's generation, and its lyrics as found, to
    /// go back to. Only ever the song playing.
    fancy: RefCell<Option<(u64, lyrics::Lyrics)>>,
    /// When Ctrl+6 was pressed, for Ctrl+7 to follow.
    fancy_key: Cell<Option<Instant>>,
    /// Whether Now playing was expanded, and the side panel, before it went
    /// over the whole screen.
    before_full: Cell<(bool, i32)>,
    /// The clip in expanded Now playing, when it is not the panel's.
    wide: RefCell<Option<Motion>>,
    /// The music video playing in the cover's place, and its song's
    /// generation, to start again sharper for fullscreen and back.
    video: RefCell<Option<(resolver::Stream, u64)>>,
    /// Counts clips, for `Motion::id`.
    clips: Cell<u64>,
    /// Counts songs picked to play, so a music video's song found late only
    /// starts if nothing else was picked meanwhile.
    picks: Cell<u64>,
    /// The player generation of the song picked last, for a lookup waiting
    /// on a worker to tell it is out of date without the UI thread.
    latest_pick: Arc<AtomicU64>,
    /// The artist on Now playing's About the artist.
    artist_about: RefCell<Option<now_panel::Artist>>,
    /// Set once a music video has played here and till the Song | Video
    /// switch goes back to audio: songs that follow play as their music
    /// video, where a sure one is found, so the video carries on.
    video_mode: Cell<bool>,
    /// The songs `video_mode` put a music video in the place of, by the
    /// video's id, to put back if the mode ends before the video plays.
    video_swaps: RefCell<HashMap<String, Item>>,
    /// While a Party guest or a Tonearm Connect remote: the other device's
    /// time, for a music video to keep to. Set each tick; None otherwise.
    remote_time: Arc<Mutex<Option<RemoteTime>>>,
    /// An album page's moving cover, playing over its hero art.
    page_motion: RefCell<Option<canvas::Clip>>,
    /// What may move in the cover's place, first to last, as in Settings.
    cover_order: RefCell<Vec<CoverKind>>,
    outgoing: RefCell<Option<Outgoing>>,
    known_clips: RefCell<Vec<clips::Known>>,
    clock: Cell<(u64, Instant)>,
    /// Where a seek sent the song, shown until the audio's report catches
    /// up, so the timeline doesn't jump back.
    seek_hold: audio::SeekHold,
    /// The line under the player bar's seek bar.
    play_status: RefCell<play_status::PlayStatus>,
    /// Play or pause just pressed, shown until the audio takes it, so the
    /// button doesn't flick back.
    play_hold: audio::PlayHold,
    /// Seconds a song crossfades into the next one over. Zero is off.
    crossfade: Cell<u32>,
    /// Songs changed by hand crossfade too, not only where one ends.
    crossfade_manual: Cell<bool>,
    /// The crossfade mode is Automix: plain crossfades use the analysis.
    crossfade_automix: Cell<bool>,
    /// The song chosen by hand that is being opened to crossfade into.
    hand_fade: RefCell<Option<HandFade>>,
    /// A mix's preview being opened, to play once it is.
    ahead: RefCell<Option<open_ahead::Ahead>>,
    /// Songs' analyses read from the library, by video id.
    analyses: RefCell<HashMap<String, Rc<analysis::Analysis>>>,
    /// The playing song's bass hits for the pulsing cover, by video id.
    bass_hits: RefCell<(String, Vec<(f32, f32)>)>,
    /// Songs looked for in the library and not found, so the next tick does
    /// not look again. Cleared for a song when its analysis comes in.
    unanalyzed: RefCell<HashSet<String>>,
    /// Songs whose analysis didn't fit the audio and was worked out again
    /// this run, so it is not thrown away a second time.
    refitted: RefCell<HashSet<String>>,
    /// The player generation of the song, and the `prepare` token of the
    /// next one, whose analysis was last checked against the audio.
    fit_checked: Cell<(u64, u64)>,
    /// The mix into the next song, once worked out.
    planned: RefCell<next_song::PlanCache>,
    /// The mix turned off for this play alone: the player generation of the
    /// song it leaves, and the song it goes into.
    skipped_mix: RefCell<Option<(u64, String)>>,
    /// Playlists with mix mode on, by page key.
    mixed_playlists: RefCell<HashSet<String>>,
    /// The transition open in the editor.
    editing: RefCell<Option<mixing::Editing>>,
    /// The next editor opened is on a mix to verify (Mixes to fix, the Mix
    /// studio).
    edit_to_verify: Cell<bool>,
    /// Late Spotify matches' playlist-sized work (queue, chips) is waiting
    /// for its turn, done once for every match that came meanwhile.
    spotify_flush_due: Cell<bool>,
    /// A match was placed since the chips were last refreshed.
    /// The page items whose Spotify match arrived since the last flush.
    spotify_rows_dirty: RefCell<HashSet<usize>>,
    /// Songs matched for the playing playlist, not yet added to the queue.
    spotify_to_queue: RefCell<(String, Vec<Item>)>,
    /// The editor picture's shape, units across at 230 tall, as it is on
    /// screen: what its paths are drawn at.
    mix_shape: Cell<f32>,
    /// Unsaved choices from the editor, played in place of the saved ones
    /// between these two songs, for a preview.
    previewing: RefCell<Option<(String, String, transition::Settings)>>,
    /// The preview playing, to move the editor's playhead.
    preview_track: RefCell<Option<mixing::PreviewTrack>>,
    /// The queue and place set aside while the editor's preview plays its
    /// two songs alone, to put back when the editor closes.
    held: RefCell<Option<mixing::Held>>,
    /// The queue the last play replaced, to put back.
    put_back: RefCell<put_back::PutBack>,
    /// The next `start_queue` is the editor's preview (see `held`).
    preview_start: Cell<bool>,
    /// The editor's preview plays on the device this one controls.
    preview_on_remote: Cell<bool>,
    /// The playhead's last place in seconds of the transition, and when.
    /// It runs on this clock and leans towards the reports, which come in
    /// steps.
    playhead_clock: Cell<Option<(f64, Instant)>>,
    /// The song the playhead last followed, and when it took over. Reports
    /// are unsteady for a moment as the playing song changes over.
    playhead_song: RefCell<(String, Instant)>,
    /// When the preview's spinner started turning.
    spinner_from: Cell<Option<Instant>>,
/// The language lyrics are translated into: an index into
    /// `TRANSLATE_CHOICES`, zero for off.
    translate: Cell<usize>,
    /// The lyrics show what Clean takes out of the song dimmed.
    dims_cuts: Cell<bool>,
    /// The next song, being opened ahead for a crossfade.
    fade_next: RefCell<Option<FadeNext>>,
    /// The stretch of the song mixed into last that its mix takes (by its
    /// video id), so the shine carries on over it once it has the bar.
    mix_in: RefCell<Option<(String, (f32, f32))>>,
    /// Counts the songs opened ahead, so each gets its own token.
    fade_token: Cell<u64>,
    /// Volume levelling: an index into `LEVELLING`.
    levelling: Cell<i32>,
    /// Each song's loudness in LKFS, by video id, as YouTube measured it.
    loudness: RefCell<HashMap<String, f32>>,
    /// Video ids whose loudness is being looked up.
    loudness_asked: RefCell<HashSet<String>>,
    sleep: Cell<sleep::Timer>,
    steps: steps::Steps,
    /// The still cover's blur that the background waves from.
    backdrop_base: RefCell<Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
    /// The mini player, while it is open.
    mini: RefCell<Option<mini::Mini>>,
    /// The last song's blur while the background fades from it, and when
    /// that began.
    backdrop_old: RefCell<Option<(slint::SharedPixelBuffer<slint::Rgba8Pixel>, Instant)>>,
    /// The song the heart and the playlist tick are for, and how they last
    /// stood for each song shown.
    marks: RefCell<(Option<String>, HashMap<String, (bool, bool)>)>,
    /// Whether a frame of the flow is being made (`flow`), and whether
    /// another was asked for meanwhile.
    flow_busy: Cell<bool>,
    flow_again: Cell<bool>,
    /// One made, waiting for the next step to show in.
    flow_ready: RefCell<Option<flow::Frame>>,
    /// Where the playing video's chapters start, in ms, for marking the one
    /// playing. Empty for a song or a video with none.
    chapter_starts: RefCell<Vec<u64>>,
    /// Whether closing the window sends Tonearm to the tray.
    close_to_tray: Cell<bool>,
    /// Open while AI assistants may control Tonearm.
    assistants: RefCell<Option<local_link::LocalLink>>,
    /// Open while a Stream Deck may control Tonearm.
    stream_deck: RefCell<Option<local_link::LocalLink>>,
    /// Whether the window is closed to the tray.
    hidden: Cell<bool>,
    /// Whether the taskbar buttons and tray are hooked up.
    #[cfg(windows)]
    attached: Cell<bool>,
    /// Whether the window was minimised, or behind others, at the last tick.
    out_of_sight: Cell<bool>,
    /// When other windows over this one were last looked for.
    #[cfg(windows)]
    cover_checked: Cell<Instant>,
    lyrics_clock: lyrics_clock::LyricsClock,
    /// The tempo and key shown for songs seen in the queue, by video id.
    queue_tempos: RefCell<HashMap<String, (String, String)>>,
    services: services::Services,
    settings: RefCell<services::Settings>,
    lastfm_token: RefCell<String>,
    /// The Tonearm account's devices, by id, as listed in Settings.
    tonearm_devices: RefCell<Vec<String>>,
    /// The assistants connected to the account, by id, as listed in Settings.
    assistants_connected: RefCell<Vec<String>>,
    /// Counts pairing codes made, so an old code's timer leaves a newer one.
    tonearm_pair: Cell<u32>,
    /// When a row of the queue was last clicked.
    queue_clicked: Cell<Option<Instant>>,
    /// The radio after the last song couldn't be fetched when last asked.
    radio_failed: Cell<bool>,
    /// Counts Discord link attempts, so an old one's wait leaves a newer one.
    discord_link_try: Cell<u32>,
    listen: RefCell<tonearm_core::listen::Listen>,
    /// When the song on Discord started, in Unix seconds, or None while it
    /// shows nothing; and when Discord was last told.
    presence: Cell<(Option<u64>, Instant)>,
    toast_timer: Timer,
    /// The Party this computer is in, and its tick (src/party.rs).
    party: RefCell<Option<party::Here>>,
    party_timer: Timer,
    /// Tonearm Connect: the live link to the account's other devices, and
    /// its tick (src/tonearm_connect.rs).
    connect: RefCell<Option<tonearm_connect::Linked>>,
    connect_timer: Timer,
    /// Friends (src/friends.rs), and its fetch while nothing comes live.
    friends: RefCell<friends::Friends>,
    friends_timer: Timer,
    /// What is on its way, for the buttons that wait on it (src/working.rs).
    working: RefCell<HashSet<String>>,
    lab_timer: Timer,
    studio_timer: Timer,
    party_swap_timer: Timer,
    /// What the toast's button does, while it shows one.
    toast_action: RefCell<Option<Box<dyn Fn(&Rc<App>)>>>,
    release: RefCell<Option<update::Release>>,
    suggest: RefCell<Suggest>,
    suggest_timer: Timer,
    /// What was searched for lately, newest first.
    recent_searches: RefCell<Vec<String>>,
    /// What each line of the open right click menu does.
    menu: RefCell<Vec<menu::Action>>,
    /// What the name prompt open now is for.
    prompt: RefCell<Option<menu::Prompt>>,
    /// The Cast devices found, and the cast to one of them.
    casting: RefCell<casting::Casting>,
    #[cfg(windows)]
    keys: RefCell<Option<media_keys::Keys>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Whether a new version downloads by itself now.
fn fetches_updates() -> bool {
    tonearm_core::settings::auto_updates() && !music_video::metered()
}

/// A size in bytes as "44.3 MB".
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1048576.0)
}

/// Runs `f` on the UI thread with the app. Safe to call from any thread.
#[track_caller]
fn on_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let from = std::panic::Location::caller();
    let _ = slint::invoke_from_event_loop(move || {
        let app = APP.with(|slot| slot.borrow().clone());
        if let Some(app) = app {
            ui_timing::event_over();
            let started = Instant::now();
            f(&app);
            // Anything holding the window this long is felt as a freeze.
            let took = started.elapsed();
            ui_timing::held(took, || from.to_string());
            if took > Duration::from_millis(150) {
                eprintln!("slow on the window: {took:?} from {from}");
            }
        }
    });
}

/// When Tonearm started, for `startup_mark`.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Notes how long after starting a step of opening the window came.
fn startup_mark(step: &str) {
    let started = STARTED.get_or_init(Instant::now);
    eprintln!("startup: {step} at {} ms", started.elapsed().as_millis());
}

/// The average colour of a picture, scaled so its brightest channel is
/// `peak`. Dark enough that white text on top stays readable.
fn tint_of(image: &Image, peak: f32) -> Option<slint::Color> {
    let pixels = image.to_rgba8()?;
    let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
    for pixel in pixels.as_slice().iter().step_by(7) {
        // Faded corners would pull the colour toward black.
        if pixel.a < 128 {
            continue;
        }
        r += pixel.r as u32;
        g += pixel.g as u32;
        b += pixel.b as u32;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let (r, g, b) = ((r / n) as f32, (g / n) as f32, (b / n) as f32);
    let scale = peak / r.max(g).max(b).max(1.0);
    let channel = |v: f32| (v * scale).clamp(0.0, 255.0) as u8;
    Some(slint::Color::from_rgb_u8(channel(r), channel(g), channel(b)))
}

/// An upcoming release's countdown card in the hero: its day, and the
/// days, hours, minutes and seconds left, the last three as two digits.
fn fill_countdown(data: &mut PageHeader, release_ms: i64) {
    let [d, h, m, s] = tonearm_core::upcoming::countdown_parts(release_ms);
    data.countdown_day = if d + h + m + s == 0 {
        "OUT NOW".into()
    } else {
        tonearm_core::upcoming::countdown_day(release_ms).into()
    };
    let parts: Vec<SharedString> =
        [d.to_string(), format!("{h:02}"), format!("{m:02}"), format!("{s:02}")].into_iter().map(Into::into).collect();
    data.countdown = ModelRc::new(VecModel::from(parts));
}

fn clock_text(seconds: f32) -> SharedString {
    tonearm_core::words::clock_seconds(seconds).into()
}

/// Search results put the kind first and the length last in the subtitle:
/// "Song • Daft Punk • Discovery • 5:21". Returns the artist and the length.
fn canvas_keys(s: &services::Settings) -> canvas::Keys {
    canvas::Keys {
        cookie: s.spotify_cookie.clone(),
        client_id: s.spotify_id.clone(),
        client_secret: s.spotify_secret.clone(),
    }
}


/// How wide a person's picture is on the credits card.
const CREDIT_PICTURE: u32 = 96;

/// A song's lyrics, from those found already or the sources. Blocks.
fn find_lyrics(client: &innertube::Client, item: &Item) -> Option<lyrics::Lyrics> {
    let (artist, seconds) = credits(item);
    lyrics::fetch(client, &lyrics_query(item, &artist, seconds))
}

fn lyrics_query<'a>(item: &'a Item, artist: &'a str, seconds: f32) -> lyrics::Query<'a> {
    lyrics::Query {
        video_id: item.video_id.as_deref().unwrap_or(""),
        title: &item.title,
        artist,
        seconds,
        video: innertube::wide_art(item),
    }
}

/// A song as Last.fm and Discord are told of it. `duration` is its length as
/// the player knows it, 0 for as listed.
fn service_track(item: &Item, duration: f32, position: f32) -> services::Track {
    let (artist, album, seconds) = credits_with_album(item);
    // Every artist, as Spotify lists them on Discord: "Artist 1, Artist 2",
    // not YouTube Music's "&".
    let artist = if item.artists.len() > 1 {
        item.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")
    } else {
        artist
    };
    services::Track {
        title: item.title.clone(),
        lead_artist: lead_artist(item, &artist),
        artist,
        album,
        seconds: if duration > 0.0 { duration } else { seconds },
        art: item.thumb.clone(),
        position,
    }
}

fn credits(item: &Item) -> (String, f32) {
    let (artist, _, seconds) = credits_with_album(item);
    (artist, seconds)
}

/// The line under a row's title, and beside an Album column, with its links.
fn set_line(data: &mut ItemData, item: &Item, place: item_line::Place, list: List) {
    let with_links = |place| {
        let line = item_line::line(item, place, list);
        let runs = detail::link_runs(&line, item);
        (line.into(), ModelRc::new(VecModel::from(runs)))
    };
    (data.subtitle, data.runs) = with_links(place);
    (data.beside_album, data.beside_album_runs) = match place {
        // The columns say all of it.
        item_line::Place::TopSong | item_line::Place::TopSongBesidePlays => Default::default(),
        _ => with_links(item_line::Place::RowBesideAlbum),
    };
}

/// The first credited artist, for scrobbling. YouTube's links name each
/// artist on its own, so a duo like "Simon & Garfunkel" stays whole. With
/// no links, the credit line is cut at the first ", " or " & ".
fn lead_artist(item: &Item, artist: &str) -> String {
    tonearm_core::listen::lead_artist(&item.artists, artist)
}

/// As `credits`, with the album in the middle. The album is empty when the
/// subtitle has none, as for videos, which show a view count there.
fn credits_with_album(item: &Item) -> (String, String, f32) {
    let parts = item_line::Parts::of(item);
    let seconds = Some(item.duration_secs()).filter(|s| *s > 0.0).or(parts.seconds()).unwrap_or(0.0);
    (parts.by, parts.album, seconds)
}

/// What a toast is about, shown as an icon at its start. The numbers are
/// the window's `toast-icon`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastIcon {
    #[default]
    None = 0,
    Done = 1,
    Problem = 2,
    Liked = 3,
    Queue = 4,
    PlayNext = 5,
    Download = 6,
    Removed = 7,
    Link = 8,
    Mix = 9,
    Undone = 10,
    Playlist = 11,
}

fn bars_data([a, b, c, d]: playing_bars::Heights) -> BarsData {
    BarsData { a, b, c, d }
}

impl App {
    fn toast(self: &Rc<Self>, message: impl Into<SharedString>) {
        self.show_toast(ToastIcon::None, message.into(), "", None, Duration::from_secs(5));
    }

    /// A toast with an icon for what happened.
    fn toast_icon(self: &Rc<Self>, icon: ToastIcon, message: impl Into<SharedString>) {
        self.show_toast(icon, message.into(), "", None, Duration::from_secs(5));
    }

    /// Something went wrong: the toast says so with a warning sign, and
    /// stays a little longer to be read.
    fn toast_problem(self: &Rc<Self>, message: impl Into<SharedString>) {
        self.show_toast(ToastIcon::Problem, message.into(), "", None, Duration::from_secs(7));
    }

    /// A toast with a button. It stays longer, so there is time to click.
    fn toast_with(
        self: &Rc<Self>,
        message: impl Into<SharedString>,
        label: &str,
        action: impl Fn(&Rc<App>) + 'static,
    ) {
        self.toast_icon_with(ToastIcon::None, message, label, action);
    }

    fn toast_icon_with(
        self: &Rc<Self>,
        icon: ToastIcon,
        message: impl Into<SharedString>,
        label: &str,
        action: impl Fn(&Rc<App>) + 'static,
    ) {
        self.show_toast(icon, message.into(), label, Some(Box::new(action)), Duration::from_secs(10));
    }

    fn show_toast(
        self: &Rc<Self>,
        icon: ToastIcon,
        message: SharedString,
        label: &str,
        action: Option<Box<dyn Fn(&Rc<App>)>>,
        lasts: Duration,
    ) {
        self.ui.set_toast(plain(&message).into());
        self.ui.set_toast_icon(icon as i32);
        self.ui.set_toast_shown(true);
        self.ui.set_toast_action(label.into());
        *self.toast_action.borrow_mut() = action;
        let weak = Rc::downgrade(self);
        self.toast_timer.start(TimerMode::SingleShot, lasts, move || {
            if let Some(app) = weak.upgrade() {
                app.hide_toast();
            }
        });
    }

    /// Lets the toast fade away. Its words and icon stay while it does;
    /// its button stops working at once.
    fn hide_toast(&self) {
        self.ui.set_toast_shown(false);
        self.toast_action.borrow_mut().take();
    }

    fn toast_clicked(self: &Rc<Self>) {
        let action = self.toast_action.borrow_mut().take();
        self.toast_timer.stop();
        self.hide_toast();
        if let Some(action) = action {
            action(self);
        }
    }

    // ---------------------------------------------------------- thumbnails

    /// Screen pixels for `logical` pixels of the UI. Art is fetched at this
    /// size so it stays sharp on a scaled display.
    fn physical(&self, logical: u32) -> u32 {
        (logical as f32 * self.ui.window().scale_factor()).round() as u32
    }

    /// A square thumbnail from the cache, or None while it loads. `px` is in
    /// logical pixels; zero means the row draws no art, so nothing is fetched.
    /// None always ends in a picture, if only a stand-in for one that can't
    /// be had: what waits for it is a Bone until then.
    fn thumb(self: &Rc<Self>, url: &str, px: u32, target: Target) -> Option<Image> {
        if px == 0 {
            return None;
        }
        if url.is_empty() {
            return target.stand_in();
        }
        let px = self.physical(px);
        let key = images::Cache::key(url, px);
        self.load_art(key, url, target, move |http, url| images::fetch(http, url, px))
    }

    /// A wide picture, such as an artist banner, `width` pixels across.
    fn wide_thumb(self: &Rc<Self>, url: &str, width: u32, target: Target) -> Option<Image> {
        if url.is_empty() {
            return target.stand_in();
        }
        // Banners are wide already, so a big display gets no more than this.
        let width = self.physical(width).min(2048);
        let key = images::wide_key(url, width);
        self.load_art(key, url, target, move |http, url| {
            images::fetch_wide(http, url, width)
        })
    }

    /// The same, uncut, for a place of another shape than a banner's.
    fn whole_thumb(self: &Rc<Self>, url: &str, width: u32, target: Target) -> Option<Image> {
        if url.is_empty() {
            return target.stand_in();
        }
        let width = self.physical(width).min(2048);
        let key = images::whole_key(url, width);
        self.load_art(key, url, target, move |http, url| images::fetch_whole(http, url, width))
    }

    fn load_art(
        self: &Rc<Self>,
        key: String,
        url: &str,
        target: Target,
        fetch: impl Fn(&ureq::Agent, &str) -> Option<images::Pixels> + Send + 'static,
    ) -> Option<Image> {
        if let Some(pixels) = self.cache.borrow_mut().get(&key) {
            return Some(Image::from_rgba8(pixels));
        }
        let mut pending = self.pending.borrow_mut();
        if let Some(waiting) = pending.get_mut(&key) {
            // A list that draws itself again asks for every picture still
            // coming each time: once is enough, or the asks double with
            // every picture that comes in.
            if !waiting.contains(&target) {
                waiting.push(target);
            }
            return None;
        }
        // The playing song's cover goes ahead of every thumbnail queued
        // for the page, which on a long playlist can be hundreds.
        let urgent = matches!(target, Target::Track { .. });
        // The page showing goes before those left behind, whose covers can be
        // hundreds; what is only loaded ahead goes last.
        let group = match &target {
            Target::Page { generation, .. } => *generation,
            Target::Warm => 0,
            _ => self.page.try_borrow().map_or(0, |page| page.generation),
        };
        pending.insert(key.clone(), vec![target]);
        let (http, url) = (self.http.clone(), url.to_string());
        let local = url.starts_with("file:");
        let job = move || {
            // One more try after a moment: a dropped download would leave
            // the picture missing until it was asked for again. A file
            // that failed to read won't read on a second go.
            let pixels = fetch(&http, &url).or_else(|| {
                if local {
                    return None;
                }
                std::thread::sleep(Duration::from_secs(1));
                fetch(&http, &url)
            });
            on_ui(move |app| {
                let targets = app.pending.borrow_mut().remove(&key).unwrap_or_default();
                let Some(pixels) = pixels else {
                    for target in targets {
                        app.no_picture(target);
                    }
                    return;
                };
                app.cache.borrow_mut().put(key, pixels.clone());
                for target in targets {
                    // Friends draws itself again, from the cache.
                    if let Target::Friends { generation } = target {
                        app.draw_friends(generation);
                        continue;
                    }
                    if let Target::SaveTo { generation } = target {
                        app.save_to_draw(generation);
                        continue;
                    }
                    app.place_thumb(target, Image::from_rgba8(pixels.clone()));
                }
            });
        };
        if urgent {
            let _ = std::thread::Builder::new().name("art-now".into()).spawn(job);
        } else if local {
            self.local_art.run(job);
        } else {
            self.art.run_in(group, job);
        }
        None
    }

    /// A picture couldn't be had. Asked for again, it is tried again.
    fn no_picture(&self, target: Target) {
        match target {
            // A smaller copy may already stand in for the song's big cover.
            Target::Track { .. } if self.ui.get_track_has_art() => {}
            Target::Hero { generation } if self.ui.get_header().banner => {
                if self.page.borrow().generation == generation {
                    let mut data = self.ui.get_header();
                    data.art_missing = true;
                    self.ui.set_header(data);
                }
            }
            _ => {
                if let Some(image) = target.stand_in() {
                    self.place_thumb(target, image);
                }
            }
        }
    }

    fn place_thumb(&self, target: Target, image: Image) {
        let set = |model: &VecModel<ItemData>, index: usize| {
            if let Some(mut data) = model.row_data(index) {
                data.art = image.clone();
                data.has_art = true;
                model.set_row_data(index, data);
            }
        };
        match target {
            Target::Page { generation, id } => {
                let page = self.page.borrow();
                if page.generation != generation {
                    return;
                }
                match page.places.get(id) {
                    Some(Place::Row(row) | Place::Extra(row)) => {
                        if let Some(mut data) = page.rows.row_data(*row) {
                            if data.kind == 7 {
                                data.backdrop = backdrop_of(&image);
                            }
                            data.item.art = image.clone();
                            data.item.has_art = true;
                            page.rows.set_row_data(*row, data);
                        }
                    }
                    Some(Place::Card(model, index)) => set(model, *index),
                    Some(Place::Gone) | None => {}
                }
                // An artist's latest release is shown again in their column.
                let mut aside = self.ui.get_artist_aside();
                if aside.has_latest && aside.latest.id == id as i32 {
                    aside.latest.art = image;
                    aside.latest.has_art = true;
                    self.ui.set_artist_aside(aside);
                }
            }
            Target::Queue { generation, index } => {
                let player = self.player.borrow();
                if player.queue_generation == generation {
                    set(&player.model, index);
                    if let Some(row) = player.up_next_row(index) {
                        set(&player.up_next, row);
                    }
                }
            }
            Target::Suggest { generation, row } => {
                let suggest = self.suggest.borrow();
                if suggest.generation != generation {
                    return;
                }
                if let Some(mut data) = suggest.rows.row_data(row) {
                    data.item.art = image;
                    data.item.has_art = true;
                    suggest.rows.set_row_data(row, data);
                }
            }
            Target::Track { generation } => {
                // The still cover always goes in. Moving covers and the
                // Canvas play in a layer of their own on top of it.
                if self.player.borrow().generation == generation {
                    self.set_tint(&image);
                    if !self.ui.get_track_motion_on() {
                        self.backdrop_of(&image);
                    }
                    self.show_song_cover(image);
                    self.ui.set_track_has_art(true);
                }
            }
            Target::Warm => {}
            Target::VideoInfo { generation } => {
                if self.player.borrow().generation == generation {
                    self.ui.set_video_info_art(image);
                    self.ui.set_video_info_has_art(true);
                }
            }
            Target::Hero { generation } => {
                if self.page.borrow().generation == generation {
                    self.set_hero_art(image);
                }
            }
            Target::HomeTile { generation, index } => self.home_tile_art(generation, index, image),
            Target::ReportCover { to } => {
                if to { self.ui.set_report_to_art(image) } else { self.ui.set_report_from_art(image) }
            }
            Target::FixCover { video_id } => self.show_fix_cover(std::str::from_utf8(&video_id).unwrap_or_default(), image),
            Target::EditorCover { to, video_id } => self.show_editor_cover(to, std::str::from_utf8(&video_id).unwrap_or_default(), image),
            Target::Account { picture } => {
                if self.you_picture.get() == picture {
                    self.ui.set_account_art(image);
                    self.ui.set_account_has_art(true);
                }
            }
            Target::Listening { generation, id } => self.listening_art(generation, id, image),
            Target::LabCover { generation, id } => self.lab_cover(generation, id, image),
            Target::StudioSong { shown, side } => self.studio_song_cover(shown, side, image),
            Target::StudioFound { generation, id } => self.studio_found_cover(generation, id, image),
            Target::SwapFound { generation, id } => self.party_swap_cover(generation, id, image),
            Target::ProfilePhoto { picture } => {
                if self.you_picture.get() == picture {
                    self.ui.set_profile_art(image);
                    self.ui.set_profile_has_art(true);
                }
            }
            Target::Profile { generation, index } => {
                let profile = self.profile.borrow();
                if profile.generation == generation {
                    if let Some(model) = &profile.model {
                        set(model, index);
                    }
                }
            }
            Target::Pinned { generation, index } => {
                let rows = self.pinned_rows.borrow();
                if rows.generation == generation {
                    set(&rows.model, index);
                }
            }
            Target::SyncRow { generation, index, side } => {
                if self.sync_generation.get() != generation {
                    return;
                }
                if let Some(mut row) = self.sync_rows.row_data(index) {
                    if side == 0 {
                        row.from_art = image;
                        row.from_has_art = true;
                    } else {
                        row.to_art = image;
                        row.to_has_art = true;
                    }
                    self.sync_rows.set_row_data(index, row);
                }
            }
            Target::MixArtist { generation, index } => self.place_mix_thumb(generation, index, image),
            Target::ArtistAbout { generation } => self.place_artist_about(generation, image),
            Target::Credit { generation, index } => {
                if self.player.borrow().generation != generation {
                    return;
                }
                let credits = self.ui.get_track_credits();
                if let Some(mut person) = credits.row_data(index) {
                    person.art = image;
                    person.has_art = true;
                    credits.set_row_data(index, person);
                }
            }
            collab_target => {
                self.place_collab_thumb(&collab_target, image);
            }
        }
    }

    /// Tints the player and side panel with the cover's average colour,
    /// pulled toward a mid brightness so text stays readable on top.
    /// The song's cover, and the small one the player bar and the mini
    /// player show.
    fn show_song_cover(&self, image: Image) {
        let px = (120.0 * self.ui.window().scale_factor()) as u32;
        self.ui.set_track_thumb(images::small(&image, px));
        self.ui.set_track_art(image);
    }

    fn set_tint(&self, image: &Image) {
        if let Some(colour) = tint_of(image, 150.0) {
            self.ui.set_tint(colour);
        }
    }

    /// A queue row: a video shows its frame 16:9, as in search. Its line is
    /// the artist and the length, without the album, and it has the tempo and
    /// key once known (`load_queue_tempos`).
    fn queue_data(self: &Rc<Self>, item: &Item, generation: u64, index: usize) -> ItemData {
        let mut data = self.list_data(item, index, Target::Queue { generation, index });
        let line = tonearm_core::queue::line(&detail::by(item), &item.duration);
        data.runs = ModelRc::new(VecModel::from(detail::link_runs(&line, item)));
        data.subtitle = line.into();
        if let Some((bpm, camelot)) = item.video_id.as_ref().and_then(|id| self.queue_tempos.borrow().get(id).cloned()) {
            data.key_color = mixing::key_color(&camelot);
            data.bpm = bpm.into();
            data.camelot = camelot.into();
        }
        data
    }

    /// Looks up the tempo and key of the queue's songs that have none yet, off
    /// the window's thread, as a queue can hold a thousand.
    fn load_queue_tempos(&self) {
        let ids: Vec<String> = {
            let known = self.queue_tempos.borrow();
            let player = self.player.borrow();
            player.queue.items().iter().filter_map(|i| i.video_id.clone()).filter(|id| !known.contains_key(id)).collect()
        };
        if ids.is_empty() {
            return;
        }
        self.api.run(move || {
            let found = library::summaries(&ids);
            if !found.is_empty() {
                on_ui(move |app| app.show_queue_tempos(found));
            }
        });
    }

    fn show_queue_tempos(&self, found: HashMap<String, library::Summary>) {
        let player = self.player.borrow();
        for (i, item) in player.queue.items().iter().enumerate() {
            let Some(summary) = item.video_id.as_ref().and_then(|id| found.get(id)) else { continue };
            let Some(mut data) = player.model.row_data(i) else { continue };
            let (bpm, camelot) = summary.shown();
            data.key_color = mixing::key_color(&camelot);
            data.bpm = bpm.into();
            data.camelot = camelot.into();
            if let Some(row) = player.up_next_row(i) {
                player.up_next.set_row_data(row, data.clone());
            }
            player.model.set_row_data(i, data);
        }
        self.queue_tempos.borrow_mut().extend(found.iter().map(|(id, s)| (id.clone(), s.shown())));
    }

    /// A list row with small art: a video shows its frame 16:9, as the
    /// phone draws every row of one.
    fn list_data(self: &Rc<Self>, item: &Item, id: usize, target: Target) -> ItemData {
        if !innertube::wide_art(item) {
            return self.item_data(item, id, 64, target);
        }
        let mut data = self.item_data(item, id, 0, target.clone());
        data.wide = true;
        data.has_art = false;
        data.art = Image::default();
        if let Some(art) = self.wide_thumb(&item.thumb, 80, target) {
            data.art = art;
            data.has_art = true;
        }
        data
    }

    /// A row of a list of every kind: its line says what it is and whose, as
    /// a card's does.
    pub(crate) fn mixed_kinds_data(self: &Rc<Self>, item: &Item, id: usize, target: Target) -> ItemData {
        says_kind(self.item_data(item, id, 64, target))
    }

    fn item_data(self: &Rc<Self>, item: &Item, id: usize, px: u32, target: Target) -> ItemData {
        let tile = match item.browse_id.as_deref() {
            _ if !item.thumb.is_empty() => 0,
            Some(spotify::CONNECT) => 4,
            Some(YTM_SIGN_IN) => 5,
            Some("FEmusic_new_releases" | "FEmusic_new_releases_albums") => 1,
            Some("FEmusic_charts") => 2,
            Some("FEmusic_moods_and_genres") => 3,
            _ if item.title == "New releases" => 1,
            _ if item.title == "Charts" => 2,
            _ if item.title == "Moods & genres" => 3,
            _ => 0,
        };
        let art = match item.color.filter(|_| item.thumb.is_empty()) {
            Some(color) => Some(mood_art(color)),
            None if tile != 0 => None,
            None => self.thumb(&item.thumb, px, target),
        };
        let mixed = tonearm_core::dj::mixed_subtitle(item);
        let by = detail::by(item);
        let by_runs = detail::link_runs(&by, item);
        let card_line = item_line::of(item);
        let card_runs = detail::link_runs(&card_line, item);
        let (album, album_browse) = item.album.clone().unwrap_or_default();
        let mut data = ItemData {
            id: id as i32,
            song: item.kind == Kind::Song && item.video_id.is_some(),
            key: history::key_of(item).unwrap_or_default().into(),
            title: item.title.as_str().into(),
            mixed: mixed.is_some(),
            card_line: card_line.into(),
            card_runs: ModelRc::new(VecModel::from(card_runs)),
            because: item.because.as_str().into(),
            by: by.into(),
            by_runs: ModelRc::new(VecModel::from(by_runs)),
            album: album.into(),
            album_browse: album_browse.into(),
            duration: item.duration.as_str().into(),
            has_art: art.is_some(),
            art: art.unwrap_or_default(),
            tile,
            page_only: item.browse_id.as_deref().is_some_and(|id| id.starts_with("FEmusic_")),
            round: item.kind == Kind::Artist,
            downloaded: item
                .video_id
                .as_deref()
                .is_some_and(offline::is_downloaded),
            downloading: item.video_id.as_deref().is_some_and(|id| {
                !offline::is_downloaded(id) && offline::is_downloading(id)
            }),
            progress: item.video_id.as_deref().map(offline::progress).unwrap_or(0.0),
            explicit: tonearm_core::explicit::show(item),
            version: tonearm_core::song_marks::version(item).into(),
            trend: match item.trend {
                Trend::None => 0,
                Trend::Up => 1,
                Trend::Down => 2,
                Trend::Same => 3,
            },
            // Every YouTube Music song has a video id; a Spotify song has
            // one once it is matched.
            pending: item.kind == Kind::Song && item.video_id.is_none(),
            service: service_of(item.browse_id.as_deref(), item.kind == Kind::Playlist),
            about: item.about.as_str().into(),
            episode_line: if item.episode { item.episode_line().into() } else { Default::default() },
            ..ItemData::default()
        };
        set_line(&mut data, item, item_line::Place::Row, List::Songs);
        self.collab_row(&mut data, item, Some(target));
        data
    }

    // --------------------------------------------------------------- pages

    /// See `open` (page_keep.rs), which everything goes through.
    fn open_page(self: &Rc<Self>, route: Route, push: bool) {
        // Going to a page, as from a linked name in the player bar, closes
        // expanded Now playing so the page shows. A page loaded again on
        // its own (not pushed) leaves it be.
        if push {
            self.ui.set_np_expanded(false);
        }
        // And a full-screen mix editor goes back to the side panel, so the
        // page shows.
        self.ui.set_mix_full(false);
        // Edit order closes, offering to come back to unsaved moves.
        self.reorder_leave();
        // Library's "Connect Spotify" card: Spotify's sign in, in a window.
        if matches!(&route, Route::Browse { id, .. } if id == live::ID) {
            self.dj_show();
            return;
        }
        if matches!(&route, Route::Browse { id, .. } if id == spotify::CONNECT) {
            sign_in::open_for(self, sign_in::Service::Spotify);
            return;
        }
        // Library's "Sign in to YouTube Music" card, there when signed out.
        if matches!(&route, Route::Browse { id, .. } if id == YTM_SIGN_IN) {
            self.open_sign_in();
            return;
        }
        if let Route::Cover(nav) = route {
            self.show_cover(nav);
            self.ui.set_can_forward(!self.forward.borrow().is_empty());
            return;
        }
        if push {
            let over = self.ui.get_nav();
            let mut history = self.history.borrow_mut();
            // Back comes to the page this one was opened from.
            if covers_page(over) && !matches!(history.last(), Some(Route::Cover(nav)) if *nav == over) {
                history.push(Route::Cover(over));
            }
            history.push(route.clone());
            self.forward.borrow_mut().clear();
        }
        match &route {
            Route::Browse { id, .. } => self.prune_spotify_jobs(id),
            _ => self.prune_spotify_jobs(""),
        }
        // From Home or a chip's page to another of them: Home's top and the
        // chips stay up while it loads, the one picked lit, and only the
        // shelves under them load.
        let going_home = match &route {
            Route::Home => Some(None),
            Route::Browse { id, params } if id == "FEmusic_home" => Some(params.clone()),
            _ => None,
        };
        let held_chips: Option<Vec<innertube::model::Chip>> = going_home.as_ref().and_then(|params| {
            let page = self.page.borrow();
            (!page.chips.is_empty()).then(|| {
                page.chips
                    .iter()
                    .map(|c| innertube::model::Chip {
                        selected: params.is_some() && c.params == *params,
                        ..c.clone()
                    })
                    .collect()
            })
        });
        // A chip picked leaves even the scroll where it is: the rows it is
        // among are the same ones, not new ones like them.
        let stays = self.chip_picked.take() && held_chips.is_some();
        if going_home.is_some() && !stays {
            self.fill_home_tiles();
        }
        let generation = {
            let mut page = self.page.borrow_mut();
            let rows = if stays { page.rows.clone() } else { Rc::default() };
            if going_home.is_some() {
                if !stays {
                    rows.push(self.home_top_row());
                }
                while rows.row_count() > 1 + usize::from(stays) {
                    rows.remove(rows.row_count() - 1);
                }
                match &held_chips {
                    Some(chips) if stays => rows.set_row_data(1, chip_row(chips)),
                    Some(chips) => rows.push(chip_row(chips)),
                    None => {}
                }
            }
            *page = PageState {
                generation: page.generation + 1,
                rows,
                chips: held_chips.unwrap_or_default(),
                // Downloads queue the page, so they keep playing offline.
                radio_on_click: match &route {
                    Route::Browse { id, .. } => id == "FEmusic_home",
                    Route::Downloads => false,
                    _ => true,
                },
                query: match &route {
                    Route::Search(query, _) => Some(query.clone()),
                    _ => None,
                },
                ..PageState::default()
            };
            // A new page starts at its top. Set back before its rows go in:
            // set after, the list first laid them out at the last page's
            // scroll, and either kept it or worked its way back up by its
            // guess of their heights, leaving a gap over the first row.
            self.ui.set_scroll_row(-1);
            self.spots.on.set(self.history.borrow().len().saturating_sub(1));
            if !stays {
                self.ui.set_ro_scroll(0.0);
            }
            // Without the songs the search in the page leaves out: the list
            // makes rows until they fill the window, so rows of no height
            // would all be made, hundreds at a time.
            if !stays {
                self.ui.set_rows(ModelRc::new(FilterModel::new(page.rows.clone(), |row: &RowData| !row.hidden)));
            }
            self.ui.set_sort_column(0);
            self.ui.set_sort_descending(false);
            self.ui.set_sorting(false);
            page.generation
        };
        // A list page's tools and an artist's column start over.
        self.ui.set_page_find("".into());
        self.ui.set_list_dense(false);
        self.ui.set_aside_row(-1);
        self.ui.set_list_plays(false);
        self.ui.set_list_albums(false);
        self.ui.set_artist_aside(ArtistAside::default());
        // The last album's moving cover stops with its page.
        self.page_motion.borrow_mut().take();
        self.ui.set_page_motion_on(false);
        // A search keeps its title while it loads, so the tabs under it
        // stay put when another one is picked.
        let (title, made_up) = match &route {
            Route::Search(query, _) => (format!("Results for \u{201c}{query}\u{201d}"), false),
            Route::Explore => ("Explore".into(), false),
            Route::Library => ("Library".into(), false),
            Route::Browse { id, .. } if id != "FEmusic_home" && id != syncing::ALL && detail::guess_kind(&route) == 0 => {
                (tonearm_core::bones::TITLE.into(), true)
            }
            _ => (String::new(), false),
        };
        self.ui.set_page_title_bones(made_up);
        self.ui.set_page_title(title.into());
        self.ui.set_page_subtitle("".into());
        self.ui.set_page_playable(false);
        // Until the page arrives, the kind guessed from the link lays it out
        // (`bones`). The last page's colour must not flash on this one.
        let guess = detail::guess_kind(&route);
        let mut header = bones::header(&route, guess, self.client.signed_in());
        self.show_mix_header(&mut header, guess == 3);
        // A list opens in its own order: the sort's words, for their Bone.
        self.ui.set_sort_name(tonearm_core::song_sort::name(0, guess == 2).into());
        self.ui.set_header(header);
        // No colour of its own until its picture comes: the plain page's.
        self.ui.set_page_tint(self.ui.global::<Theme>().get_island());
        self.ui.set_loading(true);
        self.stand_in_rows(&route, guess);
        self.tally_rows();
        self.ui.set_ro_can_lift(false);
        self.ui.set_page_empty("".into());
        self.ui.set_page_failed(CannotLoad::default());
        self.ui.set_can_back(self.history.borrow().len() > 1);
        self.ui.set_can_forward(!self.forward.borrow().is_empty());
        self.show_now();
        self.ui.set_nav(match &route {
            // A mood chip's page is Home too, picked for the mood: Home's
            // button stays lit and YouTube Music's picture for it shows.
            Route::Home => 0,
            Route::Browse { id, .. } if id == "FEmusic_home" => 0,
            Route::Explore => 1,
            Route::Library => 2,
            Route::Downloads => 4,
            Route::Browse { id, .. } if id == syncing::ALL => 6,
            _ => -1,
        });
        self.ui.set_search_tab(match &route {
            Route::Search(_, tab) => *tab as i32,
            _ => -1,
        });
        if let Route::Downloads = route {
            let mut page = offline::downloads_page();
            page.header = Some(detail::downloads_header(&page));
            self.show(generation, Ok(page));
            return;
        }
        // The search list already fetched these results while typing.
        if let Route::Search(query, 0) = &route {
            let cached = self.suggest.borrow().cache.get(query);
            if let Some(found) = cached {
                if !found.page.shelves.is_empty() {
                    self.show(generation, Ok(found.page));
                    return;
                }
            }
        }
        // Your Spotify library and its playlists: read from Spotify, and the
        // songs matched to YouTube Music as the page shows.
        if let Route::Browse { id, .. } = &route {
            if id.starts_with(spotify::PREFIX) {
                self.open_spotify(generation, &route, id.clone());
                return;
            }
            // A Tonearm mix: today's, kept since Home asked for them.
            if tonearm_core::dj::is_dj(id) {
                self.show(generation, tonearm_core::dj::page(id));
                return;
            }
            if id.starts_with(detail::BY_NAME) {
                self.open_artist_named(generation, id.clone());
                return;
            }
            // The user's liked songs by one artist, from Liked Music as read.
            if id.starts_with(liked_by::PREFIX) {
                if let Some(page) = liked_by::ready(id) {
                    self.show(generation, Ok(page));
                    return;
                }
                let (client, id) = (self.client.clone(), id.clone());
                self.api.run(move || {
                    let page = liked_by::open(&client, &id);
                    on_ui(move |app| app.show(generation, page));
                });
                return;
            }
            // A synced pair's own pages, read from disk.
            if id.starts_with(syncing::PREFIX) {
                let all = id == syncing::ALL;
                self.show(generation, syncing::page(id));
                if all {
                    self.show_syncs();
                }
                return;
            }
        }
        let client = self.client.clone();
        // Library: your YouTube Music library, under a row of your Spotify
        // playlists when Spotify is signed in. Both are asked for at once.
        if let Route::Library = route {
            let kept = LIBRARY_PAGE.with(|kept| kept.borrow().clone());
            if let Some((page, at)) = &kept {
                self.show(generation, Ok(library_in_order(page.clone())));
                if at.elapsed() < LIBRARY_FRESH {
                    return;
                }
            }
            let shown = kept.map(|(page, _)| format!("{page:?}"));
            let (http, cookie) = (self.http.clone(), self.settings.borrow().spotify_cookie.clone());
            let signed_in = self.client.signed_in();
            self.api.run(move || {
                let spotify = (!cookie.is_empty())
                    .then(|| std::thread::spawn(move || spotify::library_shelf(&http, &cookie)));
                // Signed out of YouTube Music: Spotify still shows, and a
                // card to sign in stands where its library would be.
                let result = if signed_in {
                    tonearm_core::my_playlists::library_page(&client)
                } else {
                    Ok(Page {
                        title: "Library".into(),
                        shelves: vec![ytm_sign_in_shelf()],
                        ..Page::default()
                    })
                };
                let shelf = spotify.and_then(|s| s.join().ok());
                on_ui(move |app| {
                    let result = result.map(|mut page| {
                        library_rows(&mut page);
                        match shelf {
                            Some(Ok(shelf)) => page.shelves.insert(0, shelf),
                            Some(Err(message)) => app.toast(format!("Spotify library: {message}")),
                            None => page.shelves.insert(0, spotify::connect_shelf()),
                        }
                        page
                    });
                    let Some(shown) = shown else {
                        if let Ok(page) = &result {
                            LIBRARY_PAGE.with(|kept| *kept.borrow_mut() = Some((page.clone(), Instant::now())));
                        }
                        app.show(generation, result.map(library_in_order));
                        return;
                    };
                    // The kept copy is on screen: a failed fetch leaves it,
                    // and a changed library takes its place, still on Library.
                    let Ok(page) = result else { return };
                    let changed = format!("{page:?}") != shown;
                    LIBRARY_PAGE.with(|kept| *kept.borrow_mut() = Some((page, Instant::now())));
                    if changed && app.page_untouched(generation) {
                        app.open(Route::Library, false);
                    }
                });
            });
            return;
        }
        // Home and each mood chip's page, as last fetched: picking one
        // again shows it at once rather than loading it again.
        let home_key = match &route {
            Route::Home => Some(String::new()),
            Route::Browse { id, params } if id == "FEmusic_home" => Some(params.clone().unwrap_or_default()),
            _ => None,
        };
        let mut home_behind = false;
        if let Some(key) = &home_key {
            if let Some((mut page, fresh)) = home_page_kept(key) {
                if key.is_empty() {
                    page.shelves = self.under_shortcuts(page.shelves);
                }
                self.page.borrow_mut().sections.clear();
                self.show(generation, Ok(page));
                if fresh {
                    return;
                }
                home_behind = true;
            }
        }
        // Home is put together from several pages and the listening history.
        if let Route::Home = route {
            self.fetch_home(generation, home_behind);
            return;
        }
        if let Some(key) = home_key {
            self.api.run(move || {
                let result = client.browse("FEmusic_home", Some(&key).filter(|k| !k.is_empty()).map(String::as_str));
                on_ui(move |app| {
                    if let Ok(page) = &result {
                        keep_home_page(key, page);
                    }
                    if !home_behind {
                        app.show(generation, result);
                    }
                });
            });
            return;
        }
        // All search results: your playlists on YouTube Music and Spotify
        // with the name searched for lead them, asked for at the same time.
        if let Route::Search(query, 0) = &route {
            let Some(asked) = self.show_kept(generation, &route) else { return };
            let query = query.clone();
            self.api.run(move || {
                let result = suggest::results(&client, &query);
                on_ui(move |app| app.page_came(asked, result.map(|page| (page, Vec::new()))));
            });
            return;
        }
        let Some(asked) = self.show_kept(generation, &route) else { return };
        self.api.run(move || {
            let result = match &route {
                Route::Home => {
                    tonearm_core::liked_by::read_first(&client);
                    client.browse("FEmusic_home", None)
                }
                Route::Explore => tonearm_core::explore::fetch(&client),
                Route::Library => tonearm_core::my_playlists::library_page(&client),
                // With an artist's next release, and its own page.
                Route::Browse { id, params } => offline::lists::browse(&client, id, params.as_deref()),
                // Playlists: yours that match lead the list.
                Route::Search(query, 5) => std::thread::scope(|scope| {
                    let yours = scope.spawn(|| tonearm_core::my_playlists::cards(&client));
                    tonearm_core::youtube_songs::search_in(&client, query, 5).map(|mut page| {
                        tonearm_core::library_search::add_to_tab(&mut page, &yours.join().unwrap_or_default(), query);
                        page
                    })
                }),
                // All is grouped, and its mixed rows labelled, in `show`.
                Route::Search(query, tab) => tonearm_core::youtube_songs::search_in(&client, query, *tab),
                Route::Downloads => Ok(offline::downloads_page()),
                Route::Cover(_) => return,
            };
            on_ui(move |app| app.page_came(asked, result.map(|page| (page, Vec::new()))));
        });
    }

    // ------------------------------------------------------------- spotify

    /// Stops matching playlists that are neither playing nor `opening`,
    /// and forgets a card's play button pressed for another page.
    fn prune_spotify_jobs(&self, opening: &str) {
        let playing = self.playing_from.borrow().key.clone();
        let mut stopped = false;
        self.spotify_jobs.borrow_mut().retain(|key, job| {
            let keep = *key == playing || *key == opening;
            if !keep {
                job.cancel.store(true, Ordering::SeqCst);
                stopped = true;
            }
            keep
        });
        if stopped {
            spotify::save_matches();
        }
        let mut autoplay = self.spotify_autoplay.borrow_mut();
        if autoplay.as_ref().is_some_and(|from| from.key != opening) {
            *autoplay = None;
        }
    }

    /// Opens a Spotify page: your library's grid, a playlist or Liked
    /// Songs. Songs matched before play at once; the rest are matched now.
    fn open_spotify(self: &Rc<Self>, generation: u64, route: &Route, id: String) {
        let Some(asked) = self.show_kept(generation, route) else { return };
        let (http, cookie) = (self.http.clone(), self.settings.borrow().spotify_cookie.clone());
        self.api.run(move || {
            let downloaded = || offline::lists::here(&id).filter(|_| !asked.behind).map(|page| (page, Vec::new()));
            let result = spotify::page(&http, &cookie, &id).or_else(|error| downloaded().ok_or(error));
            on_ui(move |app| app.page_came(asked, result));
        });
    }

    /// A Spotify page is on screen: plays it if its card's play button
    /// opened it, and matches the songs not matched yet.
    fn spotify_shown(self: &Rc<Self>, generation: u64, id: String, tracks: Vec<spotify::Track>) {
        if self.page.borrow().generation != generation {
            return;
        }
        // A card's play button: play what is matched already.
        if self.spotify_waiting(&id) && !self.page_songs().is_empty() {
            self.spotify_autoplay.borrow_mut().take();
            self.play_page(false);
        }
        self.match_spotify(id, tracks);
    }

    /// Whether the card of the Spotify playlist `key` was asked to play.
    fn spotify_waiting(&self, key: &str) -> bool {
        self.spotify_autoplay.borrow().as_ref().is_some_and(|from| from.key == key)
    }

    /// A Spotify playlist's card's play button: its songs matched before
    /// play at once, in order up to the first not matched yet, and the
    /// rest join as they are matched. With none matched yet, it starts
    /// with the first found.
    fn play_spotify_card(self: &Rc<Self>, id: String, from: PlayingFrom) {
        let (http, cookie) = (self.http.clone(), self.settings.borrow().spotify_cookie.clone());
        self.api.run(move || {
            let result = spotify::page(&http, &cookie, &id);
            on_ui(move |app| match result {
                Ok((_, tracks)) => {
                    let ready: Vec<Item> = tracks
                        .iter()
                        .map(|t| spotify::known(t).map(|found| found.map(|f| spotify::song_item(t, Some(&f)))))
                        .take_while(Option::is_some)
                        .flatten()
                        .flatten()
                        .collect();
                    if ready.is_empty() {
                        *app.spotify_autoplay.borrow_mut() = Some(from);
                    } else {
                        app.set_queue_from(ready, 0, from);
                    }
                    app.match_spotify(id, tracks);
                }
                Err(message) => {
                    app.set_starting("");
                    app.toast_problem(message);
                }
            });
        });
    }

    /// Matches a playlist's songs that are not matched yet, four at a time,
    /// in the playlist's order. Each answer goes to `spotify_matched`.
    fn match_spotify(self: &Rc<Self>, key: String, tracks: Vec<spotify::Track>) {
        // Already matching it, as it plays: that carries on.
        if tracks.is_empty() || self.spotify_jobs.borrow().contains_key(&key) {
            return;
        }
        let results: Vec<Option<Option<Item>>> = tracks
            .iter()
            .map(|t| spotify::known(t).map(|found| found.map(|f| spotify::song_item(t, Some(&f)))))
            .collect();
        let pending: std::collections::VecDeque<(usize, spotify::Track)> = tracks
            .into_iter()
            .enumerate()
            .filter(|(i, _)| results[*i].is_none())
            .collect();
        if pending.is_empty() {
            return;
        }
        let cursor = results.iter().take_while(|r| r.is_some()).count();
        let cancel = Arc::new(AtomicBool::new(false));
        self.spotify_jobs.borrow_mut().insert(
            key.clone(),
            SpotifyJob {
                cancel: cancel.clone(),
                results,
                cursor,
            },
        );
        let left = Arc::new(AtomicUsize::new(pending.len()));
        let queue = Arc::new(std::sync::Mutex::new(pending));
        for n in 0..4 {
            let (client, queue, cancel, left, key) =
                (self.client.clone(), queue.clone(), cancel.clone(), left.clone(), key.clone());
            let _ = std::thread::Builder::new()
                .name(format!("spotify{n}"))
                .spawn(move || loop {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    let Some((index, track)) = next else { return };
                    let found = spotify::find(&client, &track);
                    let matched = found.map(|f| spotify::song_item(&track, Some(&f)));
                    let last = left.fetch_sub(1, Ordering::SeqCst) == 1;
                    if last {
                        spotify::save_matches();
                    }
                    let key = key.clone();
                    on_ui(move |app| ui_timing::time("spotify match", || app.spotify_matched(&key, index, matched, last)));
                });
        }
    }

    /// One song's answer: its row becomes playable, and when the queue
    /// plays from this playlist, it joins the queue in the playlist's order.
    fn spotify_matched(self: &Rc<Self>, key: &str, index: usize, matched: Option<Item>, last: bool) {
        let open = self.page_key() == key;
        if let (true, Some(item)) = (open, &matched) {
            self.place_matched(index, item.clone());
        }
        let (ready, unmatched) = {
            let mut jobs = self.spotify_jobs.borrow_mut();
            let Some(job) = jobs.get_mut(key) else { return };
            if let Some(slot) = job.results.get_mut(index) {
                *slot = Some(matched.clone());
            }
            let mut ready = Vec::new();
            while let Some(Some(answer)) = job.results.get(job.cursor) {
                if let Some(item) = answer {
                    ready.push(item.clone());
                }
                job.cursor += 1;
            }
            let unmatched = job.results.iter().filter(|r| matches!(r, Some(None))).count();
            if last {
                jobs.remove(key);
            }
            (ready, unmatched)
        };
        if self.playing_from.borrow().key == key && !ready.is_empty() {
            let mut waiting = self.spotify_to_queue.borrow_mut();
            if waiting.0 != key {
                *waiting = (key.to_string(), Vec::new());
            }
            waiting.1.extend(ready.iter().cloned());
            drop(waiting);
            self.flush_spotify_soon();
        }
        if open && matched.is_some() && self.spotify_waiting(key) {
            self.spotify_autoplay.borrow_mut().take();
            self.play_page(false);
        } else if !ready.is_empty()
            && self.playing_from.borrow().key != key
            && self.spotify_waiting(key)
        {
            // Played from its card, not open: the first songs found start it.
            let from = self.spotify_autoplay.borrow_mut().take().unwrap_or_default();
            self.set_queue_from(ready, 0, from);
        }
        if last && open && unmatched > 0 {
            self.toast(match unmatched {
                1 => "1 song here isn't on YouTube Music".to_string(),
                n => format!("{n} songs here aren't on YouTube Music"),
            });
        }
    }

    /// Arms the one flush of late matches' playlist-sized work. Rows are
    /// placed as each match arrives; the queue, Up Next, the saved session
    /// and the chips all grow with the playlist, so they are done once for
    /// all the matches of the last half second, not once per match.
    fn flush_spotify_soon(self: &Rc<Self>) {
        if self.spotify_flush_due.replace(true) {
            return;
        }
        let app = self.clone();
        slint::Timer::single_shot(Duration::from_millis(500), move || {
            app.spotify_flush_due.set(false);
            ui_timing::time("spotify flush", || app.flush_spotify_matches());
        });
    }

    fn flush_spotify_matches(self: &Rc<Self>) {
        let (key, ready) = std::mem::take(&mut *self.spotify_to_queue.borrow_mut());
        // Another device's queue may be the one shown: they go in our own.
        let aside = !ready.is_empty() && self.with_own_aside(|own| own.add_matched(&key, ready.clone()));
        if !ready.is_empty() && !aside && self.playing_from.borrow().key == key {
            ui_timing::time("flush queue", || {
                if self.player.borrow().queue.has_order() {
                    self.shuffle_in(ready);
                } else {
                    self.extend_queue(ready, false);
                }
            });
        }
        let dirty = std::mem::take(&mut *self.spotify_rows_dirty.borrow_mut());
        if !dirty.is_empty() {
            ui_timing::time("flush chips", || self.show_mix_rows_of(&dirty));
        }
    }

    /// Songs found after a shuffled Spotify playlist started: each goes
    /// somewhere random among the songs still to play, as if it had been
    /// there when shuffle dealt them, and at the end of the playlist's own
    /// order, so turning shuffle off puts it where it belongs.
    fn shuffle_in(self: &Rc<Self>, items: Vec<Item>) {
        self.player.borrow_mut().queue.shuffle_in(items.into_iter().filter(|i| i.video_id.is_some()), same_item, random_below);
        self.rebuild_queue_model();
        self.prefetch_next();
    }

    /// Puts a matched song in its row on the open page, and turns on Play
    /// and Shuffle once there is something to play.
    fn place_matched(self: &Rc<Self>, index: usize, item: Item) {
        let (generation, rows, row) = {
            let page = self.page.borrow();
            let Some(Place::Row(row)) = page.places.get(index) else { return };
            (page.generation, page.rows.clone(), *row)
        };
        let Some(mut data) = rows.row_data(row) else { return };
        data.item = self.list_data(&item, index, Target::Page { generation, id: index });
        rows.set_row_data(row, data);
        if let Some(slot) = self.page.borrow_mut().items.get_mut(index) {
            *slot = item;
        }
        self.spotify_rows_dirty.borrow_mut().insert(index);
        self.flush_spotify_soon();
        if !self.ui.get_page_playable() {
            self.ui.set_page_playable(true);
            let mut header = self.ui.get_header();
            header.can_play = true;
            header.can_shuffle = true;
            self.ui.set_header(header);
        }
    }

    /// Copies a Spotify playlist into YouTube Music in the background,
    /// saying how far it has got as it goes. See `spotify::copy`.
    pub(crate) fn copy_spotify(self: &Rc<Self>, id: String, title: String) {
        if !self.client.signed_in() {
            self.toast("Sign in to YouTube Music to copy playlists to it.");
            return;
        }
        if !self.spotify_copying.borrow_mut().insert(id.clone()) {
            self.toast(format!("Already copying {title}"));
            return;
        }
        self.toast(format!("Copying {title} to YouTube Music…"));
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("spotify-copy".into()).spawn(move || {
            // A toast every couple of seconds at most, not one per song.
            let last = std::sync::Mutex::new(Instant::now());
            let report = |stage: spotify::Stage| {
                let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
                if last.elapsed() < Duration::from_secs(2) {
                    return;
                }
                *last = Instant::now();
                let text = match stage {
                    spotify::Stage::Finding(n, of) => format!("Finding {title} on YouTube Music: {n} of {of}"),
                    spotify::Stage::Adding(n, of) => format!("Adding {title} to YouTube Music: {n} of {of}"),
                };
                on_ui(move |app| app.toast(text));
            };
            let result = spotify::copy(&client, &http, &cookie, &id, report);
            on_ui(move |app| {
                app.spotify_copying.borrow_mut().remove(&id);
                match result {
                    Ok(done) => {
                        let mut text = if done.updated {
                            format!("Updated the YouTube Music copy of {title}")
                        } else {
                            format!("Copied {title} to YouTube Music: {} songs", done.songs)
                        };
                        match done.missing {
                            0 => {}
                            1 => text.push_str(". 1 song isn't on YouTube Music"),
                            n => text.push_str(&format!(". {n} songs aren't on YouTube Music")),
                        }
                        let playlist = format!("VL{}", done.playlist);
                        app.toast_with(text, "Open", move |app| app.open_browse(&playlist));
                    }
                    Err(message) => app.toast_problem(format!("Could not copy {title}: {message}")),
                }
            });
        });
    }

    // ----------------------------------------------------------------- sync

    /// Syncs every pair a minute after Tonearm starts, then every 15
    /// minutes while it is open, and any pair whose playlists change, on
    /// either service, within about a minute. Quietly: a message only when
    /// a sync changed something or needs the user.
    fn schedule_syncs(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        slint::Timer::single_shot(SYNC_FIRST, move || {
            let Some(app) = weak.upgrade() else { return };
            app.sync_all();
            let weak = Rc::downgrade(&app);
            app.sync_timer.start(TimerMode::Repeated, SYNC_EVERY, move || {
                if let Some(app) = weak.upgrade() {
                    app.sync_all();
                }
            });
            let weak = Rc::downgrade(&app);
            app.check_timer.start(TimerMode::Repeated, SYNC_CHECK, move || {
                if let Some(app) = weak.upgrade() {
                    app.sync_changed();
                }
            });
        });
    }

    /// The new Tonearm Mixes each day, from the tray too: every 15 minutes
    /// a look at the date, and on a new day the mixes are made (or fetched,
    /// if another computer made them first) and sent to the account, so a
    /// phone has them in the morning. Home, hidden in the tray, is redrawn
    /// with them; Home in view keeps its place and shows them next time.
    fn schedule_dj(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.dj_timer.start(TimerMode::Repeated, DJ_CHECK, move || {
            let Some(app) = weak.upgrade() else { return };
            app.show_season();
            if !tonearm_core::dj::is_new_day() {
                return;
            }
            let client = app.client.clone();
            app.api.run(move || {
                // Today's, or making them in the background: made once the
                // day is today's.
                let made = !tonearm_core::dj::mixes(&client).is_empty() && !tonearm_core::dj::is_new_day();
                on_ui(move |app| {
                    let home = matches!(app.history.borrow().last(), Some(Route::Home));
                    if made {
                        HOME_PAGES.with(|pages| pages.borrow_mut().remove(""));
                    }
                    if made && home && !app.ui.window().is_visible() {
                        app.open(Route::Home, false);
                    }
                });
            });
        });
    }

    fn can_sync(&self) -> bool {
        self.client.signed_in() && !self.settings.borrow().spotify_cookie.is_empty()
    }

    fn sync_all(self: &Rc<Self>) {
        let keys: Vec<String> = syncing::pairs().into_iter().map(|p| p.spotify).collect();
        self.sync_keys(keys);
    }

    /// Looks for pairs whose playlists changed since they synced, and syncs
    /// those. The look is cheap: one small request a side.
    fn sync_changed(self: &Rc<Self>) {
        if syncing::pairs().is_empty() || !self.can_sync() || self.syncing.get() {
            return;
        }
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync-check".into()).spawn(move || {
            let keys = syncing::changed(&client, &http, &cookie);
            if !keys.is_empty() {
                on_ui(move |app| app.sync_keys(keys));
            }
        });
    }

    /// Syncs the pair a playlist belongs to a moment after it was changed
    /// in Tonearm, so a few quick changes go in one sync. `id` is either
    /// side's id.
    pub(crate) fn sync_soon(self: &Rc<Self>, id: &str) {
        let Some(pair) = syncing::pair_of(id) else { return };
        if !self.can_sync() {
            return;
        }
        self.sync_waiting.borrow_mut().insert(pair.spotify);
        let weak = Rc::downgrade(self);
        self.soon_timer.start(TimerMode::SingleShot, SYNC_SOON, move || {
            if let Some(app) = weak.upgrade() {
                let keys: Vec<String> = app.sync_waiting.borrow_mut().drain().collect();
                app.sync_keys(keys);
            }
        });
    }

    /// Syncs these pairs in turn, in the background. While a sync is under
    /// way they wait, and go once it is done.
    fn sync_keys(self: &Rc<Self>, keys: Vec<String>) {
        if keys.is_empty() || !self.can_sync() {
            return;
        }
        if self.syncing.replace(true) {
            self.sync_waiting.borrow_mut().extend(keys);
            return;
        }
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            for key in keys {
                let running = key.clone();
                on_ui(move |app| app.sync_started(running));
                let result = syncing::run(&client, &http, &cookie, &key);
                on_ui(move |app| app.synced(&key, result, true));
            }
            on_ui(|app| app.sync_done());
        });
    }

    /// A sync finished: any pairs that changed meanwhile go next, and the
    /// Syncs page, if open, shows the news.
    /// A pair started syncing: its line on the Syncs page speeds up.
    fn sync_started(self: &Rc<Self>, key: String) {
        *self.sync_running.borrow_mut() = Some(key);
        self.refresh_syncs_page();
    }

    fn sync_done(self: &Rc<Self>) {
        self.syncing.set(false);
        self.sync_running.borrow_mut().take();
        let waiting: Vec<String> = self.sync_waiting.borrow_mut().drain().collect();
        self.refresh_syncs_page();
        self.sync_keys(waiting);
    }

    /// Redraws the Syncs page's rows, when it is open.
    fn refresh_syncs_page(self: &Rc<Self>) {
        let open = matches!(self.history.borrow().last(), Some(Route::Browse { id, .. }) if id == syncing::ALL);
        if open {
            self.show_syncs();
        }
    }

    /// Fills the Syncs page: each pair as its source, a line, and its
    /// destination, with the covers loading as they come.
    fn show_syncs(self: &Rc<Self>) {
        let generation = self.sync_generation.get() + 1;
        self.sync_generation.set(generation);
        let running = self.sync_running.borrow().clone();
        let rows: Vec<SyncRowData> = syncing::pairs()
            .iter()
            .enumerate()
            .map(|(index, pair)| {
                let (from, to) = pair.sides();
                let from_art = self.thumb(&from.thumb, 240, Target::SyncRow { generation, index, side: 0 });
                let to_art = self.thumb(&to.thumb, 240, Target::SyncRow { generation, index, side: 1 });
                let busy = running.as_deref() == Some(pair.spotify.as_str());
                SyncRowData {
                    key: pair.spotify.as_str().into(),
                    from_title: from.title.into(),
                    from_label: from.label.into(),
                    from_service: from.service,
                    from_has_art: from_art.is_some(),
                    from_art: from_art.unwrap_or_default(),
                    to_title: to.title.into(),
                    to_label: to.label.into(),
                    to_service: to.service,
                    to_has_art: to_art.is_some(),
                    to_art: to_art.unwrap_or_default(),
                    when: if busy { "Syncing".into() } else { syncing::when(pair.last).into() },
                    busy,
                    held: pair.held_count() as i32,
                    missing: (pair.not_on_youtube.len() + pair.not_on_spotify.len()) as i32,
                    can_undo: !pair.log.is_empty(),
                }
            })
            .collect();
        self.sync_rows.set_vec(rows);
    }

    /// A side of a pair clicked on the Syncs page: opens that playlist.
    fn sync_open(self: &Rc<Self>, key: &str, side: i32) {
        let Some(pair) = syncing::pair_of(key) else { return };
        let (from, to) = pair.sides();
        let id = if side == 0 { from.browse_id } else { to.browse_id };
        self.open_browse(&id);
    }

    /// One of a pair's buttons on the Syncs page.
    fn sync_act(self: &Rc<Self>, key: String, action: i32) {
        match action {
            0 => self.sync_pair(key, false),
            1 => self.undo_sync(key),
            2 => self.open_browse(&format!("{}{key}", syncing::REVIEW)),
            3 => self.open_browse(&format!("{}{key}", syncing::MISSING)),
            _ => {
                let name = syncing::pair_of(&key).map(|p| p.name).unwrap_or_default();
                syncing::unpair(&key);
                self.toast(format!("Stopped syncing {name}. Both playlists stay as they are."));
                self.refresh_syncs_page();
            }
        }
    }

    /// Syncs one pair, by its Spotify browse id. Not `quiet`, it says so
    /// even when nothing changed.
    fn sync_pair(self: &Rc<Self>, key: String, quiet: bool) {
        if !self.can_sync() {
            self.toast("Sync needs YouTube Music signed in and your Spotify cookie in Settings.");
            return;
        }
        if self.syncing.replace(true) {
            self.toast("A sync is already under way");
            return;
        }
        let name = syncing::pair_of(&key).map(|p| p.name).unwrap_or_default();
        if !quiet {
            self.toast(format!("Syncing {name}…"));
        }
        self.sync_started(key.clone());
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            let result = syncing::run(&client, &http, &cookie, &key);
            on_ui(move |app| {
                app.sync_done();
                app.synced(&key, result, quiet);
            });
        });
    }

    /// Says what a sync did: what changed, with Undo, and any removals it
    /// held back, with Review.
    fn synced(self: &Rc<Self>, key: &str, result: Result<syncing::Report, String>, quiet: bool) {
        let report = match result {
            Ok(report) => report,
            Err(message) => {
                if !quiet {
                    self.toast_problem(format!("Could not sync: {message}"));
                } else {
                    eprintln!("sync {key}: {message}");
                }
                return;
            }
        };
        let name = &report.name;
        if report.newly_held {
            let review = format!("{}{key}", syncing::REVIEW);
            let text = format!("Sync wants to remove {} songs in {name}. Nothing was removed yet.", report.held);
            self.toast_with(text, "Review", move |app| app.open_browse(&review));
            return;
        }
        let c = &report.change;
        let songs = |n: usize| if n == 1 { "1 song".to_string() } else { format!("{n} songs") };
        let mut parts = Vec::new();
        if !c.to_youtube.is_empty() {
            parts.push(format!("added {} to YouTube Music", songs(c.to_youtube.len())));
        }
        if !c.to_spotify.is_empty() {
            parts.push(format!("added {} to Spotify", songs(c.to_spotify.len())));
        }
        if !c.from_youtube.is_empty() {
            parts.push(format!("removed {} from YouTube Music", songs(c.from_youtube.len())));
        }
        if !c.from_spotify.is_empty() {
            parts.push(format!("removed {} from Spotify", songs(c.from_spotify.len())));
        }
        // The first sync says what could not go across, which the menu
        // lists from then on.
        let missing = match report.missing {
            0 => String::new(),
            1 => ". 1 song is only on one side".to_string(),
            n => format!(". {n} songs are only on one side"),
        };
        if parts.is_empty() {
            if report.first {
                self.toast(format!("{name} now syncs. Both sides already match{missing}"));
            } else if !quiet {
                self.toast(format!("{name} is in sync"));
            }
            return;
        }
        let text = if report.first {
            format!("{name} now syncs: {}{missing}", parts.join(", "))
        } else {
            format!("Synced {name}: {}", parts.join(", "))
        };
        let key = key.to_string();
        self.toast_with(text, "Undo", move |app| app.undo_sync(key.clone()));
    }

    /// Pairs a playlist with the other service, then syncs it the first
    /// time, which only adds.
    fn start_sync(self: &Rc<Self>, id: String, title: String) {
        if !self.can_sync() {
            self.toast("Sync needs YouTube Music signed in and your Spotify cookie in Settings.");
            return;
        }
        if self.syncing.get() {
            self.toast("A sync is already under way. Try again when it's done.");
            return;
        }
        let other = if spotify::is_playlist(&id) { "YouTube Music" } else { "Spotify" };
        self.toast(format!("Setting up sync of {title} to {other}…"));
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            let paired = if spotify::is_playlist(&id) {
                syncing::pair_spotify(&client, &id, &title)
            } else {
                syncing::pair_youtube(&http, &cookie, &id, &title)
            };
            on_ui(move |app| match paired {
                Ok(pair) => app.sync_pair(pair.spotify, false),
                Err(message) => app.toast_problem(format!("Could not set up sync for {title}: {message}")),
            });
        });
    }

    fn undo_sync(self: &Rc<Self>, key: String) {
        if self.syncing.replace(true) {
            self.toast("A sync is under way. Try again when it's done.");
            return;
        }
        self.toast("Undoing the last sync…");
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            let result = syncing::undo(&client, &http, &cookie, &key);
            on_ui(move |app| {
                app.sync_done();
                match result {
                    Ok(n) => app.toast_icon(crate::ToastIcon::Undone, format!("Undid the last sync: {n} changes put back")),
                    Err(message) => app.toast_problem(format!("Could not undo the sync: {message}")),
                }
            });
        });
    }

    /// Makes the removals sync held back, or keeps the songs, then leaves
    /// the review page.
    fn settle_held(self: &Rc<Self>, key: String, remove: bool) {
        if !remove {
            syncing::keep_held(&key);
            self.toast("Kept those songs. Sync won't ask about them again.");
            self.back();
            return;
        }
        if self.syncing.replace(true) {
            self.toast("A sync is under way. Try again when it's done.");
            return;
        }
        let (client, http) = (self.client.clone(), self.http.clone());
        let cookie = self.settings.borrow().spotify_cookie.clone();
        let _ = std::thread::Builder::new().name("sync".into()).spawn(move || {
            let result = syncing::remove_held(&client, &http, &cookie, &key);
            on_ui(move |app| {
                app.sync_done();
                match result {
                    Ok(n) => {
                        app.toast_with(format!("Removed {n} songs"), "Undo", move |app| app.undo_sync(key.clone()));
                        app.back();
                    }
                    Err(message) => app.toast_problem(format!("Could not remove them: {message}")),
                }
            });
        });
    }

    fn show(self: &Rc<Self>, generation: u64, result: Result<Page, String>) {
        if self.page.borrow().generation != generation {
            return;
        }
        self.ui.set_loading(false);
        if self.ui.get_page_title_bones() {
            self.ui.set_page_title("".into());
            self.ui.set_page_title_bones(false);
        }
        self.page.borrow_mut().loading_more = false;
        match result {
            Ok(mut page) => {
                let (query, first) = {
                    let state = self.page.borrow();
                    (state.query.clone(), state.items.is_empty())
                };
                if let Some(query) = query {
                    // As the phone's: a song from your history goes on top
                    // of All only (on Videos, say, it would be the song
                    // where the videos are wanted). All is then grouped,
                    // and every list puts the main version of a song first.
                    let all = self.ui.get_search_tab() == 0;
                    self.tailor_results(&query, &mut page, first && all);
                    if first && all {
                        search_results::group(&mut page, &query);
                    } else if first {
                        search_results::tidy_tab(&mut page, &query);
                    }
                }
                // Only the first page of a detail page has the header.
                if first {
                    match page.header.take() {
                        Some(header) => {
                            self.freshen_kept(&header);
                            // The first songs help find the page's moving picture.
                            let songs = page
                                .shelves
                                .iter()
                                .flat_map(|s| &s.items)
                                .filter(|i| i.video_id.is_some())
                                .map(|i| (i.title.clone(), i.album.as_ref().map(|(name, _)| name.clone()).unwrap_or_default()))
                                .take(5)
                                .collect();
                            self.show_header(generation, header, songs);
                            // Voting on a collaborative playlist: the list
                            // keeps a votes column, titled, on every row.
                            if page.shelves.iter().flat_map(|s| &s.items).any(|i| i.vote.is_some()) {
                                let mut data = self.ui.get_header();
                                data.voting = true;
                                self.ui.set_header(data);
                            }
                        }
                        None => {
                            self.ui.set_header(PageHeader::default());
                        }
                    }
                }
                self.people_column(&page);
                let detail = self.page.borrow().header.is_some();
                // A playlist with no songs still says there is more, which
                // then fails: there is nothing more. Without it, the page is
                // whole, and an empty one of the user's own offers songs.
                let playlist = self.page.borrow().header.as_ref().is_some_and(|h| h.kind == PageKind::Playlist);
                if first && playlist && page.shelves.iter().all(|s| s.items.is_empty()) {
                    page.continuation = None;
                }
                if !page.title.is_empty() && !detail {
                    self.ui.set_page_title(page.title.as_str().into());
                    self.ui.set_page_subtitle(page.subtitle.as_str().into());
                }
                // The Syncs page draws its own rows, so has no shelves.
                let syncs = self.ui.get_nav() == 6;
                if page.shelves.iter().all(|s| s.items.is_empty()) && first && !detail && !syncs {
                    match self.page.borrow().query.clone() {
                        Some(query) => {
                            // No heading over nothing: the message has the page.
                            page.shelves.clear();
                            self.ui.set_page_empty(format!("No results for \u{201c}{query}\u{201d}").into());
                        }
                        None if page.shelves.is_empty() => self.toast("Nothing here yet"),
                        None => {}
                    }
                }
                self.append(page);
            }
            Err(message) => {
                // An empty page keeps no hero, or what stood in for it would
                // stay.
                // One whose header came, an empty playlist's, keeps it: the
                // failure was only at more of it.
                let nothing = {
                    let page = self.page.borrow();
                    page.items.is_empty() && page.header.is_none()
                };
                if !nothing {
                    self.toast_problem(message);
                    return;
                }
                self.ui.set_header(PageHeader::default());
                // Home keeps its top; the chips held up go.
                {
                    let mut page = self.page.borrow_mut();
                    page.chips.clear();
                    let top = page.rows.row_data(0).filter(|r| r.kind == home_top::TOP);
                    page.rows.set_vec(top.into_iter().collect::<Vec<_>>());
                }
                self.tally_rows();
                if message != tonearm_core::upcoming::GONE {
                    return self.show_cannot_load(&message);
                }
                let why = tonearm_core::youtube_account::why_empty(&self.client);
                let id = match self.history.borrow().last() {
                    Some(Route::Browse { id, .. }) => Some(id.clone()),
                    _ => None,
                };
                // Forgotten, so Home stops offering it.
                if let Some(id) = id.filter(|_| why.is_none()) {
                    self.forget_page(&id);
                }
                self.show_cannot_load(why.unwrap_or(&message));
            }
        }
    }

    /// Puts a detail page's hero on screen and starts loading its art.
    /// `songs` are the page's first, each with its album where known.
    fn show_header(self: &Rc<Self>, generation: u64, header: Header, songs: Vec<(String, String)>) {
        // An album's moving cover or an artist's moving picture, when
        // Settings let pages move.
        let moves = self.ui.get_moving_pages();
        if moves {
            let title = header.title.clone();
            if matches!(header.kind, PageKind::Album | PageKind::Single) {
                let artist = header.byline.clone();
                self.load_page_motion(generation, animated_art::WIDTH, move |http| {
                    let first_song = songs.first().map_or("", |(title, _)| title);
                    animated_art::fetch(http, &title, first_song, &artist)
                });
            } else if header.kind == PageKind::Artist && header.banner {
                let id = match self.history.borrow().last() {
                    Some(Route::Browse { id, .. }) => id.clone(),
                    _ => String::new(),
                };
                let width = self.ui.window().size().width.clamp(animated_art::WIDTH, animated_art::MAX_WIDE) & !1;
                self.load_page_motion(generation, width, move |http| {
                    animated_art::fetch_artist(http, &id, &title, &songs, true)
                });
            }
        }
        let mut data = detail::header_data(&header, self.client.signed_in());
        if let Some(Route::Browse { id, .. }) = self.history.borrow().last() {
            data.service = service_of(Some(id), header.kind == PageKind::Playlist);
            data.slim = id.starts_with(liked_by::PREFIX);
        }
        if header.kind == PageKind::Artist && !header.banner {
            data.round = true;
        }
        // A collaborative playlist's members stand in for its owner.
        if !header.members.is_empty() {
            data.collaborative = true;
            data.members = self.header_members(generation, &header.members);
        } else if !header.listeners.is_empty() {
            // A Blend's or Taste match's listeners, beside its owner.
            data.listeners = self.header_listeners(generation, &header.listeners);
        }
        self.show_mix_header(&mut data, header.kind == PageKind::Playlist);
        // A Tonearm mix: its strips, moving as moving covers are allowed,
        // and its line above the title in the label's place.
        if let Some(dj) = &header.dj {
            let strips: Vec<Image> = dj
                .strips
                .iter()
                .filter_map(|s| Image::load_from_path(std::path::Path::new(s.trim_start_matches("file:"))).ok())
                .collect();
            if strips.len() == 3 {
                data.dj = true;
                data.dj_strips = ModelRc::new(VecModel::from(strips));
                data.dj_number = dj.number.as_str().into();
                data.dj_moving = moves;
                let hex = u32::from_str_radix(dj.deep.trim_start_matches('#'), 16).unwrap_or(0x1c1c21);
                data.dj_deep = slint::Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
            }
            data.label = dj.eyebrow.as_str().into();
        }
        // One with no picture to take a colour from has the plain page's own.
        if header.thumb.is_empty() {
            self.ui.set_page_tint(slint::Color::from_rgb_u8(0x2b, 0x24, 0x40));
        }
        let art = if header.banner {
            self.wide_thumb(&header.thumb, 1280, Target::Hero { generation })
        } else {
            self.thumb(&header.thumb, 440, Target::Hero { generation })
        };
        let release_at = header.release_at;
        if let Some(at) = release_at {
            fill_countdown(&mut data, at);
        }
        self.ui.set_header(data);
        // The user's own playlist: lists offer Edit playlist for it after.
        if let Some(id) = header.playlist_id.as_deref().filter(|id| header.editable && !id.starts_with(spotify::PREFIX)) {
            menu::remember_own(&format!("VL{}", id.trim_start_matches("VL")));
        }
        // Its songs can be dragged into Edit order, as its menu offers.
        self.ui.set_ro_can_lift(header.editable && header.playlist_id.as_deref().is_some_and(|id| id != "LM"));
        self.page.borrow_mut().header = Some(header);
        self.tick_countdown(release_at);
        if let Some(image) = art {
            self.set_hero_art(image);
        }
    }

    /// Ticks an upcoming release's countdown in the hero every second, while
    /// its page is the one up.
    fn tick_countdown(self: &Rc<Self>, release_at: Option<i64>) {
        let Some(at) = release_at else {
            self.countdown_timer.stop();
            return;
        };
        let weak = Rc::downgrade(self);
        self.countdown_timer.start(TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
            let Some(app) = weak.upgrade() else { return };
            if app.page.borrow().header.as_ref().and_then(|h| h.release_at) != Some(at) {
                app.countdown_timer.stop();
                return;
            }
            let mut data = app.ui.get_header();
            fill_countdown(&mut data, at);
            app.ui.set_header(data);
        });
    }

    /// Shows whether pages move the picture at their top, and stills the one
    /// playing when they no longer do.
    fn show_moving_pages(&self, on: bool) {
        self.ui.set_moving_pages(on);
        if !on {
            self.page_motion.borrow_mut().take();
            self.ui.set_page_motion_on(false);
        }
    }

    /// Plays the clip `find` gets over the hero's art, `width` pixels wide,
    /// while that page is up. Leaving the page stops it.
    fn load_page_motion(
        self: &Rc<Self>,
        generation: u64,
        width: u32,
        find: impl FnOnce(&ureq::Agent) -> Result<Option<std::path::PathBuf>, String> + Send + 'static,
    ) {
        let http = self.http.clone();
        self.api.run(move || {
            let path = find(&http).unwrap_or_else(|message| {
                eprintln!("page motion: {message}");
                None
            });
            let Some(path) = path else { return };
            on_ui(move |app| {
                if app.page.borrow().generation != generation {
                    return;
                }
                let clip = canvas::Clip::play_at(
                    path,
                    width,
                    // A cover is square already; a banner is wide.
                    true,
                    Duration::ZERO,
                    move |pixels, _blur| {
                        on_ui(move |app| {
                            if app.page.borrow().generation == generation && app.page_motion.borrow().is_some() {
                                app.ui.set_page_motion(Image::from_rgba8(pixels));
                                app.ui.set_page_motion_on(true);
                            }
                        })
                    },
                    move |message| {
                        eprintln!("page motion: {message}");
                        on_ui(move |app| {
                            if app.page.borrow().generation == generation {
                                app.page_motion.borrow_mut().take();
                                app.ui.set_page_motion_on(false);
                            }
                        });
                    },
                );
                *app.page_motion.borrow_mut() = Some(clip);
            });
        });
    }

    fn set_hero_art(&self, image: Image) {
        let mut data = self.ui.get_header();
        if let Some(colour) = tint_of(&image, 120.0) {
            self.ui.set_page_tint(colour);
        }
        data.art = image;
        data.has_art = true;
        self.ui.set_header(data);
    }

    /// Counts the page's rows by kind, for the list to know its whole
    /// height (`rows-total`) and the scrollbar's thumb to keep its size.
    /// Call whenever rows come or go, or a song's transition chip does.
    fn tally_rows(&self) {
        let rows = self.page.borrow().rows.clone();
        let mut t = RowTally { mixes: -1, ..RowTally::default() };
        let home_height = |row: &RowData| self.ui.global::<HomeTop>().invoke_height(row.style);
        // The list's own songs are a line each in the Compact view.
        let dense = self.ui.get_list_dense();
        // Where Popular's heading starts, for how tall it is beside an
        // artist's column.
        let aside_row = usize::try_from(self.ui.get_aside_row()).ok();
        let mut aside_top = 0.0f32;
        // Each row's place down the page, for the exact scroll
        // (`row-top`): the fixed heights above it, as `row-height` gives
        // them, and the rows above whose heights vary.
        let mut top = 0.0f32;
        for (index, row) in rows.iter().enumerate() {
            // Left out by the search in the page: not in the list at all.
            if row.hidden {
                continue;
            }
            t.rows += 1;
            if row.top != top
                || row.heroes_before != t.heroes
                || row.mixed_before != t.mixed
                || row.wrapped_cards_before != t.wrapped_cards
                || row.asides_before != t.asides
                || row.mixes_before != (t.mixes >= 0)
            {
                let mut placed = row.clone();
                placed.top = top;
                placed.heroes_before = t.heroes;
                placed.mixed_before = t.mixed;
                placed.wrapped_cards_before = t.wrapped_cards;
                placed.asides_before = t.asides;
                placed.mixes_before = t.mixes >= 0;
                rows.set_row_data(index, placed);
            }
            if Some(index) == aside_row {
                aside_top = top;
            }
            let dense_song = dense && row.kind == 1 && (row.style == 1 || row.style == 2);
            top += match row.kind {
                0 => 56.0,
                1 if dense_song => 32.0,
                1 if row.style == 1 => 48.0,
                1 => self.ui.global::<CoverRows>().get_song(),
                2 if row.style == 2 => 214.0,
                2 | 11 => 236.0,
                5 => 84.0,
                6 => 32.0,
                7 => 156.0,
                8 => 104.0,
                9 => 64.0,
                10 => self.ui.global::<SongGrids>().get_height(),
                // Library's sign in strip.
                17 => 104.0,
                // A podcast's episode.
                21 => 206.0,
                12 => 52.0,
                // The hero, wrapped cards, Tonearm Mixes and an artist's
                // column vary; counted below.
                4 | 13 | 18 | 20 => 0.0,
                // Kept for a section with nothing to show.
                19 => 0.0,
                home_top::TOP => home_height(&row),
                _ => 120.0,
            };
            match row.kind {
                0 => t.headings += 1,
                1 => {
                    if dense_song {
                        t.dense_songs += 1;
                    } else if row.style == 1 {
                        t.short_songs += 1;
                    } else {
                        t.songs += 1;
                    }
                    if row.style == 2 && !row.mix.is_empty() {
                        t.mixed += 1;
                    }
                }
                2 if row.style == 2 => t.tiles += 1,
                2 | 11 => t.cards += 1,
                21 => t.episodes += 1,
                4 => t.heroes += 1,
                5 => t.abouts += 1,
                6 => t.columns += 1,
                7 => t.tops += 1,
                8 => t.eights += 1,
                9 => t.nines += 1,
                10 => t.grids += 1,
                12 => t.chips += 1,
                13 => {
                    t.wrapped += 1;
                    t.wrapped_cards += row.cards.row_count() as i32;
                    t.wrapped_wide |= row.style == 1;
                }
                20 => {
                    t.asides += 1;
                    // Popular's height, from its heading to here.
                    self.ui.set_aside_beside(top - aside_top);
                }
                18 => t.mixes = row.style,
                19 => {}
                home_top::TOP => t.home += home_height(&row),
                _ => t.others += 1,
            }
        }
        self.ui.set_row_tally(t);
    }

    fn append(self: &Rc<Self>, new: Page) {
        let (rows, generation) = {
            let page = self.page.borrow();
            (page.rows.clone(), page.generation)
        };
        let last = rows.row_count().wrapping_sub(1);
        if rows.row_data(last).is_some_and(|r| r.kind == 3) {
            rows.remove(last);
        }
        let (kind, byline) = {
            let page = self.page.borrow();
            let header = page.header.as_ref();
            let by = |h: &Header| if h.kind == PageKind::Artist { h.title.clone() } else { h.byline.clone() };
            (header.map(|h| h.kind), header.map(by).unwrap_or_default())
        };
        // The page's first chunk: nothing on it yet but Home's top and what
        // stands in for the rest, which this takes the place of. Home that
        // filled in section by section has had its first.
        let by_section = !self.page.borrow().sections.is_empty();
        let stood_in = !by_section && bones::clear(&rows);
        let first = rows.row_count() == 0 || stood_in;
        if stood_in {
            self.arrive();
            // Popular's place is found again from its real rows.
            self.ui.set_aside_row(-1);
        }
        // A chart's numbers carry up and down marks, in a wider column.
        if first {
            self.ui.set_list_plays(false);
            self.ui.set_list_albums(false);
            let chart = new.shelves.iter().flat_map(|s| &s.items).any(|i| i.trend != Trend::None);
            self.ui.set_chart(chart);
        }
        if let Some(kind) = kind.filter(|_| first) {
            let head = head_rows(kind, new.shelves.first().is_some_and(|s| !s.carousel));
            let listed = head.len() > 1;
            rows.extend(head);
            if listed {
                let mut data = self.ui.get_header();
                data.has_list = true;
                self.ui.set_header(data);
                self.show_sort();
                self.show_list_view(tonearm_core::settings::list_compact());
            }
        }
        if first && !new.chips.is_empty() {
            // The chips held up while the page loaded give way to its own.
            match (0..rows.row_count()).find(|&r| rows.row_data(r).is_some_and(|row| row.kind == 12)) {
                Some(at) => rows.set_row_data(at, chip_row(&new.chips)),
                None => rows.push(chip_row(&new.chips)),
            }
            self.page.borrow_mut().chips = new.chips.clone();
        }
        let about = new
            .continuation
            .is_none()
            .then(|| self.page.borrow().header.as_ref().filter(|h| h.kind == PageKind::Artist).map(|h| h.about.clone()))
            .flatten()
            .filter(|a| first && !a.is_empty());
        // An artist's column beside Popular: their latest release.
        let latest = (first && kind == Some(PageKind::Artist))
            .then(|| innertube::latest_release(&new.shelves).map(|(item, year)| (item.browse_id.clone().unwrap_or_default(), year)))
            .flatten();
        let popular = (first && kind == Some(PageKind::Artist)).then(|| innertube::popular(&new.shelves).cloned()).flatten();
        if let Some(popular) = popular {
            self.find_top_songs(popular, generation);
        }
        // A page that is one row of cards, as "Show all" opens: the cards
        // wrap onto as many lines as they need instead of scrolling sideways.
        let wrap = first && new.shelves.len() == 1;
        let how = ShelfKind { kind, byline, wrap, first, searching: self.page.borrow().query.is_some() };
        let mut made = self.made();
        let at = rows.row_count();
        for shelf in new.shelves {
            self.shelf_rows(shelf, at, &how, &mut made);
        }
        let numbered = made.numbered;
        self.keep_made(at, made);
        if let Some(about) = about {
            rows.push(RowData {
                kind: 0,
                title: "About".into(),
                ..RowData::default()
            });
            rows.push(RowData {
                kind: 5,
                title: about.into(),
                ..RowData::default()
            });
        }
        if first && kind == Some(PageKind::Artist) {
            self.find_artist_links(generation);
        }
        if new.continuation.is_some() {
            rows.push(more_row(rows.iter().last(), kind, numbered));
        }
        let mut page = self.page.borrow_mut();
        page.continuation = new.continuation;
        let playable = !page.radio_on_click
            && page
                .items
                .iter()
                .zip(&page.places)
                .any(|(i, p)| i.video_id.is_some() && matches!(p, Place::Row(_)));
        // An artist page plays its top songs, or its shuffle when it has none.
        let artist_shuffle = page.header.as_ref().is_some_and(|h| h.shuffle.is_some());
        let artist = kind == Some(PageKind::Artist);
        let sorted = page.sort != (0, false);
        let finding = !page.find.is_empty();
        drop(page);
        if sorted || finding {
            // A sorted or searched list is only right once all of it is here.
            if sorted {
                self.apply_sort();
            }
            self.apply_find();
            self.load_more();
        } else if kind.is_some() && !how.searching {
            // A playlist or album doesn't wait for its end to scroll into
            // view: each next batch is fetched as soon as the one before is
            // in, as on the phone, so a fast scroll to the bottom finds the
            // songs there rather than rows still loading. The first is drawn
            // before the connection goes on to the second. A feed (Home, a
            // mood) has no header and still loads only as it is scrolled.
            let app = Rc::downgrade(self);
            let wait = std::time::Duration::from_millis(if first { 150 } else { 0 });
            slint::Timer::single_shot(wait, move || {
                if let Some(app) = app.upgrade() {
                    if app.page.borrow().generation == generation {
                        app.load_more();
                    }
                }
            });
        }
        if latest.is_some() || (first && artist) {
            self.show_artist_column(latest);
        }
        self.show_mix_rows();
        self.offer_recommended();
        self.tally_rows();
        self.ui.set_page_playable(playable);
        if kind.is_some() {
            let mut data = self.ui.get_header();
            data.can_play = playable || (artist && artist_shuffle);
            // Episodes of a podcast make no sense shuffled.
            let podcast = kind == Some(PageKind::Podcast);
            data.can_shuffle = (playable && !podcast) || artist_shuffle;
            self.ui.set_header(data.clone());
            data.has_menu = self.page_has_menu();
            self.ui.set_header(data);
            self.show_download_header();
        }
    }

    /// What the rows made next go after: the page's items and songs so far.
    fn made(&self) -> Made {
        let page = self.page.borrow();
        Made { next_id: page.items.len(), numbered: page.numbered, ..Made::default() }
    }

    /// Puts rows made for `at` on the page: past its end, or over the ones
    /// kept there for them (`home_parts`).
    fn keep_made(&self, at: usize, made: Made) {
        let mut page = self.page.borrow_mut();
        let rows = page.rows.clone();
        page.places.extend(made.places);
        page.items.extend(made.items);
        page.numbered = made.numbered;
        page.mores.extend(made.mores);
        drop(page);
        let mut made = made.rows.into_iter();
        for (row, data) in (at..rows.row_count()).zip(made.by_ref()) {
            rows.set_row_data(row, data);
        }
        rows.extend(made);
    }

    /// Makes a shelf's rows, the first of what was made going at `at`.
    fn shelf_rows(self: &Rc<Self>, shelf: Shelf, at: usize, how: &ShelfKind, made: &mut Made) {
        let &ShelfKind { kind, ref byline, wrap, first, searching, .. } = how;
        let generation = self.page.borrow().generation;
        let track_style = track_style(kind);
        // Where its heading goes: an artist's Popular has their column
        // beside it from there.
        let heading = at + made.rows.len();
        // Library's sign in cards (Connect Spotify, Sign in to YouTube
        // Music) are a short strip each, under no heading: the card
        // names the service itself.
        let sign_in = shelf.items.len() == 1
            && matches!(shelf.items[0].browse_id.as_deref(), Some(spotify::CONNECT) | Some(YTM_SIGN_IN));
        if !shelf.title.is_empty() && !sign_in {
            // A grid of songs with no "Show all", like Song mixes, gets
            // "Play all", as on the phone. Its items take the next ids.
            let play_all = matches!(shelf.layout, Layout::Grid)
                && shelf.more.is_none()
                && shelf.items.iter().any(|i| i.video_id.is_some());
            made.rows.push(RowData {
                kind: 0,
                title: shelf.title.as_str().into(),
                more: shelf.more.is_some(),
                more_id: (self.page.borrow().mores.len() + made.mores.len()) as i32,
                play_from: made.next_id as i32,
                play_count: if play_all { shelf.items.len() as i32 } else { 0 },
                ..RowData::default()
            });
            if let Some(more) = shelf.more.clone() {
                made.mores.push(more);
            }
        }
        // Tonearm DJ's card with the mixes beside it, one row.
        if shelf.layout == Layout::Mixes {
            return self.mixes_row(shelf, at, made);
        }
        // The artist's top songs are numbered like a chart.
        let style = match kind {
            Some(PageKind::Artist) if shelf.title == innertube::POPULAR => 2,
            Some(PageKind::Artist) => 0,
            // Explore's chart, listed by `chart_top_songs`.
            None if tonearm_core::explore::is_chart(&shelf) => 2,
            _ => track_style,
        };
        // Search's groups of every kind say what each row is; the headings
        // of the others do.
        let list = match searching && self.ui.get_search_tab() == 0 && search_results::is_mixed(&shelf.title) {
            true => List::Kinds,
            false => List::of(&shelf),
        };
        if shelf.carousel {
            // More of a wrapping grid with no title of its own, straight
            // after one (Library's later parts): its cards go on in the
            // same grid, rather than a new one under a half full row.
            let wide = shelf.layout == Layout::Wide;
            let carry_on = ((shelf.layout == Layout::Wrapped || wide) && shelf.title.is_empty() && !first)
                .then(|| {
                    let page = self.page.borrow();
                    let row = made.rows.last().cloned().or_else(|| page.rows.row_data(at.checked_sub(1)?))?;
                    // Videos go on only in a grid of videos, cards in one of cards.
                    if row.kind != 13 || (row.style == 1) != wide {
                        return None;
                    }
                    made.places.iter().rev().chain(page.places.iter().rev()).find_map(|p| match p {
                        Place::Card(model, _) => Some(model.clone()),
                        _ => None,
                    })
                })
                .flatten();
            let joined = carry_on.is_some();
            let ranked = tonearm_core::explore::is_ranked(&shelf);
            let cards = carry_on.unwrap_or_default();
            let start = cards.row_count();
            for (index, item) in shelf.items.into_iter().enumerate() {
                let index = start + index;
                let target = Target::Page {
                    generation,
                    id: made.next_id,
                };
                let mut data = match shelf.layout {
                    // Small art beside each song.
                    Layout::Grid => self.list_data(&item, made.next_id, target),
                    // A video's own wide frame, not a square cut of it.
                    Layout::Wide => {
                        let mut data = self.item_data(&item, made.next_id, 0, target.clone());
                        if let Some(art) = self.wide_thumb(&item.thumb, 320, target) {
                            data.art = art;
                            data.has_art = true;
                        }
                        data
                    }
                    Layout::Cards | Layout::Wrapped | Layout::Feature | Layout::Mixes => {
                        self.item_data(&item, made.next_id, 192, target)
                    }
                };
                set_line(&mut data, &item, item_line::Place::Row, list);
                cards.push(data);
                made.places.push(Place::Card(cards.clone(), index));
                made.items.push(item);
                made.next_id += 1;
            }
            // Explore's tiles and moods have no line under their names.
            let tiles = cards.row_count() > 0 && cards.iter().all(|card| card.card_line.is_empty() && card.tile < 4);
            if !joined { made.rows.push(RowData {
                kind: match shelf.layout {
                    _ if sign_in => 17,
                    Layout::Grid => 10,
                    Layout::Wide | Layout::Cards if wrap => 13,
                    Layout::Wide => 11,
                    Layout::Wrapped => 13,
                    // The phone's big cards; here, cards as any shelf's.
                    Layout::Cards | Layout::Feature | Layout::Mixes => 2,
                },
                // Wrapped videos keep their wide frames.
                style: match shelf.layout {
                    Layout::Grid => i32::from(ranked),
                    _ if tiles => 2,
                    layout => i32::from(wrap && layout == Layout::Wide),
                },
                cards: ModelRc::from(cards),
                ..RowData::default()
            }); }
        } else {
            // Videos show their frame 16:9, in search and in playlists,
            // as on the phone. In search's Videos group they are videos
            // whatever their line says; elsewhere their line or their
            // picture tells. Numbered album rows draw no art.
            let videos = searching && shelf.title == "Videos";
            for (index, item) in shelf.items.into_iter().enumerate() {
                // A podcast's episode: a row of its own, its picture 16:9.
                if item.episode {
                    let target = Target::Page { generation, id: made.next_id };
                    let mut data = self.item_data(&item, made.next_id, 0, target.clone());
                    data.has_art = false;
                    data.art = Image::default();
                    if let Some(art) = self.wide_thumb(&item.thumb, 128, target) {
                        data.art = art;
                        data.has_art = true;
                    }
                    made.places.push(Place::Row(at + made.rows.len()));
                    made.rows.push(RowData { kind: 21, item: data, ..RowData::default() });
                    made.items.push(item);
                    made.next_id += 1;
                    continue;
                }
                // YouTube Music's pick gets a card of its own, with big art.
                let top = shelf.title == search_results::TOP && index == 0;
                let wide = item.video_id.is_some()
                    && (videos || (searching && innertube::is_video(&item)) || (style != 1 && innertube::wide_art(&item)));
                // Numbered album rows draw no art, so fetch none.
                let px = if top { 128 } else if style == 1 { 0 } else { 64 };
                let target = Target::Page {
                    generation,
                    id: made.next_id,
                };
                let mut data = self.item_data(&item, made.next_id, if wide { 0 } else { px }, target.clone());
                if wide {
                    data.wide = true;
                    data.has_art = false;
                    data.art = Image::default();
                    if let Some(art) = self.wide_thumb(&item.thumb, if top { 224 } else { 80 }, target) {
                        data.art = art;
                        data.has_art = true;
                    }
                }
                let backdrop = if top && data.has_art { backdrop_of(&data.art) } else { Image::default() };
                // Songs YouTube Music counts the plays of (an album's, an
                // artist's Popular ones and all their top songs) show them
                // in a column of their own, whose heading says what they are.
                let plays_column = style >= 1;
                // An artist's own top songs needn't name them.
                let own = style == 2 && kind == Some(PageKind::Artist) && detail::only_by(&item, byline);
                let mut place = if own { item_line::Place::TopSong } else { item_line::Place::Row };
                if let Some(plays) = item.plays().filter(|_| plays_column) {
                    place = if own { item_line::Place::TopSongBesidePlays } else { item_line::Place::RowBesidePlays };
                    data.plays = plays.trim_end_matches(" plays").into();
                    self.ui.set_list_plays(true);
                }
                set_line(&mut data, &item, place, list);
                if style >= 2 && !data.album.is_empty() {
                    self.ui.set_list_albums(true);
                }
                // On an album every track is by the album's artist.
                // Saying so on each row is noise, so only other artists show.
                if style == 1 && detail::only_by(&item, byline) {
                    data.subtitle = "".into();
                }
                let number = match style {
                    0 => 0,
                    _ if kind == Some(PageKind::Artist) => index + 1,
                    _ => {
                        made.numbered += 1;
                        made.numbered
                    }
                };
                made.places.push(Place::Row(at + made.rows.len()));
                made.rows.push(RowData {
                    kind: if top { 7 } else { 1 },
                    item: data,
                    style,
                    number: number as i32,
                    backdrop,
                    ..RowData::default()
                });
                made.items.push(item);
                made.next_id += 1;
            }
            // The artist's column stands beside their Popular songs, and
            // under them on a narrow page, in this row.
            if kind == Some(PageKind::Artist) && style == 2 && heading < at + made.rows.len() {
                self.ui.set_aside_row(heading as i32);
                self.ui.set_aside_rows((at + made.rows.len() - heading) as i32);
                made.rows.push(RowData { kind: 20, ..RowData::default() });
            }
        }
    }

    fn load_more(self: &Rc<Self>) {
        let (generation, token, search) = {
            let mut page = self.page.borrow_mut();
            if page.loading_more {
                return;
            }
            let Some(token) = page.continuation.take() else {
                return;
            };
            page.loading_more = true;
            (page.generation, token, page.query.is_some())
        };
        let client = self.client.clone();
        self.api.run(move || {
            let result = if search {
                client.search_more(&token)
            } else {
                client.more(&token)
            };
            on_ui(move |app| match result {
                Ok(mut page) => {
                    app.page.borrow_mut().more_failures = 0;
                    // Library's first part comes as cards and the rest as
                    // rows: the rest wraps on as cards too, one grid.
                    if matches!(app.history.borrow().last(), Some(Route::Library)) {
                        for shelf in &mut page.shelves {
                            shelf.layout = Layout::Wrapped;
                            shelf.carousel = true;
                        }
                    }
                    app.show(generation, Ok(page));
                }
                Err(_) => app.more_failed(generation, token),
            });
        });
    }

    /// The next part of the page would not load: a slow or dropped
    /// connection. Keeps the way on and tries again in a moment, a few
    /// times, as the phone does; then the list says so, with Try again.
    fn more_failed(self: &Rc<Self>, generation: u64, token: String) {
        let failures = {
            let mut page = self.page.borrow_mut();
            if page.generation != generation {
                return;
            }
            page.loading_more = false;
            page.continuation = Some(token);
            page.more_failures += 1;
            page.more_failures
        };
        match innertube::more_retry_after(failures) {
            Some(wait) => {
                let app = Rc::downgrade(self);
                slint::Timer::single_shot(wait, move || {
                    if let Some(app) = app.upgrade() {
                        if app.page.borrow().generation == generation {
                            app.load_more();
                        }
                    }
                });
            }
            None => {
                let rows = self.page.borrow().rows.clone();
                let last = rows.row_count().wrapping_sub(1);
                if rows.row_data(last).is_some_and(|r| r.kind == 3) {
                    rows.set_row_data(
                        last,
                        RowData {
                            kind: 14,
                            title: "Couldn't load the rest.".into(),
                            ..RowData::default()
                        },
                    );
                }
            }
        }
    }

    /// Try again, on a list whose rest would not load: back to the rows of
    /// bones, which ask for it as they come into view.
    fn load_more_again(self: &Rc<Self>) {
        let rows = {
            let mut page = self.page.borrow_mut();
            page.more_failures = 0;
            page.rows.clone()
        };
        let last = rows.row_count().wrapping_sub(1);
        if rows.row_data(last).is_some_and(|r| r.kind == 14) {
            let (kind, numbered) = {
                let page = self.page.borrow();
                (page.header.as_ref().map(|h| h.kind), page.numbered)
            };
            let before = last.checked_sub(1).and_then(|row| rows.row_data(row));
            rows.set_row_data(last, more_row(before, kind, numbered));
        }
        self.load_more();
    }

    pub(crate) fn back(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        if self.ui.get_nav() == listening_page::NAV {
            self.show_profile();
            return;
        }
        if covers_page(self.ui.get_nav()) {
            // Leaving them shows the page under them.
            let under = {
                let mut history = self.history.borrow_mut();
                while matches!(history.last(), Some(Route::Cover(_))) {
                    history.pop();
                }
                history.last().cloned()
            };
            if let Some(route) = under {
                self.spots.returning.set(true);
                self.open(route, false);
            }
            return;
        }
        let previous = {
            let mut history = self.history.borrow_mut();
            if history.len() < 2 {
                return;
            }
            if let Some(left) = history.pop() {
                self.forward.borrow_mut().push(left);
            }
            history.last().cloned()
        };
        if let Some(route) = previous {
            self.spots.returning.set(true);
            self.open(route, false);
        }
    }

    /// Shows one of the pages that lie over the others.
    fn show_cover(self: &Rc<Self>, nav: i32) {
        match nav {
            5 => self.show_profile(),
            7 => self.fix_open(),
            listening_page::NAV => self.listening_open(),
            lab::NAV => self.lab_open(),
            _ => {
                self.ui.set_mix_full(false);
                self.ui.set_nav(3);
                self.show_storage();
            }
        }
    }

    /// Forward again to the page last gone back from.
    fn forward(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        let Some(route) = self.forward.borrow_mut().pop() else { return };
        self.history.borrow_mut().push(route.clone());
        self.spots.returning.set(true);
        self.open(route, false);
    }

    /// A click on a track list's column title. A first click sorts by
    /// the column, a second turns it around, and a third goes back to the
    /// list's own order. "#" just turns the list's own order around. In
    /// the List view the title goes on to the artist (6) before the list's
    /// own order, as Spotify's does; the Compact view has the artist's own
    /// column. Plays go the other way round, the most first.
    fn sort_by(self: &Rc<Self>, column: i32) {
        if self.sort_locked() {
            return;
        }
        let (current, descending) = self.page.borrow().sort;
        let title_pair = !self.ui.get_list_dense();
        let first = tonearm_core::song_sort::falls_first(column);
        let next = match (column, current == column, descending) {
            (1, ..) if title_pair => match (current, descending) {
                (1, false) => (1, true),
                (1, true) => (6, false),
                (6, false) => (6, true),
                (6, true) => (0, false),
                _ => (1, false),
            },
            (0, true, false) => (0, true),
            (0, ..) => (0, false),
            (_, false, _) => (column, first),
            _ if descending == first => (column, !first),
            _ => (0, false),
        };
        self.sort_picked(next);
    }

    /// Puts the songs under the column titles in the order picked.
    fn apply_sort(self: &Rc<Self>) {
        let mut page = self.page.borrow_mut();
        let rows = page.rows.clone();
        let count = rows.row_count();
        let Some(start) = (0..count).position(|i| rows.row_data(i).is_some_and(|r| r.kind == 6))
        else {
            return;
        };
        let start = start + 1;
        let mut end = start;
        while end < count && rows.row_data(end).is_some_and(|r| r.kind == 1) {
            end += 1;
        }
        // Which item each row shows.
        let mut ids = vec![None; end - start];
        for (id, place) in page.places.iter().enumerate() {
            if let Place::Row(row) = place {
                if (start..end).contains(row) {
                    ids[row - start] = Some(id);
                }
            }
        }
        let (column, descending) = page.sort;
        self.ui.set_sorting(false);
        let mut list = Vec::with_capacity(ids.len());
        for (offset, id) in ids.into_iter().enumerate() {
            let (Some(id), Some(data)) = (id, rows.row_data(start + offset)) else {
                return;
            };
            list.push((id, data));
        }
        // In the list's own order, which the shared sort counts from.
        list.sort_by_key(|(id, _)| *id);
        let order = if tonearm_core::song_sort::reads_analysis(column) {
            // Worked out on another thread once all the list is here; the
            // rows stay as they are until then.
            match page.mix_places.clone().filter(|(sort, places)| *sort == page.sort && places.len() == list.len()) {
                Some((_, places)) => places,
                None => {
                    let songs: Vec<Item> = list.iter().map(|(id, _)| page.items[*id].clone()).collect();
                    let whole = page.continuation.is_none();
                    drop(page);
                    self.ui.set_sorting(true);
                    if whole {
                        self.work_out_mix_order(songs, (column, descending));
                    }
                    return;
                }
            }
        } else {
            let keys: Vec<String> = list
                .iter()
                .map(|(id, data)| {
                    let item = &data.item;
                    if column == tonearm_core::song_sort::PLAYS {
                        return tonearm_core::song_sort::plays_key(&page.items[*id]);
                    }
                    let adders = page.items[*id].adders();
                    tonearm_core::song_sort::key(column, &item.title, &item.subtitle, &item.album, &item.duration, adders)
                })
                .collect();
            tonearm_core::song_sort::order(&keys, column, descending)
        };
        let mut list: Vec<_> = list.into_iter().map(Some).collect();
        for (offset, place) in order.into_iter().enumerate() {
            let Some((id, data)) = list[place].take() else { return };
            let row = start + offset;
            if !matches!(page.places[id], Place::Row(r) if r == row) {
                page.places[id] = Place::Row(row);
                rows.set_row_data(row, data);
            }
        }
        drop(page);
        self.queue_follows_sort();
    }

    /// Works out the order of a `sort` that reads analyses for `songs` (the
    /// track list in its own order) on a worker, which reads each song's analysis, and
    /// shows the list so when it is done.
    fn work_out_mix_order(&self, songs: Vec<Item>, sort: (i32, bool)) {
        let generation = {
            let mut page = self.page.borrow_mut();
            if page.mix_busy {
                return;
            }
            page.mix_busy = true;
            page.generation
        };
        self.disk.run(move || {
            let places = tonearm_core::song_sort::worked_out(&songs, sort.0, sort.1);
            on_ui(move |app| app.mix_order_ready(generation, sort, places));
        });
    }

    fn mix_order_ready(self: &Rc<Self>, generation: u64, sort: (i32, bool), places: Vec<usize>) {
        {
            let mut page = self.page.borrow_mut();
            // The page it was for is gone: the new one asks for its own.
            if page.generation != generation {
                return;
            }
            page.mix_busy = false;
            page.mix_places = Some((sort, places));
        }
        if tonearm_core::song_sort::reads_analysis(self.page.borrow().sort.0) {
            self.apply_sort();
        }
        // Unless something else was played since, or it took too long.
        let asked = !self.ui.get_sorting() && std::mem::take(&mut self.page.borrow_mut().play_sorted);
        if asked && self.ui.global::<Now>().get_starting() == self.page_key().as_str() {
            self.play_page(false);
        }
    }

    /// Songs on the current page that sit in a vertical list, top to bottom.
    fn page_songs(&self) -> Vec<(usize, Item)> {
        let page = self.page.borrow();
        let mut songs: Vec<_> = page
            .items
            .iter()
            .zip(&page.places)
            .enumerate()
            .filter_map(|(id, (item, place))| match place {
                Place::Row(row) if item.video_id.is_some() => Some((*row, id, item.clone())),
                _ => None,
            })
            .collect();
        songs.sort_by_key(|(row, ..)| *row);
        songs.into_iter().map(|(_, id, item)| (id, item)).collect()
    }

    /// Asks for the whole of an artist's top songs as their page opens, so
    /// that playing one of the few shown, or the artist, plays them all.
    fn find_top_songs(self: &Rc<Self>, popular: innertube::model::Shelf, generation: u64) {
        let client = self.client.clone();
        self.api.run(move || {
            let show = move |songs: Vec<Item>| on_ui(move |app| app.top_songs_found(songs, generation));
            show(tonearm_core::menu::top_songs(&client, &popular, |so_far| show(so_far.to_vec())));
        });
    }

    fn top_songs_found(self: &Rc<Self>, songs: Vec<Item>, generation: u64) {
        let asked = {
            let mut page = self.page.borrow_mut();
            if page.generation != generation {
                return;
            }
            page.top_songs = Some(songs);
            page.play_top.take()
        };
        // Unless something else was played since, or it took too long.
        if self.ui.global::<Now>().get_starting() != self.page_key().as_str() {
            return;
        }
        match asked {
            Some(Some(id)) => self.activate(id),
            Some(None) => self.play_page(false),
            None => {}
        }
    }

    /// The songs that play from the page open, and the place among them of
    /// its item `id`: those listed on it or, of an artist, all their top
    /// songs. `None` while those are on their way: it plays once they come.
    fn songs_to_play(self: &Rc<Self>, id: Option<usize>) -> Option<(Vec<Item>, usize)> {
        let listed = self.page_songs();
        let index = id.and_then(|id| listed.iter().position(|(i, _)| *i == id)).unwrap_or(0);
        let listed: Vec<Item> = listed.into_iter().map(|(_, item)| item).collect();
        let mut page = self.page.borrow_mut();
        if listed.is_empty() || page.header.as_ref().is_none_or(|h| h.kind != PageKind::Artist) {
            return Some((listed, index));
        }
        let Some(all) = &page.top_songs else {
            page.play_top = Some(id);
            drop(page);
            self.set_starting(&self.page_key());
            return None;
        };
        let place = id.and_then(|_| all.iter().position(|i| i.video_id == listed[index].video_id));
        Some((all.clone(), place.unwrap_or(0)))
    }

    fn activate(self: &Rc<Self>, id: usize) {
        let (item, radio) = {
            let page = self.page.borrow();
            let Some(item) = page.items.get(id) else {
                return;
            };
            (
                item.clone(),
                page.radio_on_click || matches!(page.places[id], Place::Card(..) | Place::Extra(_)),
            )
        };
        // One song tapped is all a Party's guest sends of its list.
        if item.video_id.is_some() && self.party_guest_add(&item, false) {
            return;
        }
        if item.video_id.is_some() && !radio {
            let Some((songs, index)) = self.songs_to_play(Some(id)) else { return };
            self.set_queue_from(songs, index, self.playing_from_here());
        } else if item.video_id.is_some() {
            // A song's radio: from the page or search it is on, or, on Home
            // and the like, the song's own.
            let here = self.playing_from_here();
            let on_page = matches!(self.history.borrow().last(), Some(Route::Browse { .. } | Route::Search(..)));
            let from = if on_page && !here.name.is_empty() { here.with_key("") } else { PlayingFrom::item(&item) };
            self.set_queue_from(vec![item], 0, from);
        } else {
            self.open_item(item);
        }
    }

    /// Plays a song as the start of its radio, or opens an album, artist or
    /// playlist page, or plays a mix.
    fn open_item(self: &Rc<Self>, item: Item) {
        if item.video_id.is_none() {
            // Opening an artist, album or playlist says something about
            // taste. Songs are counted when they play.
            self.remember(&item, 0.5);
        }
        // A video plays as the video, a song as the song: as YouTube Music
        // lists them, never swapped for a match of our own guessing.
        if item.video_id.is_some() {
            let from = PlayingFrom::item(&item);
            self.set_queue_from(vec![item], 0, from);
        } else if let Some(browse_id) = item.browse_id {
            self.open(
                Route::Browse {
                    id: browse_id,
                    params: item.params,
                },
                true,
            );
        } else if let Some(playlist) = item.playlist_id.clone() {
            let from = PlayingFrom::item(&item);
            let client = self.client.clone();
            self.api.run(move || {
                let result = client.queue(None, Some(&playlist));
                on_ui(move |app| match result {
                    Ok((items, _)) if !items.is_empty() => app.set_queue_from(items, 0, from),
                    Ok(_) => app.toast("That mix is empty"),
                    Err(message) => app.toast_problem(message),
                });
            });
        }
    }

    /// Fills Quick access in the side menu, in the order things were
    /// pinned: each folder where its first pin is, its pins under it while
    /// it is open.
    fn show_quick_access(self: &Rc<Self>) {
        self.build_quick_access(false);
    }

    /// Builds Quick access in the side menu. With `fold`, a folder was just
    /// opened or closed by hand, and the rows ease to their new places; any
    /// other change (a pin added, moved, taken out) puts them there at once.
    fn build_quick_access(self: &Rc<Self>, fold: bool) {
        let (items, rows, folders, generation, open) = {
            let mut shown = self.pinned_rows.borrow_mut();
            shown.generation += 1;
            let pins = self.quick_access.borrow();
            let folders: std::collections::HashMap<String, Vec<usize>> =
                pins.folder_names().into_iter().map(|f| (pins.in_folder(&f), f)).map(|(inside, f)| (f, inside)).collect();
            // A folder gone (renamed, emptied) is no longer open.
            shown.open.retain(|f| folders.contains_key(f));
            (pins.items().to_vec(), pins.rows(), folders, shown.generation, shown.open.clone())
        };
        let mut built = PinsBuilt::default();
        let takes = |i: usize| self.takes_songs(&items[i]);
        let pin = |i: usize, index: usize| self.mixed_kinds_data(&items[i], i, Target::Pinned { generation, index });
        for row in rows {
            match row {
                quick_access::Row::Pin(i) => {
                    let data = pin(i, built.data.len());
                    built.add(data, PinRow { takes: takes(i), ..PinRow::default() }, Some(Shown::Pin(i)));
                }
                quick_access::Row::Folder(name) => {
                    let inside = folders.get(&name).cloned().unwrap_or_default();
                    let is_open = open.contains(&name);
                    let folder = PinRow { folder: true, open: is_open, count: inside.len() as i32, ..PinRow::default() };
                    built.add(ItemData { title: name.clone().into(), ..ItemData::default() }, folder, Some(Shown::Folder(name)));
                    for i in inside {
                        let data = pin(i, built.data.len());
                        built.add(data, PinRow { depth: 1, takes: takes(i), ..PinRow::default() }, is_open.then_some(Shown::Pin(i)));
                    }
                }
            }
        }
        let PinsBuilt { data, kinds, at, shown } = built;
        let (model, kinds_model, at_model) = {
            let mut rows = self.pinned_rows.borrow_mut();
            rows.shown = shown;
            (rows.model.clone(), rows.kinds.clone(), rows.at.clone())
        };
        self.ui.set_pins_folding(fold);
        // Kinds first, so no row is drawn with another row's kind.
        kinds_model.set_vec(kinds);
        model.set_vec(data);
        at_model.set_vec(at);
    }

    /// What the side menu's Quick access row `index` is.
    pub(crate) fn pinned_row(&self, index: usize) -> Option<Shown> {
        self.pinned_rows.borrow().shown.get(index).cloned()
    }

    /// Opens a Quick access entry, as clicking its card would, or opens or
    /// closes a folder.
    fn open_pinned(self: &Rc<Self>, index: usize) {
        match self.pinned_row(index) {
            Some(Shown::Pin(i)) => {
                let item = self.quick_access.borrow().items().get(i).cloned();
                if let Some(item) = item {
                    self.open_item(item);
                }
            }
            Some(Shown::Folder(name)) => {
                {
                    let mut rows = self.pinned_rows.borrow_mut();
                    if !rows.open.remove(&name) {
                        rows.open.insert(name);
                    }
                }
                self.build_quick_access(true);
            }
            None => {}
        }
    }

    /// A Quick access row was dragged from row `from` to row `to` of the
    /// side menu. A pin dropped among an open folder's pins goes into that
    /// folder, anywhere else into none; a folder moves with all its pins.
    fn move_pinned(self: &Rc<Self>, from: usize, to: usize) {
        let (shown, keys, folder_of) = {
            let rows = self.pinned_rows.borrow();
            let pins = self.quick_access.borrow();
            let keys: Vec<Option<String>> =
                pins.items().iter().map(|i| quick_access::key(i).map(str::to_string)).collect();
            let folder_of: Vec<Option<String>> = pins.items().iter().map(|i| pins.folder_of(i).map(str::to_string)).collect();
            (rows.shown.clone(), keys, folder_of)
        };
        let Some(moving) = shown.get(from).cloned() else { return };
        // The rows that move: a folder takes its open pins under it along.
        let along = match &moving {
            Shown::Folder(name) => shown[from + 1..]
                .iter()
                .take_while(|s| matches!(s, Shown::Pin(i) if folder_of[*i].as_deref() == Some(name.as_str())))
                .count(),
            Shown::Pin(_) => 0,
        };
        let mut rest = shown.clone();
        rest.drain(from..=from + along);
        let place = if to > from { to.saturating_sub(along) } else { to }.min(rest.len());
        // Inside an open folder: the row it lands before is one of that
        // folder's pins.
        let next = rest.get(place);
        let inside = match next {
            Some(Shown::Pin(i)) => folder_of[*i].clone(),
            _ => None,
        };
        // What it stands before: a pin's key, or a folder's first pin's.
        let first_of = |name: &str| (0..keys.len()).find(|&i| folder_of[i].as_deref() == Some(name));
        let before_index = |s: &Shown| match s {
            Shown::Pin(i) => Some(*i),
            Shown::Folder(name) => first_of(name),
        };
        let before = match (&moving, next, &inside) {
            // A folder never goes inside another: before that folder.
            (Shown::Folder(_), Some(_), Some(folder)) => first_of(folder),
            (_, Some(next), _) => before_index(next),
            (_, None, _) => None,
        }
        .and_then(|i| keys[i].clone());
        match moving {
            Shown::Pin(i) => {
                let Some(key) = keys[i].clone() else { return };
                self.quick_access.borrow_mut().move_pin(&key, before.as_deref(), inside.as_deref());
            }
            Shown::Folder(name) => self.quick_access.borrow_mut().move_folder(&name, before.as_deref()),
        }
        self.pins_changed();
    }

    /// Saves Quick access as it is now, syncs it and shows it again.
    fn pins_changed(self: &Rc<Self>) {
        let text = self.quick_access.borrow().serialize();
        self.disk.run(move || quick_access::QuickAccess::save(text));
        self.sync_settings_soon();
        self.show_quick_access();
    }

    /// Pins an album, artist or playlist to Quick access, or unpins it,
    /// and saves the list in the background.
    pub(crate) fn toggle_pin(self: &Rc<Self>, item: &Item) {
        let added = self.quick_access.borrow_mut().toggle(item);
        self.pins_changed();
        if added {
            let pinned = item.clone();
            self.toast_with(format!("Pinned {} to Quick access", item.title), "Choose folder", move |app| {
                app.run_action(menu::Action::PinPlaces(pinned.clone()));
            });
        } else {
            self.toast(format!("Unpinned {} from Quick access", item.title));
        }
    }

    /// Pins `item` into `folder` (None: Quick access, in no folder), or
    /// moves it there when it is pinned already.
    /// A Quick access pin dropped onto a folder's row goes into it.
    fn drop_pinned_into(self: &Rc<Self>, from: usize, onto: usize) {
        let (Some(Shown::Pin(i)), Some(Shown::Folder(name))) = (self.pinned_row(from), self.pinned_row(onto)) else {
            return;
        };
        let Some(item) = self.quick_access.borrow().items().get(i).cloned() else { return };
        if self.quick_access.borrow().folder_of(&item) == Some(name.as_str()) {
            return;
        }
        self.pin_to(&item, Some(&name));
    }

    pub(crate) fn pin_to(self: &Rc<Self>, item: &Item, folder: Option<&str>) {
        let moved = self.quick_access.borrow().contains(item);
        self.quick_access.borrow_mut().place(item, folder);
        if let Some(folder) = folder {
            self.pinned_rows.borrow_mut().open.insert(folder.trim().to_string());
        }
        self.pins_changed();
        let place = folder.unwrap_or("Quick access");
        self.toast(if moved {
            format!("Moved {} to {place}", item.title)
        } else {
            format!("Pinned {} to {place}", item.title)
        });
    }

    pub(crate) fn rename_pin_folder(self: &Rc<Self>, from: &str, to: &str) {
        let to = to.trim().to_string();
        if to.is_empty() || to == from {
            return;
        }
        self.quick_access.borrow_mut().rename_folder(from, &to);
        {
            let mut rows = self.pinned_rows.borrow_mut();
            if rows.open.remove(from) {
                rows.open.insert(to);
            }
        }
        self.pins_changed();
    }

    /// Takes a folder away, keeping its pins in Quick access.
    pub(crate) fn remove_pin_folder(self: &Rc<Self>, name: &str) {
        self.quick_access.borrow_mut().remove_folder(name);
        self.pins_changed();
        self.toast(format!("Removed the {name} folder; its pins stay in Quick access"));
    }

    /// An album, artist or playlist page came in: what the history and Quick
    /// access kept of it takes its name, cover and song count as they are now.
    fn freshen_kept(&self, header: &innertube::model::Header) {
        let Some(Route::Browse { id, params }) = self.history.borrow().last().cloned() else {
            return;
        };
        // An artist's page links to their albums with params, and it is the
        // same page.
        if params.is_some() && !id.starts_with("MPREb") {
            return;
        }
        let text = {
            let mut taste = self.taste.borrow_mut();
            taste.freshen(&id, header).then(|| taste.serialize())
        };
        if let Some(text) = text {
            self.disk.run(move || history::History::save(text));
        }
        let header = header.clone();
        self.disk.run(move || {
            if quick_access::note_page(&header, &id) {
                on_ui(|app| {
                    *app.quick_access.borrow_mut() = quick_access::QuickAccess::load();
                    app.show_quick_access();
                });
            }
        });
    }

    /// Forgets a page that is gone (a playlist deleted): out of the
    /// history, Quick access and YouTube Music's picks, so Home and the
    /// side menu stop showing it.
    pub(crate) fn forget_page(&self, id: &str) {
        let text = {
            let mut taste = self.taste.borrow_mut();
            taste.forget(id).then(|| taste.serialize())
        };
        if let Some(text) = text {
            self.disk.run(move || history::History::save(text));
        }
        let id = id.to_string();
        self.disk.run(move || {
            if quick_access::forget(&id) {
                on_ui(|app| {
                    *app.quick_access.borrow_mut() = quick_access::QuickAccess::load();
                    app.show_quick_access();
                    app.sync_settings_soon();
                });
            }
        });
    }

    /// Adds to the listening history and saves it in the background.
    fn remember(&self, item: &Item, weight: f64) {
        let text = {
            let mut history = self.taste.borrow_mut();
            history.record(item, weight);
            history.serialize()
        };
        self.disk.run(move || history::History::save(text));
    }

    fn clear_history(self: &Rc<Self>) {
        self.taste.borrow_mut().clear();
        self.disk.run(history::History::delete_file);
        self.disk.run(tonearm_core::listening::clear);
        self.recent_searches.borrow_mut().clear();
        self.disk.run(|| {
            suggest::save_recent("");
        });
        self.show_recent_searches();
        // Home's kept page still shows what was played.
        forget_pages();
        self.toast_icon(crate::ToastIcon::Done, "Listening history cleared");
    }

    /// Tailors a page of search results by what you play, as the phone
    /// does too: see `history::tailor_results`.
    fn tailor_results(&self, query: &str, page: &mut Page, first: bool) {
        history::tailor_results(&self.taste.borrow(), query, page, first);
    }

    // --------------------------------------------------------- suggestions

    /// The search text changed. Shows cached suggestions at once, or
    /// skeleton rows until a short pause in typing lets us ask for them.
    fn suggest_edited(self: &Rc<Self>, text: &str) {
        let query = text.trim().to_string();
        let (generation, cached) = {
            let mut suggest = self.suggest.borrow_mut();
            suggest.generation += 1;
            (suggest.generation, suggest.cache.get(&query))
        };
        self.suggest_timer.stop();
        if query.is_empty() {
            self.show_recent_searches();
            return;
        }
        if let Some(cached) = cached {
            self.show_suggestions(generation, &query, cached.queries, cached.page);
            return;
        }
        {
            let mut suggest = self.suggest.borrow_mut();
            suggest.picks.clear();
            suggest.rows.set_vec(Vec::new());
        }
        self.ui.set_suggest_loading(true);
        let weak = Rc::downgrade(self);
        self.suggest_timer
            .start(TimerMode::SingleShot, suggest::DELAY, move || {
                let Some(app) = weak.upgrade() else { return };
                let (client, query) = (app.client.clone(), query.clone());
                app.api.run(move || {
                    let result = suggest::fetch(&client, &query, |queries| {
                        let query = query.clone();
                        on_ui(move |app| app.suggest_first(generation, &query, queries));
                    });
                    on_ui(move |app| app.got_suggestions(generation, &query, result));
                });
            });
    }

    /// The suggested searches, with blanks under them for the results, which
    /// take longer.
    fn suggest_first(self: &Rc<Self>, generation: u64, typed: &str, queries: Vec<String>) {
        if self.suggest.borrow().generation != generation || queries.is_empty() {
            return;
        }
        let (mut rows, picks) = suggested_rows(queries, typed);
        for seed in 0..suggest::ITEMS {
            let made_up = tonearm_core::bones::item(seed);
            let item = ItemData { bones: true, ..self.item_data(&made_up, seed, 0, Target::Suggest { generation, row: usize::MAX }) };
            rows.push(SuggestData { kind: 1, item, ..SuggestData::default() });
        }
        let mut suggest = self.suggest.borrow_mut();
        suggest.picks = picks;
        self.fade_in();
        suggest.rows.set_vec(rows);
    }

    fn got_suggestions(
        self: &Rc<Self>,
        generation: u64,
        query: &str,
        result: Result<suggest::Suggested, String>,
    ) {
        let current = self.suggest.borrow().generation == generation;
        match result {
            Ok(found) => {
                self.suggest.borrow_mut().cache.put(query, found.clone());
                if current {
                    self.show_suggestions(generation, query, found.queries, found.page);
                }
            }
            // A failed suggestion is not worth a toast. Enter still searches.
            Err(_) if current => self.ui.set_suggest_loading(false),
            Err(_) => {}
        }
    }

    fn show_suggestions(
        self: &Rc<Self>,
        generation: u64,
        typed: &str,
        queries: Vec<String>,
        mut page: Page,
    ) {
        let (mut rows, mut picks) = suggested_rows(queries, typed);
        // The first results of the real search, tailored exactly as the
        // results page will be, so the list is a preview of that page.
        self.tailor_results(typed, &mut page, true);
        for item in suggest::items(&page, typed) {
            let row = rows.len();
            let data = says_kind(self.list_data(&item, row, Target::Suggest { generation, row }));
            rows.push(SuggestData {
                kind: 1,
                item: data,
                ..SuggestData::default()
            });
            picks.push(Pick::Item(item));
        }
        if self.ui.get_suggest_loading() {
            self.fade_in();
        }
        let mut suggest = self.suggest.borrow_mut();
        suggest.picks = picks;
        // The searches already there stay as they are.
        let kept = (0..rows.len()).take_while(|&i| rows[i].kind == 0 && suggest.rows.row_data(i).is_some_and(|r| r.kind == 0 && r.head == rows[i].head && r.tail == rows[i].tail)).count();
        while suggest.rows.row_count() > kept {
            suggest.rows.remove(suggest.rows.row_count() - 1);
        }
        suggest.rows.extend(rows.into_iter().skip(kept));
        drop(suggest);
        self.ui.set_suggest_loading(false);
    }

    fn suggestion_picked(self: &Rc<Self>, index: usize) {
        let pick = self.suggest.borrow().picks.get(index).cloned();
        match pick {
            Some(Pick::Query(query)) => {
                self.ui.set_np_expanded(false);
                self.ui.set_search_text(query.as_str().into());
                self.suggest_edited(&query);
                self.remember_search(&query);
                self.open(Route::Search(query, 0), true);
            }
            Some(Pick::Item(item)) => {
                // A song plays without leaving expanded Now playing.
                if item.video_id.is_none() {
                    self.ui.set_np_expanded(false);
                }
                self.open_item(item)
            }
            None => {}
        }
    }

    /// Keeps a search at the top of the recent ones.
    fn remember_search(&self, query: &str) {
        let text = suggest::remember(&mut self.recent_searches.borrow_mut(), query);
        self.disk.run(move || suggest::save_recent(&text));
    }

    /// Lists the recent searches under an empty search box.
    fn show_recent_searches(&self) {
        let recent = self.recent_searches.borrow().clone();
        let rows: Vec<SuggestData> = recent
            .iter()
            .map(|query| SuggestData {
                kind: 2,
                head: query.as_str().into(),
                ..SuggestData::default()
            })
            .collect();
        let mut suggest = self.suggest.borrow_mut();
        suggest.picks = recent.into_iter().map(Pick::Query).collect();
        suggest.rows.set_vec(rows);
        drop(suggest);
        self.ui.set_suggest_loading(false);
    }

    /// A tab on the search results page. It replaces the page in the
    /// history, so Back leaves the search rather than stepping through tabs.
    fn pick_search_tab(self: &Rc<Self>, tab: usize) {
        let current = self.history.borrow().last().cloned();
        let Some(Route::Search(query, _)) = current else {
            return;
        };
        let route = Route::Search(query, tab);
        if let Some(last) = self.history.borrow_mut().last_mut() {
            *last = route.clone();
        }
        self.open(route, false);
    }

    /// "Play all" on a shelf: its songs in order, from the first.
    fn play_shelf(self: &Rc<Self>, from: usize, count: usize) {
        let songs: Vec<Item> = {
            let page = self.page.borrow();
            page.items
                .iter()
                .skip(from)
                .take(count)
                .filter(|i| i.video_id.is_some())
                .cloned()
                .collect()
        };
        if songs.is_empty() {
            return;
        }
        self.start_queue(songs, 0, self.playing_from_here().with_key(""), false, None);
    }

    fn play_page(self: &Rc<Self>, shuffle: bool) {
        // Play on the page that is playing pauses and resumes it.
        if !shuffle && self.is_current(&self.page_key()) {
            self.toggle_play();
            return;
        }
        if !shuffle && self.ui.get_sorting() {
            self.page.borrow_mut().play_sorted = true;
            self.set_starting(&self.page_key());
            return;
        }
        // An artist's own shuffle draws from more than their top songs, so
        // shuffling, or playing with no list, uses that.
        let artist_shuffle = self
            .page
            .borrow()
            .header
            .as_ref()
            .filter(|h| h.kind == PageKind::Artist)
            .and_then(|h| h.shuffle.clone());
        if let Some(endpoint) = artist_shuffle.filter(|_| shuffle || self.page_songs().is_empty()) {
            self.set_starting(&self.page_key());
            self.play_endpoint(endpoint, self.playing_from_here());
            return;
        }
        let Some((songs, _)) = self.songs_to_play(None) else { return };
        if songs.is_empty() {
            return;
        }
        let from = self.playing_from_here();
        self.set_starting(&from.key);
        self.set_queue_from(if shuffle { shuffled(songs) } else { songs }, 0, from);
    }

    /// The key of the album, playlist or artist page that is open, if any.
    fn page_key(&self) -> String {
        match self.history.borrow().last() {
            Some(Route::Browse { id, .. }) => id.clone(),
            // Not a YouTube id, but mix mode and "playing from here" need
            // a key for the page all the same.
            Some(Route::Downloads) => DOWNLOADS_KEY.to_string(),
            _ => String::new(),
        }
    }

    /// Where something played from the page open comes from.
    pub(crate) fn playing_from_here(&self) -> PlayingFrom {
        match self.history.borrow().last() {
            Some(Route::Home) => PlayingFrom::home(),
            Some(Route::Explore) => PlayingFrom::explore(),
            Some(Route::Library) => PlayingFrom::library(),
            Some(Route::Search(words, _)) => PlayingFrom::search(words),
            _ => PlayingFrom::page(&self.page_key(), &self.ui.get_header().title),
        }
    }

    /// Whether the page with this id is the one open.
    fn is_open(&self, id: &str) -> bool {
        matches!(self.history.borrow().last(), Some(Route::Browse { id: open, .. }) if open == id)
    }

    /// Whether the item keyed `key` is the song playing or what the queue
    /// was started from.
    fn is_current(&self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        let player = self.player.borrow();
        let song = player.queue.current().and_then(|i| i.video_id.as_deref());
        song == Some(key) || self.shown_from() == key
    }

    /// The card or page the queue shown came from. A Party host's songs, or
    /// another device's, didn't come from this computer's own.
    fn shown_from(&self) -> String {
        if self.party_showing() {
            return String::new();
        }
        self.connect_from().map_or_else(|| self.playing_from.borrow().key.clone(), |from| from.key)
    }

    /// The song shown is heard, here or on the device this one controls: a
    /// play button that waited for it stops spinning.
    fn starting_heard(&self) {
        let now = self.ui.global::<Now>();
        let starting = now.get_starting();
        if !starting.is_empty() && (starting == now.get_from() || starting == now.get_song()) {
            now.set_starting("".into());
        }
    }

    /// The play button on a card or row: plays the item at once, without
    /// opening its page. On what is already playing it pauses or resumes.
    fn item_play(self: &Rc<Self>, id: usize) {
        let Some(item) = self.page.borrow().items.get(id).cloned() else {
            return;
        };
        if item.video_id.is_some() {
            if !self.toggle_if_current(&item) {
                self.activate(id);
            }
            return;
        }
        self.play_card(item);
    }

    /// The play sign on a Quick access row in the side menu: plays the pin
    /// where it is, as a card's play button, without opening it.
    fn play_pinned(self: &Rc<Self>, index: usize) {
        let Some(Shown::Pin(i)) = self.pinned_row(index) else {
            return;
        };
        let Some(item) = self.quick_access.borrow().items().get(i).cloned() else {
            return;
        };
        self.play_shortcut(item);
    }

    /// Plays a shortcut's item, or pauses it when it is what plays now.
    fn play_shortcut(self: &Rc<Self>, item: Item) {
        if item.video_id.is_some() {
            if !self.toggle_if_current(&item) {
                let key = history::key_of(&item).unwrap_or_default();
                self.set_starting(&key);
                self.remember(&item, 0.5);
                let from = PlayingFrom::item(&item).with_key(&key);
                self.set_queue_from(vec![item], 0, from);
            }
            return;
        }
        self.play_card(item);
    }

    /// Marks `key` as asked to play: its play signs spin until the sound
    /// starts. Empty clears it.
    fn set_starting(self: &Rc<Self>, key: &str) {
        self.ui.global::<Now>().set_starting(key.into());
        // Something that starts under another key (an artist's shuffle) would
        // spin for ever; a play that slow has stalled anyway.
        if !key.is_empty() {
            let weak = Rc::downgrade(self);
            let key = key.to_string();
            slint::Timer::single_shot(Duration::from_secs(20), move || {
                if let Some(app) = weak.upgrade() {
                    let now = app.ui.global::<Now>();
                    if now.get_starting() == key.as_str() {
                        now.set_starting("".into());
                    }
                }
            });
        }
    }

    /// Pauses or resumes `item` when it is what plays now. While a mix on
    /// the page plays, its row has the bars, not this item, so it plays
    /// afresh rather than pausing.
    fn toggle_if_current(self: &Rc<Self>, item: &Item) -> bool {
        let key = history::key_of(item).unwrap_or_default();
        let mixing = self.ui.get_mix_playing_row() >= 0;
        if self.is_current(&key) && self.player.borrow().resume_at.is_none() && !mixing {
            self.toggle_play();
            return true;
        }
        false
    }

    /// Plays a card's album, playlist or mix from the start, without opening
    /// it, or pauses it when it is what plays now.
    fn play_card(self: &Rc<Self>, item: Item) {
        if self.toggle_if_current(&item) {
            return;
        }
        if item.browse_id.as_deref() == Some(live::ID) {
            self.remember(&item, 0.5);
            // Signed out, the picker says it needs an account.
            if live::open() { self.dj_start(live::last_style(), false) } else { self.dj_show() }
            return;
        }
        let from = PlayingFrom::item(&item);
        self.set_starting(&from.key);
        // A Spotify playlist's card: plays where it is, without opening it.
        if let Some(browse) = item.browse_id.clone().filter(|b| b.starts_with(spotify::PREFIX)) {
            self.remember(&item, 0.5);
            self.play_spotify_card(browse, from);
            return;
        }
        // A Spotify song still being matched has nothing to play yet.
        if item.kind == Kind::Song && item.browse_id.is_none() && item.playlist_id.is_none() {
            return;
        }
        // A Tonearm mix's card: its songs, kept here, in the order they
        // mix. YouTube Music has no such playlist.
        if let Some(browse) = item.browse_id.clone().filter(|b| tonearm_core::dj::is_dj(b)) {
            self.remember(&item, 0.5);
            match tonearm_core::dj::page(&browse) {
                Ok(page) => self.set_queue_from(songs_of(&page), 0, from),
                Err(message) => self.toast_problem(message),
            }
            return;
        }
        self.remember(&item, 0.5);
        let client = self.client.clone();
        self.api.run(move || {
            // Its playlist's queue, or the songs listed on its page; an
            // upcoming album plays the songs already out.
            let result = tonearm_core::menu::card_songs(&client, &item);
            on_ui(move |app| match result {
                Ok(items) if !items.is_empty() => app.set_queue_from(items, 0, from),
                Ok(_) => {
                    app.set_starting("");
                    app.toast("Nothing to play");
                }
                Err(message) => {
                    app.set_starting("");
                    app.toast_problem(message);
                }
            });
        });
    }

    /// A stream that fails gets one more try with a fresh link, from where
    /// it stopped. Links can go stale or be refused once. Returns whether
    /// it is trying again.
    fn retry_stream(self: &Rc<Self>, message: &str) -> bool {
        // A file that won't play is streamed instead.
        let from_file = || self.player.borrow().queue.current().and_then(|i| i.video_id.clone()).is_some_and(|id| offline::file_here(&id).is_some());
        if !message.starts_with(audio::STREAM_FAILED) && !from_file() {
            return false;
        }
        self.pick_up(self.audio.status.position_ms.load(Ordering::SeqCst))
    }

    /// Plays the song again from `position_ms` on a fresh link: its stream
    /// failed, or its sound ran out before its end. Once per song: false
    /// when it has had its go, and the queue moves on.
    fn pick_up(self: &Rc<Self>, position_ms: u64) -> bool {
        let (index, id) = {
            let player = self.player.borrow();
            let Some(id) = player.queue.current().and_then(|i| i.video_id.clone()) else {
                return false;
            };
            (player.queue.index(), id)
        };
        // One retry per song: the retry itself plays under a new generation.
        if self.retried.replace(Some(id.clone())).as_deref() == Some(id.as_str()) {
            return false;
        }
        let position = position_ms as f32 / 1000.0;
        eprintln!("song change: none, picking {id} up again at {position:.1} s");
        if let Some(resolver) = &self.resolver {
            resolver.forget(&id);
        }
        // A file that ran out is cut short: the next play streams.
        if tonearm_core::local_library::pass_over(&id) {
            // Yours, so it stays.
        } else if let Some(path) = tonearm_core::offline::saved_file(&id) {
            tonearm_core::offline::discard_broken(&path);
        }
        self.player.borrow_mut().resume_at = Some((id, position));
        self.change_by("stream picked up again").play_index(index);
        true
    }

    /// Whether the queue shown was started here, not a Party's or another device's.
    fn queue_is_own(&self) -> bool {
        !self.party_showing() && self.connect_from().is_none()
    }

    /// Tells every play button what is playing.
    fn show_now(&self) {
        let now = self.ui.global::<Now>();
        let song = {
            let player = self.player.borrow();
            player.queue.current().and_then(|i| i.video_id.clone()).unwrap_or_default()
        };
        let from = self.shown_from();
        // A Party's queue has no name: it shows "Now playing".
        let name = if self.party_showing() {
            String::new()
        } else {
            self.connect_from().map_or_else(|| self.playing_from.borrow().name.clone(), |from| from.name)
        };
        now.set_from_page(page_of_key(&from).filter(|_| !name.is_empty()).unwrap_or_default().into());
        now.set_from_name(name.into());
        now.set_song(song.into());
        now.set_from(from.into());
        now.set_page(self.page_key().into());
    }

    // -------------------------------------------------------------- player

    fn set_queue(self: &Rc<Self>, items: Vec<Item>, index: usize) {
        self.set_queue_from(items, index, PlayingFrom::default());
    }

    /// Plays `items` from `index`, as started from `from`.
    fn set_queue_from(self: &Rc<Self>, items: Vec<Item>, index: usize, from: PlayingFrom) {
        self.start_queue(items, index, from, true, None);
    }

    /// As `set_queue_from`. Without `shuffle` the songs keep their order
    /// even with shuffle on, and with `at` the first starts that many
    /// seconds in.
    fn start_queue(
        self: &Rc<Self>,
        items: Vec<Item>,
        index: usize,
        from: PlayingFrom,
        shuffle: bool,
        at: Option<f32>,
    ) {
        let preview = self.preview_start.take();
        // A Party guest's pick goes to the Party; their own queue stays.
        if self.party_guest() {
            // The host decides when it plays, so nothing here waits for it.
            self.set_starting("");
            if preview || at.is_some() {
                self.toast(tonearm_core::party_list::NO_MIX);
            } else {
                self.party_guest_list(&items, index);
            }
            return;
        }
        // Not a mix played from its own place, nor the DJ.
        let waits = !preview && at.is_none() && from.key != live::ID && self.party_host_waits();
        if waits && self.connect_holds_party() {
            self.set_starting("");
            self.party_host_pick(items, index, from);
            return;
        }
        // Any other pick ends the set-aside queue: what was picked wins.
        let set_aside = if preview { None } else { self.held.borrow_mut().take() };
        if let Some(held) = &set_aside {
            self.player.borrow_mut().queue.repeat = held.session.repeat;
            self.ui.set_repeat(held.session.repeat.number());
        }
        tonearm_core::queue_log::note(&format!("picked here ({})", from.key), items.len(), items.get(index).map_or("", |i| i.title.as_str()));
        let artist = items.get(index).and_then(|i| i.artists.first()).and_then(|(_, id)| id.as_deref());
        tonearm_core::list_order::started(Some(&from.key), artist);
        if !items.is_empty() {
            // A remote's list goes with where to start and whether it mixes,
            // so a transition's play button starts there too.
            let mix = from.key == tonearm_connect::CONNECT_MIX_KEY || self.mixed_playlists.borrow().contains(&from.key);
            if self.connect_play_list(&items, index, &from, at, mix, preview) {
                if waits {
                    self.set_starting("");
                }
                return;
            }
        }
        // A transition's preview out of the song playing, with the same song
        // after it (here or from a remote's editor): only a seek, so Now
        // playing keeps its lyrics, credits and seek bar as they are.
        // Not for a preview's first play: its pair must replace the queue.
        // Nor as a Party's host ends one: people's songs were set aside. Nor
        // under Party DJ, which may take its own pick, the second, out again.
        let hosts = !preview && self.party_hosts_here();
        let replaces = preview && self.held.borrow().is_none()
            || hosts && (set_aside.is_some() || self.player.borrow().queue.party_dj());
        if let (Some(at), false, false) = (at, shuffle, replaces) {
            if self.plays_into(items.get(index), items.get(index + 1)) {
                self.keep_playing_from(from);
                self.seek_to(at);
                if self.audio.status.state.load(Ordering::SeqCst) == audio::PAUSED {
                    self.play_hold.set(true);
                    self.audio.play();
                }
                return;
            }
        }
        if preview {
            self.hold_queue();
        } else {
            self.queue_replaced(set_aside.as_ref(), &from);
        }
        let dj = from.key == live::ID;
        self.keep_playing_from(from);
        // A song picked by hand sets the mode for what follows: a video
        // carries on as videos, a song as songs.
        self.video_mode.set(items.get(index).is_some_and(innertube::wide_art));
        let first = items.get(index).and_then(|i| i.video_id.clone());
        // Only songs with something to play go in; the place moves with them.
        let index = items.iter().take(index).filter(|i| i.video_id.is_some()).count();
        let items: Vec<Item> = items.into_iter().filter(|i| i.video_id.is_some()).collect();
        let index = {
            let mut player = self.player.borrow_mut();
            // A new list: nothing in it was queued by hand. With shuffle on
            // the chosen song plays first and the rest follow mixed.
            if hosts {
                // The songs people queued are in the queue set aside for a
                // preview. Only what the host added since is in this one.
                if let Some(held) = set_aside {
                    let since = player.queue.queued_items().to_vec();
                    player.queue.replace(held.session.queue, held.session.index);
                    player.queue.count_queued(held.session.queued);
                    for song in since {
                        player.queue.add(song.clone(), |i| same_item(i, &song));
                    }
                }
                player.queue.start_keeping(items, index, !shuffle, at.is_some(), same_item);
            } else if shuffle {
                player.queue.start(items, index);
            } else {
                player.queue.replace(items, index);
            }
            player.resume_at = first.zip(at);
            // A preview stops after its pair; `held` keeps the repeat mode.
            if self.held.borrow().is_some() {
                player.queue.repeat = Repeat::Off;
                self.ui.set_repeat(Repeat::Off.number());
            }
            player.queue.index()
        };
        if dj {
            self.dj_took_over();
        }
        if hosts {
            self.party_list_started();
        }
        self.rebuild_queue_model();
        self.play_index(index);
    }

    /// The queue here now comes from `from`, after a restart too.
    pub(crate) fn keep_playing_from(self: &Rc<Self>, mut from: PlayingFrom) {
        let nameless = |from: &PlayingFrom| from.name.is_empty() && is_page_key(&from.key);
        if nameless(&from) {
            if let Some(title) = self.taste.borrow().title(&from.key) {
                from = PlayingFrom::page(&from.key, title);
            }
        }
        // Party DJ's is not kept: the list it put aside comes back.
        if from.key != live::ID || !self.player.borrow().queue.lent() {
            from.save();
        }
        let missing = nameless(&from).then(|| from.key.clone());
        *self.playing_from.borrow_mut() = from;
        self.show_now();
        // Handed over by another device, only the page's id came: its name
        // is on the page.
        let Some(key) = missing else { return };
        let client = self.client.clone();
        self.api.run(move || {
            let Some(header) = client.browse(&key, None).ok().and_then(|page| page.header) else { return };
            on_ui(move |app| {
                if *app.playing_from.borrow() != PlayingFrom::keyed(&key) {
                    return;
                }
                let named = PlayingFrom::page(&key, &header.title);
                named.save();
                *app.playing_from.borrow_mut() = named;
                app.show_now();
                app.sync_up_next();
            });
        });
    }

    fn extend_queue(self: &Rc<Self>, items: Vec<Item>, autoplay: bool) {
        let (model, generation, start, known) = {
            let player = self.player.borrow();
            let known: HashSet<String> = player
                .queue
                .items()
                .iter()
                .filter_map(|i| i.video_id.clone())
                .collect();
            (
                player.model.clone(),
                player.queue_generation,
                player.queue.items().len(),
                known,
            )
        };
        let fresh: Vec<Item> = items
            .into_iter()
            .filter(|i| i.video_id.as_ref().is_some_and(|v| !known.contains(v)))
            .collect();
        let (was_last, last_part) = {
            let player = self.player.borrow();
            (player.queue.index() + 1 == player.queue.items().len(), player.queue.parts().last().map(|p| p.0))
        };
        let added: Vec<ItemData> = fresh
            .iter()
            .enumerate()
            .map(|(offset, item)| self.queue_data(item, generation, start + offset))
            .collect();
        // Up Next is the queue after the playing song, so what is appended
        // to the queue is appended to it: the list is not built again.
        for data in &added {
            model.push(data.clone());
        }
        {
            let queue = &mut self.player.borrow_mut().queue;
            if autoplay {
                queue.extend_autoplay(fresh);
            } else {
                queue.extend(fresh);
            }
        }
        let appended = self.ui.get_up_next_adders();
        let shown = last_part.is_some_and(|part| part != Part::Dj);
        let same_part = shown && self.player.borrow().queue.parts().last().map(|p| p.0) == last_part;
        match appended.as_any().downcast_ref::<VecModel<PartyAdder>>().filter(|_| start > 0 && same_part) {
            Some(list) => {
                let player = self.player.borrow();
                for (at, data) in (start..).zip(added) {
                    player.up_next.push(data);
                    player.up_next_at.push(at as i32);
                    list.push(self.party_adder(&player.queue, at));
                }
            }
            None => self.sync_up_next(),
        }
        self.load_queue_tempos();
        // Saved every `SESSION_EVERY` while playing, and late matches are
        // many: not once for each batch.
        if self.session_saved.get().elapsed() >= SESSION_EVERY {
            self.save_session();
        }
        if was_last {
            self.prefetch_next();
        }
    }

    /// Copies the rows after the playing one into "Next up", each part of
    /// the queue under its heading.
    fn sync_up_next(&self) {
        let player = self.player.borrow();
        let from = self.playing_from.borrow();
        let name = Some(from.name.as_str()).filter(|_| self.queue_is_own());
        let (mut rows, mut at, mut adders) = (Vec::new(), Vec::new(), Vec::new());
        for (part, places) in player.queue.parts() {
            rows.push(ItemData { title: part.heading(name).into(), ..Default::default() });
            at.push(-1);
            adders.push(PartyAdder::default());
            if part == Part::Dj {
                rows.push(self.dj_row());
                at.push(DJ_ROW);
                adders.push(PartyAdder::default());
                continue;
            }
            for i in places {
                let Some(data) = player.model.row_data(i) else { continue };
                rows.push(data);
                at.push(i as i32);
                // Who in a Party added each.
                adders.push(self.party_adder(&player.queue, i));
            }
        }
        self.ui.set_dj_playing(player.queue.dj());
        self.ui.set_party_clears(self.party_hosts_here());
        // A remote's Next is the other device's.
        self.ui.set_dj_picking(player.queue.picking() && !self.party_showing() && !self.connect_showing());
        // Nothing after this song yet, but a radio is on its way for it.
        let loading = rows.is_empty() && player.extending;
        if self.ui.get_up_next_loading() && !loading {
            self.fade_in();
        }
        self.ui.set_up_next_loading(loading);
        player.up_next.set_vec(rows);
        player.up_next_at.set_vec(at);
        self.ui.set_up_next_adders(ModelRc::new(VecModel::from(adders)));
        self.ui.set_queue_now_adder(self.party_adder(&player.queue, player.queue.index()));
    }

    /// Moves a queued song from one place to another, by queue position.
    /// The playing song stays playing wherever it ends up.
    /// A song in "Next up" dragged from one row to another: here, or where
    /// the Party's or another device's queue is the one shown.
    fn move_up_next(self: &Rc<Self>, from: usize, to: usize) {
        let Some((from, to)) = self.player.borrow().up_next_places(from, to) else { return };
        if self.party_remote_move(from, to) {
            return;
        }
        // A remote shows the active device's songs in its order: moved here
        // at once, and there too.
        if self.connect_showing() {
            let len = self.player.borrow().queue.items().len();
            if from > 0 && to > 0 && from < len && to < len && from != to && self.connect_move(from, to) {
                self.player.borrow_mut().queue.move_item(from, to);
                self.rebuild_queue_model();
            }
            return;
        }
        self.move_queued(from, to);
    }

    fn move_queued(self: &Rc<Self>, from: usize, to: usize) {
        {
            let mut player = self.player.borrow_mut();
            let len = player.queue.items().len();
            if from >= len || to >= len || from == to {
                return;
            }
            // Dragged among the songs queued by hand, it becomes one of
            // them, and dragged out of them, one of the list's.
            player.queue.move_item(from, to);
        }
        self.rebuild_queue_model();
        self.prefetch_next();
    }

    /// Asks for the radio of the last song and appends it as autoplay, once
    /// the queue runs low, so music keeps going.
    fn extend_with_radio(self: &Rc<Self>) {
        let (generation, last) = {
            let mut player = self.player.borrow_mut();
            // None after a preview's pair (`held`): it ends there.
            if player.extending || !player.queue.wants_autoplay() || self.held.borrow().is_some() {
                return;
            }
            // A Spotify playlist still being matched: its songs join the
            // queue as they are found, and a radio would go before them.
            if self.spotify_jobs.borrow().contains_key(&self.playing_from.borrow().key) {
                return;
            }
            let Some(last) = player.queue.items().last().filter(|i| i.video_id.is_some()).cloned() else {
                return;
            };
            player.extending = true;
            (player.queue_generation, last)
        };
        self.sync_up_next();
        let client = self.client.clone();
        self.api.run(move || {
            // The radio YouTube Music gives for the song or video itself.
            let seed = last.video_id.unwrap_or_default();
            let result = client.queue(Some(&seed), None);
            on_ui(move |app| {
                if app.player.borrow().queue_generation != generation {
                    return;
                }
                app.radio_failed.set(result.is_err());
                match result {
                    // Not a queue set to repeat meanwhile.
                    Ok(_) if app.player.borrow().queue.repeat != Repeat::Off => {}
                    Ok((items, _)) => app.extend_queue(items, true),
                    // Asked again until it comes, as the phone does.
                    Err(_) => {
                        let weak = Rc::downgrade(&app);
                        Timer::single_shot(Duration::from_secs(5), move || {
                            if let Some(app) = weak.upgrade().filter(|app| app.player.borrow().queue_generation == generation) {
                                app.extend_with_radio();
                            }
                        });
                    }
                }
                app.player.borrow_mut().extending = false;
                app.ui.set_up_next_loading(false);
            });
        });
    }

    /// Plays the song at `index`. While another song plays and Settings say
    /// so, it crossfades into it as a mix at a song's end does; otherwise it
    /// starts at once.
    fn play_index(self: &Rc<Self>, index: usize) {
        self.drop_ahead();
        let pick = self.picks.get() + 1;
        self.picks.set(pick);
        // A music video that wouldn't show plays as its song, once found.
        let looking = self.swap_for_song(index, move |app| {
            if app.picks.get() == pick {
                app.play_index_now(index);
            }
        });
        if !looking {
            self.play_index_now(index);
        }
    }

    fn play_index_now(self: &Rc<Self>, index: usize) {
        if !self.fade_to_index(index) {
            self.start_index(index);
        }
    }

    /// When the queue's item at `index` is a music video that wouldn't show
    /// now (see `tonearm_core::song_version`), puts its song in its place:
    /// at once when it is known, or else looked up on a worker, `then`
    /// running once that is done. True only while it looks; `then` does not
    /// run otherwise.
    fn swap_for_song(self: &Rc<Self>, index: usize, then: impl FnOnce(&Rc<App>) + Send + 'static) -> bool {
        let Some(item) = self.player.borrow().queue.items().get(index).cloned() else {
            return false;
        };
        let Some(video_id) = item.video_id.clone() else { return false };
        // A downloaded video plays as it is, with no network.
        if !innertube::wide_art(&item) {
            return self.swap_for_video(index, item, then);
        }
        if !self.videos_follow() {
            let song = self.video_swaps.borrow_mut().remove(&video_id);
            if let Some(song) = song {
                self.put_song_in(index, &video_id, song);
                return false;
            }
        }
        if offline::is_kept(&video_id) {
            return false;
        }
        tonearm_core::song_version::set_metered(music_video::metered());
        // Full screen video stays video, as in `swap_for_video`.
        if tonearm_core::song_version::videos_show() || self.ui.get_video_full() {
            return false;
        }
        if let Some(known) = tonearm_core::song_version::known(&video_id) {
            if let Some(song) = known {
                self.put_song_in(index, &video_id, song);
            }
            return false;
        }
        let client = self.client.clone();
        self.api.run(move || {
            let found = tonearm_core::song_version::instead_of(&client, &item);
            on_ui(move |app| {
                if let Some(song) = found {
                    app.put_song_in(index, &video_id, song);
                }
                then(app);
            });
        });
        true
    }

    /// Whether songs that follow play as their music video. Full screen video
    /// carries on as video whatever the video mode says: it was chosen by
    /// being there, even when a song was picked meanwhile.
    fn videos_follow(&self) -> bool {
        self.video_mode.get() || self.ui.get_video_full()
    }

    /// Puts `video` in the place of `song` at `index`, to be undone if the
    /// video mode ends before it plays.
    fn put_video_in(self: &Rc<Self>, index: usize, song: Item, video: Item) {
        let Some(song_id) = song.video_id.clone() else { return };
        if let Some(video_id) = video.video_id.clone() {
            self.video_swaps.borrow_mut().insert(video_id, song);
        }
        self.put_song_in(index, &song_id, video);
    }

    /// In video mode, puts a song's music video in its place at `index` as
    /// `swap_for_song` puts a song in a video's: at once when known, else
    /// looked up on a worker with `then` run after. True only while it looks.
    fn swap_for_video(self: &Rc<Self>, index: usize, item: Item, then: impl FnOnce(&Rc<App>) + Send + 'static) -> bool {
        let Some(song_id) = item.video_id.clone() else { return false };
        tonearm_core::song_version::set_metered(music_video::metered());
        // Downloaded songs play as they are, with no network; one only
        // cached ahead still swaps. Full screen video goes over the Music
        // videos setting too.
        let shown = tonearm_core::song_version::videos_show() || self.ui.get_video_full();
        if !self.videos_follow() || !shown || offline::is_kept(&song_id) {
            return false;
        }
        if let Some(known) = tonearm_core::song_version::known_counterpart(&item) {
            if let Some(video) = known {
                self.put_video_in(index, item, video);
            }
            return false;
        }
        let client = self.client.clone();
        self.api.run(move || {
            let found = tonearm_core::song_version::counterpart(&client, &item);
            on_ui(move |app| {
                // Switched back to audio while it looked: it stays the song.
                if let Some(video) = found.filter(|_| app.videos_follow()) {
                    app.put_video_in(index, item, video);
                }
                then(app);
            });
        });
        true
    }

    /// Puts `song` in place of the video `video_id` at `index`, if it is
    /// still there (or a video in place of a song, in video mode).
    fn put_song_in(self: &Rc<Self>, index: usize, video_id: &str, song: Item) {
        let new_id = song.video_id.clone().unwrap_or_default();
        let swapped = {
            let mut player = self.player.borrow_mut();
            player.queue.swap_at(index, |i| i.video_id.as_deref() == Some(video_id), song)
        };
        if swapped {
            self.party_swapped(video_id, &new_id);
            self.rebuild_queue_model();
        }
    }

    /// Begins opening the song at `index` to crossfade into. False when it
    /// should simply start: the setting is off, nothing is playing, too
    /// little of the playing song is left to fade, or it is the song playing.
    fn fade_to_index(self: &Rc<Self>, index: usize) -> bool {
        let status = &self.audio.status;
        let fade = next_song::hand_fade_seconds(
            self.crossfade_manual.get(),
            self.hand_crossfade(),
            status.state.load(Ordering::SeqCst) == audio::PLAYING,
            status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0,
            status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0,
        );
        if fade.is_none() {
            return false;
        }
        let (video_id, generation) = {
            let player = self.player.borrow();
            let Some(item) = player.queue.items().get(index) else {
                return false;
            };
            if index == player.queue.index() {
                return false;
            }
            let Some(id) = item.video_id.clone() else {
                return false;
            };
            // A song put back from last time starts where it was left.
            if player.resume_at.as_ref().is_some_and(|(at, _)| *at == id) {
                return false;
            }
            (id, player.generation)
        };
        // A song armed to follow would start in this one's place.
        if self.fade_next.borrow().as_ref().is_some_and(|n| n.armed) {
            self.audio.unfollow();
        }
        self.prepare_next(generation, index, video_id.clone());
        *self.hand_fade.borrow_mut() = Some(HandFade {
            token: self.fade_token.get(),
            index,
            video_id,
            since: Instant::now(),
        });
        true
    }

    /// Where the song being opened to fade into by hand is in the queue now:
    /// a Party's guest may have put one before it meanwhile.
    fn hand_fade_place(&self) -> Option<usize> {
        let fade = self.hand_fade.borrow();
        let fade = fade.as_ref()?;
        let player = self.player.borrow();
        player.queue.moved_to(fade.index, |i| same_song(i, &fade.video_id))
    }

    /// The song playing, which is over already with the next one opening to
    /// fade into: that one then.
    pub(crate) fn on_or_opening(&self) -> Option<String> {
        let opening = self.hand_fade_place();
        let queue = &self.player.borrow().queue;
        let song = opening.map_or(queue.current(), |at| queue.items().get(at));
        song.and_then(|i| i.video_id.clone())
    }

    /// Mixes into the song chosen by hand once it has opened, or gives up on
    /// it and starts it the plain way. Returns whether the player moved on.
    fn hand_fade_check(self: &Rc<Self>) -> bool {
        let pending = self.hand_fade.borrow().as_ref().map(|h| (h.token, h.since));
        let Some((token, since)) = pending else {
            return false;
        };
        let Some(index) = self.hand_fade_place() else {
            // Taken out of the queue meanwhile: on to what is next instead.
            self.hand_fade.borrow_mut().take();
            self.fade_next.borrow_mut().take();
            self.next_after(None);
            return true;
        };
        let status = &self.audio.status;
        if status.prepared.load(Ordering::SeqCst) != token {
            if since.elapsed() > next_song::HAND_FADE_WAIT {
                self.hand_fade.borrow_mut().take();
                self.fade_next.borrow_mut().take();
                self.start_index(index);
                return true;
            }
            return false;
        }
        self.hand_fade.borrow_mut().take();
        let generation = self.player.borrow().generation;
        self.check_fits(generation);
        // The playing song went on meanwhile: what is left of it now. Only
        // checked while it plays.
        let duration = status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let position = status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let Some(seconds) = next_song::hand_fade_seconds(true, self.hand_crossfade(), true, duration, position) else {
            self.fade_next.borrow_mut().take();
            self.start_index(index);
            return true;
        };
        // In a mix, a quick beat matched mix when the two songs allow it.
        // The queue hasn't moved yet: the song playing is still current.
        let m = self.mixing();
        let to = self.player.borrow().queue.items().get(index).and_then(|i| i.video_id.clone());
        let quick = if m.is_mix() {
            let out = self.playing_id().and_then(|id| self.analysis_of(&id));
            let inn = to.as_deref().and_then(|id| self.analysis_of(id));
            next_song::hand_mix(out.as_deref(), inn.as_deref(), duration, position)
        } else {
            None
        };
        let plan = quick.unwrap_or_else(|| next_song::hand_plan(duration, seconds));
        *self.mix_in.borrow_mut() = to.filter(|_| m.is_mix()).map(|id| (id, next_song::mix_in_span(&plan)));
        let next_duration = self
            .fade_next
            .borrow()
            .as_ref()
            .filter(|n| n.token == token)
            .map_or(0.0, |n| n.duration);
        self.crossfade_into(index, token, plan, next_duration, m.is_mix());
        true
    }

    /// The crossfade seconds a song picked by hand fades over: in a mix,
    /// the mix's own, so it mixes even with the crossfade off.
    fn hand_crossfade(&self) -> u32 {
        match self.mixing() {
            next_song::Mixing::Mix(seconds) => seconds.round() as u32,
            _ => self.crossfade.get(),
        }
    }

    /// Starts the song at `index` at once, in place of the one playing.
    fn start_index(self: &Rc<Self>, index: usize) {
        // Any song being opened to fade into was for the last choice.
        self.hand_fade.borrow_mut().take();
        if self.start_ahead(index) {
            return;
        }
        let Some((item, generation)) = self.show_track(index) else {
            return;
        };
        // Saved before the resume point is used, so it is kept.
        self.save_session();
        let resume = self
            .player
            .borrow_mut()
            .resume_at
            .take()
            .filter(|(at, _)| item.video_id.as_ref() == Some(at))
            .map_or(0.0, |(_, s)| s);
        self.seek_hold.open_at((resume.max(0.0) * 1000.0) as u64);
        self.extend_with_radio();
        let video_id = item.video_id.clone().unwrap_or_default();
        // A downloaded or cached copy needs no stream lookup and no network.
        if let Some(path) = offline::local_file(&video_id) {
            self.show_loading(true);
            self.load_audio(audio::Input::File(path), generation);
            self.prefetch_next();
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            self.audio.stop();
            self.services.send(services::Event::Stopped);
            self.show_loading(false);
            self.toast("Playback is not set up yet. The README explains the missing piece.");
            return;
        };
        self.show_loading(true);
        let latest = self.latest_pick.clone();
        let client = self.client.clone();
        self.play.run(move || {
            // Skipping on quickly queues a lookup for each song passed, and
            // the pool is small: one the player has moved past is not asked.
            if latest.load(Ordering::SeqCst) != generation {
                return;
            }
            let result = resolver.resolve(&video_id);
            let instead = result.as_ref().err().and_then(|m| tonearm_core::song_version::in_place_of_gone(&client, &item, m));
            on_ui(move |app| {
                if app.player.borrow().generation != generation {
                    return;
                }
                if let Some(song) = instead {
                    let index = app.player.borrow().queue.index();
                    app.put_song_in(index, &video_id, song);
                    return app.start_index(index);
                }
                match result {
                    Ok(stream) => {
                        tonearm_core::play_status::streams_from(&video_id, &stream.url);
                        if stream.duration > 0.0 {
                            app.player.borrow_mut().duration = stream.duration;
                            app.ui.set_duration_text(clock_text(stream.duration));
                        }
                        app.load_audio(
                            audio::Input::Http {
                                url: stream.url,
                                headers: stream.headers,
                                cache_as: Some(video_id),
                            },
                            generation,
                        );
                        app.prefetch_next();
                    }
                    Err(message) => {
                        // The last song plays on until the next one loads.
                        app.audio.stop();
                        app.show_stopped();
                        app.seek_hold.clear();
                        app.show_loading(false);
                        if app.player.borrow().queue.dj() && innertube::player::only_this_song(&message) {
                            app.dj_over(0.0, 0.0);
                            app.change_by("Tonearm DJ's pick can't play").next();
                        }
                        if message == innertube::player::WANTS_SIGN_IN && !app.client.signed_in() {
                            app.toast_with("YouTube wants a sign in for this song", "Sign in", |app| app.open_sign_in());
                        } else {
                            app.toast(message);
                        }
                    }
                }
            });
        });
    }

    /// Starts the track `start_index` was finding, from its place.
    fn load_audio(&self, input: audio::Input, generation: u64) {
        // Loading drops whatever was opened ahead for a crossfade.
        self.fade_next.borrow_mut().take();
        self.audio.load(input, generation);
        self.apply_gain(generation);
        // Commands run in order, so the seek lands once the track is loaded.
        if let Some(ms) = self.seek_hold.take_start() {
            self.audio.seek(ms as f32 / 1000.0);
        }
    }

    /// Makes `index` the current song and shows it in the player, without
    /// starting the audio. Returns the song, its player generation, and
    /// whether the queue is about to run out.
    /// Looks up the album of the song at `index`, which came without one (a
    /// search row, a Home card, a music video), on a worker. Once found, the
    /// queue keeps it, the player shows it, and Discord and Last.fm get it,
    /// if that song still plays.
    fn find_album(self: &Rc<Self>, index: usize, item: &Item, generation: u64) {
        let Some(video_id) = item.video_id.clone() else { return };
        // An episode has a show, not an album.
        if innertube::kind_label(item) == "Episode" {
            return;
        }
        let client = self.client.clone();
        let item = item.clone();
        self.for_song(move || {
            let Some(album) = tonearm_core::song_version::album_of(&client, &item) else { return };
            on_ui(move |app| {
                if app.player.borrow().generation != generation {
                    return;
                }
                let mut with_album = item.clone();
                with_album.album = Some(album.clone());
                let is_old = |i: &Item| i.video_id.as_deref() == Some(video_id.as_str());
                app.player.borrow_mut().queue.swap_at(index, is_old, with_album);
                app.ui.set_track_album(album.0.as_str().into());
                app.services.send(services::Event::Album { title: item.title.clone(), album: album.0 });
            });
        });
    }

    /// Says what is about to change the song, for the log line `show_track`
    /// writes. A song picked in the window needs none.
    pub(crate) fn change_by(self: &Rc<Self>, cause: &'static str) -> &Rc<Self> {
        self.change_asked.set(Some((cause, Instant::now())));
        self
    }

    /// Logs a change of song: why, where the last one was, and the new one.
    fn log_change(&self, index: usize) {
        // One that led to no change (sent on to another device, or Previous
        // starting the song again) isn't this one's.
        let cause = self.change_asked.take().filter(|(_, at)| at.elapsed() < Duration::from_secs(15)).map_or("picked in the window", |(cause, _)| cause);
        let status = &self.audio.status;
        let seconds = |ms: &AtomicU64| ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let player = self.player.borrow();
        let title = player.queue.items().get(index).map_or("", |i| i.title.as_str());
        eprintln!("song change at {}: {cause}, {:.1} of {:.1} s in, to {title}", unix_now(), seconds(&status.position_ms), seconds(&status.duration_ms));
    }

    /// How the heart and the playlist tick last stood for the song coming
    /// on, so a liked song's heart isn't empty until YouTube Music answers.
    /// Keeps how they stand for the one going.
    fn marks_for(&self, coming: Option<&str>) -> (bool, bool) {
        let mut marks = self.marks.borrow_mut();
        let (of, seen) = &mut *marks;
        if let Some(id) = std::mem::replace(of, coming.map(str::to_owned)) {
            seen.insert(id, (self.ui.get_liked(), self.ui.get_in_playlist()));
        }
        if !self.client.signed_in() {
            seen.clear();
        }
        coming.and_then(|id| seen.get(id)).copied().unwrap_or_default()
    }

    /// Runs `job` for the song playing now: before what is left of the songs
    /// before it, and not at all once another has been picked, so skipping
    /// through a list leaves nothing behind to wait for.
    pub(crate) fn for_song(&self, job: impl FnOnce() + Send + 'static) {
        let (latest, pick) = (self.latest_pick.clone(), self.latest_pick.load(Ordering::SeqCst));
        self.songs.run_in(pick, move || {
            if latest.load(Ordering::SeqCst) == pick {
                job();
            }
        });
    }

    fn show_track(self: &Rc<Self>, index: usize) -> Option<(Item, u64)> {
        let _span = ui_timing::span("song change");
        self.drop_ahead();
        self.log_change(index);
        if index != self.player.borrow().queue.index() {
            let seconds = |ms: &AtomicU64| ms.load(Ordering::SeqCst) as f32 / 1000.0;
            let status = &self.audio.status;
            self.dj_over(seconds(&status.position_ms), seconds(&status.duration_ms));
        }
        let (item, generation) = {
            let mut player = self.player.borrow_mut();
            let item = player.queue.items().get(index).cloned()?;
            // A song outside a preview's pair ends its unsaved choices, as
            // when a remote's editor sent them.
            let outside = self.previewing.borrow().as_ref().is_some_and(|(a, b, _)| {
                item.video_id.as_deref() != Some(a.as_str()) && item.video_id.as_deref() != Some(b.as_str())
            });
            if outside && self.editing.borrow().is_none() {
                self.previewing.borrow_mut().take();
            }
            // Songs queued by hand that this skips past count as played.
            player.queue.go(index);
            player.generation += 1;
            self.latest_pick.store(player.generation, Ordering::SeqCst);
            player.liked = false;
            player.duration = credits(&item).1;
            (item, player.generation)
        };
        let (artist, album, seconds) = credits_with_album(&item);
        let ui = &self.ui;
        let (was_liked, was_listed) = self.marks_for(item.video_id.as_deref());
        self.player.borrow_mut().liked = was_liked;
        ui.invoke_end_crossfade();
        self.outgoing.borrow_mut().take();
        ui.set_fade_motion_on(false);
        ui.set_track_album(album.as_str().into());
        ui.set_has_track(true);
        ui.set_track_title(item.title.as_str().into());
        ui.set_track_artist(artist.as_str().into());
        self.show_track_links(&item, &artist);
        ui.set_queue_index(index as i32);
        self.sync_up_next();
        ui.set_liked(was_liked);
        ui.set_in_playlist(was_listed);
        if album.is_empty() {
            self.find_album(index, &item, generation);
        }
        // A seek held for the last song is not this one's place. A song
        // starting part way in shows that place from the first, never 0.
        self.seek_hold.clear();
        let start = self
            .player
            .borrow()
            .resume_at
            .as_ref()
            .filter(|(at, _)| item.video_id.as_ref() == Some(at))
            .map(|(_, s)| *s)
            .filter(|s| *s > 0.0)
            .unwrap_or(0.0);
        if start > 0.0 {
            self.seek_hold.set_start((start * 1000.0) as u64);
        }
        // Whether the song is liked comes after. It fills the heart, or
        // empties one only remembered as full, so a press made meanwhile
        // isn't undone.
        if let Some(video_id) = item.video_id.clone().filter(|_| self.client.signed_in()) {
            let client = self.client.clone();
            self.for_song(move || {
                let answer = client.liked(&video_id).ok().flatten();
                let liked = answer == Some(true);
                let listed = client.in_a_playlist(&video_id).unwrap_or(false);
                if !listed {
                    // A music-only track YouTube can't see: the playlists are read.
                    let client = client.clone();
                    let video_id = video_id.clone();
                    std::thread::spawn(move || {
                        let Ok(listed) = client.in_a_playlist_read(&video_id) else { return };
                        if listed || was_listed {
                            on_ui(move |app| {
                                if app.player.borrow().generation == generation {
                                    app.ui.set_in_playlist(listed);
                                }
                            });
                        }
                    });
                }
                on_ui(move |app| {
                    if listed && app.player.borrow().generation == generation {
                        app.ui.set_in_playlist(true);
                    }
                    let mut player = app.player.borrow_mut();
                    let changes = if liked { !player.liked } else { answer.is_some() && was_liked && player.liked };
                    if changes && player.generation == generation {
                        player.liked = liked;
                        drop(player);
                        app.ui.set_liked(liked);
                    }
                });
            });
        }
        ui.set_progress(if seconds > 0.0 { (start / seconds).min(1.0) } else { 0.0 });
        ui.set_position_text(clock_text(start));
        ui.set_duration_text(clock_text(seconds));
        self.show_playing(false);
        *self.cover.borrow_mut() = None;
        // Large enough for the Now playing panel, which fills its card with
        // the cover (taller than wide, so cropped from a bigger square), and
        // for the expanded view, over a thousand pixels across on a 1440p
        // screen: 1200, the largest size Google's image server keeps made
        // (`ready_size`), so it is never stretched. The player scales it
        // down. Until the big cover comes, a smaller copy fetched for a list
        // stands in for it; the next song's big one is loaded ahead.
        let art = self.thumb(&item.thumb, 1200, Target::Track { generation }).or_else(|| {
            let held = self.cache.borrow().largest(&item.thumb)?;
            Some(Image::from_rgba8(held))
        });
        if let Some(image) = &art {
            self.set_tint(image);
        }
        ui.set_track_song(generation as i32);
        ui.set_track_has_art(art.is_some());
        // Until the cover comes the last song's colours stay, so they can
        // fade into the new ones.
        if let Some(image) = &art {
            self.backdrop_of(image);
        }
        self.show_song_cover(art.unwrap_or_default());
        self.warm_next_cover();
        self.load_cover(&item.title, &artist, generation);
        ui.set_video_held(ui.get_track_video() || (ui.get_video_held() && ui.get_video_coming()));
        self.stop_clips(self.clip_plan(&item).as_ref());
        self.load_canvas(generation);
        self.load_artist_about(&item, generation);
        self.load_credits(&item, generation);
        self.show_tempo_key();
        self.load_chapters(&item, generation);
        // Songs only: a video (a live set, a vlog) has no tempo or key worth
        // the work, and a long one would hold the analyzer up.
        if let Some(video_id) = item.video_id.as_deref().filter(|_| !innertube::is_video(&item)) {
            analysis::request_at(video_id, analysis::Priority::Playing);
        }
        // A fullscreen video shows them too, from its captions, and Clean
        // goes by them.
        if tonearm_core::karaoke::clean::on() || matches!(ui.get_panel(), 2 | 3) || ui.get_np_expanded() || ui.get_video_full() || self.mini_open() {
            self.load_lyrics();
        }
        #[cfg(windows)]
        {
            ui_timing::time("media keys", || self.update_keys(&item.title, &artist, seconds, &item.thumb));
            ui_timing::time("taskbar", || taskbar::set_song(&item.title, &artist));
        }
        self.show_now();
        Some((item, generation))
    }

    /// Shows the song's credits in Now playing (`now_panel::credits`). Not
    /// found ahead, they clear at once, so the last song's never show under
    /// this one.
    fn load_credits(self: &Rc<Self>, item: &Item, generation: u64) {
        self.ui.set_credits_open(false);
        self.ui.set_credits_extra(0);
        if item.video_id.is_none() {
            self.ui.set_track_credits(ModelRc::default());
            return;
        }
        let cookie = self.settings.borrow().spotify_cookie.clone();
        if let Some(found) = now_panel::credits_known(item, &cookie) {
            return self.show_credits(generation, Some(found), item);
        }
        // The card is there already, with its values still to come: people
        // when Spotify may answer, lines of text otherwise.
        let waiting = CreditData { role: " ".into(), names: " ".into(), pending: true, person: !cookie.is_empty(), ..Default::default() };
        self.ui.set_track_credits(ModelRc::new(VecModel::from(vec![waiting; 3])));
        let (client, http, item) = (self.client.clone(), self.http.clone(), item.clone());
        self.for_song(move || {
            let found = now_panel::credits(&client, &http, &cookie, &item);
            on_ui(move |app| {
                if app.player.borrow().generation == generation {
                    app.show_credits(generation, found, &item);
                }
            });
        });
    }

    fn show_credits(self: &Rc<Self>, generation: u64, found: Option<now_panel::Credits>, item: &Item) {
        let lines = found.map(|credits| credits.lines(item)).unwrap_or_default();
        let rows: Vec<CreditData> = lines
            .iter()
            .map(|line| CreditData {
                role: line.role.as_str().into(),
                names: line.names.as_str().into(),
                person: line.person,
                letter: line.names.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                link: line.link.as_str().into(),
                foot: line.foot,
                ..Default::default()
            })
            .collect();
        let people = lines.iter().filter(|line| line.person).count();
        self.ui.set_credits_extra(people.saturating_sub(now_panel::CREDITS_SHOWN) as i32);
        self.ui.set_track_credits(ModelRc::new(VecModel::from(rows)));
        if people > 0 {
            self.load_credit_pictures(generation, lines);
        }
    }

    fn load_credit_pictures(self: &Rc<Self>, generation: u64, lines: Vec<now_panel::CreditLine>) {
        let (client, latest) = (self.client.clone(), self.latest_pick.clone());
        self.for_song(move || {
            for (index, line) in lines.iter().enumerate() {
                // Another song's card is up: the rest are not wanted.
                if latest.load(Ordering::SeqCst) != generation {
                    return;
                }
                let Some(thumb) = line.picture(&client) else { continue };
                on_ui(move |app| {
                    let target = Target::Credit { generation, index };
                    if let Some(image) = app.thumb(&thumb, CREDIT_PICTURE, target) {
                        app.place_thumb(target, image);
                    }
                });
            }
        });
    }

    /// A video's chapters, for the expanded view: a concert's songs and
    /// where each starts. Songs from albums have none, so only videos ask.
    fn load_chapters(&self, item: &Item, generation: u64) {
        self.ui.set_track_chapters(ModelRc::default());
        self.ui.set_chapter_index(-1);
        self.chapter_starts.borrow_mut().clear();
        let Some(video_id) = item.video_id.clone().filter(|_| innertube::is_video(item)) else {
            return;
        };
        let client = self.client.clone();
        self.for_song(move || {
            let chapters = tonearm_core::chapters::fetch(&client, &video_id).unwrap_or_default();
            on_ui(move |app| {
                if app.player.borrow().generation != generation {
                    return;
                }
                *app.chapter_starts.borrow_mut() = chapters.iter().map(|c| c.start_ms).collect();
                let rows: Vec<ChapterRow> = chapters
                    .into_iter()
                    .map(|c| ChapterRow {
                        time: clock_text(c.start_ms as f32 / 1000.0).into(),
                        seconds: c.start_ms as f32 / 1000.0,
                        title: c.title.into(),
                    })
                    .collect();
                app.ui.set_track_chapters(ModelRc::new(VecModel::from(rows)));
            });
        });
    }

    /// Marks the chapter playing at `ms`, the last one started.
    fn show_chapter(&self, ms: u64) {
        let starts = self.chapter_starts.borrow();
        if starts.is_empty() {
            return;
        }
        let index = starts.iter().rposition(|&start| start <= ms).map_or(-1, |i| i as i32);
        if self.ui.get_chapter_index() != index {
            self.ui.set_chapter_index(index);
        }
    }

    // ------------------------------------------------------------- session

    /// Saves the queue, the playing song and how far into it you are, in
    /// the background.
    fn save_session(&self) {
        // The host's songs showing in a Party, or the songs of a device
        // Tonearm Connect controls, are not this computer's queue.
        if self.party_showing() || self.connect_showing() {
            return;
        }
        let Some(session) = self.current_session() else {
            return;
        };
        let text = session.serialize();
        self.session_saved.set(Instant::now());
        self.disk.run(move || session::Session::save(text));
    }

    /// The queue, the song and the place in it, as saved or handed to
    /// another device. None with nothing queued.
    fn current_session(&self) -> Option<session::Session> {
        // While an editor preview plays its pair alone, the queue set aside
        // is the one to save or hand over, not the pair.
        if let Some(held) = self.held.borrow().as_ref() {
            return Some(held.session.clone());
        }
        {
            let player = self.player.borrow();
            if player.queue.items().is_empty() {
                return None;
            }
            let position = self.place_ms() as f32 / 1000.0;
            let from = self.kept_from().key;
            let session = session::Session {
                queue: player.queue.kept(same_item),
                index: player.queue.index(),
                position,
                volume: self.local_volume(),
                shuffle: player.queue.shuffle(),
                repeat: player.queue.kept_repeat(),
                mix: self.mixes(&from),
                from: Some(from).filter(|from| from != tonearm_connect::CONNECT_MIX_KEY).unwrap_or_default(),
                queued: player.queue.queued(),
                autoplay: player.queue.kept_autoplay(),
            };
            Some(session.timed((player.duration * 1000.0) as u64))
        }
    }

    /// Puts back what was playing when the app last closed, paused.
    fn restore_session(self: &Rc<Self>) {
        let Some(saved) = session::Session::load() else {
            return;
        };
        self.apply_session(saved, PlayingFrom::load());
    }

    /// Puts a session in the player, paused at its place: the one saved, or
    /// one handed over by another device.
    fn apply_session(self: &Rc<Self>, saved: session::Session, from: PlayingFrom) {
        self.ui.set_volume(saved.volume);
        self.audio.volume(saved.volume * saved.volume);
        self.ui.set_shuffle(saved.shuffle);
        self.ui.set_repeat(saved.repeat.number());
        let index = {
            let mut player = self.player.borrow_mut();
            player.queue.repeat = saved.repeat;
            // In place of whatever was queued: a session handed over by
            // another device comes in on top of this one's. Already in its
            // shuffled order, so nothing is mixed again.
            let playable = |to: usize| saved.queue.iter().take(to).filter(|i| i.video_id.is_some()).count();
            let index = playable(saved.index);
            let autoplay = saved.autoplay.map(playable);
            let items = saved.queue.into_iter().filter(|i| i.video_id.is_some()).collect();
            player.queue.restore(items, index, saved.shuffle);
            player.queue.count_queued(saved.queued);
            player.queue.count_autoplay(autoplay);
            player.resume_at = None;
            index
        };
        // Still a mix if it was one, after a restart or a move from another
        // device: where it came from, or mixed anyway when that playlist
        // isn't known here as mixed.
        let mixed_here = self.mixed_playlists.borrow().contains(&saved.from);
        let key = if saved.mix && !mixed_here { tonearm_connect::CONNECT_MIX_KEY } else { saved.from.as_str() };
        if saved.from == live::ID {
            self.player.borrow_mut().queue.resume_dj();
            self.dj_took_over();
        }
        self.keep_playing_from(if from.key == key || from.key == saved.from { from.with_key(key) } else { PlayingFrom::keyed(key) });
        self.planned.borrow_mut().forget();
        self.rebuild_queue_model();
        let Some((item, _)) = self.change_by("queue put back").show_track(index) else {
            return;
        };
        let duration = self.player.borrow().duration;
        // A song left in its last seconds starts over instead.
        let position = if duration > 0.0 && saved.position > duration - 5.0 {
            0.0
        } else {
            saved.position
        };
        if let Some(id) = item.video_id {
            self.show_resume_point(id.clone(), position);
            if duration <= 0.0 {
                self.look_up_length(id, position);
            }
        }
        // Filling the queue saved it before the place was known.
        self.save_session();
    }

    /// A restored song saved without its length: its stream says it, so the
    /// seek bar shows it before play is pressed (and play starts sooner).
    fn look_up_length(self: &Rc<Self>, id: String, position: f32) {
        let Some(resolver) = self.resolver.clone() else { return };
        let generation = self.player.borrow().generation;
        self.for_song(move || {
            let Ok(stream) = resolver.resolve(&id) else { return };
            on_ui(move |app| {
                let still = {
                    let player = app.player.borrow();
                    player.generation == generation && player.duration <= 0.0 && player.resume_at.as_ref().is_some_and(|(at, _)| *at == id)
                };
                if !still || stream.duration <= 0.0 {
                    return;
                }
                app.player.borrow_mut().duration = stream.duration;
                app.ui.set_duration_text(clock_text(stream.duration));
                let at = app.player.borrow().resume_at.as_ref().map_or(position, |(_, s)| *s);
                app.show_resume_point(id, at);
            });
        });
    }

    /// Sets where a restored song will start, and shows it on the timeline.
    fn show_resume_point(&self, id: String, seconds: f32) {
        let duration = self.player.borrow().duration;
        self.player.borrow_mut().resume_at = Some((id, seconds));
        self.ui.set_position_text(clock_text(seconds));
        self.ui.set_progress(if duration > 0.0 {
            (seconds / duration).min(1.0)
        } else {
            0.0
        });
    }

    /// Where the song showing will start, while it is restored and has not
    /// started yet.
    fn resume_point(&self) -> Option<(String, f32)> {
        let player = self.player.borrow();
        let current = player.queue.current().and_then(|i| i.video_id.as_ref());
        player.resume_at.clone().filter(|(at, _)| current == Some(at))
    }

    /// Where the song shown is: the place it will start at while restored,
    /// the engine's once that has opened it, the top between the two.
    pub(crate) fn place_ms(&self) -> u64 {
        let status = &self.audio.status;
        match self.resume_point() {
            Some((_, seconds)) => (seconds.max(0.0) * 1000.0) as u64,
            None if status.generation.load(Ordering::SeqCst) == self.player.borrow().generation => status.position_now_ms(),
            None => 0,
        }
    }

    /// Seeks the playing song. A restored song that has not started yet
    /// moves its start point instead.
    fn seek_to(self: &Rc<Self>, seconds: f32) {
        let ms = serde_json::json!({ "ms": (seconds.max(0.0) * 1000.0) as u64 });
        if self.party_remote("seek", ms.clone()) || self.connect_remote("seek", ms) {
            return;
        }
        match self.resume_point() {
            Some((id, _)) => self.show_resume_point(id, seconds),
            None => {
                let ms = (seconds.max(0.0) * 1000.0) as u64;
                if !self.seek_hold.move_start(ms) {
                    self.seek_hold.set(ms);
                    self.audio.seek(seconds);
                }
            }
        }
    }

    // ------------------------------------------------------ shuffle, repeat

    /// Shuffles the songs after the playing one, or puts the queue back in
    /// its old order.
    fn toggle_shuffle(self: &Rc<Self>) {
        // A Party guest's queue is the host's, to look at.
        if self.party_showing() || self.connect_remote_shuffle() {
            return;
        }
        // Tonearm DJ's picks have no order to shuffle.
        if self.player.borrow().queue.dj() {
            return;
        }
        // Off, then shuffle, then smart shuffle, then off again.
        let smart = {
            let mut player = self.player.borrow_mut();
            let smart = player.queue.shuffle() && !player.queue.smart();
            player.queue.set_smart(smart);
            smart
        };
        self.ui.set_smart_shuffle(smart);
        if smart {
            self.mix_in_suggestions();
            return;
        }
        self.take_out_suggestions();
        {
            let mut player = self.player.borrow_mut();
            // The songs queued by hand stay as they are, next; turning it
            // off puts the list's own order back.
            let on = !player.queue.shuffle();
            player.queue.set_shuffle(on, same_item);
            self.ui.set_shuffle(on);
        }
        self.rebuild_queue_model();
        self.prefetch_next();
    }

    fn cycle_repeat(self: &Rc<Self>) {
        self.repeat_to(Repeat::from_number(self.ui.get_repeat().into()).next());
    }

    /// Here, or on the device playing.
    fn repeat_to(self: &Rc<Self>, mode: Repeat) {
        if self.party_showing() || self.connect_remote_repeat(mode) {
            return;
        }
        let repeat = {
            let mut player = self.player.borrow_mut();
            player.queue.set_repeat(mode);
            player.queue.repeat
        };
        self.ui.set_repeat(repeat.number());
        if repeat == Repeat::All {
            // Autoplay's songs went, so another one may follow now.
            self.rebuild_queue_model();
            self.prefetch_next();
        }
        self.save_session();
        // Turning repeat off near the end lets the radio carry on.
        self.extend_with_radio();
    }

    /// A song played to its end: again under repeat one, the next one
    /// otherwise.
    fn track_ended(self: &Rc<Self>) {
        if self.sleeps_after_song() {
            self.sleep_done();
            return;
        }
        if self.player.borrow().queue.repeat == Repeat::One {
            let step = self.player.borrow().queue.ended();
            self.change_by("song ended, repeating").take_step(step);
        } else {
            // Through `next`, so a Party guest or a remote passes it on.
            self.change_by("song ended").next_after(None);
        }
    }

    // ---------------------------------------------------- smart shuffle

    /// Mixes songs like the queue into what is still to come, one after
    /// every few, the way smart shuffle does.
    fn mix_in_suggestions(self: &Rc<Self>) {
        let (seed, generation) = {
            let player = self.player.borrow();
            let seed = player.queue.current().cloned();
            (seed, player.queue_generation)
        };
        let Some(seed) = seed.filter(|s| s.video_id.is_some()) else {
            return;
        };
        let client = self.client.clone();
        self.api.run(move || {
            // The radio YouTube Music gives for the song or video itself.
            let id = seed.video_id.unwrap_or_default();
            let result = client.queue(Some(&id), None);
            on_ui(move |app| {
                let Ok((items, _)) = result else {
                    app.toast("Smart shuffle found no songs to add");
                    return;
                };
                {
                    let mut player = app.player.borrow_mut();
                    if player.queue_generation != generation || !player.queue.smart() {
                        return;
                    }
                    let radio = items.into_iter().filter(|i| i.video_id.is_some());
                    let picks = player.queue.smart_picks(radio, same_item);
                    player.suggested.extend(picks.iter().filter_map(|i| i.video_id.clone()));
                    // Placed as the phone places them, after the songs
                    // queued by hand.
                    player.queue.mix_in(picks);
                }
                app.rebuild_queue_model();
                app.prefetch_next();
            });
        });
    }

    /// Takes out the songs smart shuffle mixed in that are still to come.
    fn take_out_suggestions(self: &Rc<Self>) {
        let changed = {
            let mut player = self.player.borrow_mut();
            let suggested = std::mem::take(&mut player.suggested);
            // Songs played already stay.
            !suggested.is_empty()
                && player.queue.take_out(|item| item.video_id.as_ref().is_some_and(|v| suggested.contains(v)))
        };
        if changed {
            self.rebuild_queue_model();
        }
    }

    // ------------------------------------------------------- shortcuts

    fn set_volume(&self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        // The phone this computer controls keeps its volume to itself: the
        // keys leave the greyed-out bar alone.
        if !self.ui.get_connect_volume() {
            return;
        }
        self.ui.set_volume(volume);
        // A Cast device has its own volume, on its own scale, as has the
        // device Tonearm Connect controls.
        if self.cast_volume(volume) || self.connect_remote("volume", serde_json::json!({ "level": volume })) {
            return;
        }
        self.audio.volume(volume * volume);
    }

    /// A key pressed with no text box focused. Returns whether it was one
    /// of the shortcuts, the same ones Spotify uses.
    fn hotkey(self: &Rc<Self>, text: &str, control: bool, shift: bool, alt: bool) -> bool {
        use slint::platform::Key;
        let key = |k: Key| text == SharedString::from(k).as_str();
        match (control, shift, alt) {
            (false, false, false) if text == " " => self.toggle_play(),
            (false, false, false) if key(Key::Escape) => {
                if self.ui.get_video_full() {
                    self.set_video_full(false);
                } else if self.ui.get_prompt_open() {
                    self.ui.set_prompt_open(false);
                } else if self.ui.get_song_full() {
                    self.set_song_full(false);
                } else if self.ui.get_np_expanded() {
                    self.ui.set_np_expanded(false);
                } else if !self.ui.invoke_mix_escape() {
                    return false;
                }
            }
            (true, false, false) if key(Key::RightArrow) => self.change_by("keyboard").next(),
            (true, false, false) if key(Key::LeftArrow) => self.change_by("keyboard").previous(),
            (true, false, false) if key(Key::UpArrow) => self.set_volume(self.ui.get_volume() + 0.1),
            (true, false, false) if key(Key::DownArrow) => self.set_volume(self.ui.get_volume() - 0.1),
            (true, false, false) if text.eq_ignore_ascii_case("s") => self.toggle_shuffle(),
            // A hidden extra: Ctrl+6 then Ctrl+7 turns the lyrics fancy.
            (true, false, false) if text == "6" => self.fancy_key.set(Some(Instant::now())),
            (true, false, false) if text == "7" && self.fancy_key.take().is_some_and(|at| at.elapsed() < Duration::from_millis(1500)) => {
                self.toggle_fancy();
            }
            // Now playing spread over the page, or back.
            (true, false, false) if text.eq_ignore_ascii_case("e") => {
                if self.ui.get_np_expanded() {
                    self.ui.set_np_expanded(false);
                } else {
                    // Lyrics, or a closed panel, makes way for Now playing.
                    self.ui.invoke_open_big_lyrics();
                }
            }
            // The music video, or else the song, over the whole screen, or back.
            (true, false, false) if text.eq_ignore_ascii_case("f") => {
                if self.ui.get_video_full() {
                    self.set_video_full(false);
                } else if self.ui.get_song_full() {
                    self.set_song_full(false);
                } else if self.ui.get_track_video() {
                    self.set_video_full(true);
                } else {
                    self.set_song_full(true);
                }
            }
            (true, false, false) if text.eq_ignore_ascii_case("r") => self.refresh_page(),
            (true, false, false) if text.eq_ignore_ascii_case("l") || text.eq_ignore_ascii_case("k") => {
                self.set_song_full(false);
                self.ui.invoke_focus_search();
            }
            (true, true, false) if text.eq_ignore_ascii_case("m") => self.toggle_mini(),
            (false, true, true) if text.eq_ignore_ascii_case("b") => self.toggle_like(),
            (true, true, false) if text.eq_ignore_ascii_case("r") => self.cycle_repeat(),
            _ => return false,
        }
        true
    }

    /// The playing song's lyrics in fancy English, or back to as they were.
    /// The next song comes in plain.
    fn toggle_fancy(self: &Rc<Self>) {
        let (generation, found) = {
            let state = self.lyrics.borrow();
            (state.generation, state.found.clone())
        };
        let was = self.fancy.borrow_mut().take();
        if let Some((_, original)) = was.filter(|(g, _)| *g == generation) {
            self.show_lyrics(generation, Some(original));
            self.toast("Plain English again");
            return;
        }
        let Some(found) = found.filter(|_| self.ui.get_lyrics_state() == 2) else {
            self.toast("No lyrics to make fancy");
            return;
        };
        let mut fine = found.clone();
        for line in &mut fine.lines {
            line.text = fancy::fancy(&line.text);
            // The words changed, so their timings no longer fit: the line
            // lights up whole.
            line.syllables.clear();
            line.background.clear();
        }
        *self.fancy.borrow_mut() = Some((generation, found));
        self.show_lyrics(generation, Some(fine));
        self.toast("Verily, thy lyrics are now most fancy");
    }

    /// Ctrl+R, as a browser's reload: the page shown loads again,
    /// fresh from YouTube Music, not from what was kept (Home and its chips
    /// are kept for ten minutes). What plays goes on.
    fn refresh_page(self: &Rc<Self>) {
        HOME_PAGES.with(|pages| pages.borrow_mut().clear());
        self.reload_page();
    }

    // ------------------------------------------------------ sleep timer

    /// A sleep timer choice from the player, as `sleep::OPTIONS` numbers them.
    fn set_sleep(self: &Rc<Self>, choice: usize) {
        let mut timer = self.sleep.get();
        timer.pick(choice, Instant::now());
        self.set_sleep_timer(timer);
    }

    /// Starts the timer with the length typed. False when it isn't one.
    fn set_sleep_length(self: &Rc<Self>, typed: &str) -> bool {
        let Some(minutes) = sleep::parse_length(typed) else { return false };
        let mut timer = self.sleep.get();
        timer.pick_length(minutes, Instant::now());
        self.set_sleep_timer(timer);
        true
    }

    fn set_sleep_timer(self: &Rc<Self>, timer: sleep::Timer) {
        self.sleep.set(timer);
        self.audio.sleep_at(timer.stops_at());
        self.ui.set_sleep_choice(timer.choice() as i32);
        // A song armed to follow this one is called off by the next tick.
        self.sleep_tick();
    }

    /// Whether the music stops once the playing song ends.
    fn sleeps_after_song(&self) -> bool {
        self.sleep.get().stops_after(&self.player.borrow().queue)
    }

    /// Shows the time left, and pauses once it is up.
    fn sleep_tick(self: &Rc<Self>) {
        let mut timer = self.sleep.get();
        if timer.take_due(Instant::now()) {
            // A song still being found must not start after all.
            if self.ui.get_buffering() && !self.party_guest() {
                self.stop_opening();
            } else {
                self.play_hold.set(false);
                self.audio.pause();
            }
            // A Party guest listening here would be started again by the Party's next beat.
            self.party_paused_here();
            self.sleep_done();
            return;
        }
        let text = timer.text(Instant::now());
        if self.ui.get_sleep_text().as_str() != text {
            self.ui.set_sleep_text(text.into());
        }
    }

    /// Whether music plays, for the player bar and every play sign alike.
    fn show_playing(&self, playing: bool) {
        self.ui.set_playing(playing);
        self.ui.global::<Now>().set_playing(playing);
    }

    /// Whether the song showing is being opened, for the player bar and every
    /// play sign alike.
    fn show_loading(&self, loading: bool) {
        self.ui.set_buffering(loading);
        self.ui.global::<Now>().set_loading(loading);
    }

    /// Nothing plays any more, on the pages' play signs and the taskbar too:
    /// the tick only tells them when the player bar's own changes.
    fn show_stopped(&self) {
        self.show_playing(false);
        #[cfg(windows)]
        {
            if let Some(keys) = self.keys.borrow_mut().as_mut() {
                keys.playing(false);
            }
            taskbar::set_playing(false);
        }
    }

    /// The sleep timer ran out. The music has stopped or is pausing.
    fn sleep_done(self: &Rc<Self>) {
        self.sleep.set(sleep::Timer::default());
        self.audio.sleep_at(None);
        self.ui.set_sleep_choice(0);
        self.ui.set_sleep_text("".into());
        self.show_stopped();
        self.toast(sleep::STOPPED);
    }

    // ------------------------------------------------------ levelling

    fn set_levelling(&self, choice: i32) {
        let choice = choice.clamp(0, tonearm_core::settings::LEVELLING.len() as i32 - 1);
        self.levelling.set(choice);
        self.disk.run(move || {
            tonearm_core::settings::set_levelling(choice);
        });
        self.sync_settings_soon();
        let generation = self.player.borrow().generation;
        self.apply_gain(generation);
    }

    /// The gain that brings `video_id` to the chosen loudness. One while
    /// levelling is off or its loudness is not known yet.
    fn gain_for(&self, video_id: &str) -> f32 {
        let lkfs = self.loudness.borrow().get(video_id).copied();
        tonearm_core::settings::levelling_gain(self.levelling.get(), lkfs)
    }

    /// Sends the playing song's levelling gain to the engine, and looks its
    /// loudness up when that is not known yet.
    fn apply_gain(&self, generation: u64) {
        let video_id = {
            let player = self.player.borrow();
            if player.generation != generation {
                return;
            }
            player.queue.current().and_then(|i| i.video_id.clone())
        };
        let Some(video_id) = video_id else {
            return;
        };
        self.look_up_loudness(&video_id);
        self.audio.gain(generation, self.gain_for(&video_id));
    }

    /// Asks YouTube for a song's loudness in the background, once. When the
    /// answer is for the playing song, its gain is set at once.
    fn look_up_loudness(&self, video_id: &str) {
        if self.loudness.borrow().contains_key(video_id)
            || !self.loudness_asked.borrow_mut().insert(video_id.to_string())
        {
            return;
        }
        let client = self.client.clone();
        let video_id = video_id.to_string();
        self.warm.run(move || {
            let found = client.loudness(&video_id).ok().flatten();
            on_ui(move |app| {
                let Some(lkfs) = found else {
                    return;
                };
                app.loudness.borrow_mut().insert(video_id, lkfs);
                let generation = app.player.borrow().generation;
                app.apply_gain(generation);
            });
        });
    }

    // ------------------------------------------------------------ crossfade

    fn set_crossfade_choice(&self, choice: i32) {
        let seconds = CROSSFADE_CHOICES
            .get(choice.max(0) as usize)
            .copied()
            .unwrap_or(0);
        self.crossfade.set(seconds);
        self.disk.run(move || {
            tonearm_core::settings::set_crossfade_choice(choice);
        });
        self.forget_plan();
        self.sync_settings_soon();
    }

    fn set_crossfade_manual_choice(&self, choice: i32) {
        let on = choice == 1;
        self.crossfade_manual.set(on);
        self.disk.run(move || {
            tonearm_core::settings::set_crossfade_manual(on);
        });
        self.sync_settings_soon();
    }

    /// Off, Basic or Automix. Saved at once, not on the disk thread: turned
    /// on, it gets back the length it last had, which the slider shows.
    fn set_crossfade_type_choice(&self, choice: i32) {
        let seconds = tonearm_core::settings::set_crossfade_type(choice.max(0) as usize);
        self.crossfade.set(seconds);
        self.crossfade_automix.set(tonearm_core::settings::crossfade_automix());
        self.ui.set_crossfade_choice(tonearm_core::settings::crossfade_choice() as i32);
        self.forget_plan();
        self.sync_settings_soon();
    }

    /// A setting changed, so the mix into the next song is worked out again.
    fn forget_plan(&self) {
        self.planned.borrow_mut().forget();
    }

    // ------------------------------------------------------------- analysis

    /// A song's analysis, once the analyzer has been through it.
    fn analysis_of(&self, video_id: &str) -> Option<Rc<analysis::Analysis>> {
        if let Some(found) = self.analyses.borrow().get(video_id) {
            return Some(found.clone());
        }
        if self.unanalyzed.borrow().contains(video_id) {
            return None;
        }
        match library::analysis(video_id) {
            Some(found) => {
                let found = Rc::new(found);
                self.analyses.borrow_mut().insert(video_id.to_string(), found.clone());
                Some(found)
            }
            None => {
                self.unanalyzed.borrow_mut().insert(video_id.to_string());
                None
            }
        }
    }

    /// A mix is planned from a song's analysis, so one made of other audio
    /// than plays (another cut or encoding, from the community or from an
    /// earlier file) would put the song off by the same amount for the whole
    /// mix. When the length it was made of doesn't match the audio, `played_ms`
    /// long, it is dropped and worked out again from the audio that plays; the
    /// song mixes plainly until then. Once a song a run, so one that still
    /// doesn't match is not redone for ever.
    fn check_fit(self: &Rc<Self>, video_id: &str, played_ms: u64) {
        let Some(found) = self.analysis_of(video_id) else { return };
        if analysis::fits_audio(found.length, played_ms as f32 / 1000.0) || !self.refitted.borrow_mut().insert(video_id.to_string()) {
            return;
        }
        eprintln!("analysis of {video_id} is of {:.2} s, the audio {:.2} s: working it out again", found.length, played_ms as f32 / 1000.0);
        library::forget_analysis(video_id);
        tonearm_core::analysis_share::distrust(video_id);
        self.analyses.borrow_mut().remove(video_id);
        self.unanalyzed.borrow_mut().insert(video_id.to_string());
        self.forget_plan();
        if offline::saved_file(video_id).is_some() {
            analysis::request_at(video_id, analysis::Priority::Now);
        } else {
            self.analyze_now(video_id.to_string());
        }
    }

    /// The song playing and the one opened ahead to mix into, each checked
    /// once against the audio (`check_fit`): the player's token for the
    /// next, as the engine has it ready.
    fn check_fits(self: &Rc<Self>, generation: u64) {
        let status = &self.audio.status;
        let (song, next) = self.fit_checked.get();
        let stated = status.duration_ms.load(Ordering::SeqCst);
        if song != generation && stated > 0 {
            self.fit_checked.set((generation, next));
            if let Some(id) = self.playing_id() {
                self.check_fit(&id, stated);
            }
        }
        let opened = self.fade_next.borrow().as_ref().filter(|n| n.generation == generation).map(|n| (n.token, n.video_id.clone()));
        if let Some((token, id)) = opened.filter(|(token, _)| *token != next && status.prepared.load(Ordering::SeqCst) == *token) {
            self.fit_checked.set((self.fit_checked.get().0, token));
            self.check_fit(&id, status.prepared_duration_ms.load(Ordering::SeqCst));
        }
    }

    /// The analyzer started on a song.
    fn analysis_started(&self, video_id: &str) {
        if self.ui.get_header().mixing {
            self.refresh_waiting_rows(Some(video_id));
        }
    }

    /// The analyzer got a little further with a song.
    fn analysis_step(&self) {
        if self.ui.get_header().mixing {
            self.refresh_waiting_rows(None);
        }
    }

    /// The analyzer finished a song, or gave up on it.
    /// The playing song's tempo and key for the player bar, read from the
    /// same summary the track lists use.
    fn show_tempo_key(&self) {
        let found = self.playing_id().and_then(|id| library::summaries(&[id.clone()]).remove(&id));
        let (bpm, camelot) = found.as_ref().map(library::Summary::shown).unwrap_or_default();
        let bpm = if bpm.is_empty() { bpm } else { format!("{bpm} BPM") };
        self.ui.set_track_key_color(mixing::key_color(&camelot));
        self.ui.set_track_bpm(bpm.into());
        self.ui.set_track_camelot(camelot.into());
    }

    fn analysis_ready(&self, video_id: &str) {
        self.unanalyzed.borrow_mut().remove(video_id);
        self.show_tempo_key();
        self.queue_tempos.borrow_mut().remove(video_id);
        self.load_queue_tempos();
        // The mix may now be beat matched.
        let involved = self.planned.borrow().involves(video_id);
        if involved {
            self.forget_plan();
        }
        self.editor_analysis_ready(video_id);
        let id = video_id.to_string();
        on_ui(move |app| app.mix_wait_settled(&id));
        if self.ui.get_header().mixing {
            self.refresh_waiting_rows(Some(video_id));
        }
    }

    fn playing_id(&self) -> Option<String> {
        let player = self.player.borrow();
        player.queue.current()?.video_id.clone()
    }

    // ------------------------------------------------------------ crossfade

    /// The queue position and video id of the song the playing one runs
    /// into at its end, when that can be a crossfade. Never under repeat
    /// one, where the song plays again.
    pub(crate) fn crossfade_target(&self) -> Option<(usize, String)> {
        // The sleep timer stops after this song, so nothing follows it.
        if self.sleeps_after_song() {
            return None;
        }
        let player = self.player.borrow();
        // The same choice `next` makes, never under repeat one.
        let next = player.queue.follows()?;
        let video_id = player.queue.items().get(next)?.video_id.clone()?;
        Some((next, video_id))
    }


    /// Whether the queue was started from a playlist with mix mode on.
    fn mix_mode(&self) -> bool {
        self.mixes(&self.playing_from.borrow().key)
    }

    /// Whether a queue from `key` plays mixed.
    fn mixes(&self, key: &str) -> bool {
        key == tonearm_connect::CONNECT_MIX_KEY || self.mixed_playlists.borrow().contains(key)
    }

    /// How the playing song runs into the next one: gapless, a Basic or
    /// Automix crossfade (mixes in its Experimental style), or a mix in a
    /// playlist with mix mode on or an editor preview, which mix even with
    /// crossfade off. Gapless into a song whose mix is off for this play.
    fn mixing(&self) -> next_song::Mixing {
        if !self.in_preview() && self.mix_skipped() {
            return next_song::Mixing::Gapless;
        }
        let mix = self.mix_mode() || self.in_preview();
        next_song::mixing(self.crossfade.get(), self.crossfade_automix.get(), mix)
    }

    /// The transition from `from` into `to`: one being previewed from the
    /// editor, the one chosen by hand, or Auto's pick for the two songs.
    fn transition_settings(&self, from: &str, to: &str) -> transition::Settings {
        let out = self.analysis_of(from);
        let inn = self.analysis_of(to);
        let preview = self
            .previewing
            .borrow()
            .as_ref()
            .filter(|(a, b, _)| a == from && b == to)
            .map(|(_, _, settings)| *settings);
        transition::settings_between(from, to, true, out.as_deref(), inn.as_deref(), preview)
    }

    /// The mix from the playing song into the next one. Beat matched once
    /// both songs are analyzed, usually soon after the song starts, as the
    /// next one is fetched ahead. Kept until the songs or a setting change.
    fn mix_plan(&self, next_id: &str, duration: f32) -> Option<(transition::Settings, mix::Transition)> {
        let m = self.mixing();
        if m == next_song::Mixing::Gapless {
            return None;
        }
        let playing = self.playing_id()?;
        // A plan about to play is kept, not swapped (see `plan_at`).
        let position = self.audio.status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        // A preview plays the mix as drawn, never fitted into the time left:
        // `preview_realign` moves the song to just before it instead.
        let preview_start = self.preview_start(&playing, next_id);
        let position = preview_start.map_or(position, |start| position.min(start));
        self.planned.borrow_mut().plan_at(&playing, next_id, m, Some((position, duration)), || {
            let out = self.analysis_of(&playing);
            let inn = self.analysis_of(next_id);
            let preview = self
                .previewing
                .borrow()
                .as_ref()
                .filter(|(from, to, _)| from == &playing && to == next_id)
                .map(|(_, _, settings)| *settings);
            let saved = next_song::saved_for(m, &playing, next_id, preview.is_some());
            // A mix keeps two voices apart once the songs' synced lyrics are
            // in; asked for now, they plan the mix again as they come.
            if m.is_mix() {
                let player = self.player.borrow();
                let items = player.queue.items();
                for id in [playing.as_str(), next_id] {
                    if let Some(item) = items.iter().find(|i| i.video_id.as_deref() == Some(id)) {
                        let (artist, seconds) = credits(item);
                        tonearm_core::vocals::prefetch(&self.client, id, &item.title, &artist, seconds);
                    }
                }
            }
            let voices = tonearm_core::transition::Voices::of(&playing, next_id);
            let pair = next_song::Pair { out: out.as_deref(), inn: inn.as_deref(), saved, preview, voices: Some(&voices) };
            if preview_start.is_some() {
                next_song::plan_next(m, &pair, duration)
            } else {
                next_song::plan_next_at(m, &pair, duration, position)
            }
        })
    }

    /// Keeps the mix starting into `next_id` as the last one heard, for
    /// Report last mix, and counts it.
    fn note_mix(&self, next_id: &str, plan: &mix::Transition) {
        let Some(from) = self.playing_id() else { return };
        let m = self.mixing();
        let settings = if m.is_mix() { self.planned.borrow().settings(&from, next_id) } else { None };
        let player = self.player.borrow();
        let items = player.queue.items();
        let side = |id: &str| {
            let item = items.iter().find(|i| i.video_id.as_deref() == Some(id));
            tonearm_core::mix_report::Side {
                video_id: id.to_string(),
                title: item.map(|i| i.title.clone()).unwrap_or_default(),
                artist: item.map(|i| credits(i).0).unwrap_or_default(),
            }
        };
        tonearm_core::mix_report::started(side(&from), side(next_id), settings, plan);
    }

    /// What the shine on the seek bar covers at `position` seconds of the
    /// playing song: what is left of the mix it came in on, then where the
    /// mix into the next song will really start and end. None when neither.
    fn mix_span(&self, duration: f32, position: f32) -> Option<(f32, f32)> {
        let next = self
            .crossfade_target()
            .and_then(|(_, next_id)| self.mix_plan(&next_id, duration))
            .and_then(|(_, plan)| next_song::mix_span_at(duration, position, &plan));
        let current = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
        let mixing_in = self
            .mix_in
            .borrow()
            .as_ref()
            .filter(|(id, _)| current.as_ref() == Some(id))
            .map(|(_, span)| *span);
        next_song::seek_band(position, mixing_in, next)
    }

    /// Called each tick while a song plays. Opens the next song ahead of
    /// the mix, and once the playing song reaches it, mixes into it, as
    /// core's `next_song::decide` says. Returns whether it moved on to the
    /// next song.
    ///
    /// If the next song is not open in time, nothing happens here: the
    /// song ends and the next one starts the usual way.
    fn crossfade_check(self: &Rc<Self>, generation: u64, duration: f32) -> bool {
        let target = self.crossfade_target();
        let status = &self.audio.status;
        // Where a seek is going, not the place before it, which could be
        // where the mix starts.
        let position = self.seek_hold.heading(status.position_ms.load(Ordering::SeqCst)) as f32 / 1000.0;
        // Before the mix is planned from them.
        self.check_fits(generation);
        // Both songs analyzed ahead of everything else, even streamed:
        // taken as soon as their download is whole. Songs only.
        if self.mixing().is_mix() {
            let player = self.player.borrow();
            let song_id = |item: Option<&Item>| item.filter(|i| !innertube::is_video(i)).and_then(|i| i.video_id.clone());
            let playing = song_id(player.queue.current());
            let next = target.as_ref().and_then(|(index, _)| song_id(player.queue.items().get(*index)));
            drop(player);
            if let Some(id) = playing {
                analysis::want_soon(&id, analysis::Priority::Playing);
            }
            if let Some(id) = next {
                analysis::want_soon(&id, analysis::Priority::Next);
            }
        }
        let planned = match (&target, duration > 0.0) {
            (Some((_, video_id)), true) => self.mix_plan(video_id, duration),
            _ => None,
        };
        let opened = target.as_ref().and_then(|(index, video_id)| {
            self.fade_next
                .borrow()
                .as_ref()
                .filter(|n| n.generation == generation && n.index == *index && &n.video_id == video_id)
                .map(|n| (n.token, n.duration, n.armed))
        });
        let next = match opened {
            Some((token, _, armed)) => {
                next_song::Next::of(true, status.prepared.load(Ordering::SeqCst) == token, armed)
            }
            None => next_song::Next::Closed,
        };
        let tick = next_song::Tick {
            position,
            duration,
            mixing: self.mixing(),
            follows: target.is_some(),
            plan: planned.as_ref(),
            next,
        };
        match next_song::decide(&tick) {
            next_song::Action::Wait => false,
            // Nothing should follow any more, as under repeat one.
            next_song::Action::Drop => {
                if self.fade_next.borrow_mut().take().is_some_and(|n| n.armed) {
                    self.audio.unfollow();
                }
                false
            }
            next_song::Action::Prepare => {
                // A song lined up to follow gaplessly that isn't next any
                // more (taken out, moved) must not still start.
                if self.fade_next.borrow_mut().take().is_some_and(|n| n.armed) {
                    self.audio.unfollow();
                }
                if let Some((index, video_id)) = target {
                    self.prepare_next(generation, index, video_id);
                }
                false
            }
            // The engine starts the next song the moment this one ends, and
            // `tick` catches up when it has.
            next_song::Action::Follow => {
                if let (Some((_, video_id)), Some((token, _, _))) = (target, opened) {
                    self.look_up_loudness(&video_id);
                    self.audio.follow(token, self.gain_for(&video_id));
                    if let Some(next) = self.fade_next.borrow_mut().as_mut() {
                        next.armed = true;
                    }
                }
                false
            }
            next_song::Action::Start { plan, show_mix } => {
                let (Some((index, video_id)), Some((token, next_duration, _))) = (target, opened) else {
                    return false;
                };
                self.note_mix(&video_id, &plan);
                *self.mix_in.borrow_mut() = self.mixing().is_mix().then(|| (video_id, next_song::mix_in_span(&plan)));
                self.change_by("mixed on").crossfade_into(index, token, plan, next_duration, show_mix);
                true
            }
        }
    }

    /// Loads the next song's big cover into the cache ahead, so it is sharp
    /// from the moment that song starts. Fetched once, so cheap to repeat.
    fn warm_next_cover(self: &Rc<Self>) {
        let thumb = {
            let player = self.player.borrow();
            let Step::Play(index) = player.queue.next() else { return };
            player.queue.items().get(index).map(|item| item.thumb.clone())
        };
        if let Some(thumb) = thumb {
            self.thumb(&thumb, 1200, Target::Warm);
        }
    }

    /// Opens the song at `index` in the audio engine, ready to fade in.
    fn prepare_next(self: &Rc<Self>, generation: u64, index: usize, video_id: String) {
        self.warm_next_cover();
        let token = self.fade_token.get() + 1;
        self.fade_token.set(token);
        *self.fade_next.borrow_mut() = Some(FadeNext {
            token,
            generation,
            index,
            video_id: video_id.clone(),
            duration: 0.0,
            armed: false,
        });
        // Songs only, as when one plays.
        if offline::local_file(&video_id).is_some() && self.player.borrow().queue.items().get(index).is_some_and(|i| !innertube::is_video(i)) {
            analysis::request_at(&video_id, analysis::Priority::Next);
        }
        self.open_song(video_id, token, 0.0, move |app, duration| {
            let mut next = app.fade_next.borrow_mut();
            let next = next.as_mut().filter(|n| n.token == token);
            next.map(|n| n.duration = duration).is_some()
        });
    }

    /// Opens `video_id` from `from` seconds in beside the song playing, as
    /// `token` in the audio engine. `wanted` is told its length once its
    /// stream is found, and whether it still is.
    fn open_song(&self, video_id: String, token: u64, from: f64, wanted: impl FnOnce(&Rc<App>, f32) -> bool + Send + 'static) {
        if let Some(path) = offline::local_file(&video_id) {
            self.audio.prepare_at(audio::Input::File(path), token, from);
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        self.play.run(move || {
            // Usually at once: `prefetch_next` got the link when the
            // playing song started.
            let result = resolver.resolve(&video_id);
            on_ui(move |app| match result {
                Ok(stream) if wanted(app, stream.duration) => {
                    tonearm_core::play_status::streams_from(&video_id, &stream.url);
                    let input = audio::Input::Http { url: stream.url, headers: stream.headers, cache_as: Some(video_id) };
                    app.audio.prepare_at(input, token, from);
                }
                Ok(_) => {}
                // Whoever asked still waits, so it is not tried again every
                // tick.
                Err(message) => eprintln!("opening the next song: {message}"),
            });
        });
    }

    /// Mixes into the prepared song at `index` by `plan`. The player, Now
    /// playing, lyrics and media keys switch to it as the mix starts, the
    /// same way as when a song starts.
    fn crossfade_into(self: &Rc<Self>, index: usize, token: u64, plan: mix::Transition, duration: f32, show_mix: bool) {
        let seconds = plan.length as f32;
        let songs = {
            let player = self.player.borrow();
            let id = |item: Option<&Item>| item.and_then(|i| i.video_id.clone()).unwrap_or_default();
            [id(player.queue.current()), id(player.queue.items().get(index))]
        };
        self.fade_out_under(songs, seconds, show_mix, || {
            self.moved_on(index, duration, |app, generation| {
                app.audio.crossfade(token, generation, plan);
            });
        });
    }

    /// Goes over to the next song by `change`, the one on show staying to
    /// fade out for `seconds` as its sound does, here or on the device this
    /// one shows, its Canvas, moving cover or video still playing. `songs`
    /// are the two's ids.
    fn fade_out_under(&self, songs: [String; 2], seconds: f32, show_mix: bool, change: impl FnOnce()) {
        let ui = &self.ui;
        ui.set_fade_title(ui.get_track_title());
        ui.set_fade_artist(ui.get_track_artist());
        ui.set_fade_art(ui.get_track_art());
        ui.set_fade_thumb(ui.get_track_thumb());
        ui.set_fade_has_art(ui.get_track_has_art());
        // Shown as it is now, whole on black or filling the cover.
        ui.set_fade_square(ui.get_video_square() && ui.get_track_video());
        // The mix animation, for a mix long enough to show it, has the
        // expanded view's moving cover in place of a Canvas.
        let pair = show_mix && seconds >= 2.0;
        let swaps = pair && ui.get_track_canvas() && ui.get_track_motion_on();
        ui.set_fade_canvas(if swaps { ui.get_track_motion() } else { Image::default() });
        ui.set_fade_canvas_on(swaps);
        // Fullscreen draws only the expanded view's picture. Where that has a
        // clip of its own, only that one may draw the cover going out.
        let wide_shows = (swaps || ui.get_video_full()) && !self.canvas.borrow().as_ref().is_some_and(|m| m.wide);
        ui.set_fade_motion(if wide_shows { ui.get_wide_motion() } else { ui.get_track_motion() });
        let motion_on = if wide_shows { ui.get_wide_motion_on() } else { ui.get_track_motion_on() };
        let cover = self.cover.borrow_mut().take();
        let next = self.player.borrow().queue.items().iter().find(|i| i.video_id.as_deref() == Some(songs[1].as_str())).cloned();
        let [canvas_stays, wide_stays] = self.clips_kept(next.and_then(|next| self.clip_plan(&next)).as_ref());
        let (mut panel, mut wide) = (None, None);
        if !canvas_stays {
            panel = self.canvas.borrow_mut().take();
            ui.set_track_canvas(false);
        }
        if !wide_stays {
            wide = self.wide.borrow_mut().take();
            ui.set_wide_motion_on(canvas_stays && ui.get_wide_motion_on());
        }
        // The one not on show ends with its song.
        let (canvas, shared) = if wide_shows { (wide, wide_stays) } else { (panel, canvas_stays) };
        if let Some(clip) = canvas.as_ref().filter(|_| swaps) {
            clip.clip.paused.store(false, Ordering::SeqCst);
        }
        let found = tonearm_core::library::summaries(&songs);
        let [video_id, next_id] = songs;
        let songs = (found.get(&video_id).copied(), found.get(&next_id).copied());
        change();
        // The new song's moving cover starts blank, so the old one's last
        // frame never shows on the cover coming in while it fades.
        if !canvas_stays {
            ui.set_track_motion(Image::default());
            if pair && !wide_stays && !ui.get_video_full() {
                ui.set_wide_motion(Image::default());
            }
        }
        // After the move, which ends any crossfade still going.
        *self.outgoing.borrow_mut() = Some(Outgoing {
            cover,
            canvas,
            shared,
            video_id,
            started: Instant::now(),
            until: Instant::now() + Duration::from_secs_f32(seconds),
            mix: show_mix,
            songs,
        });
        self.ui.set_fade_motion_on(motion_on);
        // The mix animation is for mixes. A plain crossfade just fades.
        if show_mix {
            self.ui.invoke_begin_crossfade(seconds);
        }
    }

    /// The engine started the armed next song gaplessly. Moves the player
    /// on to it, as a crossfade would.
    fn followed(self: &Rc<Self>, token: u64) {
        let next = self.fade_next.borrow().as_ref().filter(|n| n.token == token).map(|n| (n.index, n.duration));
        let Some((index, duration)) = next else {
            return;
        };
        // Played to its end: the engine's clock is the new song's already.
        self.dj_over(1.0, 1.0);
        self.moved_on(index, duration, |app, generation| app.audio.adopt(generation));
    }

    /// Shows the song at `index`, which `start` has just begun playing
    /// under its new generation, and gets the one after it ready.
    fn moved_on(self: &Rc<Self>, index: usize, duration: f32, start: impl FnOnce(&Rc<Self>, u64)) {
        self.fade_next.borrow_mut().take();
        let Some((_, generation)) = self.show_track(index) else {
            return;
        };
        start(self, generation);
        // Playing all along: the button never shows Play in between.
        self.show_playing(self.audio.status.state.load(Ordering::SeqCst) == audio::PLAYING);
        self.apply_gain(generation);
        if duration > 0.0 {
            self.player.borrow_mut().duration = duration;
            self.ui.set_duration_text(clock_text(duration));
        }
        self.save_session();
        self.extend_with_radio();
        self.prefetch_next();
    }

    /// Gets a song's stream link in the background, so playing it starts
    /// at once. YouTube's wait on a fresh link counts from when it was
    /// given out, so getting it early hides that wait too. Skips songs
    /// saved on this computer, and gives up when enough are already going.
    pub(crate) fn warm_link(&self, video_id: String) {
        if offline::local_file(&video_id).is_some() {
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        {
            let mut warming = self.warming.borrow_mut();
            if warming.len() >= WARM_AT_ONCE || !warming.insert(video_id.clone()) {
                return;
            }
        }
        self.warm.run(move || {
            // Cached, so a link already got returns at once.
            resolver.prefetch(&video_id);
            on_ui(move |app| {
                app.warming.borrow_mut().remove(&video_id);
            });
        });
    }

    /// The mouse rests on a song on the page: it is likely to be played.
    fn item_rested(&self, id: usize) {
        let item = self.page.borrow().items.get(id).cloned();
        // A video plays as its album song, which takes a lookup to find.
        // Albums and playlists play from their first song once opened.
        if let Some(item) = item.filter(|i| !innertube::is_video(i)) {
            if let Some(video_id) = item.video_id {
                self.warm_link(video_id);
            }
        }
    }

    /// Fetches the next track into the offline cache in the background, so
    /// skipping to it, or reaching it, starts at once. With the cache off,
    /// it still resolves the stream link to skip the lookup's wait.
    fn prefetch_next(self: &Rc<Self>) {
        self.dj_check();
        // A music video next that wouldn't show is swapped for its song
        // first, well before a crossfade or a gapless start opens it.
        // The song that follows, as `next` picks it: the first again at the
        // end under repeat all.
        let next_index = self.crossfade_target().map(|(n, _)| n).unwrap_or(self.player.borrow().queue.index() + 1);
        if self.swap_for_song(next_index, |app| app.prefetch_next()) {
            return;
        }
        let (playing, next, after) = {
            let player = self.player.borrow();
            let id = |n: usize| player.queue.items().get(n).and_then(|item| item.video_id.clone());
            (player.queue.current().and_then(|i| i.video_id.clone()), id(next_index), id(next_index + 1))
        };
        // A song taken out or moved back stops downloading, and loses its
        // place at the front of the analyzer, so the song next now isn't
        // kept waiting behind it.
        let keep: Vec<&str> = [playing.as_deref(), next.as_deref()].into_iter().flatten().collect();
        offline::keep_ahead(&keep);
        analysis::keep_soon(&keep);
        // The song after next only gets its link, which costs no download.
        if let Some(video_id) = after {
            self.warm_link(video_id);
        }
        let Some(video_id) = next else {
            return;
        };
        let song = self.player.borrow().queue.items().get(next_index).cloned();
        if let Some(song) = song {
            self.warm_panel(song);
        }
        self.look_up_loudness(&video_id);
        if offline::cache_limit_mb() > 0 {
            self.cache_ahead(video_id);
        } else if let Some(resolver) = self.resolver.clone() {
            self.for_song(move || resolver.prefetch(&video_id));
        }
    }

    /// Gets what Now playing shows of the song up next, so its lyrics, play
    /// count, artist and credits are there as it starts.
    fn warm_panel(&self, song: Item) {
        self.services.send(services::Event::Next(service_track(&song, 0.0, 0.0)));
        if self.clip_plan(&song).is_none() && !(innertube::wide_art(&song) && tonearm_core::settings::videos() != tonearm_core::settings::VIDEOS_OFF) {
            self.find_clips(&song, |_, _| {});
        }
        // Not a video's lyrics: lining those up fetches the video and its
        // song whole.
        if !innertube::wide_art(&song) {
            let (client, song) = (self.client.clone(), song.clone());
            self.for_song(move || {
                let (artist, seconds) = credits(&song);
                lyrics::prepare(&client, &lyrics_query(&song, &artist, seconds));
            });
        }
        let (client, http, cookie) = (self.client.clone(), self.http.clone(), self.settings.borrow().spotify_cookie.clone());
        self.for_song(move || {
            let pictures = now_panel::prepare(&client, &http, &cookie, &song);
            on_ui(move |app| {
                if let Some(url) = pictures.artist {
                    app.whole_thumb(&url, artist_about::PICTURE_WIDTH, Target::Warm);
                }
                for url in &pictures.people {
                    app.thumb(url, CREDIT_PICTURE, Target::Warm);
                }
            });
        });
    }

    fn load_cover(self: &Rc<Self>, title: &str, artist: &str, generation: u64) {
        let Some(url) = motion::lookup(title, artist) else {
            return;
        };
        let http = self.http.clone();
        self.art.run_in(u64::MAX, move || {
            let Some(frames) = motion::fetch(&http, &url) else {
                return;
            };
            on_ui(move |app| {
                if app.player.borrow().generation == generation {
                    *app.cover.borrow_mut() = Some(Cover {
                        generation,
                        frames,
                        index: 0,
                        due: Instant::now(),
                    });
                }
            });
        });
    }

    /// Finds what each view shows for the cover, as Settings say: the
    /// track's Spotify Canvas, or the album's moving cover from Apple Music,
    /// or the still cover. Each view falls back to the still cover when its
    /// clip cannot be had. A clip both views show plays once for both.
    fn load_canvas(self: &Rc<Self>, generation: u64) {
        self.find_other_version(generation);
        self.ui.set_video_coming(false);
        // A music video, as Settings > Music videos allow on this
        // connection, plays in place of everything else. A song plays its
        // Canvas or moving cover as before.
        let video = {
            let player = self.player.borrow();
            player.queue.current().filter(|i| innertube::wide_art(i)).and_then(|i| i.video_id.clone())
        };
        let videos = tonearm_core::settings::videos();
        if let (Some(video_id), Some(resolver)) = (video, self.resolver.clone()) {
            if videos != tonearm_core::settings::VIDEOS_OFF {
                self.ui.set_video_coming(true);
                // A song reached in full screen starts as tall as the view,
                // as `set_video_full` makes it when full screen is entered.
                let full = self.ui.get_video_full();
                self.for_song(move || {
                    let allowed = tonearm_core::settings::videos_now(videos, music_video::metered());
                    let stream = if !allowed {
                        None
                    } else if full {
                        Some(resolver.resolve_video_up_to(&video_id, resolver::FULLSCREEN_HEIGHT))
                    } else {
                        Some(resolver.resolve_video(&video_id, false))
                    };
                    on_ui(move |app| {
                        if app.player.borrow().generation != generation {
                            return;
                        }
                        app.ui.set_video_coming(matches!(stream, Some(Ok(_))));
                        match stream {
                            Some(Ok(stream)) => app.start_video(stream, generation),
                            Some(Err(message)) => eprintln!("music video: {message}"),
                            None => {}
                        }
                    });
                });
                return;
            }
        }
        let Some(item) = self.player.borrow().queue.current().cloned() else { return };
        if let Some(plan) = self.clip_plan(&item) {
            self.show_plan(plan);
            return;
        }
        self.find_clips(&item, move |app, clips| {
            if app.player.borrow().generation == generation {
                app.show_clips(clips);
            }
        });
    }

    /// Plays the clip at `path`, `width` pixels wide, in the views asked for,
    /// starting `from` into it.
    fn start_clip(self: &Rc<Self>, path: std::path::PathBuf, width: u32, panel: bool, wide: bool, from: Duration) -> Motion {
        let id = self.clips.get() + 1;
        self.clips.set(id);
        let clip = canvas::Clip::play_at(
            path.clone(),
            width,
            false,
            from,
            move |pixels, _blur| {
                on_ui(move |app| {
                    let live = |slot: &RefCell<Option<Motion>>| slot.borrow().as_ref().is_some_and(|m| m.id == id);
                    if live(&app.canvas) || live(&app.wide) {
                        let image = Image::from_rgba8(pixels);
                        let shared = app.outgoing.borrow().as_ref().is_some_and(|o| o.shared);
                        if shared && if app.ui.get_video_full() || app.ui.get_fade_canvas_on() { wide } else { panel } {
                            app.ui.set_fade_motion(image.clone());
                            app.ui.set_fade_motion_on(true);
                        }
                        if panel {
                            app.ui.set_track_motion(image.clone());
                            app.ui.set_track_motion_on(true);
                        }
                        if wide {
                            app.ui.set_wide_motion(image);
                            app.ui.set_wide_motion_on(true);
                        }
                    } else if app.outgoing.borrow().as_ref().and_then(|o| o.canvas.as_ref()).is_some_and(|m| m.id == id) {
                        // Fading out under the next song.
                        app.ui.set_fade_motion(Image::from_rgba8(pixels));
                        app.ui.set_fade_motion_on(true);
                    }
                })
            },
            move |message| {
                eprintln!("canvas: {message}");
                // Back to the still cover in the views it showed in.
                on_ui(move |app| {
                    for slot in [&app.canvas, &app.wide] {
                        if slot.borrow().as_ref().is_some_and(|m| m.id == id) {
                            slot.borrow_mut().take();
                            if panel {
                                app.ui.set_track_motion_on(false);
                            }
                            if wide {
                                app.ui.set_wide_motion_on(false);
                            }
                        }
                    }
                });
            },
        );
        Motion { id, clip, path, width, panel, wide }
    }

    /// Settings' list of what shows for the cover: those in use, the still
    /// cover, the heading over those not used, and those.
    fn cover_slots(&self) -> Vec<Option<CoverKind>> {
        let order = self.cover_order.borrow();
        let unused = [CoverKind::Canvas, CoverKind::Animated].into_iter().filter(|kind| !order.contains(kind));
        order.iter().copied().map(Some).chain([None, None]).chain(unused.map(Some)).collect()
    }

    fn show_cover_order(&self) {
        let slots = self.cover_slots();
        let still = slots.iter().position(Option::is_none);
        let rows: Vec<CoverSlot> = slots
            .iter()
            .enumerate()
            .map(|(at, slot)| {
                let (kind, title) = match slot {
                    Some(CoverKind::Canvas) => (0, "Spotify Canvas"),
                    Some(CoverKind::Animated) => (1, "Animated cover"),
                    None if Some(at) == still => (2, "Static cover"),
                    None => (3, "Not used"),
                };
                CoverSlot { kind, title: title.into() }
            })
            .collect();
        let used: Vec<&str> = rows.iter().take_while(|row| row.kind != 3).map(|row| row.title.as_str()).collect();
        self.ui.set_cover_summary(used.join(", ").into());
        self.ui.set_cover_slots(ModelRc::new(VecModel::from(rows)));
    }

    /// Settings' list had row `from` dragged to `to`. What is under the
    /// still cover is not used.
    fn move_cover(self: &Rc<Self>, from: usize, to: usize) {
        let mut slots = self.cover_slots();
        if from >= slots.len() || slots[from].is_none() {
            return;
        }
        let held = slots.remove(from);
        slots.insert(to.min(slots.len()), held);
        let order: Vec<CoverKind> = slots.into_iter().map_while(|slot| slot).collect();
        if order == *self.cover_order.borrow() {
            return;
        }
        self.disk.run({
            let order = order.clone();
            move || tonearm_core::settings::save_cover_order(&order)
        });
        self.set_cover_order(order);
        self.sync_settings_soon();
    }

    /// Shows the order, and starts the playing song's clips again to match.
    fn set_cover_order(self: &Rc<Self>, order: Vec<CoverKind>) {
        *self.cover_order.borrow_mut() = order;
        self.show_cover_order();
        self.restart_canvas();
    }

    /// Stops what plays in the cover's place and starts the playing song's
    /// again, as Settings now say.
    fn restart_canvas(self: &Rc<Self>) {
        self.stop_canvas();
        let generation = self.player.borrow().generation;
        self.load_canvas(generation);
    }

    /// Settings > Music videos: off, Wi-Fi only or always.
    fn set_videos_choice(self: &Rc<Self>, choice: i32) {
        let choice = tonearm_core::settings::set_videos(choice);
        self.ui.set_videos_choice(choice);
        self.sync_settings_soon();
        self.restart_canvas();
    }

    /// How wide to decode a moving cover for the size it is drawn at, in
    /// pixels: the expanded Now playing's cover is about four fifths of the
    /// window's short side, the side panel's a fixed share of the screen's
    /// scale. Never under `floor` (small views keep their cost), never over
    /// `ceil` (the source's own size). Fixed once a clip starts.
    fn cover_width(&self, floor: u32, ceil: u32) -> u32 {
        let window = self.ui.window();
        let size = window.size();
        let drawn = if self.ui.get_np_expanded() {
            size.width.min(size.height) as f32 * 0.8
        } else {
            360.0 * window.scale_factor()
        };
        (drawn as u32).clamp(floor, ceil.max(floor)) & !1
    }

    /// Plays a music video in the cover's place in both views, in step
    /// with the song of `generation`, and gives the cover the video's shape
    /// once its first frame is in.
    fn start_video(self: &Rc<Self>, stream: resolver::Stream, generation: u64) {
        *self.video.borrow_mut() = Some((stream.clone(), generation));
        self.ui.set_track_canvas(false);
        // The cover's size, or as big as the stream goes over the whole screen.
        let width = if self.ui.get_video_full() { 1920 } else { self.cover_width(640, 1280) };
        let id = self.clips.get() + 1;
        self.clips.set(id);
        let status = self.audio.status.clone();
        let remote_time = self.remote_time.clone();
        let last_heard: Mutex<Option<(u64, Instant)>> = Mutex::new(None);
        // What is heard: the mixer's place, less a Cast's delay. While a
        // Party guest or a Tonearm Connect remote, the other device's place,
        // run on from the last tick (a stale one, over 2 s, counts as none).
        let clock: music_video::Clock = Box::new(move || {
            let remote = *remote_time.lock().unwrap();
            if let Some(RemoteTime { ms, playing, at, .. }) = remote.filter(|r| r.generation == generation) {
                let since = at.elapsed().as_millis() as u64;
                let heard = if playing { ms + since } else { ms };
                *last_heard.lock().unwrap() = Some((heard, Instant::now()));
                return (since < 2000).then_some((heard, playing));
            }
            if remote.is_none() && status.generation.load(Ordering::SeqCst) == generation {
                let heard = status.position_now_ms().saturating_sub(status.lag_ms.load(Ordering::SeqCst));
                *last_heard.lock().unwrap() = Some((heard, Instant::now()));
                return Some((heard, status.state.load(Ordering::SeqCst) == audio::PLAYING));
            }
            // The device playing has moved on to the next song, as at a mix: this
            // one is still heard fading out, at its own pace, until the
            // player lets the video go.
            let (heard, at) = (*last_heard.lock().unwrap())?;
            Some((heard + at.elapsed().as_millis() as u64, true))
        });
        // Known from the last time it played: the cover takes the video's
        // look at once.
        let known = self.playing_id().and_then(|song| SQUARE_VIDEOS.with(|s| s.borrow().get(&song).copied()));
        self.ui.set_video_square(known.unwrap_or(false));
        let told = std::sync::atomic::AtomicBool::new(known.is_some());
        let waiting = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let clip = music_video::play(
            stream.url,
            stream.headers,
            width,
            clock,
            move |pixels, _blur| {
                // Looked at until a frame tells, which the first bright one does.
                let square = if told.load(Ordering::Relaxed) {
                    None
                } else {
                    let square = music_video::square_cover(&pixels);
                    if square.is_some() {
                        told.store(true, Ordering::Relaxed);
                    }
                    square
                };
                // One frame waits for the window at a time: while it is
                // still drawing the last, a new one is dropped rather than
                // queued, or a big picture backs up and the video freezes.
                if waiting.swap(true, Ordering::AcqRel) && square.is_none() {
                    return;
                }
                let waiting = waiting.clone();
                on_ui(move |app| {
                    waiting.store(false, Ordering::Release);
                    if app.canvas.borrow().as_ref().is_some_and(|m| m.id == id) {
                        // Here: the one it took over from can stop.
                        app.handover.borrow_mut().take();
                    } else if !app.handover.borrow().as_ref().is_some_and(|m| m.id == id) {
                        // The song going out under a mix keeps playing in its
                        // cover until it has faded.
                        let fading = app.outgoing.borrow().as_ref().and_then(|o| o.canvas.as_ref()).is_some_and(|m| m.id == id);
                        if fading {
                            app.ui.set_fade_motion(Image::from_rgba8(pixels));
                        }
                        return;
                    }
                    if let Some(square) = square {
                        app.ui.set_video_square(square);
                        if let Some(song) = app.playing_id() {
                            SQUARE_VIDEOS.with(|s| s.borrow_mut().insert(song, square));
                        }
                    }
                    let image = Image::from_rgba8(pixels);
                    // Under fullscreen the side panel's cover can't be seen;
                    // leaving it saves drawing every frame twice.
                    // Except through a mix, whose pair the screen draws too.
                    if !app.ui.get_video_full() || app.outgoing.borrow().is_some() {
                        app.ui.set_track_motion(image.clone());
                    }
                    app.ui.set_track_motion_on(true);
                    app.ui.set_wide_motion(image);
                    app.ui.set_wide_motion_on(true);
                    app.ui.set_track_video(true);
                })
            },
            move |message| {
                eprintln!("music video: {message}");
                on_ui(move |app| {
                    if app.canvas.borrow().as_ref().is_some_and(|m| m.id == id) {
                        app.ui.set_video_coming(false);
                        app.stop_canvas();
                    }
                });
            },
        );
        self.wide.borrow_mut().take();
        let before = self.canvas.borrow_mut().replace(Motion { id, clip, path: Default::default(), width: 0, panel: true, wide: true });
        *self.handover.borrow_mut() = before;
    }

    /// Looks for the playing song's other version on a worker (a song's
    /// music video, or a video's song), for the Song | Video switch over
    /// the cover. The switch shows once one is found.
    fn find_other_version(self: &Rc<Self>, generation: u64) {
        let Some(item) = self.player.borrow().queue.current().cloned() else { return };
        self.ui.set_track_is_video(innertube::wide_art(&item));
        self.show_video_info(&item, generation);
        if let Some(known) = tonearm_core::song_version::known_counterpart(&item) {
            self.ui.set_track_other(known.is_some());
            return;
        }
        self.ui.set_track_other(false);
        let client = self.client.clone();
        self.for_song(move || {
            let found = tonearm_core::song_version::counterpart(&client, &item).is_some();
            on_ui(move |app| {
                if app.player.borrow().generation == generation {
                    app.ui.set_track_other(found);
                    app.show_video_info(&item, generation);
                }
            });
        });
    }

    /// The cover for a fullscreen video's info card: the song version's, as
    /// the album has it, once that is known; the playing cover meanwhile.
    fn show_video_info(self: &Rc<Self>, item: &Item, generation: u64) {
        let song = tonearm_core::song_version::known_counterpart(item).flatten();
        let url = song.as_ref().map_or(item.thumb.as_str(), |song| song.thumb.as_str());
        let art = self.thumb(url, 400, Target::VideoInfo { generation });
        self.ui.set_video_info_has_art(art.is_some());
        self.ui.set_video_info_art(art.unwrap_or_default());
    }

    /// Song | Video: plays the playing song's other version in its place in
    /// the queue, from the same moment, as YouTube Music's app switches.
    fn switch_version(self: &Rc<Self>) {
        // A remote asks the device playing, which knows where it is.
        if self.connect_remote("switch_version", serde_json::json!({})) {
            return;
        }
        let (index, item) = {
            let player = self.player.borrow();
            let Some(item) = player.queue.current().cloned() else { return };
            (player.queue.index(), item)
        };
        let Some(Some(other)) = tonearm_core::song_version::known_counterpart(&item) else { return };
        let Some(other_id) = other.video_id.clone() else { return };
        // Choosing a version is choosing the mode for what follows.
        self.video_mode.set(innertube::wide_art(&other));
        let position = self.audio.status.position_now_ms() as f32 / 1000.0;
        let swapped = {
            let mut player = self.player.borrow_mut();
            let swapped = player.queue.swap_at(index, |i| i.video_id == item.video_id, other);
            if swapped {
                self.party_swapped(item.video_id.as_deref().unwrap_or_default(), &other_id);
                player.resume_at = Some((other_id, position));
            }
            swapped
        };
        if swapped {
            self.rebuild_queue_model();
            self.start_index(index);
        }
    }

    /// Hides the mouse pointer over the window, or shows it again.
    fn hide_pointer(&self, hidden: bool) {
        use slint::winit_030::WinitWindowAccessor;
        self.ui.window().with_winit_window(|w| w.set_cursor_visible(!hidden));
    }

    /// After `after`, places the pointer again where it already is. Windows
    /// sends nothing when what is under a pointer that has not moved changes
    /// (a window resizing, a view closing), so the buttons that show on hover
    /// would stay hidden till it moves.
    #[cfg(windows)]
    fn replay_pointer(&self, after: Duration) {
        replay_pointer_of(self.ui.as_weak(), after);
    }

    /// Puts the window over the whole screen while the video or the song
    /// is, or back where it was.
    fn fill_screen(&self) {
        let full = self.ui.get_video_full() || self.ui.get_song_full();
        #[cfg(windows)]
        {
            fullscreen::set(self.ui.window(), full);
            // Once the window has settled under the pointer.
            if !full {
                self.replay_pointer(Duration::from_millis(200));
            }
        }
        #[cfg(not(windows))]
        self.ui.window().set_fullscreen(full);
    }

    /// Puts the expanded Now playing over the whole screen, or back as it
    /// was before.
    fn set_song_full(self: &Rc<Self>, full: bool) {
        if full == self.ui.get_song_full() || full && !self.ui.get_has_track() {
            return;
        }
        if full {
            self.before_full.set((self.ui.get_np_expanded(), self.ui.get_panel()));
            self.ui.invoke_open_big_song();
        }
        self.ui.set_song_full(full);
        if full {
            self.load_lyrics();
        } else {
            self.hide_pointer(false);
            let (expanded, panel) = self.before_full.get();
            if !expanded {
                self.ui.set_np_expanded(false);
            }
            self.ui.invoke_put_back_panel(panel);
        }
        self.fill_screen();
    }

    /// Puts the music video over the whole screen, or back in the cover's
    /// place: the window goes fullscreen with it, and the video starts
    /// again at the size it is now shown, where it was.
    fn set_video_full(self: &Rc<Self>, full: bool) {
        if full == self.ui.get_video_full() {
            return;
        }
        self.ui.set_video_full(full);
        if !full {
            self.hide_pointer(false);
            // The next song may have been got ready as its video.
            if !self.videos_follow() {
                self.prefetch_next();
            }
        }
        self.fill_screen();
        // The sung line along the bottom comes from the video's captions.
        if full {
            self.load_lyrics();
        }
        let video = self.video.borrow().clone();
        let Some((stream, generation)) = video.filter(|(_, g)| self.player.borrow().generation == *g) else {
            return;
        };
        // The picture as tall as it now shows: up to 1080 lines over the
        // whole screen, 720 in the cover's place. Both are kept, so coming
        // back is at once.
        let id = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
        let (Some(id), Some(resolver)) = (id, self.resolver.clone()) else {
            self.start_video(stream, generation);
            return;
        };
        self.api.run(move || {
            let height = if full { resolver::FULLSCREEN_HEIGHT } else { resolver::VIDEO_HEIGHT };
            let picture = resolver.resolve_video_up_to(&id, height);
            on_ui(move |app| {
                if app.player.borrow().generation == generation && app.ui.get_video_full() == full {
                    app.start_video(picture.unwrap_or(stream), generation);
                }
            });
        });
    }

    /// Stops the Canvas and fades back to the still cover underneath.
    fn stop_canvas(&self) {
        self.stop_clips(None);
    }

    /// Stops what plays in the cover's place, but for the clips the song
    /// coming in has too, as `next` says.
    fn stop_clips(&self, next: Option<&clips::Plan>) {
        let [canvas_stays, wide_stays] = self.clips_kept(next);
        // Dropping the clips stops their threads.
        self.video.borrow_mut().take();
        self.handover.borrow_mut().take();
        if !canvas_stays {
            self.canvas.borrow_mut().take();
            self.ui.set_track_motion_on(false);
        }
        if !wide_stays {
            self.wide.borrow_mut().take();
            let both = self.canvas.borrow().as_ref().is_some_and(|m| m.wide);
            self.ui.set_wide_motion_on(both && self.ui.get_wide_motion_on());
        }
        self.ui.set_track_video(false);
        self.ui.set_video_square(false);
        // With no cover yet, the last song's colours stay: cleared, the
        // player bar showed its lighter plain colour until the cover came.
        let still = self.ui.get_track_art();
        if still.size().width > 0 {
            self.backdrop_of(&still);
        }
    }

    /// Fills the expanded view's background with a blur of `image`.
    fn backdrop_of(&self, image: &Image) {
        match image.to_rgba8() {
            Some(pixels) => {
                let base = ui_timing::time("cover blur", || blur::backdrop(&pixels));
                let last = self.backdrop_base.borrow_mut().replace(base);
                // The last song's colours fade into these, where the
                // background moves to show it. Mid fade, they fade from the
                // mix on show: only swapping these in made the colours jump.
                let mut old = self.backdrop_old.borrow_mut();
                *old = last.filter(|_| self.steps.moves(Mover::Background)).map(|last| {
                    let from = match old.as_ref().and_then(|(from, at)| Some((from, faded(*at)?))) {
                        Some((from, k)) => blur::mix(from, &last, k),
                        None => last,
                    };
                    (from, Instant::now())
                });
                drop(old);
                self.show_backdrop();
            }
            None => {
                self.ui.set_track_backdrop(Image::default());
                self.ui.set_fade_backdrop(Image::default());
                cover_fade::clear();
                *self.backdrop_base.borrow_mut() = None;
                *self.backdrop_old.borrow_mut() = None;
            }
        }
    }

    /// Shows the background as it is now, in the chosen style: each tick
    /// while it moves, and once when it stops or changes. Mid fade, the
    /// last song's and this one's mixed. Flowing is a picture, enlarged
    /// smoothly, and made off this thread; Mesh is colours and places the
    /// window draws itself.
    fn show_backdrop(&self) {
        let t = FLOW_CLOCK.with(|clock| clock.borrow().t);
        let base = self.backdrop_base.borrow();
        let Some(base) = base.as_ref() else { return };
        // How far through a fade from the last song's colours, eased in
        // and out; None when not fading.
        let fade = {
            let mut old = self.backdrop_old.borrow_mut();
            let fade = old.as_ref().and_then(|(last, at)| Some((last.clone(), faded(*at)?)));
            if fade.is_none() {
                *old = None;
            }
            fade
        };
        if self.ui.get_backdrop_style() == 1 {
            let mut look = blur::mesh(base, t);
            if let Some((last, k)) = &fade {
                look = tonearm_core::backdrop::mix_looks(&blur::mesh(last, t), &look, *k);
            }
            let colour = |c: [f32; 3]| slint::Color::from_rgb_u8(c[0] as u8, c[1] as u8, c[2] as u8);
            let patches: Vec<MeshPatch> =
                look.patches.iter().map(|(c, x, y)| MeshPatch { colour: colour(*c), x: *x, y: *y }).collect();
            let mesh = self.ui.global::<Mesh>();
            mesh.set_ground(colour(look.ground));
            mesh.set_patches(ModelRc::new(VecModel::from(patches)));
            // The wash shows only with a picture in place; any will do.
            if self.ui.get_track_backdrop().size().width == 0 {
                self.ui.set_track_backdrop(Image::from_rgba8(base.clone()));
            }
            if self.ui.get_fade_backdrop().size().width == 0 {
                self.ui.set_fade_backdrop(Image::from_rgba8(base.clone()));
            }
            return;
        }
        // One at a time: asked for again meanwhile, the next starts as this
        // one lands.
        if self.flow_busy.replace(true) {
            self.flow_again.set(true);
            return;
        }
        let size = self.ui.window().size().to_logical(self.ui.window().scale_factor());
        let job = flow::Job {
            base: base.clone(),
            last: fade,
            t,
            canvas: (size.width, size.height),
            fades: cover_fade::places(&self.ui),
        };
        flow::make(job, |frame| on_ui(move |app| app.flow_made(frame)));
    }

    /// A frame of the flow is made: shown in the next step, with whatever
    /// else moves in it, or at once when that is a while off.
    fn flow_made(&self, frame: flow::Frame) {
        self.flow_busy.set(false);
        if self.flow_again.take() {
            self.show_backdrop();
        }
        if self.steps.step().is_some_and(|step| step <= FAST_TICK) {
            *self.flow_ready.borrow_mut() = Some(frame);
        } else {
            self.show_flow(frame);
        }
    }

    pub(crate) fn show_flow_ready(&self) {
        let ready = self.flow_ready.borrow_mut().take();
        if let Some(frame) = ready {
            self.show_flow(frame);
        }
    }

    fn show_flow(&self, frame: flow::Frame) {
        // The cover went, or Mesh was chosen, while it was made.
        if self.backdrop_base.borrow().is_none() || self.ui.get_backdrop_style() == 1 {
            return;
        }
        cover_fade::show(&self.ui, &frame.wash, frame.fades);
        self.ui.set_track_backdrop(Image::from_rgba8(frame.wash));
    }

    /// Keeps the background's waves going while the window shows: behind
    /// the side panel and the player bar, and expanded Now playing. Small
    /// frames made here, as moving big images in the window costs far
    /// more: about 15 a second, or 30 while Now playing is expanded and the
    /// wash fills the page. None while the window is out of sight.
    fn wave(&self) {
        let shown = !self.hidden.get() && !self.out_of_sight.get();
        // Best performance (Settings > Appearance > Performance mode) has
        // no wash anywhere.
        let best_quality = self.ui.get_performance_choice() == 0;
        let mesh = self.ui.get_backdrop_style() == 1;
        let ms = match (shown, self.ui.get_np_expanded()) {
            (false, _) => 0,
            _ if !best_quality => 0,
            // The mesh drifts a few pixels a second: fewer steps do.
            (true, true) if mesh => 66,
            (true, true) => 33,
            (true, false) if mesh => 133,
            (true, false) => 66,
        };
        if ms == 0 {
            FLOW_CLOCK.with(|clock| clock.borrow_mut().hold());
        }
        self.steps.pace(Mover::Background, (ms > 0).then(|| Duration::from_millis(ms)));
    }

    pub(crate) fn wave_step(&self) {
        thread_local! {
            // Whether Now playing was expanded at the last step, and
            // when that last changed.
            static EXPANDED: Cell<(bool, Option<Instant>)> = const { Cell::new((false, None)) };
        }
        // Held still while Now playing expands or comes back (320 ms in
        // app.slint): it drifts a few pixels a second, so the pause
        // can't be seen, and every frame of the move redraws the
        // window, which is slow on battery without this work too.
        let expanded = self.ui.get_np_expanded();
        let (was, since) = EXPANDED.get();
        let since = if expanded != was { Some(Instant::now()) } else { since };
        EXPANDED.set((expanded, since));
        // The same for the panel sliding and the editor growing.
        let held = since.is_some_and(|at| at.elapsed() < Duration::from_millis(340)) || self.ui.get_animating();
        FLOW_CLOCK.with(|clock| {
            let mut clock = clock.borrow_mut();
            if held { clock.hold() } else { clock.tick(Instant::now()) }
        });
        if !held {
            ui_timing::time("backdrop", || self.show_backdrop());
        }
    }

    #[cfg(windows)]
    fn update_keys(self: &Rc<Self>, title: &str, artist: &str, seconds: f32, thumb: &str) {
        let mut keys = self.keys.borrow_mut();
        if keys.is_none() {
            *keys = media_keys::Keys::new(self.ui.window(), |key| {
                on_ui(move |app| match key {
                    media_keys::Key::Toggle => app.toggle_play(),
                    media_keys::Key::Next => app.change_by("media key").next(),
                    media_keys::Key::Previous => app.change_by("media key").previous(),
                })
            });
        }
        if let Some(keys) = keys.as_mut() {
            keys.track(title, artist, seconds, thumb);
        }
    }

    fn toggle_play(self: &Rc<Self>) {
        // A Party guest's button is the host's.
        if self.party_remote_toggle() || self.connect_remote_toggle() {
            return;
        }
        // Toggles what is shown, so a quick second press undoes the first.
        match self.play_hold.apply(self.audio.status.state.load(Ordering::SeqCst)) {
            audio::PLAYING => {
                self.play_hold.set(false);
                self.audio.pause();
            }
            audio::PAUSED => {
                self.play_hold.set(true);
                self.audio.play();
            }
            audio::LOADING => {}
            _ => {
                let index = self.player.borrow().queue.index();
                self.play_index(index);
            }
        }
    }

    fn next(self: &Rc<Self>) {
        // Pressed again while its song is still opening to fade into: past
        // that one too.
        let opening = self.hand_fade_place();
        self.next_after(opening);
    }

    /// Moves on to the song after the one at `opening`, or the one playing.
    fn next_after(self: &Rc<Self>, opening: Option<usize>) {
        if self.party_remote("next", serde_json::json!({})) || self.connect_remote("next", serde_json::json!({})) {
            return;
        }
        let step = {
            let queue = &self.player.borrow().queue;
            queue.after(opening.unwrap_or(queue.index()))
        };
        if step == Step::Stop {
            if self.radio_failed.get() && self.player.borrow().queue.wants_autoplay() {
                self.toast_problem("Couldn't get more songs to play. Trying again");
            }
            self.dj_hurry();
        }
        self.take_step(step);
    }

    /// Carries out what the queue says a button or a song's end leads to.
    fn take_step(self: &Rc<Self>, step: Step) {
        match step {
            Step::Play(index) => self.play_index(index),
            Step::Restart => {
                let index = self.player.borrow().queue.index();
                self.play_index(index);
            }
            Step::Stop => {}
        }
    }

    fn previous(self: &Rc<Self>) {
        if self.party_remote("previous", serde_json::json!({}))
            || self.connect_remote("previous", serde_json::json!({}))
        {
            return;
        }
        let position_ms = self.audio.status.position_ms.load(Ordering::SeqCst);
        let step = self.player.borrow().queue.previous(position_ms);
        match step {
            // Previous starts the song again by seeking, not reloading it.
            Step::Restart => self.audio.seek(0.0),
            step => self.take_step(step),
        }
    }

    fn toggle_like(self: &Rc<Self>) {
        if !self.client.signed_in() {
            self.toast("Sign in to like songs");
            return;
        }
        let (video_id, liked, item) = {
            let mut player = self.player.borrow_mut();
            let Some(item) = player.queue.current().cloned() else { return };
            let Some(id) = item.video_id.clone() else { return };
            player.liked = !player.liked;
            (id, player.liked, item)
        };
        self.ui.set_liked(liked);
        self.lastfm_love_song(&item, liked);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.rate(&video_id, liked);
            on_ui(move |app| match result {
                Ok(()) => app.sync_soon(syncing::LIKED_MUSIC),
                Err(message) => {
                    // The heart goes back, if that song still shows it.
                    let mut player = app.player.borrow_mut();
                    if player.liked == liked && player.queue.current().and_then(|i| i.video_id.as_ref()) == Some(&video_id) {
                        player.liked = !liked;
                        drop(player);
                        app.ui.set_liked(!liked);
                    } else {
                        drop(player);
                    }
                    app.toast_problem(message);
                }
            });
        });
    }

    // -------------------------------------------------------------- lyrics

    fn load_lyrics(self: &Rc<Self>) {
        let (item, generation) = {
            let player = self.player.borrow();
            let Some(item) = player.queue.current().cloned() else {
                return;
            };
            (item, player.generation)
        };
        {
            let mut lyrics = self.lyrics.borrow_mut();
            if lyrics.generation == generation {
                return;
            }
            *lyrics = LyricsState {
                generation,
                ..LyricsState::default()
            };
        }
        // The last song's lyrics fade out where they stand before the next
        // song's come in, as the phone's do.
        // One skipped while something fades starts the fade's wait again.
        if self.ui.get_lyrics_state() >= 2 || self.ui.get_lyrics_leaving() {
            self.steps.pace(Mover::Words, None);
            self.lyrics_leave(generation);
        } else {
            self.clear_lyrics();
        }
        self.search_lyrics(item, generation, 0);
    }

    /// Looks the song's lyrics up, for the `tries`th time after the first.
    fn search_lyrics(&self, item: Item, generation: u64, tries: usize) {
        let client = self.client.clone();
        let video = innertube::wide_art(&item);
        let downloaded = item.video_id.as_deref().is_some_and(offline::is_downloaded);
        let job = move || {
            let found = find_lyrics(&client, &item);
            on_ui(move |app| {
                if app.lyrics.borrow().generation != generation {
                    return;
                }
                let again = lyrics::SEARCH_AGAIN.get(tries).filter(|_| app.lyrics_unsure() && found.is_none());
                // What says they couldn't be loaded fades out first.
                if tries > 0 && found.is_some() {
                    app.lyrics_leave(generation);
                }
                app.show_lyrics(generation, found);
                app.translate_lyrics();
                // At their place in the song at once: a wait's dots opening
                // later push the lines down as they come in.
                app.tick();
                if let Some(wait) = again {
                    Timer::single_shot(Duration::from_secs(*wait), move || {
                        on_ui(move |app| {
                            if app.lyrics.borrow().generation == generation && app.ui.get_lyrics_state() == 5 {
                                app.search_lyrics(item, generation, tries + 1);
                            }
                        })
                    });
                }
            });
        };
        // A video's lyrics can mean fetching it and its song whole to line
        // them up (`video_sync`): a thread of its own, not one of the few
        // the rest of the app asks YouTube with. A download's are on the
        // disk, so they don't wait for one of those either.
        if video || downloaded {
            let _ = std::thread::Builder::new().name("lyrics".into()).spawn(job);
        } else {
            self.for_song(job);
        }
    }

    /// The lyrics' space changed width, as when Now playing expands: break
    /// the lines again to fit.
    fn rewrap_lyrics(&self) {
        let (generation, found) = {
            let state = self.lyrics.borrow();
            (state.generation, state.found.clone())
        };
        if found.is_some() {
            self.show_lyrics(generation, found);
        }
    }

    fn set_translate_choice(&self, choice: i32) {
        let index = (choice.max(0) as usize).min(TRANSLATE_CHOICES.len() - 1);
        self.translate.set(index);
        self.disk.run(move || {
            tonearm_core::settings::set_translate(index as i32);
        });
        self.sync_settings_soon();
        self.translate_lyrics();
    }

    /// Puts translations under the lyrics on show, in the language picked in
    /// Settings, or takes them away when it is off. The source's own
    /// translation is used when it has one in that language; otherwise the
    /// lines are machine translated in the background.
    fn translate_lyrics(&self) {
        let target = TRANSLATE_CHOICES[self.translate.get()];
        let (generation, mut found) = {
            let mut state = self.lyrics.borrow_mut();
            let Some(found) = state.found.clone() else { return };
            if state.translated_to == target {
                return;
            }
            state.translated_to = target;
            (state.generation, found)
        };
        // Lines with a translation of their own in the language use it. Any
        // older translation goes while the rest come.
        let missing = lyrics::official_translations(&mut found.lines, target);
        self.show_lyrics(generation, Some(found.clone()));
        if target.is_empty() || missing.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let mut lines = found.lines;
            if !lyrics::translate_missing(&mut lines, &missing, target) {
                return;
            }
            let translated: Vec<String> = missing.iter().map(|&i| lines[i].translation.clone()).collect();
            on_ui(move |app| {
                let found = {
                    let state = app.lyrics.borrow();
                    if state.generation != generation || state.translated_to != target {
                        return;
                    }
                    let Some(mut found) = state.found.clone() else { return };
                    for (index, text) in missing.into_iter().zip(translated) {
                        if let Some(line) = found.lines.get_mut(index) {
                            line.translation = text;
                        }
                    }
                    found
                };
                app.show_lyrics(generation, Some(found));
            });
        });
    }

    /// Whether the search for the song's lyrics failed, rather than found
    /// it has none.
    fn lyrics_unsure(&self) -> bool {
        let player = self.player.borrow();
        player.queue.current().and_then(|item| item.video_id.as_deref()).is_some_and(lyrics::unsure)
    }

    /// The lyrics' rows emptied, waiting for the song's.
    fn clear_lyrics(&self) {
        self.ui.set_lyrics(ModelRc::default());
        self.ui.set_lyrics_preview(ModelRc::default());
        self.ui.set_lyrics_sub(ModelRc::default());
        self.ui.set_lyrics_has_sub(false);
        // Not as lyrics are shown: the same search can show them twice (a
        // translation), and the blurred lines already gone would come back.
        let none_taken = |lines: usize| ModelRc::new(VecModel::from(vec![false; lines]));
        self.ui.set_lyrics_taken(none_taken(64));
        self.ui.set_preview_taken(none_taken(8));
        self.ui.set_lyrics_state(1);
        self.ui.set_lyrics_synced(false);
    }

    /// Fades out what the lyrics' place shows, for the song's to fade in.
    fn lyrics_leave(&self, generation: u64) {
        self.ui.set_lyrics_leaving(true);
        Timer::single_shot(LYRICS_SWAP, move || {
            on_ui(move |app| {
                app.lyrics_left(generation);
                app.tick();
            })
        });
    }

    /// The last song's lyrics have faded out: the song's
    /// come in, or wait for them.
    fn lyrics_left(&self, generation: u64) {
        let waiting = {
            let mut state = self.lyrics.borrow_mut();
            if state.generation != generation {
                return;
            }
            state.waiting.take()
        };
        self.ui.set_lyrics_leaving(false);
        self.clear_lyrics();
        if let Some(found) = waiting {
            self.put_lyrics(generation, found);
            self.translate_lyrics();
        }
    }

    fn show_lyrics(&self, generation: u64, found: Option<lyrics::Lyrics>) {
        {
            let mut state = self.lyrics.borrow_mut();
            if state.generation != generation {
                return;
            }
            // The last song's fade out first.
            if self.ui.get_lyrics_leaving() {
                state.waiting = Some(found);
                return;
            }
        }
        self.put_lyrics(generation, found);
    }

    fn put_lyrics(&self, generation: u64, found: Option<lyrics::Lyrics>) {
        let clean = self.dims_cuts.get();
        let mut state = self.lyrics.borrow_mut();
        if state.generation != generation {
            return;
        }
        let Some(found) = found.filter(|l| !l.lines.is_empty()) else {
            self.ui.set_lyrics_state(if !online::now() { 4 } else if self.lyrics_unsure() { 5 } else { 3 });
            return;
        };
        // The same lines as are up, only laid out again: they go on as they are.
        let kept = state.model.clone().filter(|_| {
            let starts = |l: &lyrics::Lyrics| l.lines.iter().map(|line| line.start).collect::<Vec<_>>();
            self.ui.get_lyrics_state() == 2
                && state.found.as_ref().is_some_and(|was| was.synced == found.synced && starts(was) == starts(&found))
        });
        state.found = Some(found.clone());
        state.rows.clear();
        state.gaps.clear();
        // The space the lyrics will have, less the side padding.
        let room = (self.ui.get_lyrics_width() - 40.0).max(160.0);
        // The sizes the window draws a line, and the smaller one under it, in;
        // the sung line is drawn larger.
        let (size, small, height) = if found.synced {
            let font = self.ui.get_lyrics_font();
            (font * self.ui.get_lyrics_grow(), font * 0.6, 36.0)
        } else {
            (16.0, 14.0, 24.0)
        };
        let mut rows: Vec<LyricRow> = Vec::new();
        let mut y = 0.0;
        // A long wait before a line gets the three interlude dots: the
        // core's rows, as the phone lays them out.
        let gaps: HashMap<usize, (u32, u32)> = found
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                lyrics::Row::Gap { start, end, next } => Some((next, (start, end))),
                lyrics::Row::Line(_) => None,
            })
            .collect();
        for (number, line) in found.lines.iter().enumerate() {
            let gap = gaps.get(&number).copied();
            let number = number as i32;
            if found.synced {
                if let Some((start, end)) = gap {
                    let (start, end) = (start as i32, end as i32);
                    state.rows.push((start, end, y, number - 1));
                    state.gaps.push((start, end));
                    rows.push(LyricRow {
                        kind: 2,
                        start,
                        end,
                        line: number - 1,
                        first: true,
                        ..LyricRow::default()
                    });
                }
                if number > 0 {
                    rows.push(LyricRow {
                        kind: 1,
                        line: number,
                        ..LyricRow::default()
                    });
                    y += 18.0;
                }
            }
            let (start, end) = (line.start as i32, line.end as i32);
            let cut = clean && found.synced && clean::cuts_line(line);
            for (row, (text, syllables)) in wrap(line, room / size).into_iter().enumerate() {
                state.rows.push((start, end, y, number));
                y += height;
                rows.push(LyricRow {
                    // A row broken mid-line keeps the space after its last
                    // word from the word timing. Slint then cuts the line
                    // short with "…", and right-aligned rows sit a space
                    // left of their blurred image, which doubles them.
                    text: text.trim_end().into(),
                    cut,
                    cut_words: clean && clean::cut(&syllables).contains(&true),
                    syllables: syllable_data(&syllables, clean),
                    start,
                    end,
                    kind: 0,
                    line: number,
                    first: row == 0,
                    align: line.align as i32,
                    ..LyricRow::default()
                });
            }
            // Backing vocals, smaller, under the line. They show while it
            // is sung, so they take no room in the layout here.
            if found.synced && !line.background.is_empty() {
                let backing = lyrics::Line {
                    text: line.background_text.clone(),
                    syllables: line.background.clone(),
                    ..lyrics::Line::default()
                };
                for (text, syllables) in wrap(&backing, room / small) {
                    rows.push(LyricRow {
                        text: text.trim_end().into(),
                        syllables: syllable_data(&syllables, clean),
                        start,
                        end,
                        kind: 3,
                        line: number,
                        align: line.align as i32,
                        ..LyricRow::default()
                    });
                }
            }
            // The translation, smaller and dimmer, under the line.
            if !line.translation.is_empty() {
                let translation = lyrics::Line {
                    text: line.translation.clone(),
                    ..lyrics::Line::default()
                };
                for text in wrap(&translation, room / small).into_iter().map(|(text, _)| text) {
                    y += height * 0.6;
                    rows.push(LyricRow {
                        text: text.trim_end().into(),
                        cut,
                        start,
                        end,
                        kind: 4,
                        line: number,
                        align: line.align as i32,
                        ..LyricRow::default()
                    });
                }
            }
        }
        state.synced = found.synced;
        // Whole lines, by line number, for the Now playing preview. It wraps
        // them itself and scrolls to `lyrics_line`.
        // Kept when only the width changed: made again, it starts over from
        // the top and glides back down, jumping about while a panel is resized.
        let texts: Vec<SharedString> = found.lines.iter().map(|l| l.text.as_str().into()).collect();
        // The small line under each, for the fullscreen video's one line.
        let subs: Vec<SharedString> = found
            .lines
            .iter()
            .map(|l| match (l.background_text.is_empty(), l.translation.is_empty()) {
                (false, false) => format!("{} • {}", l.background_text, l.translation).into(),
                (false, true) => l.background_text.as_str().into(),
                (true, false) => l.translation.as_str().into(),
                (true, true) => SharedString::default(),
            })
            .collect();
        self.ui.set_lyrics_has_sub(subs.iter().any(|s| !s.is_empty()));
        self.ui.set_lyrics_sub(ModelRc::new(VecModel::from(subs)));
        let shown = self.ui.get_lyrics_preview();
        if shown.row_count() != texts.len() || texts.iter().enumerate().any(|(i, t)| shown.row_data(i).as_ref() != Some(t)) {
            self.ui.set_lyrics_preview(ModelRc::new(VecModel::from(texts)));
        }
        let cuts: Vec<bool> = found.lines.iter().map(|l| clean && found.synced && clean::cuts_line(l)).collect();
        self.ui.set_lyrics_preview_cut(ModelRc::new(VecModel::from(cuts)));
        let scale = self.ui.window().scale_factor();
        let px = self.ui.get_lyrics_font() * scale;
        let resized = std::mem::replace(&mut state.px, px) != px;
        self.ui.set_lyrics_source(found.source.into());
        let again = kept.is_some();
        let rows = if let Some(shown) = kept {
            // Nothing broken anew, as at most steps of a panel's edge dragged.
            if !lyric_rows::update(&shown, rows, resized) {
                return;
            }
            let sung = found.lines.get(self.ui.get_lyrics_line() as usize);
            self.ui.set_lyrics_sung(sung.map_or_else(ModelRc::default, |l| syllable_data(&l.syllables, self.dims_cuts.get())));
            shown
        } else {
            let rows = Rc::new(VecModel::from(rows));
            // One for the wait before the first line, then each line's.
            self.ui.set_lyrics_shifts(ModelRc::new(VecModel::from(vec![0.0; found.lines.len() + 1])));
            self.ui.set_lyrics(ModelRc::from(rows.clone()));
            self.ui.set_lyrics_synced(found.synced);
            self.ui.set_lyrics_focus(0.0);
            self.ui.set_lyrics_sung(ModelRc::default());
            self.ui.set_lyrics_line(-1);
            self.ui.set_lyrics_gap(-1.0);
            self.ui.set_lyrics_state(2);
            rows
        };

        // Synced lines blur with distance from the sung one. Draw each
        // line out of focus away from the window thread, and add the
        // images to the rows as they come.
        state.layout += 1;
        let layout = state.layout;
        state.model = Some(rows.clone());
        if !found.synced {
            return;
        }
        // The lines under lines (kind 4) blur too, at their smaller size.
        let mut lines: Vec<(usize, String, Vec<Range<usize>>, f32)> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| (row.kind == 0 || row.kind == 4) && row.soft_height == 0.0)
            .map(|(index, row)| (index, row.text.to_string(), cut_ranges(&row), if row.kind == 4 { px * 0.6 } else { px }))
            .collect();
        // The blurs, as standard deviations in pixels.
        let blurs = [0.9, 1.7, 3.2].map(|blur| blur * scale);
        let margin = (blurs[2] * 3.0).ceil() as u32 + 1;
        let draw = move |text: &str, cut: &[Range<usize>], px: f32| {
            let [soft, softer, softest] = blurs.map(|blur| blur::render(text, cut, px, blur, margin));
            Some([soft?, softer?, softest?])
        };
        let put = move |model: &VecModel<LyricRow>, index: usize, [soft, softer, softest]: [images::Pixels; 3]| {
            let Some(mut row) = model.row_data(index) else { return };
            row.soft_pad = margin as f32 / scale;
            row.soft_height = soft.height() as f32 / scale;
            row.soft = Image::from_rgba8(soft);
            row.softer = Image::from_rgba8(softer);
            row.softest = Image::from_rgba8(softest);
            model.set_row_data(index, row);
        };
        // The few in view broken anew as the panel's edge is dragged: at
        // once, or each would flash sharp.
        if again && !resized {
            let sung = self.ui.get_lyrics_line();
            lines.retain(|(index, text, cut, px)| {
                let near = rows.row_data(*index).is_some_and(|row| (sung - 6..=sung + 20).contains(&row.line));
                if let Some(drawn) = near.then(|| draw(text, cut, *px)).flatten() {
                    put(&rows, *index, drawn);
                    return false;
                }
                true
            });
        }
        std::thread::spawn(move || {
            for chunk in lines.chunks(6) {
                let drawn: Vec<_> = chunk
                    .iter()
                    .filter_map(|(index, text, cut, px)| Some((*index, draw(text, cut, *px)?)))
                    .collect();
                let keep_going = Arc::new(std::sync::atomic::AtomicBool::new(true));
                let flag = keep_going.clone();
                on_ui(move |app| {
                    let state = app.lyrics.borrow();
                    let Some(model) = state.model.as_ref().filter(|_| {
                        state.generation == generation && state.layout == layout
                    }) else {
                        flag.store(false, Ordering::SeqCst);
                        return;
                    };
                    for (index, drawn) in drawn {
                        put(model, index, drawn);
                    }
                });
                // Stops early once the window has moved on. The answer
                // lags a chunk behind, which is fine.
                if !keep_going.load(Ordering::SeqCst) {
                    return;
                }
            }
        });
    }

    // ---------------------------------------------------------------- tick

    /// The software renderer only redraws what changed. After the window
    /// comes back from the taskbar its old pixels are gone, so ask for a
    /// full repaint by nudging the window background.
    fn repaint_after_restore(&self) {
        let window = self.ui.window();
        let away = window.is_minimized() || window.size().width == 0;
        // Coming back into view shows at the next look, so a covered
        // window looks on every tick, which is slow then.
        #[cfg(windows)]
        let away = away
            || (self.out_of_sight.get() || self.cover_checked.get().elapsed() >= SLOW_TICK) && {
                self.cover_checked.set(Instant::now());
                covered::is(window)
            };
        if self.out_of_sight.replace(away) && !away {
            self.ui.set_repaint(!self.ui.get_repaint());
            window.request_redraw();
        }
    }

    fn tick(self: &Rc<Self>) {
        self.repaint_after_restore();
        self.wave();
        #[cfg(windows)]
        self.attach_taskbar();
        // Shortcuts reach the window only while something holds focus. An
        // open overlay keeps it, for its Escape.
        if !self.ui.get_typing() && !self.ui.get_overlay_open() && !self.ui.get_hotkeys_focused() {
            self.ui.invoke_focus_hotkeys();
        }
        self.sleep_tick();
        self.stealth_tick();
        self.tick_play_status();
        self.put_back_tick();
        self.show_editor_loading();
        let playing = self.player.borrow().queue.current().and_then(|item| item.video_id.clone()).unwrap_or_default();
        let rate = tonearm_core::mix_lessons::asking(&playing).map(|(a, b)| format!("{a} into {b}")).unwrap_or_default();
        if self.ui.get_rate_mix() != rate.as_str() {
            self.ui.set_rate_mix(rate.into());
        }
        let followed = self.audio.status.followed.swap(0, Ordering::SeqCst);
        if followed != 0 {
            self.change_by("followed on").followed(followed);
        }
        let status = &self.audio.status;
        let state = self.play_hold.apply(status.state.load(Ordering::SeqCst));
        // The Canvas only shows in Now playing. It holds its frame while the
        // music is paused or no one can see it, and decodes nothing meanwhile.
        let seen = !self.out_of_sight.get() && !self.hidden.get();
        self.ui.global::<Now>().set_seen(seen);
        // The panel's cover is out of sight while the view is expanded,
        // which stays open beside other panels.
        let expanded = self.ui.get_np_expanded();
        let cover_seen = seen && (self.ui.get_panel() == 3 || expanded);
        // While a Party guest or a Tonearm Connect remote, the song plays on
        // the other device, not this computer's engine (as of the last tick).
        let remote_plays = self.remote_time.lock().unwrap().is_some_and(|r| r.playing);
        let plays = state == audio::PLAYING || remote_plays;
        // The mix animation shows it in place of a Canvas.
        let pair = self.outgoing.borrow().as_ref().is_some_and(|o| o.mix) && (self.ui.get_track_canvas() || self.ui.get_fade_canvas_on());
        for slot in [&self.canvas, &self.wide] {
            if let Some(m) = slot.borrow().as_ref() {
                let shown = cover_seen && ((m.panel && !expanded) || (m.wide && (expanded || pair)));
                m.clip.paused.store(!shown || !plays, Ordering::SeqCst);
            }
        }
        // A page's own moves whether or not music plays, while its hero shows.
        if let Some(clip) = self.page_motion.borrow().as_ref() {
            clip.paused.store(!seen || expanded || !self.ui.get_hero_seen(), Ordering::SeqCst);
        }
        let (generation, duration) = {
            let player = self.player.borrow();
            (player.generation, player.duration)
        };
        let ui = &self.ui;
        let mut time = 0u64;
        // A Party host's or the active device's song plays elsewhere, and
        // its lyrics move here as smoothly as one playing on this computer.
        let mut remote_playing = false;
        let mut remote = false;
        let sounding = status.generation.load(Ordering::SeqCst) == generation;
        if sounding {
            // A saved file states its own length, which beats the guess
            // from the subtitle when the lookup gave no length.
            let stated = status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0;
            if stated > 0.0 && (stated - duration).abs() > 1.0 {
                self.player.borrow_mut().duration = stated;
                ui.set_duration_text(clock_text(stated));
            }
            let duration = if stated > 0.0 { stated } else { duration };
            let playing = state == audio::PLAYING;
            self.beat(playing && seen);
            // What was starting is heard: its own sound, not the song
            // before it still playing out while its songs were fetched.
            if playing {
                self.starting_heard();
            }
            if ui.get_playing() != playing {
                self.show_playing(playing);
                #[cfg(windows)]
                {
                    if let Some(keys) = self.keys.borrow_mut().as_mut() {
                        keys.playing(playing);
                    }
                    taskbar::set_playing(playing);
                }
            }
            self.show_loading(state == audio::LOADING);
            self.track_listening(generation, playing, duration);
            if playing && self.session_saved.get().elapsed() >= SESSION_EVERY {
                self.save_session();
            }
            match state {
                audio::ENDED => {
                    status.state.store(audio::IDLE, Ordering::SeqCst);
                    let at = status.position_ms.load(Ordering::SeqCst);
                    let length = status.duration_ms.load(Ordering::SeqCst);
                    if self.play_ahead() {
                        return;
                    }
                    // Sound that ran out well before the song's end is a
                    // stream that stopped short: picked up, not skipped.
                    if !(audio::ended_early(at, length) && self.pick_up(at)) {
                        self.track_ended();
                    }
                    return;
                }
                audio::FAILED => {
                    status.state.store(audio::IDLE, Ordering::SeqCst);
                    let message = status.error.lock().unwrap().clone();
                    if !self.retry_stream(&message) {
                        self.toast(message);
                    }
                }
                _ => {}
            }
            if playing {
                // Before the check for a mix, which would start one the
                // preview began past.
                self.preview_realign(self.seek_hold.heading(status.position_ms.load(Ordering::SeqCst)) as f32 / 1000.0, duration);
                // A song chosen by hand is opened first and mixed into when
                // ready; the end of the song can't also pick the next one.
                let moved = if let Some(moved) = self.ahead_check() {
                    moved
                } else if self.hand_fade.borrow().is_some() {
                    self.hand_fade_check()
                } else {
                    self.crossfade_check(generation, duration)
                };
                if moved {
                    return;
                }
            } else if state == audio::PAUSED {
                self.drop_ahead();
            }
            // The audio thread reports position ten times a second. Between
            // reports we run our own clock so lyrics move smoothly.
            let reported = status.position_ms.load(Ordering::SeqCst);
            let (base, at) = self.clock.get();
            if reported != base {
                self.clock.set((reported, Instant::now()));
                time = reported;
            } else if playing {
                time = base + (at.elapsed().as_millis() as u64).min(200);
            } else {
                time = base;
            }
            // Just after a seek: the place picked, until the audio says so.
            let held = self.seek_hold.apply(reported, playing);
            if held != reported {
                time = held;
            }
            // While casting, what is heard trails the mixer by the stream's
            // lead. What shows follows what is heard. Mixes keep to the
            // mixer's own time.
            time = time.saturating_sub(status.lag_ms.load(Ordering::SeqCst));
            let seconds = time as f32 / 1000.0;
            self.show_playhead(seconds);
            self.cast_now_playing(seconds, duration, playing);
            // Marks where the next song will start to mix in.
            // Mixes and Automix crossfades: a Basic crossfade leaves it alone.
            let (fade_from, fade_to) = self
                .mix_span(duration, seconds)
                .filter(|_| self.mixing().is_mix() && duration > 0.0)
                .map_or((1.0, 1.0), |(from, to)| ((from.max(seconds) / duration).clamp(0.0, 1.0), (to / duration).clamp(0.0, 1.0)));
            ui.set_fade_from(fade_from);
            ui.set_fade_to(fade_to);
            let plays = {
                let player = self.player.borrow();
                player.queue.current().and_then(|item| services::lastfm_plays(&item.title))
            };
            ui.set_lastfm_plays(plays.map_or(-1, |n| n.min(i32::MAX as u32) as i32));
            ui.set_position_text(clock_text(seconds));
            ui.set_progress(if duration > 0.0 {
                (seconds / duration).min(1.0)
            } else {
                0.0
            });
        } else if let Some(at) = self.party_tick_clock().or_else(|| self.connect_tick_clock()) {
            // A Party guest's player runs on the host's clock, a Tonearm
            // Connect remote's on the device it controls.
            time = at;
            remote_playing = self.ui.get_playing();
            remote = true;
            if remote_playing {
                self.starting_heard();
            }
            // The shine where the device it controls will mix.
            let (from, to) = self.party_remote_mix().or_else(|| self.connect_remote_mix()).unwrap_or((1.0, 1.0));
            // Starting at the playhead, as this device's own does.
            ui.set_fade_from(from.max(ui.get_progress()).min(to));
            ui.set_fade_to(to);
            // The device it controls says the count (a Party host doesn't).
            ui.set_lastfm_plays(self.connect_remote_plays().map_or(-1, |n| n.min(i32::MAX as u32) as i32));
        } else if let Some((_, at)) = self.resume_point() {
            // A restored song not started yet: the lyrics show where it will.
            time = (at.max(0.0) * 1000.0) as u64;
        }
        // Nothing sounds, so nothing mixes: not the mark of the song before.
        if !remote && !sounding {
            ui.set_fade_from(1.0);
            ui.set_fade_to(1.0);
        }
        self.show_singing();
        *self.remote_time.lock().unwrap() = remote.then(|| RemoteTime { generation, ms: time, playing: remote_playing, at: Instant::now() });
        self.mix_start_tick();
        self.mix_row_tick(time as f64 / 1000.0);

        self.show_chapter(time as u64);
        self.mini_tick();
        let heard = self.heard_time(time, remote);
        // Expanded Now playing shows them beside other panels too.
        let in_main = seen && (matches!(ui.get_panel(), 2 | 3) || ui.get_np_expanded()) || ui.get_video_full();
        let lyrics_live = (in_main || self.mini_open()) && self.lyrics.borrow().synced;
        if lyrics_live {
            let heard_playing = state == audio::PLAYING || remote_playing;
            let now = self.lyrics_clock.read(heard, heard_playing);
            let lyrics = self.lyrics.borrow();
            let gap = lyrics.gap_at(now);
            let mut moved = self.mini_lyrics(&lyrics, now, gap);
            if in_main {
                moved |= self.show_lyrics_line(&lyrics, now, gap);
            }
            let singing = heard_playing && lyrics.found.as_ref().is_some_and(|found| lyrics_clock::singing(&found.lines, now));
            let due = !heard_playing || gap >= 0.0 || moved;
            self.show_lyrics_time(now, singing, due, in_main);
        } else {
            self.steps.pace(Mover::Words, None);
        }

        // The full screen cover's pulse, half a tick ahead so a hit never
        // shows late.
        let pulsing = ui.get_cover_pulse() && seen && expanded && plays;
        let hit = if pulsing { self.bass_hit(&playing, heard + FAST_TICK.as_millis() as u64 / 2) } else { 0.0 };
        if ui.get_bass_hit() != hit {
            ui.set_bass_hit(hit);
        }

        let mut animating = false;
        if let Some(cover) = self.cover.borrow_mut().as_mut() {
            if cover.generation == generation && cover_seen {
                animating = true;
                if Instant::now() >= cover.due {
                    let frame = &cover.frames[cover.index];
                    // A moving cover, so it shows where Settings ask for one.
                    let order = self.cover_order.borrow();
                    if order.first() == Some(&CoverKind::Animated) {
                        ui.set_track_motion(Image::from_rgba8(frame.pixels.clone()));
                        ui.set_track_motion_on(true);
                    }
                    if order.contains(&CoverKind::Animated) {
                        ui.set_wide_motion(Image::from_rgba8(frame.pixels.clone()));
                        ui.set_wide_motion_on(true);
                    }
                    cover.due = Instant::now() + frame.delay;
                    cover.index = (cover.index + 1) % cover.frames.len();
                }
            }
        }

        // The song going out keeps its moving cover going until it has
        // faded, and is let go then.
        let mut fading = false;
        let faded = match self.outgoing.borrow_mut().as_mut() {
            Some(out) if Instant::now() >= out.until => true,
            Some(out) => {
                fading = true;
                let now = ui.global::<Now>();
                let length = out.until.saturating_duration_since(out.started).as_secs_f32();
                if now.get_fade_from() != out.video_id.as_str() {
                    now.set_fade_length((length * 1000.0) as i32);
                    now.set_fade_progress(0.0);
                    now.set_fade_from(out.video_id.as_str().into());
                }
                let progress = out.started.elapsed().as_secs_f32() / length.max(0.001);
                now.set_fade_progress(progress.clamp(0.0, 1.0));
                if let Some(cover) = out.cover.as_mut() {
                    if Instant::now() >= cover.due {
                        let frame = &cover.frames[cover.index];
                        ui.set_fade_motion(Image::from_rgba8(frame.pixels.clone()));
                        cover.due = Instant::now() + frame.delay;
                        cover.index = (cover.index + 1) % cover.frames.len();
                    }
                }
                false
            }
            None => false,
        };
        if faded {
            self.outgoing.borrow_mut().take();
            ui.set_fade_motion_on(false);
        }
        // No mix going, whether it ended or a skip cut it short: no pulse.
        if self.outgoing.borrow().is_none() && !ui.global::<Now>().get_fade_from().is_empty() {
            ui.global::<Now>().set_fade_from("".into());
        }

        // Tick fast only while something on screen is moving.
        // A preview's playhead moves smoothly only on the quick tick.
        let fast = animating
            || fading
            || pulsing
            || (lyrics_live && (state == audio::PLAYING || remote_playing))
            || self.ui.get_mix_previewing()
            || self.ui.get_mix_loading()
            || self.play_status.borrow().counting;
        self.steps.pace(Mover::Tick, Some(if fast { FAST_TICK } else { SLOW_TICK }));
    }

    /// Moves the main window's lyrics on to `now`. Whether the line changed.
    fn show_lyrics_line(&self, lyrics: &LyricsState, now: i32, gap: f32) -> bool {
        let ui = &self.ui;
        let line_before = ui.get_lyrics_line();
        // For the video's dots.
        ui.set_lyrics_gap(gap);
        // The focus is the latest row that has started. Rows are in
        // time order, apart from wrapped rows that share one start.
        let started = lyrics
            .rows
            .iter()
            .filter(|row| row.0 <= now)
            .max_by_key(|row| row.0);
        if let Some((_, _, y, line)) = started {
            let first = lyrics
                .rows
                .iter()
                .find(|row| row.3 == *line && row.0 == started.unwrap().0)
                .map(|row| row.2)
                .unwrap_or(*y);
            ui.set_lyrics_focus(first);
            // The video's sung line fills syllable by syllable, so it
            // gets the line's own, once as the line changes.
            if ui.get_lyrics_line() != *line {
                let sung = lyrics.found.as_ref().and_then(|found| found.lines.get(*line as usize));
                ui.set_lyrics_sung(sung.map_or_else(ModelRc::default, |l| syllable_data(&l.syllables, self.dims_cuts.get())));
            }
            ui.set_lyrics_line(*line);
        } else {
            if ui.get_lyrics_line() != -1 {
                ui.set_lyrics_sung(ModelRc::default());
            }
            ui.set_lyrics_line(-1);
        }
        ui.get_lyrics_line() != line_before
    }

    /// Starts or stops the playing bars.
    fn beat(&self, on: bool) {
        let every = if self.steps.moves(Mover::Words) {
            BEAT_WITH_WORDS
        } else if self.ui.get_performance_choice() == 1 {
            BEAT_SPARING
        } else {
            BEAT_TICK
        };
        self.steps.pace(Mover::Bars, on.then_some(every));
    }

    pub(crate) fn bars_step(&self) {
        static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let at = (START.elapsed().as_millis() % playing_bars::LOOP_MS as u128) as f32 / playing_bars::LOOP_MS as f32;
        self.ui.global::<Now>().set_bars(bars_data(playing_bars::heights(at)));
    }

    /// What closing the window does: hide it in the tray, or quit.
    fn close_window(self: &Rc<Self>) {
        #[cfg(windows)]
        placement::save(self.ui.window());
        #[cfg(windows)]
        if self.close_to_tray.get() && self.attached.get() {
            self.hidden.set(true);
            self.beat(false);
            taskbar::set_in_tray(true);
            return;
        }
        let _ = slint::quit_event_loop();
    }

    /// Hooks up the taskbar buttons and tray. The window only exists once
    /// the event loop runs, so the tick tries until it does.
    #[cfg(windows)]
    fn attach_taskbar(&self) {
        if self.attached.get() {
            return;
        }
        frame::attach(&self.ui);
        placement::restore(self.ui.window());
        let attached = taskbar::attach(self.ui.window(), |action| {
            on_ui(move |app| match action {
                taskbar::Action::Previous => app.change_by("taskbar").previous(),
                taskbar::Action::Toggle => app.toggle_play(),
                taskbar::Action::Next => app.change_by("taskbar").next(),
                taskbar::Action::Show => app.show_window(),
                taskbar::Action::Quit => {
                    let _ = slint::quit_event_loop();
                }
            })
        });
        if attached {
            self.attached.set(true);
            // The touchpad through DirectManipulation, once the window is
            // up; without it, its wheel messages go on through `wheel`.
            if std::env::var_os("TONEARM_NO_DM").is_none() && !touchpad::attach(self.ui.window()) {
                eprintln!("touchpad: scrolling by wheel messages");
            }
            taskbar::set_playing(self.ui.get_playing());
            let player = self.player.borrow();
            if let Some(item) = player.queue.current() {
                taskbar::set_song(&item.title, &credits_with_album(item).0);
            }
        }
    }

    /// Brings the window back from the tray.
    fn show_window(self: &Rc<Self>) {
        self.unhide_window();
        #[cfg(windows)]
        taskbar::raise(self.ui.window());
    }

    /// The same for something pressed outside Tonearm, which leaves the
    /// keyboard with the app in use.
    fn surface_window(self: &Rc<Self>) {
        self.unhide_window();
        #[cfg(windows)]
        taskbar::surface(self.ui.window());
    }

    fn unhide_window(&self) {
        let _ = self.ui.show();
        self.hidden.set(false);
        #[cfg(windows)]
        taskbar::set_in_tray(false);
    }

    /// Dresses the app for the holiday it is, or back to its usual self.
    fn show_season(&self) {
        self.ui.set_holiday_themes(season::themes());
        self.ui.global::<Season>().set_christmas(season::christmas());
        #[cfg(windows)]
        taskbar::refresh_logo();
    }

    /// Performance mode: 0 Best quality, 1 Best performance. This
    /// computer's own, so it isn't synced.
    fn set_performance_choice(self: &Rc<Self>, choice: i32) {
        self.ui.set_performance_choice(choice);
        self.disk.run(move || {
            store::save_switch("performance", choice == 1);
        });
        self.wave();
    }

    /// Background style: 0 Flowing, 1 Mesh. This computer's own too.
    fn set_backdrop_style(self: &Rc<Self>, style: i32) {
        self.ui.set_backdrop_style(style);
        self.ui.global::<Mesh>().set_on(style == 1);
        self.disk.run(move || {
            store::save_switch("backdrop-style", style == 1);
        });
        self.show_backdrop();
        self.wave();
    }

    fn set_close_to_tray(&self, on: bool) {
        self.close_to_tray.set(on);
        self.disk.run(move || {
            store::save_switch("close-to-tray", on);
        });
    }

    /// Tells Discord and Last.fm what is going on. A track scrobbles once
    /// it has played for half its length or four minutes, as Last.fm asks.
    fn track_listening(self: &Rc<Self>, generation: u64, playing: bool, duration: f32) {
        use services::Event;
        use tonearm_core::listen::Moment;
        let video_id = self.player.borrow().queue.current().and_then(|item| item.video_id.clone()).unwrap_or_default();
        let position = self.heard_position();
        let moments = self.listen.borrow_mut().tick(generation, &video_id, playing, duration, position);
        for moment in moments {
            match moment {
                Moment::Started => {
                    // It plays, so a later failure deserves a retry again.
                    self.retried.borrow_mut().take();
                    let player = self.player.borrow();
                    if let Some(item) = player.queue.current() {
                        self.remember(item, 0.25);
                        let position = self.heard_position();
                        self.services.send(Event::Started(service_track(item, duration, position)));
                        // Discord has the song at the player's place in it. If
                        // that is wrong, `keep_presence_true` corrects it.
                        let long_ago = Instant::now()
                            .checked_sub(Duration::from_secs(60))
                            .unwrap_or_else(Instant::now);
                        self.presence.set((Some(unix_now().saturating_sub(position.round() as u64)), long_ago));
                    }
                }
                Moment::Scrobble => self.services.send(Event::Scrobble),
                Moment::Counted(play) => {
                    let (item, past_list) = {
                        let player = self.player.borrow();
                        (player.queue.current().cloned(), player.queue.past_list())
                    };
                    if let Some(item) = item.clone() {
                        if !past_list {
                            self.taste.borrow_mut().played_from(&self.playing_from.borrow().key);
                        }
                        self.remember(&item, 0.75);
                        let play = play.clone();
                        self.disk.run(move || tonearm_core::listening::counted(&play, &item));
                    }
                    // And in YouTube Music, as a play in its own player
                    // would be. A play from a lossless file counts only
                    // with its setting on.
                    let from_file = tonearm_core::local_library::file_for(&play.video_id).is_some() && !tonearm_core::local_library::counts_in_history();
                    if self.client.signed_in() && !play.video_id.is_empty() && !from_file {
                        let (title, artist) = item.map(|i| (i.title.clone(), credits_with_album(&i).0)).unwrap_or_default();
                        self.api.run(move || tonearm_core::outbox::keep_play(play, title, artist));
                    }
                }
                Moment::Heard(play) => self.disk.run(move || tonearm_core::listening::heard(&play)),
                Moment::Ended(play) => {
                    let heard = play.clone();
                    self.disk.run(move || tonearm_core::listening::heard(&heard));
                    let client = self.client.clone();
                    self.api.run(move || {
                        tonearm_core::outbox::play_ended(play);
                        tonearm_core::outbox::send_plays(&client);
                    });
                }
                Moment::Paused => {
                    self.services.send(Event::Paused);
                    self.presence.set((None, Instant::now()));
                }
                Moment::Resumed => {
                    let position = self.heard_position();
                    self.services.send(Event::Resumed { position });
                    self.presence.set((Some(unix_now().saturating_sub(position.round() as u64)), Instant::now()));
                }
            }
        }
        self.keep_presence_true(playing);
    }

    /// How hard the bass of `video_id` hits at `time_ms`, 0 to 1; 0 until
    /// the song is analysed.
    fn bass_hit(&self, video_id: &str, time_ms: u64) -> f32 {
        let mut cached = self.bass_hits.borrow_mut();
        if cached.0 != video_id {
            let Some(found) = self.analysis_of(video_id) else { return 0.0 };
            *cached = (video_id.to_string(), found.bass_hits());
        }
        analysis::bass_pulse(&cached.1, time_ms as f32 / 1000.0)
    }

    /// Where the player's clock stands, as the playhead shows it, in seconds.
    fn heard_position(&self) -> f32 {
        let status = &self.audio.status;
        status
            .position_ms
            .load(Ordering::SeqCst)
            .saturating_sub(status.lag_ms.load(Ordering::SeqCst)) as f32
            / 1000.0
    }

    /// Keeps what Discord shows true to what is playing, whatever happened
    /// since it was last told: a seek, a stall, a song that started while the
    /// clock still had the last one's place (as a cast device can report), or
    /// a pause that was missed. Discord is only told when it is wrong, and no
    /// more than once in two seconds, as it limits how often a status may
    /// change.
    fn keep_presence_true(&self, playing: bool) {
        let (shown, told) = self.presence.get();
        if !playing {
            if shown.is_some() {
                self.services.send(services::Event::Paused);
                self.presence.set((None, Instant::now()));
            }
            return;
        }
        let position = self.heard_position();
        let start = unix_now().saturating_sub(position.round() as u64);
        let wrong = shown.map_or(true, |s| s.abs_diff(start) > 1);
        if wrong && told.elapsed() >= Duration::from_secs(2) {
            self.services.send(services::Event::Resumed { position });
            self.presence.set((Some(start), Instant::now()));
        }
    }

    // ------------------------------------------------------------ services

    fn show_services(&self) {
        let s = self.settings.borrow();
        self.ui.set_svc_discord(s.discord_app.as_str().into());
        self.ui.set_svc_lastfm_key(s.lastfm_key.as_str().into());
        self.ui
            .set_svc_lastfm_secret(s.lastfm_secret.as_str().into());
        self.ui.set_lastfm_user(s.lastfm_user.as_str().into());
        self.ui
            .set_svc_spotify_cookie(s.spotify_cookie.as_str().into());
        self.ui.set_canvas_linked(!s.spotify_cookie.is_empty());
        self.ui.set_discord_on(!s.discord_id().is_empty());
        let link = tonearm_core::discord_link::cached();
        self.ui.set_discord_account_linked(link.linked);
        self.ui.set_discord_account_name(link.username.into());
        self.ui.set_tonearm_email(tonearm_core::account::current().map(|a| a.email).unwrap_or_default().into());
        self.ui.set_discord_status(match s.discord_status.as_str() {
            "song" => 1,
            "app" => 2,
            _ => 0,
        });
        self.ui.set_discord_party_button(s.discord_party_button == "1");
        self.ui.set_lastfm_love(s.lastfm_love == "1");
        self.ui.set_discord_plays(s.discord_plays == "1");
        self.ui
            .set_discord_builtin(!services::DISCORD_APP.is_empty());
        self.ui.set_lastfm_builtin(
            !services::LASTFM_KEY.is_empty() && !services::LASTFM_SECRET.is_empty(),
        );
    }

    fn apply_services(self: &Rc<Self>, note: &str) {
        let settings = self.settings.borrow().clone();
        let note = match settings.save() {
            Ok(()) => note.to_string(),
            Err(message) => format!("Could not save: {message}"),
        };
        self.services.send(services::Event::Configure(settings));
        self.show_services();
        self.ui.set_services_note(note.into());
    }

    fn save_services(self: &Rc<Self>) {
        {
            let mut s = self.settings.borrow_mut();
            let (key, secret) = (
                self.ui.get_svc_lastfm_key().trim().to_string(),
                self.ui.get_svc_lastfm_secret().trim().to_string(),
            );
            if key != s.lastfm_key || secret != s.lastfm_secret {
                // New keys cannot reuse the old sign in.
                s.lastfm_session.clear();
                s.lastfm_user.clear();
            }
            s.lastfm_key = key;
            s.lastfm_secret = secret;
            s.discord_app = self.ui.get_svc_discord().trim().to_string();
            // People paste "sp_dc=..." as often as the bare value.
            let cookie = self.ui.get_svc_spotify_cookie();
            let cookie = cookie.trim();
            s.spotify_cookie = cookie.strip_prefix("sp_dc=").unwrap_or(cookie).trim_end_matches(';').to_string();
        }
        self.apply_services("Saved");
        spotify::account_changed();
    }

    /// Spotify's sign in window found its sp_dc cookie: kept as if pasted,
    /// and Library opened again so the playlists show.
    fn spotify_signed_in(self: &Rc<Self>, sp_dc: &str) {
        self.settings.borrow_mut().spotify_cookie = sp_dc.to_string();
        self.ui.set_svc_spotify_cookie(sp_dc.into());
        self.ui.set_spotify_paste_open(false);
        spotify::account_changed();
        self.apply_services("Signed in to Spotify");
        forget_pages();
        if matches!(self.history.borrow().last(), Some(Route::Library)) {
            self.open(Route::Library, false);
        }
    }

    /// Forgets the Spotify cookie, which turns Canvas off.
    fn canvas_unlink(self: &Rc<Self>) {
        self.settings.borrow_mut().spotify_cookie.clear();
        spotify::account_changed();
        forget_pages();
        self.stop_canvas();
        self.apply_services("Canvas is off");
    }

    /// Turns Discord on or off. Discord asks for no sign in. It trusts
    /// whatever runs on the same computer, so the application ID is enough.
    fn discord_toggle(self: &Rc<Self>) {
        self.save_services();
        let on = {
            let mut s = self.settings.borrow_mut();
            let on = s.discord_id().is_empty();
            s.discord_on = if on { "1".into() } else { String::new() };
            if !on {
                s.discord_app.clear();
            }
            on
        };
        self.apply_services(if on {
            "Discord is connected. Your status shows from the next track."
        } else {
            "Discord is unlinked"
        });
    }

    /// Links Discord to the Tonearm account: opens Discord's page in the
    /// browser, then asks the account every few seconds, for five minutes,
    /// whether the user approved there.
    fn discord_account_link(self: &Rc<Self>) {
        let attempt = self.discord_link_try.get() + 1;
        self.discord_link_try.set(attempt);
        self.ui.set_services_note("Opening Discord".into());
        let doing = self.begin("discord-link");
        let services = self.services.clone();
        std::thread::spawn(move || {
            let url = match tonearm_core::discord_link::begin() {
                Ok(url) => url,
                Err(message) => {
                    on_ui(move |app| app.ui.set_services_note(plain(&message).into()));
                    return;
                }
            };
            services::open_browser(&url);
            drop(doing);
            on_ui(move |app| {
                if app.discord_link_try.get() == attempt {
                    app.ui.set_discord_account_waiting(true);
                    app.ui.set_services_note("".into());
                }
            });
            let deadline = Instant::now() + Duration::from_secs(300);
            let linked = loop {
                std::thread::sleep(Duration::from_secs(3));
                match tonearm_core::discord_link::refresh() {
                    Ok(link) if link.linked => break Some(link),
                    _ if Instant::now() < deadline => {}
                    _ => break None,
                }
            };
            if linked.is_some() {
                services.send(services::Event::DiscordLinkChanged);
            }
            on_ui(move |app| {
                if app.discord_link_try.get() != attempt {
                    return; // A newer attempt took over, or the user unlinked.
                }
                app.ui.set_discord_account_waiting(false);
                app.show_services();
                app.ui.set_services_note(match linked {
                    Some(link) => format!("Discord is linked as {}. Your status shows from any of your devices.", link.username).into(),
                    None => "Discord did not confirm in time. Press Link Discord to try again.".into(),
                });
            });
        });
    }

    /// Unlinks Discord from the Tonearm account, for every device.
    fn discord_account_unlink(self: &Rc<Self>) {
        let Some(doing) = self.begin("discord-link") else { return };
        self.discord_link_try.set(self.discord_link_try.get() + 1);
        self.ui.set_discord_account_waiting(false);
        let services = self.services.clone();
        std::thread::spawn(move || {
            let result = tonearm_core::discord_link::unlink();
            if result.is_ok() {
                services.send(services::Event::DiscordLinkChanged);
            }
            on_ui(move |app| {
                drop(doing);
                app.show_services();
                app.ui.set_services_note(match result {
                    Ok(()) => "Discord is unlinked from your Tonearm account".into(),
                    Err(message) => plain(&message).into(),
                });
            });
        });
    }

    /// Picks what Discord shows in the member list: 0 artist, 1 song, 2 app.
    fn discord_status(self: &Rc<Self>, choice: i32) {
        self.settings.borrow_mut().discord_status = match choice {
            1 => "song",
            2 => "app",
            _ => "artist",
        }
        .to_string();
        self.apply_services("");
        // Shared with the account's other devices.
        self.sync_settings_soon();
    }

    /// Turns the Listen along button for a hosted Party on or off.
    fn discord_party_button(self: &Rc<Self>, on: bool) {
        self.settings.borrow_mut().discord_party_button = if on { "1" } else { "" }.to_string();
        self.apply_services("");
        self.sync_settings_soon();
    }

    /// Discord's Last.fm plays switch: the play count in the cover's hover
    /// text. Shared with the account's other devices.
    fn discord_plays(self: &Rc<Self>, on: bool) {
        self.settings.borrow_mut().discord_plays = if on { "1" } else { "" }.to_string();
        self.apply_services("");
        self.sync_settings_soon();
    }

    /// Last.fm's Loved songs switch. Kept on this device only, with its
    /// Last.fm sign in.
    fn lastfm_love(self: &Rc<Self>, on: bool) {
        self.settings.borrow_mut().lastfm_love = if on { "1" } else { "" }.to_string();
        self.apply_services("");
    }

    /// Tells Last.fm of a like or a like taken back, when that is on.
    fn lastfm_love_song(&self, item: &Item, on: bool) {
        let (artist, _, _) = credits_with_album(item);
        let artist = lead_artist(item, &artist);
        self.services.send(services::Event::Love { title: item.title.clone(), artist, on });
    }

    /// Connects Last.fm, or disconnects it when it is connected. Connecting
    /// opens the approval page and waits for the user to approve there.
    fn lastfm_connect(self: &Rc<Self>) {
        self.save_services();
        if !self.settings.borrow().lastfm_session.is_empty() {
            {
                let mut s = self.settings.borrow_mut();
                s.lastfm_session.clear();
                s.lastfm_user.clear();
            }
            self.lastfm_token.borrow_mut().clear();
            self.apply_services("Last.fm is unlinked");
            return;
        }
        let (key, secret) = {
            let s = self.settings.borrow();
            let (key, secret) = s.lastfm_keys();
            (key.to_string(), secret.to_string())
        };
        if key.is_empty() || secret.is_empty() {
            self.ui
                .set_services_note("Enter your Last.fm API key and shared secret first.".into());
            return;
        }
        let Some(doing) = self.begin("lastfm-link") else { return };
        self.ui.set_services_note("Opening Last.fm".into());
        std::thread::spawn(move || {
            let (token, url) = match services::lastfm_begin(&key, &secret) {
                Ok(begun) => begun,
                Err(message) => {
                    on_ui(move |app| app.ui.set_services_note(plain(&message).into()));
                    return;
                }
            };
            services::open_browser(&url);
            drop(doing);
            {
                let token = token.clone();
                on_ui(move |app| {
                    *app.lastfm_token.borrow_mut() = token;
                    app.ui.set_services_note(
                        "Approve Tonearm in the browser page that opened. Tonearm connects by itself once you do."
                            .into(),
                    );
                });
            }
            // Last.fm has no callback for desktop apps, so we ask until the
            // user has approved.
            let deadline = Instant::now() + Duration::from_secs(180);
            let result = loop {
                std::thread::sleep(Duration::from_secs(3));
                match services::lastfm_finish(&key, &secret, &token) {
                    Ok(session) => break Some(session),
                    Err(_) if Instant::now() < deadline => {}
                    Err(_) => break None,
                }
            };
            on_ui(move |app| {
                if *app.lastfm_token.borrow() != token {
                    return; // A newer attempt took over, or the user disconnected.
                }
                app.lastfm_token.borrow_mut().clear();
                match result {
                    Some((session, user)) => {
                        {
                            let mut s = app.settings.borrow_mut();
                            s.lastfm_session = session;
                            s.lastfm_user = user;
                        }
                        app.apply_services("Last.fm is connected");
                    }
                    None => app.ui.set_services_note(
                        "Last.fm did not confirm in time. Press Connect to try again.".into(),
                    ),
                }
            });
        });
    }

    // ------------------------------------------------------------- sign in

    /// The internet came or went. Back, whatever failed without it is
    /// asked for again.
    fn online_changed(self: &Rc<Self>, online: bool) {
        self.ui.set_online(online);
        if !online {
            let failed = self.ui.get_page_failed();
            if !failed.title.is_empty() {
                self.show_cannot_load(&failed.line);
            }
            return;
        }
        offline::connection_changed();
        self.friends_refresh();
        if self.ui.get_lyrics_state() >= 4 {
            self.lyrics.borrow_mut().generation = 0;
            self.load_lyrics();
        }
        // Signed in, but not yet known as whom: finding out opens the page
        // again as well.
        if self.client.signed_in() && self.ui.get_account_name().is_empty() {
            self.check_account(false);
        } else if !self.ui.get_page_failed().title.is_empty() {
            self.retry_page();
        }
    }

    fn show_cannot_load(&self, message: &str) {
        let now = tonearm_core::plain::cannot_load(message, self.ui.get_online());
        self.ui.set_page_failed(CannotLoad { title: now.title.into(), line: now.line.into(), downloads: now.downloads });
    }

    /// Asks again for a page that couldn't load.
    fn retry_page(self: &Rc<Self>) {
        let current = self.history.borrow().last().cloned();
        if let Some(route) = current {
            self.open(route, false);
        }
    }

    /// Asks YouTube Music who is signed in. `fresh`: just now, by a button
    /// that waits for it, rather than a sign in kept from before.
    fn check_account(self: &Rc<Self>, fresh: bool) {
        let client = self.client.clone();
        let doing = if fresh { self.begin("sign-in") } else { None };
        self.api.run(move || {
            let result = client.account();
            let news = matches!(&result, Ok(Some(account)) if tonearm_core::youtube_account::arrived(account));
            drop(doing);
            on_ui(move |app| match result {
                Ok(Some(account)) => {
                    app.ui.set_signed_in(true);
                    app.ui.set_account_name(account.name.into());
                    app.ui.set_account_handle(account.handle.into());
                    *app.account_photo.borrow_mut() = account.photo;
                    app.show_you();
                    app.show_youtube_note();
                    if news {
                        app.sync_settings_soon();
                    }
                    app.ui.set_settings_note("".into());
                    let current = app.history.borrow().last().cloned();
                    if let (Some(route), true) = (current, app.ui.get_nav() != 3) {
                        app.open(route, false);
                    }
                }
                Ok(None) => {
                    app.drop_sign_in();
                    app.ui.set_settings_note(
                        "YouTube Music did not accept that cookie. Copy a fresh one and try again."
                            .into(),
                    );
                }
                // YouTube turned the sign in away. Kept, every page would
                // ask with it and fail, Library blank, so the app goes on
                // signed out. Just signed in, Google let the account in but
                // YouTube didn't: an age check, or a school, work or child
                // account with YouTube switched off, and signing in again
                // would not help.
                Err(message) if message.starts_with("YouTube Music rejected the sign in") => {
                    app.drop_sign_in();
                    // A page that failed with the old sign in opens again
                    // as it is signed out.
                    let current = app.history.borrow().last().cloned();
                    if let Some(route) = current {
                        app.open(route, false);
                    }
                    app.ui.set_settings_note(
                        if fresh {
                            "YouTube won't let this account sign in. Open music.youtube.com in a browser with it to see why, for example an age check."
                        } else {
                            "YouTube Music no longer accepts your sign in. Sign in again in Settings."
                        }
                        .into(),
                    );
                }
                // Not reached: still signed in, as far as anyone knows.
                Err(message) => {
                    app.ui.set_signed_in(app.client.signed_in());
                    app.ui.set_settings_note(plain(&message).into());
                }
            });
        });
    }

    /// Signs in with a cookie pasted from a browser.
    fn save_cookie(self: &Rc<Self>, raw: &str) {
        let Some(cookie) = innertube::normalize_cookie(raw) else {
            self.ui.set_settings_note(
                "That is not a YouTube Music cookie. It must contain SAPISID.".into(),
            );
            return;
        };
        self.sign_in_with(&cookie, false);
    }

    /// Signs in with a cookie header. `own` says it came from Tonearm's own
    /// sign in window, so Tonearm holds the session's only copy and the
    /// core may rotate it. A pasted cookie is shared with the browser.
    fn sign_in_with(self: &Rc<Self>, cookie: &str, own: bool) {
        tonearm_core::youtube_account::arriving();
        self.client.set_session(Some(cookie), own);
        forget_pages();
        // Signed in, the lookup can also ask as YouTube Music's web client.
        if let Some(resolver) = &self.resolver {
            resolver.set_cookie(Some(cookie.to_string()));
        }
        if let Err(message) = store::save("session", cookie) {
            self.toast_problem(format!("Could not save the sign in: {message}"));
        }
        if own {
            let _ = store::save(OWN_SESSION, "1");
        } else {
            store::clear(OWN_SESSION);
        }
        self.ui.set_cookie_paste_open(false);
        self.ui.set_settings_note("".into());
        self.check_account(true);
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn open_sign_in(self: &Rc<Self>) {
        self.ui.set_settings_note("".into());
        sign_in::open(self);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn open_sign_in(self: &Rc<Self>) {
        self.ui.set_cookie_paste_open(true);
    }

    /// Asks GitHub for a newer release. A quiet check only speaks up when
    /// there is one, so a failed check at start up stays out of the way.
    /// `preview` shows the new-version dialog for the latest release even
    /// when this version is as new (`tonearm --preview-update`).
    fn check_update(self: &Rc<Self>, quiet: bool, preview: bool) {
        if self.ui.get_update_busy() {
            return;
        }
        self.ui.set_update_busy(true);
        if !quiet {
            self.ui.set_update_note("".into());
        }
        let http = self.http.clone();
        self.api.run(move || {
            let result = if preview { update::check_as(&http, "0.0.0") } else { update::check(&http) };
            let ready = match &result {
                Ok(Some(release)) => update::is_here(release),
                Ok(None) => {
                    update::forget();
                    false
                }
                Err(_) => false,
            };
            on_ui(move |app| {
                app.ui.set_update_busy(false);
                match result {
                    Ok(Some(release)) => {
                        let how = if ready { "is ready to install" } else { "is available" };
                        app.ui.set_update_note(format!("Tonearm {} {how}.", release.version).into());
                        app.ui.set_update_ready(ready);
                        app.ui.set_update_available(true);
                        app.ui.set_update_version(release.version.trim_start_matches('v').into());
                        let size = release.size();
                        app.ui.set_update_size(if size > 0 { megabytes(size).into() } else { "".into() });
                        app.ui.set_update_date(update::release_day(&release.published).into());
                        let lines: Vec<NoteLine> = update::note_lines(&release.notes)
                            .into_iter()
                            .map(|(kind, text)| {
                                // Headings are bold, drawn as Markdown's bold.
                                let markdown = if kind == 1 { format!("**{}**", text.replace("**", "")) } else { text };
                                let styled = slint::StyledText::from_markdown(&markdown)
                                    .unwrap_or_else(|_| slint::StyledText::from_plain_text(&markdown));
                                NoteLine { kind, text: styled }
                            })
                            .collect();
                        app.ui.set_update_notes(ModelRc::new(VecModel::from(lines)));
                        // A version not told of yet opens the dialog, as
                        // on the phone, once each time the app starts.
                        let new = app.release.borrow().as_ref().map(|r| r.version != release.version).unwrap_or(true);
                        *app.release.borrow_mut() = Some(release);
                        if quiet && !ready && fetches_updates() {
                            app.install_update(false);
                        } else if quiet && new {
                            app.show_update();
                        }
                    }
                    Ok(None) => {
                        app.ui.set_update_available(false);
                        if !quiet {
                            app.ui
                                .set_update_note("You have the latest version.".into());
                        }
                    }
                    Err(message) => {
                        if !quiet {
                            app.ui.set_update_note(plain(&message).into());
                        }
                    }
                }
            });
        });
    }

    /// Downloads the update found, or installs it once it is here. `asked`
    /// is false for one that downloads by itself. Tonearm restarts on it only
    /// for a click on one that was ready, or with the dialog still open:
    /// otherwise it waits, so the music isn't cut off.
    fn install_update(self: &Rc<Self>, asked: bool) {
        let Some(release) = self.release.borrow().clone() else {
            return;
        };
        if self.ui.get_update_busy() {
            return;
        }
        let ready = self.ui.get_update_ready();
        self.ui.set_update_busy(true);
        self.ui.set_update_downloading(true);
        self.ui.set_update_error("".into());
        self.ui.set_update_progress(-1.0);
        self.ui
            .set_update_note(format!("Downloading Tonearm {}", release.version).into());
        let http = self.http.clone();
        self.api.run(move || {
            // Told on screen each whole percent, not every chunk.
            let mut shown = -1i64;
            let result = update::fetch(&http, &release, |done, size| {
                if size == 0 {
                    return;
                }
                let percent = (done * 100 / size) as i64;
                if percent != shown {
                    shown = percent;
                    on_ui(move |app| {
                        app.ui.set_update_progress(done as f32 / size as f32);
                        app.ui.set_update_downloaded(format!("{} of {}", megabytes(done), megabytes(size)).into());
                    });
                }
            });
            on_ui(move |app| {
                if result.is_ok() && asked && (ready || app.ui.get_update_dialog_open()) {
                    app.ui.set_update_note("Restarting".into());
                    app.audio.stop();
                    update::restart();
                    return;
                }
                app.ui.set_update_busy(false);
                app.ui.set_update_downloading(false);
                app.ui.set_update_ready(result.is_ok());
                match result {
                    Ok(()) => {
                        let note = format!("Tonearm {} is ready to install.", release.version);
                        app.ui.set_update_note(note.as_str().into());
                        app.tell_of_update(note);
                    }
                    Err(message) if asked => {
                        app.ui.set_update_error(plain(&message).into());
                        app.ui.set_update_note(plain(&message).into());
                    }
                    Err(message) => {
                        eprintln!("update: {message}");
                        let note = format!("Tonearm {} is available.", release.version);
                        app.ui.set_update_note(note.as_str().into());
                        app.tell_of_update(note);
                    }
                }
            });
        });
    }

    /// Says how a download in the background went, without a dialog over
    /// what is being done. In the tray, the dialog waits for the window.
    fn tell_of_update(self: &Rc<Self>, note: String) {
        if self.ui.window().is_visible() {
            self.toast_with(note, "What's new", |app| app.show_update());
        } else {
            self.show_update();
        }
    }

    fn show_update(&self) {
        self.ui.set_update_error("".into());
        self.ui.set_update_dialog_open(true);
    }

    /// Looks for a new version now and then, for a Tonearm left open for
    /// days, when it may download by itself.
    fn schedule_update_checks(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.update_timer.start(TimerMode::Repeated, UPDATE_CHECK, move || {
            if let Some(app) = weak.upgrade().filter(|_| fetches_updates()) {
                app.check_update(true, false);
            }
        });
    }

    /// Lets go of the YouTube Music sign in everywhere it is held.
    fn drop_sign_in(&self) {
        // The client first, so a refresh under way cannot save it again.
        self.client.set_cookie(None);
        store::clear("session");
        store::clear(OWN_SESSION);
        if let Some(resolver) = &self.resolver {
            resolver.set_cookie(None);
        }
        self.ui.set_signed_in(false);
    }

    fn sign_out(self: &Rc<Self>) {
        self.drop_sign_in();
        forget_pages();
        tonearm_core::youtube_account::left();
        self.ui.set_account_name("".into());
        self.ui.set_account_handle("".into());
        self.account_photo.borrow_mut().clear();
        self.show_you();
        self.show_youtube_note();
        self.sync_settings_soon();
    }

    /// Opens the profile page over the current page, as Settings does: who
    /// is signed in, what the history on this computer says you play, and
    /// the services Tonearm reports to.
    fn show_profile(self: &Rc<Self>) {
        self.ui.set_mix_full(false);
        let (played, artists, (songs, artist_count, opened)) = {
            let taste = self.taste.borrow();
            (taste.recent(true, 12), taste.top_artist_names(5), taste.counts())
        };
        let generation = {
            let mut profile = self.profile.borrow_mut();
            profile.generation += 1;
            profile.generation
        };
        let cards: Vec<ItemData> = played
            .iter()
            .enumerate()
            .map(|(index, item)| {
                self.item_data(item, index, 156, Target::Profile { generation, index })
            })
            .collect();
        let model = Rc::new(VecModel::from(cards));
        let ui = &self.ui;
        ui.set_profile_played(ModelRc::from(model.clone()));
        ui.set_profile_artists(ModelRc::new(VecModel::from(
            artists.iter().map(|a| a.as_str().into()).collect::<Vec<SharedString>>(),
        )));
        ui.set_profile_songs(songs as i32);
        ui.set_profile_artist_count(artist_count as i32);
        ui.set_profile_opened(opened as i32);
        *self.profile.borrow_mut() = Profile { generation, played, artists, model: Some(model) };
        self.show_profile_photo();
        ui.set_nav(5);
        self.load_lastfm_stats();
    }

    /// The profile's Last.fm stats for the period picked, from Last.fm (or
    /// the last hour's). The totals and lists keep their room while they
    /// load; one asked for since wins.
    fn load_lastfm_stats(self: &Rc<Self>) {
        let user = self.settings.borrow().lastfm_user.clone();
        if user.is_empty() {
            return;
        }
        let period = self.ui.get_lastfm_period().max(0) as u32;
        let mut view = self.ui.get_lastfm_view();
        view.busy = true;
        view.error = "".into();
        self.ui.set_lastfm_view(view);
        std::thread::spawn(move || {
            let result = tonearm_core::lastfm_stats::stats(&user, tonearm_core::lastfm_stats::Period::from_index(period));
            on_ui(move |app| {
                // Another period picked, or another Last.fm linked, meanwhile.
                if app.ui.get_lastfm_period().max(0) as u32 != period || app.settings.borrow().lastfm_user != user {
                    return;
                }
                app.ui.set_lastfm_view(lastfm_view(result));
            });
        });
    }

    fn show_profile_photo(self: &Rc<Self>) {
        let photo = self.you.borrow().photo.clone();
        if photo.is_empty() {
            return;
        }
        if let Some(image) = self.thumb(&photo, 112, Target::ProfilePhoto { picture: self.you_picture.get() }) {
            self.ui.set_profile_art(image);
            self.ui.set_profile_has_art(true);
        }
    }

    /// A card under Played lately: plays it, as a click on Home does.
    fn profile_played(self: &Rc<Self>, index: usize) {
        let item = self.profile.borrow().played.get(index).cloned();
        if let Some(item) = item {
            self.open_item(item);
        }
    }

    /// One of the top artists: searches for them.
    fn profile_artist(self: &Rc<Self>, index: usize) {
        let name = self.profile.borrow().artists.get(index).cloned();
        if let Some(name) = name {
            self.ui.set_search_text(name.as_str().into());
            self.open(Route::Search(name, 0), true);
        }
    }
}

/// Whether the window's page `nav` lies over the page last opened, which Back
/// shows again: Settings, the profile, Mixes to fix, Listening stats and Song
/// lab. The window's `covered` says the same.
fn covers_page(nav: i32) -> bool {
    matches!(nav, 3 | 5 | 7 | listening_page::NAV | lab::NAV)
}

/// Fisher Yates with a xorshift seeded from the clock. Good enough for a
/// playlist and it saves a dependency.
/// The songs listed down a page, such as an album's tracks or an artist's
/// top songs. Rows of cards are left out.
fn songs_of(page: &Page) -> Vec<Item> {
    page.shelves
        .iter()
        .filter(|shelf| !shelf.carousel)
        .flat_map(|shelf| &shelf.items)
        .filter(|item| item.video_id.is_some())
        .cloned()
        .collect()
}

/// A number from 0 to below `n`, different from call to call, for placing
/// one song at a time somewhere random.
fn random_below(n: usize) -> usize {
    static STATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut seed = STATE.load(Ordering::Relaxed);
    if seed == 0 {
        seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            | 1;
    }
    seed ^= seed << 13;
    seed ^= seed >> 7;
    seed ^= seed << 17;
    STATE.store(seed, Ordering::Relaxed);
    (seed % n.max(1) as u64) as usize
}

fn shuffled(songs: Vec<Item>) -> Vec<Item> {
    tonearm_core::queue::shuffled(songs)
}

/// A mood or genre's cover: it has none of its own, only a colour, here
/// darker towards the bottom right.
fn mood_art(color: u32) -> Image {
    const SIDE: u32 = 32;
    let [_, r, g, b] = color.to_be_bytes();
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(SIDE, SIDE);
    for (at, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (at as u32 % SIDE, at as u32 / SIDE);
        let light = 1.0 - 0.6 * (x + y) as f32 / (2 * SIDE - 2) as f32;
        let [r, g, b] = [r, g, b].map(|part| (f32::from(part) * light) as u8);
        *pixel = slint::Rgba8Pixel { r, g, b, a: 255 };
    }
    Image::from_rgba8(pixels)
}

/// Whether a character is of a script written without spaces, where a row may
/// break between any two: kana and Han. Korean spaces its words.
fn is_spaceless(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x33FF       // CJK radicals, punctuation, kana, compatibility
        | 0x3400..=0x4DBF     // CJK extension A
        | 0x4E00..=0x9FFF     // CJK ideographs
        | 0xF900..=0xFAFF     // CJK compatibility ideographs
        | 0xFE30..=0xFE4F     // CJK compatibility forms
        | 0xFF00..=0xFFE6     // full-width forms
        | 0x20000..=0x3FFFD)  // CJK extensions B on
}

/// Whether a row may break between two characters next to each other. Not
/// before what closes the words it follows.
fn breaks_between(before: char, after: char) -> bool {
    is_spaceless(before) && is_spaceless(after) && !"、。，．・：；？！」』）】〉》〕ーぁぃぅぇぉっゃゅょァィゥェォッャュョ".contains(after)
}

/// Breaks a lyric line into rows no wider than `room`, in sizes of its font
/// (see `blur::width`). Breaks fall only between words, so a syllable sweep
/// never splits a word.
fn wrap(line: &lyrics::Line, room: f32) -> Vec<(String, Vec<lyrics::Syllable>)> {
    let mut rows: Vec<(String, Vec<lyrics::Syllable>)> = vec![Default::default()];
    let mut add = |text: &str, syllables: &mut Vec<lyrics::Syllable>| {
        let row = rows.last().unwrap();
        // The space after a row's last word isn't drawn.
        if !row.0.is_empty() && blur::width(format!("{}{text}", row.0).trim_end()) > room {
            rows.push(Default::default());
        }
        let row = rows.last_mut().unwrap();
        row.0.push_str(text);
        row.1.append(syllables);
    };
    if line.syllables.is_empty() {
        let text = line.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut start = 0;
        let mut chars = text.char_indices().peekable();
        while let Some((_, c)) = chars.next() {
            let ends = match chars.peek() {
                Some(&(_, next)) => c == ' ' || breaks_between(c, next),
                None => true,
            };
            if ends {
                let end = chars.peek().map_or(text.len(), |&(at, _)| at);
                add(&text[start..end], &mut Vec::new());
                start = end;
            }
        }
        return rows;
    }
    let mut word: Vec<lyrics::Syllable> = Vec::new();
    for (index, syllable) in line.syllables.iter().enumerate() {
        word.push(syllable.clone());
        let next = line.syllables.get(index + 1).map(|next| next.text.chars().next());
        let between = |next: Option<char>| syllable.text.chars().last().zip(next).is_some_and(|(a, b)| breaks_between(a, b));
        if syllable.text.ends_with(' ') || next.is_none_or(between) {
            let text: String = word.iter().map(|s| s.text.as_str()).collect();
            add(&text, &mut word);
        }
    }
    rows
}

/// The Downloads page's key, for its mix mode and play button.
const DOWNLOADS_KEY: &str = "tonearm:downloads";

/// Saved beside "session" when the sign in came from Tonearm's own window,
/// so the core may rotate it. Left out for a pasted cookie.
const OWN_SESSION: &str = "session-own";

/// Signs the client in with the saved session, as it was signed in.
fn load_session(client: &Client) -> Option<String> {
    let cookie = store::load("session")?;
    let own = store::load(OWN_SESSION).is_some();
    client.set_session(Some(&cookie), own).then_some(cookie)
}

/// `tonearm --probe search <query>` and friends print parsed results, so we
/// can check the parsers against the live service without the UI.
fn probe(args: &[String]) {
    let client = Client::new();
    // Used as a pasted sign in, so it is never rotated: new cookies would
    // die with this run and leave the app's saved ones refused.
    if let Some(cookie) = load_session(&client).filter(|_| args.first().map(String::as_str) != Some("rotate")) {
        client.set_session(Some(&cookie), false);
    }
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
    let page = match arg(0) {
        // `--probe rotate` rotates the saved sign in once, as the app does
        // every ten minutes, and saves the result. Only a sign in made in
        // Tonearm's own window is rotated; a pasted one is left alone.
        // Prints the names of the cookies that changed, never values.
        "rotate" => {
            if !client.signed_in() {
                return println!("error: not signed in");
            }
            client.on_cookie_change(|cookie| match store::save("session", cookie) {
                Ok(()) => println!("saved the new cookies"),
                Err(e) => println!("error: saving: {e}"),
            });
            let before = client.cookie().unwrap_or_default();
            match client.rotate_now() {
                Ok(changed) => {
                    let after = client.cookie().unwrap_or_default();
                    println!("rotated, changed {changed}: {:?}", innertube::cookies::changed_names(&before, &after));
                }
                Err(e) => return println!("error: {e}"),
            }
            match client.account() {
                Ok(Some(account)) => println!("still signed in as {}", account.name),
                Ok(None) => println!("error: YouTube Music no longer knows the account"),
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // As the app's All tab: with songs only YouTube's search has.
        "search" => tonearm_core::youtube_songs::search_in(&client, arg(1), 0),
        // One results tab as the app asks for it: --probe search-tab <tab> <query>
        // [file], saving YouTube Music's raw answer for the playlists code to file.
        "search-tab" => {
            println!("signed in {}", client.signed_in());
            if !arg(3).is_empty() {
                let raw = client.raw_search(arg(2), "EgeKAQQoAEABagwQDhAKEAMQBBAJEAU=");
                let _ = std::fs::write(arg(3), raw.map(|v| v.to_string()).unwrap_or_else(|e| e));
            }
            tonearm_core::youtube_songs::search_in(&client, arg(2), arg(1).parse().unwrap_or(5))
        }
        "suggest" => client.suggest(arg(1)).map(|(queries, items)| {
            for query in &queries {
                println!("query {query:?}");
            }
            Page {
                shelves: vec![innertube::model::Shelf {
                    title: "Items".into(),
                    carousel: false,
                    items,
                    more: None,
                    ..Default::default()
                }],
                ..Page::default()
            }
        }),
        // As the app opens pages: with an artist's next release.
        // What Add to playlist lists for a song: --probe save-targets <video id>
        "save-targets" => {
            match client.save_targets(arg(1)) {
                Ok(targets) => {
                    for t in &targets {
                        println!("{} {:?} | {:?} | in: {} | art: {}", t.id, t.title, t.line, t.contains, !t.art.is_empty());
                    }
                    // What reading the playlists finds, for a track YouTube can't see.
                    client.youtube_playlists_with(arg(1), &targets, |id| println!("read in: {id}"));
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        "browse" => tonearm_core::upcoming::browse(&client, arg(1), None),
        "library" => tonearm_core::my_playlists::library_page(&client),
        // An album page after a song on it was played, as when its link is
        // followed from Now playing: --probe album-after <video id> <album id>
        // A browse as another client of music.youtube.com, saved raw:
        // --probe raw-as <client> <version> <browse id> <file>
        // Any request, its answer saved raw: --probe raw-post <endpoint> <body json> <file>
        "raw-post" => {
            // An endpoint starting "yt:" goes to YouTube itself.
            let answer = serde_json::from_str(arg(2)).map_err(|e| e.to_string()).and_then(|body| match arg(1).strip_prefix("yt:") {
                Some(endpoint) => client.post_youtube(endpoint, body),
                None => client.post(arg(1), body),
            });
            match answer {
                Ok(json) => {
                    let _ = std::fs::write(arg(3), json.to_string());
                    println!("saved");
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // A page opened with params, saved raw: --probe raw-params <id> <params> <file>
        "raw-params" => {
            match client.post("browse", serde_json::json!({"browseId": arg(1), "params": arg(2)})) {
                Ok(json) => {
                    let _ = std::fs::write(arg(3), json.to_string());
                    println!("saved");
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        "raw-as" => {
            match client.post_as("https://music.youtube.com", arg(1), arg(2), "browse", serde_json::json!({"browseId": arg(3)})) {
                Ok(json) => {
                    let _ = std::fs::write(arg(4), json.to_string());
                    println!("saved");
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // Makes an empty playlist, saves its page raw and as parsed, and
        // deletes it again: --probe empty-playlist <file>
        "empty-playlist" => {
            let id = match client.create_playlist("Tonearm empty test", &[]) {
                Ok(id) => id,
                Err(e) => return println!("error: {e}"),
            };
            let browse = if id.starts_with("VL") { id.clone() } else { format!("VL{id}") };
            std::thread::sleep(Duration::from_secs(arg(2).parse().unwrap_or(0)));
            if let Ok(json) = client.post("browse", serde_json::json!({"browseId": browse})) {
                let _ = std::fs::write(arg(1), json.to_string());
                let page = innertube::parse::page(&json);
                println!("header {:?}", page.header.as_ref().map(|h| (&h.title, &h.label, h.editable)));
                println!("shelves {}", page.shelves.len());
            }
            match client.delete_playlist(id.trim_start_matches("VL")) {
                Ok(()) => println!("deleted"),
                Err(e) => println!("error deleting {id}: {e}"),
            }
            return;
        }
        "album-after" => {
            let _ = client.queue(Some(arg(1)), None);
            tonearm_core::upcoming::browse(&client, arg(2), None)
        }
        // A video's chapters, as the expanded view lists them.
        // --probe chapters <video id>
        "chapters" => {
            match tonearm_core::chapters::fetch(&client, arg(1)) {
                Ok(chapters) => {
                    for c in &chapters {
                        println!("{:>8} ms  {}  {}", c.start_ms, c.title, if c.thumb.is_empty() { "" } else { "(still)" });
                    }
                    println!("{} chapters", chapters.len());
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // A video's written captions, as the lyrics they would make.
        // --probe captions <video id>
        "captions" => {
            match tonearm_core::captions::fetch(&client, arg(1)) {
                Some(lines) => {
                    for l in &lines {
                        println!("{:>8} {:>8}  {}", l.start, l.end, l.text);
                    }
                    println!("{} lines", lines.len());
                }
                None => println!("no written captions"),
            }
            return;
        }
        // The Tonearm Mixes this computer would make today, without
        // sending them to the account. --probe dj
        // Today, and the day of the mixes kept here and on the account.
        // --probe dj-days
        // Today's mixes as Home would get them, then the days again: when
        // the account's are an older Tonearm's, these are sent in their
        // place. --probe dj-send
        "dj-send" => {
            let mixes = tonearm_core::dj::mixes(&client);
            println!("{} mixes here", mixes.len());
            std::thread::sleep(std::time::Duration::from_secs(6));
            for line in tonearm_core::dj::days() {
                println!("{line}");
            }
            return;
        }
        "dj-days" => {
            for line in tonearm_core::dj::days() {
                println!("{line}");
            }
            return;
        }
        "dj" => {
            for line in tonearm_core::dj::preview(&client) {
                println!("{line}");
            }
            return;
        }
        // YouTube's own watch page data for a video, as JSON.
        // --probe next-raw <video id>
        "next-raw" => {
            match client.post_youtube("next", serde_json::json!({ "videoId": arg(1) })) {
                Ok(v) => println!("{v}"),
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // A page and every page after it, as scrolling to the end loads
        // them: how many items each brings, and where it stops.
        // --probe all <browse id>
        "all" => {
            let mut page = match client.browse(arg(1), None) {
                Ok(page) => page,
                Err(e) => return println!("error: {e}"),
            };
            let mut total = 0;
            for round in 0.. {
                let count: usize = page.shelves.iter().map(|s| s.items.len()).sum();
                total += count;
                println!("page {round}: {count} items, {total} in all, more {}", page.continuation.is_some());
                for item in page.shelves.iter().flat_map(|s| s.items.iter()) {
                    println!("   {} | {} | {:?}", item.title, item.subtitle, item.browse_id);
                }
                let Some(token) = page.continuation.clone() else { break };
                page = match client.more(&token) {
                    Ok(next) => next,
                    Err(e) => return println!("error on page {}: {e}", round + 1),
                };
            }
            return;
        }
        // Home as the app puts it together, with nothing of this
        // computer's history: --probe home
        "home" => tonearm_core::home::compose(
            tonearm_core::home::fetch(&client),
            &mut history::History::load(),
        ),
        "featured" => client.search_featured(arg(1)),
        "explore" => tonearm_core::explore::fetch(&client),
        // `--probe cast` lists the Cast devices on the network for ten
        // seconds, and what each is running. It changes nothing on them.
        "cast" => {
            let finder = cast::Finder::start(|| {});
            std::thread::sleep(Duration::from_secs(10));
            for device in finder.devices() {
                println!(
                    "{} | {} | {} | group {} | screen {} | {}",
                    device.name, device.model, device.addr, device.group, device.screen, device.id
                );
                match cast::status(&device) {
                    Ok(status) => {
                        let apps: Vec<&str> = status["applications"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|a| a["displayName"].as_str()).collect())
                            .unwrap_or_default();
                        println!("    running {apps:?}, volume {}", status["volume"]["level"]);
                    }
                    Err(e) => println!("    status: {e}"),
                }
            }
            return;
        }
        "queue" => client.queue(Some(arg(1)), None).map(|(items, _)| Page {
            shelves: vec![innertube::model::Shelf {
                title: "Queue".into(),
                carousel: false,
                items,
                more: None,
                ..Default::default()
            }],
            ..Page::default()
        }),
        // A music video's picture: --probe video <videoId>. Finds the stream,
        // checks the link opens, and decodes a few frames of it.
        // `--probe song-version <search>`: the song found for the top music
        // video of a search, which plays in its place when videos don't show.
        "song-version" => {
            let page = match client.search_in(arg(1), 2) {
                Ok(page) => page,
                Err(e) => return println!("error: {e}"),
            };
            let Some(video) = page.shelves.iter().flat_map(|s| s.items.iter()).find(|i| i.video_id.is_some()) else {
                return println!("no video found");
            };
            println!("video: {} | {}", video.title, video.subtitle);
            match client.song_version(video) {
                Ok(Some(song)) => println!("song: {} | {} | {}", song.video_id.unwrap_or_default(), song.title, song.subtitle),
                Ok(None) => println!("no sure song"),
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // `--probe album <search>`: the album found for each of the first
        // songs and videos of a search, which name none themselves.
        "album" => {
            let page = match client.search(arg(1)) {
                Ok(page) => page,
                Err(e) => return println!("error: {e}"),
            };
            for item in page.shelves.iter().flat_map(|s| s.items.iter()).filter(|i| i.video_id.is_some()).take(4) {
                let found = tonearm_core::song_version::album_of(&client, item);
                println!("{} | {} -> {:?}", item.title, item.subtitle, found);
            }
            return;
        }
        // `--probe video-full <id>`: plays the video as fullscreen does, up
        // to 1080 lines at 1920 wide, for 15 s, with the frames shown each
        // second, the longest wait between two, and the time spent in a frame.
        "video-full" => {
            let Some(resolver) = resolver::default() else {
                return println!("error: no resolver");
            };
            let stream = match resolver.resolve_video_up_to(arg(1), tonearm_core::resolver::FULLSCREEN_HEIGHT) {
                Ok(stream) => stream,
                Err(message) => return println!("error: {message}"),
            };
            let itag = stream.url.split("itag=").nth(1).and_then(|s| s.split('&').next()).unwrap_or("?");
            println!("itag {itag}");
            let started = Instant::now();
            let clock: music_video::Clock = Box::new(move || Some((30_000 + started.elapsed().as_millis() as u64, true)));
            let (tx, rx) = std::sync::mpsc::channel::<(Instant, u32, u32, Duration)>();
            let failed = std::sync::Mutex::new(Some(tx.clone()));
            let _clip = music_video::play(
                stream.url.clone(),
                stream.headers.clone(),
                1920,
                clock,
                move |pixels, _| {
                    // What the app does with each frame on its way to the window.
                    let at = Instant::now();
                    let (w, h) = (pixels.width(), pixels.height());
                    let _image = slint::Image::from_rgba8(pixels);
                    let _ = tx.send((at, w, h, at.elapsed()));
                },
                move |message| {
                    println!("failed: {message}");
                    failed.lock().unwrap().take();
                },
            );
            let mut last: Option<Instant> = None;
            let mut second = 0u64;
            let (mut count, mut longest) = (0, Duration::ZERO);
            while started.elapsed() < Duration::from_secs(16) {
                let Ok((at, w, h, _)) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
                if let Some(before) = last {
                    longest = longest.max(at - before);
                }
                last = Some(at);
                count += 1;
                let now = started.elapsed().as_secs();
                if now != second {
                    println!("{second:>2} s: {count} frames, {w}x{h}, longest gap {longest:?}");
                    second = now;
                    count = 0;
                    longest = Duration::ZERO;
                }
            }
            return;
        }
        "video" => {
            let Some(resolver) = resolver::default() else {
                return println!("error: no resolver");
            };
            let started = Instant::now();
            // `--probe video <id> plain`: the single-file MP4 Windows opens.
            let stream = match resolver.resolve_video(arg(1), arg(2) == "plain") {
                Ok(stream) => stream,
                Err(message) => return println!("error: {message}"),
            };
            let itag = stream.url.split("itag=").nth(1).and_then(|s| s.split('&').next()).unwrap_or("?");
            println!("resolved in {:?}: itag {itag}, {:.0} s", started.elapsed(), stream.duration);
            let http = innertube::agent(Duration::from_secs(15));
            for (label, with) in [("without the client's headers", false), ("with them", true)] {
                let mut request = http.get(&stream.url).set("Range", "bytes=0-1023");
                if with {
                    for (key, value) in &stream.headers {
                        request = request.set(key, value);
                    }
                }
                match request.call() {
                    Ok(r) => println!("link {label}: HTTP {}", r.status()),
                    Err(e) => println!("link {label}: {e}"),
                }
            }
            // `--probe video <id> file`: the first 8 MB saved, and decoded
            // from the file instead of the link.
            let source = if arg(2) == "file" {
                let path = std::env::temp_dir().join("tonearm-probe-video.mp4");
                let mut body = Vec::new();
                let read = http
                    .get(&stream.url)
                    .set("Range", "bytes=0-8388607")
                    .call()
                    .map_err(|e| e.to_string())
                    .and_then(|r| std::io::Read::read_to_end(&mut r.into_reader(), &mut body).map_err(|e| e.to_string()));
                if let Err(e) = read.and_then(|_| std::fs::write(&path, &body).map_err(|e| e.to_string())) {
                    return println!("download: {e}");
                }
                println!("saved {} bytes to {}", body.len(), path.display());
                path
            } else {
                std::path::PathBuf::from(&stream.url)
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let failed = tx.clone();
            let started = Instant::now();
            let _clip = if arg(2).is_empty() {
                // As a song would play it, 30 s in: a clock running from there.
                let clock: music_video::Clock =
                    Box::new(move || Some((30_000 + started.elapsed().as_millis() as u64, true)));
                music_video::play(
                    stream.url.clone(),
                    stream.headers.clone(),
                    640,
                    clock,
                    move |pixels, _| {
                        // The fifth frame, to look at.
                        static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        if SEEN.fetch_add(1, Ordering::SeqCst) == 4 {
                            let path = std::env::temp_dir().join("tonearm-probe-frame.png");
                            let saved = image::RgbaImage::from_raw(pixels.width(), pixels.height(), pixels.as_bytes().to_vec())
                                .map(|img| img.save(&path));
                            println!("frame saved to {}: {:?}", path.display(), saved.map(|r| r.is_ok()));
                        }
                        let _ = tx.send(Ok((pixels.width(), pixels.height())));
                    },
                    move |message| {
                        let _ = failed.send(Err(message));
                    },
                )
            } else {
                canvas::Clip::play_at(
                    source,
                    640,
                    false,
                    Duration::ZERO,
                    move |pixels, _| {
                        let _ = tx.send(Ok((pixels.width(), pixels.height())));
                    },
                    move |message| {
                        let _ = failed.send(Err(message));
                    },
                )
            };
            for n in 0..5 {
                match rx.recv_timeout(Duration::from_secs(20)) {
                    Ok(Ok((w, h))) => println!("frame {n}: {w}x{h} at {:?}", started.elapsed()),
                    Ok(Err(message)) => return println!("decode failed: {message}"),
                    Err(_) => return println!("no frame within 20 s"),
                }
            }
            return;
        }
        "play" => {
            let Some(resolver) = resolver::default() else {
                return println!("error: no resolver");
            };
            let started = Instant::now();
            let audio = audio::Audio::new();
            audio.volume(0.0);
            // Plays from the offline cache when the track is there, and
            // fills the cache when it is not, like the app does.
            if let Some(path) = offline::local_file(arg(1)) {
                println!("playing from {}", path.display());
                audio.load(audio::Input::File(path), 1);
            } else {
                let stream = match resolver.resolve(arg(1)) {
                    Ok(stream) => stream,
                    Err(message) => return println!("error: {message}"),
                };
                println!("resolved in {:?}", started.elapsed());
                audio.load(
                    audio::Input::Http {
                        url: stream.url,
                        headers: stream.headers,
                        cache_as: Some(arg(1).to_string()),
                    },
                    1,
                );
            }
            for _ in 0..16 {
                std::thread::sleep(Duration::from_millis(500));
                let status = &audio.status;
                println!(
                    "{:>5?} state {} position {} ms {}",
                    started.elapsed().as_millis(),
                    status.state.load(Ordering::SeqCst),
                    status.position_ms.load(Ordering::SeqCst),
                    status.error.lock().unwrap()
                );
            }
            audio.seek(150.0);
            std::thread::sleep(Duration::from_secs(2));
            println!(
                "after seek to 150 s: state {} position {} ms",
                audio.status.state.load(Ordering::SeqCst),
                audio.status.position_ms.load(Ordering::SeqCst)
            );
            return;
        }
        // `--probe spotify` lists your Spotify playlists, `spotify liked`
        // your Liked Songs, `spotify <playlist id>` one playlist's songs.
        "spotify" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let started = Instant::now();
            let show = |tracks: &[spotify::Track]| {
                for t in tracks.iter().take(15) {
                    println!(
                        "  {} | {} | {} | {:.0}s | {}",
                        t.title,
                        t.artists.join(", "),
                        t.album,
                        t.duration_secs(),
                        t.id
                    );
                }
                println!("  {} songs", tracks.len());
            };
            match arg(1) {
                "" => match spotify::playlists(&http, &cookie) {
                    Ok(lists) => {
                        for l in &lists {
                            println!("{} | {} | {} | {} songs", l.id, l.name, l.owner, l.count);
                        }
                    }
                    Err(e) => println!("error: {e}"),
                },
                "liked" => match spotify::liked(&http, &cookie) {
                    Ok(tracks) => show(&tracks),
                    Err(e) => println!("error: {e}"),
                },
                id => match spotify::playlist(&http, &cookie, id) {
                    Ok((list, tracks)) => {
                        println!("{} by {} ({} songs) {:?}", list.name, list.owner, list.count, list.about);
                        show(&tracks);
                    }
                    Err(e) => println!("error: {e}"),
                },
            }
            println!("took {:?}", started.elapsed());
            return;
        }
        // `--probe spotify-raw <playlist id> <file>` saves Spotify's own
        // answer for a playlist's first songs. Read only.
        "spotify-raw" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            match spotify::playlist_raw(&http, &cookie, arg(1)) {
                Ok(v) => match std::fs::write(arg(2), serde_json::to_string_pretty(&v).unwrap_or_default()) {
                    Ok(()) => println!("saved {}", arg(2)),
                    Err(e) => println!("error: {e}"),
                },
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        // `--probe jam [link]`: the Spotify Jam the account is in, and with a
        // Jam's link, that Jam's details. Read only: joins nothing. Tokens
        // and links are blanked out of what it prints.
        "jam" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let jam = tonearm_core::spotify_jam::redacted;
            match tonearm_core::spotify_jam::current(&http, &cookie) {
                Ok(v) => println!("current: {:#}", jam(&v)),
                Err(e) => println!("current: error: {e}"),
            }
            if !arg(1).is_empty() {
                match tonearm_core::spotify_jam::join_token(&http, arg(1)) {
                    Ok(token) => match tonearm_core::spotify_jam::info(&http, &cookie, &token) {
                        Ok(v) => println!("info: {:#}", jam(&v)),
                        Err(e) => println!("info: error: {e}"),
                    },
                    Err(e) => println!("link: error: {e}"),
                }
            }
            return;
        }
        // `--probe jamjoin <link>`: joins a Spotify Jam, shows what Spotify
        // answers, then leaves it again. This one acts: the account shows up
        // in the Jam, able to control it, for a few seconds.
        "jamjoin" => {
            use tonearm_core::spotify_jam as jam;
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let token = match jam::join_token(&http, arg(1)) {
                Ok(token) => token,
                Err(e) => return println!("link: error: {e}"),
            };
            let joined = match jam::join(&http, &cookie, &token) {
                Ok(v) => v,
                Err(e) => return println!("join: error: {e}"),
            };
            println!("join: {:#}", jam::redacted(&joined));
            std::thread::sleep(Duration::from_secs(3));
            match jam::current(&http, &cookie) {
                Ok(v) => println!("current: {:#}", jam::redacted(&v)),
                Err(e) => println!("current: error: {e}"),
            }
            let id = joined["session_id"].as_str().unwrap_or("");
            match jam::leave(&http, &cookie, id) {
                Ok(v) => println!("leave: ok {:#}", jam::redacted(&v)),
                Err(e) => println!("leave: error: {e}"),
            }
            match jam::current(&http, &cookie) {
                Ok(v) => println!("after leaving: {:#}", jam::redacted(&v)),
                Err(e) => println!("after leaving: {e}"),
            }
            return;
        }
        // `--probe spsync <spotify browse id> <youtube playlist id>`: what
        // the first sync of the two would do, without pairing or changing
        // either.
        "spsync" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let started = Instant::now();
            match syncing::preview(&client, &http, &cookie, arg(1), arg(2)) {
                Ok(text) => print!("{text}"),
                Err(e) => println!("error: {e}"),
            }
            println!("took {:?}", started.elapsed());
            return;
        }
        // `--probe spmatch <playlist id> [count]`: matches a playlist's first
        // songs to YouTube Music, as opening it does, and shows each answer.
        "spmatch" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let tracks = match spotify::playlist(&http, &cookie, arg(1)) {
                Ok((_, tracks)) => tracks,
                Err(e) => return println!("error: {e}"),
            };
            let count = arg(2).parse().unwrap_or(25);
            let started = Instant::now();
            let mut found = 0;
            for t in tracks.iter().take(count) {
                match spotify::find(&client, t) {
                    Some(item) => {
                        found += 1;
                        println!("ok   {} | {} -> {} | {}", t.title, t.artists.join(", "), item.title, item.subtitle);
                    }
                    None => println!("MISS {} | {} ({:.0}s)", t.title, t.artists.join(", "), t.duration_secs()),
                }
            }
            spotify::save_matches();
            println!("{found} of {} matched in {:?}", count.min(tracks.len()), started.elapsed());
            return;
        }
        // `--probe spcopy <browse id>`: what copying a Spotify playlist to
        // YouTube Music would add, without making or changing anything.
        "spcopy" => {
            let http = innertube::agent(Duration::from_secs(15));
            let cookie = services::Settings::load().spotify_cookie;
            let (list, tracks) = match spotify::load(&http, &cookie, arg(1)) {
                Ok(loaded) => loaded,
                Err(e) => return println!("error: {e}"),
            };
            let started = Instant::now();
            let found = spotify::match_all(&client, &tracks, |_| {});
            let songs = found.iter().flatten().count();
            println!("{}: {} of {} songs would be copied, in {:?}", list.name, songs, tracks.len(), started.elapsed());
            for (t, f) in tracks.iter().zip(&found) {
                if f.is_none() {
                    println!("  missing: {} | {}", t.title, t.artists.join(", "));
                }
            }
            println!("copied before: {:?}", spotify::copy_of(arg(1)));
            if arg(2) == "audit" {
                for (t, f) in tracks.iter().zip(&found) {
                    if let Some(f) = f.as_ref().filter(|f| spotify::doubtful(t, f)) {
                        println!("  check: {} | {} ({:.0}s) -> {} | {}", t.title, t.artists.join(", "), t.duration_secs(), f.title, f.subtitle);
                    }
                }
            }
            return;
        }
        // `--probe songs <query>`: the Songs tab of a search, with lengths,
        // as matching a Spotify song sees it. `--probe songs <query> 2`
        // searches videos instead.
        "songs" => {
            match client.search_in(arg(1), arg(2).parse().unwrap_or(1)) {
                Ok(page) => {
                    for item in page.shelves.iter().flat_map(|s| &s.items).take(8) {
                        println!(
                            "{} | {} | {} | {:?} | {:?}",
                            item.title,
                            item.subtitle,
                            item.duration,
                            item.video_id,
                            item.artists.iter().map(|a| &a.0).collect::<Vec<_>>()
                        );
                    }
                }
                Err(e) => println!("error: {e}"),
            }
            return;
        }
        "download" => {
            // `--probe download <video id>` saves a song as the app does.
            let resolver = resolver::default();
            let item = Item {
                kind: Kind::Song,
                title: arg(1).to_string(),
                video_id: Some(arg(1).to_string()),
                ..Item::default()
            };
            let http = innertube::agent(Duration::from_secs(15));
            let started = Instant::now();
            match offline::download(resolver.as_deref(), &http, &item, offline::Why::Song, &Default::default()) {
                Ok(()) => println!("downloaded in {:?}", started.elapsed()),
                Err(message) => println!("error: {message}"),
            }
            println!("downloaded {} local {:?}", offline::is_downloaded(arg(1)), offline::local_file(arg(1)));
            println!("{} songs on the Downloads page", offline::downloads().len());
            return;
        }
        "local" => {
            // `--probe local <folder>` picks the folder as the lossless
            // library, scans and matches it, and prints what each file
            // matched. Run with TONEARM_PROFILE so the real library is left
            // alone.
            tonearm_core::local_library::set_folder(Some(std::path::PathBuf::from(arg(1))));
            let started = Instant::now();
            tonearm_core::local_library::scan(&client, true, |_| {});
            let status = tonearm_core::local_library::status();
            println!("{status:?} in {:?}", started.elapsed());
            for miss in tonearm_core::local_library::unmatched() {
                println!("not matched: {} ({})", miss.name(), miss.reason);
            }
            return;
        }
        "shared-mix" => {
            // `--probe shared-mix [id]` prints a shared transition's recipe
            // (the newest of the account's, without an id) beside the plan
            // made from it here, to find where a clip went off.
            let id = match arg(1) {
                id if !id.is_empty() => id.to_string(),
                _ => match tonearm_core::transition_share::mine() {
                    Ok(mine) => match mine.into_iter().next() {
                        Some(m) => {
                            println!("newest: {} {}", m.id, m.title);
                            m.id
                        }
                        None => return println!("no shared transitions"),
                    },
                    Err(e) => return println!("error: {e}"),
                },
            };
            let v = match tonearm_core::transition_share::recipe(&id) {
                Ok(v) => v,
                Err(e) => return println!("error: {e}"),
            };
            let (a, b) = (v["out"]["video_id"].as_str().unwrap_or_default().to_string(), v["in"]["video_id"].as_str().unwrap_or_default().to_string());
            println!("out {a} length {} / in {b} length {}", v["out"]["length"], v["in"]["length"]);
            println!("shared plan out_at {} in_from {} length {}", v["plan"]["out_at"], v["plan"]["in_from"], v["plan"]["length"]);
            println!("shared span {}", v["span"]);
            println!("shared settings {}", v["settings"]);
            let Some(settings) = v["settings"].as_str().and_then(tonearm_core::transition::Settings::from_json) else {
                return println!("no settings");
            };
            println!("settings {settings:?}");
            let out_length = library::analysis(&a).map_or(0.0, |x| x.length as f64);
            for seconds in [0.0, 6.0, 8.0, 10.0, 12.0] {
                let plan = tonearm_core::transition_share::plan_for(&a, &b, settings, out_length, seconds);
                println!("here (seconds {seconds}) out_at {:?} in_from {:.3} length {:.3}", plan.out_at, plan.in_from, plan.length);
            }
            for id in [&a, &b] {
                println!("{id}: file {:?} local {:?}", tonearm_core::offline::local_file(id), tonearm_core::local_library::file_for(id));
            }
            return;
        }
        "share" => {
            // `--probe share` serves the library already scanned (see
            // `--probe local`) on the home network for a minute and prints
            // what the other devices would be told.
            tonearm_core::library_share::serve();
            println!("{}", tonearm_core::library_share::advert());
            std::thread::sleep(Duration::from_secs(arg(1).parse().unwrap_or(60)));
            return;
        }
        "devices" => {
            // `--probe devices` joins Tonearm Connect as a remote for a few
            // seconds and prints who is online and their libraries (keys
            // left out).
            let Some(connect) = tonearm_core::connect::Connect::start(update::VERSION, false, "") else {
                return println!("not signed in");
            };
            let until = std::time::Instant::now() + Duration::from_secs(8);
            while std::time::Instant::now() < until {
                let devices = match connect.next_event(Duration::from_secs(1)) {
                    Some(tonearm_core::connect::Event::Welcome { devices, .. }) => devices,
                    Some(tonearm_core::connect::Event::Devices(devices)) => devices,
                    _ => continue,
                };
                for d in &devices {
                    let library = d.library.as_ref().map(|(url, key, count)| format!("{url} ({count} songs, key {} chars)", key.len()));
                    println!("{} [{}]: {}", d.name, d.id, library.unwrap_or_else(|| "no library".into()));
                }
                println!("--");
            }
            return;
        }
        "decode" => {
            // `--probe decode <file.m4a> <out.raw>` writes interleaved i16.
            let file = match std::fs::File::open(arg(1)) {
                Ok(f) => f,
                Err(e) => return println!("error: {e}"),
            };
            let track = match decode::Track::open(Box::new(file), arg(3).parse().unwrap_or(0)) {
                Ok(t) => t,
                Err(e) => return println!("error: {e}"),
            };
            use rodio::Source;
            println!("channels {} rate {}", track.channels(), track.sample_rate());
            // What the output device gets, after rodio's own conversion.
            let rate = track.sample_rate();
            let samples: Vec<i16> =
                rodio::source::UniformSourceIterator::<_, i16>::new(track, 2, rate).collect();
            let clipped = samples.iter().filter(|s| s.unsigned_abs() >= 32767).count();
            println!("samples {} clipped {}", samples.len(), clipped);
            let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            let _ = std::fs::write(arg(2), bytes);
            return;
        }
        // A whole song fetched as the player fetches it, chunk by chunk,
        // with each chunk's answer: --probe stream-all <video id>
        "stream-all" => {
            let Some(resolver) = resolver::default() else {
                return println!("error: no resolver");
            };
            resolver.set_cookie(client.cookie());
            let stream = match resolver.resolve(arg(1)) {
                Ok(stream) => stream,
                Err(message) => return println!("error: {message}"),
            };
            println!("duration {} url {}", stream.duration, &stream.url[..stream.url.len().min(120)]);
            let http = innertube::agent(Duration::from_secs(20));
            let (mut offset, chunk) = (0u64, 512 * 1024u64);
            for n in 0..40 {
                let mut request = http.get(&stream.url).set("Range", &format!("bytes={offset}-{}", offset + chunk - 1));
                for (key, value) in &stream.headers {
                    request = request.set(key, value);
                }
                match request.call() {
                    Ok(response) => {
                        let (status, range) = (response.status(), response.header("Content-Range").map(str::to_string));
                        let mut body = Vec::new();
                        let read = std::io::Read::read_to_end(&mut response.into_reader(), &mut body);
                        println!("chunk {n}: http {status} range {range:?} got {} bytes {:?}", body.len(), read.err());
                        let total = range.as_deref().and_then(|r| r.rsplit('/').next()?.parse::<u64>().ok());
                        offset += body.len() as u64;
                        if body.is_empty() || total.is_some_and(|t| offset >= t) {
                            return println!("stopped at {offset} of {total:?}");
                        }
                    }
                    Err(e) => return println!("chunk {n}: error {e} at {offset}"),
                }
            }
            return;
        }
        "stream" => {
            let Some(resolver) = resolver::default() else {
                return println!("error: no resolver");
            };
            // As the app would: signed in when there is a session.
            resolver.set_cookie(client.cookie());
            let started = Instant::now();
            match resolver.resolve(arg(1)) {
                Ok(stream) => {
                    println!("resolved in {:.2}s", started.elapsed().as_secs_f32());
                    println!("duration {}", stream.duration);
                    println!("headers {:?}", stream.headers);
                    println!("url {}", stream.url);
                    let mut request = innertube::agent(Duration::from_secs(15))
                        .get(&stream.url)
                        .set("Range", "bytes=2000000-2000063");
                    for (key, value) in &stream.headers {
                        request = request.set(key, value);
                    }
                    match request.call() {
                        Ok(response) => {
                            println!(
                                "http {} {:?}",
                                response.status(),
                                response.header("Content-Type")
                            );
                            let mut head = Vec::new();
                            let _ =
                                std::io::Read::read_to_end(&mut response.into_reader(), &mut head);
                            println!("head {:?}", String::from_utf8_lossy(&head));
                        }
                        Err(e) => println!("fetch error: {e}"),
                    }
                }
                Err(message) => println!("error: {message}"),
            }
            return;
        }
        // Decodes a video for three seconds: --probe clip <file.mp4>
        // A browse response as YouTube Music sends it, and its next pages:
        // --probe raw <browse id> <folder>
        "raw" => {
            let mut body = serde_json::json!({"browseId": arg(1)});
            for page in 0..6 {
                let Ok(json) = client.post("browse", body) else { break };
                let _ = std::fs::write(format!("{}/raw{page}.json", arg(2)), json.to_string());
                let token = innertube::parse::page(&json).continuation;
                let Some(token) = token else { break };
                body = serde_json::json!({"continuation": token});
            }
            return;
        }
        // Records one play in YouTube Music, heard from the start for the
        // seconds given: --probe history <video id> <seconds>
        "history" => {
            let heard = arg(2).parse().unwrap_or(30.0);
            let play = tonearm_core::listen::Play {
                heard: vec![(0.0, heard)],
                ..tonearm_core::listen::Play::new(arg(1), unix_now().saturating_sub(heard as u64))
            };
            match client.record_play(&play) {
                Ok(()) => println!("recorded"),
                Err(message) => println!("failed: {message}"),
            }
            return;
        }
        // The background's flow, as frames to look at:
        // --probe wave <picture> <folder>
        "wave" => {
            let picture = image::open(arg(1)).expect("picture").to_rgba8();
            let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                picture.as_raw(),
                picture.width(),
                picture.height(),
            );
            let base = blur::backdrop(&pixels);
            // The flow as pictures; the mesh as the phone draws it.
            let n = tonearm_core::backdrop::BASE;
            for (i, t) in [0.0f32, 4.0, 8.0, 16.0, 32.0, 64.0].into_iter().enumerate() {
                let frame = blur::wave(&base, t);
                let path = format!("{}/wave{i}.png", arg(2));
                let _ = image::save_buffer(&path, frame.as_bytes(), frame.width(), frame.height(), image::ExtendedColorType::Rgba8);
                let mesh = tonearm_core::backdrop::mesh(base.as_bytes(), n, n, t);
                let frame = tonearm_core::backdrop::FRAME as u32;
                let path = format!("{}/mesh{i}.png", arg(2));
                let _ = image::save_buffer(&path, &mesh, frame, frame, image::ExtendedColorType::Rgba8);
            }
            let started = Instant::now();
            for i in 0..100 {
                std::hint::black_box(blur::wave(&base, i as f32 * 0.066));
            }
            println!("wave: {:.2} ms a frame", started.elapsed().as_secs_f64() * 10.0);
            return;
        }
        "clip" => {
            let frames = Arc::new(std::sync::Mutex::new(Vec::<(u32, u32)>::new()));
            let seen = frames.clone();
            // Saves the first frame here when given, to look at.
            let arg_owned = arg(2).to_string();
            let clip = canvas::Clip::play_at(
                std::path::PathBuf::from(arg(1)),
                animated_art::WIDTH,
                false,
                Duration::from_secs(std::env::var("CLIP_FROM").ok().and_then(|v| v.parse().ok()).unwrap_or(0)),
                move |p, _blur| {
                    let mut seen = seen.lock().unwrap();
                    if seen.is_empty() && !arg_owned.is_empty() {
                        let _ = image::save_buffer(&arg_owned, p.as_bytes(), p.width(), p.height(), image::ExtendedColorType::Rgba8);
                    }
                    seen.push((p.width(), p.height()));
                },
                |message| println!("failed: {message}"),
            );
            std::thread::sleep(Duration::from_secs(
                std::env::var("CLIP_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(3),
            ));
            drop(clip);
            let frames = frames.lock().unwrap();
            println!("{} frames, first {:?}", frames.len(), frames.first());
            return;
        }
        // Whether Spotify gives a Canvas: --probe canvas <title> <artist>
        "canvas" => {
            let settings = services::Settings::load();
            canvas::probe(&canvas_keys(&settings), arg(1), arg(2));
            return;
        }
        // Whether Apple Music has a moving cover: --probe motion <album> <artist>
        "motion" => {
            animated_art::probe(arg(1), arg(2));
            return;
        }
        "lyrics" => {
            // With "video" for the language: a music video's, timed to it.
            let video = arg(5) == "video";
            let resolver = resolver::default();
            if let Some(resolver) = &resolver {
                resolver.set_cookie(client.cookie());
            }
            let query = lyrics::Query {
                video_id: arg(4),
                title: arg(1),
                artist: arg(2),
                seconds: arg(3).parse().unwrap_or(0.0),
                video,
            };
            match lyrics::fetch(&client, &query) {
                Some(found) => {
                    println!(
                        "source {} synced {} lines {}",
                        found.source,
                        found.synced,
                        found.lines.len()
                    );
                    // With "syllables" for the language: every line, with
                    // each syllable's times.
                    let every = arg(5) == "syllables";
                    for line in found.lines.iter().take(if every { usize::MAX } else { 6 }) {
                        println!(
                            "{:>7} {:>7} {} [{} syllables]",
                            line.start,
                            line.end,
                            line.text,
                            line.syllables.len()
                        );
                        if every {
                            for s in &line.syllables {
                                println!("          {:>7} {:>7} {:?}", s.start, s.end, s.text);
                            }
                        }
                    }
                    // --probe lyrics <title> <artist> <seconds> <videoId> <language>
                    if !arg(5).is_empty() && !every && !video {
                        let texts: Vec<String> = found.lines.iter().map(|l| l.text.clone()).collect();
                        for line in found.lines.iter().take(3) {
                            println!("official {:?}", line.official);
                        }
                        match lyrics::translate(&texts, arg(5)) {
                            Some(done) => {
                                for (line, text) in texts.iter().zip(done).take(12) {
                                    println!("{line}\n  -> {text}");
                                }
                            }
                            None => println!("no translation"),
                        }
                    }
                }
                None => println!("no lyrics"),
            }
            return;
        }
        "thumb" => {
            let http = innertube::agent(Duration::from_secs(15));
            let started = Instant::now();
            let pixels = match arg(2).parse::<u32>() {
                Ok(width) => images::fetch_wide(&http, arg(1), width),
                Err(_) => images::fetch(&http, arg(1), 192),
            };
            match pixels {
                Some(pixels) => println!(
                    "{}x{} in {:?}",
                    pixels.width(),
                    pixels.height(),
                    started.elapsed()
                ),
                None => println!("thumbnail failed"),
            }
            return;
        }
        _ => Err("usage: --probe search|browse|queue|lyrics|thumb ...".into()),
    };
    match page {
        Ok(page) => {
            println!(
                "title {:?} subtitle {:?} more {}",
                page.title,
                page.subtitle,
                page.continuation.is_some()
            );
            if let Some(h) = &page.header {
                println!(
                    "header {:?} label {:?} title {:?} byline {:?} {:?} meta {:?}",
                    h.kind, h.label, h.title, h.byline, h.byline_browse_id, h.meta
                );
                println!(
                    "   banner {} thumb {:?} subscribed {:?} channel {:?} liked {:?} playlist {:?}",
                    h.banner, h.thumb, h.subscribed, h.channel_id, h.liked, h.playlist_id
                );
                let endpoint = |i: &Option<Item>| {
                    i.as_ref()
                        .map(|i| (i.video_id.clone(), i.playlist_id.clone(), i.params.clone()))
                };
                println!(
                    "   shuffle {:?} radio {:?} about {} chars",
                    endpoint(&h.shuffle),
                    endpoint(&h.radio),
                    h.about.chars().count()
                );
            }
            for shelf in &page.shelves {
                println!(
                    "== {} ({} items, carousel {}) more {:?}",
                    shelf.title,
                    shelf.items.len(),
                    shelf.carousel,
                    shelf.more
                );
                for item in shelf.items.iter().take(4) {
                    let id = item
                        .video_id
                        .as_ref()
                        .or(item.browse_id.as_ref())
                        .or(item.playlist_id.as_ref());
                    println!(
                        "   {:?} {} | {} | {} | {:?} | art {}",
                        item.kind,
                        item.title,
                        item.subtitle,
                        item.duration,
                        id,
                        !item.thumb.is_empty()
                    );
                    if !item.artists.is_empty() || item.album.is_some() {
                        println!("      artists {:?} album {:?}", item.artists, item.album);
                    }
                    if !item.because.is_empty() {
                        println!("      {}", item.because);
                    }
                }
            }
        }
        Err(message) => println!("error: {message}"),
    }
}

/// A picture blurred far out of focus, for the top search result's card to
/// sit on, as the phone's does. The expanded view's backdrop blur.
fn backdrop_of(image: &Image) -> Image {
    image.to_rgba8().map(|pixels| Image::from_rgba8(blur::backdrop(&pixels))).unwrap_or_default()
}

/// The row with a card's line, which says what it is.
fn says_kind(data: ItemData) -> ItemData {
    ItemData { subtitle: data.card_line.clone(), runs: data.card_runs.clone(), ..data }
}

/// The rows of the suggested searches, and what each picks.
fn suggested_rows(queries: Vec<String>, typed: &str) -> (Vec<SuggestData>, Vec<Pick>) {
    let queries = queries.into_iter().take(suggest::QUERIES);
    queries
        .map(|query| {
            let (head, tail) = suggest::split_typed(&query, typed);
            (SuggestData { kind: 0, head: head.into(), tail: tail.into(), ..SuggestData::default() }, Pick::Query(query))
        })
        .unzip()
}

/// A link Tonearm opens: a Party's, a friend's, or a `tonearm://` one (a
/// notification's button).
fn is_app_link(text: &str) -> bool {
    let text = text.trim();
    text.starts_with("tonearm://")
        || tonearm_core::party::code_from(text).is_some()
        || text.starts_with(tonearm_core::friends::LINK_BASE)
        || tonearm_core::transition_share::id_from_link(text).is_some()
}

impl App {
    /// Opens a link Tonearm was started with, or handed by a second start.
    fn open_link(self: &Rc<Self>, link: &str) {
        if self.friends_link(link) {
            return;
        }
        if let Some(id) = tonearm_core::transition_share::id_from_link(link) {
            self.open_shared_transition(id);
            return;
        }
        if let Some((from, to)) = mix_report::mix_link(link) {
            self.open_reported_mix(from, to);
            return;
        }
        if tonearm_core::party::code_from(link).is_some() {
            self.party_join_link(link.trim().to_string());
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    STARTED.get_or_init(Instant::now);
    tonearm_core::account::set_app_version(update::VERSION);
    // Started by an AI assistant: no window, only the conversation.
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        assistants::serve_stdio();
        return Ok(());
    }
    // Started by the Stream Deck app, as its plugin: no window either.
    if let Some(launch) = stream_deck_plugin::Launch::asked() {
        stream_deck_plugin::run(launch);
        return Ok(());
    }
    // First, so a crash while starting is written down.
    app_log::install();
    #[cfg(windows)]
    {
        shell::set_process_id();
        shell::ensure_shortcut();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--probe") {
        probe(&args[1..]);
        return Ok(());
    }
    // For testing what Home shows while today's Tonearm Mixes are made:
    // they're made again (`tonearm --dj-remake`).
    if args.iter().any(|a| a == "--dj-remake") {
        tonearm_core::dj::remake();
    }
    // Already running, perhaps in the tray: that copy comes forward instead,
    // and opens the Party link this one was started with.
    #[cfg(windows)]
    let Some(instance) = single::claim(args.iter().map(String::as_str).find(|a| is_app_link(a))) else {
        return Ok(());
    };

    startup_mark("single copy claimed");
    update::clean_up();
    let ui = AppWindow::new()?;
    startup_mark("window made");
    fonts::install();
    frames::install(&ui);
    ui_timing::install();
    home_sky::install(&ui);
    cover_fade::install(&ui);
    output_device::watch(&ui);
    home_top::opening(&ui);
    // Another font for the whole window, to compare how text draws:
    // TONEARM_FONT="Segoe UI Variable Text".
    if let Ok(font) = std::env::var("TONEARM_FONT") {
        ui.global::<Theme>().set_font(font.into());
    }
    {
        let (weak, nav, stop, mouse, press, replay) = (ui.as_weak(), ui.as_weak(), ui.as_weak(), ui.as_weak(), ui.as_weak(), ui.as_weak());
        wheel::install(
            &ui,
            move |active| {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<Scroll>().set_active(active);
                    if active {
                        home_top::opened(&ui);
                    }
                }
            },
            // The system's back and forward, as the top bar's buttons.
            move |forward| {
                if let Some(ui) = nav.upgrade() {
                    if forward {
                        ui.invoke_go_forward();
                    } else {
                        ui.invoke_go_back();
                    }
                }
            },
            // Escape, or the window losing focus: a drag goes back.
            move || {
                if let Some(ui) = stop.upgrade() {
                    ui.invoke_ro_cancel();
                    song_drag::cancel(&ui);
                }
            },
            // Where the mouse is, for the hover that has to outlast what is drawn over it.
            move |at| {
                if let Some(ui) = mouse.upgrade() {
                    let pointer = ui.global::<Pointer>();
                    pointer.set_inside(at.is_some());
                    if let Some(at) = at {
                        pointer.set_x(at.x);
                        pointer.set_y(at.y);
                    }
                }
            },
            // For what closes when clicked off.
            move |done| {
                if let Some(ui) = press.upgrade() {
                    let presses = ui.global::<Presses>();
                    if done {
                        presses.set_count(presses.get_begun());
                    } else {
                        home_top::opened(&ui);
                        presses.set_begun(presses.get_begun().wrapping_add(1));
                    }
                }
            },
            // A click changes what is under a still mouse (a view opening or
            // closing, a button hiding): once as it settles in, again after
            // the longer animations.
            move || {
                song_drag::let_go(replay.clone());
                for ms in [40, 450] {
                    replay_pointer_of(replay.clone(), Duration::from_millis(ms));
                }
            },
            overscroll::Pull::new(overscroll::PageList {
                under: Box::new({
                    let ui = ui.as_weak();
                    move |at| {
                        ui.upgrade().is_some_and(|ui| {
                            let p = ui.get_page_at();
                            let h = ui.get_ro_list_h();
                            !covers_page(ui.get_nav())
                                && !ui.get_overlay_open()
                                // Full screen Now playing covers it.
                                && !ui.get_np_expanded()
                                && at.x >= p.x
                                && at.x < p.x + ui.get_page_w()
                                && at.y >= p.y
                                && at.y < p.y + h
                        })
                    }
                }),
                scroll: Box::new({
                    let ui = ui.as_weak();
                    move || {
                        ui.upgrade().map_or([0.0; 3], |ui| {
                            let h = ui.get_ro_list_h();
                            [ui.get_ro_scroll(), h - ui.get_ro_list_content(), h]
                        })
                    }
                }),
                set_scroll: Box::new({
                    let ui = ui.as_weak();
                    move |y| {
                        if let Some(ui) = ui.upgrade() {
                            ui.set_ro_scroll(y);
                        }
                    }
                }),
                set_pull: Box::new({
                    let ui = ui.as_weak();
                    move |y| {
                        if let Some(ui) = ui.upgrade() {
                            // Whole pixels, as `wheel::Whole` scrolls.
                            let scale = ui.window().scale_factor();
                            ui.set_page_pull((y * scale).round() / scale);
                        }
                    }
                }),
            }),
        );
    }
    ui.set_app_version(update::VERSION.trim_start_matches('v').into());
    let client = Arc::new(Client::new());
    {
        let client = client.clone();
        tonearm_core::analysis_share::name_songs_with(move |id| tonearm_core::analysis_share::look_up_name(&client, id));
    }
    let session = load_session(&client);
    let signed_in = session.is_some();
    let resolver: Option<Arc<dyn resolver::Resolver>> = resolver::default().map(Arc::from);
    if let (Some(resolver), Some(cookie)) = (&resolver, session) {
        resolver.set_cookie(Some(cookie));
    }
    // The session's cookies change as it is used and rotated: keep the
    // newest, on disk and in the resolver, or the saved one falls behind
    // and is signed out.
    {
        let resolver = resolver.clone();
        client.on_cookie_change(move |cookie| {
            if let Err(e) = store::save("session", cookie) {
                eprintln!("saving the refreshed sign in: {e}");
            }
            if let Some(resolver) = &resolver {
                resolver.set_cookie(Some(cookie.to_string()));
            }
        });
    }

    let settings = services::Settings::load();
    let app = Rc::new(App {
        services: services::Services::start(settings.clone()),
        settings: RefCell::new(settings),
        lastfm_token: RefCell::default(),
        tonearm_devices: RefCell::default(),
        assistants_connected: RefCell::default(),
        tonearm_pair: Cell::new(0),
        queue_clicked: Cell::new(None),
        radio_failed: Cell::new(false),
        discord_link_try: Cell::new(0),
        listen: RefCell::default(),
        presence: Cell::new((None, Instant::now())),
        ui,
        client,
        api: pool::Pool::new("api", 3),
        play: pool::Pool::new("play", 3),
        songs: pool::Pool::new("songs", 4),
        art: pool::Pool::new("art", 4),
        local_art: pool::Pool::new("local-art", 2),
        http: innertube::agent(Duration::from_secs(15)),
        resolver,
        audio: audio::Audio::new(),
        cache: RefCell::default(),
        pending: RefCell::default(),
        history: RefCell::default(),
        forward: RefCell::default(),
        page: RefCell::default(),
        collab: RefCell::default(),
        reorder: RefCell::default(),
        reorder_left: RefCell::default(),
        artist_mix: RefCell::default(),
        taste: RefCell::new(history::History::load()),
        quick_access: RefCell::new(quick_access::QuickAccess::load()),
        pinned_rows: RefCell::default(),
        home_parts: RefCell::default(),
        stood_in: Cell::default(),
        arriving: slint::Timer::default(),
        home_top: RefCell::default(),
        chip_picked: Cell::new(false),
        spots: page_keep::Spots::default(),
        profile: RefCell::default(),
        listening: RefCell::default(),
        lab: RefCell::default(),
        studio: RefCell::default(),
        party_picker: RefCell::default(),
        song_drag: RefCell::default(),
        account_photo: RefCell::default(),
        you: RefCell::default(),
        you_picture: Cell::default(),
        disk: pool::Pool::new("disk", 1),
        session_saved: Cell::new(Instant::now()),
        warm: pool::Pool::new("warm", WARM_AT_ONCE),
        warming: Rc::default(),
        retried: RefCell::default(),
        playing_from: RefCell::default(),
        change_asked: Cell::default(),
        player: RefCell::default(),
        spotify_jobs: RefCell::default(),
        spotify_autoplay: RefCell::default(),
        spotify_copying: RefCell::default(),
        syncing: Cell::new(false),
        sync_timer: Timer::default(),
        dj_timer: Timer::default(),
        update_timer: Timer::default(),
        mixes_timer: Timer::default(),
        settings_timer: Timer::default(),
        check_timer: Timer::default(),
        soon_timer: Timer::default(),
        countdown_timer: Timer::default(),
        sync_waiting: RefCell::default(),
        sync_running: RefCell::default(),
        sync_rows: Rc::new(VecModel::default()),
        sync_generation: Cell::new(0),
        lyrics: RefCell::default(),
        cover: RefCell::new(None),
        canvas: RefCell::new(None),
        handover: RefCell::new(None),
        fancy: RefCell::new(None),
        fancy_key: Cell::new(None),
        before_full: Cell::new((false, 0)),
        wide: RefCell::new(None),
        video: RefCell::new(None),
        clips: Cell::new(0),
        picks: Cell::new(0),
        latest_pick: Arc::new(AtomicU64::new(0)),
        artist_about: RefCell::default(),
        video_mode: Cell::new(false),
        video_swaps: RefCell::default(),
        remote_time: Arc::new(Mutex::new(None)),
        page_motion: RefCell::new(None),
        cover_order: RefCell::new(tonearm_core::settings::cover_order()),
        outgoing: RefCell::new(None),
        known_clips: RefCell::default(),
        clock: Cell::new((0, Instant::now())),
        seek_hold: audio::SeekHold::default(),
        play_status: RefCell::default(),
        play_hold: audio::PlayHold::default(),
        crossfade: Cell::new(load_crossfade()),
        crossfade_manual: Cell::new(tonearm_core::settings::crossfade_manual()),
        crossfade_automix: Cell::new(tonearm_core::settings::crossfade_automix()),
        hand_fade: RefCell::new(None),
        ahead: RefCell::new(None),
        analyses: RefCell::new(HashMap::new()),
        bass_hits: RefCell::new((String::new(), Vec::new())),
        unanalyzed: RefCell::new(HashSet::new()),
        refitted: RefCell::new(HashSet::new()),
        fit_checked: Cell::new((0, 0)),
        planned: RefCell::new(next_song::PlanCache::default()),
        skipped_mix: RefCell::new(None),
        mixed_playlists: RefCell::new(tonearm_core::dj::mixed_playlists()),
        editing: RefCell::new(None),
        edit_to_verify: Cell::new(false),
        spotify_flush_due: Cell::new(false),
        spotify_rows_dirty: RefCell::new(HashSet::new()),
        spotify_to_queue: RefCell::default(),
        mix_shape: Cell::new(tonearm_core::mix_editor::PICTURE_WIDTH as f32),
        previewing: RefCell::new(None),
        preview_track: RefCell::new(None),
        held: RefCell::new(None),
        put_back: RefCell::default(),
        preview_start: Cell::new(false),
        preview_on_remote: Cell::new(false),
        playhead_clock: Cell::new(None),
        playhead_song: RefCell::new((String::new(), Instant::now())),
        spinner_from: Cell::new(None),
translate: Cell::new(load_translate()),
        dims_cuts: Cell::new(false),
        fade_next: RefCell::new(None),
        mix_in: RefCell::new(None),
        fade_token: Cell::new(0),
        levelling: Cell::new(load_levelling()),
        loudness: RefCell::new(HashMap::new()),
        loudness_asked: RefCell::new(HashSet::new()),
        sleep: Cell::default(),
        steps: steps::Steps::default(),
        backdrop_base: RefCell::new(None),
        mini: RefCell::new(None),
        backdrop_old: RefCell::new(None),
        marks: RefCell::default(),
        flow_busy: Cell::new(false),
        flow_again: Cell::new(false),
        flow_ready: RefCell::new(None),
        chapter_starts: RefCell::new(Vec::new()),
        close_to_tray: Cell::new(load_close_to_tray()),
        assistants: RefCell::default(),
        stream_deck: RefCell::default(),
        hidden: Cell::new(false),
        #[cfg(windows)]
        attached: Cell::new(false),
        out_of_sight: Cell::new(false),
        #[cfg(windows)]
        cover_checked: Cell::new(Instant::now()),
        lyrics_clock: lyrics_clock::LyricsClock::default(),
        queue_tempos: RefCell::default(),
        toast_timer: Timer::default(),
        party: RefCell::new(None),
        party_timer: Timer::default(),
        connect: RefCell::new(None),
        connect_timer: Timer::default(),
        friends: RefCell::default(),
        friends_timer: Timer::default(),
        working: RefCell::default(),
        lab_timer: Timer::default(),
        studio_timer: Timer::default(),
        party_swap_timer: Timer::default(),
        toast_action: RefCell::default(),
        release: RefCell::new(None),
        suggest: RefCell::default(),
        suggest_timer: Timer::default(),
        recent_searches: RefCell::new(suggest::load_recent()),
        menu: RefCell::default(),
        prompt: RefCell::default(),
        casting: RefCell::default(),
        #[cfg(windows)]
        keys: RefCell::new(None),
    });
    APP.with(|slot| *slot.borrow_mut() = Some(app.clone()));
    App::listen_for_downloads();
    analysis::listen(|event| {
        on_ui(move |app| match event {
            analysis::Event::Started(id) => app.analysis_started(&id),
            analysis::Event::Step(_) => app.analysis_step(),
            analysis::Event::Ready(id) => app.analysis_ready(&id),
        })
    });

    // Each callback holds a weak handle, so closing the window frees the app.
    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&app);
            app.ui.$setter(move |$($arg),*| {
                if let Some($app) = weak.upgrade() {
                    $body
                }
            });
        }};
    }
    on!(on_navigate, |app, index| match index {
        0 => app.open(Route::Home, true),
        1 => app.open(Route::Explore, true),
        2 => app.open(Route::Library, true),
        4 => app.open(Route::Downloads, true),
        6 => app.open(Route::Browse { id: syncing::ALL.into(), params: None }, true),
        cover => app.show_cover(cover),
    });
    on!(on_back, |app| app.back());
    on!(on_forward, |app| app.forward());
    on!(on_open_profile, |app| app.show_cover(5));
    on!(on_open_listening, |app| app.show_cover(listening_page::NAV));
    on!(on_listening_period_changed, |app| app.listening_load());
    on!(on_listening_picked, |app, id| app.listening_picked(id.max(0) as usize));
    on!(on_profile_played_picked, |app, index| app.profile_played(index.max(0) as usize));
    on!(on_profile_played_play, |app, index| app.profile_played(index.max(0) as usize));
    on!(on_profile_artist_picked, |app, index| app.profile_artist(index.max(0) as usize));
    on!(on_search, |app, query| {
        let query = query.trim().to_string();
        // A pasted invite link opens its invite, not a search for it.
        if collab::is_invite(&query) {
            app.open_invite_link(query);
            return;
        }
        if !query.is_empty() {
            app.remember_search(&query);
            app.open(Route::Search(query, 0), true);
        }
    });
    on!(on_search_edited, |app, text| app.suggest_edited(&text));
    on!(on_page_retry, |app| app.retry_page());
    on!(on_search_tab_picked, |app, tab| app.pick_search_tab(tab.max(0) as usize));
    on!(on_suggestion_picked, |app, index| app
        .suggestion_picked(index as usize));
    on!(on_clear_history, |app| app.ask_clear_history());
    on!(on_logs_open, |app| app.open_logs());
    on!(on_sound_sync_open, |app| app.sound_sync_show());
    on!(on_sound_sync_moved, |app, index, step| app.sound_sync_moved(index, step));
    on!(on_waiting_open, |app| app.waiting_show());
    {
        let weak = Rc::downgrade(&app);
        app.ui.global::<Working>().on_has(move |name, _| {
            weak.upgrade().is_some_and(|app| app.working.borrow().contains(name.as_str()))
        });
    }
    on!(on_waiting_send, |app| app.waiting_send());
    on!(on_logs_export, |app| app.export_logs());
    on!(on_report_problem, |_app| services::open_browser(&crate::releases::report_link(update::VERSION)));
    on!(on_item_activated, |app, id| app.activate(id as usize));
    on!(on_item_rested, |app, id| app.item_rested(id as usize));
    on!(on_item_play, |app, id| app.item_play(id as usize));
    on!(on_episode_download, |app, id| {
        let item = app.page.borrow().items.get(id as usize).cloned();
        if let Some(item) = item {
            app.toggle_download(item);
        }
    });
    on!(on_save_open_item, |app, id| {
        let item = app.page.borrow().items.get(id as usize).cloned();
        if let Some(item) = item {
            app.save_to_open(item);
        }
    });
    on!(on_episode_add, |app, id| {
        let item = app.page.borrow().items.get(id as usize).cloned();
        if let Some(item) = item {
            app.ui.set_save_anchored(false);
            app.save_to_open(item);
        }
    });
    on!(on_lyrics_width_changed, |app| app.rewrap_lyrics());
    on!(on_queue_activated, |app, index| {
        // The second click of a double click would land on the song that
        // slid under the mouse.
        if app.queue_clicked.replace(Some(Instant::now())).is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
            return;
        }
        if !app.party_remote_pick(index as usize) && !app.connect_remote_pick(index as usize) {
            let index = app.party_bring(index as usize);
            app.change_by("picked in the queue").play_index(index);
        }
    });
    on!(on_load_more, |app| app.load_more());
    on!(on_load_more_again, |app| app.load_more_again());
    on!(on_sort_by, |app, column| app.sort_by(column));
    on!(on_page_find_edited, |app, text| app.find_in_page(&text));
    on!(on_add_songs, |app| app.add_songs());
    on!(on_edit_details, |app| app.edit_playlist_show());
    on!(on_your_songs, |app| app.your_songs());
    on!(on_recommend_add, |app, id| app.add_recommended(id as usize));
    on!(on_recommend_refresh, |app| app.refresh_recommended());
    on!(on_play_page, |app, shuffle| app.play_page(shuffle));
    on!(on_toggle_play, |app| app.toggle_play());
    on!(on_next, |app| app.change_by("Next button").next());
    on!(on_previous, |app| app.change_by("Previous button").previous());
    on!(on_seek, |app, fraction| {
        let duration = app.player.borrow().duration;
        app.seek_to(fraction * duration);
    });
    on!(on_set_volume, |app, volume| app.set_volume(volume));
    on!(on_chapter_clicked, |app, seconds| app.seek_to(seconds));
    on!(on_cast_picked, |app, index| app.cast_picked(index));
    {
        // Returns a value, which `on!` cannot.
        let weak = Rc::downgrade(&app);
        app.ui.on_hotkey(move |text, control, shift, alt| {
            weak.upgrade()
                .is_some_and(|app| app.hotkey(&text, control, shift, alt))
        });
    }
    on!(on_levelling_choice_changed, |app, choice| app.set_levelling(choice));
    on!(on_singing_moved, |app, level| app.turn_singing(level));
    on!(on_singing_toggled, |app| app.toggle_singing());
    on!(on_singing_preset_picked, |app, preset| app.pick_singing_preset(preset));
    on!(on_equaliser_switched, |app, on| app.equaliser_switched(on));
    on!(on_equaliser_picked, |app, preset| app.equaliser_picked(preset));
    on!(on_equaliser_moved, |app, band, at| app.equaliser_moved(band, at));
    on!(on_equaliser_let_go, |app| app.disk.run(tonearm_core::equaliser::save));
    on!(on_videos_choice_changed, |app, choice| app.set_videos_choice(choice));
    on!(on_video_full_asked, |app, full| app.set_video_full(full));
    on!(on_song_full_asked, |app, full| app.set_song_full(full));
    on!(on_video_cursor_hidden, |app, hidden| app.hide_pointer(hidden));
    on!(on_switch_version, |app| app.switch_version());
    on!(on_performance_choice_changed, |app, choice| app.set_performance_choice(choice));
    on!(on_backdrop_style_changed, |app, style| app.set_backdrop_style(style));
    on!(on_quality_choice_changed, |app, which, choice| {
        use tonearm_core::settings;
        match which {
            0 => app.ui.set_quality_wifi_choice(settings::set_quality(false, choice)),
            1 => app.ui.set_quality_metered_choice(settings::set_quality(true, choice)),
            _ => app.ui.set_quality_download_choice(settings::set_download_quality(choice)),
        }
    });
    on!(on_close_choice_changed, |app, choice| app.set_close_to_tray(choice == 0));
    on!(on_assistants_changed, |app, on| app.set_assistants(on));
    on!(on_assistants_set_up, |app, which| app.assistants_set_up(which));
    on!(on_stream_deck_changed, |app, on| app.set_stream_deck(on));
    on!(on_stream_deck_add, |app| app.stream_deck_add());
    on!(on_stream_deck_page_open, |app| app.stream_deck_look());
    on!(on_assistants_page_open, |app| app.assistants_list());
    on!(on_assistants_disconnect, |app, i| app.assistants_disconnect(i as usize));
    on!(on_save_open_playing, |app| {
        if let Some(item) = app.player.borrow().queue.current().cloned() {
            app.save_to_open(item);
        }
    });
    on!(on_save_toggle, |app, id| app.save_to_toggle(id.to_string()));
    on!(on_save_search, |app, text| app.save_to_search(text.to_string()));
    on!(on_save_new, |app| app.save_to_new());
    on!(on_save_cancel, |app| app.save_to_cancel());
    on!(on_save_done, |app| app.save_to_done());
    on!(on_widths_changed, |_app, menu, panel| {
        store::save_soon("menu-width", &menu.round().to_string());
        store::save_soon("panel-width", &panel.round().to_string());
    });
    on!(on_menu_collapsed_changed, |app, collapsed| {
        app.disk.run(move || {
            store::save_switch("menu-collapsed", collapsed);
        });
    });
    on!(on_toggle_like, |app| app.toggle_like());
    on!(on_toggle_shuffle, |app| app.toggle_shuffle());
    on!(on_dj_toggle_genre, |app, index| app.dj_toggle_genre(index.max(0) as usize));
    on!(on_dj_start, |app| app.dj_start_picked());
    on!(on_dj_switch, |app| app.dj_switch());
    on!(on_cycle_repeat, |app| app.cycle_repeat());
    on!(on_toggle_mini, |app| app.toggle_mini());
    on!(on_canvas_unlink, |app| app.canvas_unlink());
    on!(on_prompt_done, |app, text| app.prompt_done(text.to_string()));
    on!(on_report_toggle, |app, i| app.toggle_report_reason(i));
    on!(on_report_send, |app| app.send_mix_report());
    on!(on_fix_play, |app, i| app.fix_play(i));
    on!(on_lab_start, |app| app.lab_start());
    on!(on_lab_test, |app| app.lab_test());
    on!(on_enhance_singing, |app| app.enhance_singing());
    on!(on_lab_automatic_changed, |app, on| app.lab_set_automatic(on));
    on!(on_lab_tick, |app, place| app.lab_tick(place as usize));
    on!(on_lab_tick_list, |app, list, on| app.lab_tick_list(list as usize, on));
    on!(on_studio_pick, |app, side| app.studio_pick(side as usize));
    on!(on_studio_search, |app, text| app.studio_search(&text));
    on!(on_studio_choose, |app, id| app.studio_choose(id as usize));
    on!(on_studio_edit, |app| app.studio_edit());
    song_drag::install(&app);
    on!(on_share_picker, |app| app.open_share_picker());
    on!(on_share_toggle, |app, i, on| app.share_toggle(i as usize, on));
    on!(on_share_all, |app| app.share_all());
    on!(on_rate, |app, rating| {
        tonearm_core::mix_lessons::rate(Some(rating.as_str()));
        app.ui.set_rate_mix("".into());
    });
    on!(on_fix_edit, |app, i| app.fix_edit(i));
    on!(on_fix_settle, |app, i, beats_wrong| app.fix_settle(i, beats_wrong));
    on!(on_new_playlist, |app| app.ask_new_playlist(None));
    on!(on_new_collaborative, |app| app.ask_new_playlist_dialog(None, true));
    on!(on_np_create, |app, title, privacy, collaborate| app.create_new_playlist(title.to_string(), privacy, collaborate));
    on!(on_ep_save, |app, title, description, privacy, vote| app.edit_playlist_save(
        title.to_string(),
        description.to_string(),
        privacy,
        vote
    ));
    on!(on_ep_delete, |app| app.edit_playlist_delete());
    on!(on_ro_dragged, |app, from, to| app.reorder_dragged(from as usize, to as usize));
    on!(on_ro_undo, |app| app.reorder_undo());
    on!(on_ro_redo, |app| app.reorder_redo());
    on!(on_ro_discard, |app| app.reorder_discard());
    on!(on_ro_save, |app| app.reorder_save());
    on!(on_new_mix, |app| app.mix_show());
    on!(on_artist_mix_pick, |app, index| app.mix_pick(index.max(0) as usize));
    on!(on_artist_mix_discovery_picked, |app, index| app.mix_discovery(index.max(0) as usize));
    on!(on_artist_mix_filter, |app, index| app.mix_filter(index.max(0) as usize));
    on!(on_artist_mix_play, |app| app.mix_play());
    on!(on_collab_show, |app| app.collab_show());
    on!(on_collab_switch, |app, which, on| app.collab_switch(which, on));
    on!(on_collab_turn_off, |app| app.collab_turn_off());
    on!(on_collab_invite, |app| app.collab_invite());
    on!(on_collab_member_channel, |app, index| app.collab_member_channel(index.max(0) as usize));
    on!(on_collab_member_action, |app, index, action| app
        .collab_member_action(index.max(0) as usize, action.max(0) as usize));
    on!(on_invite_join, |app| app.invite_join());
    on!(on_vote, |app, id, up| app.vote_on(id.max(0) as usize, up));
    on!(on_song_people, |app, id| app.show_song_people(id.max(0) as usize));
    on!(on_panel_changed, |app, panel| {
        // Kept for the next start; the other panels (Friends, Devices…) are
        // passing visits, never left open.
        if (0..=3).contains(&panel) {
            store::save_soon("side-panel", &panel.to_string());
        }
        // Now playing previews the lyrics, so it needs them too.
        if panel == 2 || panel == 3 {
            app.load_lyrics();
        }
        if panel == 6 {
            app.friends_opened();
        }
    });
    on!(on_friends_create, |app, username, name| app.friends_create(username.to_string(), name.to_string()));
    on!(on_friends_search, |app, text| app.friends_search(text.to_string()));
    on!(on_friends_add, |app, username| app.friends_add(username.to_string()));
    on!(on_friends_remove, |app, id| app.friends_remove(id.to_string()));
    on!(on_friends_take_back, |app, id| app.friends_take_back(id.to_string()));
    on!(on_friends_decline, |app, id| app.friends_decline_request(id.to_string()));
    on!(on_friends_play, |app, id| app.friends_play(&id));
    on!(on_friends_ask, |app, id| app.friends_ask(id.to_string()));
    on!(on_friends_invite, |app, id| app.friends_invite(id.to_string()));
    on!(on_friends_copy_link, |app| app.friends_copy_link());
    on!(on_friends_popup_answer, |app, id, yes| app.friend_popup_answer(&id, yes));
    on!(on_friends_save_profile, |app, name, username| app.friends_save_profile(name.to_string(), username.to_string()));
    on!(on_friends_set_sharing, |app, on| app.friends_set_sharing(on));
    on!(on_friends_set_private, |app, on| app.friends_set_private(on));
    on!(on_friends_set_picture, |app, use_ytm| app.friends_set_picture(use_ytm));
    on!(on_lyrics_seek, |app, ms| app.seek_to(ms as f32 / 1000.0));
    on!(on_save_cookie, |app, text| app.save_cookie(&text));
    on!(on_open_sign_in, |app| app.open_sign_in());
    on!(on_sign_out, |app| app.sign_out());
    on!(on_youtube_ask_answer, |app, switch| app.youtube_ask_answer(switch));
    on!(on_save_services, |app| app.save_services());
    on!(on_lastfm_connect, |app| app.lastfm_connect());
    on!(on_tonearm_open, |app| app.tonearm_open());
    on!(on_tonearm_request_code, |app, email| app.tonearm_request_code(email.to_string()));
    on!(on_tonearm_sign_in, |app, email, code| app.tonearm_sign_in(email.to_string(), code.to_string()));
    on!(on_tonearm_pair_claim, |app, code| app.tonearm_pair_claim(code.to_string()));
    on!(on_tonearm_pair_start, |app| app.tonearm_pair_start());
    on!(on_party_start, |app| app.party_start());
    on!(on_party_join, |app, text| app.party_join(text.to_string()));
    on!(on_party_copy_link, |app| app.party_copy_link());
    on!(on_party_end, |app| app.party_end());
    on!(on_party_clear, |app| app.party_clear());
    on!(on_party_picked, |app, choice| app.party_picked(choice as usize));
    on!(on_party_listen, |app, here| app.party_listen(here));
    on!(on_party_ask_join, |app, here| app.party_ask_join(here));
    on!(on_party_set_others, |app, on| app.party_set_others(on));
    on!(on_party_set_shared_pause, |app, on| app.party_set_shared_pause(on));
    on!(on_party_vote, |app, at| {
        let id = app.player.borrow().queue.items().get(at as usize).and_then(|i| i.video_id.clone());
        if let Some(id) = id {
            app.party_vote(id, false);
        }
    });
    on!(on_swap_pick, |app, at| app.party_swap_open(at as usize));
    on!(on_swap_search, |app, text| app.party_swap_search(&text));
    on!(on_swap_choose, |app, id| app.party_swap_choose(id as usize));
    on!(on_party_vote_skip, |app| {
        let id = app.player.borrow().queue.current().and_then(|i| i.video_id.clone());
        if let Some(id) = id {
            app.party_vote(id, true);
        }
    });
    on!(on_party_set_mode, |app, index| app.party_set_mode(tonearm_core::party_mode::Mode::at(index as usize)));
    on!(on_party_tv_toggled, |app, part| app.party_set_tv(part));
    on!(on_party_remove, |app, id| app.party_remove(id.to_string()));
    on!(on_party_member_moved, |app, id, to| app.party_move_member(&id, to.max(0) as usize));
    on!(on_tonearm_sign_out, |app| app.tonearm_sign_out());
    on!(on_connect_choice_changed, |app, choice| app.connect_set_on(choice == 0));
    on!(on_connect_picked, |app, index| app.connect_picked(index as usize));
    on!(on_open_tonearm_account, |app| {
        app.ui.invoke_show_tonearm_account();
        app.ui.set_nav(3);
    });
    on!(on_tonearm_remove_device, |app, index| app.tonearm_remove_device(index.max(0) as usize));
    app.show_tonearm_account();
    app.show_you();
    app.show_youtube_note();
    app.check_developer();
    on!(on_open_spotify_web, |_app| services::open_browser("https://open.spotify.com/"));
    on!(on_onboarding_next, |app| app.onboarding_next());
    on!(on_onboarding_back, |app| app.onboarding_back());
    on!(on_onboarding_without, |app| app.onboarding_without());
    on!(on_spotify_sign_in, |app| sign_in::open_for(&app, sign_in::Service::Spotify));
    on!(on_sync_open, |app, key, side| app.sync_open(&key, side));
    on!(on_sync_act, |app, key, action| app.sync_act(key.to_string(), action));
    on!(on_discord_toggle, |app| app.discord_toggle());
    on!(on_discord_account_link, |app| app.discord_account_link());
    on!(on_discord_account_unlink, |app| app.discord_account_unlink());
    on!(on_discord_status_changed, |app, choice| app.discord_status(choice));
    on!(on_discord_party_button_changed, |app, on| app.discord_party_button(on));
    on!(on_lastfm_love_changed, |app, on| app.lastfm_love(on));
    on!(on_discord_plays_changed, |app, on| app.discord_plays(on));
    on!(on_lastfm_period_changed, |app, _period| app.load_lastfm_stats());
    on!(on_friend_lastfm_period_changed, |app, _period| app.load_friend_lastfm());
    on!(on_friends_lastfm, |app, id| app.friends_lastfm(id.to_string()));
    on!(on_lastfm_show_friends_changed, |app, on| app.lastfm_set_show_friends(on));
    on!(on_check_update, |app| app.check_update(false, false));
    on!(on_show_update, |app| app.show_update());
    on!(on_install_update, |app| app.install_update(true));
    on!(on_auto_updates_changed, |app, on| {
        tonearm_core::settings::set_auto_updates(on);
        app.ui.set_auto_updates(on);
    });
    on!(on_toast_clicked, |app| app.toast_clicked());
    on!(on_queue_put_back, |app| app.put_queue_back());
    on!(on_cache_choice_changed, |app, choice| app.set_cache_choice(choice));
    on!(on_smart_choice_changed, |app, choice| app.set_smart_choice(choice));
    on!(on_downloads_metered_changed, |_app, on| offline::set_wifi_only(!on));
    on!(on_clear_cache, |app| app.clear_cache());
    on!(on_local_folder_choose, |app| app.local_folder_choose());
    on!(on_local_folder_remove, |app| app.local_folder_remove());
    on!(on_local_scan, |app| app.local_scan(true));
    on!(on_local_unmatched_open, |app| app.local_unmatched_open());
    on!(on_local_history_changed, |_app, on| tonearm_core::local_library::set_counts_in_history(on));
    app.ui.set_library_orders(ModelRc::new(VecModel::from_iter(tonearm_core::list_order::NAMES.map(SharedString::from))));
    app.ui.set_library_order(tonearm_core::list_order::library_choice() as i32);
    on!(on_library_order_changed, |app, choice| {
        tonearm_core::list_order::set_library_choice(choice.max(0) as usize);
        app.open(Route::Library, false);
    });
    on!(on_crossfade_choice_changed, |app, choice| app.set_crossfade_choice(choice));
    on!(on_crossfade_manual_choice_changed, |app, choice| app.set_crossfade_manual_choice(choice));
    on!(on_crossfade_type_choice_changed, |app, choice| app.set_crossfade_type_choice(choice));
    on!(on_cast_part_changed, |app, part, choice| app.set_cast_part(part, choice));
    on!(on_cover_moved, |app, from, to| app.move_cover(from as usize, to as usize));
    on!(on_toggle_mix, |app| app.toggle_mix());
    on!(on_download_page, |app| app.download_page());
    on!(on_edit_mix, |app, id| app.edit_mix(id as usize));
    on!(on_analyse_now, |app, id| app.analyse_now(id as usize));
    on!(on_preview_mix, |app, id| app.preview_row_mix(id as usize));
    on!(on_mix_preview, |app| app.preview_editing());
    on!(on_mix_editor_left, |app| app.editor_left());
    on!(on_mix_swap, |app, id, play| app.swap_mix(id as usize, play));
    on!(on_mix_preset_picked, |app, i| app.mix_preset_picked(i as usize));
    {
        use tonearm_core::mix_editor::*;
        on!(on_mix_volume_picked, |app, i| app.mix_choice_picked(CHOICE_VOLUME as u8, i as usize));
        on!(on_mix_eq_picked, |app, i| app.mix_choice_picked(CHOICE_EQ as u8, i as usize));
        on!(on_mix_filter_picked, |app, i| app.mix_choice_picked(CHOICE_FILTER as u8, i as usize));
        on!(on_mix_effect_picked, |app, i| app.mix_choice_picked(CHOICE_EFFECT as u8, i as usize));
        on!(on_mix_loop_picked, |app, i| app.mix_choice_picked(CHOICE_LOOP as u8, i as usize));
        on!(on_mix_vocals_picked, |app, i| app.mix_vocals_picked(i as usize));
        on!(on_mix_vocals_moved, |app, side, at| app.mix_vocals_moved(side as usize, at as f64));
        on!(on_mix_length_picked, |app, i| app.mix_choice_picked(CHOICE_LENGTH as u8, i as usize));
        on!(on_mix_tried, |app, part, i| app.mix_choice_tried(part as usize, usize::try_from(i).ok()));
    }
    on!(on_mix_beatmatch_toggled, |app| app.mix_beatmatch_toggled());
    on!(on_mix_key_lock_toggled, |app| app.mix_key_lock_toggled());
    on!(on_mix_save_chosen, |app, act| app.mix_save_chosen(act));
    on!(on_mix_share, |app| app.share_editing());
    on!(on_mix_picture_shape, |app, shape| app.set_picture_shape(shape));
    on!(on_mix_undo, |app| app.mix_undo());
    on!(on_mix_redo, |app| app.mix_redo());
    on!(on_stealth_toggle, |app| app.stealth_toggle());
    on!(on_stealth_hide, |app, which, on| app.stealth_hide(which, on));
    on!(on_stealth_off_changed, |app, choice| app.stealth_off_changed(choice));
    on!(on_mix_dragged, |app, side, seconds, exact| app.mix_dragged(side, seconds as f64, exact));
    on!(on_translate_choice_changed, |app, choice| app.set_translate_choice(choice));
    on!(on_cover_pulse_changed, |app, on| {
        app.ui.set_cover_pulse(on);
        app.disk.run(move || tonearm_core::settings::set_cover_pulse(on));
        app.sync_settings_soon();
    });
    on!(on_moving_pages_changed, |app, on| {
        app.show_moving_pages(on);
        app.disk.run(move || tonearm_core::settings::set_moving_pages(on));
        app.sync_settings_soon();
    });
    on!(on_video_info_changed, |app, on| {
        app.ui.set_video_info(on);
        app.disk.run(move || tonearm_core::settings::set_video_info(on));
    });
    on!(on_holiday_themes_changed, |app, on| {
        season::set_themes(on);
        app.show_season();
        app.sync_settings_soon();
    });
    on!(on_video_lyrics_changed, |app, on| {
        app.ui.set_video_lyrics(on);
        app.disk.run(move || tonearm_core::settings::set_video_lyrics(on));
        app.sync_settings_soon();
    });
    on!(on_dev_status_changed, |app, which, on| app.set_dev_status(which as usize, on));
    // detail pages, links and the right click menu
    on!(on_show_all, |app, id| app.show_all(id as usize));
    on!(on_play_shelf, |app, from, count| app.play_shelf(from as usize, count as usize));
    on!(on_chip_clicked, |app, index| app.chip_clicked(index as usize));
    on!(on_byline_clicked, |app| app.byline_clicked());
    on!(on_open_web, |_app, url| services::open_browser(&url));
    on!(on_toggle_follow, |app| app.toggle_follow());
    on!(on_toggle_follow_about, |app| app.toggle_follow_about());
    on!(on_toggle_like_page, |app| app.toggle_like_page());
    on!(on_open_browse, |app, id| app.open_browse(&id));
    on!(on_prefetch_browse, |app, id| app.prefetch_browse(&id));
    on!(on_item_menu, |app, source, id| app.item_menu(source, id));
    on!(on_menu_picked, |app, index| app.menu_picked(index as usize));
    on!(on_pinned_clicked, |app, index| app.open_pinned(index.max(0) as usize));
    on!(on_pinned_play, |app, index| app.play_pinned(index.max(0) as usize));
    on!(on_pinned_moved, |app, from, to| app.move_pinned(from.max(0) as usize, to.max(0) as usize));
    on!(on_pinned_into, |app, from, onto| app.drop_pinned_into(from.max(0) as usize, onto.max(0) as usize));
    app.ui
        .set_pinned(ModelRc::from(app.pinned_rows.borrow().model.clone()));
    app.ui
        .set_pinned_kinds(ModelRc::from(app.pinned_rows.borrow().kinds.clone()));
    app.ui.set_pinned_at(ModelRc::from(app.pinned_rows.borrow().at.clone()));
    app.show_quick_access();
    app.show_services();
    app.start_settings_sync();
    // The mix editor under test (test_mix_editor) needs no sign in.
    if std::env::var_os("TONEARM_TEST_MIX").is_none() {
        app.start_onboarding();
    }
    app.ui.set_crossfade_choice(
        CROSSFADE_CHOICES
            .iter()
            .position(|&c| c == app.crossfade.get())
            .unwrap_or(0) as i32,
    );
    app.ui.set_crossfade_manual_choice(i32::from(app.crossfade_manual.get()));
    app.ui.set_crossfade_type_choice(tonearm_core::settings::crossfade_type() as i32);
    app.ui.set_translate_choice(app.translate.get() as i32);
    app.ui.set_video_lyrics(tonearm_core::settings::video_lyrics());
    app.ui.set_video_info(tonearm_core::settings::video_info());
    app.ui.set_cover_pulse(tonearm_core::settings::cover_pulse());
    app.show_moving_pages(tonearm_core::settings::moving_pages());
    app.show_cast_parts();
    app.show_dev_status();
    app.ui.set_levelling_choice(app.levelling.get());
    app.equaliser_show();
    app.show_singing();
    app.ui.set_videos_choice(tonearm_core::settings::videos());
    let plain = store::load_switch("performance", false);
    app.ui.set_performance_choice(i32::from(plain));
    app.show_season();
    app.ui.global::<Season>().set_snow(!plain);
    let mesh = store::load_switch("backdrop-style", false);
    app.ui.set_backdrop_style(i32::from(mesh));
    app.ui.global::<Mesh>().set_on(mesh);
    app.ui.set_quality_wifi_choice(tonearm_core::settings::quality(false));
    app.ui.set_quality_metered_choice(tonearm_core::settings::quality(true));
    app.ui.set_quality_download_choice(tonearm_core::settings::download_quality());
    app.show_cover_order();
    app.ui.set_close_choice(if app.close_to_tray.get() { 0 } else { 1 });
    // The side menu as it was left: folded to its icons, or open.
    app.ui.set_menu_collapsed(store::load_switch("menu-collapsed", false));
    // The side panel as it was left: closed, Queue, Lyrics or Now playing.
    if let Some(panel) = store::load("side-panel").and_then(|v| v.trim().parse::<i32>().ok()).filter(|p| (1..=3).contains(p)) {
        app.ui.invoke_restore_panel(panel);
        app.ui.invoke_panel_changed(panel);
    }
    // The side menu's and side panel's widths, as last dragged.
    let width = |key: &str| store::load(key).and_then(|v| v.trim().parse::<f32>().ok());
    if let Some(w) = width("menu-width") {
        app.ui.set_menu_width(w);
    }
    if let Some(w) = width("panel-width") {
        app.ui.set_panel_wanted(w);
    }
    // Lossless files: the card at once, a scan for new files once started up.
    app.ui.set_local_history(tonearm_core::local_library::counts_in_history());
    app.show_local(&tonearm_core::local_library::status());
    std::thread::spawn(library::freeze_saved_mixes);
    {
        let weak = Rc::downgrade(&app);
        slint::Timer::single_shot(Duration::from_secs(8), move || {
            if let Some(app) = weak.upgrade() {
                app.start_local_files();
            }
        });
    }
    {
        let weak = Rc::downgrade(&app);
        app.ui.window().on_close_requested(move || {
            if let Some(app) = weak.upgrade() {
                app.close_window();
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    app.ui
        .set_suggestions(ModelRc::from(app.suggest.borrow().rows.clone()));
    app.ui.set_sync_rows(ModelRc::from(app.sync_rows.clone()));
    app.show_recent_searches();

    let resting = bars_data(playing_bars::RESTING);
    app.ui.global::<Now>().set_bars_rest(resting.clone());
    app.ui.global::<Now>().set_bars(resting);
    app.steps.begin(Rc::downgrade(&app), SLOW_TICK);

    online::watch(|online| on_ui(move |app| app.online_changed(online)));
    app.open(Route::Home, true);
    if signed_in {
        app.check_account(false);
    }
    app.ui
        .set_up_next(ModelRc::from(app.player.borrow().up_next.clone()));
    app.ui.set_up_next_at(ModelRc::from(app.player.borrow().up_next_at.clone()));
    app.restore_session();
    app.ui.set_connect_choice(i32::from(!tonearm_core::settings::connect_on()));
    app.connect_begin();
    app.friends_begin();
    app.stealth_begin();
    app.assistants_begin();
    app.stream_deck_begin();
    app.repair_downloads();
    app.begin_downloads();
    tonearm_core::lyrics_saved::begin(&app.client, music_video::metered);
    tonearm_core::explicit::begin(|id, _| {
        let id = id.to_string();
        on_ui(move |app| app.refresh_marks(Some(&id)));
    });
    app.ui.set_auto_updates(tonearm_core::settings::auto_updates());
    app.check_update(true, args.iter().any(|a| a == "--preview-update"));
    app.schedule_update_checks();
    app.test_mix_editor();
    app.schedule_syncs();
    app.schedule_dj();
    app.start_cast_search();
    app.lab_begin_automatic();
    // Opened with a link (tonearm://party/K7Q-M4P, a friend's, or their web
    // links): open it.
    if let Some(link) = args.iter().find(|a| is_app_link(a)) {
        app.open_link(link);
    }
    // Not `run`, which quits as soon as the window hides in the tray.
    // Another start brings this copy forward, and opens the link it was
    // started with (Open in Tonearm, or a notification's button, while
    // Tonearm is already open).
    #[cfg(windows)]
    instance.listen(|link| {
        on_ui(move |app| {
            // A notification's Accept or Decline needs no window.
            let answer = link.as_deref().is_some_and(|l| l.starts_with("tonearm://friends/yes/") || l.starts_with("tonearm://friends/no/"));
            if !answer {
                app.show_window();
            }
            if let Some(link) = link {
                app.open_link(&link);
            }
        })
    });
    app.ui.show()?;
    app.home_top_begin();
    // Where it was left, the moment the window exists.
    #[cfg(windows)]
    {
        let ui = app.ui.as_weak();
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = ui.upgrade() {
                frame::attach(&ui);
                placement::restore(ui.window());
            }
        });
    }
    #[cfg(windows)]
    let place_timer = slint::Timer::default();
    #[cfg(windows)]
    {
        let ui = app.ui.as_weak();
        place_timer.start(slint::TimerMode::Repeated, Duration::from_secs(2), move || {
            if let Some(ui) = ui.upgrade() {
                placement::save_settled(ui.window());
            }
        });
    }
    startup_mark("set up");
    // The first moment the window is free again, and any long hold after.
    slint::Timer::single_shot(Duration::ZERO, || startup_mark("window free"));
    let beat = Rc::new(Cell::new(Instant::now()));
    let watch = slint::Timer::default();
    watch.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
        let gap = beat.replace(Instant::now()).elapsed();
        let by = ui_timing::take_held();
        if gap > Duration::from_millis(300) {
            startup_mark(&format!("window held {} ms ({by})", gap.as_millis()));
        }
    });
    let result = slint::run_event_loop_until_quit();
    // Quit from the tray, or the window closed.
    #[cfg(windows)]
    placement::save(app.ui.window());
    let _ = app.ui.hide();
    app.assistants.borrow_mut().take();
    app.stream_deck.borrow_mut().take();
    app.finish_cast();
    // A status shown through the Tonearm account stays on Discord until
    // cleared (a Discord app here clears its own as Tonearm closes).
    if tonearm_core::discord_link::linked() {
        app.services.stop_and_wait(Duration::from_secs(3));
    }
    #[cfg(windows)]
    taskbar::detach();
    // Save where we are, and wait for it behind any saves still queued.
    app.save_session();
    let (done, wait) = std::sync::mpsc::channel();
    app.disk.run(move || {
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(Duration::from_secs(3));
    store::finish_saves();
    APP.with(|slot| slot.borrow_mut().take());
    // Let go first, so an updated copy started now is not turned away.
    #[cfg(windows)]
    drop(instance);
    update::relaunch_if_updated();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Buttons with words on them have corners a quarter of their height
    /// (`self.height / 4`), as on the phone, never a pill's. A clickable shape whose corners are half
    /// its height and that holds words fails here; an icon-only one (a
    /// round play button, a picture) says so with `// round` on its line.
    #[test]
    fn a_lyric_row_never_runs_past_its_room() {
        let lyrics = |text: &str| tonearm_core::lyrics::Line { text: text.into(), ..Default::default() };
        for (text, room) in [
            ("My love is growing stronger, as you become a habit to me", 18.75),
            ("I'm down on my knees, just please, don't make me stop now", 20.0),
            ("あなたをあまりにも長く愛してきたので、今さらやめることなんてできない", 12.0),
        ] {
            let rows: Vec<String> = super::wrap(&lyrics(text), room).into_iter().map(|(row, _)| row).collect();
            assert!(rows.len() > 1 && rows.iter().all(|row| crate::blur::width(row.trim_end()) <= room), "{rows:?}");
            assert_eq!(rows.concat(), text);
            assert!(!rows.iter().any(|row| row.starts_with('、')));
        }
        assert_eq!(super::wrap(&lyrics("Unbreakable"), 1.0).len(), 1);
    }

    #[test]
    fn worded_buttons_are_not_pills() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/ui");
        let files = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "slint"));
        let pills: Vec<String> = files.flat_map(|file| pills_in(&file.file_name().unwrap().to_string_lossy(), &std::fs::read_to_string(&file).unwrap())).collect();
        assert!(pills.is_empty(), "worded buttons shaped as pills (use self.height / 4, or mark an icon-only one // round):\n{}", pills.join("\n"));
    }

    /// The clickable shapes with words in them that are half their height
    /// round, in a file of the windows.
    fn pills_in(file: &str, ui: &str) -> Vec<String> {
        let lines: Vec<&str> = ui.lines().collect();
        let px = |s: &str| s.trim().strip_suffix("px").and_then(|n| n.trim().parse::<f32>().ok());
        let mut pills = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let Some(value) = line.trim().strip_prefix("border-radius:").and_then(|v| v.split(';').next()) else { continue };
            if line.contains("// round") {
                continue;
            }
            // The shape's own height: just above, or just below.
            let height = lines[i.saturating_sub(12)..i]
                .iter()
                .rev()
                .chain(lines[i + 1..(i + 6).min(lines.len())].iter())
                .find_map(|l| l.trim().strip_prefix("height:").and_then(|h| h.split(';').next()));
            let half = value.contains("/ 2")
                || matches!((px(value), height.and_then(px)), (Some(r), Some(h)) if (r * 2.0 - h).abs() < 0.6);
            // Dots and radio rings are round on purpose; a button is taller.
            let small = height.and_then(px).is_some_and(|h| h < 24.0);
            if !half || small {
                continue;
            }
            let after = &lines[i + 1..(i + 30).min(lines.len())];
            let clicks = after.iter().any(|l| l.contains("TouchArea") || l.contains("clicked"));
            let words = after.iter().any(|l| {
                let Some(text) = l.trim().strip_prefix("text:") else { return false };
                let text = text.trim();
                // A glyph (or a choice of glyphs) or a picture's letter isn't words.
                !(text.contains("Icons.") && !text.contains('"')) && !text.contains("letter")
            });
            if clicks && words {
                pills.push(format!("ui/{file}:{}: {}", i + 1, line.trim()));
            }
        }
        pills
    }

    /// The phone's half of the same rule: a clickable shape with words in it
    /// uses Tonearm.iconShape, never a circle or half its height.
    #[test]
    fn phone_worded_buttons_are_not_pills() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("android/app/src/main/java/app/tonearm");
        let entries = std::fs::read_dir(&dir).expect("the phone app sits beside the desktop one");
        let dp = |s: &str| s.trim().strip_suffix(".dp").and_then(|n| n.parse::<f32>().ok());
        // The number in `name(12.dp)` for every `name(` on the line.
        let sizes = |l: &str, name: &str| -> Vec<f32> {
            l.match_indices(name).filter_map(|(at, _)| l[at + name.len()..].split(')').next().and_then(dp)).collect()
        };
        let mut pills = Vec::new();
        let mut files = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "kt") {
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                if line.contains("// round") || line.trim_start().starts_with("import ") {
                    continue;
                }
                let radii = sizes(line, "RoundedCornerShape(");
                let circle = line.contains("CircleShape");
                if !circle && radii.is_empty() {
                    continue;
                }
                let near = lines[i.saturating_sub(3)..=i].join("\n");
                let heights: Vec<f32> = [sizes(&near, ".height("), sizes(&near, ".size(")].concat();
                let half = circle || radii.iter().any(|r| heights.iter().any(|h| (r * 2.0 - h).abs() < 0.6));
                let small = !heights.is_empty() && heights.iter().all(|h| *h < 24.0);
                if !half || small {
                    continue;
                }
                let after = lines[i..(i + 14).min(lines.len())].join("\n");
                let clicks = after.contains("clickable") || after.contains("onClick");
                // Words: a Text with a letter in its string, or a label passed in.
                let words = after.match_indices("Text(").any(|(at, _)| {
                    let arg = after[at + 5..].trim_start();
                    if let Some(s) = arg.strip_prefix('"') {
                        s.split('"').next().is_some_and(|s| s.chars().any(char::is_alphabetic))
                    } else {
                        ["label", "text", "title"].iter().any(|w| arg.starts_with(w))
                    }
                });
                if clicks && words {
                    pills.push(format!("{}:{}: {}", path.file_name().unwrap().to_string_lossy(), i + 1, line.trim()));
                }
            }
        }
        assert!(files > 10, "found the phone's Kotlin in {}", dir.display());
        assert!(pills.is_empty(), "phone worded buttons shaped as pills (use RoundedCornerShape(Tonearm.button), or mark an icon-only one // round):\n{}", pills.join("\n"));
    }

    #[test]
    fn scrobbles_name_only_the_first_artist() {
        let linked = Item {
            artists: vec![
                ("Shakira".into(), Some("UC1".into())),
                ("Burna Boy".into(), Some("UC2".into())),
            ],
            ..Item::default()
        };
        assert_eq!(lead_artist(&linked, "Shakira & Burna Boy"), "Shakira");
        // A duo is one linked artist, so it stays whole.
        let duo = Item {
            artists: vec![("Simon & Garfunkel".into(), Some("UC3".into()))],
            ..Item::default()
        };
        assert_eq!(lead_artist(&duo, "Simon & Garfunkel"), "Simon & Garfunkel");
        // No links: cut at the first separator.
        let plain = Item::default();
        assert_eq!(lead_artist(&plain, "HUNTR/X, EJAE & REI AMI"), "HUNTR/X");
        assert_eq!(lead_artist(&plain, "Alex Warren"), "Alex Warren");
    }

    fn songs(ids: &[&str]) -> Vec<Item> {
        ids.iter()
            .map(|id| Item {
                video_id: Some(id.to_string()),
                ..Item::default()
            })
            .collect()
    }

    fn ids(items: &[Item]) -> Vec<String> {
        items.iter().filter_map(|i| i.video_id.clone()).collect()
    }

    #[test]
    fn the_desktop_queue_follows_the_shared_rules() {
        let mut queue: Queue<Item> = Queue::default();
        queue.set_shuffle(true, same_item);
        queue.start(songs(&["a", "b", "c", "d", "e"]), 2);
        // Shuffle starts with the picked song and keeps every song.
        assert_eq!(queue.current().and_then(|i| i.video_id.as_deref()), Some("c"));
        let mut all = ids(queue.items());
        all.sort();
        assert_eq!(all, ["a", "b", "c", "d", "e"]);
        // Songs found late go after the playing one, never twice.
        queue.shuffle_in(songs(&["f", "b"]), same_item, |_| 0);
        assert_eq!(queue.items().len(), 6);
        assert_eq!(queue.items()[1].video_id.as_deref(), Some("f"));
        // Add to queue sits right after the playing song.
        let mut player = Player { queue, ..Player::default() };
        let last = |_: Option<&Item>, queued: &[Item]| queued.len();
        assert!(player.queue_by_hand(songs(&["x"]).remove(0), last).is_ok());
        assert_eq!(player.queue.items()[1].video_id.as_deref(), Some("x"));
        assert_eq!(player.queue_by_hand(songs(&["x"]).remove(0), last), Err("That is already in the queue"));
        assert_eq!(player.queue_by_hand(songs(&["c"]).remove(0), last), Err("That is playing now"));
        // Shuffle off: the list's own order, "x" next and "f" at the end.
        player.queue.set_shuffle(false, same_item);
        assert_eq!(ids(player.queue.items()), ["a", "b", "c", "x", "d", "e", "f"]);
        assert_eq!(player.queue.index(), 2);
    }

    #[test]
    fn a_play_count_is_no_artist() {
        let item = Item {
            subtitle: "2.7M plays".into(),
            artists: vec![("Wisp".into(), None)],
            ..Item::default()
        };
        assert_eq!(credits_with_album(&item).0, "Wisp");
        let plain = Item {
            kind: Kind::Song,
            subtitle: "Wisp • If Not Winter".into(),
            ..Item::default()
        };
        assert_eq!(credits_with_album(&plain).0, "Wisp");
        assert_eq!(credits_with_album(&plain).1, "If Not Winter");
    }

    #[test]
    fn a_length_is_no_artist() {
        let item = Item {
            subtitle: "Song • 2:38 • 35M plays".into(),
            artists: vec![("Don Toliver".into(), None)],
            ..Item::default()
        };
        let (artist, album, seconds) = credits_with_album(&item);
        assert_eq!(artist, "Don Toliver");
        assert_eq!(album, "");
        assert_eq!(seconds, 158.0);
    }
}

/// Last.fm stats as the profile and a friend's overlay show them; an error
/// shows with empty lists.
fn lastfm_view(result: Result<tonearm_core::lastfm_stats::Stats, String>) -> LastfmView {
    use tonearm_core::lastfm_stats::{plays_text, thousands, year_of, Stats, Top};
    let (stats, error) = match result {
        Ok(stats) => (stats, String::new()),
        Err(message) => (Stats::default(), plain(&message)),
    };
    let rows = |tops: &[Top]| {
        let rows: Vec<LastfmRow> = tops
            .iter()
            .map(|top| LastfmRow { name: top.name.as_str().into(), detail: top.artist.as_str().into(), plays: plays_text(top.plays).into() })
            .collect();
        ModelRc::new(VecModel::from(rows))
    };
    LastfmView {
        busy: false,
        error: error.into(),
        scrobbles: if stats.scrobbles > 0 { thousands(stats.scrobbles).into() } else { "–".into() },
        since: year_of(stats.since).map_or("–".into(), |y| y.to_string().into()),
        artists: rows(&stats.artists),
        songs: rows(&stats.songs),
        albums: rows(&stats.albums),
    }
}
