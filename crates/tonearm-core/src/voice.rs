//! "Play X on Tonearm", asked by voice: what an assistant heard, as Android
//! hands it over, and the search that finds it.

/// What was asked for. Any of it may be empty; all of it empty is "play some
/// music".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asked {
    /// The words as heard.
    pub query: String,
    /// The kind of thing meant, as Android names it
    /// ("vnd.android.cursor.item/album"); "vnd.android.cursor.item/*" when
    /// the assistant can't tell.
    pub focus: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub playlist: String,
}

/// A search to make: the words, and the results tab that has the kind meant
/// (`youtube_songs::search_in`: 0 all, 1 songs, 3 albums, 4 artists,
/// 5 playlists).
#[derive(Clone, Debug, PartialEq)]
pub struct Search {
    pub tab: u32,
    pub words: String,
}

impl Asked {
    /// The searches to try, best first. None to make for "play some music".
    pub fn searches(&self) -> Vec<Search> {
        let said = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_string());
        // The kind named, else the most particular thing filled in.
        let kind = match self.focus.rsplit('/').next().unwrap_or_default() {
            kind @ ("audio" | "album" | "artist" | "genre" | "playlist") => kind,
            _ if said(&self.playlist).is_some() => "playlist",
            _ if said(&self.title).is_some() => "audio",
            _ if said(&self.album).is_some() => "album",
            _ if said(&self.artist).is_some() => "artist",
            _ if said(&self.genre).is_some() => "genre",
            _ => "",
        };
        let (tab, wanted, by) = match kind {
            "audio" => (1, self.title.as_str(), self.artist.as_str()),
            "album" => (3, self.album.as_str(), self.artist.as_str()),
            "artist" => (4, self.artist.as_str(), ""),
            "genre" => (5, self.genre.as_str(), ""),
            "playlist" => (5, self.playlist.as_str(), ""),
            _ => (0, self.query.as_str(), ""),
        };
        let words = match (said(wanted), said(by)) {
            (Some(wanted), Some(by)) => Some(format!("{wanted} {by}")),
            (Some(wanted), None) => Some(wanted),
            // Named as this kind, with only the words heard to go by.
            (None, _) => said(&self.query),
        };
        let first = words.map(|words| Search { tab, words });
        let plain = said(&self.query).map(|words| Search { tab: 0, words });
        let mut searches: Vec<Search> = first.into_iter().chain(plain).collect();
        searches.dedup();
        searches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tried(asked: Asked) -> Vec<(u32, String)> {
        asked.searches().into_iter().map(|s| (s.tab, s.words)).collect()
    }

    #[test]
    fn a_song_is_searched_for_with_its_artist_then_as_heard() {
        let asked = Asked {
            query: "tour by macky gee".into(),
            focus: "vnd.android.cursor.item/audio".into(),
            title: "Tour".into(),
            artist: "Macky Gee".into(),
            ..Asked::default()
        };
        assert_eq!(tried(asked), [(1, "Tour Macky Gee".into()), (0, "tour by macky gee".into())]);
    }

    #[test]
    fn the_kind_named_picks_the_tab_over_what_is_filled_in() {
        let asked = Asked {
            query: "nitrous don toliver".into(),
            focus: "vnd.android.cursor.item/album".into(),
            title: "Nitrous".into(),
            album: "NITROUS".into(),
            artist: "Don Toliver".into(),
            ..Asked::default()
        };
        assert_eq!(tried(asked)[0], (3, "NITROUS Don Toliver".into()));
    }

    #[test]
    fn with_no_kind_named_what_is_filled_in_says_it() {
        let any = "vnd.android.cursor.item/*";
        let artist = Asked { query: "clairo".into(), focus: any.into(), artist: "Clairo".into(), ..Asked::default() };
        assert_eq!(tried(artist)[0], (4, "Clairo".into()));
        let words = Asked { query: "chill mix".into(), focus: any.into(), ..Asked::default() };
        assert_eq!(tried(words), [(0, "chill mix".into())]);
    }

    #[test]
    fn a_kind_named_without_its_name_goes_by_the_words() {
        let asked = Asked { query: "jazz".into(), focus: "vnd.android.cursor.item/genre".into(), ..Asked::default() };
        assert_eq!(tried(asked), [(5, "jazz".into()), (0, "jazz".into())]);
    }

    #[test]
    fn some_music_searches_for_nothing() {
        assert!(tried(Asked { focus: "vnd.android.cursor.item/*".into(), query: " ".into(), ..Asked::default() }).is_empty());
    }
}
