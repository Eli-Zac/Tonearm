//! The search box's list, as the desktop's: suggested searches with the
//! typed part apart so it can be bold, the first results of the real
//! search, and recent searches while the box is empty. The rules and
//! timings are `tonearm_core::suggest`'s, shared with the desktop.

use crate::pages::{self, Item};
use crate::{Tonearm, TonearmError};
use tonearm_core::suggest;

/// What the search box lists for what was typed.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Suggestions {
    pub searches: Vec<SuggestedSearch>,
    /// The search's first results, each with the short line the list shows
    /// ("Song • Artist") as its subtitle.
    pub items: Vec<Item>,
    /// The results are still on their way.
    pub more: bool,
}

/// Hears the suggested searches, which come well before the results.
#[uniffi::export(with_foreign)]
pub trait SearchesFirst: Send + Sync {
    fn searches(&self, found: Suggestions);
}

/// A suggested search: `head` is the part that was typed, shown bold.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SuggestedSearch {
    pub query: String,
    pub head: String,
    pub tail: String,
}

fn searches(typed: &str, queries: Vec<String>) -> Vec<SuggestedSearch> {
    let split = |query: String| {
        let (head, tail) = suggest::split_typed(&query, typed);
        SuggestedSearch { query, head, tail }
    };
    queries.into_iter().take(suggest::QUERIES).map(split).collect()
}

fn suggestions(typed: &str, found: &suggest::Suggested) -> Suggestions {
    let typed = typed.trim();
    Suggestions {
        more: false,
        searches: searches(typed, suggest::queries(found)),
        items: suggest::items(&found.page, typed)
            .iter()
            .map(|item| {
                let mut row = pages::item(item);
                row.subtitle = row.card_line.clone();
                row
            })
            .collect(),
    }
}

/// A song named from the microphone: what to search for to find it.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct HeardSong {
    pub title: String,
    pub artist: String,
    pub cover: String,
}

#[uniffi::export]
impl Tonearm {
    /// The song in `pcm`, heard through the microphone: 16 bit little
    /// endian, mono, 16 kHz. `None` while nothing is recognised, which more
    /// sound may change.
    pub fn recognise_song(&self, pcm: Vec<u8>) -> Result<Option<HeardSong>, TonearmError> {
        let samples: Vec<i16> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let heard = tonearm_core::recognise::recognise(&samples)?;
        Ok(heard.map(|h| HeardSong { title: h.title, artist: h.artist, cover: h.cover }))
    }

    /// How long typing pauses before `suggestions` is worth asking.
    pub fn suggest_delay_ms(&self) -> u64 {
        suggest::DELAY.as_millis() as u64
    }

    /// The list for `query` if it was fetched a moment ago, at once.
    pub fn cached_suggestions(&self, query: String) -> Option<Suggestions> {
        let found = self.suggest.lock().unwrap().get(&query)?;
        Some(suggestions(&query, &found))
    }

    /// The list for `query`: the suggested searches and the search itself,
    /// asked for together, and kept so the results page opens at once.
    /// `first` hears the suggested searches before the rest is here.
    pub fn suggestions(&self, query: String, first: std::sync::Arc<dyn SearchesFirst>) -> Result<Suggestions, TonearmError> {
        if let Some(found) = self.cached_suggestions(query.clone()) {
            return Ok(found);
        }
        let mut found = suggest::fetch(&self.client, query.trim(), |queries| {
            if !queries.is_empty() {
                first.searches(Suggestions { searches: searches(query.trim(), queries), items: Vec::new(), more: true });
            }
        })?;
        // Tailored as the results page will be, which reuses this page.
        self.tailor(&query, &mut found.page, true);
        self.suggest.lock().unwrap().put(&query, found.clone());
        Ok(suggestions(&query, &found))
    }

    /// Recent searches, newest first, for an empty search box.
    pub fn recent_searches(&self) -> Vec<String> {
        self.recent.lock().unwrap().get_or_insert_with(suggest::load_recent).clone()
    }

    /// Puts a search at the top of the recent ones.
    pub fn remember_search(&self, query: String) {
        let text = {
            let mut recent = self.recent.lock().unwrap();
            suggest::remember(recent.get_or_insert_with(suggest::load_recent), &query)
        };
        suggest::save_recent(&text);
    }

