//! Where else an artist is: the links they put on their own YouTube
//! channel, and what Wikidata has for that very channel where those leave
//! gaps. Never looked up by name, which finds another artist of that name.

use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// The sites linked to, in the order they are shown.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Site {
    Website,
    Instagram,
    TikTok,
    X,
    Facebook,
    YouTube,
    SoundCloud,
    Spotify,
    AppleMusic,
}

impl Site {
    pub fn name(self) -> &'static str {
        match self {
            Site::Website => "Website",
            Site::Instagram => "Instagram",
            Site::TikTok => "TikTok",
            Site::X => "X",
            Site::Facebook => "Facebook",
            Site::YouTube => "YouTube",
            Site::SoundCloud => "SoundCloud",
            Site::Spotify => "Spotify",
            Site::AppleMusic => "Apple Music",
        }
    }

    /// The site a link goes to, by its host alone.
    fn of(host: &str) -> Option<Site> {
        let on = |site: &str| host == site || host.strip_suffix(site).is_some_and(|sub| sub.ends_with('.'));
        [
            ("instagram.com", Site::Instagram),
            ("tiktok.com", Site::TikTok),
            ("twitter.com", Site::X),
            ("x.com", Site::X),
            ("facebook.com", Site::Facebook),
            ("soundcloud.com", Site::SoundCloud),
            ("open.spotify.com", Site::Spotify),
            ("music.apple.com", Site::AppleMusic),
            ("itunes.apple.com", Site::AppleMusic),
        ]
        .into_iter()
        .find_map(|(known, site)| on(known).then_some(site))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub site: Site,
    pub url: String,
}

static KNOWN: Mutex<Option<HashMap<String, Vec<Link>>>> = Mutex::new(None);

/// The links found for a channel since the app started, if it was looked up.
pub fn known(channel: &str) -> Option<Vec<Link>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(channel).cloned()
}

/// An artist's links, by the channel their page follows
/// (`Header::channel_id`). Empty when they have none. Blocks.
pub fn fetch(channel: &str) -> Vec<Link> {
    if let Some(links) = known(channel) {
        return links;
    }
    let (own, listed) = std::thread::scope(|scope| {
        let listed = scope.spawn(|| wikidata(channel));
        (on_channel(channel), listed.join().unwrap_or_else(|_| Err(String::new())))
    });
    let whole = own.is_ok() && listed.is_ok();
    let links = together(own.unwrap_or_default(), listed.unwrap_or_default());
    // One that couldn't be asked is asked again next time.
    if whole {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(channel.into(), links.clone());
    }
    links
}

/// One link a site, the artist's own before Wikidata's.
fn together(own: Vec<Link>, listed: Vec<Link>) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    for link in own.into_iter().chain(listed) {
        if !links.iter().any(|l| l.site == link.site) {
            links.push(link);
        }
    }
    links.sort_by_key(|l| l.site);
    links
}

/// A link as written on a channel ("instagram.com/wisp"), to a site known
/// here; shops, new releases and the like are left out.
fn read(written: &str) -> Option<Link> {
    let bare = written.trim().trim_start_matches("https://").trim_start_matches("http://");
    // What follows a `?` only says where the link was copied from.
    let bare = bare.split(['?', '#']).next()?.trim_end_matches('/');
    let (host, path) = bare.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let site = Site::of(&host).filter(|_| !path.is_empty() && !path.contains(char::is_whitespace))?;
    Some(Link { site, url: format!("https://{host}/{path}") })
}

fn walk<'a>(v: &'a Value, key: &str, found: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            for (name, child) in map {
                if name == key {
                    found.push(child);
                }
                walk(child, key, found);
            }
        }
        Value::Array(list) => list.iter().for_each(|child| walk(child, key, found)),
        _ => {}
    }
}

fn all<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    let mut found = Vec::new();
    walk(v, key, &mut found);
    found
}

/// The links on the channel itself, which its header opens a list of, and
/// the channel. None for a channel YouTube made up for the artist.
fn on_channel(channel: &str) -> Result<Vec<Link>, String> {
    let ask = |body| Client::public().post_youtube("browse", body);
    let page = ask(json!({ "browseId": channel }))?;
    if page["metadata"]["channelMetadataRenderer"]["title"].as_str().is_none_or(|t| t.ends_with(" - Topic")) {
        return Ok(Vec::new());
    }
    let mut links = vec![Link { site: Site::YouTube, url: format!("https://www.youtube.com/channel/{channel}") }];
    // The header's lists: its links and its description, the same one.
    let list = all(&page["header"], "continuationCommand").into_iter().find_map(|c| c["token"].as_str());
    if let Some(token) = list {
        let list = ask(json!({ "continuation": token }))?;
        let written = all(&list, "channelExternalLinkViewModel");
        links.extend(written.iter().filter_map(|l| read(l["link"]["content"].as_str()?)));
    }
    Ok(links)
}

