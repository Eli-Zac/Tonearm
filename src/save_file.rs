//! A song's menu "Save to file…": Windows' own Save dialog, then the song
//! written where it says, as an .m4a with its details and cover in it (the
//! core's `offline::save_to_file`).

use crate::{on_ui, App};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tonearm_core::innertube::{self, model::Item};
use tonearm_core::offline;

impl App {
    /// Asks where to save the song, then saves it there, off the UI thread.
    pub fn save_to_file(self: &Rc<Self>, item: Item) {
        if item.video_id.is_none() {
            return;
        }
        let owner = window_id(self.ui.window());
        let resolver = self.resolver.clone();
        let name = offline::file_name(&item);
        // The dialog waits for the user on a thread of its own, so the
        // window keeps drawing (and playing) behind it.
        std::thread::spawn(move || {
            let Some(path) = ask(owner, &name) else { return };
            let title = item.title.clone();
            on_ui({
                let title = title.clone();
                move |app| app.toast(format!("Saving {title}…"))
            });
            let http = innertube::agent(Duration::from_secs(20));
            let result = offline::save_to_file(resolver.as_deref(), &http, &item, &path);
            on_ui(move |app| match result {
                Ok(()) => app.toast_icon(crate::ToastIcon::Done, format!("Saved {title}")),
                Err(e) => app.toast_problem(format!("Couldn't save {title}: {e}")),
            });
        });
    }
}

/// The window's handle as a number, which can cross to the dialog's thread.
#[cfg(windows)]
fn window_id(window: &slint::Window) -> isize {
    crate::taskbar::hwnd_of(window).map_or(0, |hwnd| hwnd.0 as isize)
}

#[cfg(not(windows))]
fn window_id(_window: &slint::Window) -> isize {
    0
}

/// Windows' Save dialog over the window, suggesting `name`, for .m4a
/// files. None when it is cancelled or fails.
#[cfg(windows)]
fn ask(owner: isize, name: &str) -> Option<PathBuf> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, FOS_OVERWRITEPROMPT, FOS_STRICTFILETYPES, SIGDN_FILESYSPATH,
    };
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let path = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            let types = [COMDLG_FILTERSPEC { pszName: w!("M4A audio"), pszSpec: w!("*.m4a") }];
            dialog.SetFileTypes(&types)?;
            dialog.SetDefaultExtension(w!("m4a"))?;
            dialog.SetFileName(&HSTRING::from(name))?;
            dialog.SetTitle(w!("Save song"))?;
            let options = dialog.GetOptions()?;
            dialog.SetOptions(options | FOS_OVERWRITEPROMPT | FOS_STRICTFILETYPES)?;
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
fn ask(_owner: isize, _name: &str) -> Option<PathBuf> {
    None
}
