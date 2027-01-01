//! Friends on the computer (docs/friends.md): the Friend activity panel,
//! adding friends, the profile in Settings, Party invites and asks, and
//! their popups. The calls and the list's bookkeeping are the core's
//! `tonearm_core::friends`, shared with the phone; each call runs on a
//! thread of its own and the panel is updated from the event loop.
//!
//! What happens live comes over Tonearm Connect's connection
//! (`Todo::Friends`). While that isn't connected (Tonearm Connect off, or
//! still connecting), the list is fetched every half minute instead, so
//! requests and invites still pop up, only later.

use super::*;
use crate::working::Doing;
use std::io::Read;
use tonearm_core::friends::{self, Ask, AskKind, Book, Notice, Profile, Standing};
use tonearm_core::{account, party};

/// How often the list is fetched while nothing comes live.
const POLL: Duration = Duration::from_secs(30);
/// The profile picture made from the YouTube Music one: a square this many
/// pixels across.
const PICTURE_PX: u32 = 256;

/// A popup waiting for an answer: a friend request, an invite or an ask.
#[derive(Clone)]
pub(crate) struct Popup {
    /// The ask's id, or "r:" and the account for a request.
    id: String,
    from: Profile,
    ask: Option<Ask>,
    title: String,
    yes: String,
    no: String,
}

/// What the computer keeps of Friends beside the core's book.
#[derive(Default)]
pub(crate) struct Friends {
    book: Book,
    /// Counts up each time the panel is drawn, so pictures for an older one are dropped.
    generation: u64,
    /// The search under Add friend, as shown.
    results: Vec<friends::User>,
    search_generation: u64,
    popups: Vec<Popup>,
    /// Friends asked to join, and invited, since the Party started.
    asked: friends::Asked,
    invited: friends::Asked,
    /// A fetch is under way, and another is wanted after it: what changed
    /// since it was sent isn't in its answer.
    fetching: bool,
    again: bool,
    /// Buttons waiting for the list as their press left it.
    until_listed: Vec<Doing>,
    /// The Last.fm name whose stats the friend overlay shows.
    lastfm_user: String,
}

/// A QR code as a picture: black on white, a blank border of two modules,
/// each module 8 pixels square.
fn qr_image(qr: &account::Qr) -> Image {
    const QUIET: usize = 2;
    const SCALE: usize = 8;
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
    Image::from_rgba8(buffer)
}

/// The YouTube Music picture as a small square JPEG for the profile, under
/// the server's 64 KB.
fn picture_from(http: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    // Google's picture addresses carry their size ("=s88-c-k…"): ask for a
    // bigger one.
    let url = match url.rfind("=s") {
        Some(at) if url[at + 2..].starts_with(|c: char| c.is_ascii_digit()) => {
            let digits = url[at + 2..].chars().take_while(char::is_ascii_digit).count();
            format!("{}=s{PICTURE_PX}{}", &url[..at], &url[at + 2 + digits..])
        }
        _ => url.to_string(),
    };
    let mut bytes = Vec::new();
    http.get(&url).call().ok()?.into_reader().take(4 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
    let picture = image::load_from_memory(&bytes).ok()?;
    for (px, quality) in [(PICTURE_PX, 85), (192, 75), (128, 70)] {
        let square = picture.resize_to_fill(px, px, image::imageops::FilterType::Lanczos3).to_rgb8();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&square).ok()?;
        if out.len() <= friends::MAX_PICTURE {
            return Some(out);
        }
    }
    None
}

/// What a person's picture shows: the picture once loaded, else their letter.
fn face(app: &Rc<App>, profile: &Profile, generation: u64) -> (Image, bool, SharedString) {
    let letter = friends::letter(&profile.display_name).into();
    match profile.picture.as_deref().and_then(|url| app.thumb(url, 40, Target::Friends { generation })) {
        Some(image) => (image, true, letter),
        None => (Image::default(), false, letter),
    }
}

/// The local zone's offset from UTC in seconds, for "the rest of the day".
fn utc_offset_s() -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut zone = TIME_ZONE_INFORMATION::default();
        // SAFETY: fills a plain struct; 2 means daylight saving is on.
        let which = unsafe { GetTimeZoneInformation(&mut zone) };
        let bias = zone.Bias + if which == 2 { zone.DaylightBias } else { zone.StandardBias };
        -(bias as i64) * 60
    }
    #[cfg(not(windows))]
    {
        0
    }
}

