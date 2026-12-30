//! The Home page, reshaped the way Spotify lays it out: where you left
//! off, mixes made for you, what you played lately and new music from the
//! artists you follow, then YouTube Music's own shelves.

use crate::bones;
use crate::history::{self, History};
use crate::innertube::model::{Header, Item, Kind, Layout, Page, Shelf};
use crate::innertube::Client;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// How many cards each of our own shelves shows.
const SHELF: usize = 12;
/// Jump back in has as many more as the shortcuts at the top can take out.
const JUMP: usize = SHELF + 8;

/// A piece of what Home is built from, sent as soon as it is here.
pub enum Part {
    /// YouTube Music's own home as far as it is read, sent again as more of
    /// it is; `true` once that is all that is read before it scrolls.
    Home(Result<Page, String>, bool),
    Releases(Option<Page>),
    /// The account's play history. Only when signed in.
    Played(Option<Page>),
    /// Today's Tonearm Mixes.
    Dj(Vec<crate::dj::Mix>),
    /// Folded names of the artists the account follows.
    Followed(Vec<String>),
    /// Each daily discover song's radio, by its video id, to say which of
    /// your songs it sounds like.
    Radios(HashMap<String, Vec<Item>>),
    /// The pages of albums opened lately that were kept without their artist.
    Unnamed(Vec<(String, Header)>),
}

/// Every part, for a page put together in one go (`compose`).
pub struct Parts(Vec<Part>);

/// Albums for Jump back in that were kept as an artist's page used to list
/// them, by their year alone: their own pages, which say whose they are.
fn unnamed(client: &Client) -> Vec<(String, Header)> {
    let ids: Vec<String> = History::load().recent(false, JUMP).into_iter().filter(nameless).filter_map(|i| i.browse_id).collect();
    std::thread::scope(|scope| {
        let pages: Vec<_> = ids.into_iter().map(|id| scope.spawn(move || Some((client.browse(&id, None).ok()?.header?, id)))).collect();
        pages.into_iter().filter_map(|page| page.join().ok().flatten()).map(|(header, id)| (id, header)).collect()
    })
}

fn nameless(item: &Item) -> bool {
    item.kind == Kind::Album
        && item.browse_id.as_deref().is_some_and(|id| id.starts_with("MPREb"))
        && item.artists.is_empty()
        && history::artist_of(item).is_empty()
}

/// The daily discover shelf's title.
const DISCOVER: &str = "Your daily discover";
const LISTEN_AGAIN: &str = "Listen again";

/// The radios read for daily discover songs, kept for the day's later
/// home loads (the songs change once a day).
fn radio_cache() -> &'static Mutex<HashMap<String, Vec<Item>>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Vec<Item>>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Each daily discover song's radio, read side by side. YouTube Music's
/// web player doesn't say why it picked them, as its app does ("Sounds
/// like ..."), so `because` works it out from these.
fn radios(client: &Client, page: &Page) -> HashMap<String, Vec<Item>> {
    let ids: Vec<String> = page
        .shelves
        .iter()
        .filter(|s| s.title.eq_ignore_ascii_case(DISCOVER))
        .flat_map(|s| &s.items)
        .filter_map(|i| i.video_id.clone())
        .take(8)
        .collect();
    let mut out = HashMap::new();
    let missing: Vec<String> = {
        let kept = radio_cache().lock().unwrap();
        ids.iter()
            .filter(|id| match kept.get(*id) {
                Some(radio) => {
                    out.insert((*id).clone(), radio.clone());
                    false
                }
                None => true,
            })
            .cloned()
            .collect()
    };
    let read: Vec<(String, Vec<Item>)> = std::thread::scope(|scope| {
        let jobs: Vec<_> = missing
            .iter()
            .map(|id| scope.spawn(move || (id.clone(), client.queue(Some(id), None).map(|(items, _)| items))))
            .collect();
        jobs.into_iter()
            .filter_map(|j| j.join().ok())
            .filter_map(|(id, r)| r.ok().map(|items| (id, items)))
            .collect()
    });
    let mut kept = radio_cache().lock().unwrap();
    if kept.len() > 200 {
        kept.clear();
    }
    for (id, items) in read {
        kept.insert(id.clone(), items.clone());
        out.insert(id, items);
    }
    out
}

