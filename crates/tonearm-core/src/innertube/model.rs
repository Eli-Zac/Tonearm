//! Plain data types the rest of the app works with.

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Song,
    Album,
    Artist,
    Playlist,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub thumb: String,
    pub duration: String,
    pub video_id: Option<String>,
    pub playlist_id: Option<String>,
    pub browse_id: Option<String>,
    pub params: Option<String>,
    /// The artists named in the subtitle, with the browse id of their
    /// page when the subtitle links to one.
    pub artists: Vec<(String, Option<String>)>,
    /// The album named in the subtitle: its name and browse id.
    pub album: Option<(String, String)>,
    /// A song's place in a playlist, which removing it from there needs.
    pub set_video_id: Option<String>,
    /// An album or playlist that can be saved to the library: the playlist
    /// behind it, and whether it is saved already.
    pub library: Option<(String, bool)>,
    /// Marked explicit by YouTube Music.
    pub explicit: bool,
    /// On a chart, how the song's place moved since the last one.
    pub trend: Trend,
    /// A mood or genre button's colour (0xAARRGGBB), as YouTube Music
    /// stripes it. Only those buttons have one.
    pub color: Option<u32>,
    /// On a collaborative playlist: who added the song (their avatars'
    /// links), and its vote while voting is on.
    pub added_by: Vec<String>,
    /// Their names, in the same order (empty where none came).
    pub added_by_names: Vec<String>,
    /// What each did, as the service words it ("Listened to this
    /// artist" in a Spotify Blend); empty where it didn't say.
    pub added_by_notes: Vec<String>,
    pub vote: Option<Vote>,
    /// A song on an upcoming release that isn't out yet: shown greyed,
    /// and nothing to play.
    pub unreleased: bool,
    /// Listed on an artist's own page, where its card needn't name them
    /// (`card_line`). Not kept with a saved item.
    pub on_artist: bool,
    /// Why it was picked for you, as YouTube Music's app words it under a
    /// daily discover card: "Sounds like Rendezvous by Don Toliver".
    pub because: String,
    /// A podcast episode on its show's page, drawn as Spotify draws one:
    /// its description under the title, then its date and length.
    pub episode: bool,
    /// The episode's description, on one line (the rows cut it to two).
    pub about: String,
}

impl Item {
    /// Who added it, by name, or by picture where no name came.
    pub fn adders(&self) -> impl Iterator<Item = &str> {
        self.added_by.iter().enumerate().map(|(n, picture)| {
            self.added_by_names.get(n).filter(|name| !name.is_empty()).unwrap_or(picture).as_str()
        })
    }

    /// YouTube Music's count of its plays, as its line has it: "10M plays".
    pub fn plays(&self) -> Option<&str> {
        self.subtitle.split(" \u{2022} ").map(str::trim).find(|part| part.ends_with(" plays"))
    }

    /// Its line without the count of its plays, for a list that shows that
    /// in a column of its own.
    pub fn line_without_plays(&self) -> String {
        let parts: Vec<&str> = self.subtitle.split(" \u{2022} ").filter(|part| !part.trim().ends_with(" plays")).collect();
        parts.join(" \u{2022} ")
    }

    /// Its artists as every song line shows them, YouTube Music's way:
    /// "Selena Gomez, benny blanco & The Marías". Empty when none are named.
    pub fn artist_line(&self) -> String {
        match self.artists.as_slice() {
            [] => String::new(),
            [(only, _)] => only.clone(),
            [rest @ .., (last, _)] => {
                let rest: Vec<&str> = rest.iter().map(|(name, _)| name.as_str()).collect();
                format!("{} & {last}", rest.join(", "))
            }
        }
    }

    /// An episode's line under its description: "1.9K views • Aug 31,
    /// 2019 • 44 min".
    pub fn episode_line(&self) -> String {
        self.subtitle
            .split(" • ")
            .filter(|p| *p != "Episode")
            .chain(Some(self.duration.as_str()))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" • ")
    }
}

/// A song's vote on a collaborative playlist: its count, how this user
/// voted, and the tokens that cast or take back each vote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vote {
    pub votes: i64,
    pub mine: VoteMine,
    pub up: String,
    pub up_undo: String,
    pub down: String,
    pub down_undo: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoteMine {
    #[default]
    None,
    Up,
    Down,
}

