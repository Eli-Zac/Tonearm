//! The votes in a Party whose mode is Voting (docs/party.md): which waiting
//! songs people want next, and who wants the playing one skipped. The host
//! keeps them; everyone else has them from the host's state, and shows their
//! own press at once until the next state says how it went.

use crate::party::{Adder, Member};
use crate::party_mode::Mode;
use crate::queue::Queue;
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// One press: a vote for a waiting song, or to skip the playing one, given
/// or taken back.
#[derive(Clone, Debug, PartialEq)]
pub struct Vote {
    pub video_id: String,
    /// To skip it. Said outright, so a vote for a song that has just started
    /// isn't taken as one against it.
    pub skip: bool,
    pub on: bool,
}

impl Vote {
    pub fn to_args(&self) -> Value {
        json!({ "video_id": self.video_id, "skip": self.skip, "on": self.on })
    }

    pub fn from_args(args: &Value) -> Option<Vote> {
        Some(Vote {
            video_id: args["video_id"].as_str().filter(|id| !id.is_empty())?.to_string(),
            skip: args["skip"].as_bool().unwrap_or(false),
            on: args["on"].as_bool()?,
        })
    }

    /// As a guest sends it to the Party's room.
    pub fn message(&self) -> Value {
        let mut message = self.to_args();
        message["type"] = json!("vote");
        message
    }
}

/// How a member goes in the votes: the start of their id, as 30 songs' worth
/// of whole ones from a full Party wouldn't fit the room's largest message.
pub fn voter(member_id: &str) -> String {
    member_id.chars().take(8).collect()
}

/// Who added a song, as a voter: the member `added` stands for, or the host
/// for None. None once they left.
pub fn voter_named(members: &[Member], added: Option<&Adder>) -> Option<String> {
    let member = match added {
        Some(added) => members.iter().find(|m| added.member(members) == Some(m.id.as_str())),
        None => members.iter().find(|m| m.host),
    };
    member.map(|m| voter(&m.id))
}

/// The votes for one song, and when it came among the others: ties play in
/// the order the songs were added.
#[derive(Clone, Debug, PartialEq)]
struct Ballot {
    came: u64,
    voters: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Votes {
    songs: HashMap<String, Ballot>,
    came: u64,
    playing: String,
    skip: Vec<String>,
    /// How many votes skip the playing song.
    needed: usize,
}

fn press(voters: &mut Vec<String>, who: &str, on: bool) {
    voters.retain(|v| v != who);
    if on {
        voters.push(who.to_string());
    }
}

fn names(v: &Value) -> Option<Vec<String>> {
    Some(v.as_array()?.iter().filter_map(|n| n.as_str().map(str::to_string)).collect())
}

impl Votes {
    pub fn count(&self, video_id: &str) -> usize {
        self.songs.get(video_id).map_or(0, |b| b.voters.len())
    }

    pub fn voted(&self, video_id: &str, who: &str) -> bool {
        self.songs.get(video_id).is_some_and(|b| b.voters.iter().any(|v| v == who))
    }

    pub fn voted_skip(&self, who: &str) -> bool {
        self.skip.iter().any(|v| v == who)
    }

    /// The songs with a vote now, or that had one.
    pub fn songs(&self) -> impl Iterator<Item = &str> {
        self.songs.keys().map(String::as_str)
    }

    /// The playing song, which a vote to skip is for.
    pub fn playing(&self) -> &str {
        &self.playing
    }

    /// "2 of 3", for the button that votes to skip. Empty with nobody to
    /// outvote, where there is no button.
    pub fn skip_line(&self) -> String {
        if self.needed < 2 || self.playing.is_empty() {
            return String::new();
        }
        format!("{} of {}", self.skip.len(), self.needed)
    }

    /// Whether `video_id` is one of the songs voted on, which a host's app that
    /// reopened counts among the queued ones.
    pub fn has(&self, video_id: &str) -> bool {
        self.songs.contains_key(video_id)
    }

