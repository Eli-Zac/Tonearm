//! The right click menu, and the queue actions it offers.
//!
//! The window asks for a menu with a source and an id. We look the item
//! up, offer only what makes sense for it, and keep what each line does
//! until one is picked. An item's own lines come from the core's `menu`,
//! which the phone shares.

use crate::downloading::Download;
use crate::innertube::model::{Header, Item, Kind};
use crate::{quick_access, on_ui, shuffled, App, Icons, MenuEntry, MenuList, PlayingFrom};
use tonearm_core::menu::{self as core_menu, artist_songs, collection_songs, is_collection};
use tonearm_core::offline::lists;
use tonearm_core::queue::Taken;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

thread_local! {
    /// Playlists seen to be the user's own (their page said editable), by
    /// browse id, so a list's right-click offers Edit playlist for them.
    static OWN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    /// The menu open now, counted up by one for each, so what is looked up
    /// for one never lands in the next.
    static MENU: Cell<u64> = const { Cell::new(0) };
    /// What its item's page said, by the item's browse id.
    /// The menu whose song's album has been asked for, by its number.
    static ALBUM_LOOKED: Cell<u64> = const { Cell::new(0) };
    static LOOKED: RefCell<Option<(String, Looked)>> = const { RefCell::new(None) };
}

/// What an item's own page says that the list it was in didn't.
struct Looked {
    library: Option<(String, bool)>,
    followed: bool,
}

/// Counts a new menu up.
fn next_menu() -> u64 {
    LOOKED.set(None);
    MENU.set(MENU.get() + 1);
    MENU.get()
}

/// Remembers a playlist page that said it is the user's own.
pub(crate) fn remember_own(browse_id: &str) {
    OWN.with(|own| own.borrow_mut().insert(browse_id.to_string()));
}

/// Another account's playlists aren't the user's own.
pub(crate) fn forget_own() {
    OWN.with(|own| own.borrow_mut().clear());
}

/// How to play the songs of an album or playlist once they are fetched.
#[derive(Clone, Copy)]
pub enum Then {
    Play,
    Shuffle,
}

#[derive(Clone)]
pub enum Action {
    PlayNext(Item),
    AddToQueue(Item),
    PlayForAll(Item),
    Browse(String),
    /// A song's radio.
    Radio(Item),
    ToggleDownload(Item),
    DownloadAll(Item),
    /// A downloaded list by its page id, and its title.
    RemoveDownloads(String, String),
    /// Asks where, then saves the song as an audio file there.
    SaveToFile(Item),
    /// Has the song's Enhanced vocals made next.
    Enhance(Item),
    /// Likes a song that is not the one playing.
    Like(Item),
    /// Likes or unlikes the song that is playing.
    LikePlaying,
    /// Shares the mix into or out of the song playing as a link.
    ShareTransition,
    /// Opens the report sheet for the last mix heard.
    ReportMix,
    /// Copies a link to the playlist, to paste and share.
    Share(String),
    /// Opens the editor on the mix from the song playing into the next.
    EditNextMix,
    SkipNextMix,
    /// Fetches an album or playlist, then plays or downloads its songs.
    Collection(Item, Then),
    /// Fetches an artist page and plays its shuffle, or its radio.
    Artist(String, bool, PlayingFrom),
    PlayPage(bool),
    /// Opens Add to playlist for a song.
    AddToPlaylist(Item),
    /// Takes a song out of the playlist on this page.
    OutOfPlaylist(String, Item),
    /// Takes the song at this place in the queue out of it, if it is
    /// still this song there: Remove from queue.
    OutOfQueue(usize, Item),
    SwapInParty(usize),
    /// Saves an album or playlist to the library, or takes it out: its
    /// playlist id, true to save, and its title.
    Library(String, bool, String),
    /// Follows an artist, or stops: channel id, true to follow, the name.
    Follow(String, bool, String),
    /// Opens Edit playlist for the playlist on the page.
    EditPlaylist,
    /// Opens Edit playlist for one of the user's own playlists in a list,
    /// by its browse id ("VL…"), once its page has loaded.
    EditPlaylistOf(String),
    /// Opens the album of a song that came without one, found first.
    FindAlbum(Item),
    /// Opens Edit order for the playlist on the page.
    EditOrder,
    /// Pins an album, artist or playlist to the side menu's Quick access,
    /// or unpins it.
    Pin(Item),
    /// Turns the menu into the places a pin can go: Quick access and its
    /// folders. Nothing pins until one is picked.
    PinPlaces(Item),
    /// Pins into a folder (None: in none), or moves the pin there.
    PinTo(Item, Option<String>),
    /// Asks a name, then pins into a new folder of that name.
    NewPinFolder(Item),
    /// Asks a new name for a Quick access folder.
    RenamePinFolder(String),
    /// Takes a Quick access folder away, keeping its pins.
    RemovePinFolder(String),
    /// Copies a Spotify playlist into YouTube Music: its browse id and name.
    CopyToYouTube(String, String),
    /// Pairs a playlist with one on the other service and syncs them: a
    /// Spotify browse id or a YouTube Music browse id, and its name.
    StartSync(String, String),
    /// Syncs a pair now, by its Spotify browse id.
    SyncNow(String),
    /// Undoes a pair's latest sync.
    UndoSync(String),
    /// Stops syncing a pair: its Spotify browse id and name.
    StopSync(String, String),
    /// Makes the removals held for the user, or keeps the songs.
    RemoveHeld(String),
    KeepHeld(String),
    /// One of the hero's buttons, folded into the dots menu for want of
    /// room: 1 shuffle, 2 mix, 3 follow, 4 save, 5 download.
    Hero(u8),
    /// Sorts the list on the page by a column (`PageState.sort`'s).
    Sort(i32),
    /// Shows list pages in the Compact view (true) or the List.
    View(bool),
    /// A sleep timer choice, as `tonearm_core::sleep::OPTIONS` numbers them.
    Sleep(usize),
    /// A heading or a greyed line, which does nothing.
    Inert,
}

/// What the name prompt is asking for.
pub enum Prompt {
    /// Yes to delete this playlist, with its title.
    Delete(String, String),
    /// Yes to deleting the open page's downloads: its title, and the list
    /// it is kept as, or else the songs saved one by one.
    RemoveDownloads { title: String, list: Option<String>, songs: Vec<String> },
    /// A name for a new Quick access folder, to pin this into.
    NewFolder(Item),
    /// A new name for this Quick access folder.
    RenameFolder(String),
    /// A length of its own for the sleep timer.
    SleepLength,
    /// Yes to forgetting the listening history.
    ClearHistory,
    /// Yes to downloading what won't fit.
    DownloadAnyway(Download),
}

/// Where a right click came from, as the window numbers it.
const PAGE_ITEM: i32 = 0;
const QUEUE_ITEM: i32 = 1;
const PLAYING: i32 = 2;
const PAGE: i32 = 3;
const QUICK_ACCESS: i32 = 4;
const SUGGESTION: i32 = 5;
const MIX_BAND: i32 = 6;
/// The sort button at the right of a list page's actions.
const SORT: i32 = 7;
/// The player's sleep timer button.
const SLEEP: i32 = 8;
/// A row on Listening stats.
const LISTENING: i32 = 9;
/// A card under the profile's Played lately.
const PLAYED: i32 = 10;
/// A song in Tonearm Lab's lists.
const LAB: i32 = 11;
/// A shortcut at Home's top.
const HOME_TILE: i32 = 12;

