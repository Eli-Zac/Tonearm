//! What an item's menu offers: a right click on the desktop, a long press
//! on the phone. Both apps read the one arrangement made here.
//!
//! Also the fetching a line leads to that isn't one call: an album's or
//! playlist's songs, and an artist's shuffle or radio.

use crate::dj::live;
use crate::innertube::model::{Item, Kind, Page, PageKind, Shelf};
use crate::innertube::{self, Client};
use crate::party_list::Pick;
use crate::{karaoke, offline, quick_access, spotify};

/// What the app knows that the menu depends on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Context<'a> {
    /// Its album has been asked for since the menu opened, if it came with none.
    pub album_looked: bool,
    /// The id of the page the menu is over, which it doesn't offer to go to.
    pub page: Option<&'a str>,
    pub signed_in: bool,
    /// The item is the song playing.
    pub playing: bool,
    /// The song is known to be liked.
    pub liked: bool,
    /// The artist is followed, as those the library lists are.
    pub followed: bool,
    /// The app keeps downloads, so offers to download.
    pub downloads: bool,
    /// The song playing mixes into the next, or just mixed in from the
    /// last: its menu offers Share transition.
    pub mix: bool,
    /// A mix Tonearm made was heard (`mix_report::last`): the song playing's
    /// menu offers Report last mix.
    pub last_mix: bool,
    /// A computer can enhance songs' vocals for this device (developers).
    pub enhances: bool,
    /// A Party's guest may play a song at once for everyone.
    pub party_now: bool,
    /// The song is up next in the queue, and the user may take it out.
    pub queued: bool,
    /// It can be swapped for another in the Party's queue.
    pub swap: bool,
    /// Pinned to Quick access.
    pub pinned: bool,
    /// The playlist is the user's own.
    pub own: bool,
    /// The menu is on the playlist's own page, whose songs can be reordered.
    pub on_page: bool,
    /// A play button, or a shuffle or download one, is right beside where the
    /// menu opens (a card's, a page's own), so the menu doesn't offer it again.
    pub play_beside: bool,
    pub shuffle_beside: bool,
    pub download_beside: bool,
    /// So is the tick that saves it, or an artist's Follow, on its own page.
    pub save_beside: bool,
    pub follow_beside: bool,
    /// This device plays the song, so its sound can be lined up.
    pub sound_sync: bool,
}

impl Context<'_> {
    /// Whether the page `id` is the one the menu is over.
    fn is_here(&self, id: &str) -> bool {
        self.page.is_some_and(|page| innertube::same_artist(page, id))
    }
}

/// A line's icon, which each app draws from its own set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Shuffle,
    PlayNext,
    AddQueue,
    /// Adding to a playlist, or saving to the library: a plus in a circle.
    AddPlaylist,
    Artist,
    Album,
    Radio,
    Download,
    Trash,
    Heart,
    Open,
    Library,
    /// Saved, or followed.
    Check,
    Pin,
    Edit,
    /// The order of a list.
    Order,
    Swap,
    Speaker,
    /// Reporting a mix: each app's warning circle.
    Report,
    Share,
    /// A song's vocals: each app's lyrics microphone.
    Vocals,
    More,
}

/// What a line does, to the item its menu is for unless it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    PlayNext,
    AddToQueue,
    /// Plays the song at once in the Party, for everyone.
    PlayForAll,
    RemoveFromQueue,
    SwapSong,
    /// Opens a page: an artist's, an album's, the item's own.
    Browse(String),
    /// Opens the album of a song that came without one (Home's cards,
    /// search rows, music videos), found first by
    /// `song_version::album_of`.
    FindAlbum,
    /// Opens `Menu::artists`.
    Artists,
    /// Opens `Menu::more`.
    More,
    /// The song, then its radio.
    SongRadio,
    /// An artist's radio, by their page's id.
    ArtistRadio(String),
    /// An artist's shuffle, by their page's id.
    ArtistShuffle(String),
    Download,
    RemoveDownload,
    /// Saves the song as an audio file where the user picks.
    SaveToFile,
    /// Has the song's Enhanced vocals made next (docs/tonearm-lab.md).
    Enhance,
    /// Likes a song that isn't the one playing.
    Like,
    /// Likes or unlikes the song playing, as its heart does.
    LikePlaying,
    /// Lists the user's playlists, to put the song in one.
    AddToPlaylist,
    /// Fetches an album's or playlist's songs and plays them.
    Play,
    Shuffle,
    DownloadAll,
    /// Lets go of the downloaded list with this page id (`offline::lists`).
    RemoveDownloads(String),
    /// Saves an album or playlist to the library, or takes it out.
    Library { playlist: String, save: bool },
    /// Whether it is saved, or the user's own, is not known from the list it
    /// was in: its page says. Holds the place of Save or Edit until then.
    Finding,
    /// Follows an artist's channel, or stops.
    Follow { channel: String, follow: bool },
    EditPlaylist,
    EditOrder,
    /// Pins to Quick access, or unpins.
    TogglePin,
    /// Lists Quick access's folders, to move the pin into one.
    MovePin,
    SoundSync,
    /// Shares the mix into or out of the song playing as a link
    /// (docs/transition-share.md).
    ShareTransition,
    /// Reports the last mix heard as sounding off (docs/mix-reports.md).
    ReportMix,
    /// Shares this link to the item, on YouTube Music or Spotify.
    Share(String),
}

