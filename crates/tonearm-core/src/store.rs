//! Keeps secrets on disk: the sign in cookie and the service keys. On
//! Windows, DPAPI encrypts them so only your Windows account can read them.

#[cfg(any(target_os = "macos", test))]
mod seal;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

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
    HOME.get().cloned().or_else(|| std::env::var_os("TONEARM_PROFILE").map(PathBuf::from)).or_else(test_home)
}

#[cfg(not(test))]
fn test_home() -> Option<PathBuf> {
    None
}

/// The tests keep to a folder of their own: one saved over the setup steps
/// of whoever ran them. `TONEARM_REAL_PROFILE` lets the ignored tests that
/// look at real data see it.
#[cfg(test)]
fn test_home() -> Option<PathBuf> {
    std::env::var_os("TONEARM_REAL_PROFILE").is_none().then(|| std::env::temp_dir().join("tonearm-tests"))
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

/// What is known of one saved value, so it is only read and decrypted once.
struct Held {
    /// None: nothing is saved under the name.
    value: Option<String>,
    /// The file doesn't have it yet.
    waiting: bool,
}

static HELD: Mutex<BTreeMap<String, Held>> = Mutex::new(BTreeMap::new());
/// Held while a file is read or written, so the newest value always lands
/// last. Taken before [`HELD`], never while holding it.
static DISK: Mutex<()> = Mutex::new(());
static READ_FRESH: AtomicBool = AtomicBool::new(false);
/// Values longer than this aren't kept in memory once on disk.
const KEEP_UP_TO: usize = 64 * 1024;
/// A read or write slower than this goes in the log.
const SLOW: Duration = Duration::from_millis(100);

fn held() -> MutexGuard<'static, BTreeMap<String, Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn disk() -> MutexGuard<'static, ()> {
    DISK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads every value from disk each time, for a process beside the app: the
/// app changes the files under it.
pub fn always_read_fresh() {
    READ_FRESH.store(true, Ordering::Relaxed);
}

pub fn load(name: &str) -> Option<String> {
    let kept = || held().get(name).map(|h| h.value.clone());
    if let Some(value) = kept() {
        return value;
    }
    let _disk = disk();
    // Read or saved by another thread meanwhile.
    if let Some(value) = kept() {
        return value;
    }
    let path = path(name)?;
    let value = timed("reading", name, || match read_shared(&path) {
        Ok(bytes) => Some(unprotect(&bytes).and_then(|b| String::from_utf8(b).ok())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        // In use, say: it may be there next time.
        Err(_) => None,
    })?;
    let small = value.as_ref().is_none_or(|v| v.len() <= KEEP_UP_TO);
    if small && !READ_FRESH.load(Ordering::Relaxed) {
        held().entry(name.into()).or_insert_with(|| Held { value: value.clone(), waiting: false });
    }
    value
}

/// Reads a file, waiting a little for one another program holds, a virus
/// scan or a backup say: what isn't read is taken as never saved. Two
/// seconds in all, so one that is never let go doesn't stall the app.
fn read_shared(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    const STEP: u32 = 50;
    static WAITED: AtomicU32 = AtomicU32::new(0);
    // Windows' sharing and lock violations.
    let in_use = |e: &std::io::Error| cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33));
    loop {
        match std::fs::read(path) {
            Err(e) if in_use(&e) && WAITED.fetch_add(STEP, Ordering::Relaxed) < 2000 => std::thread::sleep(Duration::from_millis(STEP.into())),
            read => return read,
        }
    }
}

/// How reading something from disk went, for what must tell "nothing there"
/// from "couldn't be read".
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reading {
    /// Read, or there is nothing to read.
    Fine,
    /// In use, or out of reach for now: it may be there next time.
    Later,
    /// Damaged: what it held is gone.
    Lost,
}

/// How a value's own file reads. [`load`] gives None for all but a good one.
pub(crate) fn reading(name: &str) -> Reading {
    let kept = |h: &Held| h.value.is_some() || h.waiting;
    if load(name).is_some() || held().get(name).is_some_and(kept) {
        return Reading::Fine;
    }
    let Some(path) = path(name) else { return Reading::Fine };
    match std::fs::read(path) {
        Ok(bytes) if unprotect(&bytes).is_some_and(|b| String::from_utf8(b).is_ok()) => Reading::Fine,
        Ok(_) => Reading::Lost,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Reading::Fine,
        Err(_) => Reading::Later,
    }
}

/// Opens a database of ours in the data folder. One too damaged to open is
/// set aside as `*.damaged` and a new one begun, or nothing would be kept in
/// it ever again; one only in use is left alone.
pub(crate) fn database(name: &str) -> Result<rusqlite::Connection, String> {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let folder = data_dir().ok_or("No local data folder")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let open = || {
        let db = rusqlite::Connection::open(folder.join(name))?;
        db.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))?;
        Ok(db)
    };
    match open() {
        Err(e @ rusqlite::Error::SqliteFailure(rusqlite::ffi::Error { code: NotADatabase | DatabaseCorrupt, .. }, _)) => {
            eprintln!("store: {name}: {e}; set aside and begun again");
            // Its journal goes too, but last: it is no use without the rest.
            for end in ["", "-wal", "-shm"] {
                let (from, to) = (folder.join(format!("{name}{end}")), folder.join(format!("{name}{end}.damaged")));
                match std::fs::rename(from, to) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                    _ => {}
                }
            }
            open()
        }
        opened => opened,
    }
    .map_err(|e: rusqlite::Error| e.to_string())
}