/// The menu as it is filled: big buttons, lines, and the lists some lines
/// open. Every entry holds the place of its action.
struct Lines<'a> {
    icons: Icons<'a>,
    buttons: Vec<MenuEntry>,
    entries: Vec<MenuEntry>,
    lists: Vec<MenuList>,
    actions: Vec<Action>,
}

impl<'a> Lines<'a> {
    fn new(icons: Icons<'a>) -> Self {
        Lines { icons, buttons: Vec::new(), entries: Vec::new(), lists: Vec::new(), actions: Vec::new() }
    }

    fn entry(&mut self, label: impl Into<slint::SharedString>, icon: slint::SharedString, action: Action) -> MenuEntry {
        self.actions.push(action);
        MenuEntry { label: label.into(), icon, action: self.actions.len() as i32 - 1, ..MenuEntry::default() }
    }

    fn glyph(&mut self, label: impl Into<slint::SharedString>, icon: slint::SharedString, action: Action) {
        let entry = self.entry(label, icon, action);
        self.entries.push(entry);
    }

    fn button(&mut self, label: &str, icon: slint::SharedString, action: Action) {
        let entry = self.entry(label, icon, action);
        self.buttons.push(entry);
    }

    /// A line that opens `list` beside the menu, at `at` among the lines.
    fn opener(&mut self, at: usize, label: &str, icon: slint::SharedString, list: Vec<MenuEntry>) {
        self.lists.push(MenuList { lines: ModelRc::new(VecModel::from(list)) });
        let entry = self.entry(label, icon, Action::Inert);
        self.entries.insert(at, MenuEntry { opens: self.lists.len() as i32, ..entry });
    }

    /// A group's name over the lines after it.
    fn heading(&mut self, label: &str) {
        let entry = self.entry(label, "".into(), Action::Inert);
        self.entries.push(MenuEntry { heading: true, ..entry });
    }

    /// One of a group of choices: `chosen` the one in force, `greyed` one
    /// not open now, which does nothing.
    fn choice(&mut self, label: &str, icon: slint::SharedString, chosen: bool, greyed: bool, action: Action) {
        let entry = self.entry(label, icon, if greyed { Action::Inert } else { action });
        self.entries.push(MenuEntry { chosen, greyed, ..entry });
    }

    /// Hands the menu to the window.
    fn show(self, app: &App) {
        let Lines { buttons, entries, lists, actions, .. } = self;
        *app.menu.borrow_mut() = actions;
        app.ui.set_menu_buttons(ModelRc::new(VecModel::from(buttons)));
        app.ui.set_menu_lists(ModelRc::new(VecModel::from(lists)));
        app.ui.set_menu_entries(ModelRc::new(VecModel::from(entries)));
    }

    /// The window's glyph for one of the core's line icons.
    fn icon(&self, icon: core_menu::Icon) -> slint::SharedString {
        use core_menu::Icon as I;
        let icons = &self.icons;
        match icon {
            I::Play => icons.get_play(),
            I::Shuffle => icons.get_shuffle(),
            I::PlayNext => icons.get_play_next(),
            I::AddQueue => icons.get_add_queue(),
            I::Artist => icons.get_artist(),
            I::Album => icons.get_album(),
            I::Radio => icons.get_radio(),
            I::Download => icons.get_download(),
            I::Trash => icons.get_trash(),
            I::Heart => icons.get_heart(),
            I::Open => icons.get_open(),
            I::Library => icons.get_library(),
            I::Report => icons.get_warning_circle(),
            I::Share => icons.get_share(),
            I::Vocals => icons.get_lyrics(),
            I::AddPlaylist => icons.get_add_circle(),
            I::Check => icons.get_check_circle(),
            I::Pin => icons.get_pin(),
            I::Edit => icons.get_edit(),
            I::Order => icons.get_list_numbers(),
            I::Swap => icons.get_swap(),
            I::Speaker => icons.get_speaker_high(),
            I::More => icons.get_dots(),
        }
    }
}

impl App {
    /// What a row or card stands for, by where it is (`source`) and its id
    /// there. None for one that is not an item, as a folder or a typed search.
    pub(crate) fn item_at(&self, source: i32, id: usize) -> Option<Item> {
        match source {
            PAGE_ITEM => self.page.borrow().items.get(id).cloned(),
            QUEUE_ITEM => self.player.borrow().queue.items().get(id).cloned(),
            PLAYING => self.player.borrow().queue.current().cloned(),
            QUICK_ACCESS => match self.pinned_row(id)? {
                crate::Shown::Pin(index) => self.quick_access.borrow().items().get(index).cloned(),
                crate::Shown::Folder(_) => None,
            },
            SUGGESTION => match self.suggest.borrow().picks.get(id)? {
                crate::Pick::Item(item) => Some(item.clone()),
                _ => None,
            },
            LISTENING => self.listening_item(id),
            PLAYED => self.profile.borrow().played.get(id).cloned(),
            LAB => self.lab_item(id),
            HOME_TILE => self.home_tile(id),
            _ => None,
        }
    }

    /// Fills the menu for what was right clicked. Leaves it empty when the
    /// item offers nothing, and the window then shows no menu.
    pub fn item_menu(self: &Rc<Self>, source: i32, id: i32) {
        let menu = next_menu();
        self.fill_menu(source, id);
        let item = match source {
            PAGE | SORT | SLEEP | MIX_BAND => None,
            _ => self.item_at(source, id.max(0) as usize),
        };
        if let Some(song) = item.as_ref().filter(|i| i.video_id.is_some() && tonearm_core::song_version::known_album(i).is_none()) {
            self.look_up_album(menu, (source, id), song.clone());
        }
        if let Some((item, browse_id)) = item.and_then(|item| Some((item.clone(), item.browse_id.clone()?))) {
            if self.menu_looks(&item, &browse_id) {
                self.look_up(menu, (source, id), item, browse_id);
            }
        }
    }

    /// Whether the item's page has something to say that the list it is in
    /// didn't: if it is the user's own, saved or followed.
    fn menu_looks(&self, item: &Item, browse_id: &str) -> bool {
        if item.video_id.is_some() || !self.client.signed_in() {
            return false;
        }
        match item.kind {
            Kind::Artist => !self.on_library_page(),
            _ => is_collection(item) && !self.is_own(item) && (item.library.is_none() || browse_id.starts_with("VL")),
        }
    }

    /// Asks the item's page, and fills the menu again if it is still open.
    fn look_up(self: &Rc<Self>, menu: u64, place: (i32, i32), item: Item, browse_id: String) {
        let client = self.client.clone();
        self.api.run(move || {
            let Some(header) = client.browse(&browse_id, item.params.as_deref()).ok().and_then(|page| page.header) else { return };
            on_ui(move |app| {
                if header.editable && header.playlist_id.is_some() {
                    remember_own(&browse_id);
                }
                let same = app.item_at(place.0, place.1.max(0) as usize).is_some_and(|now| now.browse_id.as_deref() == Some(&browse_id));
                if MENU.get() != menu || !app.ui.get_context_open() || !same {
                    return;
                }
                let library = header.playlist_id.clone().zip(header.liked);
                LOOKED.set(Some((browse_id, Looked { library, followed: header.subscribed == Some(true) })));
                app.fill_menu(place.0, place.1);
            });
        });
    }

