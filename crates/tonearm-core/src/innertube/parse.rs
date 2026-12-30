//! Turns InnerTube JSON into `Page`, `Shelf` and `Item`.
//!
//! YouTube Music nests the same few renderers in many different wrappers,
//! and the wrappers change often. We walk the whole tree and pick out the
//! renderers we know, so a new wrapper does not break parsing.

use super::model::*;
use serde_json::Value;

const HEADERS: [&str; 5] = [
    "musicResponsiveHeaderRenderer",
    "musicImmersiveHeaderRenderer",
    "musicDetailHeaderRenderer",
    "musicVisualHeaderRenderer",
    "musicHeaderRenderer",
];

pub fn text(v: &Value) -> String {
    if let Some(runs) = v.get("runs").and_then(Value::as_array) {
        runs.iter()
            .filter_map(|r| r.get("text")?.as_str())
            .collect()
    } else {
        v.get("simpleText")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn clean(s: String) -> String {
    s.trim()
        .trim_end_matches('•')
        .trim_start_matches('•')
        .trim()
        .to_string()
}

/// Depth first search for the first value stored under `key`.
pub fn find<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if let Some(hit) = map.get(key) {
                return Some(hit);
            }
            map.iter()
                .filter(|(k, _)| k.as_str() != "menu")
                .find_map(|(_, c)| find(c, key))
        }
        Value::Array(list) => list.iter().find_map(|c| find(c, key)),
        _ => None,
    }
}

fn thumb(v: &Value) -> String {
    let Some(list) = find(v, "thumbnails").and_then(Value::as_array) else {
        return String::new();
    };
    let width = |t: &Value| t.get("width").and_then(Value::as_u64).unwrap_or(0);
    list.iter()
        .find(|t| width(t) >= 120)
        .or(list.last())
        .and_then(|t| t.get("url")?.as_str())
        .unwrap_or("")
        .to_string()
}

/// The biggest picture on offer, for the page header.
fn thumb_best(v: &Value) -> String {
    let Some(list) = find(v, "thumbnails").and_then(Value::as_array) else {
        return String::new();
    };
    let width = |t: &Value| t.get("width").and_then(Value::as_u64).unwrap_or(0);
    list.iter()
        .max_by_key(|t| width(t))
        .and_then(|t| t.get("url")?.as_str())
        .unwrap_or("")
        .to_string()
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// The browse id a text run links to, with its page type when given.
fn run_link(run: &Value) -> Option<(String, String)> {
    let browse = run.get("navigationEndpoint")?.get("browseEndpoint")?;
    let id = string(browse, "browseId")?;
    let page_type = find(browse, "pageType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some((id, page_type))
}

fn is_artist_link(id: &str, page_type: &str) -> bool {
    matches!(
        page_type,
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL"
    ) || (page_type.is_empty() && id.starts_with("UC"))
}

fn is_album_link(id: &str, page_type: &str) -> bool {
    matches!(
        page_type,
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK"
    ) || (page_type.is_empty() && id.starts_with("MPREb_"))
}

/// Keeps the artist and album links from subtitle runs, so the names can
/// open their pages.
fn take_links(v: &Value, item: &mut Item) {
    let Some(runs) = v.get("runs").and_then(Value::as_array) else {
        return;
    };
    for run in runs {
        let Some((id, page_type)) = run_link(run) else {
            continue;
        };
        let name = run
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        if is_artist_link(&id, &page_type) {
            if !item.artists.iter().any(|(n, _)| *n == name) {
                item.artists.push((name, Some(id)));
            }
        } else if is_album_link(&id, &page_type) && item.album.is_none() {
            item.album = Some((name, id));
        }
    }
}

/// The texts of runs split on the " • " separators.
fn dot_parts(v: &Value) -> Vec<String> {
    text(v)
        .split('•')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn apply_endpoint(ep: &Value, item: &mut Item) {
    if let Some(w) = ep.get("watchEndpoint") {
        item.video_id = string(w, "videoId");
        item.playlist_id = string(w, "playlistId");
        item.kind = Kind::Song;
    } else if let Some(w) = ep.get("watchPlaylistEndpoint") {
        item.playlist_id = string(w, "playlistId");
        item.params = string(w, "params");
        item.kind = Kind::Playlist;
    } else if let Some(b) = ep.get("browseEndpoint") {
        item.browse_id = string(b, "browseId").map(|id| super::model::artist_page(&id));
        item.params = string(b, "params");
        let page_type = find(b, "pageType").and_then(Value::as_str).unwrap_or("");
        item.kind = match page_type {
            "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => Kind::Album,
            "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => Kind::Artist,
            "MUSIC_PAGE_TYPE_PLAYLIST" => Kind::Playlist,
            _ => Kind::Other,
        };
    }
}

/// Whether the renderer carries YouTube Music's explicit badge, among its
/// own badges or its subtitle's.
fn is_explicit(r: &Value) -> bool {
    ["badges", "subtitleBadges"].iter().any(|key| {
        r.get(*key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|b| {
                find(b, "iconType").and_then(Value::as_str) == Some("MUSIC_EXPLICIT_BADGE")
            })
    })
}

/// The up, down or level mark beside a chart song's rank.
fn trend(r: &Value) -> Trend {
    let icon = r
        .pointer("/customIndexColumn/musicCustomIndexColumnRenderer/icon/iconType")
        .and_then(Value::as_str);
    match icon {
        Some("ARROW_DROP_UP") => Trend::Up,
        Some("ARROW_DROP_DOWN") => Trend::Down,
        Some("ARROW_CHART_NEUTRAL") => Trend::Same,
        _ => Trend::None,
    }
}

fn list_item(r: &Value) -> Item {
    let columns: Vec<String> = r
        .get("flexColumns")
        .and_then(Value::as_array)
        .map(|cols| {
            cols.iter()
                .filter_map(|c| {
                    c.get("musicResponsiveListItemFlexColumnRenderer")?
                        .get("text")
                })
                .map(|t| clean(text(t)))
                .collect()
        })
        .unwrap_or_default();
    let mut item = Item {
        title: columns.first().cloned().unwrap_or_default(),
        subtitle: columns
            .iter()
            .skip(1)
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" • "),
        thumb: r.get("thumbnail").map(thumb).unwrap_or_default(),
        explicit: is_explicit(r),
        trend: trend(r),
        ..Item::default()
    };
    if let Some(fixed) = r.get("fixedColumns").and_then(|f| find(f, "text")) {
        item.duration = text(fixed);
    }
    // Collaborative playlists send the length as a column of the subtitle
    // ("Artist • 2:43 • Album"), with no fixed column of its own.
    if item.duration.is_empty() {
        let is_length = |p: &str| p.contains(':') && p.chars().all(|c| c.is_ascii_digit() || c == ':');
        let mut parts: Vec<&str> = item.subtitle.split(" • ").collect();
        if let Some(i) = parts.iter().position(|p| is_length(p.trim())) {
            item.duration = parts.remove(i).trim().to_string();
            item.subtitle = parts.join(" • ");
        }
    }
    let title_endpoint = r
        .get("flexColumns")
        .and_then(|c| c.get(0))
        .and_then(|c| find(c, "navigationEndpoint"));
    if let Some(ep) = r.get("navigationEndpoint").or(title_endpoint) {
        apply_endpoint(ep, &mut item);
    }
    if let Some(data) = r.get("playlistItemData") {
        if let Some(id) = string(data, "videoId") {
            item.video_id = Some(id);
            item.kind = Kind::Song;
        }
        item.set_video_id = string(data, "playlistSetVideoId");
    }
    let columns = r.get("flexColumns").and_then(Value::as_array);
    for column in columns.into_iter().flatten().skip(1) {
        if let Some(t) = column
            .get("musicResponsiveListItemFlexColumnRenderer")
            .and_then(|c| c.get("text"))
        {
            take_links(t, &mut item);
            if let Some(show) = linked_show(t).filter(|_| item.video_id.is_some()) {
                name_show(&mut item, show);
            }
        }
    }
    if item.video_id.is_none() {
        item.library = library_toggle(r);
    }
    // On a collaborative playlist: who added it, and its vote.
    if let Some(stack) = r.get("contributorsAvatars").and_then(|c| c.get("avatarStackViewModel")) {
        item.added_by = avatars(stack);
        item.added_by_names = avatar_names(stack);
    }
    item.vote = r.get("engagementBar").and_then(|b| find(b, "votingViewModel")).and_then(vote);
    item
}

/// The pictures in an avatar stack, as their links.
fn avatars(stack: &Value) -> Vec<String> {
    stack
        .get("avatars")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| find(a, "sources")?.as_array()?.last()?.get("url")?.as_str().map(str::to_string))
        .collect()
}

/// The names beside `avatars`, one for each that has a picture, from
/// each avatar's accessibility text.
fn avatar_names(stack: &Value) -> Vec<String> {
    stack
        .get("avatars")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|a| find(a, "sources").and_then(Value::as_array).and_then(|s| s.last()?.get("url")).is_some())
        .map(|a| find(a, "accessibilityText").and_then(Value::as_str).unwrap_or_default().to_string())
        .collect()
}

