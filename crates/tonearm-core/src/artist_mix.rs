//! Library > New > Mix: a mix of several artists, as YouTube Music's phone
//! app builds it. Both apps use this.
//!
//! The phone app's Mix page is `browse` FEmusic_radio_builder, a form of the
//! artists it suggests, each by a Knowledge Graph id (`/m/07c0j` is The
//! Beatles, kept as "07c0j"). Its Make button sends the chosen artists'
//! tokens to `music/radio_availability`, which answers with the mix's
//! playlist id ("RDAT" + styles + "a" + the ids joined by "I" + "E"). The
//! web player has both calls too, signed in as it; only the seed list has no
//! JSON name we know, so the request goes in Google's positional
//! "json+protobuf" form, by field number (1 context, 2 the tokens).
//!
//! The page never names its artists. Each artist's own Popular mix plays
//! mostly them, so the name (and the channel, for the picture) comes from
//! that mix's songs, and is kept, as the list hardly changes.

use crate::innertube::parse::find;
use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::HashMap;

/// A style that can be put on the whole mix, as the Mix page offers them:
/// its name and its code in the tokens.
pub struct Style {
    pub name: &'static str,
    pub code: &'static str,
}

/// "Music discovery", as the phone app's Adjust page offers it: Blend (no
/// code) is YouTube Music's own mix of the two, and the default.
pub const DISCOVERY: [Style; 3] = [
    Style { name: "Familiar", code: "iY" },
    Style { name: "Blend", code: "" },
    Style { name: "Discover", code: "iX" },
];

/// Adjust's "Filters", in groups: one of a group at a time. The moods'
/// names are the phone app's, in the order the Mix page lists their codes.
pub const FILTERS: [&[Style]; 2] = [
    &[
        Style { name: "Popular", code: "pY" },
        Style { name: "Deep cuts", code: "pX" },
        Style { name: "New releases", code: "dX" },
    ],
    &[
        Style { name: "Pump-up", code: "mY" },
        Style { name: "Chill", code: "mX" },
        Style { name: "Upbeat", code: "mb" },
        Style { name: "Downbeat", code: "mc" },
        Style { name: "Focus", code: "ma" },
    ],
];

/// An artist the Mix page suggests.
#[derive(Clone, Debug, PartialEq)]
pub struct MixArtist {
    /// Its Knowledge Graph id without "/m/" or "/g/".
    pub code: String,
    pub name: String,
    pub channel_id: Option<String>,
    pub thumb: String,
    /// The style codes its mix can take ("iX", "pY", "mY" and so on). Not
    /// every artist has the moods.
    pub styles: Vec<String>,
}

/// Kept names, by code: "code\tname\tchannel\tthumb" lines.
const KEPT: &str = "mix-artists";

fn kept() -> HashMap<String, MixArtist> {
    crate::store::load(KEPT)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let code = parts.next()?.to_string();
            let name = parts.next()?.to_string();
            let channel = parts.next().filter(|c| !c.is_empty()).map(str::to_string);
            let thumb = parts.next().unwrap_or("").to_string();
            Some((code.clone(), MixArtist { code, name, channel_id: channel, thumb, styles: Vec::new() }))
        })
        .collect()
}

fn keep(all: &HashMap<String, MixArtist>) {
    let text: Vec<String> = all
        .values()
        .map(|a| format!("{}\t{}\t{}\t{}", a.code, a.name, a.channel_id.as_deref().unwrap_or(""), a.thumb))
        .collect();
    let _ = crate::store::save(KEPT, &text.join("\n"));
}