    /// Finds the album a song came without, as search's do, and fills the menu
    /// again with its name if it is still open.
    fn look_up_album(self: &Rc<Self>, menu: u64, place: (i32, i32), song: Item) {
        if tonearm_core::innertube::kind_label(&song) == "Episode" {
            return;
        }
        let client = self.client.clone();
        self.api.run(move || {
            tonearm_core::song_version::album_of(&client, &song);
            on_ui(move |app| {
                let same = app.item_at(place.0, place.1.max(0) as usize).is_some_and(|now| now.video_id == song.video_id);
                if MENU.get() == menu && app.ui.get_context_open() && same {
                    ALBUM_LOOKED.set(menu);
                    app.fill_menu(place.0, place.1);
                }
            });
        });
    }

    fn fill_menu(self: &Rc<Self>, source: i32, id: i32) {
        let mut lines = Lines::new(self.ui.global::<Icons>());
        let id = id.max(0) as usize;
        match source {
            PAGE_ITEM => {
                if let Some(item) = self.item_at(source, id) {
                    let card = matches!(self.page.borrow().places.get(id), Some(crate::Place::Card(..)));
                    self.item_lines(&mut lines, &item, false, None, card);
                    // A song on the user's own playlist can come out of it.
                    let own = self
                        .page
                        .borrow()
                        .header
                        .as_ref()
                        .filter(|h| h.editable)
                        .and_then(|h| h.playlist_id.clone());
                    if let Some(playlist) = own.filter(|_| item.set_video_id.is_some()) {
                        // First, as Remove from queue is in the queue.
                        let trash = lines.icons.get_trash();
                        let entry = lines.entry("Remove from playlist", trash, Action::OutOfPlaylist(playlist, item));
                        lines.entries.insert(0, entry);
                    }
                }
            }
            QUEUE_ITEM | PLAYING => {
                let playing = source == PLAYING || id == self.player.borrow().queue.index();
                if let Some(item) = self.item_at(source, id) {
                    self.item_lines(&mut lines, &item, playing, (source == QUEUE_ITEM).then_some(id), false);
                }
            }
            PAGE => self.page_lines(&mut lines),
            // An entry in the side menu's Quick access: the same lines as
            // its card, ending with Unpin.
            QUICK_ACCESS => {
                if let Some(item) = self.item_at(source, id) {
                    self.item_lines(&mut lines, &item, false, None, true);
                } else if let Some(crate::Shown::Folder(name)) = self.pinned_row(id) {
                    // A folder: Rename and Delete only.
                    let (edit, trash) = (lines.icons.get_edit(), lines.icons.get_trash());
                    lines.glyph("Rename folder", edit, Action::RenamePinFolder(name.clone()));
                    lines.glyph("Delete folder", trash, Action::RemovePinFolder(name));
                }
            }
            // The seek bar's band over the mix into the next song.
            MIX_BAND => {
                let edit = lines.icons.get_edit();
                lines.glyph("Edit transition", edit, Action::EditNextMix);
                if self.can_skip_mix() {
                    let close = lines.icons.get_close();
                    lines.glyph("Bypass mix", close, Action::SkipNextMix);
                }
            }
            // Typed and recent searches are only text, and offer nothing.
            SUGGESTION | LISTENING | PLAYED | HOME_TILE => {
                if let Some(item) = self.item_at(source, id) {
                    self.item_lines(&mut lines, &item, false, None, matches!(source, PLAYED | HOME_TILE));
                }
            }
            SORT => self.sort_lines(&mut lines),
            SLEEP => self.sleep_lines(&mut lines),
            _ => {}
        }
        lines.show(self);
    }

    /// The menu both apps offer, from the core, then the desktop's own
    /// lines. `queued` is the item's place in the queue, when opened there;
    /// `play_beside`, it shows a play button of its own under the mouse.
    fn item_lines(self: &Rc<Self>, lines: &mut Lines, item: &Item, playing: bool, queued: Option<usize>, play_beside: bool) {
        let mut item = item.clone();
        let mut followed = self.on_library_page();
        LOOKED.with_borrow(|looked| {
            if let Some((_, said)) = looked.as_ref().filter(|(id, _)| item.browse_id.as_ref() == Some(id)) {
                item.library = said.library.clone().or(item.library.take());
                followed = said.followed;
            }
        });
        let item = &item;
        let page = self.page_in_sight();
        let context = core_menu::Context {
            page: page.as_deref(),
            signed_in: self.client.signed_in(),
            playing,
            liked: playing && self.player.borrow().liked,
            followed,
            downloads: true,
            mix: playing && self.share_pair().is_some(),
            last_mix: playing && tonearm_core::mix_report::last().is_some(),
            enhances: self.can_enhance(item),
            party_now: self.party_guest_picks_now(),
            // For a Party guest only their own.
            queued: queued.is_some_and(|at| !playing && (!self.party_guest() || self.party_own_song(at))),
            swap: queued.is_some_and(|at| self.party_can_swap(at)),
            pinned: self.quick_access.borrow().contains(item),
            own: self.is_own(item),
            album_looked: ALBUM_LOOKED.get() == MENU.get(),
            play_beside,
            ..core_menu::Context::default()
        };
        self.core_lines(lines, item, &context, queued);
        // Anything else with a page: a Spotify playlist can be copied.
        let other = item.video_id.is_none() && item.kind != Kind::Artist && !is_collection(item);
        if let Some(id) = item.browse_id.as_ref().filter(|_| other) {
            self.copy_line(lines, id, &item.title);
        }
        if let Some(id) = &item.browse_id {
            self.sync_lines(lines, id, &item.title);
        }
    }

    /// The core's arrangement of the item's menu, with what each line does here.
    fn core_lines(self: &Rc<Self>, lines: &mut Lines, item: &Item, context: &core_menu::Context, queued: Option<usize>) {
        let mut menu = core_menu::menu(item, context);
        menu.like_in_lines();
        for line in menu.buttons {
            let entry = self.core_entry(lines, &line, item, context, queued);
            lines.buttons.push(MenuEntry { label: line.short.into(), greyed: line.action == core_menu::Action::Finding, ..entry });
        }
        let mut group = None;
        for line in menu.lines {
            let divided = group.replace(line.group()).is_some_and(|before| before != line.group());
            let list = match line.action {
                core_menu::Action::Artists => &menu.artists,
                core_menu::Action::More => &menu.more,
                _ => {
                    let entry = self.core_entry(lines, &line, item, context, queued);
                    lines.entries.push(MenuEntry { divided, ..entry });
                    continue;
                }
            };
            let list = list.iter().map(|line| self.core_entry(lines, line, item, context, queued)).collect();
            let icon = lines.icon(line.icon);
            lines.opener(lines.entries.len(), &line.label, icon, list);
            if let Some(entry) = lines.entries.last_mut() {
                (entry.detail, entry.divided) = (line.detail.into(), divided);
            }
        }
    }