/// An on/off setting, kept as "1" or "0"; `unset` until it is first saved.
pub fn load_switch(name: &str, unset: bool) -> bool {
    load(name).map_or(unset, |text| if unset { text.trim() != "0" } else { text.trim() == "1" })
}

pub fn save_switch(name: &str, on: bool) {
    save_soon(name, if on { "1" } else { "0" });
}

/// Saves a value and waits until it is on disk. For what must not be lost,
/// or whose failure is shown; [`save_soon`] is for everything else.
pub fn save(name: &str, value: &str) -> Result<(), String> {
    hold(name, Some(value));
    let saved = write_held(name);
    if saved.is_err() {
        held().remove(name);
    }
    saved
}

/// Saves a value without waiting for the disk, which can take half a second
/// on some computers. [`load`] gives the new value at once.
pub fn save_soon(name: &str, value: &str) {
    static WRITER: OnceLock<Option<Sender<String>>> = OnceLock::new();
    hold(name, Some(value));
    let writer = WRITER.get_or_init(|| {
        let (send, names) = channel::<String>();
        let write = move || names.iter().for_each(|name| write_logged(&name));
        std::thread::Builder::new().name("store".into()).spawn(write).ok().map(|_| send)
    });
    if writer.as_ref().is_none_or(|w| w.send(name.into()).is_err()) {
        write_logged(name);
    }
}

/// Writes everything [`save_soon`] hasn't yet, before the app closes.
pub fn finish_saves() {
    let waiting: Vec<String> = held().iter().filter(|(_, h)| h.waiting).map(|(name, _)| name.clone()).collect();
    waiting.iter().for_each(|name| write_logged(name));
    // One the writer had already begun.
    drop(disk());
}

pub fn clear(name: &str) {
    hold(name, None);
    write_logged(name);
}

fn hold(name: &str, value: Option<&str>) {
    held().insert(name.into(), Held { value: value.map(String::from), waiting: true });
}

fn write_logged(name: &str) {
    if let Err(e) = write_held(name) {
        eprintln!("saving {name} failed: {e}");
    }
}

/// Puts a held value on disk, or takes its file away, unless that is done.
fn write_held(name: &str) -> Result<(), String> {
    let _disk = disk();
    let value = match held().get_mut(name) {
        Some(h) if h.waiting => {
            h.waiting = false;
            h.value.clone()
        }
        _ => return Ok(()),
    };
    let done = timed("saving", name, || match &value {
        Some(value) => write(name, value),
        None => {
            if let Some(path) = path(name) {
                let _ = std::fs::remove_file(path);
            }
            Ok(())
        }
    });
    let large = value.is_some_and(|v| v.len() > KEEP_UP_TO);
    let mut held = held();
    if (large && done.is_ok() || READ_FRESH.load(Ordering::Relaxed)) && held.get(name).is_some_and(|h| !h.waiting) {
        held.remove(name);
    }
    done
}