impl App {
    /// Starts Friends when signed in to a Tonearm account: fetches the
    /// profile and list, and keeps them fresh while nothing comes live.
    pub(crate) fn friends_begin(self: &Rc<Self>) {
        if account::current().is_none() {
            self.friends_clear();
            return;
        }
        self.friends_refresh();
        let weak = Rc::downgrade(self);
        self.friends_timer.start(TimerMode::Repeated, POLL, move || {
            if let Some(app) = weak.upgrade() {
                let live = app.ui.get_connect_live();
                // Open, the panel is fetched now and then all the same, for
                // the times ("5 min") and anything missed.
                if (!live || app.ui.get_panel() == 6) && !account::resting() {
                    app.friends_refresh();
                }
            }
        });
    }

    /// Signed out: everything goes.
    pub(crate) fn friends_clear(self: &Rc<Self>) {
        self.friends_timer.stop();
        *self.friends.borrow_mut() = Friends::default();
        self.ui.set_friends_popups(ModelRc::default());
        self.show_friends();
    }

    /// Fetches the profile and the list again.
    pub(crate) fn friends_refresh(self: &Rc<Self>) {
        if account::current().is_none() {
            self.friends.borrow_mut().until_listed.clear();
            return;
        }
        if std::mem::replace(&mut self.friends.borrow_mut().fetching, true) {
            return;
        }
        std::thread::spawn(|| {
            let me = friends::me();
            // No username yet: there are no friends to fetch.
            let list = match &me {
                Ok(Some(_)) => Some(friends::list()),
                _ => None,
            };
            on_ui(move |app| {
                let failed = me.is_err() || matches!(list, Some(Err(_)));
                let notices = {
                    let mut state = app.friends.borrow_mut();
                    state.fetching = false;
                    if !state.again {
                        state.until_listed.clear();
                    }
                    match &me {
                        Ok(me) => state.book.me = me.clone(),
                        Err(message) => app.ui.set_friends_note(crate::plain(&message).into()),
                    }
                    match list {
                        Some(Ok(list)) => state.book.set_list(list),
                        Some(Err(message)) => {
                            app.ui.set_friends_note(crate::plain(&message).into());
                            Vec::new()
                        }
                        None => Vec::new(),
                    }
                };
                if me.is_ok() {
                    // Reached again: an earlier failure is over.
                    if !failed {
                        app.ui.set_friends_note("".into());
                    }
                    app.ui.set_friends_loaded(true);
                }
                app.show_friends();
                app.show_friends_profile();
                for notice in notices {
                    app.friends_notice(notice);
                }
                if std::mem::take(&mut app.friends.borrow_mut().again) {
                    app.friends_refresh();
                }
            });
        });
    }

    /// Fetches the list after a change to it. The button that made the change
    /// stays busy until then, never back to what it said before the press.
    fn friends_refresh_for(self: &Rc<Self>, doing: Doing) {
        {
            let mut state = self.friends.borrow_mut();
            state.until_listed.push(doing);
            state.again = state.fetching;
        }
        self.friends_refresh();
    }

    /// A live update from the account's hub.
    pub(crate) fn friends_update(self: &Rc<Self>, update: friends::Update) {
        let notices = self.friends.borrow_mut().book.apply(update);
        self.show_friends();
        for notice in notices {
            self.friends_notice(notice);
        }
    }

    fn friends_notice(self: &Rc<Self>, notice: Notice) {
        match notice {
            Notice::Request(from) => {
                let title = format!("{} wants to be friends", from.display_name);
                self.friends_popup(Popup {
                    id: format!("r:{}", from.account_id),
                    from,
                    ask: None,
                    title,
                    yes: "Accept".into(),
                    no: "Decline".into(),
                });
            }
            Notice::Ask(ask) => {
                let (title, yes, no) = match ask.kind {
                    AskKind::Invite => (format!("{} invited you to {}", ask.from.display_name, ask.party.name), "Join", "Not now"),
                    AskKind::Ask => (format!("{} wants to join your Party", ask.from.display_name), "Let in", "Decline"),
                };
                self.friends_popup(Popup {
                    id: ask.id.clone(),
                    from: ask.from.clone(),
                    ask: Some(ask),
                    title,
                    yes: yes.into(),
                    no: no.into(),
                });
            }
            Notice::Answered { let_in: true, from, party: Some(party) } => {
                self.toast(format!("{} let you in", from.display_name));
                self.friends_join(&party.link);
            }
            Notice::Answered { from, .. } => {
                self.friends.borrow_mut().asked.remove(&from.account_id);
                self.show_friends();
                self.toast(format!("{} can't let you in right now", from.display_name));
            }
            Notice::Gone(id) => self.friends_drop_popup(&id),
            Notice::Refetch => self.friends_refresh(),
        }
    }