    /// `who`'s press. One vote each, however often it is sent.
    pub fn take(&mut self, who: &str, vote: &Vote) {
        if vote.skip {
            if vote.video_id == self.playing {
                press(&mut self.skip, who, vote.on);
            }
        } else if vote.video_id != self.playing {
            self.came += 1;
            let came = self.came;
            let ballot = self.songs.entry(vote.video_id.clone()).or_insert_with(|| Ballot { came, voters: Vec::new() });
            press(&mut ballot.voters, who, vote.on);
        }
    }

    /// `who` adds a song waiting already: a vote for it. False when they had
    /// one, or it is playing.
    pub fn again(&mut self, who: &str, video_id: &str) -> bool {
        let counts = video_id != self.playing && !self.voted(video_id, who);
        if counts {
            self.take(who, &Vote { video_id: video_id.to_string(), skip: false, on: true });
        }
        counts
    }

    /// The Party's people changed. Whoever left loses their votes. Skipping
    /// takes more than half of those here now, and someone who is away
    /// counts on neither side of it.
    pub fn members(&mut self, members: &[Member]) {
        let all: HashSet<String> = members.iter().map(|m| voter(&m.id)).collect();
        let here: HashSet<String> = members.iter().filter(|m| m.host || m.online).map(|m| voter(&m.id)).collect();
        for ballot in self.songs.values_mut() {
            ballot.voters.retain(|v| all.contains(v));
        }
        self.skip.retain(|v| here.contains(v));
        self.needed = here.len() / 2 + 1;
    }

    /// Whether the votes to skip are enough now. Says so once for a song.
    pub fn skip_passed(&mut self) -> bool {
        let passed = self.needed > 0 && self.skip.len() >= self.needed;
        if passed {
            self.skip.clear();
        }
        passed
    }

    /// The song `old` plays as another version of it, `new`: its votes and its
    /// place among the others carry on.
    pub fn swapped(&mut self, old: &str, new: &str) {
        if self.playing == old {
            self.playing = new.to_string();
        }
        if let Some(ballot) = self.songs.remove(old) {
            self.songs.entry(new.to_string()).or_insert(ballot);
        }
    }

    /// Keeps up with the queue: a song's votes end when it plays or leaves
    /// the queue, and one newly queued starts with the vote of who added it
    /// (`adder`), which they can take back.
    pub fn follow<T>(&mut self, queue: &Queue<T>, id: impl Fn(&T) -> Option<&str>, adder: impl Fn(&T) -> Option<String>) {
        let playing = queue.current().and_then(&id).unwrap_or_default();
        if self.playing != playing {
            self.playing = playing.to_string();
            self.skip.clear();
        }
        let next = (queue.index() + 1).min(queue.items().len());
        let coming: HashSet<&str> = queue.items()[next..].iter().filter_map(&id).filter(|s| self.songs.contains_key(*s)).collect();
        self.songs.retain(|song, _| song != &self.playing && coming.contains(song.as_str()));
        for song in queue.queued_items() {
            let Some(key) = id(song).filter(|key| *key != self.playing && !self.songs.contains_key(*key)) else { continue };
            self.came += 1;
            self.songs.insert(key.to_string(), Ballot { came: self.came, voters: adder(song).into_iter().collect() });
        }
    }

