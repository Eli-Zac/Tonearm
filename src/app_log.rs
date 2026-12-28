//! The log: what Tonearm writes down as it runs, and why it closed when a
//! panic ended it. The release build has no console, so everything sent to
//! `eprintln!` goes into a file instead, `logs/tonearm.log` in the data
//! folder. Settings > Help opens its folder or saves a copy.

use crate::{save_file, App};
use slint::ComponentHandle;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

/// A log past this size is kept as `tonearm.previous.log` and a new one
/// started, so two runs at most are on disk.
const MOST: u64 = 2 * 1024 * 1024;

fn folder() -> Option<PathBuf> {
    Some(tonearm_core::store::data_dir()?.join("logs"))
}

fn current() -> Option<PathBuf> {
    Some(folder()?.join("tonearm.log"))
}

/// Starts the log: standard error goes to the file, and a panic is written
/// there before it ends the app. Called first thing in `main`.
pub fn install() {
    let Some(path) = current() else { return };
    let _ = fs::create_dir_all(path.parent().unwrap_or(&path));
    if fs::metadata(&path).is_ok_and(|m| m.len() > MOST) {
        let _ = fs::rename(&path, path.with_file_name("tonearm.previous.log"));
    }
    let Ok(file) = fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    let Ok(panics) = file.try_clone().map(std::sync::Mutex::new) else { return };
    redirect_stderr(file);
    eprintln!("---- Tonearm {} started {}", crate::update::VERSION, chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        // Straight into the file: the pipe may not be read again.
        let Ok(mut file) = panics.lock() else { return };
        let _ = writeln!(
            file,
            "PANIC on thread {}: {} at {}",
            thread.name().unwrap_or("unnamed"),
            info.payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no message"),
            info.location().map_or_else(|| "an unknown place".to_string(), |l| format!("{}:{}", l.file(), l.line())),
        );
    }));
}

/// Standard error into `file`, through a pipe that is there for the whole run.
#[cfg(windows)]
fn redirect_stderr(file: fs::File) {
    use std::os::windows::io::IntoRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
    let Ok(pipe) = tonearm_core::log_pipe::into(file) else { return };
    let handle = HANDLE(pipe.into_raw_handle());
    // Never closed: the process owns it until it ends.
    let _ = unsafe { SetStdHandle(STD_ERROR_HANDLE, handle) };
}

#[cfg(not(windows))]
fn redirect_stderr(_file: fs::File) {}

impl App {
    /// Settings: shows the log's folder in the file manager.
    pub fn open_logs(self: &Rc<Self>) {
        let Some(folder) = folder() else { return };
        let _ = fs::create_dir_all(&folder);
        let files = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let opened = std::process::Command::new(files).arg(&folder).spawn();
        if let Err(e) = opened {
            self.toast_problem(format!("Couldn't open the logs folder: {e}"));
        }
    }

    /// Settings: asks where to save a copy of the log, to send when
    /// reporting a problem. This run's and the last one's go in together.
    pub fn export_logs(self: &Rc<Self>) {
        let owner = save_file::window_id(self.ui.window());
        let (Some(now), Some(folder)) = (current(), folder()) else { return };
        std::thread::spawn(move || {
            let asking = save_file::Asking { title: "Save the log", kind: "Text file", spec: "*.txt", ext: "txt" };
            let Some(path) = save_file::ask(owner, "tonearm-log.txt", &asking) else { return };
            let mut text = String::new();
            for file in [folder.join("tonearm.previous.log"), now] {
                if let Ok(part) = fs::read(&file) {
                    text.push_str(&String::from_utf8_lossy(&part));
                }
            }
            let result = fs::write(&path, text);
            crate::on_ui(move |app| match result {
                Ok(()) => app.toast_icon(crate::ToastIcon::Done, "Saved the log"),
                Err(e) => app.toast_problem(format!("Couldn't save the log: {e}")),
            });
        });
    }
}
