//! The cast button: the Cast devices on the network in a menu above the
//! player, and the cast to the one picked. `cast` has how the sound gets
//! there.
//!
//! While casting, the volume slider shows and sets the device's volume.
//! This computer's volume is kept and put back when the cast ends.

use crate::{cast, on_ui, App, CastDevice};
use tonearm_core::item_line::credit;
use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::sync::mpsc::Sender;

/// What the device shows as playing until it hears of a song. Google's
/// Default Media Receiver can't be told when the song changes, so with it
/// this stays: the app and the computer.
const TITLE: &str = "Tonearm";

#[derive(Default)]
pub struct Casting {
    finder: Option<cast::Finder>,
    /// The devices in the menu, in its order.
    devices: Vec<cast::Device>,
    session: Option<cast::Session>,
    /// Whether the device has started playing yet.
    connecting: bool,
    /// This computer's volume, while the slider shows the device's.
    local_volume: Option<f32>,
    /// Counts casts, so word from one that has ended is ignored.
    generation: u64,
    /// The lyrics the device has, as `lyrics_key` names them.
    lyrics_sent: Option<String>,
    /// The queue the device has, to send only changes.
    queue_sent: Option<Vec<cast::QueueSong>>,
    /// The Party the device has: its name, code and members. Some(None)
    /// is "no Party" sent.
    party_sent: Option<Option<PartyKey>>,
    /// Hears whether the cast under way plays, or why it doesn't.
    told: Option<Sender<Result<(), String>>>,
}

/// What of a Party the device shows, to tell when it changed.
type PartyKey = (String, String, Vec<cast::PartyMember>);

/// What this computer is called on the network, for the device to show.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|n| !n.is_empty())
        .map(|n| format!("Playing from {n}"))
        .unwrap_or_else(|| "Playing from this computer".into())
}

/// A song's cover as a link the device can fetch, or empty (a downloaded
/// song's cover is a file here, out of its reach).
fn cover_of(item: &crate::Item, size: u32) -> String {
    let cover = if item.thumb.starts_with("//") {
        format!("https:{}", item.thumb)
    } else {
        crate::images::sized(&item.thumb, size)
    };
    if cover.starts_with("http") {
        cover
    } else {
        String::new()
    }
}

impl App {
    /// Starts looking for devices, so the menu has them when it opens.
    pub(crate) fn start_cast_search(self: &Rc<Self>) {
        let finder = cast::Finder::start(|| on_ui(|app| app.show_cast_devices()));
        self.casting.borrow_mut().finder = Some(finder);
        self.show_cast_devices();
    }

    pub(crate) fn show_cast_devices(&self) {
        let mut casting = self.casting.borrow_mut();
        let devices = casting.finder.as_ref().map(|f| f.devices()).unwrap_or_default();
        // The device cast to stays listed even if it stops answering the
        // search for a while.
        let mut devices = devices;
        if let Some(session) = &casting.session {
            if !devices.iter().any(|d| d.id == session.device.id) {
                devices.push(session.device.clone());
            }
        }
        let rows: Vec<CastDevice> = devices
            .iter()
            .map(|d| CastDevice {
                name: d.name.as_str().into(),
                model: d.model_name().into(),
                kind: if d.group {
                    2
                } else if d.screen {
                    1
                } else {
                    0
                },
            })
            .collect();
        casting.devices = devices;
        let active = casting.session.as_ref().and_then(|s| {
            casting.devices.iter().position(|d| d.id == s.device.id)
        });
        let connecting = casting.connecting;
        drop(casting);
        self.ui.set_cast_devices(ModelRc::new(VecModel::from(rows)));
        self.ui.set_cast_active(active.map_or(-1, |i| i as i32));
        self.ui.set_cast_connecting(connecting);
        self.show_party_tv();
    }

    /// The devices in the menu.
    pub(crate) fn found_cast_devices(&self) -> Vec<cast::Device> {
        self.casting.borrow().devices.clone()
    }

    /// Casts to the device with this id, as picking it in the menu does, and
    /// tells `told` once it plays or why it won't. False when it isn't there.
    pub(crate) fn cast_told(self: &Rc<Self>, id: &str, told: Sender<Result<(), String>>) -> bool {
        let Some(at) = self.casting.borrow().devices.iter().position(|d| d.id == id) else { return false };
        self.cast_picked(at as i32);
        let mut casting = self.casting.borrow_mut();
        if casting.connecting {
            casting.told = Some(told);
        } else {
            let _ = told.send(Ok(()));
        }
        true
    }

