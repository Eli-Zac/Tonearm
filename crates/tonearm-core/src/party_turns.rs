//! The turn order the host sets in a Party's member list (docs/party.md). It
//! travels in the host's state, and counts while the mode takes turns.

use crate::party::Member;
use crate::party_mode::Mode;
use crate::queue::Queue;
use serde_json::{json, Value};

/// Who queued a song, as in `party_mode`: None is the host.
type Owner = Option<String>;

/// The ids of the members in the order the host dragged them to, their own
/// among them. Empty until they drag someone: turns then go as
/// [`Mode::place`] and [`Mode::arrange`] have them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turns(Vec<String>);

impl Turns {
    /// The order in a host's state. None when it says none: never set, or
    /// from an older device.
    pub fn said_in(state: &Value) -> Option<Turns> {
        Turns::from_json(&state["turns"])
    }

    /// Goes by a host's state. One that says no order changes nothing, as with
    /// [`Mode::said_in`]. Whether anything changed.
    pub fn hear(&mut self, state: &Value) -> bool {
        match Turns::said_in(state) {
            Some(said) if said != *self => {
                *self = said;
                true
            }
            _ => false,
        }
    }

    /// Puts the order in a host's state, once it is set.
    pub fn put_in(&self, state: &mut Value) {
        if !self.0.is_empty() {
            state["turns"] = self.to_json();
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!(self.0)
    }

    pub(crate) fn from_json(ids: &Value) -> Option<Turns> {
        let ids: Vec<String> = ids.as_array()?.iter().filter_map(|id| id.as_str().map(str::to_string)).collect();
        (!ids.is_empty()).then_some(Turns(ids))
    }

    /// The room's `members` as the member list shows them: in turn order while
    /// `mode` takes turns, those not in it after the others.
    pub fn shown<'a>(&self, mode: Mode, members: &'a [Member]) -> Vec<&'a Member> {
        let mut shown: Vec<&'a Member> = members.iter().collect();
        if mode.takes_turns() {
            shown.sort_by_key(|m| self.0.iter().position(|id| *id == m.id).unwrap_or(self.0.len()));
        }
        shown
    }

    /// The order once the host drags the member `id` to the place `to` in the
    /// list [`Turns::shown`] gives. None when that changes nothing.
    pub fn dragged(&self, mode: Mode, members: &[Member], id: &str, to: usize) -> Option<Turns> {
        if !mode.takes_turns() {
            return None;
        }
        let mut ids: Vec<String> = self.shown(mode, members).into_iter().map(|m| m.id.clone()).collect();
        let from = ids.iter().position(|other| other == id)?;
        let to = to.min(ids.len() - 1);
        if from == to {
            return None;
        }
        let who = ids.remove(from);
        ids.insert(to, who);
        Some(Turns(ids))
    }

    /// As [`Mode::place`], going by this order once it is set: the song goes
    /// after `who`'s own last one, where the fewest others end up on the wrong
    /// side of it. They stay as they are, dragged about by hand or not.
    pub fn place<T>(
        &self,
        mode: Mode,
        members: &[Member],
        who: Option<&str>,
        batch: bool,
        owner: impl Fn(&T) -> Owner,
    ) -> impl FnOnce(Option<&T>, &[T]) -> usize {
        let circle = self.circle(mode, members);
        let who = who.map(str::to_string);
        move |playing, queued| {
            let Some(circle) = circle else {
                return mode.place(who.as_deref(), batch, owner)(playing, queued);
            };
            let mut owners: Vec<Owner> = queued.iter().map(&owner).collect();
            let mut best = owners.iter().rposition(|o| *o == who).map_or(0, |last| last + 1);
            owners.push(who);
            let turns = turns_of(circle, &playing.and_then(&owner), &owners);
            let new = turns[queued.len()];
            // How many more are on the wrong side than at the first place.
            let (mut wrong, mut least) = (0i64, 0i64);
            for at in best..queued.len() {
                wrong += if turns[at] > new { 1 } else { -1 };
                if wrong < least {
                    (best, least) = (at + 1, wrong);
                }
            }
            best
        }
    }

    /// As [`Mode::arrange`], going by this order once it is set.
    pub fn arrange<T>(&self, mode: Mode, members: &[Member], queue: &mut Queue<T>, owner: impl Fn(&T) -> Owner) {
        let Some(circle) = self.circle(mode, members) else {
            return mode.arrange(queue, owner);
        };
        let playing = queue.current().and_then(&owner);
        let owners: Vec<Owner> = queue.queued_items().iter().map(&owner).collect();
        let turns = turns_of(circle, &playing, &owners);
        let mut order: Vec<usize> = (0..owners.len()).collect();
        order.sort_by_key(|&at| turns[at]);
        queue.order_queued(&order);
    }

    /// The members as the owners of songs, in the order their turns go round.
    /// None when this order doesn't count: never set, or `mode` takes no turns.
    fn circle(&self, mode: Mode, members: &[Member]) -> Option<Vec<Owner>> {
        let counts = mode.takes_turns() && !self.0.is_empty();
        counts.then(|| self.shown(mode, members).into_iter().map(|m| (!m.host).then(|| m.id.clone())).collect())
    }
}