/// Why a daily discover song was picked, as YouTube Music's app says it:
/// the song in its radio you like best, played here or on the account
/// ("Sounds like Rendezvous by Don Toliver"). Empty when none of it is
/// yours.
fn because(song: &Item, radio: &[Item], taste: &History, played: &HashSet<String>) -> String {
    let own = song.video_id.as_deref();
    let best = radio
        .iter()
        .filter(|i| i.video_id.is_some() && i.video_id.as_deref() != own)
        .map(|i| {
            let mine = history::key_of(i).is_some_and(|k| played.contains(&k));
            (i, taste.affinity(i) + if mine { 1.0 } else { 0.0 })
        })
        .filter(|(_, score)| *score > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((i, _)) => {
            let artist = history::artist_of(i);
            // "Rendezvous", as the app writes it, not "Rendezvous (feat. Yeat)".
            let lower = i.title.to_lowercase();
            let cut = ["(feat", "[feat", "(with ", "[with ", "(ft.", "(prod"]
                .iter()
                .filter_map(|p| lower.find(p))
                .min()
                .unwrap_or(i.title.len());
            let title = i.title.get(..cut).unwrap_or(&i.title).trim();
            if artist.is_empty() {
                format!("Sounds like {title}")
            } else {
                format!("Sounds like {title} by {artist}")
            }
        }
        None => String::new(),
    }
}

/// Every part of Home, for `compose`. Blocks.
pub fn fetch(client: &Client) -> Parts {
    let parts = Mutex::new(Vec::new());
    fetch_each(client, &|part| parts.lock().unwrap().push(part));
    Parts(parts.into_inner().unwrap())
}

/// Fetches YouTube Music's home and the pages our shelves come from, side by
/// side, handing each to `got` as it arrives. Blocks until all have.
pub fn fetch_each(client: &Client, got: &(dyn Fn(Part) + Sync)) {
    let signed_in = client.signed_in();
    std::thread::scope(|scope| {
        scope.spawn(|| got(Part::Releases(client.browse("FEmusic_new_releases", None).ok())));
        scope.spawn(|| got(Part::Dj(crate::dj::mixes(client))));
        scope.spawn(|| got(Part::Played(signed_in.then(|| client.browse("FEmusic_history", None).ok()).flatten())));
        scope.spawn(|| got(Part::Unnamed(unnamed(client))));
        scope.spawn(|| {
            let page = signed_in.then(|| client.browse("FEmusic_library_corpus_artists", None).ok()).flatten();
            let names = page.into_iter().flat_map(|p| p.shelves).flat_map(|s| s.items).map(|i| history::fold(&i.title));
            got(Part::Followed(names.collect()));
        });
        let mut page = match client.browse("FEmusic_home", None) {
            Ok(page) => page,
            Err(why) => return got(Part::Home(Err(why), true)),
        };
        // The songs' radios are read while the rest of home still is.
        let mut asked = false;
        for step in 0..=LOOK_AHEAD {
            if !asked && find(&page, DISCOVER).is_some() {
                asked = true;
                let page = page.clone();
                scope.spawn(move || got(Part::Radios(radios(client, &page))));
            }
            let whole = step == LOOK_AHEAD || LEAD.iter().all(|title| find(&page, title).is_some());
            let next = page.continuation.clone().filter(|_| !whole).and_then(|token| {
                got(Part::Home(Ok(page.clone()), false));
                client.more(&token).ok()
            });
            let Some(next) = next else { break };
            page.shelves.extend(next.shelves);
            page.continuation = next.continuation;
        }
        got(Part::Home(Ok(page), true));
    });
}

/// YouTube Music's shelves that lead the page, under Quick access, in this
/// order. Further down its home, they come up only after a scroll or two.
const LEAD: [&str; 2] = ["Song mixes", DISCOVER];

