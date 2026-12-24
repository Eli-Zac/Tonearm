//! The phone's own updates, from the GitHub releases page like the
//! desktop's: the latest release's APK, checked against the SHA-256 GitHub
//! reports. Android's installer does the installing (the app hands it the
//! file); this only finds and fetches it. Both calls block on the network.

use crate::{Tonearm, TonearmError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tonearm_core::{innertube, releases};

/// The form for reporting a problem, with this build and `version` filled in.
#[uniffi::export]
pub fn report_link(version: String) -> String {
    releases::report_link(&version)
}

/// The release file that is the phone app: `Tonearm-1.2.3.apk`.
fn is_apk(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("tonearm-") && name.ends_with(".apk")
}

/// A newer release: its version, and its notes in Markdown.
#[derive(uniffi::Record)]
pub struct Update {
    pub version: String,
    pub notes: String,
    /// The APK's size in bytes, 0 when not known.
    pub size: u64,
    /// When it was released: `2026-11-29`, or empty.
    pub date: String,
}

/// The download under way: bytes so far, and the file's whole size (0 when
/// not known).
static DOWNLOADED: AtomicU64 = AtomicU64::new(0);
static DOWNLOAD_SIZE: AtomicU64 = AtomicU64::new(0);

#[uniffi::export]
impl Tonearm {
    /// The latest release when it is newer than `current` (this app's
    /// version name), else None.
    pub fn update_available(&self, current: String) -> Result<Option<Update>, TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        // A release with no APK (a desktop-only one) is no update for the phone.
        let release = match releases::latest_matching(&http, releases::REPO, is_apk) {
            Ok(release) => release,
            Err(e) if e.contains("has no installer") => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        Ok(releases::newer(&release.version, &current)
            .then(|| Update {
                size: release.size(),
                date: release.published.chars().take(10).collect(),
                version: release.version,
                notes: release.notes,
            }))
    }

    /// How far the update's download has got, 0 to 1, or -1 while its
    /// size isn't known.
    pub fn update_progress(&self) -> f32 {
        let size = DOWNLOAD_SIZE.load(Ordering::Relaxed);
        if size == 0 {
            return -1.0;
        }
        (DOWNLOADED.load(Ordering::Relaxed) as f64 / size as f64).clamp(0.0, 1.0) as f32
    }

    /// Downloads the latest release's APK to `path`, checked against the
    /// digest GitHub gives, and returns its version.
    pub fn download_update(&self, path: String) -> Result<String, TonearmError> {
        let http = innertube::agent(Duration::from_secs(60));
        DOWNLOADED.store(0, Ordering::Relaxed);
        DOWNLOAD_SIZE.store(0, Ordering::Relaxed);
        let release = releases::latest_matching(&http, releases::REPO, is_apk)?;
        let bytes = releases::download_with_progress(&http, &release, |done, size| {
            DOWNLOADED.store(done, Ordering::Relaxed);
            DOWNLOAD_SIZE.store(size, Ordering::Relaxed);
        })?;
        std::fs::write(&path, bytes).map_err(|e| format!("Cannot save the update: {e}"))?;
        Ok(release.version)
    }
}

#[cfg(test)]
mod tests {
    use super::is_apk;

    #[test]
    fn picks_the_apk() {
        assert!(is_apk("Tonearm-0.11.0.apk"));
        assert!(!is_apk("Tonearm-0.11.0-setup.exe"));
        assert!(!is_apk("source.zip"));
    }
}
