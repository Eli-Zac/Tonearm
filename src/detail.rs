//! Detail pages: the hero of an artist, album or playlist page, and the
//! links in subtitles that lead to those pages.

use crate::innertube::model::{Header, Item, Page, PageKind};
use crate::offline::{lists, page};
use crate::{on_ui, App, PageDownload, PageHeader, Place, PlayingFrom, Route, Run};
use slint::{Model, ModelRc, VecModel};
use std::rc::Rc;

/// The label of the Downloads hero. It also marks the hero that gets the
/// download icon tile instead of art.
const DOWNLOADS_LABEL: &str = "Saved on this computer";

/// `PageHeader.kind` for a page kind.
fn kind_number(kind: PageKind) -> i32 {
    match kind {
        PageKind::Artist => 1,
        PageKind::Album => 2,
        PageKind::Playlist => 3,
        PageKind::Single => 4,
        PageKind::Podcast => 5,
        PageKind::Profile => 6,
        PageKind::Other => 7,
    }
}

/// What kind of page a link opens, from its browse id alone. Picks the
/// skeleton while the page loads. 0 is a plain page.
pub fn guess_kind(route: &Route) -> i32 {
    match route {
        Route::Downloads => 3,
        Route::Browse { id, .. } if ["UC", BY_NAME, crate::spotify::ARTIST_PAGE].iter().any(|start| id.starts_with(start)) => 1,
        Route::Browse { id, .. } if id.starts_with("MPREb_") || id.starts_with(crate::spotify::ALBUM_PAGE) => 2,
        Route::Browse { id, .. } if id.starts_with("VL") || id.starts_with("PL") => 3,
        Route::Browse { id, .. } if id.starts_with("MPSP") => 5,
        // Your Spotify library is a grid; the rest are playlists.
        Route::Browse { id, .. } if id == "spotify:library" => 0,
        Route::Browse { id, .. } if id.starts_with(crate::spotify::PREFIX) || id.starts_with(tonearm_core::liked_by::PREFIX) => 3,
        _ => 0,
    }
}

/// The Downloads page looks like a playlist of what is saved.
pub fn downloads_header(page: &Page) -> Header {
    Header {
        kind: PageKind::Playlist,
        label: DOWNLOADS_LABEL.into(),
        title: page.title.clone(),
        meta: page.subtitle.clone(),
        ..Header::default()
    }
}

/// The hero as the window draws it. The art comes later, once it loads.
pub fn header_data(header: &Header, signed_in: bool) -> PageHeader {
    let artist = header.kind == PageKind::Artist;
    PageHeader {
        kind: kind_number(header.kind),
        // An artist's page says so by itself.
        label: if artist { "".into() } else { header.label.as_str().into() },
        title: header.title.as_str().into(),
        byline: header.byline.as_str().into(),
        byline_browsable: header.byline_browse_id.is_some(),
        meta: header.meta.as_str().into(),
        round: artist,
        banner: header.banner,
        icon_tile: header.label == DOWNLOADS_LABEL && header.thumb.is_empty(),
        // Following and saving change the account, so they need a sign in.
        can_follow: signed_in && header.subscribed.is_some() && header.channel_id.is_some(),
        followed: header.subscribed == Some(true),
        can_like: signed_in && header.liked.is_some() && header.playlist_id.is_some(),
        liked: header.liked == Some(true),
        // An artist's words have their own About further down. On the one
        // line it has here: every line of its own went over the buttons.
        description: if artist { "".into() } else { header.about.split_whitespace().collect::<Vec<_>>().join(" ").into() },
        // Liked Music is the user's, but songs come into it by liking them.
        own: header.editable && header.playlist_id.as_deref().is_some_and(|id| id != "LM"),
        ..PageHeader::default()
    }
}

pub(crate) use tonearm_core::now_panel::BY_NAME;

