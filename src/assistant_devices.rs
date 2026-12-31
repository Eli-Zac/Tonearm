//! `list_devices` and `play_on`: where an AI assistant can have the music
//! play. This computer, the account's other devices with Tonearm open, and
//! the Cast devices on this computer's network, each picked as a click in
//! the Devices panel would. Through the cloud the account's hub answers the
//! two (server/src/connect.ts), and asks each computer for its Cast devices
//! (`cast_devices`) and to cast (`cast_to`).

use crate::assistants::ask;
use crate::{cast, App};
use serde_json::{json, Value};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tonearm_core::item_line::credit;

/// How long a move between Tonearms may take: its two steps, and a little.
const MOVE_WAIT: Duration = Duration::from_secs(22);
/// How long a Cast device gets: a TV waking up can take most of a minute.
const CAST_WAIT: Duration = Duration::from_secs(70);
const NOTHING: &str = "Nothing is playing to move.";

#[derive(Clone, PartialEq, Debug)]
enum Place {
    Here,
    /// The device this computer controls: the music is there already.
    Active,
    /// A line of the Devices panel's Tonearm Connect section.
    Connect(usize),
    /// A Cast device's id.
    Cast(String),
}

#[derive(Clone, PartialEq, Debug)]
struct Spot {
    name: String,
    kind: String,
    line: String,
    place: Place,
}

fn cast_kind(device: &cast::Device) -> &'static str {
    match (device.group, device.screen) {
        (true, _) => "speaker group",
        (_, true) => "TV",
        _ => "speaker",
    }
}

/// The one of `spots` that `asked` means, by its name, part of it, or its
/// kind. A Cast device's kind has to be all that was said: "kitchen speaker"
/// never picks another room's speaker because the kitchen's is off.
fn named<'a>(spots: &'a [Spot], asked: &str) -> Result<&'a Spot, String> {
    let fold = |text: &str| text.to_lowercase().replace(['’', '\''], "").trim().to_string();
    let want = fold(asked);
    let names = |spots: &[&Spot]| spots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ");
    let all: Vec<&Spot> = spots.iter().collect();
    if want.is_empty() {
        return Err(format!("Name a device: {}.", names(&all)));
    }
    if want == "this computer" {
        return spots.iter().find(|s| s.place == Place::Here).ok_or_else(|| NOTHING.into());
    }
    let short = want.trim_start_matches("the ").trim_start_matches("my ");
    let is_kind = |spot: &&Spot| {
        let kind = fold(&spot.kind);
        !kind.is_empty() && if matches!(spot.place, Place::Cast(_)) { short == kind } else { want.contains(&kind) }
    };
    let tries: [&dyn Fn(&&Spot) -> bool; 3] =
        [&|s| fold(&s.name) == want, &|s| fold(&s.name).contains(&want) || want.contains(&fold(&s.name)), &is_kind];
    for fits in tries {
        let found: Vec<&Spot> = spots.iter().filter(|s| fits(s)).collect();
        match found.as_slice() {
            [] => {}
            [one] => return Ok(one),
            many => return Err(format!("More than one device matches {asked}: {}.", names(many))),
        }
    }
    Err(format!("{asked} is offline, or not on this network. Online: {}.", names(&all)))
}