/// How many more of home's pages to read, at most, looking for the `LEAD`
/// shelves. Each takes about half a second; the rest still come as the page
/// scrolls.
const LOOK_AHEAD: usize = 4;

/// Where the shelf called `title` is on the page.
fn find(page: &Page, title: &str) -> Option<usize> {
    page.shelves.iter().position(|s| s.title.eq_ignore_ascii_case(title))
}

/// A mix YouTube Music made for the listener, such as "My Mix 1",
/// "Replay Mix" or "Discover Mix".
pub(crate) fn is_mix(item: &Item) -> bool {
    item.video_id.is_none()
        && item
            .title
            .to_lowercase()
            .split_whitespace()
            // "Remix" in an album's name is no mix made for you.
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .any(|w| w == "mix" || w == "supermix")
}

/// Who made an item, folded: the linked artists, or the subtitle's.
fn makers(item: &Item) -> Vec<String> {
    let mut names: Vec<String> = item.artists.iter().map(|(n, _)| history::fold(n)).collect();
    let from_subtitle = history::fold(&history::artist_of(item));
    if !from_subtitle.is_empty() {
        names.push(from_subtitle);
    }
    names
}

/// Adds `item` unless one with the same key is there already.
fn add(list: &mut Vec<Item>, item: Item) {
    let key = history::key_of(&item);
    if key.is_none() || !list.iter().any(|i| history::key_of(i) == key) {
        list.push(item);
    }
}

fn shelf(title: &str, items: Vec<Item>) -> Option<Shelf> {
    (!items.is_empty()).then(|| Shelf {
        title: title.into(),
        carousel: true,
        items,
        more: None,
        ..Default::default()
    })
}

/// Whether this shelf helps fill Quick access at Home's top
/// (`quick_access::picks`) and so has no row of its own there.
pub fn in_quick_access(shelf: &str) -> bool {
    shelf.eq_ignore_ascii_case(LISTEN_AGAIN)
}

/// A shelf of Home under the shortcuts at its top, which are named in
/// `above` (`quick_access::name_of`): without those, so nothing is on the
/// page twice. None when that leaves nothing. Left out as the shelf is shown,
/// not as Home is put together: a Home kept from before can have others above.
pub fn under_shortcuts(mut shelf: Shelf, above: &HashSet<String>) -> Option<Shelf> {
    shelf.items.retain(|item| crate::quick_access::name_of(item).is_none_or(|name| !above.contains(&name)));
    (!in_quick_access(&shelf.title) && !shelf.items.is_empty()).then_some(shelf)
}

/// Home's own sections, in the order the page has them; YouTube Music's other
/// shelves follow (`Builder::rest`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    TonearmMixes,
    SongMixes,
    Discover,
    JumpBackIn,
    ListenAgain,
    MadeForYou,
    RecentlyPlayed,
    NewReleases,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::TonearmMixes,
        Section::SongMixes,
        Section::Discover,
        Section::JumpBackIn,
        Section::ListenAgain,
        Section::MadeForYou,
        Section::RecentlyPlayed,
        Section::NewReleases,
    ];

    /// How its shelf is laid out, for what stands in for it.
    pub fn layout(self) -> Layout {
        match self {
            Section::SongMixes => Layout::Grid,
            Section::Discover => Layout::Feature,
            _ => Layout::Cards,
        }
    }

    /// Whether it is likely to have something in it, before it is here.
    pub fn likely(self, signed_in: bool, taste: &History) -> bool {
        match self {
            Section::TonearmMixes | Section::NewReleases => true,
            Section::JumpBackIn => !taste.recent(false, 1).is_empty(),
            Section::RecentlyPlayed => signed_in || !taste.recent(true, 1).is_empty(),
            Section::SongMixes | Section::Discover | Section::ListenAgain | Section::MadeForYou => signed_in,
        }
    }
}