/// The artists a subtitle links, in the order it names them: the item's
/// own links, and any other name beside them in the artist part of the
/// line ("beabadoobee & Brendan Yates", where only the first links),
/// linked by name.
fn artist_links(text: &str, item: &Item) -> Vec<(String, String)> {
    let mut links: Vec<(String, String)> =
        item.artists.iter().filter_map(|(name, id)| Some((name.trim().to_string(), id.clone()?))).collect();
    let Some(first) = links.first() else { return links };
    // The part of the line the linked artists are in.
    let Some(part) = text.split(" \u{2022} ").find(|p| p.contains(first.0.as_str())) else { return links };
    let mut names = vec![part.to_string()];
    for joint in [" & ", ", ", " x ", " X ", " and ", " feat. ", " ft. "] {
        names = names.iter().flat_map(|n| n.split(joint).map(str::to_string).collect::<Vec<_>>()).collect();
    }
    for name in names.into_iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
        if !links.iter().any(|(linked, _)| linked.eq_ignore_ascii_case(&name) || linked.contains(name.as_str())) {
            let id = format!("{BY_NAME}{name}");
            links.push((name, id));
        }
    }
    links.sort_by_key(|(name, _)| part.find(name.as_str()).unwrap_or(usize::MAX));
    links
}

/// Cuts a subtitle into runs, so the artist and album names in it can be
/// clicked. Gives the runs, and the runs without the album, for rows that
/// show the album in a column of its own. Both are empty when nothing in
/// the text links anywhere, and the plain text shows instead.
pub fn link_runs(text: &str, item: &Item) -> (Vec<Run>, Vec<Run>) {
    let mut runs: Vec<(String, String, bool)> = Vec::new();
    let mut rest = text;
    let mut linked = false;
    let plain = |runs: &mut Vec<(String, String, bool)>, s: &str| {
        if !s.is_empty() {
            runs.push((s.to_string(), String::new(), false));
        }
    };
    for (name, id) in artist_links(text, item) {
        // Names can carry stray spaces, which would widen the link and its
        // underline past the letters.
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(at) = rest.find(name) {
            plain(&mut runs, &rest[..at]);
            runs.push((name.to_string(), id.clone(), false));
            rest = &rest[at + name.len()..];
            linked = true;
        }
    }
    if let Some((name, id)) = &item.album {
        let name = name.trim();
        if let Some(at) = rest.find(name).filter(|_| !name.is_empty()) {
            let before = &rest[..at];
            // The dot before the album goes with it, so hiding the album
            // hides both.
            match before.strip_suffix(" • ") {
                Some(head) => {
                    plain(&mut runs, head);
                    runs.push((" • ".into(), String::new(), true));
                }
                None => plain(&mut runs, before),
            }
            runs.push((name.to_string(), id.clone(), true));
            rest = &rest[at + name.len()..];
            linked = true;
        }
    }
    plain(&mut runs, rest);
    if !linked {
        return (Vec::new(), Vec::new());
    }
    // Each run carries the text before it, so the window can measure
    // where it starts on the line.
    let build = |pieces: Vec<&(String, String, bool)>| -> Vec<Run> {
        let mut before = String::new();
        pieces
            .into_iter()
            .map(|(text, browse, _)| {
                let run = Run {
                    text: text.as_str().into(),
                    browse: browse.as_str().into(),
                    before: before.as_str().into(),
                };
                before.push_str(text);
                run
            })
            .collect()
    };
    let full = build(runs.iter().collect());
    let short = build(runs.iter().filter(|r| !r.2).collect());
    (full, short)
}

/// True when every artist of a track is the album's own artist.
pub fn only_by(item: &Item, byline: &str) -> bool {
    !byline.is_empty()
        && (item.artists.is_empty() || item.artists.iter().all(|(name, _)| name == byline))
}

impl App {
    pub fn show_all(self: &Rc<Self>, id: usize) {
        let more = self.page.borrow().mores.get(id).cloned();
        if let Some((id, params)) = more {
            self.open(Route::Browse { id, params }, true);
        }
    }

    /// Opens Home picked for the mood of the chip at `index`, or plain
    /// Home again when that mood is the one showing.
    pub fn chip_clicked(self: &Rc<Self>, index: usize) {
        let chip = self.page.borrow().chips.get(index).cloned();
        let Some(chip) = chip else { return };
        self.chip_picked.set(true);
        if chip.selected || chip.browse_id.is_empty() {
            self.open(Route::Home, true);
        } else {
            self.open(
                Route::Browse {
                    id: chip.browse_id,
                    params: chip.params,
                },
                true,
            );
        }
    }

