//! Voice maps shared by every user (docs/voice-maps.md): a computer that has
//! found where a song's singing is sends it, and any device, a phone without
//! the model above all, takes it from there.

use crate::account;
use crate::innertube::agent;
use std::io::Read;
use std::time::Duration;

/// Off in every build but one made with `TONEARM_VOICE_MAPS` set, until the
/// server has them.
pub(crate) const ON: bool = option_env!("TONEARM_VOICE_MAPS").is_some();

/// The largest the server takes.
const MAX: usize = 4 * 1024 * 1024;

/// The request for a song's map, with the account's token. None signed out.
fn request(method: &str, video_id: &str) -> Option<ureq::Request> {
    let token = account::token().filter(|_| ON)?;
    let url = format!("{}/v1/voice/{video_id}", account::server());
    Some(agent(Duration::from_secs(20)).request(method, &url).set("authorization", &format!("Bearer {token}")))
}

/// Whether maps can be asked for.
pub(crate) fn reachable() -> bool {
    ON && account::token().is_some()
}

/// A song's map, as somebody's computer made it. Blocks on the network.
pub(crate) fn fetch(video_id: &str) -> Option<Vec<u8>> {
    let response = request("GET", video_id)?.call().ok()?;
    let mut bytes = Vec::new();
    response.into_reader().take(MAX as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX).then_some(bytes)
}

/// Shares a map made here. Blocks on the network.
pub(crate) fn send(video_id: &str, map: &[u8]) {
    if map.len() > MAX {
        return;
    }
    let Some(request) = request("PUT", video_id) else { return };
    if let Err(e) = request.set("content-type", "application/octet-stream").send_bytes(map) {
        eprintln!("sharing the voice map of {video_id}: {e}");
    }
}
