//! Releases on GitHub: the latest one of a repository, a file from it
//! checked against the SHA-256 GitHub reports, and comparing versions.
//! Tonearm's own updates use it, on the computer and the phone.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
            // So many checks an hour from one network, shared by all on it.
            ureq::Error::Status(403 | 429, _) => "GitHub is busy. Try again in a few minutes.".to_string(),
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

/// Downloads a release file and checks it against GitHub's digest, telling
/// `progress` the bytes so far and the whole file's size (0 when GitHub
/// didn't say) as they come in. What has come is kept beside `beside` until
/// all of it is here, so one cut off goes on from there, the app closed in
/// between or not. One already saved whole at `beside` isn't fetched again.
pub fn download(
    http: &ureq::Agent,
    release: &Release,
    beside: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    if let Some(bytes) = saved(release, beside) {
        progress(bytes.len() as u64, bytes.len() as u64);
        return Ok(bytes);
    }
    let part = release.sha256.as_deref().map(|digest| part_file(beside, digest));
    clear_parts(beside, part.as_deref());
    let going = |got, of| {
        progress(got, of);
        true
    };
    let file = Wanted { url: &release.url, size: release.size, sha256: release.sha256.as_deref(), part: part.as_deref() };
    fetch(http, &file, &WAITS, going)
}

/// The release's file as saved at `path`, when it is there and whole.
fn saved(release: &Release, path: &Path) -> Option<Vec<u8>> {
    let digest = release.sha256.as_deref()?;
    let len = path.metadata().ok()?.len();
    if release.size > 0 && len != release.size {
        return None;
    }
    std::fs::read(path).ok().filter(|bytes| hex_digest(bytes) == digest)
}

/// Whether the release's file is at `path` already, ready to install.
pub fn is_saved(release: &Release, path: &Path) -> bool {
    saved(release, path).is_some()
}

/// Where the first part of a file is kept: named after its digest, so a
/// newer release never goes on from an older one's.
fn part_file(beside: &Path, digest: &str) -> PathBuf {
    beside.with_extension(format!("{}.part", digest.get(..12).unwrap_or(digest)))
}

/// Deletes the parts of other releases than the one in `keep`.
fn clear_parts(beside: &Path, keep: Option<&Path>) {
    let (Some(folder), Some(stem)) = (beside.parent(), beside.file_stem().and_then(|s| s.to_str())) else { return };
    let start = format!("{stem}.");
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let ours = file.file_name().to_str().is_some_and(|name| name.starts_with(&start) && name.ends_with(".part"));
        if ours && keep != Some(file.path().as_path()) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// How long to wait before each try with nothing come since the last, about
/// a minute and a half in all: time to change networks.
const WAITS: [Duration; 7] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(20),
    Duration::from_secs(30),
];

/// Downloads a file, `size` bytes long when that is known (0 when not), and
/// checks it against its digest. `going` is told how much is here, and stops
/// it by saying false. One cut off goes on from where it was.
pub(crate) fn fetch_checked(
    http: &ureq::Agent,
    url: &str,
    size: u64,
    sha256: Option<&str>,
    going: impl FnMut(u64, u64) -> bool,
) -> Result<Vec<u8>, String> {
    fetch(http, &Wanted { url, size, sha256, part: None }, &WAITS, going)
}

struct Wanted<'a> {
    url: &'a str,
    size: u64,
    sha256: Option<&'a str>,
    /// Where what has come so far is kept.
    part: Option<&'a Path>,
}

/// Why a try at a file ended early.
enum Cut {
    /// Worth another try, from where it was.
    Again(String),
    Over(String),
}

