//! The Party on the desktop (docs/party.md): the header at the top of the
//! Queue panel, the live connection to the Party's room, and, as host,
//! carrying out what guests ask for with the same functions the app's own
//! buttons call. A guest's Play next and Add to queue go to the Party.
//!
//! A guest's player is a remote for the host: the host's songs stand in for
//! the queue (the guest's own is put aside, with its place, and comes back
//! on leaving), the clock runs from the host's state, and play, pause, skip,
//! seek, picks and drags go to the host.
//!
//! A guest can also listen on this computer: the engine then plays the
//! host's song itself, kept in step with the host's clock (`party_follow`),
//! under a generation of its own so the queue's end-of-song, crossfade and
//! history code never sees it. The host's speaker plays on as well.

mod swap;

use crate::{on_ui, App};
use serde_json::{json, Value};
use slint::{Image, Model, ModelRc, Timer, TimerMode, VecModel};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tonearm_core::audio;
use tonearm_core::connect_link::PartySetting;
use tonearm_core::innertube::model::Item;
use tonearm_core::offline;
use tonearm_core::party::{self, Adder, Clock, Event, Live, Member, Pacer, Reach, Ticket};
use tonearm_core::party_karaoke::Karaoke;
use tonearm_core::party_list::{self, Asked, Pick, Played};
use tonearm_core::party_mode::Mode;
use tonearm_core::party_people::{self, People};
use tonearm_core::party_swap::{self, Sent, Swap};
use tonearm_core::party_sync::Governor;
use tonearm_core::party_turns::Turns;
use tonearm_core::party_votes::{self, Vote, Votes};
use tonearm_core::queue::{Queue, Repeat};

impl Here {
    /// Whether a guest may play a song at once or reorder the queue.
    fn may_reorder(&self) -> bool {
        self.others_control && self.mode.guests_reorder()
    }

    /// Whether a song a guest picks to play starts at once.
    fn picks_now(&self) -> bool {
        self.may_reorder() && !self.mode.host_waits()
    }

    /// Who in the Party added a song.
    fn adder(&self, item: &Item) -> Option<&Adder> {
        self.adders.get(item.video_id.as_ref()?)
    }

    fn set_members(&mut self, mut members: Vec<Member>) {
        self.people.follow(&mut members, self.adders.values());
        self.removing.retain(|(id, _)| members.iter().any(|m| m.id == *id));
        self.members = members;
    }

    /// Who queued a song, for the mode's turns: a guest, or None for the host.
    fn owner(&self, item: &Item) -> Option<String> {
        party::owner(&self.members, self.adder(item))
    }

    pub(crate) fn ticket(&self) -> &Ticket {
        &self.ticket
    }
}

/// This computer's own queue, put aside while another device's songs show
/// (a Party's host's, or the device Tonearm Connect controls).
pub(crate) struct Own {
    /// The whole queue as it was: songs, place, shuffle's old order and
    /// the songs queued by hand.
    pub(crate) queue: tonearm_core::queue::Queue<Item>,
    /// Where in its song, in seconds.
    pub(crate) position: f32,
    pub(crate) playing_from: crate::PlayingFrom,
}

impl Own {
    /// Songs matched late for the Spotify playlist `key` join the queue when
    /// it plays from there.
    pub(crate) fn add_matched(&mut self, key: &str, items: Vec<Item>) {
        if self.playing_from.key != key {
            return;
        }
        if self.queue.has_order() {
            self.queue.shuffle_in(items.into_iter().filter(|i| i.video_id.is_some()), crate::same_item, crate::random_below);
            return;
        }
        let known: HashSet<String> = self.queue.items().iter().filter_map(|i| i.video_id.clone()).collect();
        self.queue.extend(items.into_iter().filter(|i| i.video_id.as_ref().is_some_and(|id| !known.contains(id))));
    }
}

/// The Party this computer is in.
pub(crate) use swap::Picker;

pub(crate) struct Here {
    ticket: Ticket,
    live: Live,
    /// By the names `people` has them under.
    members: Vec<Member>,
    /// Members the host removed who are still listed, each one's Remove busy
    /// until they go.
    removing: Vec<(String, crate::working::Doing)>,
    people: People,
    /// When the host sends its state.
    pacer: Pacer,
    /// Who added each song put in by hand, by video id, for the avatars on
    /// the queue's rows. Never the radio's or autoplay's.
    /// A guest's come from the host's state.
    adders: HashMap<String, Adder>,
    asked: Option<Asked<Item>>,
    others_control: bool,
    /// "Pause for everyone": a guest's pause pauses the whole Party. The
    /// host's own switch; a guest has it from the host's state.
    shared_pause: bool,
    /// The host's pick; a guest has it from the host's state.
    mode: Mode,
    /// The turn order the host dragged the members into, the same way.
    turns: Turns,
    /// The votes while the mode is Voting: kept here by the device playing
    /// the Party, from its state on every other.
    votes: Votes,
    karaoke: Karaoke,
    /// A guest's: the host's last state and the clock run from it. A host's
    /// while another of the account's devices plays the Party.
    state: Value,
    clock: Option<Clock>,
    /// A guest's own queue while the host's shows. None until the host's
    /// first song comes.
    own: Option<Own>,
    /// A guest's swap the host hasn't answered yet.
    swapped: Option<Sent>,
    /// The host's picks for what the TV shows of the Party. Memory only: a
    /// new Party starts with all on.
    tv: tonearm_core::cast::TvToggles,
    /// A guest listens on this computer too, not only on the host's speaker.
    local: bool,
    /// Pause pressed on this computer's sound alone, as the host doesn't let
    /// guests change what's playing or turned "Pause for everyone" off.
    muted: bool,
    skips: party::Skips,
    /// The host's song as this computer's engine has it.
    loaded: Option<Loaded>,
    /// The song the host will mix into next, opened in this computer's
    /// engine ahead of the mix: its video id and the engine's token for it.
    next_up: Option<(String, u64)>,
    /// The song whose stream is being looked up, so it isn't asked for twice.
    opening: Option<String>,
    /// The engine generation the last of the host's songs was loaded under.
    generation: u64,
}

/// The host's song in this computer's engine, while a guest listens here.
struct Loaded {
    video_id: String,
    generation: u64,
    tried: Instant,
    /// Keeps this computer's place in step with the host's.
    governor: Governor,
    /// The song wouldn't open; it is tried again after a pause.
    failed: bool,
    /// When the gap to the host was last written to the log.
    logged: Instant,
    /// Came in on the host's mix, which starts (or started) then: the
    /// governor keeps out until it is over, and the host's state may name
    /// the song going out for a moment yet.
    mixed: Option<(tonearm_core::mix::Transition, Instant)>,
}

/// How often the gap to the host is written to the log while playing along.
const GAP_LOG_EVERY: Duration = Duration::from_secs(3);

/// How much later this computer's sound is heard than the engine's place:
/// the sound card's buffer. A Bluetooth output's own delay can't be told.
const OUT_MS: u64 = audio::OUTPUT_BUFFER.as_millis() as u64;

/// Engine generations for the host's songs start here, far from the
/// player's own count, so the two are never taken for each other.
const LOCAL_GENERATION: u64 = 1 << 62;
/// How long a song that wouldn't open waits before the next try.
const RETRY: Duration = Duration::from_secs(5);
/// How soon a copy that ran out or stopped early is opened again.
const REOPEN: Duration = Duration::from_secs(2);
/// A seek takes a moment to land, in which the host plays on: aim a little past.
const SEEK_LEAD_MS: u64 = 150;

fn colour(rgb: u32) -> slint::Color {
    slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn qr_image(code: &str) -> Option<Image> {
    const QUIET: usize = 2;
    const SCALE: usize = 6;
    let qr = party::qr(code)?;
    let side = (qr.size + QUIET * 2) * SCALE;
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side as u32, side as u32);
    let pixels = buffer.make_mut_slice();
    pixels.fill(slint::Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 });
    for y in 0..qr.size {
        for x in 0..qr.size {
            if qr.dark[y * qr.size + x] {
                for py in 0..SCALE {
                    let row = ((y + QUIET) * SCALE + py) * side + (x + QUIET) * SCALE;
                    pixels[row..row + SCALE].fill(slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: 255 });
                }
            }
        }
    }
    Some(Image::from_rgba8(buffer))
}

/// Puts text on the clipboard with Windows' own clip.exe, or a Mac's
/// pbcopy.
pub(crate) fn copy_text(text: &str) -> bool {
    use std::io::Write;
    #[cfg(windows)]
    let child = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("clip")
            .stdin(std::process::Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    };
    #[cfg(not(windows))]
    let child = std::process::Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let wrote = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok() && wrote
}