/// Waits for `done` on the open Tonearm. False when it never came.
fn wait_for(wait: Duration, done: fn(&Rc<App>) -> bool) -> Result<bool, String> {
    let since = Instant::now();
    loop {
        if ask(done)? {
            return Ok(true);
        }
        if since.elapsed() > wait {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl App {
    /// The name of the device the music comes out of.
    pub(crate) fn playing_on(&self) -> String {
        let (remote, cast) = (self.ui.get_connect_remote(), self.ui.get_cast_name());
        match (remote.is_empty(), cast.is_empty()) {
            (false, _) => remote.into(),
            (_, false) => cast.into(),
            _ => tonearm_core::account::device_name(),
        }
    }

    fn spots(&self) -> Vec<Spot> {
        let mut spots = Vec::new();
        let remote = self.connect.borrow().as_ref().and_then(|l| l.link.remote().map(|r| (r.name.clone(), r.kind.clone())));
        let song = self.player.borrow().queue.current().map(|item| match credit(item) {
            by if by.is_empty() => item.title.clone(),
            by => format!("{} by {by}", item.title),
        });
        let song = song.map_or("nothing playing".to_string(), |song| format!("{} {song}", if self.ui.get_playing() { "playing" } else { "paused on" }));
        let cast_to = self.ui.get_cast_name();
        let line = match (&remote, cast_to.is_empty()) {
            (Some(_), _) => "nothing playing".to_string(),
            (_, true) => song.clone(),
            (_, false) => format!("{song}, on {cast_to}"),
        };
        spots.push(Spot { name: tonearm_core::account::device_name(), kind: "computer".into(), line, place: Place::Here });
        if let Some((name, kind)) = remote {
            spots.push(Spot { name, kind, line: song, place: Place::Active });
        }
        if let Some(linked) = self.connect.borrow().as_ref() {
            for (at, row) in linked.rows.iter().enumerate().filter(|(_, row)| row.id.is_some()) {
                spots.push(Spot { name: row.name.clone(), kind: row.kind.clone(), line: row.line.clone(), place: Place::Connect(at) });
            }
        }
        spots.extend(self.cast_spots());
        spots
    }

    fn cast_spots(&self) -> Vec<Spot> {
        let (playing, connecting) = (self.ui.get_cast_name(), self.ui.get_cast_connecting());
        let spot = |device: cast::Device| Spot {
            line: match playing == device.name.as_str() {
                true if connecting => "connecting".into(),
                true => "in use by Tonearm".into(),
                false => "ready".into(),
            },
            kind: cast_kind(&device).into(),
            name: device.name,
            place: Place::Cast(device.id),
        };
        self.found_cast_devices().into_iter().map(spot).collect()
    }
}

/// The devices a Stream Deck key can be for, as its settings page lists them.
pub(crate) fn names() -> Result<Value, String> {
    let spots = ask(|app| app.spots())?;
    let one = |s: Spot| json!({ "id": s.name, "title": s.name, "kind": s.kind });
    let (cast, own): (Vec<Spot>, Vec<Spot>) = spots.into_iter().partition(|s| matches!(s.place, Place::Cast(_)));
    let group = |name: &str, spots: Vec<Spot>| json!({ "name": name, "lists": spots.into_iter().map(one).collect::<Vec<_>>() });
    Ok(json!([group("Your devices", own), group("Speakers and TVs", cast)]))
}

pub(crate) fn list() -> Result<String, String> {
    let lines = ask(|app| app.spots())?;
    let line = |s: Spot| match s.place {
        Place::Cast(_) => format!("- {} (Cast {}): {}", s.name, s.kind, s.line),
        _ => format!("- {} ({}): {}", s.name, if s.kind.is_empty() { "device" } else { &s.kind }, s.line),
    };
    Ok(format!("Devices online:\n{}", lines.into_iter().map(line).collect::<Vec<_>>().join("\n")))
}

pub(crate) fn play_on(asked: &str) -> Result<String, String> {
    let spots = ask(|app| app.spots())?;
    let spot = named(&spots, asked)?.clone();
    if !ask(|app| app.ui.get_has_track())? {
        return Err(NOTHING.into());
    }
    let name = spot.name;
    match spot.place {
        Place::Active => Ok(format!("Already playing on {name}.")),
        Place::Here => {
            let casting = stop_casting()?;
            Ok(if move_here()? || casting { format!("Moved to {name}.") } else { format!("Already playing on {name}.") })
        }
        Place::Connect(at) => {
            ask(move |app| app.connect_picked(at))?;
            if !wait_for(MOVE_WAIT, |app| app.connect_showing())? {
                return Err(format!("{name} didn't start playing in time."));
            }
            // Paused by the move, so nothing sounds here as the cast ends.
            stop_casting()?;
            Ok(format!("Moved to {name}."))
        }
        Place::Cast(id) => {
            move_here()?;
            cast_to(name, id)
        }
    }
}

/// Brings the music here from the device this computer controls. Whether it
/// had to.
fn move_here() -> Result<bool, String> {
    if !ask(|app| app.connect_showing())? {
        return Ok(false);
    }
    ask(|app| {
        let at = app.connect.borrow().as_ref().and_then(|l| l.rows.iter().position(|row| row.id.is_none()));
        if let Some(at) = at {
            app.connect_picked(at);
        }
    })?;
    match wait_for(MOVE_WAIT, |app| !app.connect_showing())? {
        true => Ok(true),
        false => Err("The music couldn't be moved to this computer first.".into()),
    }
}

/// Ends a cast, playing on here. Whether there was one.
fn stop_casting() -> Result<bool, String> {
    ask(|app| {
        let casting = app.is_casting();
        app.cast_picked(-1);
        casting
    })
}

/// Casts to a device, and waits until it plays or says why it won't.
fn cast_to(name: String, id: String) -> Result<String, String> {
    let there = name.clone();
    if ask(move |app| app.is_casting() && !app.ui.get_cast_connecting() && app.ui.get_cast_name() == there.as_str())? {
        return Ok(format!("Already playing on {name}."));
    }
    let (tx, rx) = mpsc::channel();
    let playing = ask(move |app| app.cast_told(&id, tx).then(|| app.ui.get_playing()))?;
    let playing = playing.ok_or_else(|| format!("{name} is offline."))?;
    let after = |reason: String| format!("{}. The music is {}on this computer.", reason.trim_end_matches('.'), if playing { "paused " } else { "" });
    match rx.recv_timeout(CAST_WAIT) {
        Ok(Ok(())) if playing => Ok(format!("Moved to {name}.")),
        Ok(Ok(())) => Ok(format!("Moved to {name}. It's paused, as it was.")),
        Ok(Err(reason)) => Err(after(reason)),
        Err(_) => Err(format!("{name} didn't start playing in time.")),
    }
}

/// For the hub: the Cast devices here, and the one played to.
pub(crate) fn cast_devices() -> Result<String, String> {
    ask(|app| {
        let devices: Vec<Value> = app.cast_spots().iter().map(|s| json!({ "name": s.name, "kind": s.kind })).collect();
        let casting = app.is_casting().then(|| app.ui.get_cast_name().to_string());
        json!({ "casting": casting, "devices": devices }).to_string()
    })
}

/// For the hub: casts to the device of this very name, or to none.
pub(crate) fn cast_from_hub(name: Option<&str>) -> Result<String, String> {
    let Some(name) = name else {
        stop_casting()?;
        return Ok(format!("Moved to {}.", tonearm_core::account::device_name()));
    };
    if !ask(|app| app.ui.get_has_track())? {
        return Err(NOTHING.into());
    }
    let found = ask(|app| app.cast_spots())?.into_iter().find(|s| s.name == name);
    match found.map(|s| s.place) {
        Some(Place::Cast(id)) => cast_to(name.to_string(), id),
        _ => Err(format!("{name} is offline.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spots() -> Vec<Spot> {
        let spot = |name: &str, kind: &str, place| Spot { name: name.into(), kind: kind.into(), line: String::new(), place };
        vec![
            spot("DESK", "computer", Place::Here),
            spot("Sam’s S22", "phone", Place::Connect(0)),
            spot("Bedroom Speaker", "speaker", Place::Cast("b".into())),
            spot("Lounge Room TV", "TV", Place::Cast("t".into())),
        ]
    }

    #[test]
    fn devices_go_by_name_part_of_it_or_kind() {
        let spots = spots();
        let name = |asked: &str| named(&spots, asked).map(|s| s.name.as_str());
        assert_eq!(name("bedroom speaker"), Ok("Bedroom Speaker"));
        assert_eq!(name("Lounge"), Ok("Lounge Room TV"));
        assert_eq!(name("the TV"), Ok("Lounge Room TV"));
        assert_eq!(name("sams s22"), Ok("Sam’s S22"));
        assert_eq!(name("my phone"), Ok("Sam’s S22"));
        assert_eq!(name("this computer"), Ok("DESK"));
        assert!(name("room").unwrap_err().starts_with("More than one device"));
    }

    #[test]
    fn a_speaker_that_is_off_never_plays_on_another() {
        let told = named(&spots(), "Kitchen Speaker").unwrap_err();
        assert!(told.starts_with("Kitchen Speaker is offline"), "{told}");
        assert!(told.contains("Bedroom Speaker"));
    }
}