/// Wikidata's links of whoever has this YouTube channel.
fn wikidata(channel: &str) -> Result<Vec<Link>, String> {
    let http = crate::innertube::agent(Duration::from_secs(10));
    let ask = |params: &[(&str, &str)]| -> Result<Value, String> {
        let request = http.get("https://www.wikidata.org/w/api.php").set("User-Agent", "Tonearm").query("format", "json");
        let request = params.iter().fold(request, |r, (name, value)| r.query(name, value));
        request.call().map_err(|e| e.to_string())?.into_json().map_err(|e| e.to_string())
    };
    let search = format!("haswbstatement:P2397={channel}");
    let found = ask(&[("action", "query"), ("list", "search"), ("srsearch", &search)])?;
    let Some(id) = found["query"]["search"][0]["title"].as_str() else { return Ok(Vec::new()) };
    let entity = ask(&[("action", "wbgetentities"), ("props", "claims"), ("ids", id)])?;
    Ok(listed(&entity["entities"][id]["claims"]))
}

fn listed(claims: &Value) -> Vec<Link> {
    // The one marked best, else the first that still holds.
    let value = |property: &str| {
        let all = claims[property].as_array()?;
        let one = all.iter().find(|c| c["rank"] == "preferred").or_else(|| all.iter().find(|c| c["rank"] != "deprecated"))?;
        one["mainsnak"]["datavalue"]["value"].as_str()
    };
    let site = value("P856").filter(|url| url.starts_with("https://") || url.starts_with("http://"));
    let mut links: Vec<Link> = site.map(|url| Link { site: Site::Website, url: url.into() }).into_iter().collect();
    let pages = [
        ("P2003", "instagram.com/"),
        ("P7085", "tiktok.com/@"),
        ("P2002", "x.com/"),
        ("P2013", "facebook.com/"),
        ("P3040", "soundcloud.com/"),
        ("P1902", "open.spotify.com/artist/"),
        ("P2850", "music.apple.com/artist/"),
    ];
    links.extend(pages.iter().filter_map(|(property, at)| read(&format!("{at}{}", value(property)?))));
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channels_links_are_read_by_their_host() {
        let link = |written| read(written).map(|l| (l.site, l.url));
        assert_eq!(link("instagram.com/dontoliver"), Some((Site::Instagram, "https://instagram.com/dontoliver".into())));
        assert_eq!(
            link("open.spotify.com/artist/4Gso3d4CscCijv0lmajZWs?si=oTFBBPcLSuePpHBq51c7Ag"),
            Some((Site::Spotify, "https://open.spotify.com/artist/4Gso3d4CscCijv0lmajZWs".into()))
        );
        assert_eq!(link("https://www.TikTok.com/@wisp/"), Some((Site::TikTok, "https://www.tiktok.com/@wisp".into())));
        // A shop, a release, a site only named like one, and no page at all.
        for other in ["dontoliver.com", "wisp.lnk.to/ifnotwinter", "notinstagram.com/wisp", "instagram.com.example.org/wisp", "x.com"] {
            assert_eq!(link(other), None, "{other}");
        }
    }

    #[test]
    fn wikidata_fills_the_gaps_and_the_artists_own_lead() {
        let claim = |rank: &str, value: &str| json!({ "rank": rank, "mainsnak": { "datavalue": { "value": value } } });
        let claims = json!({
            "P856": [claim("normal", "https://dontoliver.com")],
            "P2003": [claim("normal", "old"), claim("preferred", "listed")],
            "P2002": [claim("deprecated", "gone")],
        });
        let own = vec![read("instagram.com/own").unwrap()];
        let links = together(own, listed(&claims));
        let urls: Vec<_> = links.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(urls, ["https://dontoliver.com", "https://instagram.com/own"]);
        assert_eq!(listed(&claims)[1].url, "https://instagram.com/listed");
        assert!(listed(&Value::Null).is_empty());
    }

    /// Asks YouTube and Wikidata: `cargo test artist_links -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live() {
        for channel in ["UCgT01FILdWB9BsXBXKjpQ7A", "UCLiRMyj2UOhPLXQciIe6q7Q", "UCjFEF43RfwXUu1rwXxm4eZQ", "UCBMfQroopt4mMzegu7-71jw"] {
            let links = fetch(channel);
            println!("{channel}: {:?}", links.iter().map(|l| (l.site.name(), &l.url)).collect::<Vec<_>>());
        }
    }
}