/// The artists in the Mix page's answer, in its order: each artist's code
/// (its form is "RDATa<code>E") and the style codes its choices offer
/// (each choice's token is "RDAT<style>a<code>E").
pub fn page_forms(answer: &Value) -> Vec<(String, Vec<String>)> {
    let mutations: Vec<&Value> = answer
        .pointer("/frameworkUpdates/entityBatchUpdate/mutations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let payload = |key: &str| {
        let key = key.replace("%3D", "=");
        mutations.iter().find(|m| m["entityKey"].as_str().map(|k| k.replace("%3D", "=")) == Some(key.clone())).map(|m| &m["payload"])
    };
    let keys = |v: &Value, field: &str| -> Vec<String> {
        v[field].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect()
    };
    let mut forms: Vec<(String, Vec<String>)> = Vec::new();
    for m in &mutations {
        let Some(form) = m.pointer("/payload/musicForm") else { continue };
        let Some(code) = m["entityKey"].as_str().and_then(|k| form_code(&k.replace("%3D", "="))) else { continue };
        if forms.iter().any(|(c, _)| *c == code) {
            continue;
        }
        let mut styles = Vec::new();
        for group in keys(form, "groupedBooleanChoiceEntityKeys") {
            let Some(group) = payload(&group).map(|p| &p["musicFormGroupedBooleanChoice"]) else { continue };
            for choice in keys(group, "booleanChoiceEntityKeys") {
                let token = payload(&choice).and_then(|p| p.pointer("/musicFormBooleanChoice/opaqueToken")).and_then(Value::as_str);
                if let Some(style) = token.and_then(|t| t.strip_prefix("RDAT")).and_then(|t| t.get(..2)) {
                    styles.push(style.to_string());
                }
            }
        }
        forms.push((code, styles));
    }
    forms
}

/// A form's entity key is base64 of field 2: "RDATa<code>E", then a trailer.
fn form_code(key: &str) -> Option<String> {
    let bytes = crate::services::base64_decode(key)?;
    let (&tag, rest) = bytes.split_first()?;
    let (&len, rest) = rest.split_first()?;
    if tag != 0x12 || rest.len() < len as usize {
        return None;
    }
    let text = std::str::from_utf8(&rest[..len as usize]).ok()?;
    text.strip_prefix("RDATa")?.strip_suffix('E').map(str::to_string)
}

/// The tokens for a mix of `artists` with `styles` (style codes): each
/// artist carries the styles it offers, and goes plain with none of them.
/// A style one artist carries colours the whole mix.
pub fn tokens(artists: &[MixArtist], styles: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for artist in artists {
        let own: Vec<&&str> = styles.iter().filter(|s| artist.styles.iter().any(|o| o == **s)).collect();
        if own.is_empty() {
            out.push(format!("RDATa{}E", artist.code));
        }
        for style in own {
            out.push(format!("RDAT{style}a{}E", artist.code));
        }
    }
    out
}

/// `music/radio_availability`'s request, positionally: the web player's
/// context (hl, then clientName 67 at 16 and clientVersion at 17), and the
/// tokens.
fn request(version: &str, tokens: &[String]) -> Value {
    let mut client = vec![Value::Null; 17];
    client[0] = json!("en");
    client[15] = json!(67);
    client[16] = json!(version);
    json!([[client], tokens])
}

/// The mix's playlist id in the answer: the playlist page it opens,
/// "VLRDAT…".
fn mix_id(answer: &Value) -> Option<String> {
    match answer {
        Value::String(s) => s.strip_prefix("VL").filter(|id| id.starts_with("RDAT")).map(str::to_string),
        Value::Array(list) => list.iter().find_map(mix_id),
        Value::Object(map) => map.values().find_map(mix_id),
        _ => None,
    }
}

/// The artist a mix mostly plays, from `next`'s queue: the name, and the
/// channel, of the first artist of most songs.
fn main_artist(answer: &Value) -> Option<(String, Option<String>)> {
    let mut counts: HashMap<(String, Option<String>), usize> = HashMap::new();
    let contents = find(answer, "playlistPanelRenderer")?.get("contents")?.as_array()?;
    for item in contents {
        let Some(run) = item.pointer("/playlistPanelVideoRenderer/longBylineText/runs/0") else { continue };
        let name = run["text"].as_str().unwrap_or("").to_string();
        let channel = run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str).map(str::to_string);
        if !name.is_empty() {
            *counts.entry((name, channel)).or_default() += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(artist, _)| artist)
}