fn fetch(
    http: &ureq::Agent,
    file: &Wanted,
    waits: &[Duration],
    mut going: impl FnMut(u64, u64) -> bool,
) -> Result<Vec<u8>, String> {
    let mut bytes = file.part.and_then(|part| std::fs::read(part).ok()).unwrap_or_default();
    let mut tries = 0;
    let mut spoilt = false;
    loop {
        let had = bytes.len();
        match fetch_rest(http, file, &mut bytes, &mut going) {
            Ok(()) if file.sha256.is_none_or(|digest| hex_digest(&bytes) == digest) => {
                forget_part(file);
                return Ok(bytes);
            }
            // Put together from more than one try, it may have been changed
            // in between: once more from the start.
            Ok(()) => {
                forget_part(file);
                if spoilt {
                    return Err("The download does not match the release. Nothing was changed.".into());
                }
                spoilt = true;
                bytes.clear();
            }
            Err(Cut::Over(message)) => return Err(message),
            Err(Cut::Again(message)) => {
                if bytes.len() > had {
                    tries = 0;
                }
                let Some(wait) = waits.get(tries) else { return Err(message) };
                tries += 1;
                // In short steps, so stopping it is heard.
                let until = Instant::now() + *wait;
                while Instant::now() < until {
                    if !going(bytes.len() as u64, file.size) {
                        return Err(STOPPED.into());
                    }
                    std::thread::sleep(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(250)));
                }
            }
        }
    }
}

const STOPPED: &str = "The download was stopped";

