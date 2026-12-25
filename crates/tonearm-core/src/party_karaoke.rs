//! Karaoke, a Party's mode (docs/party.md): whoever added a song sings it.
//! Every device goes by the host's state, which the host itself reads as it
//! sends it: whose turn it is, and whose vocals are off (`karaoke::sing`).

use crate::karaoke;
use crate::party::{is_by, Adder, Member};
use crate::party_mode::Mode;
use serde_json::Value;

/// Who sings, by the name their songs go under. None for a song nobody
/// chose, which plays with its own vocals.
#[derive(Clone, Debug, Default, PartialEq)]
struct Singers {
    now: Option<String>,
    next: Option<String>,
}

/// Where this device's own user stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Turn {
    #[default]
    Waiting,
    Next,
    Now,
}

/// What changed on a [`Karaoke::beat`], for the app to show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Beat {
    /// The lines say something else.
    pub changed: bool,
    /// This device's user's turn came nearer. Not for the host, whose big
    /// lyrics say it to the room.
    pub say: Option<&'static str>,
    /// The big lyrics should open.
    pub open_lyrics: bool,
}

/// The mode as one device in the Party follows it. Vocals play as their
/// slider says again once this is dropped.
#[derive(Default)]
pub struct Karaoke {
    singers: Singers,
    turn: Turn,
    /// The song `turn` was last said for.
    said: Option<String>,
    lyrics_due: bool,
    /// Vocals are off for this Party's songs.
    sung: bool,
}

impl Karaoke {
    /// The host picked `mode` on the device playing the Party, which was in
    /// `before`. The big lyrics open with it, or with the first song after,
    /// and never by themselves again: closed, they stay closed.
    pub fn picked(&mut self, before: Mode, mode: Mode) {
        self.lyrics_due = mode == Mode::Karaoke && (self.lyrics_due || before != mode);
    }

    /// Goes by the host's `state`. `me` is this device's member id, and
    /// `plays` whether the Party's music comes out of this device now.
    pub fn beat(&mut self, state: &Value, members: &[Member], me: &str, plays: bool) -> Beat {
        let on = Mode::of_state(state) == Mode::Karaoke;
        let adder = |song: &Value| Adder::of(song).map(|a| a.name);
        let id = |song: &Value| song["video_id"].as_str().map(str::to_string);
        let (song, next) = (&state["song"], state["next"].as_array().map_or(&[][..], Vec::as_slice));

        if on && plays {
            let sung = std::iter::once(song).chain(next).filter(|song| adder(song).is_some()).filter_map(id);
            karaoke::sing(song["video_id"].as_str(), sung);
            self.sung = true;
        } else {
            self.stop_singing();
        }

        let singers = if on {
            Singers { now: adder(song), next: next.first().and_then(adder) }
        } else {
            Singers::default()
        };
        let own = members.iter().find(|m| m.id == me);
        let mine = |song: &Value| on && is_by(members, me, Adder::of(song).as_ref());
        let (turn, at) = if mine(song) {
            (Turn::Now, Some(song))
        } else if next.first().is_some_and(mine) {
            (Turn::Next, next.first())
        } else {
            (Turn::Waiting, None)
        };
        let of = at.and_then(id);
        let say = (own.is_some_and(|m| !m.host) && (turn, &of) != (self.turn, &self.said)).then(|| turn.say()).flatten();
        let changed = (&singers, turn) != (&self.singers, self.turn);
        (self.singers, self.turn, self.said) = (singers, turn, of);
        let open_lyrics = on && plays && song.is_object() && std::mem::take(&mut self.lyrics_due);
        Beat { changed, say, open_lyrics }
    }

    /// For the top of the queue, to this device's own user: "You're up
    /// next", "Up next: Sam". Empty when there is nothing to say.
    pub fn line(&self) -> String {
        self.turn.say().map(str::to_string).or_else(|| self.up_next()).unwrap_or_default()
    }

    /// For over the big lyrics, to everyone in the room: "Sam's turn • Up
    /// next: Eli".
    pub fn room_line(&self) -> String {
        self.room_parts().concat()
    }

    /// `room_line` as who sings now, the words between and who is next, so
    /// that a name too long for the screen can be cut without the other.
    pub fn room_parts(&self) -> [String; 3] {
        let Singers { now, next } = &self.singers;
        let between = match (now, next) {
            (Some(_), Some(_)) => "'s turn • Up next: ",
            (Some(_), None) => "'s turn",
            (None, Some(_)) => "Up next: ",
            (None, None) => "",
        };
        [now.clone().unwrap_or_default(), between.into(), next.clone().unwrap_or_default()]
    }

    fn stop_singing(&mut self) {
        if std::mem::take(&mut self.sung) {
            karaoke::stop_singing();
        }
    }

    fn up_next(&self) -> Option<String> {
        self.singers.next.as_ref().map(|name| format!("Up next: {name}"))
    }
}

impl Drop for Karaoke {
    fn drop(&mut self) {
        self.stop_singing();
    }
}

