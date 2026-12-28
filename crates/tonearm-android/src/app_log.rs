//! The phone's log: what Tonearm writes down as it runs, and why it closed
//! when a panic ended it, in `logs/tonearm.log` in the app's files folder
//! (the Windows build keeps its own the same way). Settings > Help
//! saves a copy to send when reporting a problem.

use crate::Tonearm;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A log past this size is kept as `tonearm.previous.log` and a new one
/// started, so two runs at most are on disk.
const MOST: u64 = 2 * 1024 * 1024;

static FILE: OnceLock<Mutex<fs::File>> = OnceLock::new();
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Starts the log: lines from [`write`] go to the file, so do the core's
/// messages on standard error, and a panic is written there before it ends
/// the app. Called once, as the core starts.
pub(crate) fn install(home: &Path) {
    let folder = home.join("logs");
    let _ = fs::create_dir_all(&folder);
    let path = folder.join("tonearm.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MOST) {
        let _ = fs::rename(&path, folder.join("tonearm.previous.log"));
    }
    let Ok(file) = fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    #[cfg(target_os = "android")]
    if let Some(pipe) = file.try_clone().ok().and_then(|file| tonearm_core::log_pipe::into(file).ok()) {
        use std::os::fd::AsRawFd;
        // SAFETY: both are open descriptors; standard error now is the pipe.
        unsafe { libc::dup2(pipe.as_raw_fd(), 2) };
    }
    let _ = FOLDER.set(folder);
    let _ = FILE.set(Mutex::new(file));
    write(&format!("---- Tonearm {} started", env!("CARGO_PKG_VERSION")));
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        crate::playing::log(&format!(
            "PANIC on thread {}: {} at {}",
            thread.name().unwrap_or("unnamed"),
            info.payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no message"),
            info.location().map_or_else(|| "an unknown place".to_string(), |l| format!("{}:{}", l.file(), l.line())),
        ));
    }));
}

/// A line in the log file, with the time.
pub(crate) fn write(line: &str) {
    let Some(file) = FILE.get() else { return };
    let Ok(mut file) = file.lock() else { return };
    let _ = writeln!(file, "{} {line}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"));
}

#[uniffi::export]
impl Tonearm {
    /// The log for saving: the last run's and this run's together.
    pub fn log_text(&self) -> String {
        let Some(folder) = FOLDER.get() else { return String::new() };
        let mut text = String::new();
        for name in ["tonearm.previous.log", "tonearm.log"] {
            if let Ok(part) = fs::read(folder.join(name)) {
                text.push_str(&String::from_utf8_lossy(&part));
            }
        }
        text
    }
}