impl Client {
    /// The artists the Mix page suggests for this account, named. Names not
    /// kept yet are found (two requests each, some at once), so the first
    /// time takes a few seconds. Blocks.
    pub fn mix_artists(&self) -> Result<Vec<MixArtist>, String> {
        let answer = self.post("browse", json!({"browseId": "FEmusic_radio_builder"}))?;
        let forms = page_forms(&answer);
        let codes: Vec<String> = forms.iter().map(|(c, _)| c.clone()).collect();
        if codes.is_empty() {
            return Err("YouTube Music has no artists to mix".into());
        }
        let mut known = kept();
        let missing: Vec<String> = codes.iter().filter(|c| !known.contains_key(*c)).cloned().collect();
        if !missing.is_empty() {
            let found: Vec<MixArtist> = std::thread::scope(|scope| {
                let workers: Vec<_> = missing
                    .chunks(missing.len().div_ceil(6))
                    .map(|chunk| scope.spawn(move || chunk.iter().filter_map(|code| self.name_artist(code)).collect::<Vec<_>>()))
                    .collect();
                workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
            });
            for artist in found {
                known.insert(artist.code.clone(), artist);
            }
            keep(&known);
        }
        // An artist whose mix plays mostly someone else gets their name: shown
        // once, as the first of them.
        let mut seen = std::collections::HashSet::new();
        Ok(forms
            .into_iter()
            .filter_map(|(code, styles)| known.get(&code).cloned().map(|a| MixArtist { styles, ..a }))
            .filter(|a| seen.insert(a.channel_id.clone().unwrap_or_else(|| a.name.clone())))
            .collect())
    }

    /// Names an artist from their Popular mix, and finds their picture.
    fn name_artist(&self, code: &str) -> Option<MixArtist> {
        let answer = self
            .post(
                "next",
                json!({"playlistId": format!("RDATpYa{code}E"), "enablePersistentPlaylistPanel": true, "isAudioOnly": true}),
            )
            .ok()?;
        let (name, channel_id) = main_artist(&answer)?;
        let thumb = channel_id
            .as_deref()
            .and_then(|id| self.browse(id, None).ok())
            .and_then(|page| page.header.map(|h| h.thumb))
            .unwrap_or_default();
        Some(MixArtist { code: code.to_string(), name, channel_id, thumb, styles: Vec::new() })
    }

    /// Makes a mix of `artists` with `styles` (codes from `DISCOVERY` and
    /// `FILTERS`; none for YouTube Music's own blend), and gives its
    /// playlist id, which plays as any mix does. Blocks.
    pub fn make_mix(&self, artists: &[MixArtist], styles: &[&str]) -> Result<String, String> {
        if artists.is_empty() {
            return Err("Pick an artist first".into());
        }
        let styles: Vec<&str> = styles.iter().copied().filter(|s| !s.is_empty()).collect();
        let body = request(crate::innertube::CLIENT_VERSION, &tokens(artists, &styles));
        let (status, _, bytes) =
            self.post_raw("music/radio_availability", "application/json+protobuf", body.to_string().as_bytes())?;
        // Not every artist has every mood: YouTube Music refuses those.
        if status == 400 && !styles.is_empty() {
            return Err("YouTube Music has no mix like that for these artists. Try another filter.".into());
        }
        if status != 200 {
            return Err(format!("YouTube Music answered with HTTP {status}"));
        }
        let answer: Value = serde_json::from_slice(&bytes).map_err(|e| format!("Bad response: {e}"))?;
        mix_id(&answer).ok_or_else(|| "YouTube Music couldn't make that mix".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(code: &str, styles: &[&str]) -> MixArtist {
        MixArtist {
            code: code.into(),
            name: String::new(),
            channel_id: None,
            thumb: String::new(),
            styles: styles.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn each_artist_carries_the_styles_it_offers() {
        let six = artist("11fszlh6tq", &["iX", "pY", "mY"]);
        let billie = artist("0mgcr", &["iX", "pY"]);
        assert_eq!(tokens(&[six.clone(), billie.clone()], &[]), vec!["RDATa11fszlh6tqE", "RDATa0mgcrE"]);
        assert_eq!(tokens(&[six, billie], &["iX", "mY"]), vec!["RDATiXa11fszlh6tqE", "RDATmYa11fszlh6tqE", "RDATiXa0mgcrE"]);
    }

    #[test]
    fn reads_the_mix_id_and_form_codes() {
        let answer = json!([[null, "x"], ["RDATiXa0120rzI012vnvE", [null, "t", {"1": [[null, "t", {"2": [null, "VLRDATiXa0120rzI012vnvE"]}]]}]]]);
        assert_eq!(mix_id(&answer).as_deref(), Some("RDATiXa0120rzI012vnvE"));
        assert_eq!(form_code("EgxSREFUYTA0NGN5eEUgkAEoAQ==").as_deref(), Some("044cyx"));
    }

    #[test]
    fn the_request_is_positional() {
        let body = request("1.2", &["RDATa1E".into()]);
        assert_eq!(body[0][0][15], json!(67));
        assert_eq!(body[1][0], json!("RDATa1E"));
    }
}