    /// Puts the queue in the order of the votes: the most voted next, ties
    /// as they were added, and a song voted for in the rest of the list up
    /// among the queued ones. Whether anything moved.
    pub fn arrange<T>(&mut self, queue: &mut Queue<T>, id: impl Fn(&T) -> Option<&str>, adder: impl Fn(&T) -> Option<String>) -> bool {
        self.follow(queue, &id, adder);
        let mut moved = false;
        if !queue.dj() {
            for at in queue.queued_end()..queue.items().len() {
                // A song the list holds twice goes up once.
                let queued = |song: &str| queue.queued_items().iter().any(|q| id(q) == Some(song));
                if id(&queue.items()[at]).is_some_and(|song| self.count(song) > 0 && !queued(song)) {
                    queue.queue_up(at);
                    moved = true;
                }
            }
        }
        let rank = |song: &T| match id(song).and_then(|song| self.songs.get(song)) {
            Some(ballot) => (Reverse(ballot.voters.len()), ballot.came),
            None => (Reverse(0), u64::MAX),
        };
        let ranks: Vec<_> = queue.queued_items().iter().map(rank).collect();
        let mut order: Vec<usize> = (0..ranks.len()).collect();
        order.sort_by_key(|&at| ranks[at]);
        if order.iter().enumerate().any(|(to, &from)| to != from) {
            queue.order_queued(&order);
            moved = true;
        }
        moved
    }

    /// Adds the votes to a host's state, for the others to show. Older apps
    /// and pages leave them be.
    pub fn put_in(&self, state: &mut Value) {
        if let Some(next) = state["next"].as_array_mut() {
            for song in next {
                let voters = song["video_id"].as_str().and_then(|id| self.songs.get(id)).map(|b| json!(b.voters));
                if let Some(voters) = voters {
                    song["voters"] = voters;
                }
            }
        }
        state["skip_votes"] = json!({ "voters": self.skip, "needed": self.needed });
    }

    /// The votes in a host's state. None of them unless its mode is Voting.
    pub fn of_state(state: &Value) -> Votes {
        let mut votes = Votes::default();
        if Mode::of_state(state) != Mode::Voting {
            return votes;
        }
        votes.playing = state["song"]["video_id"].as_str().unwrap_or_default().to_string();
        votes.skip = names(&state["skip_votes"]["voters"]).unwrap_or_default();
        votes.needed = state["skip_votes"]["needed"].as_u64().unwrap_or(0) as usize;
        for song in state["next"].as_array().into_iter().flatten() {
            if let (Some(id), Some(voters)) = (song["video_id"].as_str(), names(&song["voters"])) {
                votes.came += 1;
                votes.songs.insert(id.to_string(), Ballot { came: votes.came, voters });
            }
        }
        votes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, host: bool, online: bool) -> Member {
        Member { id: id.into(), name: id.into(), host, added: 0, online }
    }

    fn people() -> Vec<Member> {
        vec![member("eli", true, true), member("sam", false, true), member("ana", false, true)]
    }

    fn vote(song: &str, on: bool) -> Vote {
        Vote { video_id: song.into(), skip: false, on }
    }

    fn skip(song: &str) -> Vote {
        Vote { video_id: song.into(), skip: true, on: true }
    }

    fn id<'a>(song: &'a &'static str) -> Option<&'a str> {
        Some(song)
    }

    /// Songs are named for who added them: "sam1". Anything else is the host's.
    fn adder(song: &&'static str) -> Option<String> {
        let who = song.trim_end_matches(|c: char| c.is_ascii_digit());
        Some(if ["sam", "ana"].contains(&who) { who } else { "eli" }.to_string())
    }

    fn party(list: &[&'static str], queued: &[&'static str]) -> (Votes, Queue<&'static str>) {
        let mut queue = Queue::default();
        queue.set(list.to_vec(), 0);
        for song in queued {
            queue.add(*song, |s| s == song);
        }
        let mut votes = Votes::default();
        votes.members(&people());
        votes.arrange(&mut queue, id, adder);
        (votes, queue)
    }

    fn cast(votes: &mut Votes, queue: &mut Queue<&'static str>, who: &str, press: Vote) {
        votes.take(who, &press);
        votes.arrange(queue, id, adder);
    }

