//! Party DJ (docs/party.md): Tonearm DJ playing for a Party.
//!
//! It knows the people there only by the songs they add and what gets
//! skipped, never by what they listen to elsewhere. Each person counts the
//! same however many songs they add, the host by their own DJ's taste, and
//! whoever the last picks suited least counts a little more in the next.
//!
//! The songs people add play in turns, as in Take turns. A song the one
//! playing can't be beat matched into gets one of the DJ's to lead into it,
//! where that mixes both ways; no song waits for more than `MOST_AHEAD` of
//! the DJ's.

use super::*;

/// The most of the DJ's songs that play before a song somebody added, in
/// all the time it waits.
pub const MOST_AHEAD: u32 = 2;
/// How long until a song still being analysed is looked at again, and how
/// often, before it is played straight on.
const AGAIN: Duration = Duration::from_secs(5);
const LOOKS: u32 = 12;
/// Songs like the added ones brought in to pick from: from how many of a
/// person's songs, and how many for each.
const SEEDS_EACH: usize = 2;
const BROUGHT_EACH: usize = 12;

/// A song somebody in the Party other than the host added.
#[derive(Clone, Debug, PartialEq)]
pub struct Add {
    pub who: String,
    pub item: Item,
    pub skipped: bool,
}

/// What a pick for a Party goes by.
#[derive(Clone, Debug, Default)]
pub struct For {
    pub adds: Vec<Add>,
    /// The songs waiting in the queue, which the DJ doesn't pick itself.
    pub waiting: Vec<String>,
    /// The one next, when the pick is one to lead into it.
    pub into: Option<Item>,
}

/// What came of asking for a pick. Only a song to lead into another can be
/// anything but one to play.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice<P> {
    Play(P),
    /// The two mix as they are, or nothing leads from one to the other.
    Straight,
    /// One of them isn't analysed yet.
    Unsure,
}

impl<P> Choice<P> {
    /// The pick as an app's queue holds a song.
    pub fn song<T>(self, of: impl FnOnce(P) -> Result<T, String>) -> Result<Choice<T>, String> {
        Ok(match self {
            Choice::Play(pick) => Choice::Play(of(pick)?),
            Choice::Straight => Choice::Straight,
            Choice::Unsure => Choice::Unsure,
        })
    }
}

/// What the desk keeps while Party DJ is on.
#[derive(Debug, Default)]
pub(super) struct Party {
    adds: Vec<Add>,
    /// The DJ's songs played since each song waiting was added.
    ahead: HashMap<String, u32>,
    /// The DJ's song put in the queue last, until it plays.
    mine: Option<String>,
    /// The songs looked at last for one to lead between them.
    looked: Option<(String, String)>,
    looks: u32,
    again: Option<Instant>,
}

fn id<T: Queued>(song: &T) -> Option<String> {
    song.item().video_id
}

impl Party {
    /// The songs waiting have waited already: they play straight on.
    pub(super) fn start<T: Queued>(queue: &Queue<T>) -> Party {
        let ahead = queue.queued_items().iter().filter_map(id).map(|id| (id, MOST_AHEAD)).collect();
        Party { ahead, ..Party::default() }
    }

    /// Follows the queue: whose songs came in, and the DJ's own playing
    /// ahead of them.
    pub(super) fn watch<T: Queued>(&mut self, queue: &Queue<T>, owner: impl Fn(&T) -> Option<String>) {
        let waiting: Vec<String> = queue.queued_items().iter().filter_map(id).collect();
        self.ahead.retain(|id, _| waiting.contains(id));
        let playing = queue.current().and_then(id);
        let mine = playing.is_some() && self.mine == playing;
        if mine {
            self.mine = None;
            // Picked to mix with the song next: nothing more leads there.
            self.looked = playing.zip(waiting.first().cloned());
            self.again = None;
        }
        for id in waiting {
            *self.ahead.entry(id).or_default() += mine as u32;
        }
        for song in queue.current().into_iter().chain(queue.queued_items()) {
            let Some(who) = owner(song) else { continue };
            let item = song.item();
            if !self.adds.iter().any(|a| a.item.video_id == item.video_id) {
                self.adds.push(Add { who, item, skipped: false });
            }
        }
    }

