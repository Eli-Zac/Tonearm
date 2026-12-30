//! An item's long-press menu: the core's, which the desktop's right click
//! menu reads too, in what Kotlin can read.

use crate::pages::{self, Item};
use tonearm_core::menu as core;

/// Where the menu was opened, and what the app knows of the item there.
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct MenuPlace {
    /// The id of the page it is over; None over Now playing or the queue.
    pub page: Option<String>,
    /// The artist is followed.
    pub followed: bool,
    /// On the item's own page.
    pub on_page: bool,
    /// On a card, which has a play button of its own.
    pub on_card: bool,
    /// The playlist is the user's own.
    pub own: bool,
    /// On a song up next in the queue.
    pub queued: bool,
    /// On Now playing, with the song heard from this phone.
    pub sound_sync: bool,
    /// Its album has been asked for (`album_of`), if it came with none.
    pub album_looked: bool,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum MenuIcon {
    Play,
    Shuffle,
    PlayNext,
    AddQueue,
    AddPlaylist,
    Artist,
    Album,
    Radio,
    Download,
    Trash,
    Heart,
    Open,
    Library,
    Check,
    Pin,
    Edit,
    Order,
    Swap,
    Speaker,
    /// Report last mix: a warning circle.
    Report,
    Share,
    /// Enhance vocals: the lyrics microphone.
    Vocals,
    More,
}

/// What a line does, to the item its menu is for unless it says.
#[derive(uniffi::Enum, Clone, PartialEq, Debug)]
pub enum MenuAction {
    PlayNext,
    AddToQueue,
    /// Plays the song at once in the Party, for everyone.
    PlayForAll,
    RemoveFromQueue,
    SwapSong,
    /// Opens a page.
    Browse { id: String },
    /// Opens the album of a song that came without one, found first
    /// (`Core::album_of`).
    FindAlbum,
    /// Opens the menu's artists.
    Artists,
    /// Opens the rest of the menu.
    More,
    SongRadio,
    ArtistRadio { id: String },
    ArtistShuffle { id: String },
    Download,
    RemoveDownload,
    /// Saves the song as an audio file where the user picks.
    SaveToFile,
    /// Has the account's computer make the song's Enhanced vocals
    /// (`Core::enhance_vocals`).
    Enhance,
    Like,
    /// Likes or unlikes the song playing, as Now Playing's heart does.
    LikePlaying,
    AddToPlaylist,
    /// An album's or playlist's songs, in order or shuffled.
    Play,
    Shuffle,
    DownloadAll,
    /// Lets go of the downloaded album or playlist with this page id.
    /// `undo`: it can be put back.
    RemoveDownloads { id: String, undo: bool },
    Library { playlist: String, save: bool },
    /// Holds the place of Save or Edit until the item's page says which.
    Finding,
    Follow { channel: String, follow: bool },
    EditPlaylist,
    EditOrder,
    /// Pins the item to Quick access, or unpins it.
    TogglePin,
    /// Lists Quick access's folders, to move the pin into one.
    MovePin,
    SoundSync,
    /// Shares the mix into or out of the song playing as a link.
    ShareTransition,
    /// Opens the report sheet for the last mix heard.
    ReportMix,
    /// Opens the share sheet with this link to the item.
    Share { link: String },
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MenuLine {
    pub label: String,
    /// Under the label: the album or artist gone to. Empty for none.
    pub detail: String,
    /// `detail` holds the place of one being looked up.
    pub finding: bool,
    /// Lines of the same number stand together, a line between two groups.
    pub group: u8,
    /// The label where there is little room, as under a button's icon.
    pub short: String,
    pub icon: MenuIcon,
    pub action: MenuAction,
    /// It is so already: liked, saved, followed, pinned.
    pub on: bool,
}

/// An item's menu, as `core::Menu` arranges it.
#[derive(uniffi::Record, Clone, Debug)]
pub struct Menu {
    /// The big buttons, three at most, Share the last.
    pub buttons: Vec<MenuLine>,
    /// A song's heart.
    pub like: Option<MenuLine>,
    pub lines: Vec<MenuLine>,
    /// What Go to artist opens for a song by several.
    pub artists: Vec<MenuLine>,
    /// What More opens.
    pub more: Vec<MenuLine>,
}

pub fn menu(item: &Item, context: &core::Context) -> Menu {
    let menu = core::menu(&pages::core_item(item), context);
    let lines = |lines: Vec<core::Line>| lines.into_iter().map(line).collect();
    Menu {
        buttons: lines(menu.buttons),
        like: menu.like.map(line),
        lines: lines(menu.lines),
        artists: lines(menu.artists),
        more: lines(menu.more),
    }
}

fn line(line: core::Line) -> MenuLine {
    MenuLine { group: line.group() as u8, detail: line.detail, finding: line.finding, label: line.label, short: line.short, icon: icon(line.icon), action: action(line.action), on: line.on }
}

fn icon(icon: core::Icon) -> MenuIcon {
    use core::Icon as I;
    match icon {
        I::Play => MenuIcon::Play,
        I::Shuffle => MenuIcon::Shuffle,
        I::PlayNext => MenuIcon::PlayNext,
        I::AddQueue => MenuIcon::AddQueue,
        I::AddPlaylist => MenuIcon::AddPlaylist,
        I::Artist => MenuIcon::Artist,
        I::Album => MenuIcon::Album,
        I::Radio => MenuIcon::Radio,
        I::Download => MenuIcon::Download,
        I::Trash => MenuIcon::Trash,
        I::Heart => MenuIcon::Heart,
        I::Open => MenuIcon::Open,
        I::Library => MenuIcon::Library,
        I::Check => MenuIcon::Check,
        I::Pin => MenuIcon::Pin,
        I::Edit => MenuIcon::Edit,
        I::Order => MenuIcon::Order,
        I::Swap => MenuIcon::Swap,
        I::Speaker => MenuIcon::Speaker,
        I::Report => MenuIcon::Report,
        I::Share => MenuIcon::Share,
        I::Vocals => MenuIcon::Vocals,
        I::More => MenuIcon::More,
    }
}

fn action(action: core::Action) -> MenuAction {
    use core::Action as A;
    match action {
        A::PlayNext => MenuAction::PlayNext,
        A::AddToQueue => MenuAction::AddToQueue,
        A::PlayForAll => MenuAction::PlayForAll,
        A::RemoveFromQueue => MenuAction::RemoveFromQueue,
        A::SwapSong => MenuAction::SwapSong,
        A::Browse(id) => MenuAction::Browse { id },
        A::FindAlbum => MenuAction::FindAlbum,
        A::Artists => MenuAction::Artists,
        A::More => MenuAction::More,
        A::SongRadio => MenuAction::SongRadio,
        A::ArtistRadio(id) => MenuAction::ArtistRadio { id },
        A::ArtistShuffle(id) => MenuAction::ArtistShuffle { id },
        A::Download => MenuAction::Download,
        A::RemoveDownload => MenuAction::RemoveDownload,
        A::SaveToFile => MenuAction::SaveToFile,
        A::Enhance => MenuAction::Enhance,
        A::Like => MenuAction::Like,
        A::LikePlaying => MenuAction::LikePlaying,
        A::AddToPlaylist => MenuAction::AddToPlaylist,
        A::Play => MenuAction::Play,
        A::Shuffle => MenuAction::Shuffle,
        A::DownloadAll => MenuAction::DownloadAll,
        A::RemoveDownloads(id) => MenuAction::RemoveDownloads { undo: id != tonearm_core::offline::smart::ID, id },
        A::Library { playlist, save } => MenuAction::Library { playlist, save },
        A::Follow { channel, follow } => MenuAction::Follow { channel, follow },
        A::Finding => MenuAction::Finding,
        A::EditPlaylist => MenuAction::EditPlaylist,
        A::EditOrder => MenuAction::EditOrder,
        A::TogglePin => MenuAction::TogglePin,
        A::MovePin => MenuAction::MovePin,
        A::SoundSync => MenuAction::SoundSync,
        A::ShareTransition => MenuAction::ShareTransition,
        A::ReportMix => MenuAction::ReportMix,
        A::Share(link) => MenuAction::Share { link },
    }
}