/// A song's vote on a collaborative playlist, from its voting buttons.
fn vote(v: &Value) -> Option<Vote> {
    let token = |button: &str, toggled: bool| -> Option<String> {
        let side = v.get(button)?.get("toggleButtonViewModel")?;
        let which = if toggled { "toggledButtonViewModel" } else { "defaultButtonViewModel" };
        let feedback = find(side.get(which)?, "feedbackEndpoint")?;
        string(feedback, "feedbackToken")
    };
    let state = v.get("initialState");
    let mine = match state.and_then(|s| s.get("status")).and_then(Value::as_str) {
        Some("VOTE_STATUS_UPVOTED") => VoteMine::Up,
        Some("VOTE_STATUS_DOWNVOTED") => VoteMine::Down,
        _ => VoteMine::None,
    };
    Some(Vote {
        votes: state.and_then(|s| s.get("votes")).and_then(Value::as_i64).unwrap_or(0),
        mine,
        up: token("upvoteButton", false)?,
        up_undo: token("upvoteButton", true)?,
        down: token("downvoteButton", false)?,
        down_undo: token("downvoteButton", true)?,
    })
}

/// The library toggle in an album's or playlist's menu: the playlist it
/// saves, and whether it is saved already. Songs use another kind of
/// toggle, so they give None.
fn library_toggle(r: &Value) -> Option<(String, bool)> {
    let entries = r.get("menu")?.get("menuRenderer")?.get("items")?.as_array()?;
    entries.iter().find_map(|entry| {
        let toggle = entry.get("toggleMenuServiceItemRenderer")?;
        let like = find(toggle.get("defaultServiceEndpoint")?, "likeEndpoint")?;
        let id = like.get("target").and_then(|t| string(t, "playlistId"))?;
        // A saved one's first action takes it out.
        let saved = like.get("status").and_then(Value::as_str) == Some("INDIFFERENT")
            || toggle.get("defaultText").map(text).is_some_and(|t| t.contains("Remove"));
        Some((id, saved))
    })
}

fn two_row_item(r: &Value) -> Item {
    let mut item = Item {
        title: r.get("title").map(text).unwrap_or_default(),
        subtitle: clean(r.get("subtitle").map(text).unwrap_or_default()),
        thumb: r.get("thumbnailRenderer").map(thumb).unwrap_or_default(),
        explicit: is_explicit(r),
        ..Item::default()
    };
    if let Some(ep) = r.get("navigationEndpoint") {
        apply_endpoint(ep, &mut item);
    }
    if let Some(subtitle) = r.get("subtitle") {
        take_links(subtitle, &mut item);
    }
    if item.video_id.is_none() {
        item.library = library_toggle(r);
        item.editable = r.get("menu").is_some_and(|menu| find(menu, "playlistEditorEndpoint").is_some());
    }
    item
}

fn panel_item(r: &Value) -> Item {
    let byline = r.get("longBylineText").or(r.get("shortBylineText"));
    let mut item = Item {
        kind: Kind::Song,
        title: r.get("title").map(text).unwrap_or_default(),
        subtitle: clean(byline.map(text).unwrap_or_default()),
        thumb: r.get("thumbnail").map(thumb).unwrap_or_default(),
        duration: r.get("lengthText").map(text).unwrap_or_default(),
        explicit: is_explicit(r),
        ..Item::default()
    };
    if let Some(ep) = r.get("navigationEndpoint") {
        apply_endpoint(ep, &mut item);
    }
    if let Some(id) = string(r, "videoId") {
        item.video_id = Some(id);
    }
    if let Some(byline) = byline {
        take_links(byline, &mut item);
    }
    item
}

/// Names an episode's show first in its line, where the artist of a song is.
fn name_show(item: &mut Item, show: &str) {
    let show = show.trim();
    if show.is_empty() {
        return;
    }
    let rest = item.subtitle.split(" • ").map(str::trim).filter(|p| !p.is_empty() && *p != "Episode" && *p != show);
    item.subtitle = ["Episode", show].into_iter().chain(rest).collect::<Vec<_>>().join(" • ");
}

/// The show a line of text links to, if it does.
fn linked_show(v: &Value) -> Option<&str> {
    let runs = v.get("runs")?.as_array()?;
    let run = runs.iter().find(|r| run_link(r).is_some_and(|(_, page)| page == "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE"))?;
    run.get("text")?.as_str()
}

/// An episode on a podcast's page: its title, "Episode" and the date or
/// views as search names one, and its length from the progress line.
fn episode_item(r: &Value) -> Item {
    let line = clean(r.get("subtitle").map(text).unwrap_or_default());
    let mut item = Item {
        title: r.get("title").map(text).unwrap_or_default(),
        subtitle: ["Episode", line.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" • "),
        thumb: r.get("thumbnail").map(thumb).unwrap_or_default(),
        duration: r
            .pointer("/playbackProgress/musicPlaybackProgressRenderer/durationText")
            .map(|t| clean(text(t)))
            .unwrap_or_default(),
        episode: true,
        // Only its start is ever shown, so only that is kept.
        about: r
            .get("description")
            .map(text)
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(300)
            .collect(),
        ..Item::default()
    };
    if let Some(ep) = r.get("onTap") {
        apply_endpoint(ep, &mut item);
    }
    // Its show, where episodes of several are listed.
    if let Some(show) = r.get("secondTitle") {
        name_show(&mut item, &text(show));
    }
    item
}