impl App {
    /// How this computer shows in a Party: your first name, else the Windows
    /// user's.
    fn party_display_name(&self) -> String {
        let name = self.ui.get_you_name().split_whitespace().next().map(str::to_string).unwrap_or_default();
        if !name.is_empty() {
            return name;
        }
        // Windows user names are often all lower case: "eli" shows as "Eli".
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "Someone".into());
        let mut letters = user.chars();
        match letters.next() {
            Some(first) => first.to_uppercase().chain(letters).collect(),
            None => "Someone".into(),
        }
    }

    pub(crate) fn party_start(self: &Rc<Self>) {
        if self.party.borrow().is_some() || self.working("party-look") {
            return;
        }
        let Some(doing) = self.begin("party-start") else { return };
        self.ui.set_party_note("".into());
        let name = self.party_display_name();
        std::thread::spawn(move || {
            let result = party::start(&name);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(ticket) => app.party_enter(ticket, false),
                    Err(e) => app.ui.set_party_note(crate::plain(&e).into()),
                }
            });
        });
    }

    /// Joins from the panel, which shows what goes wrong.
    pub(crate) fn party_join(self: &Rc<Self>, text: String) {
        self.party_join_or(text, |app, why| app.ui.set_party_note(why.into()));
    }

    /// Joins from a link, with no panel open to show what goes wrong.
    pub(crate) fn party_join_link(self: &Rc<Self>, text: String) {
        self.party_join_or(text, |app, why| app.toast(why));
    }

    fn party_join_or(self: &Rc<Self>, text: String, failed: fn(&Rc<Self>, String)) {
        let here = self.party.borrow().as_ref().map(|h| (h.ticket.code.clone(), h.ticket.name.clone()));
        if let Some((code, name)) = here {
            return self.toast(if party::code_from(&text) == party::code_from(&code) {
                format!("You're already in {name}")
            } else {
                "Leave the Party you're in first".to_string()
            });
        }
        let Some(code) = party::code_from(&text) else {
            return failed(self, "That isn't a Party code or link".into());
        };
        // Looked at first, not joined: the card asks where to listen.
        let Some(doing) = self.begin("party-look") else { return };
        self.ui.set_party_note("".into());
        std::thread::spawn(move || {
            let result = party::summary(&code);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(summary) => app.party_ask(summary),
                    Err(e) => failed(app, crate::plain(&e)),
                }
            });
        });
    }

    /// Shows the join card for a Party: the host first among the avatars,
    /// then plain circles, as the others' names aren't known before joining.
    fn party_ask(self: &Rc<Self>, summary: party::Summary) {
        let faces: Vec<crate::PartyMember> = (0..summary.members.clamp(1, 4) as usize)
            .map(|i| {
                let host = i == 0 && !summary.host.is_empty();
                crate::PartyMember {
                    letter: if host {
                        summary.host.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into()
                    } else {
                        "".into()
                    },
                    color: if host { colour(party_people::name_colour(&summary.host)) } else { slint::Color::from_rgb_u8(0x3A, 0x3A, 0x42) },
                    ..Default::default()
                }
            })
            .collect();
        self.ui.set_party_ask_faces(ModelRc::new(VecModel::from(faces)));
        self.ui.set_party_ask_host(summary.host.into());
        self.ui.set_party_ask_code(summary.code.into());
        self.ui.set_party_ask_error("".into());
        // The host's speaker is the default.
        self.ui.set_party_ask_here(false);
        self.ui.set_party_ask_open(true);
    }

    /// The card's Join: joins the Party it showed, then applies where to
    /// listen. A failure is said on the card, which stays up.
    pub(crate) fn party_ask_join(self: &Rc<Self>, here: bool) {
        if self.party.borrow().is_some() {
            self.ui.set_party_ask_open(false);
            return;
        }
        let code = self.ui.get_party_ask_code().to_string();
        let Some(doing) = self.begin("party-join-card") else { return };
        self.ui.set_party_ask_error("".into());
        let name = self.party_display_name();
        std::thread::spawn(move || {
            let result = party::join(&code, &name);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(ticket) => {
                        app.ui.set_party_ask_open(false);
                        app.party_enter(ticket, false);
                        app.party_listen(here);
                    }
                    Err(e) => app.ui.set_party_ask_error(crate::plain(&e).into()),
                }
            });
        });
    }

    /// Into a Party. `from_account` when another of the account's devices
    /// is in it already (see `party_from_account`); otherwise they follow.
    fn party_enter(self: &Rc<Self>, ticket: Ticket, from_account: bool) {
        if !from_account {
            self.connect_set_party(Some(&ticket));
        }
        let live = Live::connect(&ticket);
        self.ui.set_party_on(true);
        self.ui.set_party_joining(false);
        self.ui.set_party_host(ticket.host);
        self.ui.set_party_name(ticket.name.clone().into());
        self.ui.set_party_code(ticket.code.clone().into());
        self.ui.set_party_others(true);
        // The host sees the invite at once, as Spotify shows it; not when
        // the Party was started on another device.
        self.ui.set_party_invite_open(ticket.host && !from_account);
        self.ui.set_party_members_open(false);
        // Started here: the Party panel opens with the invite, as the
        // phone's sheet does (from Friend activity's card too).
        self.ui.set_party_settings_open(false);
        if ticket.host && !from_account {
            self.ui.invoke_open_panel(7);
        }
        if let Some(image) = qr_image(&ticket.code) {
            self.ui.set_party_qr(image);
        }
        let mode = party::first_mode(&ticket.code);
        *self.party.borrow_mut() = Some(Here {
            ticket,
            live,
            members: Vec::new(),
            removing: Vec::new(),
            people: People::default(),
            pacer: Pacer::default(),
            adders: HashMap::new(),
            asked: None,
            others_control: false,
            shared_pause: true,
            mode,
            turns: Turns::default(),
            votes: Votes::default(),
            karaoke: Karaoke::default(),
            state: Value::Null,
            clock: None,
            own: None,
            swapped: None,
            tv: Default::default(),
            local: false,
            muted: false,
            skips: Default::default(),
            loaded: None,
            next_up: None,
            opening: None,
            generation: LOCAL_GENERATION,
        });
        self.ui.set_party_listening(false);
        self.ui.set_party_shared_pause(true);
        let modes: Vec<slint::SharedString> = Mode::names().into_iter().map(Into::into).collect();
        self.ui.set_party_modes(ModelRc::new(VecModel::from(modes)));
        self.party_about_modes();
        self.ui.set_party_mode(mode.index() as i32);
        self.party_show_votes();
        self.show_party_tv();
        self.cast_parts_changed();
        // Friends can be invited now.
        self.friends_party_changed();
        let weak = Rc::downgrade(self);
        self.party_timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if let Some(app) = weak.upgrade() {
                app.party_tick();
            }
        });
    }

    /// The Party the account is in, from Tonearm Connect: another device
    /// started or joined it (or it was already when this one came online),
    /// so this computer goes in with the account's ticket; or the account
    /// left it, so this computer leaves too, without telling the Party.
    pub(crate) fn party_from_account(self: &Rc<Self>, ticket: Option<Ticket>) {
        let current = self.party.borrow().as_ref().map(|h| (h.ticket.code.clone(), h.ticket.host));
        match (ticket, current) {
            (Some(ticket), Some((code, _))) if ticket.code == code => {}
            (Some(ticket), current) => {
                if current.is_some() {
                    self.party_leave_here("");
                }
                let name = ticket.name.clone();
                self.party_enter(ticket, true);
                self.toast(format!("You're in {name}"));
            }
            (None, Some((_, host))) => self.party_leave_here(if host { "The Party ended" } else { "You left the Party" }),
            (None, None) => {}
        }
    }

    /// Back to no Party, with `note` as a toast when there is one. The
    /// account's other devices leave it too.
    fn party_leave(self: &Rc<Self>, note: &str) {
        self.connect_set_party(None);
        self.party_leave_here(note);
    }

    /// Signed out of the account, or removed from it: this computer no
    /// longer hosts the account's Party.
    pub(crate) fn party_signed_out(self: &Rc<Self>) {
        if self.party.borrow().as_ref().is_some_and(|h| h.ticket.host) {
            self.party_leave_here("You left the Party, as this computer is signed out");
        }
    }

    /// Back to no Party on this computer alone.
    fn party_leave_here(self: &Rc<Self>, note: &str) {
        self.party_timer.stop();
        let here = self.party.borrow_mut().take();
        if here.as_ref().is_some_and(|h| h.local) {
            self.party_silence();
        }
        let own = here.and_then(|h| h.own);
        self.ui.set_party_listening(false);
        self.ui.set_party_line("".into());
        self.ui.set_party_turn("".into());
        self.ui.set_party_room_name("".into());
        self.ui.set_party_room_rest("".into());
        self.ui.set_party_locked(false);
        self.party_show_reach(Reach::ALL);
        if let Some(own) = own {
            self.party_own_back(own);
        }
        self.ui.set_party_on(false);
        self.show_party_tv();
        self.cast_parts_changed();
        self.ui.set_party_members(ModelRc::default());
        on_ui(|app| app.show_friends());
        self.ui.set_party_note("".into());
        self.ui.set_party_invite_open(false);
        self.ui.set_party_members_open(false);
        self.ui.set_party_settings_open(false);
        self.ui.set_party_end_open(false);
        self.ui.set_swap_open(false);
        // Out of the Party, its panel gives way to the queue.
        if self.ui.get_panel() == 7 {
            self.ui.invoke_open_panel(1);
        }
        self.party_show_votes();
        self.dj_for_party(false);
        // The adders' avatars go with the Party.
        self.sync_up_next();
        self.friends_party_changed();
        if !note.is_empty() {
            self.toast(note);
        }
    }

    /// The host ends the Party; a guest leaves it.
    pub(crate) fn party_end(self: &Rc<Self>) {
        let Some(mut here) = self.party.borrow_mut().take() else { return };
        // Put back for party_leave, which gives the guest their own queue.
        let own = here.own.take();
        if here.ticket.host {
            party::end_for_sure(here.ticket.clone());
            self.party_leave("The Party ended");
        } else {
            if here.local {
                self.party_silence();
            }
            if let Some(own) = own {
                self.party_own_back(own);
            }
            here.live.send(json!({ "type": "leave" }));
            // Give the message a moment to go before the connection closes.
            let live = here.live;
            Timer::single_shot(Duration::from_millis(800), move || drop(live));
            self.party_leave("You left the Party");
        }
    }

    pub(crate) fn party_copy_link(self: &Rc<Self>) {
        let Some(code) = self.party.borrow().as_ref().map(|h| h.ticket.code.clone()) else { return };
        if copy_text(&party::link(&code)) {
            self.toast_icon(crate::ToastIcon::Link, "Link copied");
        } else {
            self.toast_problem("Couldn't copy the link");
        }
    }

    pub(crate) fn party_set_others(self: &Rc<Self>, on: bool) {
        if let Some(here) = self.party.borrow().as_ref() {
            here.live.send(party::others_control(on));
        }
        self.ui.set_party_others(on);
    }

    /// The host's "Pause for everyone" switch. Sent with the host's state,
    /// so guests have it at once.
    pub(crate) fn party_set_shared_pause(self: &Rc<Self>, on: bool) {
        self.party_set(PartySetting::SharedPause(on));
    }

    /// The host's pick of the Party's mode.
    pub(crate) fn party_set_mode(self: &Rc<Self>, mode: Mode) {
        if let Some(why) = mode.unavailable() {
            let now = self.party.borrow().as_ref().map(|h| h.mode).unwrap_or_default();
            self.ui.set_party_mode(now.index() as i32);
            self.toast_problem(why);
            return;
        }
        self.party_set(PartySetting::Mode(mode));
    }

    /// The picker's words on the modes, once it is known which can be used.
    fn party_about_modes(&self) {
        self.api.run(|| {
            tonearm_core::dj::live::check_access();
            let abouts = Mode::abouts();
            on_ui(move |app| {
                let abouts: Vec<slint::SharedString> = abouts.into_iter().map(Into::into).collect();
                app.ui.set_party_mode_abouts(ModelRc::new(VecModel::from(abouts)));
            });
        });
    }

    /// The mode of the Party this computer's account hosts. Normal outside
    /// one.
    pub(crate) fn party_mode_here(&self) -> Mode {
        self.party.borrow().as_ref().filter(|h| h.ticket.host).map(|h| h.mode).unwrap_or_default()
    }

    /// Which guest queued a song.
    pub(crate) fn party_owner(&self, item: &Item) -> Option<String> {
        self.party.borrow().as_ref()?.owner(item)
    }

    /// Changes one of the host's settings, on the account's device that
    /// plays the Party.
    fn party_set(self: &Rc<Self>, setting: PartySetting) {
        let elsewhere = self.connect.borrow_mut().as_mut().is_some_and(|l| l.link.set_party_setting(&setting));
        if !elsewhere {
            self.party_setting(setting);
        }
    }

    /// Makes one of the host's settings so, as the device playing the Party.
    pub(crate) fn party_setting(self: &Rc<Self>, setting: PartySetting) {
        let picked = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
            here.pacer.reset();
            let picked = match setting {
                PartySetting::SharedPause(on) => {
                    here.shared_pause = on;
                    self.ui.set_party_shared_pause(on);
                    return;
                }
                PartySetting::Mode(mode) => {
                    here.karaoke.picked(here.mode, mode);
                    here.mode = mode;
                    here.votes = Votes::default();
                    Some(mode)
                }
                PartySetting::Turns(turns) => {
                    here.turns = turns;
                    None
                }
            };
            // The queue set aside for a preview, not its pair.
            let here = &*here;
            let arrange = |queue: &mut Queue<Item>| here.turns.arrange(here.mode, &here.members, queue, |item| here.owner(item));
            if self.change_held(arrange).is_none() {
                arrange(&mut self.player.borrow_mut().queue);
            }
            picked
        };
        if let Some(mode) = picked {
            self.ui.set_party_mode(mode.index() as i32);
            self.party_show_votes();
            self.dj_for_party(true);
        }
        self.party_show_members();
        self.rebuild_queue_model();
        self.prefetch_next();
    }

    /// The host drags a member to the place `to` in the list, which sets whose
    /// turn comes after whose. Shown at once, wherever the Party plays.
    pub(crate) fn party_move_member(self: &Rc<Self>, id: &str, to: usize) {
        let turns = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
            let Some(turns) = here.turns.dragged(here.mode, &here.members, id, to) else { return };
            here.turns = turns.clone();
            turns
        };
        self.party_show_members();
        self.party_set(PartySetting::Turns(turns));
    }

    /// Adds a song to the queue by hand, where the Party's mode has it, for
    /// the guest `by` or this device's own user, `batch` as one of a whole
    /// list. Why not, when it can't.
    pub(crate) fn queue_by_hand(&self, item: Item, by: Option<&Adder>, batch: bool) -> Result<(), &'static str> {
        let id = item.video_id.clone();
        {
            let party = self.party.borrow();
            let here = party.as_ref().filter(|h| h.ticket.host);
            let owner = |item: &Item| here.and_then(|h| h.owner(item));
            let who = by.map(|a| a.id.as_str());
            let place = match here {
                Some(h) => h.turns.place(h.mode, &h.members, who, batch, owner),
                None => Turns::default().place(Mode::Normal, &[], who, batch, owner),
            };
            // A guest's goes in the queue set aside for a preview, not its
            // pair, to be there when that queue comes back.
            if by.is_some() && self.held.borrow().is_some() {
                self.change_held(|queue| crate::add_by_hand(queue, item, place)).unwrap_or(Ok(()))?;
            } else {
                self.player.borrow_mut().queue_by_hand(item, place)?;
            }
        }
        if let Some(id) = id {
            self.party_added(id, by);
        }
        Ok(())
    }

    /// Notes who put a song in the host's queue: the guest `by`, or the host.
    pub(crate) fn party_added(&self, id: String, by: Option<&Adder>) {
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
        match by.cloned().or_else(|| party::host_adder(&here.members)) {
            Some(who) => here.adders.insert(id, who),
            None => here.adders.remove(&id),
        };
    }

    /// Someone's press of a song's vote button, or with `skip` of the one to
    /// skip it: the opposite of what they had.
    pub(crate) fn party_vote(self: &Rc<Self>, video_id: String, skip: bool) {
        let vote = {
            let party = self.party.borrow();
            let Some(here) = party.as_ref() else { return };
            let me = party_votes::voter(&here.ticket.member_id);
            let on = if skip { !here.votes.voted_skip(&me) } else { !here.votes.voted(&video_id, &me) };
            Vote { video_id, skip, on }
        };
        let elsewhere = self.connect.borrow_mut().as_mut().is_some_and(|l| l.link.party_vote(&vote));
        let counts = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut() else { return };
            if !here.ticket.host {
                here.live.send(vote.message());
            }
            let me = party_votes::voter(&here.ticket.member_id);
            here.votes.take(&me, &vote);
            here.ticket.host && !elsewhere
        };
        if counts {
            self.party_count_votes();
        }
        self.party_show_votes();
        self.sync_up_next();
    }

    /// The host's vote from another of the account's devices.
    pub(crate) fn party_own_vote(self: &Rc<Self>, vote: &Vote) {
        let me = self.party.borrow().as_ref().map(|h| party_votes::voter(&h.ticket.member_id));
        if let Some(me) = me {
            self.party_take_vote(&me, vote);
        }
    }

    /// As the device playing the Party: `who`'s press, counted and shown. The
    /// count alone redraws only what it moves, not a press that moves nothing.
    fn party_take_vote(self: &Rc<Self>, who: &str, vote: &Vote) {
        match self.party.borrow_mut().as_mut().filter(|h| h.ticket.host && h.mode.by_votes()) {
            Some(here) => here.votes.take(who, vote),
            None => return,
        }
        self.party_count_votes();
        self.party_show_votes();
        self.sync_up_next();
    }

    /// As the device playing the Party: someone (a guest's member id, or None
    /// for the host) adds a song waiting already, which is their vote for it
    /// in Voting. Whether it counted.
    pub(crate) fn party_vote_again(self: &Rc<Self>, video_id: &str, from: Option<&str>) -> bool {
        if !self.party_by_votes() {
            return false;
        }
        // A song only just added has its adder's own vote first.
        self.party_count_votes();
        let counted = self.party.borrow_mut().as_mut().is_some_and(|here| {
            let who = party_votes::voter(from.unwrap_or(&here.ticket.member_id));
            here.votes.again(&who, video_id)
        });
        if counted {
            self.party_count_votes();
            self.party_show_votes();
            self.sync_up_next();
        }
        counted
    }

    /// As the device playing the Party: the queue in the order of the votes,
    /// and the song skipped once enough want it.
    fn party_count_votes(self: &Rc<Self>) {
        // The votes are for the queue a preview has set aside, not its pair.
        if self.held.borrow().is_some() {
            return;
        }
        let (moved, changed, skipped) = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut().filter(|h| h.ticket.host && h.mode.by_votes() && !h.members.is_empty()) else { return };
            let mut votes = std::mem::take(&mut here.votes);
            let before = votes.clone();
            votes.members(&here.members);
            let queue = &mut self.player.borrow_mut().queue;
            let adder = |item: &Item| party_votes::voter_named(&here.members, here.adder(item));
            let moved = votes.arrange(queue, |item: &Item| item.video_id.as_deref(), adder);
            let skipped = votes.skip_passed().then(|| queue.current().map(|i| i.title.clone()).unwrap_or_default());
            let changed = votes != before;
            here.votes = votes;
            (moved, changed, skipped)
        };
        if moved {
            self.rebuild_queue_model();
            self.prefetch_next();
        } else if changed {
            self.sync_up_next();
        }
        if changed {
            self.party_show_votes();
        }
        if let Some(title) = skipped {
            self.toast(format!("The Party voted to skip {title}"));
            self.next();
        }
    }

    /// The button that votes to skip, and whether the votes order the queue.
    fn party_show_votes(&self) {
        let party = self.party.borrow();
        let here = party.as_ref().filter(|h| h.mode.by_votes());
        let voted = here.is_some_and(|h| h.votes.voted_skip(&party_votes::voter(&h.ticket.member_id)));
        self.ui.set_party_voting(here.is_some());
        self.ui.set_party_skip(here.map(|h| h.votes.skip_line()).unwrap_or_default().into());
        self.ui.set_party_skip_voted(voted);
    }

    /// Whether this computer plays a Party it hosts whose votes order the queue.
    pub(crate) fn party_by_votes(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| h.ticket.host && h.mode.by_votes()) && self.connect_holds_party()
    }

    /// A video in the queue plays as its song, or the other way: it still
    /// belongs to whoever added it, with its votes and its wait.
    pub(crate) fn party_swapped(&self, old: &str, new: &str) {
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut().filter(|h| h.ticket.host) else { return };
        if let Some(who) = here.adders.get(old).cloned() {
            here.adders.insert(new.to_string(), who);
        }
        // The queue set aside for a preview still has the old one.
        if self.held.borrow().is_none() {
            here.votes.swapped(old, new);
            self.dj_swapped(old, new);
        }
    }

    /// Goes by the state just made here, or a guest's from the host, for
    /// Karaoke: vocals, whose turn it is and the big lyrics.
    fn party_sing(self: &Rc<Self>, made_here: Option<&Value>) {
        // A mix's preview is to be heard as it is.
        let previewing = self.held.borrow().is_some();
        let beat = {
            let mut party = self.party.borrow_mut();
            let Some(Here { karaoke, state, members, ticket, local, .. }) = party.as_mut() else { return };
            let plays = made_here.is_some() && !previewing || *local;
            let beat = karaoke.beat(made_here.unwrap_or(state), members, &ticket.member_id, plays);
            if beat.changed {
                self.ui.set_party_turn(karaoke.line().into());
                let [name, between, next] = karaoke.room_parts();
                self.ui.set_party_room_name(name.into());
                self.ui.set_party_room_rest((between + &next).into());
            }
            beat
        };
        if let Some(say) = beat.say {
            self.toast(say);
        }
        if beat.open_lyrics && !self.ui.get_video_full() {
            self.ui.invoke_open_big_lyrics();
            self.load_lyrics();
        }
    }

    /// The host's picks for the TV, while this computer hosts. None for a
    /// guest or no Party.
    pub(crate) fn party_tv(&self) -> Option<tonearm_core::cast::TvToggles> {
        self.party.borrow().as_ref().filter(|h| h.ticket.host).map(|h| h.tv)
    }

    /// Shows the "On the TV" toggles in the Party menu: to the host, while
    /// casting to Tonearm's own receiver.
    pub(crate) fn show_party_tv(&self) {
        let tv = self.party_tv();
        let casting = self.cast_shows_songs();
        self.ui.set_party_tv(tv.is_some() && casting);
        let tv = tv.unwrap_or_default();
        self.ui.set_party_tv_qr(tv.qr);
        self.ui.set_party_tv_members(tv.members);
        self.ui.set_party_tv_queue(tv.queue);
    }

    /// One of the three: 0 the join QR code, 1 members, 2 up next.
    pub(crate) fn party_set_tv(&self, part: i32) {
        if let Some(here) = self.party.borrow_mut().as_mut().filter(|h| h.ticket.host) {
            match part {
                0 => here.tv.qr = !here.tv.qr,
                1 => here.tv.members = !here.tv.members,
                2 => here.tv.queue = !here.tv.queue,
                _ => {}
            }
        }
        self.show_party_tv();
        self.cast_parts_changed();
    }

    /// The host removes someone, and is asked about the songs they queued.
    pub(crate) fn party_remove(self: &Rc<Self>, id: String) {
        let Some(doing) = self.begin(format!("party-remove/{id}")) else { return };
        // Not reached, Remove can be pressed again.
        let (weak, gone) = (Rc::downgrade(self), id.clone());
        Timer::single_shot(Duration::from_secs(8), move || {
            let Some(app) = weak.upgrade() else { return };
            if let Some(party) = app.party.borrow_mut().as_mut() {
                party.removing.retain(|(id, _)| *id != gone);
            };
        });
        let here = self.party_hosts_here();
        let (question, options) = {
            let mut party = self.party.borrow_mut();
            let Some(party) = party.as_mut() else { return };
            party.removing.push((id.clone(), doing));
            party.live.send(json!({ "type": "remove", "member": id }));
            let Some(who) = party.members.iter().find(|m| m.id == id).map(Member::adder) else {
                return;
            };
            let count = if here {
                self.player.borrow().queue.queued_items().iter().filter(|i| party.adder(i).is_some_and(|a| a.same(&who))).count()
            } else {
                party::queued_by(&party.state, &who)
            };
            if count == 0 {
                return;
            }
            let asks = party_list::songs_choices(&who.name, count);
            party.asked = Some(Asked::Songs(who));
            asks
        };
        self.party_question(&question, options);
    }

    /// Whether this guest queued the song at `at` themselves, so may take it
    /// out again.
    pub(crate) fn party_own_song(&self, at: usize) -> bool {
        let (party, player) = (self.party.borrow(), self.player.borrow());
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.own.is_some()) else { return false };
        (player.queue.index() + 1..player.queue.queued_end()).contains(&at)
            && party::is_by(&here.members, &here.ticket.member_id, player.queue.items().get(at).and_then(|i| here.adder(i)))
    }

    /// A guest takes out a song of their own: the host does it.
    pub(crate) fn party_take_out(&self, at: usize, item: &Item) {
        if !self.party_own_song(at) {
            return;
        }
        if let Some(here) = self.party.borrow().as_ref() {
            here.live.send(json!({ "type": "take_out", "item": party::song_json(item) }));
        }
    }

    /// Whether this computer is a guest in someone else's Party, whose
    /// queue is the host's.
    pub(crate) fn party_guest(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| !h.ticket.host)
    }

    /// Whether the Party's music comes from the host's speaker alone, for a
    /// guest not listening here.
    pub(crate) fn party_heard_elsewhere(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| !h.ticket.host && !h.local)
    }

    /// A guest's Play next or Add to queue: to the Party instead of this
    /// computer's queue. False when not a guest in a Party.
    pub(crate) fn party_guest_add(self: &Rc<Self>, item: &Item, next: bool) -> bool {
        let party = self.party.borrow();
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host) else { return false };
        let name = here.ticket.name.clone();
        let (voting, next) = (here.mode.by_votes(), next && here.may_reorder());
        let waiting = {
            let queue = &self.player.borrow().queue;
            let shown = here.own.is_some();
            let place = queue.items().iter().position(|i| crate::same_item(i, item)).filter(|_| shown && !next);
            party_list::waiting_already(place, queue.queued())
        };
        if waiting.is_none() {
            if party::host_away(&here.members) {
                drop(party);
                self.toast(party::HOST_AWAY);
                return true;
            }
            here.live.send(json!({ "type": "add", "item": party::song_json(item), "next": next }));
        }
        let voted = here.votes.voted(item.video_id.as_deref().unwrap_or_default(), &party_votes::voter(&here.ticket.member_id));
        drop(party);
        match waiting {
            // Wanting it too is a vote for it.
            Some(_) if voting && !voted => {
                self.party_vote(item.video_id.clone().unwrap_or_default(), false);
                self.toast(party_list::voted_for(&item.title));
            }
            Some(told) => self.toast(told),
            None => self.toast_icon(crate::ToastIcon::Queue, format!("Added {} to {name}", item.title)),
        }
        true
    }

    /// Whether this computer hosts a Party and plays it.
    pub(crate) fn party_hosts_here(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| h.ticket.host) && self.connect_holds_party()
    }

    /// As host, the place to play the queued song at `at` from, with nobody's
    /// songs skipped on the way to it.
    pub(crate) fn party_bring(self: &Rc<Self>, at: usize) -> usize {
        if !self.party_hosts_here() {
            return at;
        }
        let to = self.player.borrow_mut().queue.bring(at);
        if to != at {
            self.rebuild_queue_model();
        }
        to
    }

    /// The host's new list is in the queue: its first song is the host's, and
    /// the others in it nobody's, whoever added them before.
    pub(crate) fn party_list_started(&self) {
        let player = self.player.borrow();
        if let Some(here) = self.party.borrow_mut().as_mut() {
            party::keep_adders(&mut here.adders, &player.queue, |i: &Item| i.video_id.as_deref());
        }
        if let Some(id) = player.queue.current().and_then(|i| i.video_id.clone()) {
            self.party_added(id, None);
        }
    }

    /// What playing a list of `count` songs from `first` will come to, asked
    /// just before it is done.
    pub(crate) fn party_played(&self, first: &Item, count: usize) -> Played {
        let waiting = || self.party_waiting(first.video_id.as_deref().unwrap_or_default());
        let guest = self.party.borrow().as_ref().filter(|h| !h.ticket.host).map(|h| h.own.is_some());
        match guest {
            Some(_) if count > 1 => Played::Asked,
            // Until the host's songs show, the queue here is the guest's own.
            Some(shown) if shown && waiting() => Played::Waiting { rest: false },
            Some(_) => Played::Queued { rest: false },
            None if !self.party_host_waits() => Played::Now,
            None => {
                // Party DJ picks what comes after the queued songs itself.
                let rest = self.party_mode_here() != Mode::Dj;
                if waiting() { Played::Waiting { rest } } else { Played::Queued { rest } }
            }
        }
    }

    /// The song the host picks joins the queue as theirs, and the rest of its
    /// list plays once nobody's songs are waiting.
    pub(crate) fn party_host_pick(self: &Rc<Self>, items: Vec<Item>, index: usize, from: crate::PlayingFrom) {
        // Not into a preview's pair.
        self.end_preview();
        let Some(item) = items.get(index).cloned() else { return };
        let fills = items.len() > 1 && self.party_mode_here() != Mode::Dj;
        let told = party_list::fills_in(&item.title);
        self.add_to_queue(item);
        if fills {
            let index = items.iter().take(index).filter(|i| i.video_id.is_some()).count();
            let songs = items.into_iter().filter(|i| i.video_id.is_some()).collect();
            self.player.borrow_mut().queue.fill_behind(songs, index, crate::same_item);
            if let Some(here) = self.party.borrow_mut().as_mut() {
                party::keep_adders(&mut here.adders, &self.player.borrow().queue, |i: &Item| i.video_id.as_deref());
            }
            self.keep_playing_from(from);
            self.rebuild_queue_model();
            self.prefetch_next();
            self.toast(told);
        }
    }

    /// The host's Clear, which asks first when others' songs are waiting.
    pub(crate) fn party_clear(self: &Rc<Self>) {
        if !self.party_hosts_here() {
            return;
        }
        let others = {
            let (mut party, player) = (self.party.borrow_mut(), self.player.borrow());
            let Some(here) = party.as_mut() else { return };
            let others = player.queue.queued_items().iter().filter(|i| here.owner(i).is_some()).count();
            here.asked = (others > 0).then_some(Asked::Clear);
            others
        };
        if others == 0 {
            return self.party_clear_now(false);
        }
        self.party_question("Clear the queue?", party_list::clear_choices(others));
    }

    fn party_clear_now(self: &Rc<Self>, keep: bool) {
        {
            let party = self.party.borrow();
            let Some(here) = party.as_ref() else { return };
            self.player.borrow_mut().queue.clear(|item| keep && here.owner(item).is_some());
        }
        self.rebuild_queue_model();
        self.prefetch_next();
        self.toast(party_list::cleared(keep));
    }

    fn party_question(&self, title: &str, options: impl IntoIterator<Item = String>) {
        let options: Vec<slint::SharedString> = options.into_iter().map(Into::into).collect();
        self.ui.invoke_party_choose(title.into(), ModelRc::new(VecModel::from(options)));
    }

    /// Takes out the songs `who` queued.
    pub(crate) fn party_take_out_all(self: &Rc<Self>, who: &Adder) {
        loop {
            let found = {
                let (party, player) = (self.party.borrow(), self.player.borrow());
                let Some(here) = party.as_ref() else { return };
                let theirs = player.queue.find_queued(|i| here.adder(i).is_some_and(|a| a.same(who)));
                theirs.and_then(|at| Some((at, player.queue.items().get(at)?.clone())))
            };
            let Some((at, item)) = found else { return };
            let before = self.player.borrow().queue.items().len();
            self.remove_from_queue(at, &item);
            if self.player.borrow().queue.items().len() == before {
                return;
            }
        }
    }

    /// An answer to `party_question`.
    pub(crate) fn party_picked(self: &Rc<Self>, choice: usize) {
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut() else { return };
        let songs = match here.asked.take() {
            Some(Asked::List(songs)) => songs,
            Some(Asked::Clear) => {
                drop(party);
                return self.party_clear_now(choice == 0);
            }
            Some(Asked::Songs(who)) if choice == 1 => {
                drop(party);
                if !self.connect.borrow_mut().as_mut().is_some_and(|l| l.link.party_take_out(&who)) {
                    self.party_take_out_all(&who);
                }
                return;
            }
            _ => return,
        };
        let (Some(pick), Some(first)) = (Pick::all(here.picks_now()).get(choice), songs.first()) else { return };
        if party::host_away(&here.members) {
            drop(party);
            return self.toast(party::HOST_AWAY);
        }
        for message in pick.messages(songs.iter().map(party::song_json).collect()) {
            here.live.send(message);
        }
        let told = pick.told(&first.title, songs.len(), &here.ticket.name);
        drop(party);
        self.toast(told);
    }

    /// A guest's Play on a whole list, from `index`: asked how much of it.
    pub(crate) fn party_guest_list(self: &Rc<Self>, items: &[Item], index: usize) {
        let songs: Vec<Item> = items.iter().skip(index).filter(|i| i.video_id.is_some()).cloned().collect();
        let Some(first) = songs.first().cloned() else { return };
        if songs.len() == 1 {
            self.party_guest_add(&first, false);
            return;
        }
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut() else { return };
        let options: Vec<String> = Pick::all(here.picks_now()).iter().map(|p| p.label(&first.title, songs.len())).collect();
        let title = format!("Add to {}", here.ticket.name);
        here.asked = Some(Asked::List(songs));
        drop(party);
        self.party_question(&title, options);
    }

    /// Who in the Party added the song at `at` in the queue, as its row's
    /// avatar, an empty letter when nobody in it did, and its votes.
    pub(crate) fn party_adder(&self, queue: &Queue<Item>, at: usize) -> crate::PartyAdder {
        let party = self.party.borrow();
        // The list behind the queued songs is nobody's.
        let who = self.party_shown_adder(queue, at).filter(|_| at < queue.queued_end());
        let mut shown = match party.as_ref().zip(who) {
            Some((here, who)) => crate::PartyAdder {
                letter: who.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                color: colour(here.people.colour(&who.id, &who.name)),
                ..Default::default()
            },
            None => crate::PartyAdder::default(),
        };
        let song = queue.items().get(at).and_then(|i| i.video_id.as_deref()).filter(|_| at > queue.index());
        if let Some((here, id)) = party.as_ref().filter(|h| h.mode.by_votes()).zip(song) {
            shown.voting = true;
            shown.votes = here.votes.count(id) as i32;
            shown.voted = here.votes.voted(id, &party_votes::voter(&here.ticket.member_id));
        }
        let plays = self.connect_holds_party() && self.held.borrow().is_none();
        shown.swaps = party.as_ref().is_some_and(|h| h.mode.takes_turns() && h.swaps(queue, at, plays));
        shown
    }

    /// The name of who in the Party added the song at `at` in the queue.
    /// None when nobody did: the radio's and autoplay's are never marked.
    pub(crate) fn party_adder_name(&self, queue: &Queue<Item>, at: usize) -> Option<String> {
        self.party_shown_adder(queue, at).map(|a| a.name)
    }

    fn party_shown_adder(&self, queue: &Queue<Item>, at: usize) -> Option<Adder> {
        let party = self.party.borrow();
        let here = party.as_ref()?;
        let host = party::host_adder(&here.members).filter(|_| here.ticket.host && self.connect_holds_party());
        party::shown_adder(queue, at, here.adder(queue.items().get(at)?).cloned(), host.as_ref())
    }

    /// The Party this computer hosts, for a cast's screen: its name, code
    /// and who is in it, the host first. None for a guest or no Party: a
    /// guest never plays the audio, so never casts.
    pub(crate) fn party_for_cast(&self) -> Option<(String, String, Vec<tonearm_core::cast::PartyMember>)> {
        let party = self.party.borrow();
        let here = party.as_ref().filter(|h| h.ticket.host)?;
        let member = |m: &Member| tonearm_core::cast::PartyMember {
            name: m.name.clone(),
            avatar: None,
            host: m.host,
        };
        let mut members: Vec<_> = here.members.iter().filter(|m| m.host).map(member).collect();
        members.extend(here.members.iter().filter(|m| !m.host && m.online).map(member));
        Some((here.ticket.name.clone(), here.ticket.code.clone(), members))
    }

    /// Whether `friend` is in the Party this computer is in.
    pub(crate) fn party_has(&self, friend: &tonearm_core::friends::Friend, friends: &[tonearm_core::friends::Friend]) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| friend.is_beside(&h.ticket.code, &h.members, friends))
    }

    fn party_show_members(&self) {
        let party = self.party.borrow();
        let Some(here) = party.as_ref() else { return };
        let rows: Vec<crate::PartyMember> = here
            .turns
            .shown(here.mode, &here.members)
            .into_iter()
            .map(|m| crate::PartyMember {
                id: m.id.clone().into(),
                name: m.name.clone().into(),
                line: m.line().into(),
                letter: m.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                color: colour(here.people.colour(&m.id, &m.name)),
                host: m.host,
            })
            .collect();
        // Friend activity says who is in it.
        let before = self.ui.get_party_members();
        if !before.iter().map(|m| m.name).eq(rows.iter().map(|m| m.name.clone())) {
            on_ui(|app| app.show_friends());
        }
        self.ui.set_party_members(ModelRc::new(VecModel::from(rows)));
        self.ui.set_party_can_order(here.ticket.host && here.mode.takes_turns());
    }

    /// What the host sends: the song, playing or not, where in it, and the
    /// next few songs.
    fn party_state(&self) -> Value {
        // The mix this computer will play into the next song, for guests
        // listening along to play too.
        let duration = self.player.borrow().duration;
        let mix = self.crossfade_target().and_then(|(_, next_id)| {
            let (settings, plan) = self.mix_plan(&next_id, duration)?;
            party::HostMix::of(&next_id, &settings, &plan, duration as f64)
        });
        // Where it mixes, for a guest's seek bar shine, and the line under
        // it, as a Tonearm Connect remote is sent them.
        let mix_span_ms = {
            let position = self.audio.status.position_now_ms() as f32 / 1000.0;
            self.mixing()
                .is_mix()
                .then(|| self.mix_span(duration, position))
                .flatten()
                .map(|(from, to)| ((from * 1000.0) as u64, (to * 1000.0) as u64))
        };
        let line = {
            let id = self.player.borrow().queue.current().and_then(|i| i.video_id.clone());
            self.connect_status(id.as_deref(), tonearm_core::play_status::Viewer::Party)
        };
        let party = self.party.borrow();
        let player = self.player.borrow();
        let queue = &player.queue;
        let queued = |(at, item): (usize, &Item)| {
            party::with_adder(party::song_json(item), self.party_shown_adder(queue, at).as_ref())
        };
        let mut coming = queue.items().iter().enumerate().skip(queue.index());
        let song = coming.next().map(queued);
        let next = coming.take(party::STATE_NEXT).map(queued).collect();
        let status = &self.audio.status;
        let playing = status.state.load(Ordering::SeqCst) == audio::PLAYING;
        let ours = status.generation.load(Ordering::SeqCst) == player.generation;
        let mut state = party::HostState {
            song,
            next,
            playing: playing && ours,
            position_ms: self.place_ms(),
            duration_ms: (player.duration * 1000.0) as u64,
            // Not known on the desktop (rodio can't tell a Bluetooth
            // output's delay).
            out_ms: OUT_MS,
            shared_pause: party.as_ref().is_none_or(|h| h.shared_pause),
            mode: party.as_ref().map(|h| h.mode).unwrap_or_default(),
            mix,
            mix_span_ms,
            status: line,
            queued: queue.ahead(),
        }
        .to_json();
        if let Some(here) = party.as_ref() {
            here.people.put_in(&mut state, &here.members);
            here.turns.put_in(&mut state);
            if here.mode.by_votes() {
                here.votes.put_in(&mut state);
            }
        }
        state
    }

    fn party_tick(self: &Rc<Self>) {
        let events = match self.party.borrow().as_ref() {
            Some(here) => here.live.events(),
            None => return,
        };
        for event in events {
            match event {
                Event::Welcome { name, others_control, members, state } => {
                    self.ui.set_party_note("".into());
                    self.ui.set_party_name(name.into());
                    let mut reopened = false;
                    let mut others_control = others_control;
                    if let Some(here) = self.party.borrow_mut().as_mut() {
                        let first = here.members.is_empty();
                        here.set_members(members);
                        if first && here.ticket.host && self.connect_holds_party() {
                            // With a state already, the app reopened during
                            // its own Party.
                            if let Some(kept) = party::Kept::of(&state) {
                                here.shared_pause = kept.shared_pause;
                                here.mode = kept.mode;
                                here.turns = kept.turns;
                                here.adders = kept.adders;
                                here.people.hear(&state, &mut here.members);
                                here.votes = Votes::of_state(&state);
                                let voted = |item: &Item| item.video_id.as_deref().is_some_and(|id| here.votes.has(id));
                                self.player.borrow_mut().queue.requeue(|item| here.owner(item).is_some() || voted(item));
                                reopened = true;
                            } else {
                                others_control = false;
                                here.live.send(party::others_control(false));
                            }
                        }
                        // Send the state again after a reconnect.
                        here.pacer.reset();
                    }
                    self.party_show_members();
                    if reopened {
                        self.rebuild_queue_model();
                    } else {
                        // The host's avatar on their own songs.
                        self.sync_up_next();
                    }
                    self.party_settings(others_control);
                    self.party_show_state(state, true);
                }
                Event::Members(members) => {
                    if let Some(here) = self.party.borrow_mut().as_mut() {
                        here.set_members(members);
                    }
                    self.party_show_members();
                }
                Event::State(state) => self.party_show_state(state, false),
                Event::Settings { others_control } => self.party_settings(others_control),
                Event::Command { from, from_name, command, args } => self.party_command(&from, &from_name, &command, &args),
                Event::Refused(message) => {
                    // What a guest expected didn't happen: back to the host's
                    // last word.
                    let state = self.party.borrow().as_ref().map(|h| h.state.clone()).filter(|s| !s.is_null());
                    if let Some(state) = state {
                        self.party_show_state(state, true);
                    }
                    self.toast(tonearm_core::account::sentence(&message));
                }
                Event::Reconnecting => self.ui.set_party_note("Reconnecting…".into()),
                Event::Removed => {
                    self.party_leave("The host removed you from the Party");
                    return;
                }
                Event::Ended(reason) => {
                    // Ended by this account's own host, maybe on another device.
                    let host = self.party.borrow().as_ref().is_some_and(|h| h.ticket.host);
                    let note = match reason.as_str() {
                        "ended by the host" if host => "The Party ended".to_string(),
                        "ended by the host" => "The host ended the Party".to_string(),
                        "" => "The Party ended".to_string(),
                        other => format!("The Party ended: {other}"),
                    };
                    self.party_leave(&note);
                    return;
                }
            }
        }
        // A guest listening here keeps the host's song going.
        self.party_follow();
        self.dj_for_party(false);
        self.party_swap_tick();
        // The host's state, when it changed or now and then, from the
        // account's device that plays the Party.
        let host = self.party.borrow().as_ref().is_some_and(|h| h.ticket.host);
        if host && self.connect_holds_party() {
            self.party_count_votes();
            let state = self.party_state();
            self.party_sing(Some(&state));
            let mut party = self.party.borrow_mut();
            if let Some(here) = party.as_mut() {
                if here.pacer.due(&state) {
                    here.live.send_state(state);
                }
            }
        } else {
            self.party_sing(None);
        }
    }

    fn party_settings(&self, others_control: bool) {
        self.ui.set_party_others(others_control);
        if let Some(here) = self.party.borrow_mut().as_mut() {
            here.others_control = others_control;
        }
        self.party_show_lock();
    }

    /// Whether the queue is only to look at: a guest's, where the host or
    /// the mode doesn't let them pick from it or reorder it.
    fn party_show_lock(&self) {
        let locked = self.party.borrow().as_ref().is_some_and(|h| !h.ticket.host && !h.may_reorder());
        self.ui.set_party_locked(locked);
    }

    /// While another of the host's devices shows here: how many of its songs
    /// are queued, which only the Party's state says.
    pub(crate) fn party_count_queued(&self) {
        if let Some(here) = self.party.borrow().as_ref().filter(|h| h.ticket.host) {
            self.player.borrow_mut().queue.count_queued(party::queued(&here.state));
        }
    }

    /// A guest's view of the host's state: the host's songs in the player and
    /// queue in place of their own.
    fn party_show_state(self: &Rc<Self>, state: Value, stored: bool) {
        // The host's settings, from its state. The host's own stay its own:
        // an echo of an older state could turn them back.
        let holds = self.connect_holds_party();
        let (shared, mode, members_changed) = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut() else { return };
            let mut members_changed = false;
            if !here.ticket.host || !holds {
                members_changed = here.people.hear(&state, &mut here.members);
                members_changed |= here.turns.hear(&state);
                here.shared_pause = party::shared_pause(&state);
                if let Some(mode) = Mode::said_in(&state) {
                    members_changed |= mode != here.mode;
                    here.mode = mode;
                    here.votes = Votes::of_state(&state);
                }
            }
            (here.shared_pause, here.mode, members_changed)
        };
        if members_changed {
            self.party_show_members();
        }
        self.ui.set_party_shared_pause(shared);
        self.ui.set_party_mode(mode.index() as i32);
        self.party_show_votes();
        self.party_show_lock();
        let guest = self.party.borrow().as_ref().is_some_and(|h| !h.ticket.host);
        if !guest {
            // Another of the account's devices plays the Party: who added
            // its songs, for the avatars, and for when it moves here.
            if !self.connect_holds_party() {
                let adders = party::state_songs(&state).into_iter().filter_map(|(item, by)| Some((item.video_id?, by?)));
                if let Some(here) = self.party.borrow_mut().as_mut() {
                    here.adders.extend(adders);
                    here.state = state;
                }
                if self.connect_showing() {
                    self.party_count_queued();
                }
                self.sync_up_next();
            }
            return;
        }
        let songs = party::state_songs(&state);
        let queued = party::queued(&state);
        let server_now = self.party.borrow().as_ref().and_then(|h| h.live.server_now());
        // A song the host plays that has no id can't be followed: no clock for it.
        let clock = (state["song"].is_object() && !songs.is_empty()).then(|| Clock::of_at(&state, stored, server_now));
        let (showing, came_in) = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut() else { return };
            // The host's new song came in on the mix its last state named.
            let came_in = party::came_in(&here.state, &state);
            let mine = |by: &Adder| party::is_by(&here.members, &here.ticket.member_id, Some(by));
            if let Some(message) = Sent::settle(&mut here.swapped, &state, mine) {
                here.live.send(message);
            }
            here.state = state;
            here.clock = clock.clone();
            here.adders = songs
                .iter()
                .filter_map(|(item, by)| Some((item.video_id.clone()?, by.clone()?)))
                .collect();
            (here.own.is_some(), came_in)
        };
        // Nothing playing at the host: the guest's own player stays.
        if songs.is_empty() {
            return;
        }
        if !showing {
            self.party_put_own_aside();
        }
        let items: Vec<Item> = songs.into_iter().map(|(item, _)| item).collect();
        let (songs, same_list) = {
            let player = self.player.borrow();
            let id = |i: &Item| i.video_id.clone();
            (
                [player.queue.items(), &items].map(|list| list.first().and_then(id)),
                showing
                    && player.queue.queued() == queued
                    && player.queue.items().iter().map(id).eq(items.iter().map(id)),
            )
        };
        let same_song = showing && songs[0] == songs[1];
        if !same_list {
            {
                let mut player = self.player.borrow_mut();
                // The host's queue in the host's order.
                player.queue.replace(items, 0);
                player.resume_at = None;
                player.queue.count_queued(queued);
            }
            self.rebuild_queue_model();
            if !same_song {
                // Come in on the host's mix: the mix animation, as the host
                // shows it, for what of the mix is left.
                let left = came_in
                    .filter(|_| showing)
                    .and_then(|c| c.shown(clock.as_ref().map_or(0, Clock::position_ms)))
                    .map(|(length, elapsed)| (length - elapsed) as f32 / 1000.0);
                self.show_remote_song("showing the Party's song", songs, left);
            }
        } else {
            // The adders may have changed.
            self.sync_up_next();
        }
        if !same_song {
            let name = self.party.borrow().as_ref().map(|h| h.ticket.name.clone()).unwrap_or_default();
            self.ui.set_party_line(format!("In {name}").into());
        }
    }

    /// Puts the guest's own queue aside, stopped where it was, as the
    /// host's first song comes.
    fn party_put_own_aside(self: &Rc<Self>) {
        let own = self.take_own();
        if let Some(here) = self.party.borrow_mut().as_mut() {
            here.own = Some(own);
        }
    }

    /// This computer's own queue, taken out of the player and stopped where
    /// it was, as another device's songs come to show.
    pub(crate) fn take_own(self: &Rc<Self>) -> Own {
        // A preview's pair isn't the queue: the one it set aside is.
        self.put_held_back();
        let own = {
            let player = self.player.borrow();
            Own {
                queue: player.queue.clone(),
                position: self.place_ms() as f32 / 1000.0,
                playing_from: self.playing_from.borrow().clone(),
            }
        };
        // Saved now, as it is: nothing is saved while the host's songs show.
        self.save_session();
        self.play_hold.set(false);
        self.audio.stop();
        // A stream still being found for the guest's own song is for a song
        // that no longer plays: its result is dropped.
        self.player.borrow_mut().generation += 1;
        own
    }

    /// The guest's own queue and song again, paused where they were.
    pub(crate) fn party_own_back(self: &Rc<Self>, own: Own) {
        // Own was stopped as it was put aside, so any sound now, or on its
        // way, is another's.
        self.party_silence();
        self.player.borrow_mut().generation += 1;
        self.keep_playing_from(own.playing_from);
        self.player.borrow_mut().queue = own.queue;
        // The Party it played for may be over since.
        self.dj_for_party(false);
        let index = self.player.borrow().queue.index();
        self.rebuild_queue_model();
        if self.player.borrow().queue.items().is_empty() {
            // Nothing of its own: the player as a fresh start shows it.
            let ui = &self.ui;
            ui.set_has_track(false);
            ui.set_queue_index(-1);
            ui.set_track_title("".into());
            ui.set_track_artist("".into());
            ui.set_track_has_art(false);
            self.show_song_cover(Image::default());
            // The colours kept as well, or the next wave draws them back.
            self.backdrop_of(&Image::default());
            self.show_loading(false);
            ui.set_liked(false);
            ui.set_in_playlist(false);
            ui.set_progress(0.0);
            ui.set_position_text("0:00".into());
            ui.set_duration_text("0:00".into());
            self.show_playing(false);
            return;
        }
        if let Some((item, _)) = self.change_by("queue put back").show_track(index) {
            if let Some(id) = item.video_id {
                self.show_resume_point(id, own.position);
            }
        }
        self.save_session();
    }

    /// Where a guest listens: this computer as well as the host's speaker,
    /// or the host's speaker alone. Chosen on the join card, and can change
    /// any time while in the Party.
    pub(crate) fn party_listen(self: &Rc<Self>, on: bool) {
        let was = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut().filter(|h| !h.ticket.host) else { return };
            let was = here.local;
            here.local = on;
            here.muted = false;
            here.loaded = None;
            here.opening = None;
            here.next_up = None;
            was
        };
        if was && !on {
            self.party_silence();
        }
        self.ui.set_party_listening(on);
    }

    /// This computer's sound was paused by something here (the sleep timer):
    /// a guest listening here stays silent until they press play.
    pub(crate) fn party_paused_here(&self) {
        if let Some(here) = self.party.borrow_mut().as_mut().filter(|h| !h.ticket.host && h.local) {
            here.muted = true;
        }
    }

    /// Stops what this computer's engine plays of the host's songs.
    fn party_silence(&self) {
        self.audio.stop();
        self.play_hold.set(false);
    }

    /// A guest who listens here: the host's song in this computer's engine,
    /// at the host's place, playing and pausing as the host does. Each beat
    /// of the Party's timer; nothing unless a guest listens here.
    fn party_follow(self: &Rc<Self>) {
        enum Act {
            /// Find the stream and open it; `retry` when this song's was tried before.
            Open { retry: bool },
            /// Playing along: pause or play as the host does, and what the
            /// governor says about the gap.
            Sync { pause: bool, play: bool, seek: Option<u64>, speed: Option<f32> },
            /// Open the song the host's mix comes into.
            OpenNext { id: String },
            /// Hand the host's mix to the engine, into the opened song.
            Mix { id: String, token: u64, plan: tonearm_core::mix::Transition, starts_in_ms: u64 },
            Nothing,
        }
        let (item, clock, muted, opening) = {
            let party = self.party.borrow();
            let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.local) else { return };
            let player = self.player.borrow();
            let song = here.own.as_ref().and_then(|_| player.queue.items().first().cloned());
            match (song, here.clock.clone()) {
                (Some(item), Some(clock)) => (item, clock, here.muted, here.opening.clone()),
                _ => {
                    // The host plays nothing now: nothing to follow on.
                    if here.loaded.is_some() && self.audio.status.state.load(Ordering::SeqCst) == audio::PLAYING {
                        self.audio.pause();
                    }
                    return;
                }
            }
        };
        let Some(id) = item.video_id.clone() else { return };
        let want = clock.playing && !muted;
        let status = &self.audio.status;
        let state = status.state.load(Ordering::SeqCst);
        // The sleep timer was set to the end of the song, and the song here
        // is over: the host moved on, or this copy ran out. `tick`, which
        // checks this for the player's own songs, never sees the host's.
        let song_over = self.party.borrow().as_ref().and_then(|h| h.loaded.as_ref()).is_some_and(|l| {
            !l.failed && (l.video_id != id || state == audio::ENDED)
        });
        if song_over && !muted && self.sleep.get().ends_with_song() {
            if state == audio::PLAYING {
                self.audio.pause();
            }
            self.party_paused_here();
            self.sleep_done();
            return;
        }
        let act = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut() else { return };
            let host = clock.position_ms();
            // Where the engine should be: the host's place, less how late
            // the host's own sound is (a phone host on Bluetooth).
            let aim = party::listen_aim(host, clock.out_ms(), OUT_MS);
            // The host's coming mix, played here too. Not with the sleep
            // timer set to the song's end, which stops here instead.
            let mix = party::host_mix(&here.state).filter(|_| !self.sleep.get().ends_with_song());
            let next_up = here.next_up.clone();
            let host_next = here.state["next"][0]["video_id"].as_str().map(str::to_string);
            match here.loaded.as_mut() {
                None => Act::Open { retry: false },
                // Mixed into the host's next song here before the host's
                // state says it moved on too: left playing, unless the host
                // went elsewhere or never follows.
                Some(l)
                    if l.video_id != id
                        && host_next.as_deref() == Some(l.video_id.as_str())
                        && l.mixed.as_ref().is_some_and(|(_, at)| {
                            Instant::now().saturating_duration_since(*at) < party::MIX_WAIT_FOR_HOST
                        }) =>
                {
                    Act::Nothing
                }
                Some(l) if l.video_id != id => {
                    // The song before the host's skip must not play on while the next is found.
                    if state == audio::PLAYING {
                        self.audio.pause();
                    }
                    Act::Open { retry: false }
                }
                // Something else took the engine (the guest's own song, say).
                Some(l) if !l.failed && status.generation.load(Ordering::SeqCst) != l.generation => {
                    Act::Open { retry: false }
                }
                Some(l) if (l.failed || state == audio::FAILED) && l.tried.elapsed() >= RETRY => {
                    Act::Open { retry: true }
                }
                // The copy ran out or stopped while the host is still in the song.
                Some(l)
                    if want
                        && l.tried.elapsed() >= REOPEN
                        && (state == audio::IDLE
                            || (state == audio::ENDED
                                && clock.duration_ms() > 0
                                && host + 3000 < clock.duration_ms())) =>
                {
                    Act::Open { retry: true }
                }
                Some(l) if l.failed => Act::Nothing,
                Some(l) => {
                    let now = Instant::now();
                    let near_end = clock.duration_ms() > 0 && host + 1500 >= clock.duration_ms();
                    // In the host's mix, the speed lanes move this place:
                    // the governor keeps out until it is over, then starts
                    // fresh.
                    let mixing = match &l.mixed {
                        Some((plan, at)) if party::in_mix_window(plan, now.saturating_duration_since(*at)) => true,
                        Some(_) => {
                            l.mixed = None;
                            l.governor.reset(now);
                            false
                        }
                        None => false,
                    };
                    // The host's mix into its next song, when it comes.
                    let mut mix_act = None;
                    if let (audio::PLAYING, true, false, Some(mix)) = (state, want, mixing, mix.as_ref()) {
                        let opened = next_up.as_ref().filter(|(v, _)| *v == mix.video_id);
                        let ready = opened.is_some_and(|(_, token)| status.prepared.load(Ordering::SeqCst) == *token);
                        mix_act = match party::mix_step(mix, status.position_now_ms(), opened.is_some(), ready) {
                            party::MixStep::Open => Some(Act::OpenNext { id: mix.video_id.clone() }),
                            party::MixStep::Start { plan, starts_in_ms } => {
                                let token = opened.map(|(_, t)| *t).unwrap_or_default();
                                Some(Act::Mix { id: mix.video_id.clone(), token, plan, starts_in_ms })
                            }
                            party::MixStep::Nothing => None,
                        };
                    }
                    let (mut pause, mut play, mut seek, mut speed) = (false, false, None, None);
                    match state {
                        audio::PLAYING if !want => {
                            pause = true;
                            speed = Some(1.0);
                            l.governor = Governor::new();
                        }
                        audio::PAUSED if want => {
                            // Playing again after a pause: the first readings are not trusted.
                            l.governor.reset(now);
                            play = true;
                            // Paused here a while (by this computer's own
                            // guest) while the host played on: to the host's
                            // place first, not the old one.
                            let ours = status.position_ms.load(Ordering::SeqCst);
                            if (ours as i64 - aim as i64).abs() >= Governor::SEEK_MS {
                                seek = Some(aim + SEEK_LEAD_MS);
                            }
                        }
                        audio::PLAYING if !near_end && !mixing => {
                            // How far this computer is from the host, judged
                            // over a few readings, closed by a hair of speed
                            // or, if big, a jump.
                            let ours = status.position_now_ms();
                            let gap = ours as i64 - aim as i64;
                            let fix = l.governor.step(gap, now);
                            if fix.seek {
                                seek = Some(aim + SEEK_LEAD_MS);
                            }
                            if l.logged.elapsed() >= GAP_LOG_EVERY || fix.seek {
                                l.logged = now;
                                eprintln!(
                                    "party: gap {gap} ms (host out {} ms), speed {:.3}{}",
                                    clock.out_ms(),
                                    fix.speed.unwrap_or(l.governor.speed()),
                                    if fix.seek { ", seek" } else { "" }
                                );
                            }
                            speed = fix.speed;
                        }
                        _ => {}
                    }
                    mix_act.unwrap_or(Act::Sync { pause, play, seek, speed })
                }
            }
        };
        match act {
            // A computer paused by its own guest waits to be unpaused before it opens anything.
            Act::Open { retry } => {
                if !muted && opening.as_deref() != Some(id.as_str()) {
                    self.party_open(&id, retry);
                }
            }
            Act::Sync { pause, play, seek, speed } => {
                if pause {
                    self.audio.pause();
                }
                // Commands run in order: the jump lands before the music starts.
                if let Some(ms) = seek {
                    self.audio.seek(ms as f32 / 1000.0);
                }
                if play {
                    self.audio.play();
                }
                if let Some(speed) = speed {
                    self.audio.speed(speed);
                }
            }
            Act::OpenNext { id } => self.party_open_next(&id),
            Act::Mix { id, token, plan, starts_in_ms } => {
                let mut party = self.party.borrow_mut();
                let Some(here) = party.as_mut() else { return };
                here.generation += 1;
                here.next_up = None;
                let generation = here.generation;
                self.audio.crossfade(token, generation, plan.clone());
                let now = Instant::now();
                here.loaded = Some(Loaded {
                    video_id: id,
                    generation,
                    tried: now,
                    governor: Governor::new(),
                    failed: false,
                    logged: now,
                    mixed: Some((plan, now + Duration::from_millis(starts_in_ms))),
                });
            }
            Act::Nothing => {}
        }
    }

    /// Finds the stream of the host's song `id` and opens it here.
    fn party_open(self: &Rc<Self>, id: &str, retry: bool) {
        let generation = {
            let mut party = self.party.borrow_mut();
            let Some(here) = party.as_mut() else { return };
            here.generation += 1;
            here.opening = Some(id.to_string());
            here.generation
        };
        if let Some(path) = offline::local_file(id) {
            self.party_opened(id, generation, Ok(audio::Input::File(path)));
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            self.party_opened(id, generation, Err("Playback is not set up yet".into()));
            return;
        };
        let id = id.to_string();
        self.play.run(move || {
            // A link that failed once is not asked for again as it was.
            if retry {
                resolver.forget(&id);
            }
            let result = resolver.resolve(&id);
            on_ui(move |app| {
                let input = result.map(|stream| audio::Input::Http {
                    url: stream.url,
                    headers: stream.headers,
                    cache_as: Some(id.clone()),
                });
                app.party_opened(&id, generation, input);
            });
        });
    }

    /// Opens the song the host's mix comes into, in this computer's engine
    /// beside the playing one, as the player opens its own next song. If it
    /// can't be found, no mix: the host's change cuts to it as before.
    fn party_open_next(self: &Rc<Self>, id: &str) {
        let token = self.fade_token.get() + 1;
        self.fade_token.set(token);
        if let Some(here) = self.party.borrow_mut().as_mut() {
            here.next_up = Some((id.to_string(), token));
        }
        if let Some(path) = offline::local_file(id) {
            self.audio.prepare(audio::Input::File(path), token);
            return;
        }
        let Some(resolver) = self.resolver.clone() else { return };
        let id = id.to_string();
        self.play.run(move || {
            let result = resolver.resolve(&id);
            on_ui(move |app| {
                // Still the song to open, with this computer listening.
                let wanted = app.party.borrow().as_ref().is_some_and(|h| h.local && h.next_up.as_ref().is_some_and(|(_, t)| *t == token));
                match result {
                    Ok(stream) if wanted => app.audio.prepare(
                        audio::Input::Http { url: stream.url, headers: stream.headers, cache_as: Some(id) },
                        token,
                    ),
                    Ok(_) => {}
                    Err(message) => eprintln!("party: the host's next song didn't open: {message}"),
                }
            });
        });
    }

    /// The host's song's stream is found (or not): opened at the host's
    /// place as it is now, which has moved on while it was looked up.
    fn party_opened(&self, id: &str, generation: u64, input: Result<audio::Input, String>) {
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut() else { return };
        if here.opening.as_deref() != Some(id) {
            return;
        }
        here.opening = None;
        // The guest may have left, turned this off, or the host moved on.
        let current = self.player.borrow().queue.items().first().and_then(|i| i.video_id.clone());
        let Some(clock) = here.clock.clone().filter(|_| here.local && current.as_deref() == Some(id)) else { return };
        let now = Instant::now();
        let mut loaded =
            Loaded { video_id: id.to_string(), generation, tried: now, governor: Governor::new(), failed: false, logged: now, mixed: None };
        match input {
            Ok(input) => {
                self.audio.load(input, generation);
                // Commands run in order, so these land once the song is open.
                let at = party::listen_aim(clock.position_ms(), clock.out_ms(), OUT_MS);
                if at > 0 {
                    self.audio.seek((at + SEEK_LEAD_MS) as f32 / 1000.0);
                }
                loaded.governor.reset(Instant::now());
                if !clock.playing || here.muted {
                    self.audio.pause();
                }
            }
            Err(message) => {
                eprintln!("tonearm: the Party's song didn't open: {message}");
                loaded.failed = true;
            }
        }
        here.loaded = Some(loaded);
    }

    /// Whether the host's songs stand in for this computer's queue.
    pub(crate) fn party_showing(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| h.own.is_some())
    }

    /// Runs `f` on the queue set aside while the host's songs show. False
    /// with none.
    pub(crate) fn with_party_own(&self, f: impl FnOnce(&mut Own)) -> bool {
        self.party.borrow_mut().as_mut().and_then(|h| h.own.as_mut()).map(f).is_some()
    }

    /// A guest's: where the host will mix into the next song, as shares of
    /// the song, for the seek bar's shine.
    pub(crate) fn party_remote_mix(&self) -> Option<(f32, f32)> {
        let party = self.party.borrow();
        let here = party.as_ref().filter(|h| h.own.is_some())?;
        Some(party::mix_shares(&here.state))
    }

    /// A guest's: the host's line under the seek bar (empty from a host on
    /// an older version).
    pub(crate) fn party_remote_status(&self) -> Option<String> {
        let party = self.party.borrow();
        let here = party.as_ref().filter(|h| h.own.is_some())?;
        Some(here.state["status"].as_str().unwrap_or_default().to_string())
    }

    /// The guest's player from the host's clock, each tick. The time into
    /// the song in milliseconds, for the lyrics; None unless a guest.
    pub(crate) fn party_tick_clock(&self) -> Option<u64> {
        let (clock, muted, reach) = {
            let party = self.party.borrow();
            let here = party.as_ref().filter(|h| h.own.is_some())?;
            let clock = here.clock.clone()?;
            let reach = Reach::of_guest(here.others_control, here.local, clock.playing);
            (clock, here.local && here.muted, reach)
        };
        self.party_show_reach(reach);
        Some(self.run_remote_clock(&clock, clock.playing && !muted))
    }

    fn party_show_reach(&self, reach: Reach) {
        self.ui.set_can_move(reach.moves);
        self.ui.set_can_pause(reach.pauses);
    }

    /// The player bar from another device's clock: play or pause, the
    /// timeline and the times. The time into the song in milliseconds.
    pub(crate) fn run_remote_clock(&self, clock: &Clock, playing: bool) -> u64 {
        let ui = &self.ui;
        if ui.get_playing() != playing {
            self.show_playing(playing);
            #[cfg(windows)]
            {
                crate::taskbar::set_playing(playing);
                // Windows' media controls (the volume flyout, the lock
                // screen, a headset's buttons) follow the other device too.
                if let Some(keys) = self.keys.borrow_mut().as_mut() {
                    keys.playing(playing);
                }
            }
        }
        self.show_loading(false);
        // The host's length beats the guess from the song's details, which
        // a song added from a list without one doesn't have.
        let mut duration = clock.duration_ms() as f32 / 1000.0;
        if duration > 0.0 {
            let shown = self.player.borrow().duration;
            if (shown - duration).abs() > 1.0 {
                self.player.borrow_mut().duration = duration;
                ui.set_duration_text(crate::clock_text(duration));
            }
        } else {
            duration = self.player.borrow().duration;
        }
        let time = clock.position_ms();
        let seconds = time as f32 / 1000.0;
        ui.set_position_text(crate::clock_text(seconds));
        ui.set_progress(if duration > 0.0 { (seconds / duration).min(1.0) } else { 0.0 });
        time
    }

    /// As a guest, asks the host for `command` instead of doing it here.
    /// What's asked shows at once when the host lets guests change what's
    /// playing. False unless the host's songs are showing.
    pub(crate) fn party_remote(self: &Rc<Self>, command: &str, args: Value) -> bool {
        let mut party = self.party.borrow_mut();
        let Some(here) = party.as_mut().filter(|h| h.own.is_some()) else { return false };
        // A guest's pause is their own when the host turned "Pause for
        // everyone" off, or doesn't let guests control at all.
        let own_pause = !here.others_control || !here.shared_pause;
        if here.local {
            // Play on this computer is wanted again.
            if command == "play" {
                // Only this computer was silent, and the host plays on: just
                // unmute, which comes back in at the host's place.
                let host_playing = here.clock.as_ref().is_some_and(|c| c.playing);
                if std::mem::replace(&mut here.muted, false) && host_playing {
                    return true;
                }
            }
            let own = if command == "pause" { own_pause } else { !here.others_control };
            if own && matches!(command, "play" | "pause") {
                here.muted = command == "pause";
                if command == "pause" {
                    self.audio.pause();
                }
                return true;
            }
        } else if command == "pause" && here.others_control && !here.shared_pause {
            // Listening on the host's speaker there is nothing of their own
            // to pause, and pausing it would pause everyone. The play button
            // says why (`party_remote_toggle`).
            return true;
        }
        if !here.others_control {
            let note = party::out_of_reach(&here.members);
            drop(party);
            self.toast(note);
            return true;
        }
        if let Some(clock) = here.clock.as_mut() {
            match command {
                "play" => clock.expect(None, Some(true)),
                "pause" => clock.expect(None, Some(false)),
                "seek" => clock.expect(args["ms"].as_u64(), None),
                _ => {}
            }
        }
        here.live.send(here.skips.command(command, args, &here.state));
        true
    }

    /// A guest's play or pause: the opposite of what the host's clock says.
    pub(crate) fn party_remote_toggle(self: &Rc<Self>) -> bool {
        let playing = self
            .party
            .borrow()
            .as_ref()
            .and_then(|h| h.clock.as_ref().map(|c| c.playing && !(h.local && h.muted)));
        // On the host's speaker with "Pause for everyone" off, a guest has
        // nothing of their own to pause.
        let blocked = self
            .party
            .borrow()
            .as_ref()
            .filter(|h| playing == Some(true) && !h.ticket.host && !h.local && h.others_control && !h.shared_pause)
            .map(|h| party::host_name(&h.members).to_string());
        if let Some(host) = blocked {
            self.toast(format!("Only {host} can pause for everyone. Play on this computer to pause just for you"));
            return true;
        }
        match playing {
            Some(playing) => self.party_remote(if playing { "pause" } else { "play" }, json!({})),
            // The host plays nothing, with its last songs still showing:
            // nothing for this button to start.
            None => self.party_showing(),
        }
    }

    /// A guest's pick of a song in the host's queue, by its place (0 is the
    /// song playing).
    pub(crate) fn party_remote_pick(self: &Rc<Self>, index: usize) -> bool {
        if !self.party_showing() {
            return false;
        }
        let item = self.player.borrow().queue.items().get(index).cloned();
        if let Some(item) = item.filter(|_| index > 0) {
            self.party_remote("play_item", json!({ "item": party::song_json(&item), "index": index - 1 }));
        }
        true
    }

    /// A guest's drag in the host's queue, by places (0 is the song playing).
    pub(crate) fn party_remote_move(self: &Rc<Self>, from: usize, to: usize) -> bool {
        if !self.party_showing() {
            return false;
        }
        let id = self.player.borrow().queue.items().get(from).and_then(|i| i.video_id.clone());
        if let Some(id) = id.filter(|_| from > 0 && to > 0) {
            self.party_remote("move", json!({ "from": from - 1, "to": to - 1, "video_id": id }));
        }
        true
    }

    /// Whether a guest here may play a song at once for everyone.
    pub(crate) fn party_guest_picks_now(&self) -> bool {
        self.party.borrow().as_ref().is_some_and(|h| !h.ticket.host && h.picks_now())
    }

    /// A guest's Play now for everyone, on one song.
    pub(crate) fn party_play_now(self: &Rc<Self>, item: &Item) {
        let party = self.party.borrow();
        let Some(here) = party.as_ref().filter(|h| !h.ticket.host && h.picks_now()) else { return };
        if party::host_away(&here.members) {
            drop(party);
            self.toast(party::HOST_AWAY);
            return;
        }
        here.live.send(json!({ "type": "play_item", "item": party::song_json(item) }));
        let told = Pick::Now.told(&item.title, 1, &here.ticket.name);
        drop(party);
        self.toast(told);
    }

    /// Whether a song the host picks to play takes their turn in the
    /// Party's queue, here or on the account's device this one controls.
    pub(crate) fn party_host_waits(&self) -> bool {
        let mode = self.party_mode_here();
        let Some(current) = self.player.borrow().queue.current().cloned() else { return false };
        if self.connect_showing() {
            return mode.host_waits();
        }
        let on = matches!(self.audio.status.state.load(Ordering::SeqCst), audio::PLAYING | audio::LOADING | audio::PAUSED);
        self.connect_holds_party() && mode.pick_waits(on, self.party_owner(&current))
    }

    /// Carries out a guest's request, as host. Only on the account's device
    /// that plays the Party: the others hear the request too.
    pub(crate) fn party_command(self: &Rc<Self>, from: &str, from_name: &str, command: &str, args: &Value) {
        if !self.connect_holds_party() {
            // The one that plays it may be offline for a moment.
            if let Some(linked) = self.connect.borrow_mut().as_mut().filter(|_| command == "add") {
                linked.link.keep_party_add(from, from_name, args);
            }
            return;
        }
        let Some((who, reorder, next, now)) = self.party.borrow_mut().as_mut().map(|h| {
            (h.people.adder(&h.members, from, from_name), h.mode.guests_reorder(), h.may_reorder(), h.picks_now())
        }) else {
            return;
        };
        match command {
            "add" => self.party_add(&who, args, next && args["next"].as_bool().unwrap_or(false)),
            // From a guest on an older version, or whose app hasn't heard of
            // the mode yet: a song picked waits its turn, and a drag is
            // undone by the state sent again.
            "take_out" => {
                let Some(item) = party::song_from(&args["item"]) else { return };
                let at = {
                    let (party, player) = (self.party.borrow(), self.player.borrow());
                    let Some(here) = party.as_ref() else { return };
                    player.queue.find_queued(|i| crate::same_item(i, &item) && here.adder(i).is_some_and(|a| a.same(&who)))
                };
                if let Some(at) = at {
                    self.remove_from_queue(at, &item);
                }
            }
            "play_item" if !reorder || !now && args["index"].is_null() => {
                self.party_add(&who, args, false);
            }
            "play_item" => {
                let Some(id) = party::song_from(&args["item"]).and_then(|i| i.video_id) else { return };
                let fresh = !self.party_waiting(&id);
                self.carry_out(command, args);
                if fresh {
                    self.party_added(id, Some(&who));
                    self.sync_up_next();
                }
            }
            "move" if !reorder => {
                if let Some(here) = self.party.borrow_mut().as_mut() {
                    here.pacer.reset();
                }
            }
            "vote" => {
                let Some(vote) = Vote::from_args(args) else { return };
                self.party_take_vote(&party_votes::voter(from), &vote);
            }
            // A guest in a browser searching for something to add.
            "search" => {
                if let Some(here) = self.party.borrow().as_ref() {
                    here.live.answer_search(&self.client, from, args);
                }
            }
            "next" | "seek" if !party::still_on(args, self.on_or_opening().as_deref()) => {}
            // "Pause for everyone" off: a guest's pause is only their own.
            // A guest on an older version, or in a browser, still asks.
            "pause" if !self.party.borrow().as_ref().is_none_or(|h| h.shared_pause) => {}
            _ => self.carry_out(command, args),
        }
    }

    /// Carries out a Party guest's request: a drag in the queue (`move`:
    /// `from`, `to`, `video_id`), else a command as Tonearm Connect has
    /// them (`carry_out_command`).
    pub(crate) fn carry_out(self: &Rc<Self>, command: &str, args: &Value) {
        match command {
            // A guest's drag: places among the next songs, checked against
            // the song they saw there.
            "move" => {
                let places = {
                    let player = self.player.borrow();
                    party::move_places(args, player.queue.index(), player.queue.items().len(), |at, id| {
                        player.queue.items().get(at).is_some_and(|i| i.video_id.as_deref() == Some(id))
                    })
                };
                if let Some((from, to)) = places {
                    self.move_queued(from, to);
                }
            }
            _ => {
                if let Some(command) = tonearm_core::connect_link::Command::parse(command, args) {
                    self.carry_out_command(command);
                }
            }
        }
    }

    /// Whether a song plays now or is queued already: whoever added it did.
    /// During a preview, in the queue set aside for it.
    pub(crate) fn party_waiting(&self, id: &str) -> bool {
        let has = |queue: &Queue<Item>| queue.current().into_iter().chain(queue.queued_items()).any(|i| crate::same_song(i, id));
        self.change_held(|queue| has(queue)).unwrap_or_else(|| has(&self.player.borrow().queue))
    }

    /// Adds a guest's songs, as host, with their avatar on the rows: next, or
    /// among the songs queued by hand, before the rest of the list.
    /// A song already queued stays where it is, or moves up for Play next.
    fn party_add(self: &Rc<Self>, who: &Adder, args: &Value, next: bool) {
        if let Some((old, new)) = party_swap::instead(args).zip(party_list::added(args).first()) {
            // Gone from the queue meanwhile, the new song is added as any other.
            if !matches!(self.party_swap_in(Some(who), old, new), None | Some(Swap::Gone { .. })) {
                return;
            }
        }
        // Repeating one song would keep theirs from ever playing.
        if self.player.borrow().queue.repeat == Repeat::One {
            self.player.borrow_mut().queue.set_repeat(Repeat::Off);
            self.ui.set_repeat(Repeat::Off.number());
        }
        self.change_held(|queue| {
            if queue.repeat == Repeat::One {
                queue.set_repeat(Repeat::Off);
            }
        });
        let batch = party_list::is_batch(args);
        let mode = self.party.borrow().as_ref().map_or(Mode::Normal, |h| h.mode);
        let (mut first, mut count, mut moved) = (String::new(), 0, false);
        for item in party_list::added(args) {
            let Some(id) = item.video_id.clone() else { continue };
            let title = item.title.clone();
            if self.party_waiting(&id) {
                self.party_vote_again(&id, Some(&who.id));
                let ask = |queue: &mut Queue<Item>| party_list::ask_again(queue, mode, next, |i| crate::same_song(i, &id));
                moved |= self.change_held(ask).unwrap_or_else(|| ask(&mut self.player.borrow_mut().queue));
                continue;
            }
            if self.player.borrow().queue.items().is_empty() {
                self.set_queue(vec![item], 0);
                self.party_added(id, Some(who));
            } else if next {
                if self.change_held(|queue| queue.play_next(item.clone(), |i| crate::same_song(i, &id))).is_none() {
                    self.put_next(item);
                }
                self.party_added(id, Some(who));
            } else if self.queue_by_hand(item, Some(who), batch).is_err() {
                continue;
            }
            if count == 0 {
                first = title;
            }
            count += 1;
        }
        if count == 0 && !moved {
            return;
        }
        self.rebuild_queue_model();
        self.prefetch_next();
        if count == 0 {
            return;
        }
        if let Some(here) = self.party.borrow().as_ref() {
            here.live.send(party::added(&who.id, count));
        }
        let name = &who.name;
        self.toast(if count == 1 { format!("{name} added {first}") } else { format!("{name} added {count} songs") });
    }
}