/// What a menu's lines are grouped by, in this order, with a line between
/// two groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Does something with the item.
    Do,
    /// Goes to its album or artist.
    Go,
    More,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: String,
    /// Under the label: the album or artist gone to. Empty for none.
    pub detail: String,
    /// `detail` is made up, holding the place of one being looked up.
    pub finding: bool,
    /// The label where there is little room, as under a button's icon.
    pub short: String,
    pub icon: Icon,
    pub action: Action,
    /// It is so already: liked, saved, followed, pinned.
    pub on: bool,
}

impl Line {
    fn new(label: impl Into<String>, icon: Icon, action: Action) -> Self {
        let label = label.into();
        Line { short: label.clone(), label, detail: String::new(), finding: false, icon, action, on: false }
    }

    fn short(self, short: &str) -> Self {
        Line { short: short.into(), ..self }
    }

    fn on(self, on: bool) -> Self {
        Line { on, ..self }
    }

    fn detail(self, detail: &str) -> Self {
        Line { detail: detail.into(), ..self }
    }

    pub fn group(&self) -> Group {
        match self.action {
            // Open is the item itself, not a way on from it.
            _ if self.icon == Icon::Open => Group::Do,
            Action::Browse(_) | Action::FindAlbum | Action::Artists => Group::Go,
            Action::More => Group::More,
            _ => Group::Do,
        }
    }
}

/// An item's menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    /// The big buttons, three at most. Each place has one meaning in every
    /// menu, so the hand learns it: the first starts (or pins what plays
    /// already), the middle keeps, the last is always Share.
    pub buttons: Vec<Line>,
    /// A song's heart.
    pub like: Option<Line>,
    pub lines: Vec<Line>,
    /// What Go to artist opens for a song by several.
    pub artists: Vec<Line>,
    /// What More opens.
    pub more: Vec<Line>,
}

impl Menu {
    /// The heart as a line, just above the download or last of its group, for a menu without the
    /// song's name to put it beside.
    pub fn like_in_lines(&mut self) {
        if let Some(like) = self.like.take() {
            let at = self.lines.iter().position(|line| matches!(line.action, Action::Download | Action::RemoveDownload) || line.group() != Group::Do);
            self.lines.insert(at.unwrap_or(self.lines.len()), like);
        }
    }

    /// Adds the lines that aren't used much behind More, or the only one of
    /// them as it is, and puts the lines in their groups.
    fn fold(&mut self, mut more: Vec<Line>) {
        if more.len() > 1 {
            self.lines.push(Line::new("More", Icon::More, Action::More));
            self.more = more;
        } else {
            self.lines.append(&mut more);
        }
        self.lines.sort_by_key(Line::group);
    }
}

/// An album or playlist that can be fetched for its songs from YouTube
/// Music. A Spotify playlist cannot: its songs are matched as its page
/// opens, so its menu offers Open instead.
pub fn is_collection(item: &Item) -> bool {
    // Tonearm DJ has no list either.
    let no_songs = item.browse_id.as_deref().is_some_and(|id| id.starts_with(spotify::PREFIX) || id == live::ID);
    item.video_id.is_none()
        && !no_songs
        && (matches!(item.kind, Kind::Album | Kind::Playlist)
            || item.browse_id.as_deref().is_some_and(|id| {
                id.starts_with("MPREb_") || id.starts_with("VL") || id.starts_with("OLAK")
            }))
}

/// A page whose artists are all followed: the library or one of its
/// lists, by its browse id.
pub fn is_library_page(id: &str) -> bool {
    id.starts_with("FEmusic_library") || id.starts_with("FEmusic_liked")
}

/// `item`'s menu: a song's, an artist's, an album's or playlist's, or Open
/// for anything else with a page.
pub fn menu(item: &Item, context: &Context) -> Menu {
    if let Some(video_id) = &item.video_id {
        song_menu(item, video_id, context)
    } else if let (Kind::Artist, Some(id)) = (item.kind, &item.browse_id) {
        artist_menu(item, id, context)
    } else if is_collection(item) {
        list_menu(item, context)
    } else {
        let open = item.browse_id.clone().map(|id| Line::new("Open", Icon::Open, Action::Browse(id)));
        let lines = open.into_iter().chain(pin_lines(item, context)).collect();
        Menu { buttons: share_line(item).into_iter().collect(), lines, ..Menu::default() }
    }
}