    #[test]
    fn the_most_voted_song_plays_next_and_ties_play_as_added() {
        let (mut votes, mut queue) = party(&["list", "rest"], &["sam1", "sam2", "ana1"]);
        assert_eq!(queue.items(), ["list", "sam1", "sam2", "ana1", "rest"]);
        cast(&mut votes, &mut queue, "eli", vote("ana1", true));
        assert_eq!(queue.items(), ["list", "ana1", "sam1", "sam2", "rest"]);
        cast(&mut votes, &mut queue, "ana", vote("sam2", true));
        assert_eq!(queue.items(), ["list", "sam2", "ana1", "sam1", "rest"]);
        // Taken back, a song returns to its place among its equals.
        cast(&mut votes, &mut queue, "eli", vote("ana1", false));
        assert_eq!(queue.items(), ["list", "sam2", "sam1", "ana1", "rest"]);
        assert_eq!(queue.queued(), 3);
    }

    #[test]
    fn a_vote_counts_once_and_the_adder_has_theirs_already() {
        let (mut votes, mut queue) = party(&["list"], &["sam1"]);
        assert!(votes.voted("sam1", "sam"));
        for _ in 0..3 {
            cast(&mut votes, &mut queue, "sam", vote("sam1", true));
            cast(&mut votes, &mut queue, "ana", vote("sam1", true));
        }
        assert_eq!(votes.count("sam1"), 2);
        // Taken back, the adder's isn't given again by the next vote.
        cast(&mut votes, &mut queue, "sam", vote("sam1", false));
        cast(&mut votes, &mut queue, "ana", vote("sam1", false));
        assert_eq!(votes.count("sam1"), 0);
    }

    #[test]
    fn adding_a_song_waiting_already_is_a_vote_for_it() {
        let (mut votes, _) = party(&["list"], &["sam1"]);
        assert!(votes.again("ana", "sam1"));
        // Not taken back by adding it once more, nor the adder's by theirs.
        assert!(!votes.again("ana", "sam1") && !votes.again("sam", "sam1"));
        assert!(!votes.again("ana", "list"));
        assert_eq!((votes.count("sam1"), votes.count("list")), (2, 0));
    }

    #[test]
    fn a_song_of_the_list_voted_for_joins_the_queued_ones() {
        let (mut votes, mut queue) = party(&["list", "one", "two", "three"], &["sam1"]);
        cast(&mut votes, &mut queue, "ana", vote("two", true));
        assert_eq!(queue.items(), ["list", "sam1", "two", "one", "three"]);
        cast(&mut votes, &mut queue, "sam", vote("two", true));
        assert_eq!(queue.items(), ["list", "two", "sam1", "one", "three"]);
        assert_eq!(queue.queued(), 2);
        // A song that isn't in the queue has no votes.
        cast(&mut votes, &mut queue, "sam", vote("gone", true));
        assert!(!votes.has("gone"));
    }

    #[test]
    fn a_song_the_list_holds_twice_is_queued_once() {
        let (mut votes, mut queue) = party(&["list", "one", "two", "three", "two"], &[]);
        cast(&mut votes, &mut queue, "ana", vote("two", true));
        cast(&mut votes, &mut queue, "sam", vote("two", true));
        assert_eq!(queue.items(), ["list", "two", "one", "three", "two"]);
        assert_eq!((queue.queued(), votes.count("two")), (1, 2));
    }

    #[test]
    fn a_video_swapped_for_its_song_keeps_its_votes_and_place() {
        let (mut votes, mut queue) = party(&["list", "rest"], &["sam1", "video"]);
        cast(&mut votes, &mut queue, "sam", vote("video", true));
        cast(&mut votes, &mut queue, "ana", vote("video", true));
        cast(&mut votes, &mut queue, "ana", skip("list"));
        assert!(queue.swap_at(1, |s| *s == "video", "song"));
        votes.swapped("video", "song");
        assert!(queue.swap_at(0, |s| *s == "list", "other"));
        votes.swapped("list", "other");
        assert!(!votes.arrange(&mut queue, id, adder));
        assert_eq!(queue.items(), ["other", "song", "sam1", "rest"]);
        assert_eq!((votes.count("song"), votes.has("video")), (3, false));
        assert!(votes.voted_skip("ana"));
        // One with votes already keeps its own.
        votes.swapped("sam1", "song");
        assert_eq!((votes.count("song"), votes.has("sam1")), (3, false));
    }