    /// A line of the cast menu: a device, or -1 for this computer.
    pub(crate) fn cast_picked(self: &Rc<Self>, index: i32) {
        let device = usize::try_from(index)
            .ok()
            .and_then(|i| self.casting.borrow().devices.get(i).cloned());
        let current = self.casting.borrow().session.as_ref().map(|s| s.device.id.clone());
        if current.is_some() && current == device.as_ref().map(|d| d.id.clone()) {
            return;
        }
        // From one device straight to another, without a moment here.
        self.end_cast(None, false, device.is_none());
        let Some(device) = device else {
            return;
        };
        let pipe = cast::Pipe::new();
        let generation = {
            let mut casting = self.casting.borrow_mut();
            casting.generation += 1;
            casting.generation
        };
        let session = cast::Session::start(
            device.clone(),
            pipe.clone(),
            TITLE.into(),
            computer_name(),
            move |event| on_ui(move |app| app.cast_event(generation, event)),
        );
        // The song stops here at once and carries on from the same place
        // on the device once it plays.
        self.audio.route(Some(pipe));
        session.show(self.cast_parts());
        {
            let mut casting = self.casting.borrow_mut();
            casting.session = Some(session);
            casting.queue_sent = None;
            casting.party_sent = None;
            casting.connecting = true;
            casting.local_volume = Some(self.ui.get_volume());
        }
        self.ui.set_cast_name(device.name.as_str().into());
        self.show_cast_devices();
    }

    fn cast_event(self: &Rc<Self>, generation: u64, event: cast::Event) {
        if self.casting.borrow().generation != generation {
            return;
        }
        match event {
            cast::Event::Playing => {
                {
                    let mut guard = self.casting.borrow_mut();
                    let casting = &mut *guard;
                    casting.connecting = false;
                    if let Some(told) = casting.told.take() {
                        let _ = told.send(Ok(()));
                    }
                    // Lyrics sent while the device was starting may be lost.
                    casting.lyrics_sent = None;
                    casting.queue_sent = None;
                    casting.party_sent = None;
                    // The queue and Party go now too, so a cast started while
                    // paused shows them without waiting for the playhead.
                    if let Some(session) = casting.session.as_ref().filter(|s| s.shows_songs()) {
                        self.cast_queue(session, &mut casting.queue_sent);
                        self.cast_party(session, &mut casting.party_sent);
                    }
                }
                self.show_cast_devices();
            }
            // The slider follows the device. Setting it here sends nothing
            // back.
            cast::Event::Volume(level) => self.ui.set_volume(level.clamp(0.0, 1.0)),
            cast::Event::Paused(true) => self.audio.pause(),
            cast::Event::Paused(false) => self.audio.play(),
            cast::Event::Next => self.change_by("Cast speaker").next(),
            cast::Event::Previous => self.change_by("Cast speaker").previous(),
            cast::Event::Ended(reason) => {
                let name = self.ui.get_cast_name().to_string();
                let message = reason.unwrap_or_else(|| format!("{name} stopped playing"));
                self.end_cast(Some(message), true, true);
            }
        }
    }

    /// Stops casting, if casting, and with `here`, plays on this computer
    /// again. A cast that ended on its own pauses first, so the music
    /// doesn't jump to this computer's speakers.
    fn end_cast(self: &Rc<Self>, message: Option<String>, pause: bool, here: bool) {
        let (session, volume) = {
            let mut casting = self.casting.borrow_mut();
            casting.generation += 1;
            casting.connecting = false;
            if let Some(told) = casting.told.take() {
                let _ = told.send(Err(message.clone().unwrap_or_else(|| "Another device was picked".into())));
            }
            (casting.session.take(), casting.local_volume.take())
        };
        let Some(session) = session else {
            return;
        };
        drop(session);
        if pause {
            self.audio.pause();
        }
        if here {
            self.audio.route(None);
        }
        if let Some(volume) = volume {
            self.ui.set_volume(volume);
        }
        self.ui.set_cast_name(SharedString::new());
        self.show_cast_devices();
        if let Some(message) = message {
            self.toast(message);
        }
    }

    /// Whether a Cast device plays the music.
    pub(crate) fn is_casting(&self) -> bool {
        self.casting.borrow().session.is_some()
    }

    /// Sends the slider's level to the device while casting. Returns
    /// whether it did, so this computer's volume is left alone.
    pub(crate) fn cast_volume(&self, level: f32) -> bool {
        match &self.casting.borrow().session {
            Some(session) => {
                session.volume(level);
                true
            }
            None => false,
        }
    }

