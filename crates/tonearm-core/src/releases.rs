//! Releases on GitHub: the latest one of a repository, a file from it
//! checked against the SHA-256 GitHub reports, and comparing versions.
//! Tonearm's own updates use it, on the computer and the phone.

use sha2::{Digest, Sha256};
use std::io::Read;

/// Tonearm's own repository.
pub const REPO: &str = "Eli-Zac/tonearm";

/// The form for reporting a problem, with this build and its `version`
/// filled in. The fields are named by the ids in
/// `.github/ISSUE_TEMPLATE/bug.yml`.
pub fn report_link(version: &str) -> String {
    let build = if cfg!(target_os = "android") { "Android" } else { "Windows" };
    format!("https://github.com/{REPO}/issues/new?template=bug.yml&where={build}+build&version={version}")
}

#[derive(Clone)]
pub struct Release {
    pub version: String,
    /// The release's notes as written on GitHub, in Markdown.
    pub notes: String,
    /// When it was published, as GitHub gives it: `2026-11-29T10:00:00Z`.
    pub published: String,
    url: String,
    size: u64,
    sha256: Option<String>,
}

impl Release {
    /// Whether GitHub gave a SHA-256 to check the download against.
    pub fn has_digest(&self) -> bool {
        self.sha256.is_some()
    }

    /// The file's size in bytes, or 0 when GitHub didn't say.
    pub fn size(&self) -> u64 {
        self.size
    }
}

/// `v1.2.3` to `[1, 2, 3]`. Anything after a `-` or `+` is ignored.
fn parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// Whether version `candidate` comes after `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (parts(candidate), parts(current));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

/// The latest GitHub release of `repo` and its file called `asset`.
pub fn latest(http: &ureq::Agent, repo: &str, asset: &str) -> Result<Release, String> {
    latest_matching(http, repo, |name| name == asset)
}

/// The latest GitHub release of `repo` and the first of its files whose name
/// `wanted` picks.
pub fn latest_matching(
    http: &ureq::Agent,
    repo: &str,
    wanted: impl Fn(&str) -> bool,
) -> Result<Release, String> {
    let answer = http
        .get(&format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .set("User-Agent", "tonearm-updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            // GitHub also answers 404 for a private repository.
            ureq::Error::Status(404, _) => "No releases are published yet.".to_string(),
            ureq::Error::Status(code, _) => format!("GitHub answered with HTTP {code}"),
            e => format!("Could not reach GitHub: {e}"),
        })?;
    crate::season::note_time(&answer);
    let body: serde_json::Value = answer.into_json().map_err(|e| format!("Bad answer from GitHub: {e}"))?;
    let tag = body["tag_name"].as_str().ok_or("The release has no tag")?;
    let file = body["assets"]
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|a| a["name"].as_str().is_some_and(&wanted))
        })
        .ok_or_else(|| format!("Release {tag} has no installer"))?;
    let asset = file;
    Ok(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes: body["body"].as_str().unwrap_or("").replace("\r\n", "\n"),
        published: body["published_at"].as_str().unwrap_or("").to_string(),
        url: asset["browser_download_url"]
            .as_str()
            .ok_or("The release has no download link")?
            .to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"]
            .as_str()
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(str::to_ascii_lowercase),
    })
}

/// Downloads a release file and checks it against GitHub's digest.
pub fn download(http: &ureq::Agent, release: &Release) -> Result<Vec<u8>, String> {
    download_with_progress(http, release, |_, _| {})
}

/// As [`download`], telling `progress` the bytes so far and the whole
/// file's size (0 when GitHub didn't say) as they come in.
pub fn download_with_progress(
    http: &ureq::Agent,
    release: &Release,
    mut progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let going = |got, of| {
        progress(got, of);
        true
    };
    fetch_checked(http, &release.url, release.size, release.sha256.as_deref(), going)
}

/// Downloads a file, `size` bytes long when that is known (0 when not), and
/// checks it against its digest. `going` is told how much is here, and stops
/// it by saying false.
pub(crate) fn fetch_checked(
    http: &ureq::Agent,
    url: &str,
    size: u64,
    sha256: Option<&str>,
    mut going: impl FnMut(u64, u64) -> bool,
) -> Result<Vec<u8>, String> {
    let response = http
        .get(url)
        .set("User-Agent", "tonearm-updater")
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let mut bytes = Vec::with_capacity(size as usize);
    let mut reader = response.into_reader().take(size.max(256 * 1024 * 1024) + 1);
    let mut chunk = vec![0u8; 64 * 1024];
    going(0, size);
    loop {
        let read = reader.read(&mut chunk).map_err(|e| format!("Download failed: {e}"))?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if !going(bytes.len() as u64, size) {
            return Err("The download was stopped".into());
        }
    }
    if size > 0 && bytes.len() as u64 != size {
        return Err("The download was cut short. Try again.".into());
    }
    if let Some(expected) = sha256 {
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if actual != expected {
            return Err("The download does not match the release. Nothing was changed.".into());
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{newer, report_link};

    #[test]
    fn the_report_link_fills_in_fields_the_form_has() {
        let form = include_str!("../../../.github/ISSUE_TEMPLATE/bug.yml");
        let has = |line: &str| form.lines().any(|l| l.trim() == line);
        let link = report_link("1.2.3");
        let fields = link.split_once('?').unwrap().1.split('&').map(|f| f.split_once('=').unwrap());
        for (id, value) in fields.filter(|(id, _)| *id != "template") {
            assert!(has(&format!("id: {id}")), "no field {id}");
            if id == "where" {
                assert!(has(&format!("- {}", value.replace('+', " "))), "no choice {value}");
            }
        }
    }

    #[test]
    fn compares_versions() {
        assert!(newer("v0.1.1", "0.1.0"));
        assert!(newer("v0.2.0", "v0.1.9"));
        assert!(newer("v1.0", "0.9.9"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("v0.1.0", "v0.1.1"));
        assert!(!newer("v0.1.0", "0.1.0-dev"));
    }
}
