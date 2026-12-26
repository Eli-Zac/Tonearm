//! An item's long-press menu: the core's lines, which the desktop's right
//! click menu offers too, in what Kotlin can read.

use crate::pages::{self, Item};
use tonearm_core::menu as core;

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum MenuIcon {
    Play,
    Shuffle,
    PlayNext,
    AddQueue,
    Artist,
    Album,
    Radio,
    Download,
    Trash,
    Heart,
    Open,
    Library,
    /// Quick access's pin.
    Pin,
    /// Report last mix: a warning circle.
    Report,
    /// Share: a link.
    Link,
    /// Enhance vocals: the lyrics microphone.
    Vocals,
}

/// What a line does, to the item its menu is for unless it says.
#[derive(uniffi::Enum, Clone, PartialEq, Debug)]
pub enum MenuAction {
    PlayNext,
    AddToQueue,
    /// Plays the song at once in the Party, for everyone.
    PlayForAll,
    /// Opens a page.
    Browse { id: String },
    /// Opens the album of a song that came without one, found first
    /// (`Core::album_of`).
    FindAlbum,
    SongRadio,
    ArtistRadio { id: String },
    ArtistShuffle { id: String },
    ToggleDownload,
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
    RemoveDownloads { id: String },
    Library { playlist: String, save: bool },
    Follow { channel: String, follow: bool },
    /// Pins the album, artist or playlist to Quick access, or unpins it.
    TogglePin,
    /// Shares the mix into or out of the song playing as a link.
    ShareTransition,
    /// Opens the report sheet for the last mix heard.
    ReportMix,
    /// Opens the share sheet with this link to the playlist.
    Share { link: String },
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MenuLine {
    pub label: String,
    pub icon: MenuIcon,
    pub action: MenuAction,
}

pub fn lines(item: &Item, context: &core::Context) -> Vec<MenuLine> {
    core::lines(&pages::core_item(item), context)
        .into_iter()
        .map(|line| MenuLine {
            label: line.label,
            icon: icon(line.icon),
            action: action(line.action),
        })
        .collect()
}

fn icon(icon: core::Icon) -> MenuIcon {
    match icon {
        core::Icon::Play => MenuIcon::Play,
        core::Icon::Shuffle => MenuIcon::Shuffle,
        core::Icon::PlayNext => MenuIcon::PlayNext,
        core::Icon::AddQueue => MenuIcon::AddQueue,
        core::Icon::Artist => MenuIcon::Artist,
        core::Icon::Album => MenuIcon::Album,
        core::Icon::Radio => MenuIcon::Radio,
        core::Icon::Download => MenuIcon::Download,
        core::Icon::Trash => MenuIcon::Trash,
        core::Icon::Heart => MenuIcon::Heart,
        core::Icon::Open => MenuIcon::Open,
        core::Icon::Library => MenuIcon::Library,
        core::Icon::Report => MenuIcon::Report,
        core::Icon::Link => MenuIcon::Link,
        core::Icon::Vocals => MenuIcon::Vocals,
    }
}

fn action(action: core::Action) -> MenuAction {
    match action {
        core::Action::PlayNext => MenuAction::PlayNext,
        core::Action::AddToQueue => MenuAction::AddToQueue,
        core::Action::PlayForAll => MenuAction::PlayForAll,
        core::Action::Browse(id) => MenuAction::Browse { id },
        core::Action::FindAlbum => MenuAction::FindAlbum,
        core::Action::SongRadio => MenuAction::SongRadio,
        core::Action::ArtistRadio(id) => MenuAction::ArtistRadio { id },
        core::Action::ArtistShuffle(id) => MenuAction::ArtistShuffle { id },
        core::Action::ToggleDownload => MenuAction::ToggleDownload,
        core::Action::SaveToFile => MenuAction::SaveToFile,
        core::Action::Enhance => MenuAction::Enhance,
        core::Action::Like => MenuAction::Like,
        core::Action::LikePlaying => MenuAction::LikePlaying,
        core::Action::AddToPlaylist => MenuAction::AddToPlaylist,
        core::Action::Play => MenuAction::Play,
        core::Action::Shuffle => MenuAction::Shuffle,
        core::Action::DownloadAll => MenuAction::DownloadAll,
        core::Action::RemoveDownloads(id) => MenuAction::RemoveDownloads { id },
        core::Action::Library { playlist, save } => MenuAction::Library { playlist, save },
        core::Action::Follow { channel, follow } => MenuAction::Follow { channel, follow },
        core::Action::ShareTransition => MenuAction::ShareTransition,
        core::Action::ReportMix => MenuAction::ReportMix,
        core::Action::Share(link) => MenuAction::Share { link },
    }
}
