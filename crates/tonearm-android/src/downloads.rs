//! Songs saved on the phone, to play with no connection: the core's
//! `offline` downloads, as the desktop keeps them, in what Kotlin can read.
//!
//! The core downloads one song at a time on its own worker and says how it
//! went through `offline::listen`. Here that bumps a counter and keeps the
//! notes to show; the app polls `downloads_version` and reads the marks
//! again when it moves, as it polls `playback`.

use crate::pages::{self, Item, Page};
use crate::settings::{choices, Choices};
use crate::{Tonearm, TonearmError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tonearm_core::innertube;
use tonearm_core::offline::{self, lists, page, smart, Event, Held};

/// Bumped by every download event, so the app knows to look again.
static VERSION: AtomicU64 = AtomicU64::new(1);
/// What to tell the user, oldest first, until the app takes them.
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Where each song on a page stands, read in one go.
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct DownloadMarks {
    /// Saved on the phone.
    pub saved: Vec<String>,
    /// Being downloaded or waiting their turn, with how far (0 to 1).
    pub busy: Vec<DownloadProgress>,
    /// The page ids of the playlists and albums downloaded whole.
    pub lists: Vec<String>,
    /// What those on their way are waiting for, such as "Waiting for
    /// Wi-Fi". Empty while they come.
    pub waiting: String,
    /// How many songs of Spotify playlists are still to be found before they
    /// download.
    pub finding: u32,
    /// As `downloads_version` was when these were read.
    pub version: u64,
}

/// `tonearm_core::offline::page::PageDownload`.
#[derive(uniffi::Record, Clone, Debug)]
pub struct PageDownload {
    pub step: DownloadStep,
    pub far: f32,
    pub label: String,
    pub short: String,
    pub percent: Option<u8>,
    pub words: String,
}

#[derive(uniffi::Enum, Clone, Copy, Debug)]
pub enum DownloadStep {
    NotYet,
    Coming,
    Saved,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct DownloadProgress {
    pub video_id: String,
    pub progress: f32,
}

fn note(text: String) {
    let mut notes = NOTES.lock().unwrap();
    // Nobody reads a pile of them; the latest matter.
    if notes.len() >= 8 {
        notes.remove(0);
    }
    notes.push(text);
}

/// Hears the core's download worker. Set once, as the core starts.
pub fn listen() {
    offline::listen(|event| {
        match event {
            Event::Progress(_) | Event::Changed | Event::Finished { quiet: true, .. } => {}
            // As the desktop's toasts: one for a single song, one for a
            // whole batch once its last song is in, and every failure.
            Event::Finished { item, result, n, total, .. } => match result {
                Ok(()) if total == 1 => note(format!("Downloaded {}", item.title)),
                Ok(()) if n + 1 == total => note(format!("Downloaded {total} songs")),
                Ok(()) => {}
                Err(message) => note(format!("Couldn't download {}. {}", item.title, tonearm_core::plain::plain(&message))),
            },
        }
        VERSION.fetch_add(1, Ordering::SeqCst);
    });
}

fn changed() {
    VERSION.fetch_add(1, Ordering::SeqCst);
}

/// What asking for a download came to.
#[derive(uniffi::Record)]
pub struct DownloadStart {
    /// What to tell the user; empty when there is something to ask.
    pub told: String,
    /// It won't fit, and why: asked before starting it anyway.
    pub no_room: Option<String>,
}

fn started(start: offline::Start) -> DownloadStart {
    match start {
        offline::Start::Coming(fresh) => {
            changed();
            DownloadStart { told: offline::on_their_way(&fresh), no_room: None }
        }
        offline::Start::NoRoom(ask) => DownloadStart { told: String::new(), no_room: Some(ask) },
    }
}

#[uniffi::export]
impl Tonearm {
    /// Moves whenever a download starts, gets further, finishes or is
    /// removed. Cheap, for polling.
    pub fn downloads_version(&self) -> u64 {
        VERSION.load(Ordering::SeqCst)
    }

    /// Which songs are saved, and which are on their way and how far.
    pub fn download_marks(&self) -> DownloadMarks {
        let version = VERSION.load(Ordering::SeqCst);
        let saved = offline::downloaded_ids();
        let busy = offline::queued()
            .into_iter()
            .filter(|id| !offline::is_downloaded(id))
            .map(|id| DownloadProgress { progress: offline::progress(&id), video_id: id })
            .collect();
        let waiting = offline::held().map_or("", Held::words);
        DownloadMarks { saved, busy, lists: lists::ids(), waiting: waiting.into(), finding: lists::finding() as u32, version }
    }

    /// The download button of the page with these songs, `list` its page id.
    /// None with no songs to download.
    pub fn page_download(&self, list: Option<String>, songs: Vec<String>) -> Option<PageDownload> {
        let now = page::of(list.as_deref(), &songs)?;
        Some(PageDownload {
            step: match now.step {
                page::Step::NotYet => DownloadStep::NotYet,
                page::Step::Coming => DownloadStep::Coming,
                page::Step::Saved => DownloadStep::Saved,
            },
            far: now.far,
            label: now.label.into(),
            short: now.short.into(),
            percent: now.percent,
            words: now.words(),
        })
    }

    /// What finished or failed since last asked, to show the user.
    pub fn take_download_notes(&self) -> Vec<String> {
        std::mem::take(&mut *NOTES.lock().unwrap())
    }

    /// Downloads songs in the background, skipping any saved or on their
    /// way. Asks first when they won't fit, unless told to `anyway`.
    pub fn download(&self, items: Vec<Item>, anyway: bool) -> DownloadStart {
        started(offline::start(items.iter().map(pages::core_item).collect(), anyway))
    }

    /// Downloads an album or playlist whole, kept up to date from then on.
    /// Asks first as `download` does. Blocks on the network.
    pub fn download_collection(&self, item: Item, anyway: bool) -> Result<DownloadStart, TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        Ok(started(lists::download(&self.client, &http, &pages::core_item(&item), anyway)?))
    }

    /// Lets go of the downloaded album or playlist with this page id, and
    /// of its songs nothing else keeps. Blocks on the disk.
    pub fn remove_download_list(&self, page_id: String) -> String {
        match lists::forget(&page_id) {
            0 => "Removed from downloads".into(),
            1 => "Removed 1 song from downloads".into(),
            n => format!("Removed {n} songs from downloads"),
        }
    }

    /// Stops every download still to come.
    pub fn cancel_downloads(&self) {
        lists::cancel_all();
    }

    /// Smart downloads: off, or how many songs.
    pub fn smart_downloads_choices(&self) -> Choices {
        choices(&smart::NAMES, smart::choice())
    }

    /// The choice turning them on brings back.
    pub fn smart_downloads_last(&self) -> u32 {
        smart::last_choice() as u32
    }

    /// Blocks: turned on, the songs are picked at once.
    pub fn set_smart_downloads(&self, choice: u32) {
        smart::set_choice(&self.client, choice as usize);
    }

    pub fn downloads_wifi_only(&self) -> bool {
        offline::wifi_only()
    }

    pub fn set_downloads_wifi_only(&self, on: bool) {
        offline::set_wifi_only(on);
    }

    /// Brings the downloaded lists up to date with the app closed. Blocks on
    /// the network; what is new downloads after.
    pub fn update_downloads(&self) {
        lists::update(&self.client);
    }

    /// The name a song's menu "Save to file…" suggests: "Artist - Title.m4a".
    pub fn song_file_name(&self, item: Item) -> String {
        offline::file_name(&pages::core_item(&item))
    }

    /// Saves a song as a tagged .m4a at `path` (the app then copies it to
    /// where the user picked). Blocks, on the network when the song isn't
    /// on the phone.
    pub fn save_song_to_file(&self, item: Item, path: String) -> Result<(), TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        let resolver: &dyn tonearm_core::resolver::Resolver = self.resolver.as_ref();
        Ok(offline::save_to_file(Some(resolver), &http, &pages::core_item(&item), std::path::Path::new(&path))?)
    }

    /// Removes a song's download. Blocks on the disk.
    pub fn remove_download(&self, video_id: String) -> String {
        let title = offline::title_of(&video_id).unwrap_or_default();
        offline::remove(&[video_id]);
        changed();
        format!("Removed {title} from downloads")
    }

    /// Brings back the last downloads removed. Gives what to tell the user,
    /// if anything. Blocks on the disk.
    pub fn undo_remove_download(&self) -> String {
        let back = offline::undo::put_back();
        changed();
        if back { String::new() } else { "The files are gone already".into() }
    }

    /// The title of a song being downloaded or saved, for the download
    /// notification. Empty when unknown.
    pub fn download_title(&self, video_id: String) -> String {
        offline::title_of(&video_id)
            .or_else(|| offline::queued_title(&video_id))
            .unwrap_or_default()
    }

    /// Deletes the downloads of several songs, such as an album's, from its
    /// page header. Songs not downloaded are passed over. Blocks on the disk.
    pub fn remove_downloads(&self, video_ids: Vec<String>) -> String {
        let saved: Vec<String> = video_ids.into_iter().filter(|id| offline::is_downloaded(id)).collect();
        offline::remove(&saved);
        changed();
        match saved.len() {
            0 => "Nothing here is downloaded".into(),
            1 => "Removed 1 song from downloads".into(),
            n => format!("Removed {n} songs from downloads"),
        }
    }

    /// The Downloads page: the downloaded playlists and albums, then every
    /// saved song, newest first, read from the phone alone, so it opens with
    /// no connection.
    pub fn downloads_page(&self) -> Page {
        pages::page(&offline::downloads_page())
    }

    /// How many songs are saved, and the room they take, such as
    /// "12 songs • 96 MB".
    pub fn downloads_summary(&self) -> String {
        let count = offline::downloads().len();
        let (_, bytes) = offline::usage();
        match count {
            0 => "Songs you download play here, even offline".into(),
            1 => format!("1 song • {}", offline::size_text(bytes)),
            n => format!("{n} songs • {}", offline::size_text(bytes)),
        }
    }
}