    /// Tells the device the song playing and how far in, for Tonearm's own
    /// receiver to show. `seconds` is where the playhead shows, which
    /// follows what the device plays.
    pub(crate) fn cast_now_playing(&self, seconds: f32, duration: f32, playing: bool) {
        let mut casting = self.casting.borrow_mut();
        let casting = &mut *casting;
        let Some(session) = casting.session.as_ref().filter(|s| s.shows_songs()) else {
            return;
        };
        self.cast_queue(session, &mut casting.queue_sent);
        self.cast_party(session, &mut casting.party_sent);
        let player = self.player.borrow();
        let Some(item) = player.queue.current() else {
            return;
        };
        let artist = credit(item);
        let cover = cover_of(item, 720);
        let id = item.video_id.clone().unwrap_or_else(|| item.title.clone());
        // The song's synced lyrics, once they're found.
        let lyrics = self.lyrics.borrow();
        if let Some(found) = lyrics.found.as_ref().filter(|f| f.synced && lyrics.generation == player.generation) {
            let key = cast::lyrics_key(&id, found);
            if casting.lyrics_sent.as_deref() != Some(key.as_str()) {
                let lines: Vec<cast::LyricLine> = found
                    .lines
                    .iter()
                    .map(|l| cast::LyricLine {
                        start: l.start,
                        end: l.end,
                        text: l.text.clone(),
                        background: l.background_text.clone(),
                        translation: l.translation.clone(),
                        syllables: l.syllables.clone(),
                        background_syllables: l.background.clone(),
                        align: l.align,
                    })
                    .collect();
                session.lyrics(&id, &lines);
                casting.lyrics_sent = Some(key);
            }
        }
        drop(lyrics);
        session.now_playing(cast::NowPlaying {
            id,
            title: item.title.clone(),
            artist,
            album: item.album.as_ref().map(|(name, _)| name.clone()).unwrap_or_default(),
            // A downloaded song's cover is a file here, out of the device's reach.
            cover,
            duration,
            position: seconds,
            paused: !playing,
        });
    }

    /// Which parts of the device's screen show. One place decides, for the
    /// settings and the Party menu to slot into.
    fn cast_parts(&self) -> cast::ScreenParts {
        let settings = cast::ScreenParts {
            lyrics: self.ui.get_cast_lyrics() == 1,
            cover: self.ui.get_cast_cover() == 1,
            titles: self.ui.get_cast_titles() == 1,
            queue: self.ui.get_cast_queue() == 1,
            ..cast::ScreenParts::default()
        };
        cast::ScreenParts::decide(settings, self.party_tv())
    }

    /// Whether the cast is to Tonearm's own receiver, which shows these.
    pub(crate) fn cast_shows_songs(&self) -> bool {
        self.casting.borrow().session.as_ref().is_some_and(|s| s.shows_songs())
    }

    /// A switch in Settings changed (or a sync changed it): the TV follows
    /// at once.
    pub(crate) fn cast_parts_changed(&self) {
        let parts = self.cast_parts();
        if let Some(session) = &self.casting.borrow().session {
            session.show(parts);
        }
    }

    /// Shows the saved cast screen switches in Settings.
    pub(crate) fn show_cast_parts(&self) {
        use tonearm_core::settings::cast_part;
        let on = |key| i32::from(cast_part(key));
        self.ui.set_cast_lyrics(on("cast-lyrics"));
        self.ui.set_cast_cover(on("cast-cover"));
        self.ui.set_cast_titles(on("cast-titles"));
        self.ui.set_cast_queue(on("cast-queue"));
    }

    /// One of the four switches, by its place in `settings::CAST_KEYS`.
    pub(crate) fn set_cast_part(&self, part: i32, choice: i32) {
        let Some(&key) = usize::try_from(part).ok().and_then(|i| tonearm_core::settings::CAST_KEYS.get(i)) else {
            return;
        };
        let on = choice == 1;
        self.disk.run(move || tonearm_core::settings::set_cast_part(key, on));
        self.cast_parts_changed();
        self.sync_settings_soon();
    }

    /// The next songs, sent when they differ from what the device has.
    fn cast_queue(&self, session: &cast::Session, sent: &mut Option<Vec<cast::QueueSong>>) {
        let songs: Vec<cast::QueueSong> = {
            let player = self.player.borrow();
            player
                .queue
                .items()
                .iter()
                .enumerate()
                .skip(player.queue.index() + 1)
                .take(10)
                .map(|(at, item)| {
                    let by = self.party_adder_name(&player.queue, at);
                    cast::QueueSong {
                        id: item.video_id.clone().unwrap_or_else(|| item.title.clone()),
                        title: item.title.clone(),
                        artist: credit(item),
                        cover: cover_of(item, 160),
                        added_by: by,
                        added_by_avatar: None,
                    }
                })
                .collect()
        };
        if sent.as_ref() != Some(&songs) {
            session.queue(&songs);
            *sent = Some(songs);
        }
    }

    /// The Party this computer hosts, or none, sent when it changes.
    fn cast_party(&self, session: &cast::Session, sent: &mut Option<Option<PartyKey>>) {
        let key = self.party_for_cast();
        if sent.as_ref() != Some(&key) {
            match &key {
                Some((name, code, members)) => session.party(Some(&cast::PartyScreen::new(name, code, members.clone()))),
                None => session.party(None),
            }
            *sent = Some(key);
        }
    }

    /// This computer's volume, also while the slider shows the device's.
    pub(crate) fn local_volume(&self) -> f32 {
        self.casting.borrow().local_volume.unwrap_or_else(|| self.ui.get_volume())
    }

    /// Ends a cast as Tonearm quits, telling the device first.
    pub(crate) fn finish_cast(&self) {
        let session = self.casting.borrow_mut().session.take();
        if let Some(session) = session {
            session.finish();
        }
    }
}