    fn core_entry(&self, lines: &mut Lines, line: &core_menu::Line, item: &Item, context: &core_menu::Context, queued: Option<usize>) -> MenuEntry {
        use core_menu::Action as A;
        let page = context.on_page;
        let action = match line.action.clone() {
            A::PlayNext => Action::PlayNext(item.clone()),
            A::AddToQueue => Action::AddToQueue(item.clone()),
            A::PlayForAll => Action::PlayForAll(item.clone()),
            A::RemoveFromQueue => Action::OutOfQueue(queued.unwrap_or_default(), item.clone()),
            A::SwapSong => Action::SwapInParty(queued.unwrap_or_default()),
            A::Browse(id) => Action::Browse(id),
            A::FindAlbum => Action::FindAlbum(item.clone()),
            A::SongRadio => Action::Radio(item.clone()),
            A::ArtistRadio(id) => Action::Artist(id.clone(), false, PlayingFrom::artist(item, &id, false)),
            A::ArtistShuffle(id) => Action::Artist(id.clone(), true, PlayingFrom::artist(item, &id, true)),
            A::Download | A::RemoveDownload => Action::ToggleDownload(item.clone()),
            A::SaveToFile => Action::SaveToFile(item.clone()),
            A::Enhance => Action::Enhance(item.clone()),
            A::Like => Action::Like(item.clone()),
            A::LikePlaying => Action::LikePlaying,
            A::ShareTransition => Action::ShareTransition,
            A::ReportMix => Action::ReportMix,
            A::Share(link) => Action::Share(link),
            A::AddToPlaylist => Action::AddToPlaylist(item.clone()),
            // On its own page the songs are here already, and so are the
            // buttons that show whether it is saved or followed.
            A::Play if page => Action::PlayPage(false),
            A::Shuffle if page => Action::PlayPage(true),
            A::Follow { .. } if page => Action::Hero(3),
            A::Library { .. } if page => Action::Hero(4),
            A::EditPlaylist if page => Action::EditPlaylist,
            A::Play => Action::Collection(item.clone(), Then::Play),
            A::Shuffle => Action::Collection(item.clone(), Then::Shuffle),
            A::DownloadAll => Action::DownloadAll(item.clone()),
            A::RemoveDownloads(id) => Action::RemoveDownloads(id, item.title.clone()),
            A::Library { playlist, save } => Action::Library(playlist, save, item.title.clone()),
            A::Follow { channel, follow } => Action::Follow(channel, follow, item.title.clone()),
            A::EditPlaylist => Action::EditPlaylistOf(item.browse_id.clone().unwrap_or_default()),
            A::EditOrder => Action::EditOrder,
            A::TogglePin => Action::Pin(item.clone()),
            A::MovePin => Action::PinPlaces(item.clone()),
            // The two that open a list, the one still being found out, and
            // the phone's own.
            A::Artists | A::More | A::Finding | A::SoundSync => Action::Inert,
        };
        let icon = lines.icon(line.icon);
        MenuEntry { on: line.on, finding: line.finding, detail: line.detail.as_str().into(), ..lines.entry(line.label.as_str(), icon, action) }
    }

    /// Sync's lines for a playlist: "Sync to …" to pair it, or, once it is
    /// paired, a list of syncing now, reviewing held removals, the songs one
    /// side cannot have, undoing and stopping. They come after Shuffle.
    fn sync_lines(&self, lines: &mut Lines, id: &str, title: &str) {
        let spotify = crate::spotify::is_playlist(id);
        let youtube = id.starts_with("VL") && !id.starts_with(crate::spotify::PREFIX);
        if !(spotify || youtube) || !self.client.signed_in() || self.settings.borrow().spotify_cookie.is_empty() {
            return;
        }
        let (repeat, trash) = (lines.icons.get_repeat(), lines.icons.get_trash());
        let other = if spotify { "YouTube Music" } else { "Spotify" };
        let at = lines.entries.iter().position(|entry| entry.label == "Shuffle").map_or(lines.entries.len(), |at| at + 1);
        let Some(pair) = crate::syncing::pair_of(id) else {
            let entry = lines.entry(format!("Sync to {other}"), repeat, Action::StartSync(id.to_string(), title.to_string()));
            lines.entries.insert(at, entry);
            return;
        };
        let mut list = Vec::new();
        // The way the pair was made: to the copy from the playlist it was
        // made from. Songs still go both ways.
        let origin = pair.from_spotify == spotify;
        let label = if origin { format!("Sync to {other} now") } else { format!("Sync from {other} now") };
        let key = pair.spotify.clone();
        list.push(lines.entry(label, repeat.clone(), Action::SyncNow(key.clone())));
        if pair.held_count() > 0 {
            let label = format!("Review {} held removals", pair.held_count());
            let icon = lines.icons.get_queue();
            list.push(lines.entry(label, icon, Action::Browse(format!("{}{key}", crate::syncing::REVIEW))));
        }
        let missing = pair.not_on_youtube.len() + pair.not_on_spotify.len();
        if missing > 0 {
            let label = format!("Songs not synced ({missing})");
            let icon = lines.icons.get_queue();
            list.push(lines.entry(label, icon, Action::Browse(format!("{}{key}", crate::syncing::MISSING))));
        }
        if !pair.log.is_empty() {
            let icon = lines.icons.get_undo();
            list.push(lines.entry("Undo last sync", icon, Action::UndoSync(key.clone())));
        }
        list.push(lines.entry("Stop syncing", trash, Action::StopSync(key, pair.name.clone())));
        lines.opener(at, &format!("Sync with {other}"), repeat, list);
    }

    /// "Copy to YouTube Music" for a Spotify playlist, or "Update YouTube
    /// Music copy" once it has been copied, which adds what it lacks. A
    /// playlist that syncs has no need of either.
    fn copy_line(&self, lines: &mut Lines, id: &str, title: &str) {
        if !crate::spotify::is_playlist(id) || !self.client.signed_in() || crate::syncing::pair_of(id).is_some() {
            return;
        }
        let label = if crate::spotify::copy_of(id).is_some() {
            "Update YouTube Music copy"
        } else {
            "Copy to YouTube Music"
        };
        let icon = lines.icons.get_library();
        lines.glyph(label, icon, Action::CopyToYouTube(id.to_string(), title.to_string()));
    }

    /// "Pin to Quick access", or "Move in Quick access" when it is
    /// pinned, for the open page. Quick access is the side menu's list of shortcuts.
    fn pin_line(&self, lines: &mut Lines, item: &Item) {
        if !quick_access::can_pin(item) {
            return;
        }
        let label = if self.quick_access.borrow().contains(item) {
            "Move in Quick access"
        } else {
            "Pin to Quick access"
        };
        let pin = lines.icons.get_pin();
        lines.glyph(label, pin, Action::PinPlaces(item.clone()));
    }

