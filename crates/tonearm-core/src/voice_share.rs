//! Voice maps shared by every user (docs/voice-maps.md): a device that has
//! found where a song's singing is sends it, and any other takes it
//! from there.

use crate::account;
use crate::innertube::agent;
use std::io::Read;
use std::time::Duration;

/// The largest the server takes.
pub(crate) const MAX: usize = 4 * 1024 * 1024;

/// The request for a song's map, with the account's token. None signed out.
fn request(method: &str, video_id: &str, query: &str) -> Option<ureq::Request> {
    let token = account::token()?;
    let url = format!("{}/v1/voice/{video_id}{query}", account::server());
    Some(agent(Duration::from_secs(20)).request(method, &url).set("authorization", &format!("Bearer {token}")))
}

/// Whether maps can be asked for.
pub(crate) fn reachable() -> bool {
    account::token().is_some()
}

/// A song's map, as somebody's device made it, of a version above `above`.
/// Blocks on the network.
pub(crate) fn fetch(video_id: &str, above: u8) -> Option<Vec<u8>> {
    let query = if above > 0 { format!("?above={above}") } else { String::new() };
    let response = request("GET", video_id, &query)?.call().ok()?;
    let mut bytes = Vec::new();
    response.into_reader().take(MAX as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX).then_some(bytes)
}

/// Shares a map made here. Blocks on the network.
pub(crate) fn send(video_id: &str, map: &[u8]) -> Result<(), String> {
    if map.len() > MAX {
        return Err("it's too large to share".into());
    }
    let request = request("PUT", video_id, "").ok_or("not signed in")?;
    let answer = request.set("content-type", "application/octet-stream").send_bytes(map);
    answer.map(|_| ()).map_err(|e| match e {
        ureq::Error::Status(_, response) => {
            let said = response.into_json::<serde_json::Value>().ok();
            said.and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| "the server refused it".into())
        }
        e => e.to_string(),
    })
}
