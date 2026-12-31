//! What an AI assistant changes about the playing beside its place: shuffle
//! and repeat, the sleep timer and how loud the vocals are. Each goes the
//! same way as its button.

use crate::assistants::ask;
use tonearm_core::session::Repeat;
use tonearm_core::sleep;
use crate::App;
use serde_json::{json, Value};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) const SHUFFLES: [&str; 3] = ["off", "on", "smart"];
pub(crate) const REPEATS: [(&str, Repeat); 3] = [("off", Repeat::Off), ("all", Repeat::All), ("one", Repeat::One)];
/// Where the sleep timer can stop beside after a while.
pub(crate) const ENDS: [(&str, usize); 2] = [("song", sleep::END_OF_SONG), ("queue", sleep::END_OF_QUEUE)];

/// How long a song's vocals are given to turn out not to turn down, which
/// isn't known before they are first turned down.
const VOCALS_WAIT: Duration = Duration::from_secs(4);

pub(crate) fn play_order(arguments: &Value) -> Result<String, String> {
    let shuffle = match arguments["shuffle"].as_str() {
        Some(asked) => Some(SHUFFLES.into_iter().find(|name| *name == asked).ok_or_else(|| format!("Shuffle is one of {}.", SHUFFLES.join(", ")))?),
        None => None,
    };
    let repeat = match arguments["repeat"].as_str() {
        Some(asked) => Some(REPEATS.into_iter().find(|(name, _)| *name == asked).ok_or("Repeat is one of off, all, one.")?.1),
        None => None,
    };
    if shuffle.is_none() && repeat.is_none() {
        return Err("Give shuffle, repeat or both.".into());
    }
    ask(move |app| {
        if app.party_showing() {
            return Err("The queue is the Party host's, and so are its shuffle and repeat.".to_string());
        }
        let off = shuffle.is_none_or(|s| s == "off") && repeat.is_none_or(|r| r == Repeat::Off);
        if !off && app.ui.get_connect_remote() == "" && app.player.borrow().queue.dj() {
            return Err("Tonearm DJ picks each song as it goes, so there is nothing to shuffle or repeat.".into());
        }
        if let Some(shuffle) = shuffle {
            app.assistant_shuffles(shuffle)?;
        }
        if let Some(repeat) = repeat {
            app.repeat_to(repeat);
        }
        Ok(format!("Shuffle {}, repeat {}.", app.shuffle_said(), app.repeat_said()))
    })?
}

pub(crate) fn sleep_timer(arguments: &Value) -> Result<String, String> {
    let choice = match arguments["end_of"].as_str() {
        Some(asked) => Some(ENDS.into_iter().find(|(name, _)| *name == asked).ok_or("It can stop at the end of the song or the queue.")?.1),
        None => None,
    };
    let minutes = arguments["minutes"].as_u64();
    if choice.is_some() == minutes.is_some() {
        return Err("Give minutes or end_of. 0 minutes turns it off.".into());
    }
    ask(move |app| {
        // The timer stops this computer's own sound.
        if app.ui.get_connect_remote() != "" {
            return Err(format!("The music is on {}, and the sleep timer only stops what this computer plays.", app.playing_on()));
        }
        let set = match (choice, minutes) {
            (Some(choice), _) => {
                app.set_sleep(choice);
                true
            }
            (_, Some(0)) => {
                app.set_sleep(0);
                return Ok("The sleep timer is off.".to_string());
            }
            (_, minutes) => app.set_sleep_length(&minutes.unwrap_or_default().to_string()),
        };
        match set {
            true => Ok(format!("Sleep timer on: {}.", app.sleep.get().text(Instant::now()))),
            false => Err(format!("{}.", sleep::LENGTH_WRONG)),
        }
    })?
}

pub(crate) fn set_vocals(arguments: &Value) -> Result<String, String> {
    let percent = arguments["percent"].as_f64().ok_or("No percent given.")?.clamp(0.0, 100.0) as f32;
    ask(move |app| {
        app.show_singing();
        if !app.ui.get_has_track() {
            return Err("Nothing is playing.".to_string());
        }
        if !app.ui.get_singing_available() {
            return Err("The vocals can't be turned down where this plays.".into());
        }
        app.turn_singing(percent / 100.0);
        app.show_singing();
        Ok(())
    })??;
    let asked = Instant::now();
    while percent < 100.0 && asked.elapsed() < VOCALS_WAIT {
        let (trouble, badge) = ask(|app| {
            app.show_singing();
            (app.ui.get_singing_trouble(), app.ui.get_singing_badge())
        })?;
        if !trouble.is_empty() {
            return Err(trouble.into());
        }
        if !badge.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Ok(format!("Vocals at {percent:.0}%, for the songs after this one too."))
}

/// What `now_playing` says of them.
pub(crate) fn said(app: &App) -> Value {
    json!({
        "shuffle": app.shuffle_said(),
        "repeat": app.repeat_said(),
        "sleep_timer": Some(app.ui.get_sleep_text()).filter(|text| !text.is_empty()).map(String::from),
        "vocals_percent": app.ui.get_singing_available().then(|| (app.ui.get_singing() * 100.0).round()),
    })
}

impl App {
    pub(crate) fn shuffle_said(&self) -> &'static str {
        let on = self.ui.get_shuffle();
        SHUFFLES[if !on { 0 } else if self.ui.get_smart_shuffle() { 2 } else { 1 }]
    }

    pub(crate) fn repeat_said(&self) -> &'static str {
        REPEATS.into_iter().find(|(_, mode)| mode.number() == self.ui.get_repeat()).map_or("off", |(name, _)| name)
    }

    fn assistant_shuffles(self: &Rc<Self>, asked: &str) -> Result<(), String> {
        let (on, smart) = (asked != "off", asked == "smart");
        if self.ui.get_connect_remote() != "" {
            if smart {
                return Err(format!("Smart shuffle can't be turned on from here while {} plays.", self.playing_on()));
            }
            if self.ui.get_shuffle() != on {
                self.toggle_shuffle();
            }
            return Ok(());
        }
        self.shuffle_to(on, smart);
        Ok(())
    }

    /// Presses the shuffle button, which goes off, shuffle, smart shuffle,
    /// off, until it says this.
    pub(crate) fn shuffle_to(self: &Rc<Self>, on: bool, smart: bool) {
        for _ in 0..2 {
            let now = {
                let player = self.player.borrow();
                (player.queue.shuffle(), player.queue.smart())
            };
            if now == (on, smart) {
                return;
            }
            self.toggle_shuffle();
        }
    }
}