fn card_item(r: &Value) -> Item {
    let mut item = Item {
        title: r.get("title").map(text).unwrap_or_default(),
        subtitle: clean(r.get("subtitle").map(text).unwrap_or_default()),
        thumb: r.get("thumbnail").map(thumb).unwrap_or_default(),
        explicit: is_explicit(r),
        ..Item::default()
    };
    let endpoint = r
        .get("onTap")
        .or_else(|| r.get("title").and_then(|t| find(t, "navigationEndpoint")));
    if let Some(ep) = endpoint {
        apply_endpoint(ep, &mut item);
    }
    if let Some(subtitle) = r.get("subtitle") {
        take_links(subtitle, &mut item);
    }
    item
}

/// The item a header button starts, such as an artist's shuffle.
fn button_item(button: Option<&Value>) -> Option<Item> {
    let ep = find(button?, "navigationEndpoint")?;
    let mut item = Item::default();
    apply_endpoint(ep, &mut item);
    if let Some(w) = ep.get("watchEndpoint") {
        item.params = string(w, "params");
    }
    (item.video_id.is_some() || item.playlist_id.is_some()).then_some(item)
}

fn page_kind(label: &str) -> PageKind {
    match label {
        "Album" | "Audiobook" => PageKind::Album,
        "Single" | "EP" => PageKind::Single,
        "Playlist" | "Mix" => PageKind::Playlist,
        "Podcast" | "Show" => PageKind::Podcast,
        "Profile" => PageKind::Profile,
        _ => PageKind::Other,
    }
}

/// Builds the detail header from one of the header renderers. The generic
/// headers of Home and the like give None, and keep the plain title strip.
fn detail_header(key: &str, h: &Value) -> Option<Header> {
    let description = h.get("description");
    let about = description
        .and_then(|d| d.get("musicDescriptionShelfRenderer"))
        .and_then(|m| m.get("description"))
        .or(description)
        .map(text)
        .unwrap_or_default();
    // Wikipedia's credit line is long and says little.
    let about = about
        .split("\n\nFrom Wikipedia")
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let mut header = Header {
        title: h.get("title").map(text).unwrap_or_default(),
        about,
        thumb: h.get("thumbnail").map(thumb_best).unwrap_or_default(),
        ..Header::default()
    };
    match key {
        "musicImmersiveHeaderRenderer" => {
            header.kind = PageKind::Artist;
            header.label = "Artist".into();
            header.banner = !header.thumb.is_empty();
            let subscribe = h
                .get("subscriptionButton")
                .and_then(|b| b.get("subscribeButtonRenderer"));
            let mut meta = Vec::new();
            if let Some(s) = subscribe {
                let count = s
                    .get("longSubscriberCountText")
                    .map(text)
                    .filter(|t| !t.is_empty())
                    .or_else(|| {
                        s.get("subscriberCountText")
                            .map(text)
                            .filter(|t| !t.is_empty())
                            .map(|t| format!("{t} subscribers"))
                    });
                meta.extend(count);
                header.subscribed = Some(s.get("subscribed").and_then(Value::as_bool) == Some(true));
                header.channel_id = string(s, "channelId");
            }
            if let Some(monthly) = h.get("monthlyListenerCount").map(text) {
                if !monthly.is_empty() {
                    meta.push(monthly);
                }
            }
            header.meta = meta.join(" • ");
            header.shuffle = button_item(h.get("playButton"));
            header.radio = button_item(h.get("startRadioButton"));
        }
        "musicResponsiveHeaderRenderer" | "musicDetailHeaderRenderer" => {
            let subtitle = h.get("subtitle");
            let parts = subtitle.map(dot_parts).unwrap_or_default();
            header.label = parts.first().cloned().unwrap_or_default();
            header.kind = page_kind(&header.label);
            // A mix's page (Library > New > Mix's, say) leads with its
            // artists, not "Playlist"; its own playlist is a mix ("RD…").
            let mix = find(h, "playlistId").and_then(Value::as_str).is_some_and(|id| id.starts_with("RD"));
            if header.kind == PageKind::Other && mix {
                header.kind = PageKind::Playlist;
            }
            // The artist or owner: the strapline on albums, the avatar stack
            // on playlists, a run of the subtitle on the older header.
            let strapline = h.get("straplineTextOne");
            let runs = strapline
                .or(subtitle)
                .and_then(|s| s.get("runs"))
                .and_then(Value::as_array);
            let linked = runs
                .into_iter()
                .flatten()
                .find_map(|r| run_link(r).map(|(id, _)| (r, id)));
            if let Some(strapline) = strapline {
                header.byline = clean(text(strapline));
                header.byline_browse_id = linked.map(|(_, id)| id);
            } else if let Some((run, id)) = linked {
                header.byline = run.get("text").map(|t| clean(t.as_str().unwrap_or("").into())).unwrap_or_default();
                header.byline_browse_id = Some(id);
            } else if let Some(stack) = h.get("facepile").and_then(|f| f.get("avatarStackViewModel")) {
                header.byline = stack
                    .get("text")
                    .and_then(|t| string(t, "content"))
                    .unwrap_or_default();
                header.byline_browse_id = find(stack, "browseEndpoint").and_then(|b| string(b, "browseId"));
                // A collaborative playlist's stack opens Collaborate, and
                // its members stand in for the owner's name.
                let opens = find(stack, "showEngagementPanelEndpoint")
                    .and_then(|e| find(e, "tag"))
                    .and_then(Value::as_str);
                if opens == Some(crate::collab::PANEL_ID) {
                    header.members = avatars(stack);
                } else {
                    // Faces that open nothing of the user's: who the
                    // playlist is for, as a Taste match has them.
                    header.listeners = avatars(stack);
                }
            }
            let year = parts
                .iter()
                .skip(1)
                .find(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_digit()));
            let mut meta: Vec<String> = year.cloned().into_iter().collect();
            meta.extend(h.get("secondSubtitle").map(dot_parts).unwrap_or_default());
            header.meta = meta.join(" • ");
            // The bookmark button saves the album or playlist to the library.
            let buttons = h.get("buttons").and_then(Value::as_array);
            for button in buttons.into_iter().flatten() {
                let Some(toggle) = button.get("toggleButtonRenderer") else {
                    continue;
                };
                let Some(like) = find(toggle, "likeEndpoint") else {
                    continue;
                };
                header.playlist_id = like.get("target").and_then(|t| string(t, "playlistId"));
                header.liked = Some(toggle.get("isToggled").and_then(Value::as_bool) == Some(true));
            }
        }
        _ => return None,
    }
    Some(header)
}

/// The browse endpoint behind a shelf's "Show all" or "More" button.
fn shelf_more(v: &Value) -> Option<(String, Option<String>)> {
    let endpoint = v
        .get("bottomEndpoint")
        .or_else(|| find(v.get("header")?, "moreContentButton"))?;
    let browse = find(endpoint, "browseEndpoint")?;
    Some((string(browse, "browseId")?, string(browse, "params")))
}

#[derive(Default)]
struct Walker {
    page: Page,
    current: Option<usize>,
    loose: Option<usize>,
    has_header: bool,
}

impl Walker {
    fn push(&mut self, item: Item) {
        if item.title.is_empty() {
            return;
        }
        let index = match (self.current, self.loose) {
            (Some(i), _) => i,
            (None, Some(i)) => i,
            (None, None) => {
                self.page.shelves.push(Shelf::default());
                self.loose = Some(self.page.shelves.len() - 1);
                self.page.shelves.len() - 1
            }
        };
        self.page.shelves[index].items.push(item);
    }