    /// Shows a popup in the window, and as a Windows notification when the
    /// window isn't in front.
    fn friends_popup(self: &Rc<Self>, popup: Popup) {
        {
            let mut state = self.friends.borrow_mut();
            if state.popups.iter().any(|p| p.id == popup.id) {
                return;
            }
            state.popups.push(popup.clone());
        }
        self.show_friend_popups();
        #[cfg(windows)]
        if !self.window_in_front() {
            let line = popup.ask.as_ref().map(|a| a.party.name.clone()).unwrap_or_else(|| format!("@{}", popup.from.username));
            let id = popup.id.replace(':', "-");
            crate::notify::show(
                &popup.id,
                &popup.title,
                &line,
                &[
                    (&popup.yes, &format!("tonearm://friends/yes/{id}")),
                    (&popup.no, &format!("tonearm://friends/no/{id}")),
                ],
            );
        }
    }

    fn friends_drop_popup(self: &Rc<Self>, id: &str) {
        self.friends.borrow_mut().popups.retain(|p| p.id != id);
        #[cfg(windows)]
        crate::notify::remove(id);
        self.show_friend_popups();
    }

    fn show_friend_popups(self: &Rc<Self>) {
        let (popups, generation) = {
            let state = self.friends.borrow();
            (state.popups.clone(), state.generation)
        };
        let rows: Vec<FriendPopup> = popups
            .iter()
            .map(|p| {
                let (picture, has_picture, letter) = face(self, &p.from, generation);
                FriendPopup {
                    id: p.id.clone().into(),
                    title: p.title.clone().into(),
                    line: match &p.ask {
                        Some(ask) if ask.kind == AskKind::Invite => "Join to listen and add songs together".into(),
                        _ => format!("@{}", p.from.username).into(),
                    },
                    picture,
                    has_picture,
                    letter,
                    yes: p.yes.clone().into(),
                    no: p.no.clone().into(),
                }
            })
            .collect();
        self.ui.set_friends_popups(ModelRc::new(VecModel::from(rows)));
    }

    /// A popup's button, in the window or on a Windows notification. The
    /// popup stays, its button busy, until the answer is through.
    pub(crate) fn friend_popup_answer(self: &Rc<Self>, id: &str, yes: bool) {
        let id = if id.starts_with("r-") { id.replacen("r-", "r:", 1) } else { id.to_string() };
        if self.working(&format!("friends-yes/{id}")) || self.working(&format!("friends-no/{id}")) {
            return;
        }
        let Some(doing) = self.begin(format!("friends-{}/{id}", if yes { "yes" } else { "no" })) else { return };
        let popup = self.friends.borrow().popups.iter().find(|p| p.id == id).cloned();
        #[cfg(windows)]
        crate::notify::remove(&id);
        if let Some(account_id) = id.strip_prefix("r:") {
            let (username, name) = popup.map(|p| (p.from.username, p.from.display_name)).unwrap_or_default();
            // The list shows the same request: its button waits along, and the
            // row goes once the new list is in.
            let Some(row) = self.begin(if yes { format!("friends-add/{username}") } else { format!("friends-remove/{account_id}") }) else {
                return;
            };
            let account_id = account_id.to_string();
            std::thread::spawn(move || {
                let result = match yes {
                    true if username.is_empty() => Ok(Standing::None),
                    true => friends::add(&username),
                    false => friends::decline(&account_id),
                };
                on_ui(move |app| {
                    drop(doing);
                    app.friends_drop_popup(&id);
                    if yes {
                        app.friends_added(&username, result);
                    } else {
                        app.friends_declined(&name, result);
                    }
                    app.friends_refresh_for(row);
                });
            });
            return;
        }
        let ask = popup.and_then(|p| p.ask).or_else(|| self.friends.borrow().book.ask(&id).cloned());
        let Some(ask) = ask else { return self.friends_drop_popup(&id) };
        self.friends.borrow_mut().book.forget_ask(&ask.id);
        if yes && ask.kind == AskKind::Invite {
            self.friends_join(&ask.party.link);
        }
        let host = ask.from.display_name.clone();
        let kind = ask.kind;
        std::thread::spawn(move || {
            let result = friends::answer(&ask, yes);
            on_ui(move |app| {
                drop(doing);
                app.friends_drop_popup(&id);
                match result {
                    Ok(()) if kind == AskKind::Ask && yes => app.toast(format!("{host} can join now")),
                    Ok(()) => {}
                    Err(message) => app.toast_problem(message),
                }
            });
        });
    }

    /// Joins a Party from an invite or a host letting this account in: the
    /// queue opens on the card that asks where to listen.
    fn friends_join(self: &Rc<Self>, link: &str) {
        if self.party.borrow().is_some() {
            self.toast("Leave the Party you're in first");
            return;
        }
        self.ui.invoke_show_side_panel(1);
        // The panel comes up under the mouse, where a double click's second
        // click would play a song from the queue.
        self.queue_clicked.set(Some(std::time::Instant::now()));
        self.party_join(link.to_string());
    }