    /// The menu turned into where a pin can go, as Add to playlist turns
    /// it into the playlists: Quick access, each folder, a new folder, and
    /// Unpin when pinned. A tick marks where it is now.
    fn pin_places(self: &Rc<Self>, item: Item) {
        let (pinned, here, folders) = {
            let pins = self.quick_access.borrow();
            (pins.contains(&item), pins.folder_of(&item).map(str::to_string), pins.folder_names())
        };
        next_menu();
        let mut lines = Lines::new(self.ui.global::<Icons>());
        let (pin, library, check) = (lines.icons.get_pin(), lines.icons.get_library(), lines.icons.get_check_circle());
        let top = if pinned && here.is_none() { check.clone() } else { pin };
        lines.glyph("Quick access (no folder)", top, Action::PinTo(item.clone(), None));
        for folder in folders {
            let icon = if here.as_deref() == Some(folder.as_str()) { check.clone() } else { library.clone() };
            lines.glyph(folder.clone(), icon, Action::PinTo(item.clone(), Some(folder)));
        }
        let edit = lines.icons.get_edit();
        lines.glyph("New folder…", edit, Action::NewPinFolder(item.clone()));
        if pinned {
            let trash = lines.icons.get_trash();
            lines.glyph("Unpin", trash, Action::Pin(item));
        }
        lines.show(self);
        self.ui.invoke_reopen_menu();
    }

    /// The album, artist or playlist the open page is, as a pin.
    fn page_pin(&self, header: &Header) -> Option<Item> {
        match self.history.borrow().last() {
            Some(crate::Route::Browse { id, params }) => {
                quick_access::from_page(header, id, params.as_deref())
            }
            _ => None,
        }
    }

    /// The album or playlist the page is of, to download whole. None for
    /// any other page.
    pub(crate) fn page_as_list(&self) -> Option<Item> {
        let item = self.page_pin(self.page.borrow().header.as_ref()?)?;
        lists::can_keep(&item).then_some(item)
    }

    /// Whether the page's own menu has anything in it, so its dots show.
    pub(crate) fn page_has_menu(self: &Rc<Self>) -> bool {
        let mut lines = Lines::new(self.ui.global::<Icons>());
        self.page_lines(&mut lines);
        !lines.buttons.is_empty() || !lines.entries.is_empty()
    }

    /// The menu of the page itself, from its hero, whose buttons it leaves
    /// out.
    fn page_lines(self: &Rc<Self>, lines: &mut Lines) {
        let header = self.page.borrow().header.clone();
        let Some(header) = header else { return };
        // The removals sync held back: make them, or keep the songs.
        let open = self.page_key();
        if let Some(key) = open.strip_prefix(crate::syncing::REVIEW) {
            let (trash, heart) = (lines.icons.get_trash(), lines.icons.get_heart());
            lines.glyph("Remove these songs", trash, Action::RemoveHeld(key.to_string()));
            lines.glyph("Keep these songs", heart, Action::KeepHeld(key.to_string()));
            return;
        }
        let songs = self.page_songs();
        let item = self.page_pin(&header);
        // An artist, album or playlist has the menu it has anywhere else.
        if let Some(mut item) = item.clone().filter(|item| item.kind == Kind::Artist || is_collection(item)) {
            item.library = header.playlist_id.clone().zip(header.liked);
            item.artists = header.byline_browse_id.clone().map(|id| (header.byline.clone(), Some(id))).into_iter().collect();
            let hero = self.ui.get_header();
            let fit = self.ui.get_hero_fit();
            let context = core_menu::Context {
                play_beside: hero.can_play,
                shuffle_beside: hero.can_shuffle && fit >= 1,
                download_beside: hero.download.step != 0 && fit >= 5,
                save_beside: hero.can_like && fit >= 4,
                follow_beside: hero.can_follow && fit >= 3,
                signed_in: self.client.signed_in(),
                followed: header.subscribed == Some(true),
                downloads: true,
                pinned: self.quick_access.borrow().contains(&item),
                own: header.editable && header.playlist_id.is_some(),
                on_page: songs.len() > 1 || !header.editable,
                ..core_menu::Context::default()
            };
            self.core_lines(lines, &item, &context, None);
            self.mix_line(lines);
            self.sync_lines(lines, &open, &header.title);
            return;
        }
        let icons = &lines.icons;
        let (share, artist) = (icons.get_share(), icons.get_artist());
        if let Some(link) = core_menu::playlist_link(&open) {
            lines.button("Share", share, Action::Share(link));
        }
        self.folded_lines(lines);
        if let Some(id) = header.byline_browse_id.clone() {
            lines.glyph("Go to artist", artist, Action::Browse(id));
        }
        self.copy_line(lines, &open, &header.title);
        self.sync_lines(lines, &open, &header.title);
        if let Some(item) = item {
            self.pin_line(lines, &item);
        }
    }

    /// The list's sorts, then its views. Each sort has an icon of what it
    /// sorts by; the order that mixes best has the Mix mark.
    fn sort_lines(&self, lines: &mut Lines) {
        let (column, _) = self.page.borrow().sort;
        let locked = self.sort_locked();
        let album = self.on_album();
        lines.heading("Sort by");
        for (sort, _) in tonearm_core::song_sort::sorts(self.ui.get_header().people, self.ui.get_list_plays(), true) {
            let name = tonearm_core::song_sort::name(sort, album);
            let icon = match sort {
                tonearm_core::song_sort::MIX => lines.icons.get_mix(),
                1 => lines.icons.get_text(),
                6 => lines.icons.get_artist(),
                2 => lines.icons.get_album(),
                5 => lines.icons.get_clock(),
                tonearm_core::song_sort::PLAYS => lines.icons.get_chart(),
                tonearm_core::song_sort::BPM => lines.icons.get_metronome(),
                tonearm_core::song_sort::KEY => lines.icons.get_piano_keys(),
                tonearm_core::song_sort::ADDED_BY => lines.icons.get_users(),
                _ => lines.icons.get_list_numbers(),
            };
            lines.choice(name, icon, sort == column, locked && sort != column, Action::Sort(sort));
        }
        lines.heading("View as");
        let compact = tonearm_core::settings::list_compact();
        let (list, rows) = (lines.icons.get_view_list(), lines.icons.get_list());
        lines.choice("List", list, !compact, false, Action::View(false));
        lines.choice("Compact", rows, compact, false, Action::View(true));
    }

    /// The sleep timer's choices, the one running marked, under the time
    /// it has left.
    fn sleep_lines(&self, lines: &mut Lines) {
        let timer = self.sleep.get();
        // "End of song" says itself in its own line.
        if timer.stops_at().is_some() {
            lines.heading(&format!("Sleep timer • {}", timer.text(std::time::Instant::now())));
        } else {
            lines.heading("Sleep timer");
        }
        for (choice, name) in timer.lines(self.party_guest()) {
            lines.choice(name, "".into(), choice == timer.choice(), false, Action::Sleep(choice));
        }
    }

    /// The hero's Mix button when its row had no room for it, after Shuffle.
    fn mix_line(&self, lines: &mut Lines) {
        let data = self.ui.get_header();
        if self.ui.get_hero_fit() < 2 && data.can_mix {
            let mix = lines.icons.get_mix();
            let entry = lines.entry(if data.mixing { "Turn off mix" } else { "Mix" }, mix, Action::Hero(2));
            let at = lines.entries.iter().position(|entry| entry.label == "Shuffle").map_or(0, |at| at + 1);
            lines.entries.insert(at, entry);
        }
    }

