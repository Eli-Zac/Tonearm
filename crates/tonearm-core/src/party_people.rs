//! What everyone in a Party is called and coloured (docs/party.md): one name
//! and one avatar colour each, the same in the member list and the queue. The
//! device playing the Party gives them out and sends them in its state, which
//! every other device goes by.

use crate::party::{state_adders, Adder, Member};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};

/// Avatar colours, as RGB.
const COLOURS: [u32; 6] = [0xE0565B, 0x4C8DF6, 0x3FB27F, 0xE39B3B, 0x9B6BE0, 0x2BB3C0];

/// The colour a name has by itself, as the host has theirs.
pub fn name_colour(name: &str) -> u32 {
    COLOURS[own_colour(name)]
}

/// Java's String.hashCode, so the Android build picks the same by itself.
fn own_colour(name: &str) -> usize {
    let hash = name.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32));
    hash.rem_euclid(COLOURS.len() as i32) as usize
}

#[derive(Clone, Debug, PartialEq)]
struct Person {
    /// The name they joined with, which others may have too.
    given: String,
    /// The one they are shown by: "Sam 2".
    name: String,
    /// Its place in [`COLOURS`].
    colour: usize,
}

/// Those in a Party, and those gone whose songs still show, by member id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct People(BTreeMap<String, Person>);

