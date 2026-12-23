//! A Last.fm user's listening stats, for profiles: how much they have
//! scrobbled, and their top artists, songs and albums over a period.
//!
//! Read straight from Last.fm with Tonearm's key (which has Pro), for the
//! user's own profile and for friends who share theirs (the account server
//! only passes their Last.fm name on). Kept for an hour, so opening a
//! profile again doesn't ask again.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How far back the top lists look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Period {
    Week,
    Month,
    Year,
    AllTime,
}

impl Period {
    /// Last.fm's name for it.
    fn api(self) -> &'static str {
        match self {
            Period::Week => "7day",
            Period::Month => "1month",
            Period::Year => "12month",
            Period::AllTime => "overall",
        }
    }

    /// From the apps' choice: 0 week, 1 month, 2 year, 3 all time.
    pub fn from_index(i: u32) -> Period {
        match i {
            0 => Period::Week,
            1 => Period::Month,
            2 => Period::Year,
            _ => Period::AllTime,
        }
    }
}

/// One row of a top list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Top {
    pub name: String,
    /// The artist, for a song or an album; empty for an artist.
    pub artist: String,
    pub plays: u64,
    /// An album's cover; empty otherwise (Last.fm no longer gives artist
    /// or song pictures).
    pub image: String,
}

/// What a profile shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Every scrobble, ever.
    pub scrobbles: u64,
    /// When they joined Last.fm, in Unix seconds; 0 when not known.
    pub since: u64,
    pub artists: Vec<Top>,
    pub songs: Vec<Top>,
    pub albums: Vec<Top>,
}

/// How many rows each top list has.
const ROWS: usize = 5;
/// How long stats are kept before asking Last.fm again.
const KEPT: Duration = Duration::from_secs(60 * 60);

static CACHE: Mutex<Option<HashMap<(String, Period), (Stats, Instant)>>> = Mutex::new(None);

/// `user`'s stats over `period`, from the last hour's if kept. Blocks for
/// a few calls to Last.fm. An error when Last.fm doesn't answer or the key
/// can't read stats (error 33: its Pro lapsed).
pub fn stats(user: &str, period: Period) -> Result<Stats, String> {
    let key = (user.to_lowercase(), period);
    if let Some((stats, when)) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
        if when.elapsed() < KEPT {
            return Ok(stats.clone());
        }
    }
    let http = crate::innertube::agent(Duration::from_secs(10));
    let info = call(&http, "user.getInfo", user, &[])?;
    let tops = |method: &str| call(&http, method, user, &[("period", period.api()), ("limit", &ROWS.to_string())]);
    let stats = Stats {
        scrobbles: number(&info["user"]["playcount"]),
        since: number(&info["user"]["registered"]["unixtime"]).max(number(&info["user"]["registered"]["#text"])),
        artists: rows(&tops("user.getTopArtists")?["topartists"]["artist"]),
        songs: rows(&tops("user.getTopTracks")?["toptracks"]["track"]),
        albums: rows(&tops("user.getTopAlbums")?["topalbums"]["album"]),
    };
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (stats.clone(), Instant::now()));
    Ok(stats)
}

/// A count with thousands marked, as "12,345".
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A top list row's plays, as "1 play" or "1,204 plays".
pub fn plays_text(n: u64) -> String {
    if n == 1 { "1 play".into() } else { format!("{} plays", thousands(n)) }
}

/// The year of a time in Unix seconds; None for 0 (not known).
pub fn year_of(unix: u64) -> Option<i64> {
    if unix == 0 {
        return None;
    }
    // Days since 1970 to a civil date (Howard Hinnant's algorithm).
    let days = (unix / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let year = year_of_era + era * 400;
    Some(if month_index >= 10 { year + 1 } else { year })
}

/// One unsigned read call.
pub(crate) fn call(http: &ureq::Agent, method: &str, user: &str, more: &[(&str, &str)]) -> Result<Value, String> {
    let api_key = crate::services::LASTFM_KEY;
    if api_key.is_empty() {
        return Err("This build has no Last.fm key".into());
    }
    let mut request = http
        .get("https://ws.audioscrobbler.com/2.0/")
        .query("method", method)
        .query("api_key", api_key)
        .query("user", user)
        .query("format", "json");
    for (name, value) in more {
        request = request.query(name, value);
    }
    let response = match request.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(format!("Last.fm is unreachable: {e}")),
    };
    let json: Value = response.into_json().map_err(|e| e.to_string())?;
    match json["message"].as_str() {
        Some(message) if json.get("error").is_some() => Err(format!("Last.fm: {message}")),
        _ => Ok(json),
    }
}

/// A number Last.fm sends as a string (or, now and then, a number).
pub(crate) fn number(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}

/// A top list's rows.
fn rows(list: &Value) -> Vec<Top> {
    // One row comes as an object, not a list of one.
    let items: Vec<&Value> = match list {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![list],
        _ => Vec::new(),
    };
    items
        .into_iter()
        .take(ROWS)
        .map(|item| Top {
            name: item["name"].as_str().unwrap_or_default().to_string(),
            artist: item["artist"]["name"].as_str().unwrap_or_default().to_string(),
            plays: number(&item["playcount"]),
            image: image(&item["image"]),
        })
        .filter(|top| !top.name.is_empty())
        .collect()
}

/// The largest picture in a Last.fm image list; empty when there is none
/// (Last.fm sends a grey star for artists and songs, by its file name).
pub(crate) fn image(list: &Value) -> String {
    let url = list.as_array().and_then(|images| images.iter().rev().find_map(|i| i["#text"].as_str().filter(|u| !u.is_empty()))).unwrap_or_default();
    if url.contains("2a96cbd8b46e442fc41c2b86b821562f") {
        return String::new();
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_and_years_read_as_people_write_them() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000), "1,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(plays_text(1), "1 play");
        assert_eq!(plays_text(1204), "1,204 plays");
        assert_eq!(year_of(0), None);
        assert_eq!(year_of(1_037_793_040), Some(2002)); // 20 Nov 2002
        assert_eq!(year_of(1_704_067_199), Some(2023)); // 31 Dec 2023, the last second
        assert_eq!(year_of(1_704_067_200), Some(2024)); // 1 Jan 2024
    }

    #[test]
    fn reads_top_lists_one_row_or_many() {
        let many = json!([
            { "name": "Charm", "playcount": "42", "artist": { "name": "Clairo" },
              "image": [{ "#text": "", "size": "small" }, { "#text": "https://x/cover.jpg", "size": "extralarge" }] },
            { "name": "Bambi", "playcount": 7, "artist": { "name": "Clairo" } },
        ]);
        let list = rows(&many);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], Top { name: "Charm".into(), artist: "Clairo".into(), plays: 42, image: "https://x/cover.jpg".into() });
        assert_eq!(list[1].plays, 7);
        let one = json!({ "name": "Clairo", "playcount": "533" });
        assert_eq!(rows(&one)[0].plays, 533);
        // The grey star Last.fm sends for artists counts as no picture.
        let star = json!([{ "#text": "https://lastfm.freetls.fastly.net/i/u/300x300/2a96cbd8b46e442fc41c2b86b821562f.png" }]);
        assert_eq!(image(&star), "");
    }
}