/// Puts Home together as its parts come in: each section is settled, for
/// good, as soon as the parts it needs are here.
#[derive(Default)]
pub struct Builder {
    home: Option<Result<Page, String>>,
    whole: bool,
    releases: Option<Option<Page>>,
    played: Option<Option<Page>>,
    dj: Option<Vec<crate::dj::Mix>>,
    followed: Option<Vec<String>>,
    radios: Option<HashMap<String, Vec<Item>>>,
    unnamed: bool,
    settled: [Option<Option<Shelf>>; Section::ALL.len()],
}

impl Builder {
    /// Takes in a part, and gives the sections it settled. `taste`, the
    /// listening history kept on this computer, learns the artists found for
    /// it (and is saved with the next song played or page opened).
    pub fn take(&mut self, part: Part, taste: &mut History) -> Vec<Section> {
        match part {
            Part::Home(page, whole) => {
                self.home = Some(page);
                self.whole = whole;
            }
            Part::Releases(page) => self.releases = Some(page),
            Part::Played(page) => self.played = Some(page),
            Part::Dj(mixes) => self.dj = Some(mixes),
            Part::Followed(names) => self.followed = Some(names),
            Part::Radios(radios) => self.radios = Some(radios),
            Part::Unnamed(pages) => {
                for (id, header) in &pages {
                    taste.freshen(id, header);
                }
                self.unnamed = true;
            }
        }
        let mut new = Vec::new();
        for section in Section::ALL {
            if self.settled[section as usize].is_some() {
                continue;
            }
            if let Some(shelf) = self.settle(section, taste) {
                self.settled[section as usize] = Some(shelf.filter(|s| !s.items.is_empty()));
                new.push(section);
            }
        }
        new
    }

    /// Its shelf, once settled and with something in it.
    pub fn shelf(&self, section: Section) -> Option<&Shelf> {
        self.settled[section as usize].as_ref()?.as_ref()
    }

    /// YouTube Music's home as read so far, or why there is none.
    pub fn home(&self) -> Option<&Result<Page, String>> {
        self.home.as_ref()
    }

    /// Everything Home waits for is here.
    pub fn done(&self) -> bool {
        match self.home {
            Some(Err(_)) => true,
            _ => self.whole && self.settled.iter().all(Option::is_some),
        }
    }

    /// YouTube Music's shelves after our own sections, once all are here.
    pub fn rest(&self) -> Option<Vec<Shelf>> {
        let Some(Ok(home)) = self.home.as_ref().filter(|_| self.whole) else { return None };
        let rest = self.others(home).map(|shelf| Shelf {
            items: shelf.items.iter().filter(|i| !is_mix(i)).cloned().collect(),
            ..shelf.clone()
        });
        Some(rest.filter(|s| !s.items.is_empty()).collect())
    }

    /// The page's shelves as far as they are here, each with whether it only
    /// stands in for one still coming (`bones`). One that likely has nothing
    /// in it is left out until it is known.
    pub fn so_far(&self, signed_in: bool, taste: &History) -> Vec<(Shelf, bool)> {
        let blank = |layout| (bones::shelf(bones::TITLE, Some(layout), 12), true);
        let sections = Section::ALL.into_iter().filter_map(|section| match &self.settled[section as usize] {
            Some(shelf) => shelf.clone().map(|shelf| (shelf, false)),
            None if !section.likely(signed_in, taste) => None,
            None if section == Section::TonearmMixes => {
                let mut shelf = crate::dj::shelf(&[]);
                shelf.items.extend((0..crate::dj::coming()).map(bones::item));
                Some((shelf, true))
            }
            None => Some(blank(section.layout())),
        });
        let rest = match self.rest() {
            Some(rest) => rest.into_iter().map(|shelf| (shelf, false)).collect(),
            None => vec![blank(Layout::Cards), blank(Layout::Cards)],
        };
        sections.chain(rest).collect()
    }

    /// The whole page, once `done`.
    pub fn page(&self) -> Result<Page, String> {
        let home = self.home.clone().unwrap_or_else(|| Err("Home didn't load".into()))?;
        let sections = self.settled.iter().flatten().flatten().cloned();
        Ok(Page { shelves: sections.chain(self.rest().unwrap_or_default()).collect(), ..home })
    }