    fn shelf(&mut self, v: &Value, carousel: bool) {
        let title = v
            .get("title")
            .or_else(|| v.get("header").and_then(|h| find(h, "title")))
            .map(text)
            .unwrap_or_default();
        self.page.shelves.push(Shelf {
            title,
            carousel,
            items: Vec::new(),
            more: shelf_more(v),
            ..Shelf::default()
        });
        let outer = self.current.replace(self.page.shelves.len() - 1);
        self.loose = None;
        for key in ["contents", "items"] {
            if let Some(children) = v.get(key) {
                self.walk(children);
            }
        }
        if self.page.continuation.is_none() {
            if let Some(c) = v.get("continuations") {
                self.walk(c);
            }
        }
        self.current = outer;
    }

    /// A card about to join the shelf being read: a carousel is wide while
    /// all its cards are (its first card decides, and any square card after
    /// turns it back), square otherwise.
    fn lay_out_card(&mut self, wide: bool) {
        if let Some(shelf) = self.current.and_then(|i| self.page.shelves.get_mut(i)) {
            if !shelf.carousel {
                return;
            }
            if wide && shelf.items.is_empty() && shelf.layout == Layout::Cards {
                shelf.layout = Layout::Wide;
            } else if !wide && shelf.layout == Layout::Wide {
                shelf.layout = Layout::Cards;
            }
        }
    }

    /// Sets the layout of the shelf being read, from whether it is a
    /// carousel. None leaves it as it is.
    fn lay_out(&mut self, pick: impl Fn(bool) -> Option<Layout>) {
        if let Some(shelf) = self.current.and_then(|i| self.page.shelves.get_mut(i)) {
            if let Some(layout) = pick(shelf.carousel) {
                shelf.layout = layout;
            }
        }
    }

    fn header(&mut self, key: &str, h: &Value) {
        if self.has_header {
            return;
        }
        self.has_header = true;
        self.page.header = detail_header(key, h);
        self.page.title = h.get("title").map(text).unwrap_or_default();
        let lines = ["straplineTextOne", "subtitle", "secondSubtitle"];
        let parts: Vec<String> = lines
            .iter()
            .filter_map(|k| h.get(*k))
            .map(|t| clean(text(t)))
            .filter(|s| !s.is_empty())
            .collect();
        self.page.subtitle = parts.join(" • ");
        self.page.thumb = h.get("thumbnail").map(thumb).unwrap_or_default();
    }