    /// A song plays as another version of it. A pick being asked for
    /// (`asking`) was for the old one, so the pair is looked at again.
    pub(super) fn swapped(&mut self, old: &str, new: &str, asking: bool) {
        if let Some(waited) = self.ahead.remove(old) {
            self.ahead.entry(new.to_string()).or_insert(waited);
        }
        if self.mine.as_deref() == Some(old) {
            self.mine = Some(new.to_string());
        }
        for add in self.adds.iter_mut().filter(|a| a.item.video_id.as_deref() == Some(old)) {
            add.item.video_id = Some(new.to_string());
        }
        let Some((from, to)) = &mut self.looked else { return };
        for id in [from, to] {
            if id.as_str() == old {
                *id = new.to_string();
                if asking {
                    self.again = Some(Instant::now());
                }
            }
        }
    }

    pub(super) fn over(&mut self, item: &Item, skipped: bool) {
        for add in self.adds.iter_mut().filter(|a| a.item.video_id == item.video_id) {
            add.skipped = skipped;
        }
    }

    pub(super) fn put(&mut self, item: &Item) {
        self.mine = item.video_id.clone();
    }

    /// The song waiting next, when one of the DJ's may lead into it and
    /// hasn't been looked for yet.
    pub(super) fn into<T: Queued>(&mut self, queue: &Queue<T>) -> Option<Item> {
        if queue.led() || self.ahead.values().any(|n| *n >= MOST_AHEAD) {
            return None;
        }
        let next = queue.queued_items().first()?.item();
        let pair = (queue.current().and_then(id)?, next.video_id.clone()?);
        if self.looked.as_ref() != Some(&pair) {
            self.looks = 0;
        } else if self.again.is_none_or(|at| Instant::now() < at) {
            return None;
        }
        self.looked = Some(pair);
        self.looks += 1;
        self.again = None;
        Some(next)
    }

    pub(super) fn unsure(&mut self) {
        self.again = (self.looks < LOOKS).then(|| Instant::now() + AGAIN);
    }

    pub(super) fn asks<T: Queued>(&self, queue: &Queue<T>, into: Option<Item>) -> For {
        For { adds: self.adds.clone(), waiting: queue.queued_items().iter().filter_map(id).collect(), into }
    }

    /// Whether the lead in the queue still leads where it was picked to.
    pub(super) fn leads<T: Queued>(&self, queue: &Queue<T>) -> bool {
        let pair = queue.current().and_then(id).zip(queue.queued_items().first().and_then(id));
        pair.is_some() && self.looked == pair
    }
}

/// One guest's taste: what the songs they added have in common.
#[derive(Clone, Debug)]
struct Taste {
    who: String,
    tags: Vec<(String, f32)>,
    artists: HashSet<String>,
}

/// What a set knows of the Party it plays for.
#[derive(Default)]
pub(super) struct Crowd {
    tastes: Vec<Taste>,
    /// How well the last picks suited each guest, 0 to 1.
    served: HashMap<String, f32>,
    /// The added songs that others like them were looked up for.
    seeds: Vec<(String, String)>,
    /// Songs brought in for guests, by place among the set's.
    pub(super) brought: HashSet<usize>,
}

/// The guests' tastes, one each however many songs they added. A song
/// skipped says nothing for them.
fn tastes(adds: &[Add], known: &HashMap<String, Artist>) -> Vec<Taste> {
    let mut found: Vec<Taste> = Vec::new();
    for add in adds.iter().filter(|a| !a.skipped) {
        let artist = history::fold(&first_artist(&add.item).0);
        let at = found.iter().position(|t| t.who == add.who).unwrap_or_else(|| {
            found.push(Taste { who: add.who.clone(), tags: Vec::new(), artists: HashSet::new() });
            found.len() - 1
        });
        let taste = &mut found[at];
        for (tag, weight) in known.get(&artist).map(|a| a.tags.as_slice()).unwrap_or_default() {
            match taste.tags.iter_mut().find(|(t, _)| t == tag) {
                Some((_, sum)) => *sum += weight,
                None => taste.tags.push((tag.clone(), *weight)),
            }
        }
        taste.artists.insert(artist);
    }
    // One whose artists have no tags can't be told what suits.
    found.retain(|t| !t.tags.is_empty());
    found
}

impl Taste {
    /// How well a song by `artist` with these tags suits them, 0 to 1.
    fn likes(&self, artist: &str, tags: &[(String, f32)]) -> f32 {
        if self.artists.contains(artist) { 1.0 } else { dj_scenes::cosine(tags, &self.tags) }
    }
}

impl Crowd {
    pub(super) fn hear(&mut self, adds: &[Add], known: &HashMap<String, Artist>) {
        self.tastes = tastes(adds, known);
    }

