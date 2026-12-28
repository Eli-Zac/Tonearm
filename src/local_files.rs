//! Settings > Downloads and storage > Lossless files: the folder (Windows' own folder
//! picker), its scan and matching on a thread of their own, and what the
//! card shows (the core's `local_library`).

use crate::{on_ui, App, LocalMiss};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use tonearm_core::local_library::{self, Status};

thread_local! {
    static SHARE_TIMER: slint::Timer = slint::Timer::default();
    /// What the other devices were last told of the library.
    static SHARED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

impl App {
    /// The card as the library stands, and a scan to pick up files added
    /// since last time. At start.
    pub fn start_local_files(self: &Rc<Self>) {
        self.ui.set_local_history(local_library::counts_in_history());
        self.show_local(&local_library::status());
        if local_library::folder().is_some() {
            self.local_scan(false);
        }
        // The library on the home network, told to the account's other
        // devices, and again when it changes (more songs, a new address).
        self.share_library();
        let weak = Rc::downgrade(self);
        SHARE_TIMER.with(|timer| {
            timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(30), move || {
                if let Some(app) = weak.upgrade() {
                    app.share_library();
                }
            })
        });
    }

    /// Serves the library on the home network and tells the account's
    /// other devices where, when that changed since last told.
    pub fn share_library(self: &Rc<Self>) {
        if local_library::folder().is_some() {
            tonearm_core::library_share::serve();
        }
        let advert = tonearm_core::library_share::advert();
        let text = advert.to_string();
        if SHARED.with(|s| s.borrow().as_deref() == Some(text.as_str())) && self.connect.borrow().is_some() {
            return;
        }
        // Not connected: told once it is.
        let sent = self.connect_send_library(advert);
        SHARED.with(|s| *s.borrow_mut() = sent.then_some(text));
    }

    pub fn show_local(&self, status: &Status) {
        self.ui.set_local_folder(status.folder.as_ref().map(|p| p.display().to_string()).unwrap_or_default().into());
        self.ui.set_local_scanning(status.scanning);
        self.ui.set_local_unmatched(status.unmatched as i32);
        self.ui.set_local_status(status_text(status).into());
        self.ui.set_local_progress(status.progress());
    }

    /// Reads the folder and looks up new files, off the UI thread. `retry`
    /// looks up again the files nothing matched.
    pub fn local_scan(self: &Rc<Self>, retry: bool) {
        if local_library::scanning() {
            return;
        }
        std::thread::spawn(move || {
            // Searched signed out: a signed-in search ranks by the account's
            // taste and can leave the very song out ("Into You" by Ariana
            // Grande wasn't in its first ten), and the lookups stay off it.
            let client = tonearm_core::innertube::Client::new();
            local_library::scan(&client, retry, |status| {
                let status = status.clone();
                on_ui(move |app| app.show_local(&status));
            });
        });
    }

    /// Windows' folder picker, then the folder scanned.
    pub fn local_folder_choose(self: &Rc<Self>) {
        let owner = window_id(self.ui.window());
        std::thread::spawn(move || {
            let Some(folder) = ask_folder(owner) else { return };
            on_ui(move |app| {
                local_library::set_folder(Some(folder));
                app.show_local(&local_library::status());
                // The scan of the old folder stops; this one waits a moment
                // for it to let go.
                let app = app.clone();
                slint::Timer::single_shot(std::time::Duration::from_millis(600), move || app.local_scan(false));
            });
        });
    }

    pub fn local_folder_remove(self: &Rc<Self>) {
        local_library::set_folder(None);
        self.show_local(&local_library::status());
    }

    pub fn local_unmatched_open(self: &Rc<Self>) {
        let misses: Vec<LocalMiss> = local_library::unmatched()
            .iter()
            .map(|f| LocalMiss {
                name: f.name().into(),
                detail: format!("{} • {}", crate::plain(&f.reason), f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).into(),
            })
            .collect();
        self.ui.set_local_misses(ModelRc::new(VecModel::from(misses)));
        self.ui.set_local_unmatched_shown(true);
    }
}

/// "1,763 files • 280 matched • 32 not matched", with what's left and
/// about how long while it scans.
fn status_text(s: &Status) -> String {
    use tonearm_core::lastfm_stats::thousands;
    let n = |n: usize| thousands(n as u64);
    match s.reading {
        Some((_, 0)) => return "Looking for files…".into(),
        Some((done, of)) => return format!("Reading your files: {} of {}", n(done), n(of)),
        None => {}
    }
    if s.missing && !s.scanning {
        let kept = if s.matched > 0 { ". Its matches are kept" } else { "" };
        return format!("This folder can't be found{kept}. Connect its drive, then scan again");
    }
    if s.files == 0 {
        return if s.scanning { "Looking for files…".into() } else { "No FLAC, ALAC, WAV or AIFF files in this folder".into() };
    }
    let files = if s.files == 1 { "1 file".to_string() } else { format!("{} files", n(s.files)) };
    let mut text = format!("{files} • {} matched", n(s.matched));
    if s.unmatched > 0 {
        text.push_str(&format!(" • {} not matched", n(s.unmatched)));
    }
    if s.waiting > 0 {
        if s.scanning {
            text.push_str(&format!(" • matching {} more", n(s.waiting)));
            if let Some(left) = s.seconds_left {
                text.push_str(&format!(", {}", time_left(left)));
            }
        } else {
            text.push_str(&format!(" • {} to match", n(s.waiting)));
        }
    }
    text
}

/// "about 25 min left", "about a minute left".
pub(crate) fn time_left(seconds: u64) -> String {
    match seconds {
        0..=89 => "about a minute left".into(),
        90..=3599 => format!("about {} min left", (seconds + 30) / 60),
        _ => {
            let hours = seconds / 3600;
            let minutes = (seconds % 3600 + 30) / 60;
            if minutes == 0 { format!("about {hours} hr left") } else { format!("about {hours} hr {minutes} min left") }
        }
    }
}

#[cfg(windows)]
fn window_id(window: &slint::Window) -> isize {
    crate::taskbar::hwnd_of(window).map_or(0, |hwnd| hwnd.0 as isize)
}

#[cfg(not(windows))]
fn window_id(_window: &slint::Window) -> isize {
    0
}

/// Windows' folder picker over the window. None when cancelled or failed.
#[cfg(windows)]
fn ask_folder(owner: isize) -> Option<PathBuf> {
    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let path = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let options = dialog.GetOptions()?;
            dialog.SetOptions(options | FOS_PICKFOLDERS)?;
            dialog.SetTitle(w!("Choose your lossless music folder"))?;
            dialog.Show(HWND(owner as *mut _))?;
            let chosen = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(chosen.to_string().unwrap_or_default());
            CoTaskMemFree(Some(chosen.0 as *const _));
            Ok(path)
        })()
        .ok()
        .filter(|p| !p.as_os_str().is_empty());
        if started {
            CoUninitialize();
        }
        path
    }
}

#[cfg(not(windows))]
fn ask_folder(_owner: isize) -> Option<PathBuf> {
    None
}