fn timed<R>(doing: &str, name: &str, work: impl FnOnce() -> R) -> R {
    let started = Instant::now();
    let result = work();
    let took = started.elapsed();
    if took > SLOW {
        eprintln!("slow disk: {doing} {name} took {} ms", took.as_millis());
    }
    result
}

fn write(name: &str, value: &str) -> Result<(), String> {
    let path = path(name).ok_or("No config folder")?;
    let folder = path.parent().ok_or("No config folder")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let bytes = protect(value.as_bytes()).ok_or("Could not encrypt the data")?;
    // Written beside it and moved over it, so a save cut short or a second
    // save at the same time never leaves half a file. The sign in cookie
    // is saved from worker threads as it is refreshed.
    static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SAVES.fetch_add(1, Ordering::Relaxed);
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

#[cfg(target_os = "macos")]
fn protect(input: &[u8]) -> Option<Vec<u8>> {
    seal::seal(&seal::key()?, input)
}
#[cfg(target_os = "macos")]
fn unprotect(input: &[u8]) -> Option<Vec<u8>> {
    seal::open(&seal::key()?, input)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn protect(input: &[u8]) -> Option<Vec<u8>> {
    Some(input.to_vec())
}
#[cfg(not(any(windows, target_os = "macos")))]
fn unprotect(input: &[u8]) -> Option<Vec<u8>> {
    Some(input.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_saved_soon_is_there_at_once_and_on_disk_by_the_end() {
        let name = "store-test-soon";
        let file = path(name).unwrap();
        for n in 0..20 {
            save_soon(name, &n.to_string());
            assert_eq!(load(name), Some(n.to_string()));
        }
        finish_saves();
        let on_disk = || unprotect(&std::fs::read(&file).unwrap()).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(on_disk().as_deref(), Some("19"));
        // A value waited for lands after one still waiting to be written.
        save_soon(name, "early");
        save(name, "late").unwrap();
        finish_saves();
        assert_eq!(on_disk().as_deref(), Some("late"));
        // Cleared while a save waits, it stays cleared.
        save_soon(name, "gone");
        clear(name);
        finish_saves();
        assert!(load(name).is_none() && !file.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_value_another_program_holds_for_a_moment_is_still_read() {
        use std::os::windows::fs::OpenOptionsExt;
        let name = "store-test-held";
        let text = "a".repeat(KEEP_UP_TO + 1);
        save(name, &text).unwrap();
        let holding = std::fs::OpenOptions::new().read(true).share_mode(0).open(path(name).unwrap()).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(holding);
        });
        assert_eq!(load(name), Some(text));
        clear(name);
    }

    #[test]
    fn a_long_value_is_read_from_disk_again() {
        let name = "store-test-long";
        let text = "a".repeat(KEEP_UP_TO + 1);
        save(name, &text).unwrap();
        assert!(!held().contains_key(name));
        assert_eq!(load(name), Some(text));
        clear(name);
    }

    #[test]
    fn a_damaged_database_is_set_aside_and_one_in_use_is_not() {
        let name = "store-test.db";
        let file = data_dir().unwrap().join(name);
        let aside = file.with_file_name("store-test.db.damaged");
        let clean = || [&file, &aside].map(|f| std::fs::remove_file(f).ok());
        clean();
        let db = database(name).unwrap();
        db.execute_batch("CREATE TABLE kept (n INTEGER); BEGIN EXCLUSIVE").unwrap();
        assert!(database(name).is_err() && file.exists() && !aside.exists());
        db.execute_batch("COMMIT").unwrap();
        drop(db);
        database(name).unwrap().query_row("SELECT COUNT(*) FROM kept", [], |_| Ok(())).unwrap();
        std::fs::write(&file, "no database at all".repeat(300)).unwrap();
        database(name).unwrap().execute_batch("CREATE TABLE kept (n INTEGER)").unwrap();
        assert!(aside.exists());
        clean();
    }
}