impl Turn {
    fn say(self) -> Option<&'static str> {
        match self {
            Turn::Waiting => None,
            Turn::Next => Some("You're up next"),
            Turn::Now => Some("Your turn to sing"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn members() -> Vec<Member> {
        let member = |id: &str, name: &str, host| Member { id: id.into(), name: name.into(), host, online: true, added: 0 };
        vec![member("h", "Eli", true), member("s", "Sam", false), member("t", "Sam", false)]
    }

    /// A host's state, its songs as (id, who added it).
    fn state(songs: &[(&str, &str)]) -> Value {
        let mut songs = songs.iter().map(|(id, by)| json!({ "video_id": id, "added_by": by }));
        json!({ "mode": "karaoke", "song": songs.next(), "next": songs.collect::<Vec<_>>() })
    }

    #[test]
    fn a_guest_hears_of_their_turn_once() {
        let mut sam = Karaoke::default();
        let first = state(&[("a", "Eli"), ("b", "Sam 2"), ("c", "Sam")]);
        let beat = sam.beat(&first, &members(), "s", false);
        assert_eq!((beat.changed, beat.say), (true, None));
        assert_eq!(sam.line(), "Up next: Sam 2");
        let second = state(&[("b", "Sam 2"), ("c", "Sam")]);
        assert_eq!(sam.beat(&second, &members(), "s", false).say, Some("You're up next"));
        assert_eq!(sam.beat(&second, &members(), "s", false), Beat::default());
        let third = state(&[("c", "Sam"), ("d", "Sam")]);
        assert_eq!(sam.beat(&third, &members(), "s", false).say, Some("Your turn to sing"));
        assert_eq!((sam.line().as_str(), sam.room_line().as_str()), ("Your turn to sing", "Sam's turn • Up next: Sam"));
        // Another of their own straight after is a turn of its own.
        assert_eq!(sam.beat(&state(&[("d", "Sam")]), &members(), "s", false).say, Some("Your turn to sing"));
    }

    #[test]
    fn a_turn_goes_by_who_added_the_song_not_their_name() {
        let mut songs = state(&[("a", "Sam"), ("b", "Sam 2")]);
        songs["song"]["added_by_id"] = json!("gone");
        songs["next"][0]["added_by_id"] = json!("s");
        let mut sam = Karaoke::default();
        assert_eq!(sam.beat(&songs, &members(), "s", false).say, Some("You're up next"));
    }

    #[test]
    fn the_host_is_told_by_the_lines_alone() {
        let mut host = Karaoke::default();
        let beat = host.beat(&state(&[("a", "Eli"), ("b", "Sam")]), &members(), "h", false);
        assert_eq!((beat.say, host.line().as_str()), (None, "Your turn to sing"));
        assert_eq!(host.room_line(), "Eli's turn • Up next: Sam");
        // The names apart from the words, for a screen to cut them.
        let parts = |songs: &[(&str, &str)]| {
            let mut room = Karaoke::default();
            room.beat(&state(songs), &members(), "h", false);
            room.room_parts()
        };
        assert_eq!(parts(&[("a", "Eli"), ("b", "Sam")]), ["Eli", "'s turn • Up next: ", "Sam"]);
        assert_eq!(parts(&[("a", "Eli")]), ["Eli", "'s turn", ""]);
        assert_eq!(parts(&[("a", ""), ("b", "Sam")]), ["", "Up next: ", "Sam"]);
        assert_eq!(parts(&[("a", "")]), ["", "", ""]);
    }

    #[test]
    fn nothing_is_said_of_songs_nobody_chose_or_in_other_modes() {
        let mut guest = Karaoke::default();
        guest.beat(&state(&[("radio", ""), ("more", "")]), &members(), "s", false);
        assert_eq!((guest.line(), guest.room_line()), (String::new(), String::new()));
        let mut other = state(&[("a", "Sam"), ("b", "Sam")]);
        other["mode"] = json!("turns");
        assert_eq!(guest.beat(&other, &members(), "s", false), Beat::default());
        assert_eq!(guest.line(), "");
    }

    #[test]
    fn vocals_go_only_from_songs_somebody_sings() {
        let _alone = karaoke::SINGING_TEST.lock().unwrap();
        let level = |id: &str| karaoke::level_of(Some(id));
        let own = level("sung-c");
        let mut host = Karaoke::default();
        host.beat(&state(&[("sung-a", "Sam"), ("sung-b", "Eli"), ("sung-c", "")]), &members(), "h", true);
        assert_eq!((level("sung-a"), level("sung-b"), level("sung-c")), (0.0, 0.0, own));
        // Another of the account's devices plays the Party now.
        host.beat(&state(&[("sung-a", "Sam")]), &members(), "h", false);
        assert_eq!(level("sung-a"), own);
        host.beat(&state(&[("sung-a", "Sam")]), &members(), "h", true);
        drop(host);
        assert_eq!(level("sung-a"), own);
    }

    #[test]
    fn the_big_lyrics_open_once() {
        let _alone = karaoke::SINGING_TEST.lock().unwrap();
        let mut host = Karaoke::default();
        host.picked(Mode::Normal, Mode::Karaoke);
        let empty = json!({ "mode": "karaoke" });
        assert!(!host.beat(&empty, &members(), "h", false).open_lyrics, "nothing plays yet");
        // Picked again before a song starts, they are still owed.
        host.picked(Mode::Karaoke, Mode::Karaoke);
        let song = state(&[("lyrics-a", "")]);
        assert!(host.beat(&song, &members(), "h", true).open_lyrics);
        assert!(!host.beat(&state(&[("lyrics-b", "")]), &members(), "h", true).open_lyrics);
        host.picked(Mode::Karaoke, Mode::Karaoke);
        assert!(!host.beat(&song, &members(), "h", true).open_lyrics);
        // Turned off and on again, they are wanted again.
        host.picked(Mode::Karaoke, Mode::Normal);
        host.picked(Mode::Normal, Mode::Karaoke);
        assert!(host.beat(&song, &members(), "h", true).open_lyrics);
    }
}
