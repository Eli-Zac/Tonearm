//! Tonearm Mixes' scenes (docs/tonearm-dj.md): the artists you play, grouped
//! into sounds that listeners treat as one, by YouTube Music's related
//! artists ("Fans might also like") and Last.fm's tags, each named after
//! its tags. What is known of an artist is kept on the device for a month.

use crate::history::fold;
use crate::innertube::model::Kind;
use crate::innertube::Client;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Where what is known of artists is kept.
const FILE: &str = "dj-artists";
/// Days before an artist's related artists and tags are fetched again.
const FRESH_DAYS: u64 = 30;
/// Two groups of artists this alike, on average, become one scene.
const ALIKE: f32 = 0.3;

/// What Tonearm Mixes knows of an artist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Artist {
    /// As written.
    pub name: String,
    pub id: Option<String>,
    /// The artist's photo on YouTube Music.
    pub photo: String,
    /// Related artists, folded names.
    pub related: Vec<String>,
    /// Last.fm tags, folded, each 0 to 1.
    pub tags: Vec<(String, f32)>,
    /// When it was fetched, unix seconds.
    pub at: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn artist_json(a: &Artist) -> Value {
    json!({
        "name": a.name, "id": a.id, "photo": a.photo, "related": a.related,
        "tags": a.tags.iter().map(|(t, w)| json!([t, w])).collect::<Vec<_>>(), "at": a.at,
    })
}

fn artist_from(v: &Value) -> Option<Artist> {
    Some(Artist {
        name: v["name"].as_str()?.into(),
        id: v["id"].as_str().map(str::to_string),
        photo: v["photo"].as_str().unwrap_or_default().into(),
        related: v["related"].as_array().into_iter().flatten().filter_map(|r| r.as_str().map(str::to_string)).collect(),
        tags: v["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| Some((t[0].as_str()?.to_string(), t[1].as_f64()? as f32)))
            .collect(),
        at: v["at"].as_u64().unwrap_or(0),
    })
}

static KNOWN: Mutex<Option<HashMap<String, Artist>>> = Mutex::new(None);

/// What is known of artists, by folded name.
pub fn known() -> HashMap<String, Artist> {
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known
        .get_or_insert_with(|| {
            let text = crate::store::load(FILE).unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or_default();
            v.as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, a)| Some((k.clone(), artist_from(a)?)))
                .collect()
        })
        .clone()
}

fn remember(found: Vec<(String, Artist)>) {
    if found.is_empty() {
        return;
    }
    let mut all = known();
    all.extend(found);
    let text = Value::Object(all.iter().map(|(k, a)| (k.clone(), artist_json(a))).collect()).to_string();
    let _ = crate::store::save(FILE, &text);
    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(all);
}

/// Makes sure the artists (written name and page, if known) have fresh
/// related artists and tags, fetching the missing a few at a time.
/// Blocks: a page and a Last.fm call for each one missing.
pub fn ensure(client: &Client, artists: &[(String, Option<String>)]) -> HashMap<String, Artist> {
    ensure_counting(client, artists, &|_, _| {})
}