fn forget_part(file: &Wanted) {
    if let Some(part) = file.part {
        let _ = std::fs::remove_file(part);
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Fetches what `bytes` doesn't have of a file yet, onto its end.
fn fetch_rest(
    http: &ureq::Agent,
    file: &Wanted,
    bytes: &mut Vec<u8>,
    going: &mut impl FnMut(u64, u64) -> bool,
) -> Result<(), Cut> {
    if file.size > 0 && bytes.len() as u64 >= file.size {
        bytes.truncate(file.size as usize);
        return Ok(());
    }
    let mut request = http.get(file.url).set("User-Agent", "tonearm-updater");
    if !bytes.is_empty() {
        request = request.set("Range", &format!("bytes={}-", bytes.len()));
    }
    let response = request.call().map_err(|e| {
        let message = format!("Download failed: {e}");
        match e {
            // Past the file's end: what is here isn't the start of it.
            ureq::Error::Status(416, _) => {
                bytes.clear();
                Cut::Again(message)
            }
            // Gone, or not allowed: asking again gives the same. Busy, or
            // the server's own trouble, passes.
            ureq::Error::Status(code, _) if code < 500 && !matches!(code, 408 | 429) => Cut::Over(message),
            _ => Cut::Again(message),
        }
    })?;
    // One that can't go on from the middle sends it all again.
    if response.status() != 206 {
        bytes.clear();
    }
    let mut kept = file.part.and_then(|part| {
        let part = std::fs::OpenOptions::new().create(true).write(true).truncate(bytes.is_empty()).append(!bytes.is_empty()).open(part).ok()?;
        part.metadata().is_ok_and(|kept| kept.len() == bytes.len() as u64).then_some(part)
    });
    let most = file.size.max(256 * 1024 * 1024) + 1 - bytes.len() as u64;
    let mut reader = response.into_reader().take(most);
    let mut chunk = vec![0u8; 64 * 1024];
    if !going(bytes.len() as u64, file.size) {
        return Err(Cut::Over(STOPPED.into()));
    }
    loop {
        let read = reader.read(&mut chunk).map_err(|e| Cut::Again(format!("Download failed: {e}")))?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if kept.as_mut().is_some_and(|part| part.write_all(&chunk[..read]).is_err()) {
            // No room to keep it: it goes on without, and leaves no half.
            kept = None;
            forget_part(file);
        }
        if !going(bytes.len() as u64, file.size) {
            return Err(Cut::Over(STOPPED.into()));
        }
    }
    if file.size > 0 && (bytes.len() as u64) < file.size {
        return Err(Cut::Again("The download was cut short. Try again.".into()));
    }
    if file.size > 0 && bytes.len() as u64 != file.size {
        return Err(Cut::Over("The download does not match the release. Nothing was changed.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A server for `body` that hangs up after `each` bytes of an answer,
    /// and tells where each was asked to start. With `ranges` off it always
    /// sends from the start.
    fn server(body: Vec<u8>, each: usize, ranges: bool) -> (String, std::sync::mpsc::Receiver<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let (tell, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let from = head.split("bytes=").nth(1).and_then(|r| r.split('-').next()?.parse().ok()).unwrap_or(0);
                let _ = tell.send(from);
                let from = if ranges { from } else { 0 };
                let rest = &body[from.min(body.len())..];
                let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                let _ = stream.write_all(&rest[..each.min(rest.len())]);
            }
        });
        (url, asked)
    }

    fn body() -> Vec<u8> {
        (0..300_000u32).map(|n| (n * 7 + n / 251) as u8).collect()
    }

    const QUICK: [Duration; 2] = [Duration::ZERO; 2];

    #[test]
    fn a_download_cut_off_goes_on_from_there() {
        let body = body();
        let digest = hex_digest(&body);
        let (url, asked) = server(body.clone(), 130_000, true);
        let file = Wanted { url: &url, size: body.len() as u64, sha256: Some(&digest), part: None };
        assert!(fetch(&ureq::agent(), &file, &QUICK, |_, _| true).unwrap() == body);
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0, 130_000, 260_000]);
    }

    #[test]
    fn a_server_that_starts_over_is_followed() {
        let body = body();
        let digest = hex_digest(&body);
        let (url, _asked) = server(body.clone(), usize::MAX, false);
        let folder = std::env::temp_dir().join(format!("tonearm-start-over-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let part = folder.join("update.part");
        std::fs::write(&part, b"something else").unwrap();
        let file = Wanted { url: &url, size: body.len() as u64, sha256: Some(&digest), part: Some(&part) };
        assert!(fetch(&ureq::agent(), &file, &QUICK, |_, _| true).unwrap() == body);
        assert!(!part.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_part_from_before_the_app_closed_is_used_and_a_spoilt_one_is_not() {
        let body = body();
        let digest = hex_digest(&body);
        let folder = std::env::temp_dir().join(format!("tonearm-parts-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let release = |url: String| Release {
            version: "1.2.3".into(),
            notes: String::new(),
            published: String::new(),
            url,
            size: body.len() as u64,
            sha256: Some(digest.clone()),
        };
        let beside = folder.join("update.apk");
        let part = part_file(&beside, &digest);
        let older = part_file(&beside, "ffffffffffffffff");
        std::fs::write(&older, b"older").unwrap();
        std::fs::write(&part, &body[..200_000]).unwrap();
        let (url, asked) = server(body.clone(), usize::MAX, true);
        assert!(download(&ureq::agent(), &release(url), &beside, |_, _| {}).unwrap() == body);
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [200_000]);
        assert!(!part.exists() && !older.exists());

        std::fs::write(&part, vec![9; 200_000]).unwrap();
        let (url, asked) = server(body.clone(), usize::MAX, true);
        assert!(download(&ureq::agent(), &release(url), &beside, |_, _| {}).unwrap() == body);
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [200_000, 0]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_saved_whole_is_not_fetched_again() {
        let body = body();
        let folder = std::env::temp_dir().join(format!("tonearm-saved-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let release = Release {
            version: "1.2.3".into(),
            notes: String::new(),
            published: String::new(),
            url: "http://127.0.0.1:1/file".into(),
            size: body.len() as u64,
            sha256: Some(hex_digest(&body)),
        };
        let path = folder.join("update.apk");
        assert!(!is_saved(&release, &path));
        std::fs::write(&path, &body).unwrap();
        assert!(is_saved(&release, &path));
        assert!(download(&ureq::agent(), &release, &path, |_, _| {}).unwrap() == body);
        // Another version's, the same length.
        std::fs::write(&path, vec![9; body.len()]).unwrap();
        assert!(!is_saved(&release, &path));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn it_gives_up_when_nothing_more_comes_and_keeps_its_part() {
        let folder = std::env::temp_dir().join(format!("tonearm-gives-up-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let part = folder.join("update.part");
        std::fs::write(&part, b"the start").unwrap();
        let file = Wanted { url: "http://127.0.0.1:1/file", size: 100, sha256: None, part: Some(&part) };
        assert!(fetch(&ureq::agent(), &file, &QUICK, |_, _| true).is_err());
        assert_eq!(std::fs::read(&part).unwrap(), b"the start");
        std::fs::remove_dir_all(folder).unwrap();
    }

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