impl People {
    /// Goes by the room's `members`, who come with the names they joined with
    /// and are left with the ones they are shown by. Newcomers are given
    /// theirs, and those gone are forgotten, unless they are among `adders`.
    pub fn follow<'a>(&mut self, members: &mut [Member], adders: impl IntoIterator<Item = &'a Adder>) {
        let stays: HashSet<&str> = adders.into_iter().map(|a| a.id.as_str()).chain(members.iter().map(|m| m.id.as_str())).collect();
        self.0.retain(|id, _| stays.contains(id.as_str()));
        self.give_all(members);
    }

    /// Goes by the state of the device playing the Party, `members` (as
    /// [`People::follow`] left them) too. An older one says only what its
    /// songs' adders are called. Whether anything changed.
    pub fn hear(&mut self, state: &Value, members: &mut [Member]) -> bool {
        let before = self.clone();
        for member in members.iter_mut() {
            if let Some(person) = self.0.get(&member.id) {
                member.name = person.given.clone();
            }
        }
        let said: Vec<(String, String, Option<usize>)> = match state["people"].as_object() {
            Some(people) => {
                self.0.clear();
                let colour = |p: &Value| p["colour"].as_u64().map(|n| (n % COLOURS.len() as u64) as usize);
                people.iter().filter_map(|(id, p)| Some((id.clone(), p["name"].as_str()?.to_string(), colour(p)))).collect()
            }
            None => state_adders(state).filter(|a| !a.id.is_empty()).map(|a| (a.id, a.name, None)).collect(),
        };
        // Whoever was given one of these names here gives it up.
        self.0.retain(|id, p| said.iter().all(|(other, name, _)| other == id || *name != p.name));
        for (id, name, colour) in said {
            let given = members.iter().find(|m| m.id == id).map_or_else(|| name.clone(), |m| m.name.clone());
            let colour = colour.or_else(|| self.0.get(&id).map(|p| p.colour)).unwrap_or_else(|| self.free_colour(&name, members));
            self.0.insert(id, Person { given, name, colour });
        }
        self.give_all(members);
        *self != before
    }

    /// Puts the `members` and those whose songs are in it in a host's state.
    pub fn put_in(&self, state: &mut Value, members: &[Member]) {
        let mut shown: HashSet<String> = state_adders(state).map(|a| a.id).collect();
        shown.extend(members.iter().map(|m| m.id.clone()));
        let people: Map<String, Value> = self
            .0
            .iter()
            .filter(|(id, _)| shown.contains(*id))
            .map(|(id, p)| (id.clone(), json!({ "name": p.name, "colour": p.colour })))
            .collect();
        state["people"] = Value::Object(people);
    }

    /// The member `id`, who joined as `given`, as who adds a song now.
    pub fn adder(&mut self, members: &[Member], id: &str, given: &str) -> Adder {
        Adder { id: id.to_string(), name: self.give(id, given, members).name.clone() }
    }

    /// The avatar's colour, as RGB, of the member `id`, shown as `name`: by
    /// the name alone from a host too old to say the id.
    pub fn colour(&self, id: &str, name: &str) -> u32 {
        let known = self.0.get(id).or_else(|| self.0.values().find(|p| p.name == name));
        COLOURS[known.map_or_else(|| own_colour(name), |p| p.colour)]
    }

    fn give_all(&mut self, members: &mut [Member]) {
        for at in 0..members.len() {
            let name = self.give(&members[at].id, &members[at].name, members).name.clone();
            members[at].name = name;
        }
    }

    /// The person `id`, given a name and colour if they are new.
    fn give(&mut self, id: &str, given: &str, members: &[Member]) -> &Person {
        if !self.0.contains_key(id) {
            let person = Person { given: given.to_string(), name: self.free_name(given), colour: self.free_colour(given, members) };
            self.0.insert(id.to_string(), person);
        }
        &self.0[id]
    }

    /// `given`, or with a number when somebody has it: "Sam 2".
    fn free_name(&self, given: &str) -> String {
        let free = |name: &String| self.0.values().all(|p| p.name != *name);
        let numbered = (2u32..).map(|n| format!("{given} {n}"));
        std::iter::once(given.to_string()).chain(numbered).find(free).unwrap_or_default()
    }

    /// The colour the fewest `members` have, then the fewest of those gone,
    /// then the first from the name's own on.
    fn free_colour(&self, name: &str, members: &[Member]) -> usize {
        let own = own_colour(name);
        let all = |c: usize| self.0.values().filter(|p| p.colour == c).count();
        let here = |c: usize| members.iter().filter(|m| self.0.get(&m.id).is_some_and(|p| p.colour == c)).count();
        let count = COLOURS.len();
        (0..count).min_by_key(|&c| (here(c), all(c), (c + count - own) % count)).unwrap_or(own)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::party::{host_adder, is_by, owner, with_adder};

    fn members(people: &[(&str, &str)]) -> Vec<Member> {
        let member = |(at, (id, name)): (usize, &(&str, &str))| Member {
            id: id.to_string(),
            name: name.to_string(),
            host: at == 0,
            added: 0,
            online: true,
        };
        people.iter().enumerate().map(member).collect()
    }

    fn names(members: &[Member]) -> Vec<&str> {
        members.iter().map(|m| m.name.as_str()).collect()
    }

    fn colours(people: &People, members: &[Member]) -> Vec<u32> {
        members.iter().map(|m| people.colour(&m.id, &m.name)).collect()
    }

    /// A host's state with a song by each of `adders`.
    fn state(adders: &[&Adder]) -> Value {
        let mut songs = adders.iter().map(|a| with_adder(json!({ "video_id": a.id }), Some(a)));
        json!({ "song": songs.next(), "next": songs.collect::<Vec<_>>() })
    }

    #[test]
    fn a_name_has_the_colour_it_has_on_android() {
        // "Eli".hashCode() is 69762, a multiple of six.
        assert_eq!(name_colour("Eli"), COLOURS[0]);
    }

    #[test]
    fn everyone_has_a_name_and_a_colour_of_their_own() {
        let mut people = People::default();
        let mut here = members(&[("h", "Sam"), ("1", "Sam"), ("2", "Sam"), ("3", "Ana"), ("4", "Sam 2"), ("5", "Eli")]);
        people.follow(&mut here, []);
        assert_eq!(names(&here), ["Sam", "Sam 2", "Sam 3", "Ana", "Sam 2 2", "Eli"]);
        let shown: HashSet<u32> = colours(&people, &here).into_iter().collect();
        assert_eq!(shown.len(), COLOURS.len());
        // The host's is the one the join card shows.
        assert_eq!(people.colour("h", "Sam"), name_colour("Sam"));
        // The queue has what the member list has.
        let who = people.adder(&here, "2", "Sam");
        assert_eq!((who.name.as_str(), people.colour(&who.id, &who.name)), ("Sam 3", colours(&people, &here)[2]));
        // A host too old to say the id.
        assert_eq!(people.colour("", "Sam 3"), people.colour("2", "Sam 3"));
    }

    #[test]
    fn a_seventh_shares_a_colour_only_one_other_has() {
        let mut people = People::default();
        let ids = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"];
        let mut here = members(&ids.map(|id| (id, "Sam")));
        people.follow(&mut here, []);
        let shown = colours(&people, &here);
        assert!(COLOURS.iter().all(|c| shown.iter().filter(|s| *s == c).count() == 2));
    }

    #[test]
    fn names_and_colours_stay_as_people_come_and_go() {
        let mut people = People::default();
        let mut here = members(&[("h", "Eli"), ("1", "Sam"), ("2", "Sam")]);
        people.follow(&mut here, []);
        let second = people.colour("2", "Sam 2");
        // The first Sam leaves with a song still queued.
        let song = people.adder(&here, "1", "Sam");
        let gone = people.colour("1", "Sam");
        let mut here = members(&[("h", "Eli"), ("2", "Sam"), ("3", "Sam")]);
        people.follow(&mut here, [&song]);
        assert_eq!(names(&here), ["Eli", "Sam 2", "Sam 3"]);
        assert_eq!((people.colour("2", "Sam 2"), people.colour("1", "Sam")), (second, gone));
        assert!(!colours(&people, &here).contains(&gone));
        // With no songs of theirs left, the name is free again.
        let mut here = members(&[("h", "Eli"), ("2", "Sam"), ("4", "Sam")]);
        people.follow(&mut here, []);
        assert_eq!(names(&here), ["Eli", "Sam 2", "Sam"]);
        assert_eq!(people.colour("2", "Sam 2"), second);
    }

    #[test]
    fn songs_stay_with_who_added_them_when_a_namesake_leaves() {
        let mut people = People::default();
        let mut here = members(&[("h", "Eli"), ("1", "Sam"), ("2", "Sam")]);
        people.follow(&mut here, []);
        let (a, b) = (people.adder(&here, "1", "Sam"), people.adder(&here, "2", "Sam"));
        let mut here = members(&[("h", "Eli"), ("2", "Sam")]);
        people.follow(&mut here, [&a, &b]);
        assert_eq!(people.adder(&here, "2", "Sam"), b);
        assert!(is_by(&here, "2", Some(&b)) && !is_by(&here, "2", Some(&a)) && !is_by(&here, "1", Some(&a)));
        assert!(!a.same(&b));
        assert_eq!(owner(&here, Some(&a)).as_deref(), Some("1"));
        assert_eq!(owner(&here, host_adder(&here).as_ref()), None);
        assert_eq!(owner(&here, None), None);
    }

    #[test]
    fn a_guest_shows_what_the_host_gave() {
        let mut host = People::default();
        host.follow(&mut members(&[("h", "Eli"), ("1", "Sam"), ("x", "Bo")]), []);
        let gone = host.adder(&[], "1", "Sam");
        let mut there = members(&[("h", "Eli"), ("2", "Sam"), ("3", "Ana")]);
        host.follow(&mut there, [&gone]);
        let mut state = state(&[&gone]);
        host.put_in(&mut state, &there);
        assert_eq!(state["people"].as_object().unwrap().len(), 4);

        // This guest never saw the first Sam.
        let mut guest = People::default();
        let mut here = members(&[("h", "Eli"), ("2", "Sam"), ("3", "Ana")]);
        guest.follow(&mut here, []);
        assert_eq!(names(&here), ["Eli", "Sam", "Ana"]);
        assert!(guest.hear(&state, &mut here));
        assert_eq!(names(&here), ["Eli", "Sam 2", "Ana"]);
        assert_eq!(colours(&guest, &here), colours(&host, &there));
        assert_eq!(guest.colour("1", "Sam"), host.colour("1", "Sam"));
        assert!(!guest.hear(&state, &mut here));

        // Someone the host's state doesn't have yet is named meanwhile.
        let mut here = members(&[("h", "Eli"), ("2", "Sam"), ("3", "Ana"), ("4", "Sam")]);
        guest.follow(&mut here, [&gone]);
        guest.hear(&state, &mut here);
        assert_eq!(names(&here), ["Eli", "Sam 2", "Ana", "Sam 3"]);
    }

    #[test]
    fn only_those_who_show_are_sent() {
        let mut people = People::default();
        let mut here = members(&[("h", "Eli"), ("1", "Sam"), ("2", "Ana")]);
        people.follow(&mut here, []);
        let (sam, ana) = (people.adder(&here, "1", "Sam"), people.adder(&here, "2", "Ana"));
        let mut here = members(&[("h", "Eli")]);
        people.follow(&mut here, [&sam, &ana]);
        let mut state = state(&[&ana]);
        people.put_in(&mut state, &here);
        let sent: Vec<&String> = state["people"].as_object().unwrap().keys().collect();
        assert_eq!(sent, ["2", "h"]);
    }

    #[test]
    fn an_older_hosts_songs_say_the_names() {
        let mut guest = People::default();
        let mut here = members(&[("h", "Eli"), ("1", "Sam"), ("2", "Sam")]);
        guest.follow(&mut here, []);
        let before = colours(&guest, &here);
        // The host still has "Sam" for one who left.
        let song = Adder { id: "1".into(), name: "Sam 2".into() };
        assert!(guest.hear(&state(&[&song]), &mut here));
        assert_eq!(names(&here), ["Eli", "Sam 2", "Sam"]);
        assert_eq!(colours(&guest, &here)[..2], before[..2]);
        assert!(!guest.hear(&Value::Null, &mut here));
        assert_eq!(names(&here), ["Eli", "Sam 2", "Sam"]);
    }

    #[test]
    fn a_state_with_a_colour_unknown_here_still_shows() {
        let mut guest = People::default();
        let mut here = members(&[("h", "Eli")]);
        let state = json!({ "people": { "h": { "name": "Eli", "colour": 99 }, "1": { "name": "Sam" }, "2": 3 } });
        guest.hear(&state, &mut here);
        assert_eq!(names(&here), ["Eli"]);
        assert!(COLOURS.contains(&guest.colour("h", "Eli")) && COLOURS.contains(&guest.colour("1", "Sam")));
    }
}