/// As `ensure`, telling `on` how many artists of how many to fetch are
/// done: (0, all) first, then after each few.
pub fn ensure_counting(client: &Client, artists: &[(String, Option<String>)], on: &dyn Fn(usize, usize)) -> HashMap<String, Artist> {
    let have = known();
    let stale = now().saturating_sub(FRESH_DAYS * 86_400);
    let no_faces = faces().is_empty();
    let missing: Vec<&(String, Option<String>)> = artists
        .iter()
        .filter(|(name, id)| match have.get(&fold(name)) {
            // Known without a page, and now there is one: fetched again.
            // Before round pictures were kept, all of them, for those.
            Some(a) => a.at < stale || (a.id.is_none() && id.is_some()) || (no_faces && id.is_some()),
            None => true,
        })
        .collect();
    let key = crate::services::Settings::load().lastfm_keys().0.to_string();
    let http = crate::innertube::agent(std::time::Duration::from_secs(15));
    let mut found = Vec::new();
    let mut faces = Vec::new();
    on(0, missing.len());
    for (n, chunk) in missing.chunks(4).enumerate() {
        let got: Vec<(String, (Artist, Vec<(String, String)>))> = std::thread::scope(|scope| {
            let jobs: Vec<_> = chunk
                .iter()
                .map(|(name, id)| {
                    let (http, key) = (&http, &key);
                    scope.spawn(move || (fold(name), fetch(client, http, key, name, id.as_deref())))
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        for (name, (artist, seen)) in got {
            faces.extend(seen);
            found.push((name, artist));
        }
        on((n * 4 + chunk.len()).min(missing.len()), missing.len());
        // Last.fm asks for no more than a few calls a second.
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    remember(found);
    remember_faces(faces);
    known()
}

/// Where artists' round pictures are kept: YouTube Music crops them on the
/// face, so a cover's strip cut from one shows the face.
const FACES_FILE: &str = "dj-faces";
static FACES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Artists' round pictures, by folded name: those seen among the related
/// artists of the artists fetched.
pub fn faces() -> HashMap<String, String> {
    FACES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(|| {
            let text = crate::store::load(FACES_FILE).unwrap_or_default();
            serde_json::from_str::<HashMap<String, String>>(&text).unwrap_or_default()
        })
        .clone()
}

fn remember_faces(seen: Vec<(String, String)>) {
    if seen.is_empty() {
        return;
    }
    let mut all = faces();
    all.extend(seen.into_iter().filter(|(_, url)| !url.is_empty()));
    let _ = crate::store::save(FACES_FILE, &json!(all).to_string());
    *FACES.lock().unwrap_or_else(|e| e.into_inner()) = Some(all);
}

/// Fetches one artist: their page's photo and "Fans might also like", and
/// their Last.fm tags, with the round pictures of the related artists.
/// Whatever fails is left empty.
fn fetch(client: &Client, http: &ureq::Agent, key: &str, name: &str, id: Option<&str>) -> (Artist, Vec<(String, String)>) {
    let mut seen = Vec::new();
    let mut artist = Artist { name: name.into(), id: id.map(str::to_string), at: now(), ..Artist::default() };
    if let Some(page) = id.and_then(|id| client.browse(id, None).ok()) {
        artist.photo = page.header.as_ref().map(|h| h.thumb.clone()).unwrap_or_default();
        artist.related = page
            .shelves
            .iter()
            .filter(|s| s.title.eq_ignore_ascii_case("Fans might also like"))
            .flat_map(|s| &s.items)
            .filter(|i| i.kind == Kind::Artist)
            .map(|i| {
                seen.push((fold(&i.title), i.thumb.clone()));
                fold(&i.title)
            })
            .collect();
    }
    artist.tags = lastfm_tags(http, key, name).unwrap_or_default();
    (artist, seen)
}

/// An artist's top Last.fm tags, folded, without the ones that say nothing
/// of the sound ("seen live", "female vocalists", countries).
fn lastfm_tags(http: &ureq::Agent, key: &str, name: &str) -> Option<Vec<(String, f32)>> {
    if key.is_empty() {
        return None;
    }
    let answer: Value = http
        .get("https://ws.audioscrobbler.com/2.0/")
        .query("method", "artist.gettoptags")
        .query("artist", name)
        .query("autocorrect", "1")
        .query("api_key", key)
        .query("format", "json")
        .call()
        .ok()?
        .into_json()
        .ok()?;
    let me = fold(name);
    let tags = answer["toptags"]["tag"]
        .as_array()?
        .iter()
        .filter_map(|t| {
            let count = t["count"].as_f64().or_else(|| t["count"].as_str()?.parse().ok())?;
            let tag = fold(t["name"].as_str()?);
            (count >= 5.0 && !says_nothing(&tag, &me)).then_some((tag, (count / 100.0) as f32))
        })
        .take(12)
        .collect();
    Some(tags)
}

/// A tag that says nothing of how an artist sounds.
fn says_nothing(tag: &str, artist: &str) -> bool {
    const NOTHING: [&str; 40] = [
        "seen live", "female vocalists", "male vocalists", "female vocalist", "male vocalist", "favorites", "favourites",
        "favorite", "favourite", "american", "british", "english", "canadian", "australian", "usa", "uk", "us",
        "swedish", "korean", "japanese", "french", "german", "irish", "scottish", "new zealand", "spotify", "all",
        "beautiful", "love", "awesome", "amazing", "cool", "chill", "sexy", "albums i own", "my music", "best",
        "female", "male", "under 2000 listeners",
    ];
    tag.is_empty()
        || tag == artist
        || NOTHING.contains(&tag)
        || tag.chars().any(|c| c.is_ascii_digit())
        || tag.contains("seen live")
        || tag.contains("favo")
        || tag.contains("listeners")
}

/// How alike two sets of tags are, 0 to 1.
pub fn cosine(a: &[(String, f32)], b: &[(String, f32)]) -> f32 {
    let dot: f32 = a.iter().filter_map(|(t, x)| b.iter().find(|(u, _)| u == t).map(|(_, y)| x * y)).sum();
    let norm = |v: &[(String, f32)]| v.iter().map(|(_, x)| x * x).sum::<f32>().sqrt();
    let n = norm(a) * norm(b);
    if n > 0.0 {
        dot / n
    } else {
        0.0
    }
}

/// How linked two artists are on YouTube Music: 1 if either is among the
/// other's related artists, less for sharing related artists.
fn linked(fa: &str, a: Option<&Artist>, fb: &str, b: Option<&Artist>) -> f32 {
    let (Some(a), Some(b)) = (a, b) else { return 0.0 };
    if a.related.iter().any(|r| r == fb) || b.related.iter().any(|r| r == fa) {
        return 1.0;
    }
    let shared = a.related.iter().filter(|r| b.related.contains(r)).count();
    match shared {
        0 => 0.0,
        1 => 0.25,
        _ => 0.5,
    }
}

/// How alike two artists are, 0 to 1.
pub fn alike(fa: &str, fb: &str, known: &HashMap<String, Artist>) -> f32 {
    let (a, b) = (known.get(fa), known.get(fb));
    let link = linked(fa, a, fb, b);
    match (a.map(|a| &a.tags), b.map(|b| &b.tags)) {
        (Some(ta), Some(tb)) if !ta.is_empty() && !tb.is_empty() => 0.6 * cosine(ta, tb) + 0.4 * link,
        _ => link,
    }
}

/// A scene: its artists (folded, most played first), its tags (most
/// telling first) and how much you play it.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub artists: Vec<String>,
    pub tags: Vec<(String, f32)>,
    pub weight: f32,
}

/// Groups `artists` (folded name, how much you play them) into scenes,
/// most played first: groups merge while they are alike on average.
pub fn group(artists: &[(String, f32)], known: &HashMap<String, Artist>) -> Vec<Scene> {
    let n = artists.len();
    let mut sim = vec![vec![0.0f32; n]; n];
    for i in 0..n {
        for j in i + 1..n {
            let s = alike(&artists[i].0, &artists[j].0, known);
            sim[i][j] = s;
            sim[j][i] = s;
        }
    }
    let mut groups: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    loop {
        let mut best: Option<(usize, usize, f32)> = None;
        for a in 0..groups.len() {
            for b in a + 1..groups.len() {
                let total: f32 = groups[a].iter().flat_map(|&i| groups[b].iter().map(move |&j| (i, j))).map(|(i, j)| sim[i][j]).sum();
                let average = total / (groups[a].len() * groups[b].len()) as f32;
                if best.is_none_or(|(_, _, s)| average > s) {
                    best = Some((a, b, average));
                }
            }
        }
        match best {
            Some((a, b, s)) if s >= ALIKE => {
                let merged = groups.remove(b);
                groups[a].extend(merged);
            }
            _ => break,
        }
    }
    let mut scenes: Vec<Scene> = groups
        .into_iter()
        .map(|mut members| {
            members.sort_by(|&a, &b| artists[b].1.total_cmp(&artists[a].1));
            let weight: f32 = members.iter().map(|&i| artists[i].1).sum();
            let mut tags: HashMap<String, f32> = HashMap::new();
            for &i in &members {
                for (t, w) in known.get(&artists[i].0).map(|a| a.tags.as_slice()).unwrap_or_default() {
                    *tags.entry(t.clone()).or_default() += w * artists[i].1 / weight.max(f32::EPSILON);
                }
            }
            let mut tags: Vec<(String, f32)> = tags.into_iter().collect();
            tags.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Scene { artists: members.iter().map(|&i| artists[i].0.clone()).collect(), tags, weight }
        })
        .collect();
    scenes.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    scenes
}

/// Whether a song by `artist` (folded) belongs in `scene`: one of its
/// artists, related to one of them, or tagged alike.
pub fn belongs(scene: &Scene, artist: &str, known: &HashMap<String, Artist>) -> bool {
    if scene.artists.iter().any(|a| a == artist) {
        return true;
    }
    let related = scene.artists.iter().any(|m| {
        known.get(m).is_some_and(|a| a.related.iter().any(|r| r == artist))
            || known.get(artist).is_some_and(|a| a.related.iter().any(|r| r == m))
    });
    related || known.get(artist).is_some_and(|a| !a.tags.is_empty() && cosine(&a.tags, &scene.tags) >= 0.35)
}

/// Tags too broad to name a scene when a narrower one is nearly as strong.
const BROAD: [&str; 9] = ["pop", "rock", "indie", "electronic", "alternative", "dance", "hip-hop", "hip hop", "rap"];

/// The scene's sound as a title: "Bedroom Pop", "Rap". None with no tags.
pub fn sound(scene: &Scene) -> Option<String> {
    let (first, w) = scene.tags.first()?;
    let pick = match scene.tags.get(1) {
        Some((second, w2)) if BROAD.contains(&first.as_str()) && !BROAD.contains(&second.as_str()) && *w2 >= w * 0.6 => second,
        _ => first,
    };
    Some(titled(pick))
}

/// A tag written as a title: "bedroom pop" is "Bedroom Pop", "rnb" "R&B".
pub fn titled(tag: &str) -> String {
    match tag {
        "rnb" | "r&b" | "r and b" => return "R&B".into(),
        "hip-hop" | "hip hop" | "hiphop" => return "Hip-Hop".into(),
        "edm" => return "EDM".into(),
        "dnb" | "drum and bass" | "drum n bass" => return "Drum & Bass".into(),
        "lo-fi" | "lofi" => return "Lo-Fi".into(),
        _ => {}
    }
    tag.split(' ')
        .map(|w| match w {
            "uk" | "us" | "idm" | "edm" => w.to_uppercase(),
            "and" | "n" | "of" => w.into(),
            _ => {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Each scene's colours: (deep, mid, light), as on its cover.
pub type Palette = (&'static str, &'static str, &'static str);

/// The scenes' colours, and the words in a scene's tags that call for each.
const PALETTES: [(Palette, &[&str]); 6] = [
    (("#24123f", "#b07ce0", "#f4b6d2"), &["bedroom", "dream", "indie pop", "shoegaze", "bubblegum", "art pop"]),
    (("#26070f", "#e0344a", "#ff8a6e"), &["rap", "hip", "trap", "drill", "grime"]),
    (("#062a33", "#2fb3c9", "#8ff0e0"), &["electronic", "house", "techno", "edm", "drum", "garage", "dance", "dubstep", "trance"]),
    (("#2b1606", "#e08a2c", "#ffd27a"), &["rock", "punk", "grunge", "metal", "emo", "alternative"]),
    (("#102a12", "#6fbf5a", "#d6f5a3"), &["folk", "acoustic", "country", "singer-songwriter", "americana"]),
    (("#0b1638", "#4f78e0", "#a9c8ff"), &["r&b", "rnb", "soul", "jazz", "lo-fi", "lofi", "neo"]),
];

/// Tonearm Radio's colours.
pub const RADIO_PALETTE: Palette = ("#3d0c1c", "#ff7a4f", "#ffc46b");

/// The colours of the scenes, in order: each the one its tags call for,
/// unless an earlier scene has it, then the first free.
pub fn palettes(scenes: &[&Scene]) -> Vec<Palette> {
    let mut taken: HashSet<usize> = HashSet::new();
    scenes
        .iter()
        .map(|scene| {
            let wanted = scene.tags.iter().take(4).find_map(|(t, _)| PALETTES.iter().position(|(_, words)| words.iter().any(|w| t.contains(w))));
            let at = wanted
                .filter(|p| !taken.contains(p))
                .or_else(|| (0..PALETTES.len()).find(|p| !taken.contains(p)))
                .or(wanted)
                .unwrap_or(0);
            taken.insert(at);
            PALETTES[at].0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(tags: &[(&str, f32)], related: &[&str]) -> Artist {
        Artist {
            name: "x".into(),
            tags: tags.iter().map(|(t, w)| (t.to_string(), *w)).collect(),
            related: related.iter().map(|r| r.to_string()).collect(),
            ..Artist::default()
        }
    }

    #[test]
    fn bedroom_pop_and_rap_are_two_scenes() {
        let known: HashMap<String, Artist> = [
            ("clairo", artist(&[("bedroom pop", 1.0), ("indie pop", 0.6)], &["faye webster"])),
            ("faye webster", artist(&[("indie pop", 1.0), ("bedroom pop", 0.5)], &["clairo"])),
            ("the marias", artist(&[("dream pop", 1.0), ("bedroom pop", 0.7)], &["clairo"])),
            ("don toliver", artist(&[("rap", 1.0), ("trap", 0.7)], &["travis scott"])),
            ("travis scott", artist(&[("rap", 1.0), ("hip-hop", 0.8), ("trap", 0.6)], &["don toliver"])),
        ]
        .into_iter()
        .map(|(k, a)| (k.to_string(), a))
        .collect();
        let artists: Vec<(String, f32)> = ["clairo", "don toliver", "faye webster", "travis scott", "the marias"]
            .iter()
            .enumerate()
            .map(|(n, a)| (a.to_string(), 10.0 - n as f32))
            .collect();
        let scenes = group(&artists, &known);
        assert_eq!(scenes.len(), 2);
        assert_eq!(scenes[0].artists, ["clairo", "faye webster", "the marias"]);
        assert_eq!(sound(&scenes[0]).as_deref(), Some("Bedroom Pop"));
        assert_eq!(scenes[1].artists, ["don toliver", "travis scott"]);
        assert_eq!(sound(&scenes[1]).as_deref(), Some("Trap"));
        assert!(belongs(&scenes[0], "the marias", &known));
        assert!(!belongs(&scenes[0], "travis scott", &known));
        let colours = palettes(&scenes.iter().collect::<Vec<_>>());
        assert_ne!(colours[0], colours[1]);
    }

    #[test]
    fn tags_that_say_nothing_go() {
        assert!(says_nothing("seen live", "clairo"));
        assert!(says_nothing("2010s", "clairo"));
        assert!(says_nothing("clairo", "clairo"));
        assert!(!says_nothing("bedroom pop", "clairo"));
        assert_eq!(titled("bedroom pop"), "Bedroom Pop");
        assert_eq!(titled("uk garage"), "UK Garage");
        assert_eq!(titled("rnb"), "R&B");
    }
}