    pub fn byline_clicked(self: &Rc<Self>) {
        let id = self
            .page
            .borrow()
            .header
            .as_ref()
            .and_then(|h| h.byline_browse_id.clone());
        if let Some(id) = id {
            self.open_browse(&id);
        }
    }

    /// Opens the page an artist or album name links to.
    pub fn open_browse(self: &Rc<Self>, id: &str) {
        if id.is_empty() {
            return;
        }
        let route = if id == crate::DOWNLOADS_KEY { Route::Downloads } else { Route::Browse { id: id.to_string(), params: None } };
        self.open(route, true);
    }

    /// An artist page named by words, not yet found: the page opens at once
    /// with its skeleton, and is swapped for the artist's own when found.
    pub(crate) fn open_artist_named(self: &Rc<Self>, generation: u64, link: String) {
        let (client, http, cookie) = (self.client.clone(), self.http.clone(), self.settings.borrow().spotify_cookie.clone());
        self.api.run(move || {
            let found = tonearm_core::now_panel::person_page(&client, &http, &cookie, &link);
            on_ui(move |app| {
                if app.page.borrow().generation != generation {
                    return;
                }
                match found {
                    Ok(id) => {
                        let route = Route::Browse { id, params: None };
                        if let Some(last) = app.history.borrow_mut().last_mut() {
                            *last = route.clone();
                        }
                        app.open(route, false);
                    }
                    Err(message) => {
                        app.back();
                        app.toast_problem(message);
                    }
                }
            });
        });
    }

    /// Looks an artist's name up ahead of a click, which then finds it kept.
    pub(crate) fn prefetch_browse(self: &Rc<Self>, id: &str) {
        let Some((name, _)) = tonearm_core::now_panel::named(id) else { return };
        let (client, name) = (self.client.clone(), name.to_string());
        self.api.run(move || {
            let _ = tonearm_core::youtube_songs::artist_named(&client, &name);
        });
    }

    /// Follows the artist on this page, or stops. The button flips at once
    /// and flips back if YouTube Music says no.
    pub fn toggle_follow(self: &Rc<Self>) {
        let wanted = self.page.borrow().header.as_ref().and_then(|header| Some((header.channel_id.clone()?, header.subscribed != Some(true))));
        if let Some((channel, follow)) = wanted {
            self.forget_open_page();
            self.follow(channel, follow);
        }
    }