impl Vote {
    /// The feedback token for pressing up (`up` true) or down: casting
    /// that vote, or taking it back when it is the one cast.
    pub fn token(&self, up: bool) -> &str {
        match (up, self.mine) {
            (true, VoteMine::Up) => &self.up_undo,
            (true, _) => &self.up,
            (false, VoteMine::Down) => &self.down_undo,
            (false, _) => &self.down,
        }
    }

    /// The vote as it stands once up (`up` true) or down is pressed, shown
    /// at once while the request goes.
    pub fn pressed(&self, up: bool) -> Vote {
        let before = match self.mine {
            VoteMine::Up => 1,
            VoteMine::Down => -1,
            VoteMine::None => 0,
        };
        let mine = match (up, self.mine) {
            (true, VoteMine::Up) | (false, VoteMine::Down) => VoteMine::None,
            (true, _) => VoteMine::Up,
            (false, _) => VoteMine::Down,
        };
        let after = match mine {
            VoteMine::Up => 1,
            VoteMine::Down => -1,
            VoteMine::None => 0,
        };
        Vote { votes: self.votes - before + after, mine, ..self.clone() }
    }
}

/// A chart song's move, as YouTube Music marks it beside the rank.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trend {
    /// Not on a chart.
    #[default]
    None,
    Up,
    Down,
    Same,
}

impl Item {
    pub fn duration_secs(&self) -> f32 {
        crate::words::clock_parse(&self.duration).unwrap_or(0) as f32
    }

    /// The artist and album links as JSON, for the files that keep items.
    pub fn links_json(&self) -> (Value, Value) {
        let artists: Vec<Value> = self
            .artists
            .iter()
            .map(|(name, id)| json!([name, id]))
            .collect();
        let album = match &self.album {
            Some((name, id)) => json!([name, id]),
            None => Value::Null,
        };
        (Value::Array(artists), album)
    }

    /// Reads what `links_json` wrote. Files from before the links existed
    /// have neither key, which reads as no links.
    pub fn artists_from_json(v: Option<&Value>) -> Vec<(String, Option<String>)> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let name = a.get(0)?.as_str()?.to_string();
                Some((name, a.get(1).and_then(Value::as_str).map(str::to_string)))
            })
            .collect()
    }

    pub fn album_from_json(v: Option<&Value>) -> Option<(String, String)> {
        let a = v?;
        Some((a.get(0)?.as_str()?.to_string(), a.get(1)?.as_str()?.to_string()))
    }

    /// The whole item as JSON, for the files that keep items.
    pub fn to_json(&self) -> Value {
        let (artist_links, album) = self.links_json();
        json!({
            "kind": self.kind.name(),
            "title": self.title,
            "subtitle": self.subtitle,
            "thumb": self.thumb,
            "duration": self.duration,
            "video": self.video_id,
            "playlist": self.playlist_id,
            "browse": self.browse_id,
            "params": self.params,
            "artist_links": artist_links,
            "album": album,
            "explicit": self.explicit,
        })
    }

    /// Reads back what `to_json` wrote. Missing fields come back empty.
    pub fn from_json(e: &Value) -> Item {
        let s = |k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
        Item {
            kind: Kind::from_name(&s("kind").unwrap_or_default()),
            title: s("title").unwrap_or_default(),
            subtitle: s("subtitle").unwrap_or_default(),
            thumb: s("thumb").unwrap_or_default(),
            duration: s("duration").unwrap_or_default(),
            video_id: s("video"),
            playlist_id: s("playlist"),
            browse_id: s("browse").map(|id| artist_page(&id)),
            params: s("params"),
            artists: Item::artists_from_json(e.get("artist_links")),
            album: Item::album_from_json(e.get("album")),
            explicit: e.get("explicit").and_then(Value::as_bool).unwrap_or(false),
            ..Item::default()
        }
    }
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Song => "song",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Playlist => "playlist",
            Kind::Other => "other",
        }
    }

    pub fn from_name(name: &str) -> Kind {
        match name {
            "song" => Kind::Song,
            "album" => Kind::Album,
            "artist" => Kind::Artist,
            "playlist" => Kind::Playlist,
            _ => Kind::Other,
        }
    }
}

/// What a detail page is about. Picks its layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageKind {
    Artist,
    Album,
    Single,
    Playlist,
    Podcast,
    Profile,
    #[default]
    Other,
}

/// A Tonearm mix's header (docs/tonearm-dj.md, "The cover: strips"):
/// the line above the title, the number on the art, and the art's three
/// strips, which the page slides up and down over the deep colour.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DjHeader {
    /// "TONEARM MIX • BEDROOM POP".
    pub eyebrow: String,
    /// "01", or "Radio".
    pub number: String,
    /// `file:` links, each 15% taller than it shows. Empty until drawn:
    /// the still cover shows.
    pub strips: Vec<String>,
    /// "#rrggbb", behind and between the strips.
    pub deep: String,
}

