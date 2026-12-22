//! Keeps secrets on disk: the sign in cookie and the service keys. On
//! Windows, DPAPI encrypts them so only your Windows account can read them.

use std::path::PathBuf;
use std::sync::OnceLock;

/// A folder of the app's own, set once at start. An Android app's files
/// live where Android says, which `dirs` can't know.
static HOME: OnceLock<PathBuf> = OnceLock::new();

/// Keeps settings and data under `dir`, as `TONEARM_PROFILE` does. Call
/// before anything reads or writes them. Later calls change nothing.
pub fn set_home(dir: PathBuf) {
    let _ = HOME.set(dir);
}

/// A folder holding both, if one was given.
fn home() -> Option<PathBuf> {
    HOME.get().cloned().or_else(|| std::env::var_os("TONEARM_PROFILE").map(PathBuf::from))
}

/// Where Tonearm keeps its settings and sign in. `TONEARM_PROFILE` points a
/// copy at a folder of its own instead, so a test copy starts signed out and
/// leaves the real queue and history alone.
pub fn config_dir() -> Option<PathBuf> {
    match home() {
        Some(dir) => Some(dir.join("config")),
        None => Some(dirs::config_dir()?.join("tonearm")),
    }
}

/// Where Tonearm keeps downloads and caches. See `config_dir`.
pub fn data_dir() -> Option<PathBuf> {
    match home() {
        Some(dir) => Some(dir.join("data")),
        None => Some(dirs::data_local_dir()?.join("tonearm")),
    }
}

fn path(name: &str) -> Option<PathBuf> {
    Some(config_dir()?.join(format!("{name}.bin")))
}

pub fn load(name: &str) -> Option<String> {
    let bytes = std::fs::read(path(name)?).ok()?;
    String::from_utf8(unprotect(&bytes)?).ok()
}

/// An on/off setting, kept as "1" or "0"; `unset` until it is first saved.
pub fn load_switch(name: &str, unset: bool) -> bool {
    load(name).map_or(unset, |text| if unset { text.trim() != "0" } else { text.trim() == "1" })
}

pub fn save_switch(name: &str, on: bool) {
    let _ = save(name, if on { "1" } else { "0" });
}

pub fn save(name: &str, value: &str) -> Result<(), String> {
    let path = path(name).ok_or("No config folder")?;
    let folder = path.parent().ok_or("No config folder")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let bytes = protect(value.as_bytes()).ok_or("Could not encrypt the data")?;
    // Written beside it and moved over it, so a save cut short or a second
    // save at the same time never leaves half a file. The sign in cookie
    // is saved from worker threads as it is refreshed.
    static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SAVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let partial = path.with_extension(format!("{}-{n}.part", std::process::id()));
    std::fs::write(&partial, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&partial, &path).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        e.to_string()
    })
}

pub fn clear(name: &str) {
    if let Some(p) = path(name) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(windows)]
fn crypt(input: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: both blobs are valid for the call. Windows allocates `out`,
    // we copy it and free it with LocalFree as the API requires.
    unsafe {
        use std::ptr::{null, null_mut};
        let ok = if encrypt {
            CryptProtectData(&source, null(), null(), null(), null(), 0, &mut out)
        } else {
            CryptUnprotectData(&source, null_mut(), null(), null(), null(), 0, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(bytes)
    }
}

#[cfg(windows)]
fn protect(input: &[u8]) -> Option<Vec<u8>> {
    crypt(input, true)
}
#[cfg(windows)]
fn unprotect(input: &[u8]) -> Option<Vec<u8>> {
    crypt(input, false)
}

#[cfg(not(windows))]
fn protect(input: &[u8]) -> Option<Vec<u8>> {
    Some(input.to_vec())
}
#[cfg(not(windows))]
fn unprotect(input: &[u8]) -> Option<Vec<u8>> {
    Some(input.to_vec())
}