fn song_menu(item: &Item, video_id: &str, context: &Context) -> Menu {
    let mut menu = Menu::default();
    let mut pin = pin_lines(item, context);
    if !context.playing {
        menu.buttons.push(Line::new("Play next", Icon::PlayNext, Action::PlayNext));
    } else if !pin.is_empty() {
        menu.buttons.push(pin.remove(0));
    }
    if context.signed_in {
        menu.buttons.push(Line::new("Add to playlist", Icon::AddPlaylist, Action::AddToPlaylist).short("Playlist"));
        let action = if context.playing { Action::LikePlaying } else { Action::Like };
        menu.like = Some(Line::new(if context.liked { "Unlike" } else { "Like" }, Icon::Heart, action).on(context.liked));
    }
    menu.buttons.extend(share_line(item));

    let lines = &mut menu.lines;
    if context.queued {
        lines.push(Line::new("Remove from queue", Icon::Trash, Action::RemoveFromQueue));
    }
    if context.swap {
        lines.push(Line::new("Swap song", Icon::Swap, Action::SwapSong));
    }
    lines.push(Line::new("Start radio", Icon::Radio, Action::SongRadio));
    if !context.playing {
        lines.push(Line::new("Add to queue", Icon::AddQueue, Action::AddToQueue));
        if context.party_now {
            lines.push(Line::new(Pick::Now.label("", 1), Icon::Play, Action::PlayForAll));
        }
    }
    match crate::song_version::known_album(item) {
        Some(Some((name, id))) => {
            if !context.is_here(&id) {
                lines.push(Line::new("Go to album", Icon::Album, Action::Browse(id)).detail(&name));
            }
        }
        // An episode has a show, not an album.
        None if crate::innertube::kind_label(item) == "Episode" => {}
        known => {
            let finding = known.is_none() && !context.album_looked;
            let line = Line::new("Go to album", Icon::Album, Action::FindAlbum);
            lines.push(Line { finding, ..line.detail(if finding { "Album name" } else { "No album found" }) });
        }
    }
    add_artists(&mut menu, item, context);
    if context.downloads {
        if offline::is_downloaded(video_id) {
            menu.lines.push(Line::new("Remove download", Icon::Trash, Action::RemoveDownload));
        } else if !offline::is_downloading(video_id) {
            menu.lines.push(Line::new("Download", Icon::Download, Action::Download));
        }
    }

    let mut more = pin;
    if context.downloads {
        more.push(Line::new("Save to file…", Icon::Download, Action::SaveToFile));
    }
    if context.sound_sync {
        more.push(Line::new("Sound sync", Icon::Speaker, Action::SoundSync));
    }
    if context.playing && context.mix {
        more.push(Line::new("Share transition", Icon::Share, Action::ShareTransition));
    }
    if context.playing && context.last_mix {
        more.push(Line::new("Report last mix", Icon::Report, Action::ReportMix));
    }
    if context.enhances && karaoke::kept_better(video_id).is_none() {
        more.push(Line::new("Enhance vocals", Icon::Vocals, Action::Enhance));
    }
    menu.fold(more);
    menu
}

fn artist_menu(item: &Item, id: &str, context: &Context) -> Menu {
    let mut buttons = Vec::new();
    if !context.shuffle_beside {
        buttons.push(Line::new("Shuffle", Icon::Shuffle, Action::ArtistShuffle(id.into())));
    }
    if let Some(channel) = channel_of(id).filter(|_| context.signed_in && !context.follow_beside) {
        let action = Action::Follow { channel: channel.into(), follow: !context.followed };
        buttons.push(if context.followed {
            Line::new("Unfollow", Icon::Check, action).short("Following").on(true)
        } else {
            Line::new("Follow", Icon::Artist, action)
        });
    }
    let mut pin = pin_lines(item, context);
    if buttons.is_empty() && !pin.is_empty() {
        buttons.push(pin.remove(0));
    }
    buttons.extend(share_line(item));
    let mut lines = vec![Line::new("Start radio", Icon::Radio, Action::ArtistRadio(id.into()))];
    lines.extend(pin);
    Menu { buttons, lines, ..Menu::default() }
}

fn list_menu(item: &Item, context: &Context) -> Menu {
    let mut menu = Menu::default();
    // Shuffle takes Play's place where Play isn't needed, as an artist's has it.
    let shuffle = Some(Line::new("Shuffle", Icon::Shuffle, Action::Shuffle)).filter(|_| !context.shuffle_beside);
    let (first, shuffle) = match context.play_beside {
        true => (shuffle, None),
        false => (Some(Line::new("Play", Icon::Play, Action::Play)), shuffle),
    };
    menu.buttons.extend(first);
    if context.own {
        menu.buttons.push(Line::new("Edit playlist", Icon::Edit, Action::EditPlaylist).short("Edit"));
    } else if context.signed_in && !context.save_beside {
        menu.buttons.extend(save_line(item));
    }
    let mut pin = pin_lines(item, context);
    if menu.buttons.is_empty() && !pin.is_empty() {
        menu.buttons.push(pin.remove(0));
    }
    menu.buttons.extend(share_line(item));

    menu.lines.extend(shuffle);
    // Liked Music keeps the order songs were liked in.
    if context.own && context.on_page && item.browse_id.as_deref() != Some("VLLM") {
        menu.lines.push(Line::new("Edit order", Icon::Order, Action::EditOrder));
    }
    // A playlist's "artist" is only whoever made it.
    let playlist = item.kind == Kind::Playlist || item.browse_id.as_deref().is_some_and(|id| id.starts_with("VL"));
    if !playlist {
        add_artists(&mut menu, item, context);
    }
    if context.downloads {
        let kept = offline::lists::id_of(item).filter(|id| offline::lists::is_kept(id));
        menu.lines.extend(match kept {
            Some(id) if id == offline::smart::ID => Some(Line::new("Turn off smart downloads", Icon::Trash, Action::RemoveDownloads(id))),
            _ if context.download_beside => None,
            Some(id) => Some(Line::new("Remove download", Icon::Trash, Action::RemoveDownloads(id))),
            None => Some(Line::new("Download", Icon::Download, Action::DownloadAll)),
        });
    }
    menu.lines.extend(pin);
    menu.lines.sort_by_key(Line::group);
    menu
}