    fn walk(&mut self, v: &Value) {
        match v {
            Value::Array(list) => list.iter().for_each(|c| self.walk(c)),
            Value::Object(map) => {
                for (key, child) in map {
                    match key.as_str() {
                        "musicResponsiveListItemRenderer" => {
                            // Song rows in a carousel stack four to a column.
                            self.lay_out(|carousel| carousel.then_some(Layout::Grid));
                            self.push(list_item(child))
                        }
                        "musicTwoRowItemRenderer" => {
                            let item = two_row_item(child);
                            // Only a video is drawn in a video's shape, and a
                            // carousel takes that shape only while every card
                            // in it is one: a single video among playlists
                            // (as "Listen again" has) made them all wide.
                            let wide = item.video_id.is_some()
                                && string(child, "aspectRatio").is_some_and(|a| a.ends_with("16_9"));
                            self.lay_out_card(wide);
                            self.push(item)
                        }
                        "chipCloudChipRenderer" => {
                            let browse = child.get("navigationEndpoint").and_then(|e| e.get("browseEndpoint"));
                            let title = child.get("text").map(text).unwrap_or_default();
                            if let (Some(browse), false) = (browse, title.is_empty()) {
                                self.page.chips.push(Chip {
                                    title,
                                    browse_id: string(browse, "browseId").unwrap_or_default(),
                                    params: string(browse, "params"),
                                    selected: child.get("isSelected").and_then(Value::as_bool).unwrap_or(false),
                                });
                            }
                        }
                        // A mood or genre on "Moods & genres": its name, its
                        // colour and the page it opens.
                        "musicNavigationButtonRenderer" => {
                            let browse = child.get("clickCommand").and_then(|c| c.get("browseEndpoint"));
                            let title = child.get("buttonText").map(text).unwrap_or_default();
                            if let (Some(browse), false) = (browse, title.is_empty()) {
                                self.push(Item {
                                    title,
                                    browse_id: string(browse, "browseId"),
                                    params: string(browse, "params"),
                                    color: child
                                        .get("solid")
                                        .and_then(|s| s.get("leftStripeColor"))
                                        .and_then(Value::as_u64)
                                        .map(|c| c as u32),
                                    ..Item::default()
                                });
                            }
                        }
                        "musicMultiRowListItemRenderer" => self.push(episode_item(child)),
                        "playlistPanelVideoRenderer" => self.push(panel_item(child)),
                        "playlistPanelVideoWrapperRenderer" => {
                            if let Some(chosen) = song_of_wrapper(child) {
                                self.walk(chosen);
                            }
                        }
                        // The user's own playlist wraps the usual header.
                        "musicEditablePlaylistDetailHeaderRenderer" => {
                            self.walk(child);
                            if let Some(h) = self.page.header.as_mut() {
                                h.editable = true;
                                let edit = child.get("editHeader").and_then(|e| e.get("musicPlaylistEditHeaderRenderer"));
                                if let Some(edit) = edit {
                                    h.collaboration_settings = edit.get("collaborationSettingsCommand").is_some();
                                    h.privacy = match edit.get("privacy").and_then(Value::as_str) {
                                        Some("PUBLIC") => Some(0),
                                        Some("UNLISTED") => Some(1),
                                        Some("PRIVATE") => Some(2),
                                        _ => None,
                                    };
                                    h.vote_permission = edit
                                        .get("voteDropdown")
                                        .and_then(|d| find(d, "entries"))
                                        .and_then(Value::as_array)
                                        .and_then(|entries| {
                                            entries.iter().find_map(|e| {
                                                let item = e.get("dropdownItemRenderer")?;
                                                (item.get("isSelected")?.as_bool()?)
                                                    .then(|| item.get("int32Value")?.as_u64())
                                                    .flatten()
                                            })
                                        })
                                        .map(|v| v as u8);
                                }
                            }
                        }
                        "musicCarouselShelfRenderer" => self.shelf(child, true),
                        "gridRenderer" => self.shelf(child, true),
                        "musicShelfRenderer" if is_suggestions(child) => {}
                        "musicShelfRenderer"
                        | "musicPlaylistShelfRenderer"
                        | "playlistPanelRenderer" => self.shelf(child, false),
                        "musicCardShelfRenderer" => {
                            let item = card_item(child);
                            self.shelf(child, false);
                            if let Some(shelf) = self.page.shelves.last_mut() {
                                shelf.title = "Top result".into();
                                // The songs under the card read "Song • 2:38 •
                                // 35M plays", with no artist. They are the
                                // card's artist's, so lend them that one.
                                let artist = std::iter::once(&item)
                                    .chain(shelf.items.iter())
                                    .find(|i| i.kind == Kind::Artist && !i.title.is_empty())
                                    .map(|a| (a.title.clone(), a.browse_id.clone()))
                                    .or_else(|| item.artists.first().cloned());
                                if let Some(artist) = artist {
                                    for song in shelf.items.iter_mut() {
                                        if song.kind == Kind::Song && song.artists.is_empty() {
                                            song.artists.push(artist.clone());
                                        }
                                    }
                                }
                                if !item.title.is_empty() {
                                    shelf.items.insert(0, item);
                                }
                            }
                        }
                        "nextContinuationData" => {
                            if self.page.continuation.is_none() {
                                self.page.continuation = string(child, "continuation");
                            }
                        }
                        "continuationItemRenderer" => {
                            if self.page.continuation.is_none() {
                                self.page.continuation = find(child, "continuationCommand")
                                    .and_then(|c| string(c, "token"));
                            }
                        }
                        "menu" | "frameworkUpdates" | "responseContext" => {}
                        k if HEADERS.contains(&k) => self.header(k, child),
                        _ => self.walk(child),
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn page(v: &Value) -> Page {
    let mut walker = Walker::default();
    walker.walk(v);
    let mut page = walker.page;
    page.shelves.retain(|s| !s.items.is_empty());
    // "Listen again" comes on some of Home's chips (Energize) without the
    // way to all of it that it has on others (Romance). Its page is the
    // same one either way.
    for shelf in page.shelves.iter_mut().filter(|s| s.more.is_none() && s.title == "Listen again") {
        shelf.more = Some(("FEmusic_listen_again".into(), None));
    }
    // A show's own page leaves its name out of the episodes' lines.
    if let Some(show) = page.header.as_ref().map(|h| h.title.clone()) {
        let episodes = page.shelves.iter_mut().flat_map(|s| s.items.iter_mut());
        for item in episodes.filter(|i| i.episode && !i.subtitle.contains(&show)) {
            name_show(item, &show);
        }
    }
    // An artist's top songs lead the page as "Popular", five of them, with
    // the rest behind "Show all".
    if page.header.as_ref().is_some_and(|h| h.kind == PageKind::Artist) {
        if let Some(songs) = page
            .shelves
            .iter_mut()
            .find(|s| !s.carousel && (s.title == "Songs" || s.title == "Top songs"))
        {
            songs.title = super::POPULAR.into();
            if songs.more.is_some() {
                songs.items.truncate(5);
            }
        }
        crate::item_line::name_artist(&mut page);
    }
    let album = page.header.as_ref().is_some_and(|h| matches!(h.kind, PageKind::Album | PageKind::Single));
    for item in page.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
        if topic_song(item) && album {
            // The album's other tracks name only the artist.
            item.subtitle = item.subtitle.split(" • ").next().unwrap_or("").to_string();
        }
    }
    // Album tracks carry no artwork of their own. Use the album cover.
    if !page.thumb.is_empty() {
        for item in page.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
            if item.thumb.is_empty() {
                item.thumb = page.thumb.clone();
            }
        }
    }
    page
}

/// A song YouTube Music sends for a while as its artist's "- Topic" video,
/// the song's own audio under its cover: made the song it is, with the plain
/// artist and plays for views. False when `item` isn't one.
fn topic_song(item: &mut Item) -> bool {
    const TOPIC: &str = " - Topic";
    if item.video_id.is_none() || !item.subtitle.split(" • ").any(|part| part.ends_with(TOPIC)) {
        return false;
    }
    let part = |part: &str| match part {
        "Video" => "Song".to_string(),
        "1 view" => "1 play".to_string(),
        _ => match part.strip_suffix(" views") {
            Some(count) => format!("{count} plays"),
            None => part.strip_suffix(TOPIC).unwrap_or(part).to_string(),
        },
    };
    item.subtitle = item.subtitle.split(" • ").map(part).collect::<Vec<_>>().join(" • ");
    for (name, _) in item.artists.iter_mut() {
        if let Some(plain) = name.strip_suffix(TOPIC) {
            *name = plain.to_string();
        }
    }
    if item.thumb.contains(super::VIDEO_FRAME) {
        item.thumb.push_str(super::SONG_FRAME);
    }
    item.kind = Kind::Song;
    true
}

/// "Suggestions", which YouTube Music sometimes sends as the next part of a
/// playlist of the user's own. Left out: they aren't its songs, and played,
/// mixed, downloaded and synced as if they were. "Recommended" offers its own.
fn is_suggestions(shelf: &Value) -> bool {
    shelf.get("title").is_some_and(|title| text(title) == "Suggestions")
}

/// A queue row that wraps a music video with its song: the song, as
/// YouTube Music's song mode plays it, with its album cover rather than the
/// video's frame. The video stays when there is no song for it.
fn song_of_wrapper(wrapper: &Value) -> Option<&Value> {
    let primary = wrapper.get("primaryRenderer")?;
    let is_song = |v: &Value| find(v, "musicVideoType").and_then(Value::as_str) == Some("MUSIC_VIDEO_TYPE_ATV");
    if is_song(primary) {
        return Some(primary);
    }
    let counterpart = wrapper
        .get("counterpart")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("counterpartRenderer"))
        .find(|c| is_song(c));
    Some(counterpart.unwrap_or(primary))
}

/// Whether the song of a `next` response is liked, from the player's like
/// button: "LIKE" is liked, "INDIFFERENT" or "DISLIKE" is not. Only the
/// player's own button counts, not those in the queue's rows.
/// Whether a `next` response's song is liked. The player's own button first,
/// in either of the shapes YouTube sends (accounts in its newer layout get a
/// view model with a `likeStatusEntity`); failing that, the button on the
/// song's own queue row, matched by its video id, since another row's is
/// about another song.
pub fn like_status(v: &Value, video_id: &str) -> Option<bool> {
    let from_overlay = find(v, "playerOverlays").and_then(|overlay| {
        find(overlay, "likeButtonRenderer")
            .and_then(|b| b.get("likeStatus"))
            .or_else(|| find(overlay, "likeStatusEntity").and_then(|e| e.get("likeStatus")))
            .and_then(Value::as_str)
    });
    let status = from_overlay.or_else(|| row_like_status(v, video_id))?;
    Some(status == "LIKE")
}

/// The like status of the button whose target is `video_id`, anywhere in
/// `v`, menus included.
fn row_like_status<'a>(v: &'a Value, video_id: &str) -> Option<&'a str> {
    match v {
        Value::Object(map) => {
            if let Some(button) = map.get("likeButtonRenderer") {
                let target = button.pointer("/target/videoId").and_then(Value::as_str);
                if target == Some(video_id) {
                    if let Some(status) = button.get("likeStatus").and_then(Value::as_str) {
                        return Some(status);
                    }
                }
            }
            map.values().find_map(|c| row_like_status(c, video_id))
        }
        Value::Array(list) => list.iter().find_map(|c| row_like_status(c, video_id)),
        _ => None,
    }
}

/// Browse id of the lyrics tab inside a `next` response.
pub fn lyrics_browse_id(v: &Value) -> Option<String> {
    let tabs = find(v, "watchNextTabbedResultsRenderer")?
        .get("tabs")?
        .as_array()?;
    tabs.iter().find_map(|tab| {
        let endpoint = tab
            .get("tabRenderer")?
            .get("endpoint")?
            .get("browseEndpoint")?;
        let page_type = find(endpoint, "pageType")?.as_str()?;
        (page_type == "MUSIC_PAGE_TYPE_TRACK_LYRICS")
            .then(|| string(endpoint, "browseId"))
            .flatten()
    })
}

pub fn lyrics(v: &Value) -> Option<String> {
    let shelf = find(v, "musicDescriptionShelfRenderer")?;
    let body = text(shelf.get("description")?);
    let footer = shelf.get("footer").map(text).unwrap_or_default();
    Some(if footer.is_empty() {
        body
    } else {
        format!("{body}\n\n{footer}")
    })
}

/// Completed queries and items from a `get_search_suggestions` response.
/// Past searches come back as history suggestions and count as queries.
pub fn suggestions(v: &Value) -> (Vec<String>, Vec<Item>) {
    fn queries(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                for (key, child) in map {
                    if key == "searchSuggestionRenderer" || key == "historySuggestionRenderer" {
                        let query = find(child, "searchEndpoint")
                            .and_then(|e| string(e, "query"))
                            .or_else(|| child.get("suggestion").map(text))
                            .unwrap_or_default();
                        if !query.is_empty() && !out.contains(&query) {
                            out.push(query);
                        }
                    } else {
                        queries(child, out);
                    }
                }
            }
            Value::Array(list) => list.iter().for_each(|c| queries(c, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    queries(v, &mut found);
    // YouTube Music can suggest one song twice, as its single and as the
    // album's track: the same title and line under it. The first stays.
    let mut items: Vec<Item> = Vec::new();
    for item in page(v).shelves.into_iter().flat_map(|s| s.items) {
        let same = |o: &Item| o.title.eq_ignore_ascii_case(&item.title) && o.subtitle == item.subtitle;
        if !items.iter().any(same) {
            items.push(item);
        }
    }
    (found, items)
}

/// The signed in account: its name, picture and handle.
pub struct Account {
    /// YouTube's own id for it. Empty when the answer has none.
    pub id: String,
    pub name: String,
    /// A link to its picture. Empty when it has none.
    pub photo: String,
    /// Its @handle. Empty when it has none.
    pub handle: String,
}

pub fn account(v: &Value) -> Option<Account> {
    let header = find(v, "activeAccountHeaderRenderer")?;
    let name = text(header.get("accountName")?);
    // The biggest on offer, as the profile page shows it large.
    let photo = header.get("accountPhoto").map(thumb_best).unwrap_or_default();
    let photo = if photo.starts_with("//") { format!("https:{photo}") } else { photo };
    let handle = header.get("channelHandle").map(text).unwrap_or_default();
    let id = v.pointer("/responseContext/mainAppWebResponseContext/datasyncId").and_then(Value::as_str).unwrap_or_default().to_string();
    Some(Account { id, name, photo, handle })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_library_artist_opens_their_artist_page() {
        assert_eq!(super::super::model::artist_page("MPLAUCabc"), "UCabc");
        assert_eq!(super::super::model::artist_page("MPREb_1"), "MPREb_1");
        assert_eq!(super::super::model::artist_page("MPLAXYZ"), "MPLAXYZ");
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn a_topic_video_is_the_song_it_plays() {
        let row = |line: &str, artist: &str| Item {
            video_id: Some("a".into()),
            subtitle: line.into(),
            thumb: "https://i.ytimg.com/vi/a/sddefault.jpg?sqp=x".into(),
            artists: vec![(artist.into(), Some("UCa".into()))],
            ..Item::default()
        };
        // As Home, a search and a playlist word it.
        for (line, plain) in [
            ("Shelly - Topic • 1.9M views", "Shelly • 1.9M plays"),
            ("Video • Shelly - Topic • 1 view", "Song • Shelly • 1 play"),
            ("Shelly - Topic", "Shelly"),
        ] {
            let mut item = row(line, "Shelly - Topic");
            assert!(topic_song(&mut item));
            assert_eq!(item.subtitle, plain);
            assert_eq!(item.artists[0], ("Shelly".to_string(), Some("UCa".to_string())));
            assert!(!super::super::is_video(&item), "{line}");
        }
        let mut video = row("Shelly • 1.9M views", "Shelly");
        assert!(!topic_song(&mut video));
        assert!(super::super::is_video(&video));
    }

    #[test]
    fn the_account_has_its_id_name_and_picture() {
        let v = json!({
            "responseContext": {"mainAppWebResponseContext": {"datasyncId": "123||"}},
            "header": {"activeAccountHeaderRenderer": {
                "accountName": {"runs": [{"text": "Eli"}]},
                "accountPhoto": {"thumbnails": [{"url": "//yt3.ggpht.com/a=s108", "width": 108, "height": 108}]},
                "channelHandle": {"runs": [{"text": "@eli"}]}
            }}
        });
        let account = account(&v).expect("an account");
        assert_eq!((account.id.as_str(), account.name.as_str(), account.handle.as_str()), ("123||", "Eli", "@eli"));
        assert!(account.photo.starts_with("https://yt3.ggpht.com/"));
    }

    #[test]
    fn parses_mood_buttons_with_their_colour() {
        let v = json!({"contents": {"gridRenderer": {
            "header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Moods & moments"}]}}},
            "items": [{"musicNavigationButtonRenderer": {
                "buttonText": {"runs": [{"text": "Chill"}]},
                "solid": {"leftStripeColor": 4282545907u64},
                "clickCommand": {"browseEndpoint": {
                    "browseId": "FEmusic_moods_and_genres_category", "params": "ggMPOg1uX1"
                }}
            }}]
        }}});
        let page = page(&v);
        let item = page.shelves.iter().flat_map(|s| &s.items).next().expect("a mood");
        assert_eq!(item.title, "Chill");
        assert_eq!(item.browse_id.as_deref(), Some("FEmusic_moods_and_genres_category"));
        assert_eq!(item.params.as_deref(), Some("ggMPOg1uX1"));
        assert_eq!(item.color, Some(4282545907));
    }

    #[test]
    fn only_the_users_own_playlist_is_editable() {
        let card = |id: &str, entry: serde_json::Value| json!({"musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": id}]},
            "navigationEndpoint": {"browseEndpoint": {"browseId": id}},
            "menu": {"menuRenderer": {"items": [entry]}}
        }});
        let own = json!({"menuNavigationItemRenderer": {"navigationEndpoint": {"playlistEditorEndpoint": {"playlistId": "PL1"}}}});
        let saved = json!({"toggleMenuServiceItemRenderer": {"defaultServiceEndpoint": {"likeEndpoint": {
            "status": "INDIFFERENT", "target": {"playlistId": "PL2"}
        }}}});
        let page = page(&json!({"contents": {"gridRenderer": {"items": [card("VLPL1", own), card("VLPL2", saved)]}}}));
        let items: Vec<_> = page.shelves.iter().flat_map(|s| &s.items).collect();
        assert_eq!(items.iter().map(|i| i.editable).collect::<Vec<_>>(), [true, false]);
        assert_eq!(items[1].library, Some(("PL2".into(), true)));
    }

    #[test]
    fn only_a_carousel_of_videos_is_wide() {
        let video = |id: &str| json!({"musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": id}]},
            "aspectRatio": "MUSIC_TWO_ROW_ITEM_THUMBNAIL_ASPECT_RATIO_RECTANGLE_16_9",
            "navigationEndpoint": {"watchEndpoint": {"videoId": id}}
        }});
        // A playlist YouTube marks 16:9 all the same, as "Listen again" can.
        let playlist = json!({"musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": "Eli's Music"}]},
            "aspectRatio": "MUSIC_TWO_ROW_ITEM_THUMBNAIL_ASPECT_RATIO_RECTANGLE_16_9",
            "navigationEndpoint": {"browseEndpoint": {"browseId": "VLPL1"}}
        }});
        let carousel = |items: Vec<serde_json::Value>| page(&json!({"contents": {"musicCarouselShelfRenderer": {
            "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": "Shelf"}]}}},
            "contents": items
        }}}));
        assert_eq!(carousel(vec![video("a"), video("b")]).shelves[0].layout, Layout::Wide);
        assert_eq!(carousel(vec![video("a"), playlist.clone()]).shelves[0].layout, Layout::Cards);
        assert_eq!(carousel(vec![playlist.clone(), video("a")]).shelves[0].layout, Layout::Cards);
        assert_eq!(carousel(vec![playlist]).shelves[0].layout, Layout::Cards);
    }

    #[test]
    fn parses_a_shelf_with_a_song() {
        let v = json!({"contents": {"musicShelfRenderer": {
            "title": {"runs": [{"text": "Songs"}]},
            "contents": [{"musicResponsiveListItemRenderer": {
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "One More Time"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Daft Punk"}, {"text": " • "}]}}}
                ],
                "fixedColumns": [{"musicResponsiveListItemFixedColumnRenderer": {"text": {"runs": [{"text": "5:21"}]}}}],
                "playlistItemData": {"videoId": "abc"}
            }}],
            "continuations": [{"nextContinuationData": {"continuation": "tok"}}]
        }}});
        let page = page(&v);
        assert_eq!(page.shelves.len(), 1);
        assert_eq!(page.shelves[0].title, "Songs");
        let song = &page.shelves[0].items[0];
        assert_eq!(song.kind, Kind::Song);
        assert_eq!(song.title, "One More Time");
        assert_eq!(song.subtitle, "Daft Punk");
        assert_eq!(song.video_id.as_deref(), Some("abc"));
        assert_eq!(song.duration_secs(), 321.0);
        assert_eq!(page.continuation.as_deref(), Some("tok"));
    }

    #[test]
    fn suggestions_are_not_part_of_the_playlist() {
        let row = json!({"musicResponsiveListItemRenderer": {
            "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Man I Need"}]}}}],
            "playlistItemData": {"videoId": "abc"}
        }});
        let next = |title: &str| {
            page(&json!({"continuationContents": {"sectionListContinuation": {"contents": [{"musicShelfRenderer": {
                "title": {"runs": [{"text": title}]},
                "contents": [row],
                "continuations": [{"nextContinuationData": {"continuation": "tok"}}]
            }}]}}}))
        };
        let suggested = next("Suggestions");
        assert!(suggested.shelves.is_empty() && suggested.continuation.is_none());
        assert_eq!(next("Songs").shelves[0].items.len(), 1);
    }

    #[test]
    fn takes_the_length_out_of_a_collaborative_playlists_subtitle() {
        let v = json!({"contents": {"musicShelfRenderer": {
            "contents": [{"musicResponsiveListItemRenderer": {
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "TF?"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Don Toliver"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "2:43"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Grand Theft Auto VI: The Album"}]}}}
                ],
                "playlistItemData": {"videoId": "abc"}
            }}]
        }}});
        let song = &page(&v).shelves[0].items[0];
        assert_eq!(song.subtitle, "Don Toliver • Grand Theft Auto VI: The Album");
        assert_eq!(song.duration, "2:43");
    }

    fn artist_run(name: &str, id: &str) -> Value {
        json!({"text": name, "navigationEndpoint": {"browseEndpoint": {"browseId": id,
            "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig":
                {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}})
    }

    #[test]
    fn a_queued_video_plays_as_its_song() {
        let row = |id: &str, kind: &str| {
            json!({"playlistPanelVideoRenderer": {
                "videoId": id,
                "title": {"runs": [{"text": "T"}]},
                "navigationEndpoint": {"watchEndpoint": {"videoId": id, "watchEndpointMusicSupportedConfigs":
                    {"watchEndpointMusicConfig": {"musicVideoType": kind}}}}
            }})
        };
        let wrapper = |primary: Value, counterpart: Value| {
            json!({"playlistPanelVideoWrapperRenderer": {
                "primaryRenderer": primary,
                "counterpart": [{"counterpartRenderer": counterpart}]
            }})
        };
        let video = wrapper(row("mv", "MUSIC_VIDEO_TYPE_OMV"), row("song", "MUSIC_VIDEO_TYPE_ATV"));
        let chosen = song_of_wrapper(&video["playlistPanelVideoWrapperRenderer"]).unwrap();
        assert_eq!(chosen["playlistPanelVideoRenderer"]["videoId"], "song");
        // Already the song: kept.
        let song = wrapper(row("song", "MUSIC_VIDEO_TYPE_ATV"), row("mv", "MUSIC_VIDEO_TYPE_OMV"));
        let chosen = song_of_wrapper(&song["playlistPanelVideoWrapperRenderer"]).unwrap();
        assert_eq!(chosen["playlistPanelVideoRenderer"]["videoId"], "song");
    }

    #[test]
    fn reads_the_players_like_status() {
        let next = |status: &str| {
            json!({
                "contents": {"queue": [{"likeButtonRenderer": {"likeStatus": "LIKE"}}]},
                "playerOverlays": {"playerOverlayRenderer": {"actions": [
                    {"likeButtonRenderer": {"likeStatus": status}}]}}
            })
        };
        assert_eq!(like_status(&next("LIKE"), "song"), Some(true));
        assert_eq!(like_status(&next("INDIFFERENT"), "song"), Some(false));
        // A queue row's button is not the player's.
        assert_eq!(like_status(&json!({"contents": {"likeButtonRenderer": {"likeStatus": "LIKE"}}}), "song"), None);
        // The newer view model in the overlay.
        let model = json!({"playerOverlays": {"playerOverlayRenderer": {"actions": [
            {"segmentedLikeDislikeButtonViewModel": {"likeButtonViewModel": {"likeButtonViewModel": {
                "likeStatusEntity": {"key": "k", "likeStatus": "LIKE"}}}}}]}}});
        assert_eq!(like_status(&model, "song"), Some(true));
        // No overlay: the song's own row, inside its menu; another row's is not used.
        let rows = json!({"contents": {"queue": [
            {"playlistPanelVideoRenderer": {"videoId": "other", "menu": {"menuRenderer": {"topLevelButtons": [
                {"likeButtonRenderer": {"target": {"videoId": "other"}, "likeStatus": "INDIFFERENT"}}]}}}},
            {"playlistPanelVideoRenderer": {"videoId": "song", "menu": {"menuRenderer": {"topLevelButtons": [
                {"likeButtonRenderer": {"target": {"videoId": "song"}, "likeStatus": "LIKE"}}]}}}}]}});
        assert_eq!(like_status(&rows, "song"), Some(true));
        assert_eq!(like_status(&rows, "missing"), None);
    }

    #[test]
    fn reads_an_album_header() {
        // The shape music.youtube.com sent for Random Access Memories.
        let v = json!({"contents": [{"musicResponsiveHeaderRenderer": {
            "title": {"runs": [{"text": "Random Access Memories"}]},
            "subtitle": {"runs": [{"text": "Album"}, {"text": " • "}, {"text": "2013"}]},
            "straplineTextOne": {"runs": [artist_run("Daft Punk", "UC1")]},
            "secondSubtitle": {"runs": [{"text": "13 songs"}, {"text": " • "}, {"text": "1 hour, 14 minutes"}]},
            "description": {"musicDescriptionShelfRenderer": {"description": {"runs": [
                {"text": "The fourth album.\n\nFrom Wikipedia (link)"}]}}},
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                {"url": "small", "width": 60}, {"url": "big", "width": 544}]}}},
            "buttons": [{"toggleButtonRenderer": {"isToggled": false,
                "defaultServiceEndpoint": {"likeEndpoint": {"status": "LIKE", "target": {"playlistId": "OLAK1"}}}}}]
        }}]});
        let header = page(&v).header.expect("a header");
        assert_eq!(header.kind, PageKind::Album);
        assert_eq!(header.label, "Album");
        assert_eq!(header.byline, "Daft Punk");
        assert_eq!(header.byline_browse_id.as_deref(), Some("UC1"));
        assert_eq!(header.meta, "2013 • 13 songs • 1 hour, 14 minutes");
        assert_eq!(header.about, "The fourth album.");
        assert_eq!(header.thumb, "big");
        assert_eq!(header.liked, Some(false));
        assert_eq!(header.playlist_id.as_deref(), Some("OLAK1"));
    }

    #[test]
    fn reads_an_artist_header() {
        let v = json!({"header": {"musicImmersiveHeaderRenderer": {
            "title": {"runs": [{"text": "Daft Punk"}]},
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                {"url": "banner", "width": 1080}]}}},
            "monthlyListenerCount": {"runs": [{"text": "65.9M monthly audience"}]},
            "subscriptionButton": {"subscribeButtonRenderer": {"subscribed": true, "channelId": "UC2",
                "longSubscriberCountText": {"runs": [{"text": "7.22M subscribers"}]}}},
            "playButton": {"buttonRenderer": {"navigationEndpoint": {"watchEndpoint":
                {"videoId": "v1", "playlistId": "RDAO1", "params": "shuffle"}}}}
        }}, "contents": {"musicShelfRenderer": {
            "title": {"runs": [{"text": "Top songs"}]},
            "bottomEndpoint": {"browseEndpoint": {"browseId": "VLOLAK2", "params": "p"}},
            "contents": (0..7).map(|i| json!({"musicResponsiveListItemRenderer": {
                "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": format!("song {i}")}]}}}],
                "playlistItemData": {"videoId": format!("v{i}")}}})).collect::<Vec<_>>()
        }}});
        let page = page(&v);
        let header = page.header.expect("a header");
        assert_eq!(header.kind, PageKind::Artist);
        assert!(header.banner);
        assert_eq!(header.subscribed, Some(true));
        assert_eq!(header.channel_id.as_deref(), Some("UC2"));
        assert_eq!(header.meta, "7.22M subscribers • 65.9M monthly audience");
        let shuffle = header.shuffle.expect("a shuffle button");
        assert_eq!(shuffle.params.as_deref(), Some("shuffle"));
        assert_eq!(page.shelves[0].title, "Popular");
        assert_eq!(page.shelves[0].items.len(), 5);
        assert_eq!(
            page.shelves[0].more,
            Some(("VLOLAK2".to_string(), Some("p".to_string())))
        );
    }

    #[test]
    fn reads_a_podcasts_episodes() {
        let v = json!({"musicShelfRenderer": {"contents": [{"musicMultiRowListItemRenderer": {
            "title": {"runs": [{"text": "Our D23 Expo Reactions"}]},
            "subtitle": {"runs": [{"text": "1.9K views"}, {"text": " • "}]},
            "description": {"runs": [{"text": "Roger and Mat\n\ndiscuss  the news."}]},
            "playbackProgress": {"musicPlaybackProgressRenderer": {
                "durationText": {"runs": [{"text": " • "}, {"text": "44 min"}]}}},
            "onTap": {"watchEndpoint": {"videoId": "e1", "params": "8gEDmAEI"}}
        }}]}});
        let episode = &page(&v).shelves[0].items[0];
        assert_eq!(episode.title, "Our D23 Expo Reactions");
        assert_eq!(episode.subtitle, "Episode • 1.9K views");
        assert_eq!(episode.duration, "44 min");
        assert_eq!(episode.video_id.as_deref(), Some("e1"));
        assert_eq!(episode.kind, Kind::Song);
        assert!(episode.episode);
        assert_eq!(episode.about, "Roger and Mat discuss the news.");
        assert_eq!(episode.episode_line(), "1.9K views • 44 min");
    }

    #[test]
    fn an_episode_names_its_show_where_a_song_names_its_artist() {
        let show = json!({"runs": [{"text": "Smosh Mouth", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPSPPL0",
            "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE"}}}}}]});
        let home = json!({"musicShelfRenderer": {"contents": [{"musicMultiRowListItemRenderer": {
            "title": {"runs": [{"text": "Meet Eli!"}]},
            "subtitle": {"runs": [{"text": "343K views"}, {"text": " • "}, {"text": "Nov 7"}]},
            "secondTitle": show,
            "onTap": {"watchEndpoint": {"videoId": "e1"}}
        }}]}});
        assert_eq!(page(&home).shelves[0].items[0].subtitle, "Episode • Smosh Mouth • 343K views • Nov 7");
        let mut runs = vec![json!({"text": "Nov 7"}), json!({"text": " • "})];
        runs.extend(show["runs"].as_array().unwrap().iter().cloned());
        let search = list_item(&json!({
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Meet Eli!"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": runs}}}
            ],
            "playlistItemData": {"videoId": "e1"}
        }));
        assert_eq!(search.subtitle, "Episode • Smosh Mouth • Nov 7");
    }

    #[test]
    fn keeps_artist_and_album_links_of_a_playlist_row() {
        let v = json!({"musicPlaylistShelfRenderer": {"contents": [{"musicResponsiveListItemRenderer": {
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Get Lucky"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                    artist_run("Daft Punk", "UC1"), {"text": " & "}, artist_run("Pharrell Williams", "UC3")]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Random Access Memories",
                    "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_1",
                        "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig":
                            {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}}}}]}}}
            ],
            "playlistItemData": {"videoId": "v1"}
        }}]}});
        let song = &page(&v).shelves[0].items[0];
        assert_eq!(song.subtitle, "Daft Punk & Pharrell Williams • Random Access Memories");
        assert_eq!(
            song.artists,
            vec![
                ("Daft Punk".to_string(), Some("UC1".to_string())),
                ("Pharrell Williams".to_string(), Some("UC3".to_string()))
            ]
        );
        assert_eq!(
            song.album,
            Some(("Random Access Memories".to_string(), "MPREb_1".to_string()))
        );
    }

    #[test]
    fn a_top_result_keeps_its_explicit_badge() {
        let card = |badges: Value| {
            let v = json!({"musicCardShelfRenderer": {
                "title": {"runs": [{"text": "Too Many Nights"}]},
                "onTap": {"watchEndpoint": {"videoId": "v1"}},
                "subtitleBadges": badges
            }});
            page(&v).shelves[0].items[0].explicit
        };
        assert!(card(json!([{"musicInlineBadgeRenderer": {"icon": {"iconType": "MUSIC_EXPLICIT_BADGE"}}}])));
        assert!(!card(json!([])));
    }

    #[test]
    fn loose_items_do_not_join_the_previous_shelf() {
        let row = |title: &str| {
            json!({"musicResponsiveListItemRenderer": {"flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": title}]}}}]}})
        };
        let v = json!([
            {"musicShelfRenderer": {"title": {"runs": [{"text": "A"}]}, "contents": [row("one")]}},
            {"itemSectionRenderer": {"contents": [row("two")]}},
            {"itemSectionRenderer": {"contents": [row("three")]}}
        ]);
        let page = page(&v);
        assert_eq!(page.shelves.len(), 2);
        assert_eq!(page.shelves[1].items.len(), 2);
    }
}