    /// The Friend activity panel, from the book.
    pub(crate) fn show_friends(self: &Rc<Self>) {
        let generation = {
            let mut state = self.friends.borrow_mut();
            state.generation += 1;
            state.generation
        };
        self.draw_friends(generation);
    }

    /// Draws the panel; a picture arriving draws it again with the same generation.
    pub(crate) fn draw_friends(self: &Rc<Self>, generation: u64) {
        if self.friends.borrow().generation != generation {
            return;
        }
        let signed_in = account::current().is_some();
        let (me, list, asked, invited) = {
            let mut state = self.friends.borrow_mut();
            let friends = state.book.list.as_ref().map(|l| l.friends.clone()).unwrap_or_default();
            state.invited.answered(|id| friends.iter().any(|f| f.profile.account_id == id && self.party_has(f, &friends)));
            (state.book.me.clone(), state.book.list.clone(), state.asked.clone(), state.invited.clone())
        };
        let hosting = self.ui.get_party_on() && self.ui.get_party_host();
        self.ui.set_friends_hosting(hosting);
        // 0 signed out, 1 loading, 2 needs a username, 3 ready.
        let state = if !signed_in {
            0
        } else if !self.ui.get_friends_loaded() {
            1
        } else if me.is_none() {
            2
        } else {
            3
        };
        self.ui.set_friends_state(state);
        let list = list.unwrap_or_default();
        let now = party::now_ms();
        let rows: Vec<FriendRow> = list
            .friends
            .iter()
            .map(|f| {
                let (picture, has_picture, letter) = face(self, &f.profile, generation);
                let activity = f.activity.as_ref();
                let (art, has_art) = match activity.and_then(|a| self.thumb(&a.song.thumb, 40, Target::Friends { generation })) {
                    Some(image) => (image, true),
                    None => (Image::default(), false),
                };
                FriendRow {
                    id: f.profile.account_id.clone().into(),
                    name: f.profile.display_name.clone().into(),
                    username: f.profile.username.clone().into(),
                    letter,
                    picture,
                    has_picture,
                    song: activity.map(|a| a.song.title.clone()).unwrap_or_default().into(),
                    artist: activity.map(|a| a.song.subtitle.clone()).unwrap_or_default().into(),
                    art,
                    has_art,
                    when: activity.map(|a| friends::ago(a, now)).unwrap_or_default().into(),
                    playing: activity.is_some_and(|a| a.playing),
                    party: f.party.as_ref().map(|p| p.name.clone()).unwrap_or_default().into(),
                    asked: asked.has(&f.profile.account_id),
                    invited: invited.has(&f.profile.account_id),
                    beside: self.party_has(f, &list.friends),
                    lastfm: f.lastfm.clone().unwrap_or_default().into(),
                }
            })
            .collect();
        let user_rows = |people: &[Profile], standing: i32| -> Vec<FriendUser> {
            people
                .iter()
                .map(|p| {
                    let (picture, has_picture, letter) = face(self, p, generation);
                    FriendUser {
                        id: p.account_id.clone().into(),
                        name: p.display_name.clone().into(),
                        username: p.username.clone().into(),
                        letter,
                        picture,
                        has_picture,
                        standing,
                    }
                })
                .collect()
        };
        self.ui.set_friends_rows(ModelRc::new(VecModel::from(rows)));
        self.ui.set_friends_requests(ModelRc::new(VecModel::from(user_rows(&list.incoming, 3))));
        self.ui.set_friends_outgoing(ModelRc::new(VecModel::from(user_rows(&list.outgoing, 2))));
        self.ui.set_friends_badge(list.incoming.len() as i32);
        let results = self.friends.borrow().results.clone();
        let result_rows: Vec<FriendUser> = results
            .iter()
            .map(|u| {
                let (picture, has_picture, letter) = face(self, &u.profile, generation);
                FriendUser {
                    id: u.profile.account_id.clone().into(),
                    name: u.profile.display_name.clone().into(),
                    username: u.profile.username.clone().into(),
                    letter,
                    picture,
                    has_picture,
                    standing: if u.you {
                        4
                    } else {
                        // The friends list is newer than the search: a
                        // request accepted since shows as friends.
                        let id = &u.profile.account_id;
                        let standing = if list.friends.iter().any(|f| &f.profile.account_id == id) {
                            Standing::Friends
                        } else if list.incoming.iter().any(|p| &p.account_id == id) {
                            Standing::Received
                        } else if list.outgoing.iter().any(|p| &p.account_id == id) {
                            Standing::Sent
                        } else {
                            u.standing
                        };
                        match standing {
                            Standing::None => 0,
                            Standing::Friends => 1,
                            Standing::Sent => 2,
                            Standing::Received => 3,
                        }
                    },
                }
            })
            .collect();
        self.ui.set_friends_results(ModelRc::new(VecModel::from(result_rows)));
        self.show_friends_me(me.as_ref(), generation);
        // Popups' pictures come in with the rest.
        if !self.friends.borrow().popups.is_empty() {
            self.show_friend_popups();
        }
    }

