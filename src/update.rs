//! In-app updates from the GitHub releases page.
//!
//! We ask GitHub for the latest release, download its installer, check its
//! SHA-256 against the digest GitHub reports, and save it, where it waits
//! until the update is asked for, over restarts too. Once the app has then
//! closed and saved its session, `main` runs the installer silently. It waits
//! for the exe to free up, puts the new one in place, and starts it again.
//!
//! The installer is named after its version, `Tonearm-1.2.3-setup.exe`. 0.6.0
//! looked for a plain `tonearm-setup.exe`, which is still taken when a
//! release has no versioned one. On a Mac it is the DMG, `Tonearm-1.2.3-mac.dmg`,
//! which opens as the app closes, for the new one to be dragged over the old.

pub use crate::releases::Release;
use crate::releases::{download, latest_matching, newer, REPO};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// The release workflow sets `TONEARM_VERSION` to the tag it builds.
/// Local builds fall back to the version in Cargo.toml.
pub const VERSION: &str = match option_env!("TONEARM_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// Whether a release file is the installer.
fn is_installer(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if cfg!(target_os = "macos") {
        return name.starts_with("tonearm-") && name.ends_with("-mac.dmg");
    }
    (name.starts_with("tonearm-") && name.ends_with("-setup.exe")) || name == "tonearm-setup.exe"
}

/// Set by `restart`. `main` runs the installer on the way out.
static RESTART: AtomicBool = AtomicBool::new(false);

/// The latest release when it is newer than this build.
pub fn check(http: &ureq::Agent) -> Result<Option<Release>, String> {
    check_as(http, VERSION)
}

/// The latest release when it is newer than `current`. A preview of the
/// new-version dialog passes `0.0.0`, so the latest release always shows.
pub fn check_as(http: &ureq::Agent, current: &str) -> Result<Option<Release>, String> {
    let release = latest_matching(http, REPO, is_installer)?;
    Ok(newer(&release.version, current).then_some(release))
}

/// `2026-11-29T10:00:00Z` as "29 Nov 2026", or empty.
pub fn release_day(published: &str) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = published.get(..10).unwrap_or("").split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    let (Ok(month), Ok(day)) = (month.parse::<usize>(), day.parse::<u32>()) else {
        return String::new();
    };
    match MONTHS.get(month.wrapping_sub(1)) {
        Some(name) => format!("{day} {name} {year}"),
        None => String::new(),
    }
}

/// A release's notes as lines to draw: (kind, inline Markdown). Kind 0 is
/// the opening before any heading, 1 a heading, 2 a bullet point and 3 any
/// other paragraph. Links keep only their text, as nothing opens them.
pub fn note_lines(markdown: &str) -> Vec<(i32, String)> {
    let mut headed = false;
    markdown
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            if let Some(heading) = line.strip_prefix('#') {
                headed = true;
                (1, unlink(heading.trim_start_matches('#').trim()))
            } else if let Some(point) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
                (2, unlink(point))
            } else {
                (if headed { 3 } else { 0 }, unlink(line))
            }
        })
        .collect()
}

/// `[text](url)` as `text`.
fn unlink(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find("](") else { break };
        let Some(end) = after[close + 2..].find(')') else { break };
        out.push_str(&rest[..open]);
        out.push_str(&after[..close]);
        rest = &after[close + 2 + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Where the downloaded installer waits to be run.
fn installer_path() -> PathBuf {
    std::env::temp_dir().join(if cfg!(target_os = "macos") { "Tonearm.dmg" } else { "tonearm-setup.exe" })
}

fn paths() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot find the running exe: {e}"))?;
    Ok((exe.with_extension("new"), exe.with_extension("old"), exe))
}

/// Whether the release's installer is here already.
pub fn is_here(release: &Release) -> bool {
    crate::releases::is_saved(release, &installer_path())
}

/// Downloads and verifies the installer, unless it is here already, going on
/// with one cut off before. It runs after `restart`.
/// `progress` hears the bytes so far and the whole size (0 when not known).
pub fn fetch(
    http: &ureq::Agent,
    release: &Release,
    progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    let bytes = download(http, release, &installer_path(), progress)?;
    std::fs::write(installer_path(), &bytes)
        .map_err(|e| format!("Cannot save the installer: {e}"))
}

/// Closes the window. `main` then runs the installer.
pub fn restart() {
    RESTART.store(true, Ordering::SeqCst);
    let _ = slint::quit_event_loop();
}

/// Called by `main` after the event loop ends and the session is saved.
/// The installer waits for this process to let go of the exe.
pub fn relaunch_if_updated() {
    if !RESTART.load(Ordering::SeqCst) {
        return;
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(installer_path()).spawn();
    #[cfg(not(target_os = "macos"))]
    let _ = std::process::Command::new(installer_path())
        .args(["/S", "/relaunch"])
        .spawn();
}

/// Deletes the installer, once a check finds nothing newer than this build.
pub fn forget() {
    let _ = std::fs::remove_file(installer_path());
}

/// Deletes the exe moved aside by the old updater.
pub fn clean_up() {
    if let Ok((new, old, _)) = paths() {
        let _ = std::fs::remove_file(old);
        let _ = std::fs::remove_file(new);
    }
}