    /// What a song costs the Party: `host` for the host, and how little it
    /// suits each guest, every one of them counted alike.
    pub(super) fn cost(&self, host: f32, artist: &str, tags: &[(String, f32)]) -> f32 {
        let (mut sum, mut people) = (host, 1.0);
        for taste in &self.tastes {
            let weight = 1.5 - self.served.get(&taste.who).copied().unwrap_or(0.5);
            sum += weight * (2.0 - 2.6 * taste.likes(artist, tags));
            people += weight;
        }
        sum / people
    }

    /// How well a scene suits everyone, 0 to 1; 1 with nobody but the host.
    pub(super) fn fits(&self, tags: &[(String, f32)]) -> f32 {
        let liked: f32 = self.tastes.iter().map(|t| dj_scenes::cosine(tags, &t.tags)).sum();
        (1.0 + liked) / (1 + self.tastes.len()) as f32
    }

    /// A song was picked.
    pub(super) fn picked(&mut self, artist: &str, tags: &[(String, f32)]) {
        for taste in &self.tastes {
            let served = self.served.entry(taste.who.clone()).or_insert(0.5);
            *served = *served * 0.7 + 0.3 * taste.likes(artist, tags);
        }
    }

    /// The added song to find others like next: of whoever has had the
    /// fewest looked up.
    fn seed(&self, adds: &[Add]) -> Option<Add> {
        let had = |who: &str| self.seeds.iter().filter(|(w, _)| w == who).count();
        adds.iter()
            .filter(|a| !a.skipped && had(&a.who) < SEEDS_EACH)
            .filter(|a| a.item.video_id.as_ref().is_some_and(|id| !self.seeds.iter().any(|(_, s)| s == id)))
            .min_by_key(|a| had(&a.who))
            .cloned()
    }
}

impl Set {
    /// Takes in who the pick is for.
    pub(super) fn listen(&mut self, to: &For) {
        self.crowd.hear(&to.adds, &self.songs.known);
        self.heard.extend(to.waiting.iter().cloned());
    }

    /// A song to lead from `after` into `into`, when they don't mix as they
    /// are. `fits` says whether two songs can be beat matched, None with
    /// either not analysed.
    pub(super) fn lead(&mut self, after: &Item, into: &Item, fits: impl Fn(&Song, &Song) -> Option<bool>) -> Choice<Pick> {
        let all = self.songs.clone();
        let (Some(from), Some(to)) = (placed(&all, after), placed(&all, into)) else { return Choice::Unsure };
        match fits(&from, &to) {
            None => return Choice::Unsure,
            Some(true) => return Choice::Straight,
            Some(false) => {}
        }
        self.heard.extend([after, into].into_iter().filter_map(|i| i.video_id.clone()));
        let open = self.candidates();
        let mut found: Vec<(usize, f32)> = open
            .into_iter()
            .map(|n| {
                let song = &all.songs[n];
                (n, self.suits(&all, n) + follows(&from, song) + follows(song, &to))
            })
            .collect();
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        let leads = |n: usize| {
            let song = &all.songs[n];
            fits(&from, song) == Some(true) && fits(song, &to) == Some(true)
        };
        match found.into_iter().take(WAYS * 4).find(|(n, _)| leads(*n)) {
            Some((n, _)) => Choice::Play(self.take(n, Some(&from))),
            None => Choice::Straight,
        }
    }

    /// Has songs like one a guest added to pick from too.
    fn bring(&mut self, songs: Vec<(Item, Feel)>, known: HashMap<String, Artist>) {
        let all = Arc::make_mut(&mut self.songs);
        all.known.extend(known);
        for (item, feel) in songs {
            if all.songs.iter().any(|s| s.item.video_id == item.video_id) {
                continue;
            }
            let song = measured(all, &item, feel);
            let at = all.songs.len();
            all.songs.push(song);
            self.open.push(at);
            self.crowd.brought.insert(at);
        }
    }
}

/// Whether two songs can be beat matched.
pub(super) fn beat_match(from: &Song, to: &Song) -> Option<bool> {
    Some(ready(from)?.matches(&ready(to)?))
}

