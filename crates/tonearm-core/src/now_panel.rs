//! What Now playing's panel shows of a song past its lyrics: the artist and
//! the credits. Each is kept once found, so [`prepare`] can get the next
//! song's while this one plays and the panel has them as it starts.

use crate::innertube::model::{Header, Item, PageKind};
use crate::innertube::Client;
use crate::kept::Kept;
use crate::spotify::{self, Credit};
use crate::youtube_songs;

/// Credits shown before the card is opened, whose pictures are worth getting
/// ahead.
pub const CREDITS_SHOWN: usize = 3;

/// A song's first artist, as their page's header has them.
#[derive(Clone)]
pub struct Artist {
    /// Their page.
    pub id: String,
    pub header: Header,
}

#[derive(Clone)]
pub enum Credits {
    /// From Spotify, when it is signed in and has the song.
    People(Vec<Credit>),
    /// YouTube Music's own, a role and its names each.
    Lines(Vec<(String, String)>),
}

static ARTISTS: Kept<Artist> = Kept::new(40);
static CREDITS: Kept<Credits> = Kept::new(40);

/// By their page where the song links it: artists can share a name.
fn artist_key(item: &Item) -> Option<String> {
    let (name, id) = item.artists.first()?;
    Some(id.clone().unwrap_or_else(|| name.trim().to_lowercase()))
}

fn credits_key(video_id: &str, spotify: bool) -> String {
    format!("{video_id}{}", if spotify { " spotify" } else { "" })
}

/// The song's artist if already found.
pub fn artist_known(item: &Item) -> Option<Artist> {
    ARTISTS.get(&artist_key(item)?)
}

/// The song's first artist. Blocks.
pub fn artist(client: &Client, item: &Item) -> Option<Artist> {
    let (name, id) = item.artists.first()?;
    ARTISTS.get_or(&artist_key(item)?, || {
        let id = id.clone().or_else(|| youtube_songs::artist_named(client, name))?;
        let header = client.browse(&id, None).ok()?.header.filter(|header| header.kind == PageKind::Artist)?;
        Some(Artist { id, header })
    })
}

/// The user followed `channel`, or stopped.
pub fn followed(channel: &str, follow: bool) {
    ARTISTS.change(|artist| {
        if artist.header.channel_id.as_deref() == Some(channel) {
            artist.header.subscribed = Some(follow);
        }
    });
}

/// Another account signed in, or none: who is followed is theirs.
pub fn forget_artists() {
    ARTISTS.clear();
}

/// The song's credits if already found.
pub fn credits_known(item: &Item, cookie: &str) -> Option<Credits> {
    CREDITS.get(&credits_key(item.video_id.as_deref()?, !cookie.is_empty()))
}

/// The song's credits, from Spotify with its `cookie`, else YouTube Music.
/// Blocks.
pub fn credits(client: &Client, http: &ureq::Agent, cookie: &str, item: &Item) -> Option<Credits> {
    let video_id = item.video_id.as_deref()?;
    CREDITS.get_or(&credits_key(video_id, !cookie.is_empty()), || {
        if let Some(people) = spotify::credits_for(http, cookie, item) {
            return Some(Credits::People(people));
        }
        client.credits(video_id).ok().filter(|lines| !lines.is_empty()).map(Credits::Lines)
    })
}

/// The page the song itself links for the person called `name`, if they are
/// one of its artists.
pub fn page_of(item: &Item, name: &str) -> Option<String> {
    let same = |artist: &str| artist.trim().to_lowercase() == name.trim().to_lowercase();
    item.artists.iter().find(|(artist, _)| same(artist)).and_then(|(_, id)| id.clone())
}

/// Pictures the panel will draw for a song.
#[derive(Default)]
pub struct Pictures {
    pub artist: Option<String>,
    pub people: Vec<String>,
}

/// Finds all of it for the song up next. Blocks.
pub fn prepare(client: &Client, http: &ureq::Agent, cookie: &str, item: &Item) -> Pictures {
    let artist = artist(client, item).map(|artist| artist.header.thumb).filter(|thumb| !thumb.is_empty());
    let people = match credits(client, http, cookie, item) {
        Some(Credits::People(people)) => people
            .iter()
            .take(CREDITS_SHOWN)
            .filter_map(|person| youtube_songs::artist_picture(client, &person.name, page_of(item, &person.name).as_deref()))
            .collect(),
        _ => Vec::new(),
    };
    Pictures { artist, people }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(artists: &[(&str, Option<&str>)]) -> Item {
        Item {
            video_id: Some("panel-song".into()),
            artists: artists.iter().map(|(name, id)| (name.to_string(), id.map(str::to_string))).collect(),
            ..Item::default()
        }
    }

    #[test]
    fn an_artist_is_kept_by_page_and_followed_in_place() {
        let linked = song(&[("Wisp", Some("UC-panel"))]);
        assert_eq!(artist_key(&linked).as_deref(), Some("UC-panel"));
        assert_eq!(artist_key(&song(&[(" Wisp ", None)])).as_deref(), Some("wisp"));
        assert_eq!(artist_key(&song(&[])), None);

        let header = Header { channel_id: Some("panel-channel".into()), subscribed: Some(false), ..Header::default() };
        ARTISTS.get_or("UC-panel", || Some(Artist { id: "UC-panel".into(), header }));
        followed("panel-channel", true);
        assert_eq!(artist_known(&linked).unwrap().header.subscribed, Some(true));
    }

    #[test]
    fn signing_in_to_spotify_asks_for_credits_again() {
        let item = song(&[("Wisp", None)]);
        let lines = Credits::Lines(vec![("Performed by".into(), "Wisp".into())]);
        CREDITS.get_or(&credits_key("panel-song", false), || Some(lines));
        assert!(credits_known(&item, "").is_some());
        assert!(credits_known(&item, "cookie").is_none());
    }

    #[test]
    fn a_person_who_is_the_songs_artist_opens_the_page_it_links() {
        let item = song(&[("Wisp", Some("UC-panel")), ("Kraus", None)]);
        assert_eq!(page_of(&item, "wisp ").as_deref(), Some("UC-panel"));
        assert_eq!(page_of(&item, "Kraus"), None);
        assert_eq!(page_of(&item, "Someone else"), None);
    }
}