    /// The hero's buttons that its row had no room for, which the dots
    /// menu offers instead, in the row's order.
    fn folded_lines(&self, lines: &mut Lines) {
        let data = self.ui.get_header();
        let fit = self.ui.get_hero_fit();
        let icons = &lines.icons;
        let (shuffle, heart, download, artist) = (icons.get_shuffle(), icons.get_heart(), icons.get_download(), icons.get_artist());
        let mix = icons.get_mix();
        if fit < 1 && data.can_shuffle {
            lines.glyph("Shuffle play", shuffle, Action::Hero(1));
        }
        if fit < 2 && data.can_mix {
            lines.glyph(if data.mixing { "Turn off mix" } else { "Mix" }, mix, Action::Hero(2));
        }
        if fit < 3 && data.can_follow {
            lines.glyph(if data.followed { "Unfollow" } else { "Follow" }, artist, Action::Hero(3));
        }
        if fit < 4 && data.can_like {
            lines.glyph(if data.liked { "Remove from library" } else { "Save to library" }, heart, Action::Hero(4));
        }
        if fit < 5 && data.download.step != 0 && data.download.step != 3 {
            lines.glyph("Download all", download, Action::Hero(5));
        }
    }

    /// The library or one of its lists, where everything shown is saved.
    /// Whether a playlist in a list is the user's own: its page said so
    /// before, or its subtitle names them ("Playlist • Eli Zac • 5 tracks").
    fn is_own(&self, item: &Item) -> bool {
        let Some(id) = item.browse_id.as_deref().filter(|id| id.starts_with("VL")) else { return false };
        if !self.client.signed_in() || matches!(id, "VLLM" | "VLSE") {
            return false;
        }
        if OWN.with(|own| own.borrow().contains(id)) {
            return true;
        }
        let name = self.ui.get_account_name();
        !name.is_empty() && tonearm_core::item_line::said(item).any(|part| part == name.as_str())
    }

    /// The id of the page shown, unless something lies over it.
    fn page_in_sight(&self) -> Option<String> {
        if self.ui.get_np_expanded() || crate::covers_page(self.ui.get_nav()) {
            return None;
        }
        match self.history.borrow().last() {
            Some(crate::Route::Browse { id, .. }) => Some(id.clone()),
            _ => None,
        }
    }

    pub(crate) fn on_library_page(&self) -> bool {
        match self.history.borrow().last() {
            Some(crate::Route::Library) => true,
            Some(crate::Route::Browse { id, .. }) => core_menu::is_library_page(id),
            _ => false,
        }
    }

    /// Opens the page shown now again, so it shows what just changed.
    pub(crate) fn reload_page(self: &Rc<Self>) {
        // Something in it changed: it and Library are asked for afresh.
        crate::forget_library_page();
        self.forget_open_page();
        let current = self.history.borrow().last().cloned();
        if let Some(route) = current {
            self.open(route, false);
        }
    }

    pub fn menu_picked(self: &Rc<Self>, index: usize) {
        let action = self.menu.borrow().get(index).cloned();
        let Some(action) = action else { return };
        self.run_action(action);
    }

    /// Does what a menu line says; also a toast's Undo, with the line that
    /// puts things back.
    pub(crate) fn run_action(self: &Rc<Self>, action: Action) {
        match action {
            Action::PlayNext(item) => self.play_next(item),
            Action::AddToQueue(item) => self.add_to_queue(item),
            Action::PlayForAll(item) => self.party_play_now(&item),
            Action::Browse(id) => self.open_browse(&id),
            Action::Radio(item) => {
                let mut song = item;
                song.playlist_id = None;
                self.open_item(song);
            }
            Action::ToggleDownload(item) => self.toggle_download(item),
            Action::DownloadAll(item) => {
                self.toast(format!("Getting the songs of {}", item.title));
                self.download_list(item);
            }
            Action::RemoveDownloads(id, title) => self.remove_download_list(id, title),
            Action::SaveToFile(item) => self.save_to_file(item),
            Action::Enhance(item) => self.enhance_picked(item),
            Action::Like(item) => {
                if let Some(video_id) = item.video_id.clone() {
                    let client = self.client.clone();
                    self.api.run(move || {
                        let result = client.rate(&video_id, true);
                        on_ui(move |app| match result {
                            Ok(()) => {
                                app.lastfm_love_song(&item, true);
                                app.toast_icon(crate::ToastIcon::Liked, format!("Liked {}", item.title));
                                app.sync_soon(crate::syncing::LIKED_MUSIC);
                            }
                            Err(message) => app.toast_problem(message),
                        });
                    });
                }
            }
            Action::LikePlaying => self.toggle_like(),
            Action::ShareTransition => self.share_playing_transition(),
            Action::ReportMix => self.open_mix_report(),
            Action::Share(link) => {
                if crate::party::copy_text(&link) {
                    self.toast("Link copied");
                } else {
                    self.toast(link);
                }
            }
            Action::EditNextMix => self.edit_next_mix(),
            Action::SkipNextMix => self.skip_next_mix(),
            Action::Collection(item, then) => self.collection(item, then),
            Action::Artist(id, shuffle, from) => self.artist_mix(id, shuffle, from),
            Action::PlayPage(shuffle) => self.play_page(shuffle),
            // Every Add to playlist opens the one picker.
            Action::AddToPlaylist(item) => {
                self.ui.set_save_anchored(false);
                self.save_to_open(item);
            }
            Action::OutOfQueue(at, item) => self.take_out_of_queue(at, item),
            Action::SwapInParty(at) => self.party_swap_open(at),
            Action::OutOfPlaylist(playlist, item) => {
                // A Spotify song's place is enough; it may not be matched yet.
                let Some(set) = item.set_video_id.clone() else { return };
                let video_id = item.video_id.clone().unwrap_or_default();
                let client = self.client.clone();
                self.api.run(move || {
                    let result = client.remove_from_playlist(&playlist, &video_id, &set);
                    on_ui(move |app| match result {
                        Ok(()) => {
                            app.toast_icon(crate::ToastIcon::Removed, format!("Removed {} from the playlist", item.title));
                            app.reload_page();
                            app.sync_soon(&playlist);
                        }
                        Err(message) => app.toast_problem(message),
                    });
                });
            }
            Action::Library(playlist, save, title) => {
                let client = self.client.clone();
                self.api.run(move || {
                    let result = client.rate_playlist(&playlist, save);
                    on_ui(move |app| match result {
                        Ok(()) => {
                            if save {
                                app.toast_icon(crate::ToastIcon::Done, format!("Saved {title} to your library"));
                            } else {
                                let (playlist, title2) = (playlist.clone(), title.clone());
                                app.toast_icon_with(
                                    crate::ToastIcon::Removed,
                                    format!("Removed {title} from your library"),
                                    "Undo",
                                    move |app| app.run_action(Action::Library(playlist.clone(), true, title2.clone())),
                                );
                            }
                            crate::forget_library_page();
                            crate::page_keep::changed();
                            if app.on_library_page() {
                                app.reload_page();
                            }
                        }
                        Err(message) => app.toast_problem(message),
                    });
                });
            }
            Action::Follow(channel, follow, name) => {
                let client = self.client.clone();
                self.api.run(move || {
                    let result = client.subscribe(&channel, follow);
                    on_ui(move |app| match result {
                        Ok(()) => {
                            app.toast(if follow {
                                format!("Following {name}")
                            } else {
                                format!("Stopped following {name}")
                            });
                            crate::forget_library_page();
                            crate::page_keep::changed();
                            if !follow && app.on_library_page() {
                                app.reload_page();
                            }
                        }
                        Err(message) => app.toast_problem(message),
                    });
                });
            }
            Action::EditPlaylist => self.edit_playlist_show(),
            Action::Sort(column) => self.pick_sort(column),
            Action::View(compact) => self.set_list_view(compact),
            Action::Sleep(tonearm_core::sleep::CUSTOM) => self.ask_sleep_length(""),
            Action::Sleep(choice) => self.set_sleep(choice),
            Action::Inert => {}
            Action::EditPlaylistOf(id) => self.edit_playlist_of(id),
            Action::FindAlbum(item) => {
                // Home's cards and search rows name no album: the song's
                // up-next list does (`song_version::album_of`).
                let client = self.client.clone();
                self.api.run(move || {
                    let found = tonearm_core::song_version::album_of(&client, &item);
                    on_ui(move |app| match found {
                        Some((_, id)) => app.open_browse(&id),
                        None => app.toast_problem(format!("No album found for {}", item.title)),
                    });
                });
            }
            Action::EditOrder => self.reorder_open(),
            Action::Pin(item) => self.toggle_pin(&item),
            Action::PinPlaces(item) => self.pin_places(item),
            Action::PinTo(item, folder) => self.pin_to(&item, folder.as_deref()),
            Action::NewPinFolder(item) => self.ask(Prompt::NewFolder(item), "New folder", "Pin", "", false),
            Action::RenamePinFolder(name) => {
                self.ask(Prompt::RenameFolder(name.clone()), "Rename folder", "Rename", &name, false)
            }
            Action::RemovePinFolder(name) => self.remove_pin_folder(&name),
            Action::CopyToYouTube(id, title) => self.copy_spotify(id, title),
            Action::StartSync(id, title) => self.start_sync(id, title),
            Action::SyncNow(key) => self.sync_pair(key, false),
            Action::UndoSync(key) => self.undo_sync(key),
            Action::StopSync(key, name) => {
                crate::syncing::unpair(&key);
                self.toast(format!("Stopped syncing {name}. Both playlists stay as they are."));
                self.refresh_syncs_page();
            }
            Action::Hero(button) => match button {
                1 => self.play_page(true),
                2 => self.toggle_mix(),
                3 => self.toggle_follow(),
                4 => self.toggle_like_page(),
                _ => self.download_page(),
            },
            Action::RemoveHeld(key) => self.settle_held(key, true),
            Action::KeepHeld(key) => self.settle_held(key, false),
        }
    }