    #[test]
    fn autoplays_song_voted_for_leaves_autoplay() {
        let (mut votes, mut queue) = party(&["list"], &[]);
        queue.extend_autoplay(["radio1", "radio2"]);
        cast(&mut votes, &mut queue, "ana", vote("radio2", true));
        cast(&mut votes, &mut queue, "ana", vote("radio1", true));
        assert_eq!(queue.items(), ["list", "radio2", "radio1"]);
        assert_eq!((queue.queued(), queue.autoplay_start()), (2, 3));
    }

    #[test]
    fn a_songs_votes_end_when_it_plays() {
        let (mut votes, mut queue) = party(&["list", "rest"], &["sam1", "ana1"]);
        cast(&mut votes, &mut queue, "ana", vote("sam1", true));
        cast(&mut votes, &mut queue, "ana", skip("list"));
        queue.go(1);
        votes.follow(&queue, id, adder);
        assert_eq!((votes.count("sam1"), votes.playing()), (0, "sam1"));
        assert_eq!(votes.skip_line(), "0 of 2");
        // A vote for it, sent as it started, is not one to skip it; nor does
        // a vote to skip the song before.
        cast(&mut votes, &mut queue, "ana", vote("sam1", true));
        cast(&mut votes, &mut queue, "ana", skip("list"));
        assert_eq!((votes.count("sam1"), votes.skip_line().as_str()), (0, "0 of 2"));
    }

    #[test]
    fn more_than_half_of_those_here_skip_a_song() {
        let (mut votes, mut queue) = party(&["list", "rest"], &[]);
        assert_eq!(votes.skip_line(), "0 of 2");
        cast(&mut votes, &mut queue, "sam", skip("list"));
        cast(&mut votes, &mut queue, "sam", skip("list"));
        assert_eq!(votes.skip_line(), "1 of 2");
        assert!(votes.voted_skip("sam") && !votes.skip_passed());
        cast(&mut votes, &mut queue, "eli", skip("list"));
        assert!(votes.skip_passed());
        assert!(!votes.skip_passed());
    }

    #[test]
    fn half_is_not_enough_and_whoever_is_away_does_not_count() {
        let mut votes = Votes::default();
        let needed = |votes: &mut Votes, members: &[Member]| {
            votes.members(members);
            votes.needed
        };
        assert_eq!(needed(&mut votes, &people()[..1]), 1);
        assert_eq!(needed(&mut votes, &people()[..2]), 2);
        assert_eq!(needed(&mut votes, &people()), 2);
        let mut four = people();
        four.push(member("tom", false, true));
        assert_eq!(needed(&mut votes, &four), 3);
        four[3].online = false;
        assert_eq!(needed(&mut votes, &four), 2);
        // Alone, the host just skips.
        votes.playing = "list".into();
        votes.members(&people()[..1]);
        assert_eq!(votes.skip_line(), "");
    }

    #[test]
    fn leaving_takes_your_votes_and_being_away_only_the_one_to_skip() {
        let (mut votes, mut queue) = party(&["list", "rest"], &["sam1", "ana1"]);
        cast(&mut votes, &mut queue, "sam", vote("ana1", true));
        cast(&mut votes, &mut queue, "sam", skip("list"));
        let mut members = people();
        members[1].online = false;
        votes.members(&members);
        assert_eq!((votes.count("ana1"), votes.voted_skip("sam")), (2, false));
        members.remove(1);
        votes.members(&members);
        votes.arrange(&mut queue, id, adder);
        assert_eq!((votes.count("ana1"), votes.count("sam1")), (1, 0));
        assert_eq!(queue.items(), ["list", "ana1", "sam1", "rest"]);
    }