    /// The shelves that aren't sections of their own.
    fn others<'a>(&self, home: &'a Page) -> impl Iterator<Item = &'a Shelf> {
        let own: Vec<usize> = LEAD.iter().chain(&[LISTEN_AGAIN]).filter_map(|title| find(home, title)).collect();
        home.shelves.iter().enumerate().filter(move |(i, _)| !own.contains(i)).map(|(_, shelf)| shelf)
    }

    /// One of home's shelves as a carousel: `None` while it could still come.
    fn from_home(&self, title: &str) -> Option<Option<Shelf>> {
        let home = self.home.as_ref()?.as_ref().ok()?;
        match find(home, title) {
            Some(at) => Some(Some(Shelf { carousel: true, ..home.shelves[at].clone() })),
            None => self.whole.then_some(None),
        }
    }

    /// The section's shelf, or `None` while what it needs is on its way.
    fn settle(&self, section: Section, taste: &mut History) -> Option<Option<Shelf>> {
        Some(match section {
            Section::TonearmMixes => Some(crate::dj::shelf(self.dj.as_ref()?)),
            Section::SongMixes => self.from_home(LEAD[0])?,
            Section::Discover => {
                let mut found = self.from_home(DISCOVER)?;
                if let Some(shelf) = &mut found {
                    let (radios, played) = (self.radios.as_ref()?, self.played.as_ref()?);
                    // Songs the account played, for saying what it sounds like.
                    let played = played.iter().flat_map(|p| &p.shelves).flat_map(|s| &s.items);
                    let played: HashSet<String> = played.filter_map(history::key_of).collect();
                    shelf.layout = Layout::Feature;
                    for item in &mut shelf.items {
                        if let Some(radio) = item.video_id.as_ref().and_then(|id| radios.get(id)) {
                            item.because = because(item, radio, taste, &played);
                        }
                    }
                }
                found
            }
            // Kept for Quick access. YouTube Music's mood pages show it whole.
            Section::ListenAgain => {
                let found = self.from_home(LISTEN_AGAIN)?.map(|s| Shelf { title: LISTEN_AGAIN.into(), ..s });
                if let Some(shelf) = &found {
                    crate::quick_access::set_suggested(&shelf.items);
                }
                found
            }
            // What you opened here last.
            Section::JumpBackIn => self.unnamed.then(|| shelf("Jump back in", taste.recent(false, JUMP)))?,
            // Every mix, pulled out of whichever shelf it was in.
            Section::MadeForYou => {
                let home = self.home.as_ref().filter(|_| self.whole)?.as_ref().ok()?;
                let mut mixes = Vec::new();
                for item in self.others(home).flat_map(|s| &s.items).filter(|i| is_mix(i)) {
                    add(&mut mixes, item.clone());
                }
                shelf("Made for you", mixes)
            }
            // The account's history, or this computer's.
            Section::RecentlyPlayed => {
                let played = self.played.as_ref()?.iter().flat_map(|p| &p.shelves).flat_map(|s| &s.items);
                let mut played: Vec<Item> = played.filter(|i| i.video_id.is_some()).cloned().collect();
                if played.is_empty() {
                    played = taste.recent(true, SHELF);
                }
                let mut recent = Vec::new();
                for item in played {
                    add(&mut recent, item);
                }
                recent.truncate(SHELF);
                shelf("Recently played", recent)
            }
            // From the artists you follow or play most when any of them has
            // one. Otherwise just what is new.
            Section::NewReleases => {
                let (releases, followed) = (self.releases.as_ref()?, self.followed.as_ref()?);
                let new: Vec<&Item> = releases.iter().flat_map(|p| &p.shelves).flat_map(|s| &s.items).collect();
                let yours: HashSet<String> =
                    followed.iter().cloned().chain(taste.top_artists(60)).filter(|n| !n.is_empty()).collect();
                let mine: Vec<&Item> =
                    new.iter().copied().filter(|i| makers(i).iter().any(|m| yours.contains(m))).collect();
                let (title, items) = match (mine.is_empty(), followed.is_empty()) {
                    (true, _) => ("New releases", new),
                    (false, false) => ("New from artists you follow", mine),
                    (false, true) => ("New from artists you play", mine),
                };
                shelf(title, items.into_iter().take(SHELF).cloned().collect())
            }
        })
    }
}