    /// New playlist, as YouTube Music asks: title, visibility, Collaborate.
    /// `item` is the song it starts with, from a song's menu.
    pub fn ask_new_playlist(self: &Rc<Self>, item: Option<Item>) {
        self.ask_new_playlist_dialog(item, false);
    }

    pub(crate) fn ask_clear_history(&self) {
        self.ask(Prompt::ClearHistory, tonearm_core::listening::CLEAR_TITLE, "Clear", "", true);
        self.ui.set_prompt_about(tonearm_core::listening::clear_about().into());
    }

    /// Asks before deleting a playlist, as Edit playlist's Delete does.
    pub(crate) fn ask_delete_playlist(&self, playlist: String, title: String) {
        let question = format!("Delete {title}?");
        self.ask(Prompt::Delete(playlist, title), &question, "Delete", "", true);
    }

    /// Asks before deleting the open page's downloads, as the phone does.
    pub(crate) fn ask_remove_downloads(&self, title: String, list: Option<String>, songs: Vec<String>) {
        let about = match (&list, songs.len()) {
            (Some(_), _) => format!("{title} will no longer be saved on this computer. Songs you downloaded by themselves stay."),
            (None, 1) => format!("1 song from {title} will be deleted from this computer."),
            (None, n) => format!("{n} songs from {title} will be deleted from this computer."),
        };
        self.ask(Prompt::RemoveDownloads { title, list, songs }, "Remove downloads?", "Remove", "", true);
        self.ui.set_prompt_about(about.into());
    }

    /// Asks before downloading what won't fit, `about` saying by how much.
    pub(crate) fn ask_download_anyway(&self, what: Download, about: &str) {
        self.ask(Prompt::DownloadAnyway(what), "Not enough space", "Download anyway", "", true);
        self.ui.set_prompt_danger(false);
        self.ui.set_prompt_about(about.into());
    }

    fn ask_sleep_length(&self, typed: &str) {
        self.ask(Prompt::SleepLength, "Custom length", "Start", typed, false);
    }

    /// Opens the name prompt for `prompt`, filled with `text`.
    fn ask(&self, prompt: Prompt, title: &str, action: &str, text: &str, confirm: bool) {
        let hint = if matches!(prompt, Prompt::SleepLength) { tonearm_core::sleep::LENGTH_HINT } else { "Name" };
        self.ui.set_prompt_hint(hint.into());
        *self.prompt.borrow_mut() = Some(prompt);
        self.ui.set_prompt_title(title.into());
        self.ui.set_prompt_action(action.into());
        self.ui.set_prompt_text(text.into());
        self.ui.set_prompt_confirm(confirm);
        self.ui.set_prompt_danger(confirm);
        self.ui.set_prompt_about("".into());
        self.ui.set_prompt_open(true);
    }

    /// The prompt was answered: `text` is the name typed, if it asked one.
    pub fn prompt_done(self: &Rc<Self>, text: String) {
        let Some(prompt) = self.prompt.borrow_mut().take() else { return };
        let client = self.client.clone();
        match prompt {
            Prompt::ClearHistory => self.clear_history(),
            Prompt::DownloadAnyway(what) => self.start_download(what, true),
            Prompt::Delete(playlist, title) => {
                self.api.run(move || {
                    let result = client.delete_playlist(&playlist);
                    on_ui(move |app| match result {
                        // The page of a deleted playlist has nothing left
                        // to show, so go back to where it was opened from.
                        Ok(()) => {
                            app.toast_icon(crate::ToastIcon::Removed, format!("Deleted {title}"));
                            app.forget_page(&playlist);
                            crate::forget_library_page();
                            app.forget_open_page();
                            if app.history.borrow().len() > 1 {
                                app.back();
                            } else {
                                app.open(crate::Route::Library, true);
                            }
                        }
                        Err(message) => app.toast_problem(message),
                    });
                });
            }
            Prompt::RemoveDownloads { title, list: Some(list), .. } => self.remove_download_list(list, title),
            Prompt::RemoveDownloads { title, songs, .. } => self.remove_downloads(songs, title),
            Prompt::NewFolder(item) => {
                if !text.trim().is_empty() {
                    self.pin_to(&item, Some(text.trim()));
                }
            }
            Prompt::RenameFolder(from) => self.rename_pin_folder(&from, &text),
            Prompt::SleepLength => {
                if !self.set_sleep_length(&text) {
                    self.toast_problem(tonearm_core::sleep::LENGTH_WRONG);
                    self.ask_sleep_length(&text);
                }
            }
        }
    }