    /// This account's own profile, for the panel's link and Settings.
    fn show_friends_me(self: &Rc<Self>, me: Option<&friends::Me>, generation: u64) {
        self.show_you();
        let Some(me) = me else {
            self.ui.set_me_username("".into());
            return;
        };
        let (picture, has_picture, letter) = face(self, &me.profile, generation);
        self.ui.set_me_name(me.profile.display_name.clone().into());
        self.ui.set_me_username(me.profile.username.clone().into());
        self.ui.set_me_letter(letter);
        self.ui.set_me_picture(picture);
        self.ui.set_me_has_picture(has_picture);
        self.ui.set_me_link(me.link.clone().into());
        self.ui.set_me_sharing(me.sharing);
        self.ui.set_lastfm_show_friends(me.show_lastfm);
        // Shared under another Last.fm name than this computer links (it
        // linked a new one since): friends read the new one's stats.
        // Each name tried once, so a name the server won't take can't loop.
        thread_local!(static TRIED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
        let linked = self.settings.borrow().lastfm_user.clone();
        let fresh = TRIED.with(|tried| std::mem::replace(&mut *tried.borrow_mut(), linked.clone()) != linked);
        if fresh && me.show_lastfm && !linked.is_empty() && me.lastfm_user.as_deref() != Some(linked.as_str()) {
            self.friends_change(serde_json::json!({ "lastfm_user": linked }));
        }
        let now = party::now_ms();
        self.ui.set_me_private(me.private_until.is_some_and(|until| until > now));
        // Said before a change is tried, not only as an error after.
        let note = match me.username_change_at.filter(|&at| at > now) {
            Some(at) => match (at - now).div_ceil(86_400_000) {
                1 => "You can change your username again tomorrow.".to_string(),
                days => format!("You can change your username again in {days} days."),
            },
            None => "You can change it once a week.".to_string(),
        };
        self.ui.set_me_username_note(note.into());
        if let Some(qr) = friends::qr(&me.profile.username) {
            self.ui.set_me_qr(qr_image(&qr));
        }
    }

    /// The profile in Settings: also suggests a username and name before there is one.
    pub(crate) fn show_friends_profile(self: &Rc<Self>) {
        if self.friends.borrow().book.me.is_some() {
            return;
        }
        let name = self.ui.get_account_name().to_string();
        let handle = self.ui.get_account_handle().to_string();
        // The YouTube Music handle, as a username can be: "@EliZac" is "elizac".
        let suggestion: String = friends::clean_username(&handle).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.').take(20).collect();
        if self.ui.get_friends_suggest_username().is_empty() {
            self.ui.set_friends_suggest_username(suggestion.into());
        }
        if self.ui.get_friends_suggest_name().is_empty() {
            self.ui.set_friends_suggest_name(name.into());
        }
    }

    /// The panel opened: fresh from the server.
    pub(crate) fn friends_opened(self: &Rc<Self>) {
        self.ui.set_friends_note("".into());
        self.show_friends_profile();
        self.friends_refresh();
    }

    /// Picks a username (and the name friends see) the first time, then
    /// puts the YouTube Music picture on the profile.
    pub(crate) fn friends_create(self: &Rc<Self>, username: String, name: String) {
        if let Some(problem) = friends::username_problem(&username) {
            self.ui.set_friends_note(problem.into());
            return;
        }
        let name = if name.trim().is_empty() { self.ui.get_account_name().to_string() } else { name };
        let photo = self.account_photo.borrow().clone();
        let http = self.http.clone();
        let Some(doing) = self.begin("friends-create") else { return };
        self.ui.set_friends_note("".into());
        std::thread::spawn(move || {
            let mut result = friends::create(&username, &name);
            if result.is_ok() && !photo.is_empty() {
                if let Some(bytes) = picture_from(&http, &photo) {
                    if let Ok(me) = friends::set_picture(&bytes) {
                        result = Ok(me);
                    }
                }
            }
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(me) => {
                        app.friends.borrow_mut().book.me = Some(me);
                        app.show_friends();
                        app.friends_refresh();
                    }
                    Err(message) => app.ui.set_friends_note(crate::plain(&message).into()),
                }
            });
        });
    }

    /// The search under Add friend, as it is typed.
    pub(crate) fn friends_search(self: &Rc<Self>, text: String) {
        let generation = {
            let mut state = self.friends.borrow_mut();
            state.search_generation += 1;
            state.search_generation
        };
        // A pasted friend link looks that one person up.
        let exact = friends::username_from(&text).filter(|_| text.contains('/'));
        if exact.is_none() && friends::clean_username(&text).chars().count() < 2 {
            self.friends.borrow_mut().results.clear();
            self.show_friends();
            return;
        }
        std::thread::spawn(move || {
            let result = match exact {
                Some(username) => friends::user(&username).map(|u| vec![u]),
                None => friends::search(&text),
            };
            on_ui(move |app| {
                if app.friends.borrow().search_generation != generation {
                    return;
                }
                match result {
                    Ok(users) => app.friends.borrow_mut().results = users,
                    Err(message) => app.ui.set_friends_note(crate::plain(&message).into()),
                }
                app.show_friends();
            });
        });
    }

    /// Asks someone to be friends, or accepts their request.
    pub(crate) fn friends_add(self: &Rc<Self>, username: String) {
        let Some(doing) = self.begin(format!("friends-add/{username}")) else { return };
        std::thread::spawn(move || {
            let result = friends::add(&username);
            on_ui(move |app| {
                app.friends_added(&username, result);
                app.friends_refresh_for(doing);
            });
        });
    }

    /// Says how asking or accepting went, and shows it in the search.
    fn friends_added(self: &Rc<Self>, username: &str, result: Result<Standing, String>) {
        match result {
            Ok(standing) => {
                match standing {
                    Standing::None => {}
                    Standing::Friends => self.toast(format!("You and @{username} are friends")),
                    _ => self.toast_icon(crate::ToastIcon::Done, format!("Friend request sent to @{username}")),
                }
                for user in self.friends.borrow_mut().results.iter_mut().filter(|u| u.profile.username == username) {
                    user.standing = standing;
                }
            }
            Err(message) => self.toast_problem(message),
        }
        self.show_friends();
    }

    /// A friend's Last.fm stats, in their overlay: opens it on the period
    /// last picked there, and reads them (from the last hour's if kept).
    pub(crate) fn friends_lastfm(self: &Rc<Self>, id: String) {
        let Some(friend) = self.friends.borrow().book.friend(&id).cloned() else { return };
        let Some(user) = friend.lastfm.clone() else { return };
        self.ui.set_friend_lastfm_name(friend.profile.display_name.as_str().into());
        self.ui.set_friend_lastfm_about(format!("@{} • {} on Last.fm", friend.profile.username, user).into());
        self.ui.set_friend_lastfm_view(LastfmView { busy: true, scrobbles: "".into(), since: "".into(), ..Default::default() });
        self.friends.borrow_mut().lastfm_user = user;
        self.ui.set_friend_lastfm_open(true);
        self.load_friend_lastfm();
    }

    pub(crate) fn load_friend_lastfm(self: &Rc<Self>) {
        let user = self.friends.borrow().lastfm_user.clone();
        if user.is_empty() {
            return;
        }
        let period = self.ui.get_friend_lastfm_period().max(0) as u32;
        let mut view = self.ui.get_friend_lastfm_view();
        view.busy = true;
        view.error = "".into();
        self.ui.set_friend_lastfm_view(view);
        std::thread::spawn(move || {
            let result = tonearm_core::lastfm_stats::stats(&user, tonearm_core::lastfm_stats::Period::from_index(period));
            on_ui(move |app| {
                // Another period, or another friend, picked meanwhile.
                if app.ui.get_friend_lastfm_period().max(0) as u32 != period || app.friends.borrow().lastfm_user != user {
                    return;
                }
                app.ui.set_friend_lastfm_view(crate::lastfm_view(result));
            });
        });
    }

    /// Ends a friendship.
    pub(crate) fn friends_remove(self: &Rc<Self>, account_id: String) {
        let Some(doing) = self.begin(format!("friends-remove/{account_id}")) else { return };
        std::thread::spawn(move || {
            let result = friends::remove(&account_id);
            on_ui(move |app| {
                if let Err(message) = result {
                    app.toast_problem(message);
                }
                app.friends_refresh_for(doing);
            });
        });
    }

    /// Takes a request back, or declines one: neither ends a friendship that
    /// began meanwhile.
    pub(crate) fn friends_take_back(self: &Rc<Self>, account_id: String) {
        let Some(doing) = self.begin(format!("friends-remove/{account_id}")) else { return };
        std::thread::spawn(move || {
            let result = friends::take_back(&account_id);
            on_ui(move |app| {
                match result {
                    Ok(standing) => {
                        let mut name = String::new();
                        for user in app.friends.borrow_mut().results.iter_mut().filter(|u| u.profile.account_id == account_id) {
                            user.standing = standing;
                            name = user.profile.display_name.clone();
                        }
                        if standing == Standing::Friends && !name.is_empty() {
                            app.toast(format!("You and {name} are already friends"));
                        }
                    }
                    Err(message) => app.toast_problem(message),
                }
                app.show_friends();
                app.friends_refresh_for(doing);
            });
        });
    }

    /// Decline on a request in the list.
    pub(crate) fn friends_decline_request(self: &Rc<Self>, account_id: String) {
        let Some(doing) = self.begin(format!("friends-remove/{account_id}")) else { return };
        let name = {
            let state = self.friends.borrow();
            let list = state.book.list.as_ref();
            list.and_then(|l| l.incoming.iter().find(|p| p.account_id == account_id))
                .map(|p| p.display_name.clone())
                .unwrap_or_default()
        };
        std::thread::spawn(move || {
            let result = friends::decline(&account_id);
            on_ui(move |app| {
                app.friends_declined(&name, result);
                app.friends_refresh_for(doing);
            });
        });
    }

    /// Says how declining went, if not as asked: a request accepted on another
    /// device meanwhile stays a friendship.
    fn friends_declined(self: &Rc<Self>, name: &str, result: Result<Standing, String>) {
        match result {
            Ok(Standing::Friends) if !name.is_empty() => self.toast(format!("You and {name} are already friends")),
            Ok(_) => {}
            Err(message) => self.toast_problem(message),
        }
    }

    /// A friend's song clicked: it plays here (or where this computer is a remote for).
    pub(crate) fn friends_play(self: &Rc<Self>, account_id: &str) {
        let item = self.friends.borrow().book.friend(account_id).and_then(|f| f.activity.as_ref()).map(|a| a.song.clone());
        let Some(item) = item else { return };
        if !self.connect_play_list(std::slice::from_ref(&item), 0, &crate::PlayingFrom::default(), None, false, false) {
            let from = crate::PlayingFrom::item(&item);
            self.set_queue_from(vec![item], 0, from);
        }
    }

    /// Asks to join the Party a friend hosts.
    pub(crate) fn friends_ask(self: &Rc<Self>, account_id: String) {
        let Some(doing) = self.begin(format!("friends-ask/{account_id}")) else { return };
        let name = self.friends.borrow().book.friend(&account_id).map(|f| f.profile.display_name.clone()).unwrap_or_default();
        std::thread::spawn(move || {
            let result = friends::ask_to_join(&account_id);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(()) => {
                        app.friends.borrow_mut().asked.insert(account_id);
                        app.toast(format!("Asked {name} to let you in"));
                    }
                    Err(message) => app.toast_problem(message),
                }
                app.show_friends();
            });
        });
    }

    /// Invites a friend to the Party this computer hosts.
    pub(crate) fn friends_invite(self: &Rc<Self>, account_id: String) {
        let Some(doing) = self.begin(format!("friends-invite/{account_id}")) else { return };
        let name = self.friends.borrow().book.friend(&account_id).map(|f| f.profile.display_name.clone()).unwrap_or_default();
        std::thread::spawn(move || {
            let result = friends::invite(&account_id);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(()) => {
                        app.friends.borrow_mut().invited.insert(account_id);
                        app.toast_icon(crate::ToastIcon::Done, format!("Invited {name}"));
                    }
                    Err(message) => app.toast_problem(message),
                }
                app.show_friends();
            });
        });
    }

    /// A Party ended or was left: invites and asks start afresh next time.
    pub(crate) fn friends_party_changed(self: &Rc<Self>) {
        {
            let mut state = self.friends.borrow_mut();
            state.asked.clear();
            state.invited.clear();
        }
        self.show_friends();
    }

    pub(crate) fn friends_copy_link(self: &Rc<Self>) {
        let link = self.ui.get_me_link().to_string();
        if !link.is_empty() && crate::party::copy_text(&link) {
            self.toast_icon(crate::ToastIcon::Link, "Link copied");
        }
    }

    /// One of the profile's settings changed in Settings.
    pub(crate) fn friends_change(self: &Rc<Self>, changes: serde_json::Value) {
        std::thread::spawn(move || {
            let result = friends::change(changes);
            on_ui(move |app| app.friends_changed(result));
        });
    }

    pub(crate) fn friends_changed(self: &Rc<Self>, result: Result<friends::Me, String>) {
        match result {
            Ok(me) => {
                self.friends.borrow_mut().book.me = Some(me);
                self.ui.set_friends_note("".into());
            }
            Err(message) => {
                self.ui.set_friends_note(crate::plain(&message).into());
                self.toast(message);
            }
        }
        self.show_friends();
    }

    /// Edit profile's Save: the name and the username, whichever changed,
    /// in one go. The dialog closes once the server took them, and says why
    /// when it didn't.
    pub(crate) fn friends_save_profile(self: &Rc<Self>, name: String, username: String) {
        let Some(me) = self.friends.borrow().book.me.clone() else { return };
        let name = name.trim().to_string();
        let username = friends::clean_username(&username);
        if name.is_empty() {
            self.ui.set_profile_edit_error("Give a name".into());
            return;
        }
        if let Some(problem) = friends::username_problem(&username) {
            self.ui.set_profile_edit_error(problem.into());
            return;
        }
        let mut changes = serde_json::Map::new();
        if name != me.profile.display_name {
            changes.insert("display_name".into(), name.into());
        }
        if username != me.profile.username {
            changes.insert("username".into(), username.into());
        }
        if changes.is_empty() {
            self.ui.set_profile_edit_open(false);
            return;
        }
        let Some(doing) = self.begin("friends-profile") else { return };
        self.ui.set_profile_edit_error("".into());
        std::thread::spawn(move || {
            let result = friends::change(serde_json::Value::Object(changes));
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(me) => {
                        app.friends.borrow_mut().book.me = Some(me);
                        app.ui.set_profile_edit_open(false);
                        app.show_friends();
                    }
                    Err(message) => app.ui.set_profile_edit_error(crate::plain(&message).into()),
                }
            });
        });
    }

    /// The profile's Stats sharing switch for the Last.fm stats: the
    /// Last.fm name this computer links goes on the profile with it.
    pub(crate) fn lastfm_set_show_friends(self: &Rc<Self>, on: bool) {
        self.ui.set_lastfm_show_friends(on);
        let linked = self.settings.borrow().lastfm_user.clone();
        let mut changes = serde_json::json!({ "show_lastfm": on });
        if !linked.is_empty() {
            changes["lastfm_user"] = linked.into();
        }
        self.friends_change(changes);
    }

    pub(crate) fn friends_set_sharing(self: &Rc<Self>, on: bool) {
        self.ui.set_me_sharing(on);
        self.friends_change(serde_json::json!({ "sharing": on }));
    }

    /// A private session for the rest of the day, or its end.
    pub(crate) fn friends_set_private(self: &Rc<Self>, on: bool) {
        self.ui.set_me_private(on);
        let until = on.then(|| friends::end_of_day(party::now_ms(), utc_offset_s()));
        self.friends_change(serde_json::json!({ "private_until": until }));
    }

    /// The YouTube Music picture on the profile again, or none.
    pub(crate) fn friends_set_picture(self: &Rc<Self>, use_ytm: bool) {
        let Some(doing) = self.begin(if use_ytm { "friends-picture/set" } else { "friends-picture/remove" }) else { return };
        let photo = self.account_photo.borrow().clone();
        let http = self.http.clone();
        std::thread::spawn(move || {
            let result = if use_ytm {
                match picture_from(&http, &photo) {
                    Some(bytes) => friends::set_picture(&bytes),
                    None => Err("Couldn't get your YouTube Music picture".into()),
                }
            } else {
                friends::clear_picture()
            };
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(me) => {
                        app.friends.borrow_mut().book.me = Some(me);
                        app.show_friends();
                    }
                    Err(message) => app.toast_problem(message),
                }
            });
        });
    }

    /// A `tonearm://` link for Friends: a friend link (`tonearm://friend/x`
    /// or the web one) opens Add friend on them; a notification's button
    /// (`tonearm://friends/yes/<id>`) answers its popup. False for other links.
    pub(crate) fn friends_link(self: &Rc<Self>, link: &str) -> bool {
        let link = link.trim();
        if let Some(rest) = link.strip_prefix("tonearm://friends/") {
            let mut parts = rest.split('/');
            match (parts.next(), parts.next()) {
                (Some(answer @ ("yes" | "no")), Some(id)) => self.friend_popup_answer(id, answer == "yes"),
                _ => self.ui.invoke_show_side_panel(6),
            }
            return true;
        }
        let Some(username) = friends::username_from(link).filter(|_| link.contains("://")) else { return false };
        self.ui.invoke_show_side_panel(6);
        self.ui.set_friends_adding(true);
        self.ui.set_friends_query(username.clone().into());
        self.friends_search(friends::link(&username));
        true
    }

    /// Whether the window is the one in front, so a popup there is seen.
    #[cfg(windows)]
    fn window_in_front(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let Some(hwnd) = crate::taskbar::hwnd_of(self.ui.window()) else { return true };
        // SAFETY: no arguments; a plain read of which window has the focus.
        let front = unsafe { GetForegroundWindow() };
        self.ui.window().is_visible() && front == hwnd
    }
}
