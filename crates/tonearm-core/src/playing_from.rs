//! Where the queue playing came from, for the line at the top of Now
//! playing, as Spotify has it: "PLAYING FROM PLAYLIST" over the playlist's
//! name, "PLAYING FROM RADIO" over "Tour Radio". Both apps word it here: the
//! Android build shows both lines, the Windows build the name.

use crate::innertube::model::{Item, Kind};
use crate::store;

const KEY: &str = "playing-from";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayingFrom {
    /// "PLAYING FROM PLAYLIST", say.
    pub label: String,
    /// "Chill mix", say. Empty when all that is known is the key.
    pub name: String,
    /// The card or page it came from, by its id, so that one's play button
    /// pauses it rather than starting it over. Empty for a search's or a
    /// song's radio.
    pub key: String,
}

impl PlayingFrom {
    fn of(kind: &str, name: &str, key: &str) -> Self {
        let name = name.trim();
        if name.is_empty() {
            return Self::keyed(key);
        }
        let label = if kind.is_empty() { "PLAYING FROM".into() } else { format!("PLAYING FROM {kind}") };
        Self { label, name: name.into(), key: key.into() }
    }

    /// Only the key known: no line, but its play button follows.
    pub fn keyed(key: &str) -> Self {
        Self { key: key.into(), ..Self::default() }
    }

    /// The page with this id and title.
    pub fn page(id: &str, title: &str) -> Self {
        let starts = |with: &[&str]| with.iter().any(|w| id.starts_with(w));
        let kind = if id == crate::dj::live::ID {
            ""
        } else if starts(&["MPREb", "OLAK"]) {
            "ALBUM"
        } else if starts(&["UC", "MPLAUC"]) {
            "ARTIST"
        } else if id == "LM" || starts(&["VL", "PL", "RD", crate::spotify::PREFIX]) || crate::dj::is_dj(id) {
            "PLAYLIST"
        } else {
            ""
        };
        Self::of(kind, title, id)
    }

    /// A card played on its own: the album, artist or playlist, or a
    /// song's radio.
    pub fn item(item: &Item) -> Self {
        if item.kind == Kind::Song || item.video_id.is_some() {
            return Self::radio(&item.title);
        }
        let kind = match item.kind {
            Kind::Album => "ALBUM",
            Kind::Artist => "ARTIST",
            Kind::Playlist => "PLAYLIST",
            _ => "",
        };
        Self::of(kind, &item.title, &crate::history::key_of(item).unwrap_or_default())
    }

    /// The radio of the song or artist named.
    pub fn radio(name: &str) -> Self {
        let name = name.trim();
        if name.is_empty() { Self::default() } else { Self::of("RADIO", &format!("{name} Radio"), "") }
    }

    /// The artist `id`'s shuffle or radio, from the menu of `item`: their
    /// own card, or a song or album of theirs.
    pub fn artist(item: &Item, id: &str, shuffle: bool) -> Self {
        let named = item.artists.iter().find(|(_, artist)| artist.as_deref() == Some(id));
        let name = named.map_or(item.title.as_str(), |(name, _)| name);
        if shuffle { Self::page(id, name) } else { Self::radio(name) }
    }

    pub fn search(words: &str) -> Self {
        Self::of("SEARCH", &format!("\u{201c}{}\u{201d} in Search", words.trim()), "")
    }

    pub fn home() -> Self {
        Self::of("", "Home", "")
    }

    pub fn explore() -> Self {
        Self::of("", "Explore", "")
    }

    pub fn library() -> Self {
        Self::of("", "Your library", "")
    }

    pub fn with_key(self, key: &str) -> Self {
        Self { key: key.into(), ..self }
    }

    /// Past the list's end, on the radio added after it (issue #7):
    /// "BASED ON PLAYLIST" over the list's name.
    pub fn based_on(self) -> Self {
        let label = match self.label.strip_prefix("PLAYING FROM") {
            Some(rest) => format!("BASED ON{rest}"),
            None => self.label,
        };
        Self { label, ..self }
    }

    /// Kept with the queue, for the next start.
    pub fn save(&self) {
        store::save_soon(KEY, &self.to_json().to_string());
    }

    /// For the store, or for the device asked to play it.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "label": self.label, "name": self.name, "key": self.key })
    }

    pub fn from_json(v: &serde_json::Value) -> Self {
        let text = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        Self { label: text("label"), name: text("name"), key: text("key") }
    }

    /// The one saved with the queue last time.
    pub fn load() -> Self {
        store::load(KEY).map(|json| Self::parse(&json)).unwrap_or_default()
    }

    fn parse(json: &str) -> Self {
        Self::from_json(&serde_json::from_str(json).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(from: &PlayingFrom) -> (&str, &str, &str) {
        (&from.label, &from.name, &from.key)
    }

    #[test]
    fn a_song_names_its_radio() {
        let song = Item { kind: Kind::Song, title: "Tour".into(), video_id: Some("abc".into()), ..Item::default() };
        assert_eq!(line(&PlayingFrom::item(&song)), ("PLAYING FROM RADIO", "Tour Radio", ""));
    }

    #[test]
    fn a_page_and_its_card_say_the_same() {
        let card = Item { kind: Kind::Playlist, title: "Chill mix".into(), browse_id: Some("VLPL1".into()), ..Item::default() };
        assert_eq!(PlayingFrom::item(&card), PlayingFrom::page("VLPL1", "Chill mix"));
        assert_eq!(line(&PlayingFrom::page("MPREb_1", "NITROUS")), ("PLAYING FROM ALBUM", "NITROUS", "MPREb_1"));
        assert_eq!(line(&PlayingFrom::page("tonearm:downloads", "Downloads")), ("PLAYING FROM", "Downloads", "tonearm:downloads"));
    }

    #[test]
    fn a_page_with_no_title_keeps_its_key() {
        assert_eq!(PlayingFrom::page("VLPL1", " "), PlayingFrom::keyed("VLPL1"));
    }

    #[test]
    fn an_artist_picked_from_a_song_is_named() {
        let song = Item { title: "MSG".into(), artists: vec![("Don Toliver".into(), Some("UC1".into())), ("SZA".into(), Some("UC2".into()))], ..Item::default() };
        assert_eq!(line(&PlayingFrom::artist(&song, "UC2", false)), ("PLAYING FROM RADIO", "SZA Radio", ""));
        assert_eq!(line(&PlayingFrom::artist(&song, "UC2", true)), ("PLAYING FROM ARTIST", "SZA", "UC2"));
    }

    #[test]
    fn past_the_list_it_is_based_on_it() {
        assert_eq!(PlayingFrom::page("VLPL1", "Chill mix").based_on().label, "BASED ON PLAYLIST");
        assert_eq!(PlayingFrom::keyed("VLPL1").based_on(), PlayingFrom::keyed("VLPL1"));
    }

    #[test]
    fn a_saved_line_reads_back() {
        let json = r#"{"label":"PLAYING FROM RADIO","name":"Tour Radio"}"#;
        assert_eq!(PlayingFrom::parse(json), PlayingFrom::radio("Tour"));
        assert_eq!(PlayingFrom::parse(""), PlayingFrom::default());
    }
}
