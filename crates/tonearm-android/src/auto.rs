//! Android Auto's side: the queue a choice in the car's browse list plays,
//! worked out as the phone's own taps work it out, but handed back rather
//! than started, since Media3 starts it through the player.

use crate::pages::{self, Item, ItemKind};
use crate::playing_from::{playing_from_artist, playing_from_item, PlayingFrom};
use crate::{song, Song, Tonearm, TonearmError};

/// What was asked for by voice (`tonearm_core::voice::Asked`).
#[derive(uniffi::Record)]
pub struct VoiceAsked {
    pub query: String,
    pub focus: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub playlist: String,
}

/// What a voice request plays.
#[derive(uniffi::Record)]
pub struct VoicePick {
    /// From the first. Empty to carry on the queue there is.
    pub songs: Vec<Song>,
    pub from: Option<PlayingFrom>,
}

#[uniffi::export]
impl Tonearm {
    /// What "play X on Tonearm" plays: a song then its radio, an album's or
    /// playlist's songs, an artist's shuffle. "Play some music" carries on
    /// the queue, or with none, the radio of the song played last. Blocks on
    /// the network.
    pub fn voice_pick(&self, asked: VoiceAsked) -> Result<VoicePick, TonearmError> {
        let VoiceAsked { query, focus, title, artist, album, genre, playlist } = asked;
        let asked = tonearm_core::voice::Asked { query, focus, title, artist, album, genre, playlist };
        crate::playing::log(&format!("asked by voice: {asked:?}"));
        let searches = asked.searches();
        if searches.is_empty() {
            if !self.queue().is_empty() {
                return Ok(VoicePick { songs: Vec::new(), from: None });
            }
            let last = self.taste.lock().unwrap().recent(true, 1).pop().ok_or_else(|| "Nothing played yet".to_string())?;
            let last = pages::item(&last);
            return Ok(VoicePick { songs: self.radio_songs(last.clone())?, from: playing_from_item(last) });
        }
        let mut failed = None;
        for search in searches {
            match self.search_tab(search.words, search.tab).and_then(|page| self.voice_found(page)) {
                Ok(pick) => return Ok(pick),
                Err(e) => failed = Some(e),
            }
        }
        Err(failed.unwrap_or_else(|| "Nothing found".to_string().into()))
    }

    /// A song picked in a list (an album's tracks, a playlist, Downloads):
    /// the list's songs, to play from that one, as `play_list`.
    pub fn list_songs(&self, items: Vec<Item>) -> Vec<Song> {
        items.iter().map(pages::core_item).filter_map(|i| song(&i)).collect()
    }

    /// A song card picked: the song, then its radio, as `play_radio`.
    /// Blocks on the network.
    pub fn radio_songs(&self, item: Item) -> Result<Vec<Song>, TonearmError> {
        // A video plays as the video, as YouTube Music lists it.
        let core = pages::core_item(&item);
        let first = song(&core).ok_or_else(|| "Nothing to play".to_string())?;
        let id = first.video_id.clone();
        let (items, _) = self.client.queue(Some(&id), None)?;
        let mut songs = vec![first];
        songs.extend(items.iter().filter_map(song).filter(|s| s.video_id != id));
        Ok(songs)
    }

    /// An album, playlist or mix picked to play: its songs, as `play_item`.
    /// Blocks on the network.
    pub fn item_songs(&self, item: Item) -> Result<Vec<Song>, TonearmError> {
        if item.video_id.is_some() {
            return self.radio_songs(item);
        }
        let items = tonearm_core::menu::card_songs(&self.client, &pages::core_item(&item))?;
        let songs: Vec<Song> = items.iter().filter_map(song).collect();
        if songs.is_empty() {
            return Err("Nothing to play".to_string().into());
        }
        Ok(songs)
    }
}

impl Tonearm {
    /// The first result that plays.
    fn voice_found(&self, page: pages::Page) -> Result<VoicePick, TonearmError> {
        // A Spotify playlist's songs are matched one by one, far too slowly
        // to answer with.
        let slow = |i: &Item| i.browse_id.as_deref().is_some_and(|id| id.starts_with(tonearm_core::spotify::PREFIX));
        let plays = |i: &Item| i.video_id.is_some() || (i.kind != ItemKind::Other && (i.browse_id.is_some() || i.playlist_id.is_some()));
        let found = page.shelves.into_iter().flat_map(|shelf| shelf.items).find(|i| plays(i) && !slow(i));
        let found = found.ok_or_else(|| "Nothing found".to_string())?;
        // An artist's page lists five songs; their shuffle has them all.
        if let (ItemKind::Artist, Some(id)) = (&found.kind, found.browse_id.clone()) {
            let songs: Vec<Song> = tonearm_core::menu::artist_songs(&self.client, &id, true)?.iter().filter_map(song).collect();
            if !songs.is_empty() {
                return Ok(VoicePick { songs, from: playing_from_artist(found, id, true) });
            }
        }
        Ok(VoicePick { songs: self.item_songs(found.clone())?, from: playing_from_item(found) })
    }
}
