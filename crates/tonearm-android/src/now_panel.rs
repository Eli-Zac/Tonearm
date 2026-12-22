//! What the cards under Now playing show of a song: its artist and its
//! credits, from the core (`tonearm_core::now_panel`), as the desktop's panel.

use std::time::Duration;

use tonearm_core::innertube;
use tonearm_core::now_panel::{self, Artist};

use crate::{song_item, Song, Tonearm};

/// One line of the Credits card.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct CreditLine {
    pub role: String,
    pub names: String,
    /// A person, on a row of their own that opens `link`.
    pub person: bool,
    pub link: String,
    /// Names where the credits came from, under the rest.
    pub foot: bool,
}

impl From<now_panel::CreditLine> for CreditLine {
    fn from(line: now_panel::CreditLine) -> Self {
        CreditLine { role: line.role, names: line.names, person: line.person, link: line.link, foot: line.foot }
    }
}

impl From<CreditLine> for now_panel::CreditLine {
    fn from(line: CreditLine) -> Self {
        now_panel::CreditLine { role: line.role, names: line.names, person: line.person, link: line.link, foot: line.foot }
    }
}

/// About the artist.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ArtistAbout {
    pub id: String,
    pub name: String,
    /// Their audience.
    pub line: String,
    pub about: String,
    pub picture: String,
    /// What Follow follows; None when it can't.
    pub channel_id: Option<String>,
    pub followed: bool,
}

#[uniffi::export]
impl Tonearm {
    /// The song's credits if already found. Never waits.
    pub fn credits_known(&self, song: Song) -> Option<Vec<CreditLine>> {
        let item = song_item(&song);
        now_panel::credits_known(&item, &self.spotify_cookie()).map(|credits| lines(&credits, &item))
    }

    /// The song's credits; empty when nobody has any. Blocks.
    pub fn song_credits(&self, song: Song) -> Vec<CreditLine> {
        let item = song_item(&song);
        let http = innertube::agent(Duration::from_secs(20));
        now_panel::credits(&self.client, &http, &self.spotify_cookie(), &item).map(|credits| lines(&credits, &item)).unwrap_or_default()
    }

    /// The picture of a credited person. Blocks.
    pub fn credit_picture(&self, line: CreditLine) -> Option<String> {
        now_panel::CreditLine::from(line).picture(&self.client).map(|thumb| innertube::sized(&thumb, 144))
    }

    /// The song's first artist if already found. Never waits.
    pub fn artist_known(&self, song: Song) -> Option<ArtistAbout> {
        now_panel::artist_known(&song_item(&song)).map(|artist| self.about(artist))
    }

    /// The song's first artist. Blocks.
    pub fn song_artist(&self, song: Song) -> Option<ArtistAbout> {
        now_panel::artist(&self.client, &song_item(&song)).map(|artist| self.about(artist))
    }
}

impl Tonearm {
    fn about(&self, Artist { id, header }: Artist) -> ArtistAbout {
        ArtistAbout {
            id,
            channel_id: header.channel_id.filter(|_| self.client.signed_in() && header.subscribed.is_some()),
            name: header.title,
            line: header.meta,
            about: header.about,
            picture: innertube::sized(&header.thumb, 1080),
            followed: header.subscribed == Some(true),
        }
    }

    /// Finds the next song's ahead.
    pub(crate) fn ready_panel(&self, song: &Song) {
        let (client, cookie, item) = (self.client.clone(), self.spotify_cookie(), song_item(song));
        let _ = std::thread::Builder::new().name("next-panel".into()).spawn(move || {
            now_panel::prepare(&client, &innertube::agent(Duration::from_secs(20)), &cookie, &item);
        });
    }
}

fn lines(credits: &now_panel::Credits, song: &innertube::model::Item) -> Vec<CreditLine> {
    credits.lines(song).into_iter().map(CreditLine::from).collect()
}