    /// Everything a search finds: the top result, songs, albums, artists,
    /// playlists, in YouTube Music's shelves. What the list fetched while
    /// typing is used when it is fresh.
    pub fn search_page(&self, query: String) -> Result<pages::Page, TonearmError> {
        // Your playlists on YouTube Music and Spotify with the name searched
        // for lead the results; asked for while the search runs.
        let cached = self.suggest.lock().unwrap().get(&query);
        let mut page = std::thread::scope(|scope| {
            let yours = scope.spawn(|| tonearm_core::my_playlists::cards(&self.client));
            let mut page = match cached.filter(|f| !f.page.shelves.is_empty()) {
                Some(found) => found.page.clone(),
                None => {
                    let mut page = tonearm_core::youtube_songs::search_in(&self.client, &query, 0)?;
                    self.tailor(&query, &mut page, true);
                    page
                }
            };
            tonearm_core::library_search::add_to_search(&mut page, &yours.join().unwrap_or_default(), &query);
            Ok::<_, TonearmError>(page)
        })?;
        tonearm_core::search_results::group(&mut page, &query);
        Ok(labelled(&page))
    }

    /// One tab of the results, as the desktop's: 0 all, 1 songs, 2 videos,
    /// 3 albums, 4 artists, 5 playlists, 6 podcasts.
    pub fn search_tab(&self, query: String, tab: u32) -> Result<pages::Page, TonearmError> {
        if tab == 0 {
            return self.search_page(query);
        }
        let mut page = std::thread::scope(|scope| {
            // Playlists: yours on YouTube Music and Spotify that match lead the list.
            let yours = (tab == 5).then(|| scope.spawn(|| tonearm_core::my_playlists::cards(&self.client)));
            let mut page = tonearm_core::youtube_songs::search_in(&self.client, &query, tab as usize)?;
            if let Some(yours) = yours {
                tonearm_core::library_search::add_to_tab(&mut page, &yours.join().unwrap_or_default(), &query);
            }
            Ok::<_, TonearmError>(page)
        })?;
        // A song from your history goes on top of All only: on Videos,
        // say, it would be the song where the videos are wanted.
        self.tailor(&query, &mut page, false);
        tonearm_core::search_results::tidy_tab(&mut page, &query);
        Ok(widened(&page, pages::page(&page)))
    }

    /// More search results, as the list is scrolled. Search continues
    /// through the search endpoint, not browse.
    pub fn search_more(&self, continuation: String) -> Result<pages::Page, TonearmError> {
        let mut page = self.client.search_more(&continuation)?;
        // Later pages have no top result, so the query is not needed.
        self.tailor("", &mut page, false);
        Ok(widened(&page, pages::page(&page)))
    }
}

/// Marks the videos among search results, whose rows show the thumbnail
/// 16:9. In the All tab's Videos group they are videos whatever their line
/// says; elsewhere `is_video` tells.
fn widened(page: &tonearm_core::innertube::model::Page, mut shown: pages::Page) -> pages::Page {
    // `pages::page` leaves out empty shelves, and keeps every row of the rest.
    let sources = page.shelves.iter().filter(|s| !s.items.is_empty());
    for (shelf, source) in shown.shelves.iter_mut().zip(sources) {
        let videos = source.title == "Videos" && !source.carousel;
        for (item, from) in shelf.items.iter_mut().zip(&source.items) {
            item.wide = from.video_id.is_some() && (videos || tonearm_core::innertube::is_video(from));
        }
    }
    shown
}

/// The All tab's page, grouped by `search_results::group`. Rows in the top
/// result and the leftovers say what kind of thing they are; the other
/// groups' headings say it for them.
fn labelled(page: &tonearm_core::innertube::model::Page) -> pages::Page {
    let mut shown = widened(page, pages::page(page));
    // `pages::page` leaves out empty shelves, and keeps every row of the rest.
    let sources = page.shelves.iter().filter(|s| !s.items.is_empty());
    for (shelf, source) in shown.shelves.iter_mut().zip(sources) {
        if !tonearm_core::search_results::is_mixed(&source.title) {
            continue;
        }
        for (item, from) in shelf.items.iter_mut().zip(&source.items) {
            item.label = tonearm_core::innertube::kind_label(from).to_string();
        }
    }
    shown
}

impl Tonearm {
    /// Puts what you play first in search results, as the desktop does.
    fn tailor(&self, query: &str, page: &mut tonearm_core::innertube::model::Page, first: bool) {
        tonearm_core::history::tailor_results(&self.taste.lock().unwrap(), query, page, first);
    }
}