/// Looks up songs like one a guest added, on a thread of its own: its radio,
/// those of it analysed already. The picks after have them to choose from.
pub(super) fn widen(client: &Client, adds: &[Add]) {
    static BUSY: Mutex<()> = Mutex::new(());
    let seed = {
        let mut playing = playing();
        let Some(crowd) = playing.as_mut().map(|set| &mut set.crowd) else { return };
        let Some(seed) = crowd.seed(adds) else { return };
        let Some(id) = seed.item.video_id.clone() else { return };
        crowd.seeds.push((seed.who.clone(), id));
        seed
    };
    let client = client.clone();
    std::thread::spawn(move || {
        let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        let radio = client.queue(seed.item.video_id.as_deref(), None).map(|(items, _)| items).unwrap_or_default();
        let songs: Vec<Item> = std::iter::once(seed.item)
            .chain(radio)
            .filter(|i| i.video_id.is_some() && !crate::innertube::is_video(i) && !is_edit(&i.title) && !is_version(&i.title))
            .collect();
        let ids: Vec<String> = songs.iter().filter_map(|i| i.video_id.clone()).collect();
        crate::analysis_share::fetch_many(&ids);
        let mut feels = library::feels(&ids);
        let songs: Vec<(Item, Feel)> = songs
            .into_iter()
            .filter_map(|i| Some((feels.remove(i.video_id.as_ref()?).filter(|f| f.bpm > 0.0)?, i)))
            .map(|(feel, item)| (item, feel))
            .take(BROUGHT_EACH)
            .collect();
        let artists: Vec<(String, Option<String>)> = songs.iter().map(|(item, _)| first_artist(item)).collect();
        let known = dj_scenes::ensure(&client, &artists);
        if let Some(set) = playing().as_mut() {
            set.bring(songs, known);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::tests::{dj_queue, named, set};
    use super::*;

    fn by(artist: &str, id: &str) -> Item {
        Item { artists: vec![(artist.into(), None)], ..named(id) }
    }

    fn adds(songs: &[(&str, &str)]) -> Vec<Add> {
        let add = |(n, (who, artist)): (usize, &(&str, &str))| Add { who: who.to_string(), item: by(artist, &format!("add{n}")), skipped: false };
        songs.iter().enumerate().map(add).collect()
    }

    /// Songs are named for who added them, "S1" Sam's; the DJ's and the
    /// host's are in small letters.
    fn owner(item: &Item) -> Option<String> {
        item.title.chars().next().filter(|c| c.is_uppercase()).map(String::from)
    }

    fn add(queue: &mut Queue<Item>, title: &str) {
        let who = owner(&named(title));
        let place = crate::party_mode::Mode::Dj.place(who.as_deref(), false, owner);
        queue.add_where(named(title), |s| s.title == title, place);
    }

    fn titles(queue: &Queue<Item>) -> Vec<&str> {
        queue.items().iter().map(|i| i.title.as_str()).collect()
    }

    fn party(queue: &Queue<Item>) -> Desk {
        let mut desk = Desk::default();
        desk.start_party(queue);
        desk
    }

    #[test]
    fn each_guest_counts_once_however_much_they_add() {
        let mut crowd = Crowd::default();
        let set = set(Style::default());
        let mut songs = vec![("Bea", "calm1")];
        songs.extend([("Al", "loud1"); 20]);
        crowd.hear(&adds(&songs), &set.songs.known);
        let (calm, loud) = ([("bedroom pop".to_string(), 1.0)], [("drum and bass".to_string(), 1.0)]);
        assert_eq!(crowd.cost(0.0, "x", &calm), crowd.cost(0.0, "x", &loud));
        assert_eq!(crowd.fits(&calm), crowd.fits(&loud));
        // Whoever was suited last counts for less next.
        crowd.picked("x", &loud);
        assert!(crowd.cost(0.0, "x", &calm) < crowd.cost(0.0, "x", &loud));
    }

    #[test]
    fn with_nobody_adding_it_is_the_hosts_own_dj() {
        let crowd = Crowd::default();
        assert_eq!((crowd.cost(1.7, "x", &[]), crowd.fits(&[])), (1.7, 1.0));
    }

    #[test]
    fn a_skipped_song_says_nothing_for_its_adder() {
        let set = set(Style::default());
        let mut songs = adds(&[("Al", "loud1"), ("Al", "calm1")]);
        songs[0].skipped = true;
        let found = tastes(&songs, &set.songs.known);
        assert_eq!((found.len(), found[0].tags.as_slice()), (1, &[("bedroom pop".to_string(), 1.0)][..]));
        songs[1].skipped = true;
        assert!(tastes(&songs, &set.songs.known).is_empty());
    }

    #[test]
    fn guests_move_the_set_their_way() {
        let picks = |songs: &[(&str, &str)]| {
            let mut set = set(Style { genres: Vec::new(), discover: Discover::Balanced });
            // The host's DJ is in the calm scene.
            set.vibe = 0;
            set.listen(&For { adds: adds(songs), ..For::default() });
            let all = set.songs.clone();
            let open = set.left();
            let cost = |loud: bool, set: &mut Set| {
                let of: Vec<usize> = open.iter().copied().filter(|n| (*n >= 20) == loud).collect();
                of.iter().map(|&n| set.suits(&all, n)).sum::<f32>() / of.len() as f32
            };
            cost(true, &mut set) - cost(false, &mut set)
        };
        let (alone, one, three) = (picks(&[]), picks(&[("Al", "loud1")]), picks(&[("Al", "loud1"), ("Bea", "loud2"), ("Cy", "loud3")]));
        assert!(alone > one && one > three && three < 0.0, "{alone} {one} {three}");
    }

    #[test]
    fn songs_brought_for_a_guest_can_be_picked() {
        let mut set = set(Style { discover: Discover::Familiar, ..Style::default() });
        let feel = set.songs.songs[0].feel;
        let tags = |tag: &str| Artist { tags: vec![(tag.into(), 1.0)], ..Artist::default() };
        let known = HashMap::from([("jazzer".to_string(), tags("jazz"))]);
        set.bring(vec![(by("jazzer", "j1"), feel), (by("jazzer", "v0"), feel)], known);
        assert_eq!((set.songs.songs.len(), set.crowd.brought.len()), (41, 1), "v0 is there already");
        assert!(set.candidates().contains(&40));
    }

    #[test]
    fn a_lead_mixes_both_ways_or_there_is_none() {
        let mut set = set(Style::default());
        let (after, into) = (set.songs.songs[0].item.clone(), set.songs.songs[30].item.clone());
        let is = |s: &Song, item: &Item| s.item.video_id == item.video_id;
        // Only through a song by calm3.
        let fits = |a: &Song, b: &Song| Some((is(a, &after) && b.artist == "calm3") || (a.artist == "calm3" && is(b, &into)));
        let Choice::Play(pick) = set.lead(&after, &into, fits) else { panic!("no lead") };
        assert_eq!(first_artist(&pick.item).0, "calm3");
        // They mix as they are, nothing leads there, or it can't be told.
        assert_eq!(set.lead(&after, &into, |_, _| Some(true)).kind(), "straight");
        assert_eq!(set.lead(&after, &into, |_, _| Some(false)).kind(), "straight");
        assert_eq!(set.lead(&after, &into, |_, _| None).kind(), "unsure");
        assert_eq!(set.lead(&after, &named("nowhere"), |_, _| Some(false)).kind(), "unsure");
    }

    impl Choice<Pick> {
        fn kind(&self) -> &'static str {
            match self {
                Choice::Play(_) => "play",
                Choice::Straight => "straight",
                Choice::Unsure => "unsure",
            }
        }
    }

    #[test]
    fn no_song_waits_for_more_than_two_of_the_djs() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        for song in ["S1", "S2", "S3", "S4"] {
            add(&mut queue, song);
        }
        let mut leads = 0;
        let mut played = Vec::new();
        while queue.queued() > 0 {
            // The DJ takes every chance it is given.
            while let Some(ask) = desk.ask(&mut queue, owner) {
                assert!(ask.leads());
                leads += 1;
                assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named(&format!("d{leads}"))))), Answered::Led);
            }
            queue.go(queue.index() + 1);
            played.push(queue.current().unwrap().title.clone());
        }
        assert_eq!(played, ["d1", "S1", "d2", "S2", "S3", "S4"]);
    }

    #[test]
    fn a_song_swapped_for_another_version_has_waited_as_long() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        add(&mut queue, "S1");
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("d")))), Answered::Led);
        queue.go(1);
        assert!(desk.ask(&mut queue, owner).is_none());
        assert!(queue.swap_at(2, |s| s.title == "S1", named("S1song")));
        desk.swapped("S1", "S1song");
        // Nor is another lead looked for.
        assert!(desk.ask(&mut queue, owner).is_none());
        let party = desk.party.as_ref().unwrap();
        assert_eq!((party.ahead.get("S1song"), party.ahead.len(), party.adds.len()), (Some(&1), 1, 1));
    }

    #[test]
    fn a_song_swapped_while_a_lead_is_found_is_looked_at_again() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        add(&mut queue, "S1");
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert!(queue.swap_at(1, |s| s.title == "S1", named("S1song")));
        desk.swapped("S1", "S1song");
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("d")))), Answered::Late);
        assert!(desk.ask(&mut queue, owner).is_some_and(|ask| ask.leads()));
    }

    #[test]
    fn songs_take_turns_and_a_late_one_waits_its_own() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        for song in ["A1", "A2", "B1"] {
            add(&mut queue, song);
        }
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("d")))), Answered::Led);
        add(&mut queue, "C1");
        assert_eq!(titles(&queue), ["a", "d", "A1", "B1", "C1", "A2"]);
        assert!(desk.ask(&mut queue, owner).is_none());
    }

    #[test]
    fn a_lead_goes_once_it_leads_elsewhere() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        add(&mut queue, "S1");
        add(&mut queue, "T1");
        let ask = desk.ask(&mut queue, owner).unwrap();
        desk.answer(&mut queue, ask, Ok(Choice::Play(named("d"))));
        // The host takes S1 out: another is looked for into T1.
        queue.remove(2, |a, b| a.title == b.title);
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert_eq!(titles(&queue), ["a", "T1"]);
        assert_eq!(ask.party.as_ref().unwrap().into.as_ref().unwrap().title, "T1");
        assert_eq!(ask.since.gone[0].title, "d");
        // Another in front while that was looked for: too late.
        queue.play_next(named("host"), |_| false);
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("e")))), Answered::Late);
        assert_eq!(titles(&queue), ["a", "host", "T1"]);
    }

    #[test]
    fn a_song_not_analysed_is_looked_at_again_then_played() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        add(&mut queue, "S1");
        for look in 1..=LOOKS {
            let ask = desk.ask(&mut queue, owner).unwrap();
            assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Unsure)), Answered::Late);
            assert!(desk.ask(&mut queue, owner).is_none());
            let again = &mut desk.party.as_mut().unwrap().again;
            assert_eq!(again.is_some(), look < LOOKS);
            *again = again.map(|_| Instant::now());
        }
        assert!(desk.ask(&mut queue, owner).is_none());
        assert_eq!(titles(&queue), ["a", "S1"]);
    }

    #[test]
    fn the_dj_picks_alone_only_with_nobody_waiting() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert!(!ask.leads());
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("d")))), Answered::Play { song: named("d"), go: false });
        queue.extend([named("d")]);
        // Somebody adds one: it goes first, and the pick is made again.
        add(&mut queue, "S1");
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert!(ask.leads());
        assert_eq!(titles(&queue), ["a", "S1"]);
        desk.answer(&mut queue, ask, Ok(Choice::Straight));
        assert!(desk.ask(&mut queue, owner).is_none());
        // Theirs playing, the DJ carries on after it, knowing who it is for.
        queue.go(1);
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert_eq!((ask.leads(), ask.after.title.as_str()), (false, "S1"));
        assert_eq!(ask.party.unwrap().adds, [Add { who: "S".into(), item: named("S1"), skipped: false }]);
    }

    #[test]
    fn songs_waiting_as_it_comes_on_play_straight() {
        let mut queue = dj_queue(&["a"]);
        add(&mut queue, "S1");
        let mut desk = party(&queue);
        assert!(desk.ask(&mut queue, owner).is_none());
        // Off again, Tonearm DJ picks after the songs queued, as ever.
        desk.end_party();
        assert_eq!(desk.ask(&mut queue, owner).unwrap().after.title, "S1");
    }

    #[test]
    fn a_pick_in_while_the_queue_is_aside_leaves_it_free_to_ask_again() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = Desk::default();
        desk.start();
        let ask = desk.ask(&mut queue, owner).unwrap();
        let mut hosts = Queue::default();
        hosts.set(vec![named("h")], 0);
        assert_eq!(desk.answer(&mut hosts, ask, Ok(Choice::Play(named("d")))), Answered::Late);
        assert!(desk.ask(&mut queue, owner).is_some());
    }

    #[test]
    fn switching_it_up_goes_on_to_the_song_waiting() {
        let mut queue = dj_queue(&["a"]);
        let mut desk = party(&queue);
        add(&mut queue, "S1");
        assert!(desk.switch(&mut queue));
        let ask = desk.ask(&mut queue, owner).unwrap();
        assert!(ask.since.switch && !ask.leads());
        assert_eq!(desk.answer(&mut queue, ask, Ok(Choice::Play(named("d")))), Answered::Play { song: named("d"), go: true });
    }
}
