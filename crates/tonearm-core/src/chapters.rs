//! A video's chapters, as YouTube's player bar marks them: a long concert's
//! songs, each with where it starts. YouTube Music's own player sends none,
//! so they come from YouTube's web player. YouTube makes them from the
//! timestamps in the description, or finds them itself; where it marks
//! none, timestamps written in the description are read here.

use crate::innertube::Client;
use serde_json::{json, Value};

/// One chapter: its title, where it starts and YouTube's still from it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Chapter {
    pub title: String,
    pub start_ms: u64,
    /// Empty when YouTube gives none (chapters read from the description).
    pub thumb: String,
}

/// The chapters of the video `video_id`, in order. Empty when it has none,
/// or fewer than two (a single "chapter" is the whole video).
pub fn fetch(client: &Client, video_id: &str) -> Result<Vec<Chapter>, String> {
    let next = client.post_youtube("next", json!({ "videoId": video_id }))?;
    let mut chapters = marked(&next);
    if chapters.len() < 2 {
        chapters = description(&next).map(|d| from_description(&d)).unwrap_or_default();
    }
    Ok(if chapters.len() < 2 { Vec::new() } else { chapters })
}

/// The chapters YouTube marks on its player bar (`chapterRenderer`s),
/// or failing those, listed in its chapters panel.
fn marked(next: &Value) -> Vec<Chapter> {
    let mut found = Vec::new();
    collect(next, "chapterRenderer", &mut found);
    let mut chapters: Vec<Chapter> = found
        .iter()
        .filter_map(|c| {
            Some(Chapter {
                title: text(c.get("title")?),
                start_ms: c.get("timeRangeStartMillis")?.as_u64()?,
                thumb: thumb(c),
            })
        })
        .collect();
    if chapters.is_empty() {
        let mut items = Vec::new();
        collect(next, "macroMarkersListItemRenderer", &mut items);
        chapters = items
            .iter()
            .filter_map(|c| {
                let seconds = c.pointer("/onTap/watchEndpoint/startTimeSeconds")?.as_u64()?;
                Some(Chapter { title: text(c.get("title")?), start_ms: seconds * 1000, thumb: thumb(c) })
            })
            .collect();
    }
    chapters.sort_by_key(|c| c.start_ms);
    chapters.dedup_by_key(|c| c.start_ms);
    chapters
}

/// Every object under `key`, anywhere in `v`.
fn collect<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                if k == key {
                    out.push(child);
                } else {
                    collect(child, key, out);
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|c| collect(c, key, out)),
        _ => {}
    }
}

fn text(v: &Value) -> String {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.trim().to_string();
    }
    v.get("runs")
        .and_then(Value::as_array)
        .map(|runs| runs.iter().filter_map(|r| r.get("text").and_then(Value::as_str)).collect::<String>())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// The largest still YouTube offers, with a scheme.
fn thumb(v: &Value) -> String {
    let url = v
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|t| t.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if url.starts_with("//") { format!("https:{url}") } else { url.to_string() }
}

/// The video's description, as the web player shows under it.
fn description(next: &Value) -> Option<String> {
    let mut found = Vec::new();
    collect(next, "videoSecondaryInfoRenderer", &mut found);
    let info = found.first()?;
    info.pointer("/attributedDescription/content")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| info.get("description").map(text))
}

/// Chapters from timestamps written in a description, one to a line:
/// "0:00 Intro", "12:34 - Bags", "Bags (1:02:03)", each later than the
/// last.
pub fn from_description(description: &str) -> Vec<Chapter> {
    let mut chapters: Vec<Chapter> = Vec::new();
    for line in description.lines() {
        let Some((start, at, end)) = timestamp(line) else { continue };
        // What is left round the time, less the brackets it sat in.
        let title = format!("{} {}", &line[..at], &line[end..]);
        let title = ["( )", "()", "[ ]", "[]"].iter().fold(title, |t, empty| t.replace(empty, ""));
        let title = title
            .trim_matches(|c: char| c.is_whitespace() || "-–—|:.•".contains(c))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if chapters.last().is_some_and(|c| start <= c.start_ms) {
            continue;
        }
        chapters.push(Chapter { title, start_ms: start, thumb: String::new() });
    }
    // A setlist can start after a moment of crowd ("00:20 - Second
    // Nature"), so a list of three or more counts wherever it starts; two
    // times only when the first is 0:00, so stray times in prose don't.
    let starts_at_zero = chapters.first().is_some_and(|c| c.start_ms == 0);
    if chapters.len() >= 3 || (chapters.len() == 2 && starts_at_zero) {
        chapters
    } else {
        Vec::new()
    }
}

/// The first time in `line` ("1:23", "1:02:03"): its milliseconds and
/// where it starts and ends in the line.
fn timestamp(line: &str) -> Option<(u64, usize, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_digit()) {
            let mut j = i;
            let mut parts = Vec::new();
            loop {
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                parts.push(line[start..j].parse::<u64>().ok()?);
                if bytes.get(j) == Some(&b':') && bytes.get(j + 1).is_some_and(u8::is_ascii_digit) {
                    j += 1;
                } else {
                    break;
                }
            }
            if (2..=3).contains(&parts.len()) && parts[1..].iter().all(|&p| p < 60) {
                let seconds = parts.iter().fold(0, |total, &p| total * 60 + p);
                return Some((seconds * 1000, i, j));
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_in_a_description_become_chapters() {
        let description = "Full set from the festival!\n\n0:00 Intro\n3:12 - Bags\n1:02:03 Sofia (encore)\nThanks for 10:00 watching";
        let chapters = from_description(description);
        let got: Vec<(&str, u64)> = chapters.iter().map(|c| (c.title.as_str(), c.start_ms)).collect();
        assert_eq!(got, [("Intro", 0), ("Bags", 192_000), ("Sofia (encore)", 3_723_000)]);
    }

    #[test]
    fn a_title_before_the_time_is_read_too() {
        let chapters = from_description("Intro 0:00\nBags (4:05)");
        let got: Vec<(&str, u64)> = chapters.iter().map(|c| (c.title.as_str(), c.start_ms)).collect();
        assert_eq!(got, [("Intro", 0), ("Bags", 245_000)]);
    }

    #[test]
    fn two_stray_times_are_not_chapters() {
        assert!(from_description("See you at 7:30 tonight\nDoors 8:00").is_empty());
    }

    #[test]
    fn a_setlist_can_start_after_the_first_moments() {
        let chapters = from_description("Setlist\n00:20 - Second Nature\n04:09 - Softly\n08:18 - Flaming Hot Cheetos");
        let got: Vec<(&str, u64)> = chapters.iter().map(|c| (c.title.as_str(), c.start_ms)).collect();
        assert_eq!(got, [("Second Nature", 20_000), ("Softly", 249_000), ("Flaming Hot Cheetos", 498_000)]);
    }
}