    #[test]
    fn someone_leaving_can_be_what_passes_a_skip() {
        let (mut votes, mut queue) = party(&["list", "rest"], &[]);
        let mut members = people();
        members.push(member("tom", false, true));
        votes.members(&members);
        cast(&mut votes, &mut queue, "sam", skip("list"));
        cast(&mut votes, &mut queue, "ana", skip("list"));
        assert!(!votes.skip_passed());
        members.pop();
        votes.members(&members);
        assert!(votes.skip_passed());
    }

    #[test]
    fn the_votes_travel_in_the_state() {
        let (mut votes, mut queue) = party(&["list", "one", "rest"], &["sam1", "ana1"]);
        cast(&mut votes, &mut queue, "eli", vote("ana1", true));
        cast(&mut votes, &mut queue, "sam", vote("sam1", false));
        cast(&mut votes, &mut queue, "sam", skip("list"));
        let next: Vec<Value> = queue.items()[1..].iter().map(|s| json!({ "video_id": s })).collect();
        let mut state = json!({ "song": { "video_id": "list" }, "next": next, "mode": "voting" });
        votes.put_in(&mut state);
        // A song nobody could have voted for yet stays as it was.
        assert!(state["next"][2].get("voters").is_none());
        let mut read = Votes::of_state(&state);
        assert_eq!((read.count("ana1"), read.count("sam1"), read.skip_line().as_str()), (2, 0, "1 of 2"));
        assert!(read.voted("ana1", "eli") && read.voted_skip("sam") && !read.voted("one", "sam"));
        // Taken up by another of the host's devices, it all carries on: an
        // adder's vote taken back isn't given again.
        read.members(&people());
        assert!(!read.arrange(&mut queue, id, adder));
        assert_eq!(read.count("sam1"), 0);
        // From a host too old for votes, or in another mode: none.
        state["mode"] = json!("turns");
        assert_eq!(Votes::of_state(&state), Votes::default());
        assert_eq!(Votes::of_state(&Value::Null), Votes::default());
    }

    #[test]
    fn a_full_partys_votes_fit_the_rooms_largest_message() {
        let everyone: Vec<Member> = (0..50).map(|n| member(&format!("{n:08}-1111-2222-3333-444444444444"), n == 0, true)).collect();
        let mut votes = Votes::default();
        votes.members(&everyone);
        let next: Vec<Value> = (0..crate::party::STATE_NEXT).map(|n| json!({ "video_id": format!("song{n}") })).collect();
        for m in &everyone {
            for n in 0..crate::party::STATE_NEXT {
                votes.take(&voter(&m.id), &vote(&format!("song{n}"), true));
            }
        }
        let mut state = json!({ "next": next });
        votes.put_in(&mut state);
        assert!(state.to_string().len() < 20 * 1024);
    }

    #[test]
    fn a_vote_goes_both_ways_and_adders_are_found_by_name() {
        for press in [vote("a", true), skip("b")] {
            assert_eq!(Vote::from_args(&press.message()), Some(press));
        }
        assert_eq!(Vote::from_args(&json!({ "video_id": "", "on": true })), None);
        assert_eq!(Vote::from_args(&json!({ "video_id": "a" })), None);
        let mut members = people();
        members[2].name = "sam".into();
        let voter = |id: &str, name: &str| voter_named(&members, Some(&Adder { id: id.into(), name: name.into() }));
        assert_eq!(voter("", "sam").as_deref(), Some("sam"));
        assert_eq!(voter("", "sam 2").as_deref(), Some("ana"));
        assert_eq!(voter("ana", "sam").as_deref(), Some("ana"));
        assert_eq!(voter_named(&members, None).as_deref(), Some("eli"));
        assert_eq!((voter("", "gone"), voter("tom", "sam")), (None, None));
    }
}