/// Puts the Home page together from all of its parts at once.
pub fn compose(parts: Parts, taste: &mut History) -> Result<Page, String> {
    let mut builder = Builder::default();
    for part in parts.0 {
        builder.take(part, taste);
    }
    builder.page()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Item {
        Item { title: id.into(), video_id: Some(id.into()), ..Item::default() }
    }

    fn mix(id: &str) -> Item {
        Item { title: format!("My Mix {id}"), browse_id: Some(id.into()), ..Item::default() }
    }

    fn of(title: &str, items: Vec<Item>) -> Shelf {
        Shelf { title: title.into(), items, ..Shelf::default() }
    }

    fn titles(page: &Page) -> Vec<&str> {
        page.shelves.iter().map(|s| s.title.as_str()).collect()
    }

    #[test]
    fn settles_each_section_as_its_parts_come() {
        let mut taste = History::default();
        let mut home = Builder::default();
        assert_eq!(home.take(Part::Played(Some(Page { shelves: vec![of("Today", vec![song("a")])], ..Page::default() })), &mut taste), [Section::RecentlyPlayed]);
        assert_eq!(home.take(Part::Releases(None), &mut taste), []);
        assert_eq!(home.take(Part::Followed(Vec::new()), &mut taste), [Section::NewReleases]);
        let first = Page { shelves: vec![of("Song mixes", vec![song("b")]), of("Quick picks", vec![song("c"), mix("1")])], ..Page::default() };
        // Listen again could still come.
        assert_eq!(home.take(Part::Home(Ok(first.clone()), false), &mut taste), [Section::SongMixes]);
        assert!(home.rest().is_none());
        let mut all = first;
        all.shelves.push(of("Your daily discover", vec![song("d")]));
        assert_eq!(home.take(Part::Home(Ok(all), true), &mut taste), [Section::ListenAgain, Section::MadeForYou]);
        assert!(!home.done());
        let so_far = home.so_far(true, &taste);
        let waited_for: Vec<&str> = so_far.iter().map(|(shelf, blank)| if *blank { "" } else { shelf.title.as_str() }).collect();
        assert_eq!(waited_for, ["", "Song mixes", "", "Made for you", "Recently played", "Quick picks"]);
        assert_eq!(home.take(Part::Unnamed(Vec::new()), &mut taste), [Section::JumpBackIn]);
        assert_eq!(home.take(Part::Radios(HashMap::new()), &mut taste), [Section::Discover]);
        home.dj = Some(Vec::new());
        home.settled[0] = Some(None);
        assert!(home.done());
        let page = home.page().unwrap();
        assert_eq!(titles(&page), ["Song mixes", "Your daily discover", "Made for you", "Recently played", "Quick picks"]);
        assert_eq!(page.shelves[4].items, [song("c")]);
    }

    #[test]
    fn nothing_is_on_home_twice() {
        let above = HashSet::from(["PL1".to_string(), "UC1".to_string()]);
        let page = |id: &str| Item { title: id.into(), browse_id: Some(id.into()), ..Item::default() };
        let jump = under_shortcuts(of("Jump back in", vec![page("VLPL1"), page("MPLAUC1"), page("UC2")]), &above).unwrap();
        assert_eq!(jump.items, [page("UC2")]);
        assert!(under_shortcuts(of("Made for you", vec![page("VLPL1")]), &above).is_none());
        assert!(under_shortcuts(of("Listen again", vec![page("UC2")]), &above).is_none());
    }

    #[test]
    fn says_why_there_is_no_home() {
        let mut home = Builder::default();
        home.take(Part::Home(Err("offline".into()), true), &mut History::default());
        assert!(home.done());
        assert_eq!(home.page().unwrap_err(), "offline");
    }
}