/// The top of an artist, album or playlist page.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub kind: PageKind,
    /// "Album", "EP", "Playlist" and so on.
    pub label: String,
    pub title: String,
    /// The artist or owner.
    pub byline: String,
    pub byline_browse_id: Option<String>,
    /// "2013 • 13 songs • 1 hour, 14 minutes", or the audience of an artist.
    pub meta: String,
    pub about: String,
    /// Square art, or the wide banner of an artist.
    pub thumb: String,
    pub banner: bool,
    /// Some when the page has a subscribe button, with the channel it follows.
    pub subscribed: Option<bool>,
    pub channel_id: Option<String>,
    /// Some when the page can be saved to the library.
    pub liked: Option<bool>,
    /// The playlist behind an album or playlist, for saving it.
    pub playlist_id: Option<String>,
    /// A playlist of the user's own, which they can rename, delete and
    /// take songs out of.
    pub editable: bool,
    /// The artist's shuffle and radio, as YouTube Music starts them.
    pub shuffle: Option<Item>,
    pub radio: Option<Item>,
    /// A collaborative playlist: its members' avatars, in place of the
    /// owner's name. Empty for any other page.
    pub members: Vec<String>,
    /// Who a playlist made for some people is for: a Spotify Blend's
    /// listeners, or the faces on a YouTube Music Taste match. Their
    /// avatars, shown under the title. Empty for any other page.
    pub listeners: Vec<String>,
    /// The owner may change who votes: 1 everyone, 2 collaborators only,
    /// 3 no one. None when the playlist has no voting to set.
    pub vote_permission: Option<u8>,
    /// The owner's own collaborative settings (the Collaborate panel) can be
    /// opened from this page.
    pub collaboration_settings: bool,
    /// Who can see the user's own playlist, from its edit header: 0 public,
    /// 1 unlisted, 2 private. None for any other page.
    pub privacy: Option<u8>,
    /// A release not out yet: when it comes out here, in milliseconds
    /// since 1970, which the page counts down to (see `upcoming`).
    pub release_at: Option<i64>,
    /// Some for a Tonearm mix.
    pub dj: Option<DjHeader>,
}

#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub title: String,
    /// Horizontal row of cards when true, vertical list when false.
    pub carousel: bool,
    /// How a carousel draws its items.
    pub layout: Layout,
    pub items: Vec<Item>,
    /// The page behind "Show all": browse id and params.
    pub more: Option<(String, Option<String>)>,
}

/// How a carousel draws its items, as YouTube Music does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    /// Square cards.
    #[default]
    Cards,
    /// Song rows four to a column, such as "Song mixes" and "Quick picks".
    Grid,
    /// Wide 16:9 cards, such as "Music videos for you".
    Wide,
    /// Big square cards, nearly the width of the screen, the title over the
    /// art: "Your daily discover".
    Feature,
    /// Square cards wrapped onto as many lines as they need, as a page
    /// that is one row of cards draws them. Library's own grid keeps this
    /// under the row of Spotify playlists.
    Wrapped,
}

/// A chip over Home, such as "Relax" or "Workout": Home again, picked for
/// that mood.
#[derive(Clone, Debug, Default)]
pub struct Chip {
    pub title: String,
    pub browse_id: String,
    pub params: Option<String>,
    /// The chip this page was opened with.
    pub selected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub title: String,
    pub subtitle: String,
    pub thumb: String,
    pub shelves: Vec<Shelf>,
    /// Home's mood chips. Empty on other pages.
    pub chips: Vec<Chip>,
    /// The picture behind the top of Home, one for each chip, as YouTube
    /// Music's own app shows it. Empty elsewhere.
    pub background: String,
    pub continuation: Option<String>,
    /// Only artist, album and playlist pages have one.
    pub header: Option<Header>,
}

/// The artist's own page for a link to them in the library. YouTube's
/// library lists an artist as `MPLA` before their channel id, a page that
/// is their artist page all the same, which then offered "Go to artist"
/// to the page it already was. Other ids are as they come.
pub fn artist_page(id: &str) -> String {
    match id.strip_prefix("MPLA") {
        Some(channel) if channel.starts_with("UC") => channel.to_string(),
        _ => id.to_string(),
    }
}