    /// Follows `channel`, or stops, from the artist's page or Now playing's
    /// About the artist. Both buttons flip at once and flip back if YouTube
    /// Music says no.
    pub(crate) fn follow(self: &Rc<Self>, channel: String, follow: bool) {
        self.show_followed(&channel, follow);
        crate::forget_library_page();
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.subscribe(&channel, follow);
            on_ui(move |app| {
                if let Err(message) = result {
                    app.toast(message);
                    app.show_followed(&channel, !follow);
                }
            });
        });
    }

    /// Shows `channel` followed or not wherever it is up: the open page's
    /// header and Now playing's About the artist.
    fn show_followed(&self, channel: &str, follow: bool) {
        let on_page = {
            let mut page = self.page.borrow_mut();
            match page.header.as_mut().filter(|header| header.channel_id.as_deref() == Some(channel)) {
                Some(header) => {
                    header.subscribed = Some(follow);
                    true
                }
                None => false,
            }
        };
        if on_page {
            let mut data = self.ui.get_header();
            data.followed = follow;
            self.ui.set_header(data);
        }
        self.show_followed_about(channel, follow);
    }

    /// Saves the album or playlist on this page to the library, or takes it out.
    pub fn toggle_like_page(self: &Rc<Self>) {
        let (playlist, like, generation) = {
            let mut page = self.page.borrow_mut();
            let generation = page.generation;
            let Some(header) = page.header.as_mut() else { return };
            let Some(playlist) = header.playlist_id.clone() else { return };
            let like = header.liked != Some(true);
            header.liked = Some(like);
            (playlist, like, generation)
        };
        let mut data = self.ui.get_header();
        data.liked = like;
        self.ui.set_header(data);
        crate::forget_library_page();
        self.forget_open_page();
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.rate_playlist(&playlist, like);
            on_ui(move |app| match result {
                Ok(()) => app.toast(if like {
                    "Saved to your library"
                } else {
                    "Removed from your library"
                }),
                Err(message) => {
                    app.toast(message);
                    if app.page.borrow().generation == generation {
                        if let Some(h) = app.page.borrow_mut().header.as_mut() {
                            h.liked = Some(!like);
                        }
                        let mut data = app.ui.get_header();
                        data.liked = !like;
                        app.ui.set_header(data);
                    }
                }
            });
        });
    }

    /// The links under the playing track's title: just its artists.
    pub fn show_track_links(&self, item: &Item, artist: &str) {
        let (_, runs) = link_runs(artist, item);
        // Shows the plain artist when nothing links.
        self.ui.set_track_runs(ModelRc::new(VecModel::from(runs)));
    }

    /// Plays what a watch endpoint names, such as an artist's shuffle or
    /// radio, with its params.
    pub fn play_endpoint(self: &Rc<Self>, endpoint: Item, from: PlayingFrom) {
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.queue_with(
                endpoint.video_id.as_deref(),
                endpoint.playlist_id.as_deref(),
                endpoint.params.as_deref(),
            );
            on_ui(move |app| match result {
                Ok((items, _)) if !items.is_empty() => app.set_queue_from(items, 0, from),
                Ok(_) => app.toast("Nothing to play"),
                Err(message) => app.toast_problem(message),
            });
        });
    }

    /// Updates the downloaded marks on the page and in the queue. Runs
    /// whenever a download finishes or is removed.
    pub fn refresh_downloaded(&self) {
        self.refresh_marks(None);
    }

    /// Moves the progress ring of one song that is downloading.
    /// A few times a second at most, as a long page takes a while to go
    /// through. A song that lands is always shown.
    pub fn show_download_progress(&self, video_id: &str) {
        thread_local!(static SHOWN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) });
        if SHOWN.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(250)) {
            return;
        }
        SHOWN.set(Some(std::time::Instant::now()));
        self.refresh_marks(Some(video_id));
    }

    /// Updates the marks on the page and in the queue: explicit, saved,
    /// downloading, and how far. With `only`, just that song's rows.
    pub(crate) fn refresh_marks(&self, only: Option<&str>) {
        let marks = |item: &Item| {
            let id = item.video_id.as_deref()?;
            if only.is_some_and(|o| o != id) {
                return None;
            }
            let saved = crate::offline::is_downloaded(id);
            let busy = !saved && crate::offline::is_downloading(id);
            let progress = if busy { crate::offline::progress(id) } else { 0.0 };
            Some((saved, busy, progress, tonearm_core::explicit::is_explicit(item)))
        };
        let apply = |data: &mut crate::ItemData, (saved, busy, progress, explicit): (bool, bool, f32, bool)| {
            let changed = data.downloaded != saved
                || data.downloading != busy
                || data.explicit != explicit
                || (data.progress - progress).abs() > f32::EPSILON;
            data.downloaded = saved;
            data.downloading = busy;
            data.explicit = explicit;
            data.progress = progress;
            changed
        };
        let mark = |model: &VecModel<crate::ItemData>, index: usize, item: &Item| {
            let Some(m) = marks(item) else { return };
            if let Some(mut data) = model.row_data(index) {
                if apply(&mut data, m) {
                    model.set_row_data(index, data);
                }
            }
        };
        {
            let page = self.page.borrow();
            for (item, place) in page.items.iter().zip(&page.places) {
                match place {
                    Place::Row(row) | Place::Extra(row) => {
                        let Some(m) = marks(item) else { continue };
                        if let Some(mut data) = page.rows.row_data(*row) {
                            if apply(&mut data.item, m) {
                                page.rows.set_row_data(*row, data);
                            }
                        }
                    }
                    Place::Card(model, index) => mark(model, *index, item),
                    Place::Gone => {}
                }
            }
        }
        let player = self.player.borrow();
        for (index, item) in player.queue.items().iter().enumerate() {
            mark(&player.model, index, item);
        }
        drop(player);
        self.show_download_header();
    }

    /// Sets the hero's download button from the songs on the page: hidden
    /// with none (and on artists), filled once all are saved, and how far
    /// while any download.
    pub fn show_download_header(&self) {
        let mut data = self.ui.get_header();
        if data.kind == 0 {
            return;
        }
        let ids: Vec<String> = if data.kind == 1 {
            Vec::new()
        } else {
            self.page_songs()
                .into_iter()
                .filter_map(|(_, s)| s.video_id)
                .collect()
        };
        let list = self.page_as_list().and_then(|item| lists::id_of(&item));
        let download = page::of(list.as_deref(), &ids).map_or_else(PageDownload::default, |now| PageDownload {
            step: match now.step {
                page::Step::NotYet => 1,
                page::Step::Coming => 2,
                page::Step::Saved => 3,
            },
            far: now.far,
            label: now.label.into(),
            short: now.short.into(),
            percent: now.percent.map_or(-1, i32::from),
            words: now.words().into(),
        });
        if data.download != download {
            data.download = download;
            self.ui.set_header(data);
        }
    }

    /// The hero's download button: saves every song on the page, a list with
    /// a page of its own kept up to date from then on. Once saved, or on
    /// its way as a list, it offers to take the downloads away instead.
    pub fn download_page(self: &Rc<Self>) {
        let list = self.page_as_list().and_then(|item| lists::id_of(&item)).filter(|id| lists::is_kept(id));
        let step = self.ui.get_header().download.step;
        if step == 3 || step == 2 && list.is_some() {
            let songs = self.page_songs().into_iter().filter_map(|(_, s)| s.video_id).filter(|id| crate::offline::is_downloaded(id));
            self.ask_remove_downloads(self.ui.get_header().title.to_string(), list, songs.collect());
            return;
        }
        let missing: Vec<Item> = self
            .page_songs()
            .into_iter()
            .map(|(_, s)| s)
            .filter(|s| !s.video_id.as_deref().is_some_and(crate::offline::is_downloaded))
            .collect();
        if missing.is_empty() {
            self.toast("Every song here is downloaded");
            return;
        }
        match self.page_as_list() {
            Some(list) => self.download_list(list),
            None => self.download_items(missing),
        }
        self.show_download_header();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(subtitle: &str) -> Item {
        Item {
            subtitle: subtitle.into(),
            artists: vec![
                ("Daft Punk".into(), Some("UC1".into())),
                ("Pharrell Williams".into(), Some("UC2".into())),
            ],
            album: Some(("Random Access Memories".into(), "MPREb_1".into())),
            ..Item::default()
        }
    }

    #[test]
    fn a_credited_artist_without_a_link_links_by_name() {
        let item = Item {
            artists: vec![("beabadoobee".into(), Some("UCbea".into()))],
            album: Some(("Pylon".into(), "MPREb_p".into())),
            ..Item::default()
        };
        let (runs, _) = link_runs("beabadoobee & Brendan Yates \u{2022} 785K plays \u{2022} Pylon", &item);
        let links: Vec<(String, String)> =
            runs.iter().filter(|r| !r.browse.is_empty()).map(|r| (r.text.to_string(), r.browse.to_string())).collect();
        assert_eq!(
            links,
            [
                ("beabadoobee".to_string(), "UCbea".to_string()),
                ("Brendan Yates".to_string(), format!("{BY_NAME}Brendan Yates")),
                ("Pylon".to_string(), "MPREb_p".to_string()),
            ]
        );
        // Both linked already: nothing more.
        assert_eq!(artist_links("Daft Punk & Pharrell Williams \u{2022} 2:00", &song("")).len(), 2);
    }

    #[test]
    fn names_in_a_subtitle_become_links() {
        let item = song("Daft Punk & Pharrell Williams • Random Access Memories • 6:10");
        let (full, short) = link_runs(&item.subtitle, &item);
        let texts: Vec<String> = full.iter().map(|r| r.text.to_string()).collect();
        assert_eq!(
            texts,
            ["Daft Punk", " & ", "Pharrell Williams", " • ", "Random Access Memories", " • 6:10"]
        );
        assert_eq!(full[0].browse, "UC1");
        assert_eq!(full[4].browse, "MPREb_1");
        assert_eq!(full[2].before, "Daft Punk & ");
        let short: Vec<String> = short.iter().map(|r| r.text.to_string()).collect();
        assert_eq!(short, ["Daft Punk", " & ", "Pharrell Williams", " • 6:10"]);
    }

    #[test]
    fn a_subtitle_with_no_links_stays_plain() {
        let item = Item {
            subtitle: "Song • 3:32".into(),
            ..Item::default()
        };
        assert!(link_runs(&item.subtitle, &item).0.is_empty());
    }
}