/// Go to artist: their page, or the list of them where several have one, in
/// the order they are credited.
fn add_artists(menu: &mut Menu, item: &Item, context: &Context) {
    let linked = item.artists.iter().filter_map(|(name, id)| Some((name, id.as_ref().filter(|id| !context.is_here(id))?)));
    let mut artists: Vec<Line> = linked.map(|(name, id)| Line::new(name, Icon::Artist, Action::Browse(id.clone()))).collect();
    if artists.len() > 1 {
        let names: Vec<&str> = artists.iter().map(|line| line.label.as_str()).collect();
        menu.lines.push(Line::new("Go to artist", Icon::Artist, Action::Artists).detail(&names.join(", ")));
        menu.artists = artists;
    } else if let Some(only) = artists.pop() {
        menu.lines.push(Line::new("Go to artist", Icon::Artist, only.action).detail(&only.label));
    }
}

/// Pin or Unpin, and once pinned, moving it to a folder.
fn pin_lines(item: &Item, context: &Context) -> Vec<Line> {
    if !quick_access::can_pin(item) {
        return Vec::new();
    }
    if !context.pinned {
        return vec![Line::new("Pin to Quick access", Icon::Pin, Action::TogglePin).short("Pin")];
    }
    vec![
        Line::new("Unpin from Quick access", Icon::Pin, Action::TogglePin).short("Pinned").on(true),
        Line::new("Move to folder…", Icon::Library, Action::MovePin),
    ]
}

/// Save or Saved, for an album or playlist a library can hold.
fn save_line(item: &Item) -> Option<Line> {
    if let Some((playlist, saved)) = item.library.clone() {
        let action = Action::Library { playlist, save: !saved };
        return Some(if saved {
            Line::new("Remove from library", Icon::Check, action).short("Saved").on(true)
        } else {
            Line::new("Save to library", Icon::AddPlaylist, action).short("Save")
        });
    }
    let id = item.browse_id.as_deref()?;
    let held = id.starts_with("MPREb_") || id.starts_with("VL") && !matches!(id, "VLLM" | "VLSE");
    held.then(|| Line::new("Save to library", Icon::AddPlaylist, Action::Finding).short("Save"))
}

fn share_line(item: &Item) -> Option<Line> {
    share_link(item).map(|link| Line::new("Share", Icon::Share, Action::Share(link)))
}

/// An artist's channel, from their page's id or the library's page of them.
fn channel_of(id: &str) -> Option<&str> {
    Some(id.strip_prefix("MPLA").unwrap_or(id)).filter(|id| id.starts_with("UC"))
}

/// The link anyone can open to a playlist with this page id: Spotify's for
/// a Spotify playlist, YouTube Music's for one of its own ("VL…"). None
/// for Liked Music and the like, which only their owner can open.
pub fn playlist_link(browse_id: &str) -> Option<String> {
    if let Some(id) = spotify::playlist_id_of(browse_id) {
        return Some(format!("https://open.spotify.com/playlist/{id}"));
    }
    let list = browse_id.strip_prefix("VL")?;
    if matches!(list, "LM" | "SE") || list.is_empty() {
        return None;
    }
    Some(format!("https://music.youtube.com/playlist?list={list}"))
}

