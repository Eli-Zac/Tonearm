//! The open Tonearm's local connections, for what runs beside it: the copies
//! an AI assistant and the Stream Deck app start.
//!
//! Each listens on this computer alone, and whoever connects needs a random
//! key kept with the other secrets, encrypted for this Windows account.

use crate::store;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// One of the connections, by the name its port and key are kept under.
/// Dropping it closes it.
pub struct LocalLink {
    name: &'static str,
    port: u16,
    stop: Arc<AtomicBool>,
}

impl LocalLink {
    /// Listens, and has `serve` answer each connection on a thread of its
    /// own: it gets the key to ask for, and is to return once `stop` is set.
    pub fn open(name: &'static str, serve: impl Fn(TcpStream, &str, &AtomicBool) + Send + Sync + 'static) -> Result<LocalLink, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let key = random_key();
        store::save(name, &json!({ "port": port, "key": key }).to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, serve) = (stop.clone(), Arc::new(serve));
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(stream) = stream else { continue };
                    let (serve, key, stop) = (serve.clone(), key.clone(), stopped.clone());
                    let _ = std::thread::Builder::new().name(format!("{name}-call")).spawn(move || serve(stream, &key, &stop));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(LocalLink { name, port, stop })
    }

    /// Connects to the open Tonearm, with the key it asks for. None when it
    /// isn't open, or has this connection off.
    pub fn connect(name: &str) -> Option<(TcpStream, String)> {
        let link: Value = serde_json::from_str(&store::load(name)?).ok()?;
        let port = u16::try_from(link["port"].as_u64()?).ok()?;
        let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2)).ok()?;
        Some((stream, link["key"].as_str()?.to_string()))
    }
}

impl Drop for LocalLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        store::clear(self.name);
        // Wakes the listener, which then sees it is over.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_millis(200));
    }
}

/// 256 random bits, from the keys Rust has the system make for its hashers.
pub fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|_| {
            // A thread of its own each time, as one thread's keys only count up.
            let part = std::thread::spawn(|| std::collections::hash_map::RandomState::new().build_hasher().finish());
            format!("{:016x}", part.join().unwrap_or_default())
        })
        .collect()
}

/// Copies this Tonearm over `path`. A copy still running there is moved
/// aside, and deleted the next time round.
pub fn copy_app_to(path: &Path) -> Result<(), String> {
    let mine = std::env::current_exe().map_err(|e| e.to_string())?;
    let aside = path.with_extension("old");
    let _ = std::fs::remove_file(&aside);
    std::fs::create_dir_all(path.parent().ok_or("No folder for the copy")?).map_err(|e| e.to_string())?;
    let new = path.with_extension("new");
    std::fs::copy(mine, &new).map_err(|e| e.to_string())?;
    // Two copies running, one already aside: neither can move.
    if path.exists() && std::fs::remove_file(path).is_err() && std::fs::rename(path, &aside).is_err() {
        let _ = std::fs::remove_file(&new);
        return Err("Older copies of Tonearm are still running".into());
    }
    std::fs::rename(&new, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_differ() {
        assert_ne!(random_key(), random_key());
        assert_eq!(random_key().len(), 64);
    }
}
