//! A video's captions as time synced lyrics, for videos no lyrics service
//! has: a live set, a cover, a fan upload. Only captions someone wrote
//! count; YouTube's own speech recognition makes a poor job of singing.

use crate::innertube::{agent, Client, USER_AGENT};
use crate::lyrics::Line;
use serde_json::{json, Value};
use std::time::Duration;

/// The caption track YouTube offers for `video_id`, as lines. None when it
/// has no captions someone wrote, or they hold no words.
pub fn fetch(client: &Client, video_id: &str) -> Option<Vec<Line>> {
    // The iOS player lists the tracks; the web one, asked the same, now
    // answers UNPLAYABLE without them. Kept as a second try.
    let url = client
        .ios_player(video_id)
        .ok()
        .and_then(|player| track_url(&player))
        .or_else(|| track_url(&client.post_youtube("player", json!({ "videoId": video_id })).ok()?))?;
    let http = agent(Duration::from_secs(6));
    let body = http
        .get(&url)
        .query("fmt", "json3")
        .set("User-Agent", USER_AGENT)
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let lines = from_json3(&serde_json::from_str(&body).ok()?);
    (lines.len() >= 3).then_some(lines)
}

/// The address of the track to use: the one YouTube would show by default
/// when someone wrote it, or else the first someone wrote.
fn track_url(player: &Value) -> Option<String> {
    let list = player.pointer("/captions/playerCaptionsTracklistRenderer")?;
    let tracks = list.get("captionTracks")?.as_array()?;
    let written = |t: &&Value| t.get("kind").and_then(Value::as_str) != Some("asr");
    let default = list
        .pointer("/audioTracks/0/defaultCaptionTrackIndex")
        .and_then(Value::as_u64)
        .and_then(|i| tracks.get(i as usize))
        .filter(written);
    let track = default.or_else(|| tracks.iter().find(written))?;
    track.get("baseUrl")?.as_str().map(str::to_string)
}

/// Lines from YouTube's json3 captions: an event to a caption, its text in
/// segments. Cues such as "[Music]" and the notes round sung lines go.
pub fn from_json3(captions: &Value) -> Vec<Line> {
    let Some(events) = captions.get("events").and_then(Value::as_array) else { return Vec::new() };
    let mut lines: Vec<Line> = Vec::new();
    for event in events {
        let Some(segs) = event.get("segs").and_then(Value::as_array) else { continue };
        let start = event.get("tStartMs").and_then(Value::as_u64).unwrap_or(0) as u32;
        let length = event.get("dDurationMs").and_then(Value::as_u64).unwrap_or(0) as u32;
        let raw: String = segs.iter().filter_map(|s| s.get("utf8").and_then(Value::as_str)).collect();
        let text = tidy(&raw);
        if text.is_empty() {
            continue;
        }
        // A caption shown again while it is still up (some uploads roll
        // two lines up the screen) only once; sung again later, it stays.
        if let Some(last) = lines.last_mut().filter(|l| l.text == text && start <= l.end) {
            last.end = last.end.max(start + length);
            continue;
        }
        if let Some(last) = lines.last_mut() {
            last.end = last.end.min(start);
        }
        lines.push(Line { start, end: start + length, text, ..Line::default() });
    }
    lines
}

/// A caption's words on one line, without bracketed cues or music notes.
fn tidy(raw: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in raw.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            '♪' | '♫' | '♬' | '🎵' | '🎶' => out.push(' '),
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_become_lines() {
        let captions = json!({ "events": [
            { "tStartMs": 0, "dDurationMs": 4000, "segs": [{ "utf8": "[Music]" }] },
            { "tStartMs": 4000, "dDurationMs": 3000, "segs": [{ "utf8": "♪ I've waited here\nfor you ♪" }] },
            { "tStartMs": 6500, "dDurationMs": 2000, "segs": [{ "utf8": "Everlong" }] },
            { "tStartMs": 9000, "dDurationMs": 100, "segs": [{ "utf8": "\n" }] },
            { "tStartMs": 8000, "dDurationMs": 1000, "segs": [{ "utf8": "Everlong" }] },
            { "tStartMs": 9500, "dDurationMs": 2000, "segs": [{ "utf8": "Everlong" }] }
        ]});
        let lines = from_json3(&captions);
        let got: Vec<(u32, u32, &str)> = lines.iter().map(|l| (l.start, l.end, l.text.as_str())).collect();
        assert_eq!(got, [(4000, 6500, "I've waited here for you"), (6500, 9000, "Everlong"), (9500, 11500, "Everlong")]);
    }

    #[test]
    fn speech_recognition_is_not_used() {
        let player = json!({ "captions": { "playerCaptionsTracklistRenderer": {
            "captionTracks": [
                { "baseUrl": "https://asr", "kind": "asr", "languageCode": "en" },
                { "baseUrl": "https://written", "languageCode": "en" }
            ],
            "audioTracks": [{ "defaultCaptionTrackIndex": 0 }]
        }}});
        assert_eq!(track_url(&player).as_deref(), Some("https://written"));
        let only_asr = json!({ "captions": { "playerCaptionsTracklistRenderer": {
            "captionTracks": [{ "baseUrl": "https://asr", "kind": "asr" }]
        }}});
        assert_eq!(track_url(&only_asr), None);
    }
}