/// The link anyone can open to a song, album, artist or playlist: Spotify's
/// for one of its own, otherwise YouTube Music's. None for what has no page
/// there, as a release not out yet or a mix of Tonearm's.
fn share_link(item: &Item) -> Option<String> {
    const SITE: &str = "https://music.youtube.com";
    if let Some(id) = &item.video_id {
        let plain = id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        return plain.then(|| format!("{SITE}/watch?v={id}"));
    }
    let page = item.browse_id.as_deref().unwrap_or_default();
    for (prefix, kind) in [(spotify::ARTIST_PAGE, "artist"), (spotify::ALBUM_PAGE, "album")] {
        if let Some(id) = page.strip_prefix(prefix) {
            return Some(format!("https://open.spotify.com/{kind}/{id}"));
        }
    }
    if let Some(channel) = channel_of(page) {
        return Some(format!("{SITE}/channel/{channel}"));
    }
    if let Some(link) = playlist_link(page) {
        return Some(link);
    }
    // An album's songs are a playlist too, whose link opens the album.
    let behind = item.library.as_ref().map(|(list, _)| list).or(item.playlist_id.as_ref());
    if let Some(list) = behind.filter(|list| list.starts_with("OLAK") || item.kind == Kind::Playlist) {
        return playlist_link(&format!("VL{list}"));
    }
    page.starts_with("MPREb_").then(|| format!("{SITE}/browse/{page}"))
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn playlists_share_their_own_service_link() {
        assert_eq!(
            playlist_link("VLPLabc").as_deref(),
            Some("https://music.youtube.com/playlist?list=PLabc")
        );
        assert_eq!(
            playlist_link("spotify:playlist:37i9").as_deref(),
            Some("https://open.spotify.com/playlist/37i9")
        );
        assert_eq!(playlist_link("VLLM"), None);
        assert_eq!(playlist_link("MPREb_album"), None);
    }

    #[test]
    fn everything_with_a_page_has_a_link() {
        let page = |kind, id: &str| Item { kind, browse_id: Some(id.into()), ..Item::default() };
        let song = |id: &str| Item { video_id: Some(id.into()), ..Item::default() };
        assert_eq!(share_link(&song("dQw4w9WgXcQ")).as_deref(), Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert_eq!(share_link(&song("spotify:track:1")), None);
        for id in ["UCa", "MPLAUCa"] {
            assert_eq!(share_link(&page(Kind::Artist, id)).as_deref(), Some("https://music.youtube.com/channel/UCa"));
        }
        let album = page(Kind::Album, "MPREb_1");
        assert_eq!(share_link(&album).as_deref(), Some("https://music.youtube.com/browse/MPREb_1"));
        let saved = Item { library: Some(("OLAK1".into(), true)), ..album };
        assert_eq!(share_link(&saved).as_deref(), Some("https://music.youtube.com/playlist?list=OLAK1"));
        for id in ["upcoming:1", "tonearm:dj:1", "VLLM"] {
            assert_eq!(share_link(&page(Kind::Playlist, id)), None);
        }
    }
}

/// What a page lists down it, not in its carousels: an album's tracks, a
/// playlist's songs, an artist's top songs.
pub fn songs_of(page: &Page) -> Vec<Item> {
    page.shelves
        .iter()
        .filter(|s| !s.carousel)
        .flat_map(|s| s.items.iter())
        .filter(|i| i.video_id.is_some())
        .cloned()
        .collect()
}

/// The songs a card's play button plays: its playlist's queue, which plays
/// albums, playlists and mixes alike, or the songs listed on its page
/// (an artist's). Blocks.
///
/// An upcoming album with a song or two already out has a playlist that
/// YouTube Music won't queue until the album is out (it answers 400), but
/// its page lists the songs already out, so those play instead.
pub fn card_songs(client: &Client, item: &Item) -> Result<Vec<Item>, String> {
    if let Some(id) = mix_id(item) {
        return crate::dj::page(id).map(|page| songs_of(&page));
    }
    // Through `upcoming`, which knows the pages of releases not out yet:
    // YouTube Music answers 400 to their ids.
    let page_songs = |browse: &str| {
        let page = offline::lists::browse(client, browse, item.params.as_deref())?;
        let artist = page.header.as_ref().is_some_and(|h| h.kind == PageKind::Artist);
        Ok(match innertube::popular(&page.shelves).filter(|_| artist) {
            Some(popular) => top_songs(client, popular, |_| {}),
            None => songs_of(&page),
        })
    };
    match (&item.playlist_id, &item.browse_id) {
        (Some(playlist), browse) => match client.queue(None, Some(playlist)) {
            // The queue comes with a list's first 50 songs alone; its page
            // has the rest.
            Ok((items, _)) if items.len() >= QUEUE_GIVES && lists_all(playlist) => {
                let page = client.browse(&format!("VL{}", playlist.trim_start_matches("VL")), None);
                let whole = page.map(|page| songs_within(client, &page, LONG_LIST)).unwrap_or_default();
                Ok(if whole.len() > items.len() { whole } else { items })
            }
            Ok((items, _)) if !items.is_empty() => Ok(items),
            queued => match browse {
                Some(browse) => match page_songs(browse) {
                    Ok(songs) if !songs.is_empty() => Ok(songs),
                    listed => queued.map(|(items, _)| items).or_else(|e| listed.map_err(|_| e)),
                },
                None => queued.map(|(items, _)| items),
            },
        },
        (None, Some(browse)) => page_songs(browse),
        (None, None) => Ok(Vec::new()),
    }
}

/// The most songs YouTube Music's queue gives of a list.
const QUEUE_GIVES: usize = 50;
/// How long the rest of a long list may hold up its first song.
const LONG_LIST: std::time::Duration = std::time::Duration::from_secs(4);

/// Whether a playlist is a list of its own, not a radio or mix that goes on.
fn lists_all(playlist: &str) -> bool {
    !playlist.trim_start_matches("VL").starts_with("RD")
}

/// All of an artist's top songs, from the few their page shows: what plays
/// when one of those, or the artist, is played. `so_far` is given the list
/// as each part of it comes. The page's own few when the rest can't be had.
/// Blocks.
pub fn top_songs(client: &Client, popular: &Shelf, mut so_far: impl FnMut(&[Item])) -> Vec<Item> {
    let listed: Vec<Item> = popular.items.iter().filter(|i| i.video_id.is_some()).cloned().collect();
    let Some((id, params)) = &popular.more else { return listed };
    let Ok(page) = client.browse(id, params.as_deref()) else { return listed };
    // One shown that the list leaves out goes first.
    let whole = |songs: &[Item]| -> Vec<Item> {
        let left_out = listed.iter().filter(|l| songs.iter().all(|s| s.video_id != l.video_id));
        left_out.chain(songs).cloned().collect()
    };
    whole(&songs_growing(client, &page, LONG_LIST, |songs| so_far(&whole(songs))))
}

/// The songs of a page and those it runs on into, as many as come in `time`.
fn songs_within(client: &Client, page: &Page, time: std::time::Duration) -> Vec<Item> {
    songs_growing(client, page, time, |_| {})
}

/// As `songs_within`, giving `so_far` the songs there are after each part.
fn songs_growing(client: &Client, page: &Page, time: std::time::Duration, mut so_far: impl FnMut(&[Item])) -> Vec<Item> {
    let began = std::time::Instant::now();
    let mut songs = songs_of(page);
    so_far(&songs);
    let mut token = page.continuation.clone();
    while let Some(more) = token.take().filter(|_| began.elapsed() < time).and_then(|t| client.more(&t).ok()) {
        songs.extend(songs_of(&more));
        so_far(&songs);
        token = more.continuation;
    }
    songs
}

#[cfg(test)]
mod card_tests {
    use super::*;

    /// An artist plays all their top songs, not the five their page shows.
    /// Run by hand: it goes to YouTube Music.
    #[test]
    #[ignore]
    fn plays_an_artist_past_the_first_five() {
        let card = Item { browse_id: Some("UCPC0L1d253x-KuMNwa05TpA".into()), ..Item::default() };
        let songs = card_songs(&Client::new(), &card).expect("songs");
        println!("{} songs", songs.len());
        assert!(songs.len() > 100, "{}", songs.len());
    }

    /// A playlist's card plays all its songs, not the queue's first 50. Run
    /// by hand: it goes to YouTube Music.
    #[test]
    #[ignore]
    fn plays_a_long_playlist_whole() {
        let card = Item { playlist_id: Some("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI".into()), ..Item::default() };
        let songs = card_songs(&Client::new(), &card).expect("songs");
        println!("{} songs", songs.len());
        assert!(songs.len() > 100, "{}", songs.len());
    }

    /// Plays the upcoming release of the artist in TONEARM_ARTIST from its
    /// card, as the play button does: the songs already out. Run by hand:
    /// it goes to Apple's catalogue and YouTube Music.
    #[test]
    #[ignore]
    fn plays_an_upcoming_card() {
        let name = std::env::var("TONEARM_ARTIST").expect("TONEARM_ARTIST");
        let client = Client::new();
        let artist = client.search(&name).expect("search").shelves[0].items[0].browse_id.clone().expect("an artist");
        let next = crate::upcoming::for_artist(&name).expect("an upcoming release");
        let card = crate::upcoming::card(&next, &artist);
        println!("{} | {:?}", card.title, card.browse_id);
        let songs = card_songs(&client, &card).expect("songs");
        for s in &songs {
            println!("  {}", s.title);
        }
        assert!(!songs.is_empty());
    }
}

/// The id of the Tonearm mix `item` is, if it is one: its songs are kept
/// here, and YouTube Music answers 400 to it.
pub fn mix_id(item: &Item) -> Option<&str> {
    [&item.browse_id, &item.playlist_id].into_iter().flatten().map(String::as_str).find(|id| crate::dj::is_dj(id))
}

/// The songs of an album or playlist, every page of them, for Play and
/// Shuffle. Blocks.
pub fn collection_songs(client: &Client, item: &Item) -> Result<Vec<Item>, String> {
    if let Some(id) = mix_id(item) {
        crate::dj::page(id).map(|page| songs_of(&page))
    } else if let Some(id) = &item.browse_id {
        every_song(client, &offline::lists::browse(client, id, item.params.as_deref())?)
    } else if let Some(list) = &item.playlist_id {
        Ok(client.queue(None, Some(list))?.0)
    } else {
        Err("Nothing to play".into())
    }
}

/// The songs of a page and of those it runs on into, as a long playlist
/// comes in several: all of them, within reason. Blocks.
pub fn every_song(client: &Client, page: &Page) -> Result<Vec<Item>, String> {
    let mut songs = songs_of(page);
    let mut token = page.continuation.clone();
    for _ in 0..40 {
        let Some(t) = token.take() else { break };
        let more = client.more(&t)?;
        songs.extend(songs_of(&more));
        token = more.continuation;
    }
    Ok(songs)
}

/// An artist's shuffle or radio, as their page offers it, or the songs on
/// their page when it has neither. Blocks.
pub fn artist_songs(client: &Client, id: &str, shuffle: bool) -> Result<Vec<Item>, String> {
    let page = client.browse(id, None)?;
    let header = page.header.clone().unwrap_or_default();
    let endpoint = if shuffle { header.shuffle } else { header.radio };
    match endpoint {
        Some(e) => client
            .queue_with(e.video_id.as_deref(), e.playlist_id.as_deref(), e.params.as_deref())
            .map(|(items, _)| items),
        None => Ok(songs_of(&page)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "dQw4w9WgXcQ";

    #[test]
    fn a_tonearm_mix_is_never_asked_of_youtube_music() {
        // One that isn't here says so in the mixes' own words.
        let id = format!("{}none", crate::dj::PREFIX);
        let missing = crate::dj::page(&id).err();
        let card = Item { browse_id: Some(id.clone()), ..Item::default() };
        let named = Item { playlist_id: Some(id), ..Item::default() };
        for item in [card, named] {
            assert_eq!(collection_songs(&Client::new(), &item).err(), missing);
            assert_eq!(card_songs(&Client::new(), &item).err(), missing);
        }
    }

    fn labels(lines: &[Line]) -> Vec<&str> {
        lines.iter().map(|l| l.label.as_str()).collect()
    }

    fn buttons(menu: &Menu) -> Vec<&str> {
        menu.buttons.iter().map(|l| l.short.as_str()).collect()
    }

    fn song() -> Item {
        Item {
            kind: Kind::Song,
            video_id: Some(ID.into()),
            artists: vec![("A".into(), Some("UCa".into())), ("B".into(), None)],
            album: Some(("Album".into(), "MPREb_1".into())),
            ..Item::default()
        }
    }

    fn signed_in() -> Context<'static> {
        Context { signed_in: true, ..Context::default() }
    }

    #[test]
    fn a_song_without_an_album_keeps_the_place_of_its_name() {
        let bare = Item { album: None, video_id: Some("no album yet".into()), ..song() };
        let line = |looked| {
            let menu = menu(&bare, &Context { album_looked: looked, ..signed_in() });
            let line = menu.lines.iter().find(|l| l.label == "Go to album").unwrap().clone();
            (line.finding, line.detail)
        };
        assert_eq!(line(false), (true, "Album name".into()));
        assert_eq!(line(true), (false, "No album found".into()));
    }

    #[test]
    fn a_song_keeps_its_places() {
        let menu = menu(&song(), &Context { downloads: true, ..signed_in() });
        assert_eq!(buttons(&menu), ["Play next", "Playlist", "Share"]);
        assert_eq!(labels(&menu.lines), ["Start radio", "Add to queue", "Download", "Go to album", "Go to artist", "More"]);
        assert_eq!(menu.lines.iter().map(|l| l.detail.as_str()).collect::<Vec<_>>(), ["", "", "", "Album", "A", ""]);
        assert_eq!(labels(&menu.more), ["Pin to Quick access", "Save to file…"]);
        assert_eq!(menu.like.map(|l| (l.label, l.action, l.on)), Some(("Like".into(), Action::Like, false)));
        // B has no page, so Go to artist goes straight to A.
        assert_eq!(menu.lines[4].action, Action::Browse("UCa".into()));
    }

    #[test]
    fn the_song_playing_pins_where_others_play_next() {
        let context = Context { playing: true, liked: true, downloads: true, last_mix: true, sound_sync: true, ..signed_in() };
        let on = menu(&song(), &context);
        assert_eq!(buttons(&on), ["Pin", "Playlist", "Share"]);
        assert_eq!(labels(&on.lines), ["Start radio", "Download", "Go to album", "Go to artist", "More"]);
        assert_eq!(labels(&on.more), ["Save to file…", "Sound sync", "Report last mix"]);
        assert_eq!(on.like.map(|l| (l.label, l.action, l.on)), Some(("Unlike".into(), Action::LikePlaying, true)));
        let pinned = menu(&song(), &Context { pinned: true, ..context });
        assert_eq!((pinned.buttons[0].short.as_str(), pinned.buttons[0].on), ("Pinned", true));
        assert_eq!(pinned.more[0].action, Action::MovePin);
    }

    #[test]
    fn a_song_in_the_queue_can_go_first_of_all() {
        let menu = menu(&song(), &Context { queued: true, swap: true, party_now: true, ..signed_in() });
        assert_eq!(buttons(&menu), ["Play next", "Playlist", "Share"]);
        assert_eq!(labels(&menu.lines)[..5], ["Remove from queue", "Swap song", "Start radio", "Add to queue", "Play now for everyone"]);
    }

    #[test]
    fn several_artists_open_a_list() {
        let artists = vec![("B".into(), Some("UCb".into())), ("No page".into(), None), ("A".into(), Some("UCa".into()))];
        let menu = menu(&Item { artists, ..song() }, &signed_in());
        assert!(menu.lines.iter().any(|l| l.action == Action::Artists));
        assert!(menu.lines.iter().any(|l| l.detail == "B, A"));
        assert_eq!(labels(&menu.artists), ["B", "A"]);
    }

    #[test]
    fn a_page_is_not_offered_on_itself() {
        let go = |page, artists: &[(&str, &str)]| {
            let artists = artists.iter().map(|(name, id)| (name.to_string(), Some(id.to_string()))).collect();
            let menu = menu(&Item { artists, ..song() }, &Context { page: Some(page), ..signed_in() });
            let lines = menu.lines.into_iter().filter(|l| l.label.starts_with("Go to"));
            lines.map(|l| l.detail).collect::<Vec<_>>()
        };
        assert_eq!(go("UCa", &[("A", "UCa")]), ["Album"]);
        assert_eq!(go("MPLAUCa", &[("A", "UCa")]), ["Album"]);
        assert_eq!(go("UCa", &[("A", "UCa"), ("B", "UCb")]), ["Album", "B"]);
        assert_eq!(go("MPREb_1", &[("A", "UCa")]), ["A"]);
        assert_eq!(go("VLPL1", &[("A", "UCa")]), ["Album", "A"]);
    }

    #[test]
    fn the_heart_can_be_a_line_above_the_download() {
        let mut menu = menu(&song(), &Context { downloads: true, ..signed_in() });
        menu.like_in_lines();
        assert_eq!(menu.like, None);
        assert!(labels(&menu.lines).windows(2).any(|two| two == ["Like", "Download"]));
        let mut without = super::menu(&song(), &signed_in());
        without.like_in_lines();
        assert!(labels(&without.lines).windows(2).any(|two| two == ["Like", "Go to album"]));
    }

    #[test]
    fn signed_out_share_is_still_last() {
        let menu = menu(&song(), &Context::default());
        assert_eq!(buttons(&menu), ["Play next", "Share"]);
        assert_eq!(menu.like, None);
        assert_eq!(labels(&menu.lines), ["Start radio", "Add to queue", "Pin to Quick access", "Go to album", "Go to artist"]);
    }

    #[test]
    fn an_artist_offers_follow() {
        let artist = Item { kind: Kind::Artist, browse_id: Some("MPLAUCx".into()), ..Item::default() };
        let menu_of = |context: &Context| menu(&artist, context);
        assert_eq!(buttons(&menu_of(&signed_in())), ["Shuffle", "Follow", "Share"]);
        let followed = menu_of(&Context { followed: true, ..signed_in() });
        assert_eq!(buttons(&followed), ["Shuffle", "Following", "Share"]);
        assert_eq!(followed.buttons[1].action, Action::Follow { channel: "UCx".into(), follow: false });
        assert_eq!(labels(&followed.lines), ["Start radio", "Pin to Quick access"]);
        assert_eq!(buttons(&menu_of(&Context::default())), ["Shuffle", "Share"]);
    }

    #[test]
    fn an_album_offers_saving() {
        let album = Item {
            kind: Kind::Album,
            browse_id: Some("MPREb_1".into()),
            artists: vec![("A".into(), Some("UCa".into()))],
            library: Some(("OLAK1".into(), true)),
            ..Item::default()
        };
        let context = Context { downloads: true, ..signed_in() };
        let saved = menu(&album, &context);
        assert_eq!(buttons(&saved), ["Play", "Saved", "Share"]);
        assert_eq!(labels(&saved.lines), ["Shuffle", "Download", "Pin to Quick access", "Go to artist"]);
        // From a list that doesn't say whether it is saved, its place is held.
        let unknown = menu(&Item { library: None, ..album }, &context);
        assert_eq!((buttons(&unknown), &unknown.buttons[1].action), (vec!["Play", "Save", "Share"], &Action::Finding));
    }

    #[test]
    fn the_users_own_playlist_offers_editing() {
        let playlist = Item {
            kind: Kind::Playlist,
            browse_id: Some("VLPL1".into()),
            artists: vec![("Someone".into(), Some("UCa".into()))],
            ..Item::default()
        };
        let own = Context { own: true, on_page: true, ..signed_in() };
        let menu_of = |context: &Context| menu(&playlist, context);
        assert_eq!(buttons(&menu_of(&own)), ["Play", "Edit", "Share"]);
        assert_eq!(labels(&menu_of(&own).lines), ["Shuffle", "Edit order", "Pin to Quick access"]);
        assert_eq!(labels(&menu_of(&signed_in()).lines), ["Shuffle", "Pin to Quick access"]);
        let liked = Item { browse_id: Some("VLLM".into()), ..playlist.clone() };
        assert_eq!(buttons(&menu(&liked, &signed_in())), ["Play"]);
    }

    #[test]
    fn a_play_button_beside_the_menu_isnt_offered_again() {
        let album = Item { kind: Kind::Album, browse_id: Some("MPREb_1".into()), library: Some(("OLAK1".into(), true)), ..Item::default() };
        let on_card = Context { play_beside: true, ..signed_in() };
        assert_eq!(buttons(&menu(&album, &on_card)), ["Shuffle", "Saved", "Share"]);
        assert_eq!(labels(&menu(&album, &on_card).lines), ["Pin to Quick access"]);
        let on_page = Context { shuffle_beside: true, ..on_card };
        assert_eq!(buttons(&menu(&album, &on_page)), ["Saved", "Share"]);
        let artist = Item { kind: Kind::Artist, browse_id: Some("UCx".into()), ..Item::default() };
        assert_eq!(buttons(&menu(&artist, &on_page)), ["Follow", "Share"]);
        let downloads = Context { downloads: true, ..signed_in() };
        assert_eq!(labels(&menu(&album, &downloads).lines), ["Shuffle", "Download", "Pin to Quick access"]);
        let beside = Context { download_beside: true, ..downloads };
        assert_eq!(labels(&menu(&album, &beside).lines), ["Shuffle", "Pin to Quick access"]);
    }

    #[test]
    fn a_pages_own_menu_leaves_out_what_the_page_shows() {
        let on_page = Context {
            play_beside: true,
            shuffle_beside: true,
            save_beside: true,
            follow_beside: true,
            ..signed_in()
        };
        let album = Item {
            kind: Kind::Album,
            browse_id: Some("MPREb_1".into()),
            artists: vec![("A".into(), Some("UCa".into()))],
            library: Some(("OLAK1".into(), true)),
            ..Item::default()
        };
        // Pinning takes the first button's empty place, so Share isn't alone.
        let menu_of = |item: &Item| menu(item, &on_page);
        assert_eq!(buttons(&menu_of(&album)), ["Pin", "Share"]);
        assert_eq!(labels(&menu_of(&album).lines), ["Go to artist"]);
        // On the artist's page nothing of theirs offers to go there.
        let on_artist = Context { page: Some("UCa"), ..signed_in() };
        assert!(!labels(&menu(&album, &on_artist).lines).contains(&"Go to artist"));
        let artist = Item { kind: Kind::Artist, browse_id: Some("UCx".into()), ..Item::default() };
        assert_eq!(buttons(&menu_of(&artist)), ["Pin", "Share"]);
        assert_eq!(labels(&menu_of(&artist).lines), ["Start radio"]);
    }

    #[test]
    fn a_card_without_songs_opens() {
        assert_eq!(labels(&menu(&live::card(), &Context::default()).lines)[0], "Open");
    }
}