/// Each song's turn, by its owner: which of theirs it is, then how far round
/// the `circle` they are from whoever's song is `playing`. Owners who left
/// the Party come at its end.
fn turns_of(mut circle: Vec<Owner>, playing: &Owner, owners: &[Owner]) -> Vec<(usize, usize)> {
    for who in std::iter::once(playing).chain(owners) {
        if !circle.contains(who) {
            circle.push(who.clone());
        }
    }
    let seat = |who: &Owner| circle.iter().position(|o| o == who).unwrap_or(0);
    let first = seat(playing) + 1;
    let mut had = vec![0; circle.len()];
    owners
        .iter()
        .map(|who| {
            let at = seat(who);
            had[at] += 1;
            (had[at], (at + circle.len() - first) % circle.len())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::party::Kept;

    /// Songs are named for who added them: "A1" is A's, "-1" the host's.
    fn owner(song: &&str) -> Owner {
        (!song.starts_with('-')).then(|| song[..1].to_string())
    }

    /// The host, "h", and guests by their ids, in the room's order.
    fn members(ids: &[&str]) -> Vec<Member> {
        ids.iter().map(|id| Member { id: id.to_string(), name: format!("Name {id}"), host: *id == "h", added: 0, online: true }).collect()
    }

    fn turns(ids: &[&str]) -> Turns {
        Turns(ids.iter().map(|id| id.to_string()).collect())
    }

    fn ids<'a>(shown: &[&'a Member]) -> Vec<&'a str> {
        shown.iter().map(|m| m.id.as_str()).collect()
    }

    fn add(turns: &Turns, mode: Mode, members: &[Member], queue: &mut Queue<&'static str>, songs: &[&'static str]) {
        for &song in songs {
            let who = owner(&song);
            queue.add_where(song, |s| *s == song, turns.place(mode, members, who.as_deref(), false, owner));
        }
    }

    fn playing(list: &[&'static str]) -> Queue<&'static str> {
        let mut queue = Queue::default();
        queue.set(list.to_vec(), 0);
        queue
    }

    #[test]
    fn turns_go_round_the_dragged_order_from_the_song_playing() {
        let here = members(&["h", "A", "B", "C"]);
        let order = turns(&["C", "h", "A", "B"]);
        for mode in [Mode::Turns, Mode::Karaoke, Mode::Dj] {
            let mut queue = playing(&["A0", "-rest"]);
            add(&order, Mode::Normal, &here, &mut queue, &["A1", "A2", "B1", "C1", "-1", "B2"]);
            assert_eq!(queue.queued_items(), ["A1", "A2", "B1", "C1", "-1", "B2"]);
            order.arrange(mode, &here, &mut queue, owner);
            assert_eq!(queue.items(), ["A0", "B1", "C1", "-1", "A1", "B2", "A2", "-rest"]);
            assert_eq!(queue.queued(), 6);
            // Added one by one they end up the same, and as each plays, the
            // rest are still in order.
            let mut one_by_one = playing(&["A0", "-rest"]);
            add(&order, mode, &here, &mut one_by_one, &["A1", "A2", "B1", "C1", "-1", "B2"]);
            assert_eq!(one_by_one.items(), queue.items());
            for at in 1..6 {
                queue.go(at);
                order.arrange(mode, &here, &mut queue, owner);
                assert_eq!(queue.items(), one_by_one.items());
            }
        }
    }

    #[test]
    fn someone_without_songs_is_skipped_and_has_their_place_back() {
        let here = members(&["h", "A", "B", "C"]);
        let order = turns(&["A", "B", "C", "h"]);
        let mut queue = playing(&["A0"]);
        add(&order, Mode::Turns, &here, &mut queue, &["C1", "A1", "C2"]);
        assert_eq!(queue.queued_items(), ["C1", "A1", "C2"]);
        add(&order, Mode::Turns, &here, &mut queue, &["B1", "B2"]);
        assert_eq!(queue.queued_items(), ["B1", "C1", "A1", "B2", "C2"]);
    }

    #[test]
    fn a_new_song_leaves_hand_dragged_ones_where_they_are() {
        let here = members(&["h", "A", "B", "C"]);
        let order = turns(&["A", "B", "C", "h"]);
        let mut queue = playing(&["-list"]);
        add(&order, Mode::Turns, &here, &mut queue, &["A1", "B1", "C1", "A2"]);
        // A second song put first doesn't let the next one in ahead of B and C.
        queue.move_item(4, 1);
        add(&order, Mode::Turns, &here, &mut queue, &["B2", "-1"]);
        assert_eq!(queue.items(), ["-list", "A2", "A1", "B1", "C1", "-1", "B2"]);

        // Nor does one put last hold it back.
        let mut queue = playing(&["-list"]);
        add(&order, Mode::Turns, &here, &mut queue, &["A1", "B1", "C1", "B2", "C2"]);
        queue.move_item(1, 5);
        add(&order, Mode::Turns, &here, &mut queue, &["-1"]);
        assert_eq!(queue.items(), ["-list", "B1", "C1", "-1", "B2", "C2", "A1"]);
    }

    #[test]
    fn newcomers_come_after_the_order_and_those_gone_last() {
        // C left with a song waiting; D and E joined since.
        let here = members(&["h", "D", "A", "E", "B"]);
        let order = turns(&["h", "C", "B", "A"]);
        assert_eq!(ids(&order.shown(Mode::Turns, &here)), ["h", "B", "A", "D", "E"]);
        let mut queue = playing(&["-list"]);
        add(&order, Mode::Normal, &here, &mut queue, &["C1", "E1", "D1", "A1", "B1", "-1"]);
        order.arrange(Mode::Turns, &here, &mut queue, owner);
        assert_eq!(queue.queued_items(), ["B1", "A1", "D1", "E1", "C1", "-1"]);
        // The song playing may be theirs too: the circle starts over.
        let mut queue = playing(&["C0"]);
        add(&order, Mode::Turns, &here, &mut queue, &["C1", "E1", "-1"]);
        assert_eq!(queue.queued_items(), ["-1", "E1", "C1"]);
    }

    #[test]
    fn the_host_has_a_place_in_the_middle() {
        let here = members(&["h", "A", "B"]);
        let order = turns(&["B", "h", "A"]);
        let mut queue = playing(&["B0"]);
        add(&order, Mode::Turns, &here, &mut queue, &["B1", "A1", "-1", "-2"]);
        assert_eq!(queue.queued_items(), ["-1", "A1", "B1", "-2"]);
        queue.go(1);
        order.arrange(Mode::Turns, &here, &mut queue, owner);
        assert_eq!(queue.queued_items(), ["A1", "B1", "-2"]);
    }

    #[test]
    fn never_dragged_all_is_as_the_mode_has_it() {
        let here = members(&["h", "A", "B"]);
        let songs = ["B1", "B2", "A1", "-1", "A2"];
        for mode in Mode::ALL {
            let mut queue = playing(&["-list", "-rest"]);
            add(&Turns::default(), mode, &here, &mut queue, &songs);
            let mut plain = playing(&["-list", "-rest"]);
            for song in songs {
                plain.add_where(song, |s| *s == song, mode.place(owner(&song).as_deref(), false, owner));
            }
            assert_eq!(queue.items(), plain.items());
            Turns::default().arrange(mode, &here, &mut queue, owner);
            mode.arrange(&mut plain, owner);
            assert_eq!(queue.items(), plain.items());
            assert_eq!(ids(&Turns::default().shown(mode, &here)), ["h", "A", "B"]);
        }
    }

    #[test]
    fn dragging_a_member_sets_the_order() {
        let here = members(&["h", "A", "B"]);
        let order = Turns::default().dragged(Mode::Turns, &here, "h", 2).unwrap();
        assert_eq!(order, turns(&["A", "B", "h"]));
        // From the list as it shows, a newcomer at its end.
        let here = members(&["h", "C", "A", "B"]);
        assert_eq!(order.dragged(Mode::Karaoke, &here, "C", 0), Some(turns(&["C", "A", "B", "h"])));
        assert_eq!(order.dragged(Mode::Turns, &here, "A", 9), Some(turns(&["B", "h", "C", "A"])));
        assert_eq!(order.dragged(Mode::Turns, &here, "A", 0), None);
        assert_eq!(order.dragged(Mode::Turns, &here, "gone", 0), None);
        assert_eq!(order.dragged(Mode::Normal, &here, "C", 0), None);
    }

    #[test]
    fn the_order_shows_and_counts_only_while_the_mode_takes_turns() {
        let here = members(&["h", "A", "B"]);
        let order = turns(&["B", "A", "h"]);
        for mode in Mode::ALL {
            let shown = if mode.takes_turns() { ["B", "A", "h"] } else { ["h", "A", "B"] };
            assert_eq!(ids(&order.shown(mode, &here)), shown);
        }
        // To Normal and back, the order is still there.
        let mut queue = playing(&["-list"]);
        add(&order, Mode::Normal, &here, &mut queue, &["A1", "B1"]);
        order.arrange(Mode::Normal, &here, &mut queue, owner);
        assert_eq!(queue.queued_items(), ["A1", "B1"]);
        order.arrange(Mode::Turns, &here, &mut queue, owner);
        assert_eq!(queue.queued_items(), ["B1", "A1"]);
    }

    #[test]
    fn the_order_travels_in_the_state_and_is_kept() {
        let order = turns(&["B", "h", "A"]);
        let mut state = json!({ "mode": "turns" });
        Turns::default().put_in(&mut state);
        assert_eq!(state, json!({ "mode": "turns" }));
        assert_eq!(Kept::of(&state).unwrap().turns, Turns::default());

        order.put_in(&mut state);
        assert_eq!(state["turns"], json!(["B", "h", "A"]));
        assert_eq!(Kept::of(&state).unwrap().turns, order);
        let mut heard = Turns::default();
        assert!(heard.hear(&state) && !heard.hear(&state));
        assert_eq!(heard, order);
    }

    #[test]
    fn a_state_without_turns_changes_nothing() {
        let mut order = turns(&["A", "h"]);
        for state in [Value::Null, json!({ "mode": "turns" }), json!({ "turns": [] }), json!({ "turns": "A" }), json!({ "turns": [1] })] {
            assert_eq!(Turns::said_in(&state), None);
            assert!(!order.hear(&state));
        }
        assert_eq!(order, turns(&["A", "h"]));
    }
}