    /// Fetches an album or playlist, then plays or shuffles it.
    pub(crate) fn collection(self: &Rc<Self>, item: Item, then: Then) {
        let from = PlayingFrom::item(&item);
        let client = self.client.clone();
        self.api.run(move || {
            let result = collection_songs(&client, &item);
            on_ui(move |app| match result {
                Ok(songs) if !songs.is_empty() => match then {
                    Then::Play => app.set_queue_from(songs, 0, from),
                    Then::Shuffle => app.set_queue_from(shuffled(songs), 0, from),
                },
                Ok(_) => {
                    app.set_starting("");
                    app.toast("There are no songs in it");
                }
                Err(message) => {
                    app.set_starting("");
                    app.toast_problem(message);
                }
            });
        });
    }

    /// Plays an artist's shuffle or radio, as their page offers it. Falls
    /// back to the top songs when the page has neither.
    fn artist_mix(self: &Rc<Self>, id: String, shuffle: bool, from: PlayingFrom) {
        let client = self.client.clone();
        self.api.run(move || {
            let result = artist_songs(&client, &id, shuffle);
            on_ui(move |app| match result {
                Ok(items) if !items.is_empty() => app.set_queue_from(items, 0, from),
                Ok(_) => app.toast("Nothing to play"),
                Err(message) => app.toast_problem(message),
            });
        });
    }

    /// Puts a song right after the one playing. A song already in the
    /// queue moves there instead of showing twice.
    pub fn play_next(self: &Rc<Self>, item: Item) {
        // The votes say what is next.
        if self.party_by_votes() {
            return self.add_to_queue(item);
        }
        if let Some((icon, told)) = self.put_next(item) {
            self.toast_told(icon, told);
        }
    }

    /// As `play_next`, giving what to say about it instead of saying it:
    /// nothing is said here when another device asked, as it says so there.
    pub(crate) fn put_next(self: &Rc<Self>, item: Item) -> Option<(Option<crate::ToastIcon>, String)> {
        let video_id = item.video_id.clone()?;
        if self.party_guest_add(&item, true) || self.connect_add(&item, true) {
            return None;
        }
        if self.player.borrow().queue.items().is_empty() {
            self.set_queue(vec![item], 0);
            return None;
        }
        let title = item.title.clone();
        // First of the songs queued by hand; a copy further on moves up.
        let added = self.player.borrow_mut().queue.play_next(item, |i| crate::same_song(i, &video_id));
        match added {
            tonearm_core::queue::Added::Playing => return Some((None, "That is playing now".into())),
            // Already next (now as one queued by hand): moving it would
            // rebuild the queue for nothing.
            tonearm_core::queue::Added::AlreadyNext => return Some((None, format!("{title} already plays next"))),
            _ => {}
        }
        self.party_added(video_id, None);
        self.rebuild_queue_model();
        self.prefetch_next();
        Some((Some(crate::ToastIcon::PlayNext), format!("{title} plays next")))
    }

    fn toast_told(self: &Rc<Self>, icon: Option<crate::ToastIcon>, told: String) {
        match icon {
            Some(icon) => self.toast_icon(icon, told),
            None => self.toast(told),
        }
    }

    /// Add to queue, as on Spotify: after the songs queued by hand, ahead
    /// of the rest of the list. A song further on in the list moves up
    /// into them; one queued by hand already stays where it is.
    pub fn add_to_queue(self: &Rc<Self>, item: Item) {
        if let Some((icon, told)) = self.put_in_queue(item) {
            self.toast_told(icon, told);
        }
    }

    /// As `add_to_queue`, giving what to say about it (see `put_next`).
    pub(crate) fn put_in_queue(self: &Rc<Self>, item: Item) -> Option<(Option<crate::ToastIcon>, String)> {
        let id = item.video_id.clone()?;
        if self.party_guest_add(&item, false) || self.connect_add(&item, false) {
            return None;
        }
        if self.player.borrow().queue.items().is_empty() {
            self.set_queue(vec![item], 0);
            return None;
        }
        let title = item.title.clone();
        let refused = self.queue_by_hand(item, None, false).err();
        if let Some(told) = refused {
            if self.party_vote_again(&id, None) {
                return Some((None, tonearm_core::party_list::voted_for(&title)));
            }
            return Some((None, told.to_string()));
        }
        self.rebuild_queue_model();
        self.prefetch_next();
        Some((Some(crate::ToastIcon::Queue), format!("Added {title} to the queue")))
    }

    /// Remove from queue: the song at `at` in the queue, if it is still
    /// `item` there. While a remote, the player shows the active device's
    /// songs in its order, so the same place is asked to go there too. A
    /// Party guest takes out only their own.
    pub fn remove_from_queue(self: &Rc<Self>, at: usize, item: &Item) {
        if self.party_guest() {
            return self.party_take_out(at, item);
        }
        self.pull_from_queue(at, item);
    }

    fn pull_from_queue(self: &Rc<Self>, at: usize, item: &Item) -> Option<Taken<Item>> {
        let taken = {
            let mut player = self.player.borrow_mut();
            player.queue.items().get(at).filter(|i| i.video_id.is_some() && i.video_id == item.video_id)?;
            player.queue.pull_out(at, |a, b| a.video_id.is_some() && a.video_id == b.video_id)?
        };
        if !self.connect_remove(at) {
            self.prefetch_next();
        }
        self.rebuild_queue_model();
        Some(taken)
    }

    /// Remove from queue, with an Undo that puts the song back in its place.
    fn take_out_of_queue(self: &Rc<Self>, at: usize, item: Item) {
        let told = format!("Removed {} from the queue", item.title);
        if self.party_guest() {
            self.party_take_out(at, &item);
            return self.toast_icon_with(crate::ToastIcon::Removed, told, "Undo", move |app| {
                app.party_guest_add(&item, false);
            });
        }
        // The songs on either side, to tell a queue replaced since.
        let beside: Vec<Option<String>> = {
            let player = self.player.borrow();
            let near = [at.checked_sub(1), Some(at + 1)].into_iter().flatten();
            near.filter_map(|at| Some(player.queue.items().get(at)?.video_id.clone())).collect()
        };
        let Some(taken) = self.pull_from_queue(at, &item) else { return };
        let taken = RefCell::new(Some(taken));
        self.toast_icon_with(crate::ToastIcon::Removed, told, "Undo", move |app| {
            let Some(taken) = taken.take() else { return };
            if !app.player.borrow().queue.items().iter().any(|song| beside.contains(&song.video_id)) {
                return app.toast("The queue has changed since");
            }
            let song = taken.song.clone();
            app.player.borrow_mut().queue.put_back(taken);
            if !app.connect_put_back(song, at) {
                app.prefetch_next();
            }
            app.rebuild_queue_model();
        });
    }

    /// Builds the queue list again after songs moved. Ids are positions,
    /// so a move shifts every row after it.
    pub(crate) fn rebuild_queue_model(self: &Rc<Self>) {
        let (items, generation, index) = {
            let mut player = self.player.borrow_mut();
            player.queue_generation += 1;
            // A radio fetch for the old list would be dropped as stale and
            // never clear this, so let the next one start.
            player.extending = false;
            player.model = Rc::new(VecModel::default());
            (player.queue.items().to_vec(), player.queue_generation, player.queue.index())
        };
        let model = self.player.borrow().model.clone();
        for (i, item) in items.iter().enumerate() {
            model.push(self.queue_data(item, generation, i));
        }
        self.ui.set_queue(ModelRc::from(model));
        self.ui.set_queue_index(index as i32);
        self.sync_up_next();
        self.load_queue_tempos();
        self.save_session();
    }
}
