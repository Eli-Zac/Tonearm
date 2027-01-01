//! Friends on the phone (docs/friends.md): Friend activity, adding friends,
//! the profile, Party invites and asks, and their popups. The calls and the
//! list's bookkeeping are the core's `tonearm_core::friends` (its `Book` is
//! shared with the desktop); this keeps the phone's view of it, which the app
//! reads with `friends_view` whenever `friends_version` moves.
//!
//! Live updates come over Tonearm Connect's link (`Todo::Friends`, from
//! connect.rs). While that isn't connected, a thread fetches the list every
//! half minute, so requests and invites still come, later.
//!
//! The calls that answer the user block on the network: the app makes them
//! off the main thread.

use crate::account::QrMatrix;
use crate::{Tonearm, TonearmError};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tonearm_core::friends::{self, Ask, AskKind, Book, Notice, Profile, Standing};
use tonearm_core::{account, lastfm_stats, party};

/// Someone in Friends: a friend, a request, a search result, a popup's sender.
#[derive(uniffi::Record, Clone)]
pub struct FriendPerson {
    /// The account id.
    pub id: String,
    pub name: String,
    pub username: String,
    /// The picture's address; empty when they have none (show `letter`).
    pub picture: String,
    pub letter: String,
}

/// A friend in Friend activity: what they play or last played, and the
/// Party they host.
#[derive(uniffi::Record, Clone)]
pub struct FriendLine {
    pub person: FriendPerson,
    /// The song as an item to play; None when they've played nothing lately.
    pub song: Option<crate::pages::Item>,
    pub title: String,
    pub artist: String,
    /// "Listening now", "5 min", "2 hr".
    pub ago: String,
    pub playing: bool,
    /// The Party they host; empty when none.
    pub party: String,
    /// This phone asked to join it.
    pub asked: bool,
    /// This phone invited them to its own.
    pub invited: bool,
    /// They are in the Party this phone is in.
    pub beside: bool,
    /// Their Last.fm name, when they show their stats to friends; empty otherwise.
    pub lastfm: String,
}

/// Someone in a search or a request list. standing: 0 none, 1 friends,
/// 2 asked by this account, 3 asking this account, 4 this account.
#[derive(uniffi::Record, Clone)]
pub struct FriendUser {
    pub person: FriendPerson,
    pub standing: u32,
}

/// A popup waiting for an answer: a friend request, a Party invite or an
/// ask to join.
#[derive(uniffi::Record, Clone)]
pub struct FriendPopup {
    pub id: String,
    pub title: String,
    pub line: String,
    pub person: FriendPerson,
    pub yes: String,
    pub no: String,
}

/// This account's own profile.
#[derive(uniffi::Record, Clone)]
pub struct MyProfile {
    pub person: FriendPerson,
    pub link: String,
    pub sharing: bool,
    pub private_session: bool,
    /// Friends can see my Last.fm stats.
    pub show_lastfm: bool,
    /// "You can change it once a week.", or when it can change again.
    pub username_note: String,
}

/// One row of a Last.fm top list.
#[derive(uniffi::Record, Clone)]
pub struct LastfmRow {
    pub name: String,
    /// The artist, for a song or an album.
    pub detail: String,
    /// "1,204 plays".
    pub plays: String,
    /// An album cover; empty otherwise.
    pub image: String,
}

/// Last.fm stats for a profile.
#[derive(uniffi::Record, Clone)]
pub struct LastfmStats {
    /// "12,345".
    pub scrobbles: String,
    /// The year they joined; empty when not known.
    pub since: String,
    pub artists: Vec<LastfmRow>,
    pub songs: Vec<LastfmRow>,
    pub albums: Vec<LastfmRow>,
}

/// Everything Friends shows.
#[derive(uniffi::Record, Clone)]
pub struct FriendsView {
    /// 0 signed out, 1 loading, 2 no username yet, 3 ready.
    pub state: u32,
    pub me: Option<MyProfile>,
    pub friends: Vec<FriendLine>,
    pub requests: Vec<FriendUser>,
    pub outgoing: Vec<FriendUser>,
    pub popups: Vec<FriendPopup>,
    /// This phone hosts a Party: friends can be invited.
    pub hosting: bool,
    /// Why the last fetch failed, if it did.
    pub note: String,
}

/// What the app should do after answering a popup.
#[derive(uniffi::Record, Clone)]
pub struct FriendAnswer {
    /// A Party to join (an invite's Join): the app asks where to listen.
    pub join: Option<String>,
    /// What to tell the user.
    pub note: String,
}

struct Popup {
    id: String,
    from: Profile,
    ask: Option<Ask>,
    title: String,
    yes: String,
    no: String,
}

#[derive(Default)]
struct State {
    book: Book,
    /// The server answered at least once since signing in.
    loaded: bool,
    note: String,
    popups: Vec<Popup>,
    asked: friends::Asked,
    invited: friends::Asked,
    /// Popups not yet handed to the app for a notification.
    alerts: Vec<FriendPopup>,
    /// A Party to join, from a host letting this account in.
    join: Option<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);
static FETCHING: AtomicBool = AtomicBool::new(false);
static POLLING: AtomicBool = AtomicBool::new(false);

/// Stealth mode changed the profile's private session.
pub(crate) fn changed(told: Result<friends::Me, String>) {
    if let Ok(me) = told {
        with(|state| state.book.me = Some(me));
        bump();
    }
}

fn bump() {
    VERSION.fetch_add(1, Ordering::SeqCst);
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(STATE.lock().unwrap().get_or_insert_with(State::default))
}

fn person(p: &Profile) -> FriendPerson {
    FriendPerson {
        id: p.account_id.clone(),
        name: p.display_name.clone(),
        username: p.username.clone(),
        picture: p.picture.clone().unwrap_or_default(),
        letter: friends::letter(&p.display_name),
    }
}

fn standing(s: Standing) -> u32 {
    match s {
        Standing::None => 0,
        Standing::Friends => 1,
        Standing::Sent => 2,
        Standing::Received => 3,
    }
}

fn popup_view(p: &Popup) -> FriendPopup {
    FriendPopup {
        id: p.id.clone(),
        title: p.title.clone(),
        line: match &p.ask {
            Some(ask) if ask.kind == AskKind::Invite => "Join to listen and add songs together".into(),
            _ => format!("@{}", p.from.username),
        },
        person: person(&p.from),
        yes: p.yes.clone(),
        no: p.no.clone(),
    }
}

/// Starts Friends once signed in: a fetch now, and the half-minute fetch
/// while nothing comes live. Safe to call again.
pub(crate) fn begin() {
    if account::current().is_none() {
        return;
    }
    refresh();
    if POLLING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("friends-phone".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_secs(30));
            if account::current().is_none() {
                POLLING.store(false, Ordering::SeqCst);
                return;
            }
            if !crate::connect::live() && !account::resting() {
                refresh();
            }
        })
        .ok();
}

/// Signed out: everything goes.
pub(crate) fn clear() {
    *STATE.lock().unwrap() = None;
    bump();
}

/// Fetches the profile and the list again, on a thread of its own.
pub(crate) fn refresh() {
    if account::current().is_none() || FETCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    // Shown again, without the last failure while this fetch is under way.
    bump();
    std::thread::spawn(fetch);
}

/// Fetches the profile and the list, here and now: after a change, so its
/// button waits until the list has it. Blocks.
fn fetch() {
    static SENT: AtomicU64 = AtomicU64::new(0);
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    let turn = SENT.fetch_add(1, Ordering::SeqCst) + 1;
    let me = friends::me();
    let list = match &me {
        Ok(Some(_)) => Some(friends::list()),
        _ => None,
    };
    FETCHING.store(false, Ordering::SeqCst);
    // One sent after this has come in already: this is older news.
    if SHOWN.fetch_max(turn, Ordering::SeqCst) > turn {
        return;
    }
    let notices = with(|state| {
        match &me {
            Ok(me) => {
                state.book.me = me.clone();
                state.loaded = true;
                state.note.clear();
            }
            Err(message) => state.note = tonearm_core::plain::plain(message),
        }
        match list {
            Some(Ok(list)) => state.book.set_list(list),
            Some(Err(message)) => {
                state.note = tonearm_core::plain::plain(&message);
                Vec::new()
            }
            None => Vec::new(),
        }
    });
    for notice in notices {
        notice_of(notice);
    }
    bump();
}

/// A live update from the account's hub (connect.rs).
pub(crate) fn update(update: friends::Update) {
    let notices = with(|state| state.book.apply(update));
    for notice in notices {
        notice_of(notice);
    }
    bump();
}

fn notice_of(notice: Notice) {
    match notice {
        Notice::Request(from) => add_popup(Popup {
            id: format!("r:{}", from.account_id),
            title: format!("{} wants to be friends", from.display_name),
            yes: "Accept".into(),
            no: "Decline".into(),
            from,
            ask: None,
        }),
        Notice::Ask(ask) => {
            let (title, yes, no) = match ask.kind {
                AskKind::Invite => (format!("{} invited you to {}", ask.from.display_name, ask.party.name), "Join", "Not now"),
                AskKind::Ask => (format!("{} wants to join your Party", ask.from.display_name), "Let in", "Decline"),
            };
            add_popup(Popup { id: ask.id.clone(), from: ask.from.clone(), ask: Some(ask), title, yes: yes.into(), no: no.into() });
        }
        Notice::Answered { let_in: true, from, party: Some(party) } => {
            crate::party::note(format!("{} let you in", from.display_name));
            with(|state| state.join = Some(party.link));
        }
        Notice::Answered { from, .. } => {
            with(|state| state.asked.remove(&from.account_id));
            crate::party::note(format!("{} can't let you in right now", from.display_name));
        }
        Notice::Gone(id) => with(|state| state.popups.retain(|p| p.id != id)),
        Notice::Refetch => refresh(),
    }
}

/// Into a Party or out of one: invites and asks start afresh.
pub(crate) fn party_changed() {
    with(|state| {
        state.asked.clear();
        state.invited.clear();
    });
    bump();
}

fn add_popup(popup: Popup) {
    with(|state| {
        if state.popups.iter().any(|p| p.id == popup.id) {
            return;
        }
        state.alerts.push(popup_view(&popup));
        state.popups.push(popup);
    });
}

/// The core's error as the app's.
fn failed(message: String) -> TonearmError {
    TonearmError::from(message)
}

#[uniffi::export]
impl Tonearm {
    /// Everything Friends shows. Reads memory only.
    pub fn friends_view(&self) -> FriendsView {
        let hosting = self.party().is_some_and(|p| p.host);
        let signed_in = account::current().is_some();
        with(|state| {
            let now = party::now_ms();
            let list = state.book.list.clone().unwrap_or_default();
            state.invited.answered(|id| list.friends.iter().any(|f| f.profile.account_id == id && crate::party::has(f, &list.friends)));
            let me = state.book.me.as_ref().map(|me| MyProfile {
                person: person(&me.profile),
                link: me.link.clone(),
                sharing: me.sharing,
                private_session: me.private_until.is_some_and(|until| until > now),
                show_lastfm: me.show_lastfm,
                username_note: match me.username_change_at.filter(|&at| at > now) {
                    Some(at) => match (at - now).div_ceil(86_400_000) {
                        1 => "You can change your username again tomorrow.".into(),
                        days => format!("You can change your username again in {days} days."),
                    },
                    None => "You can change it once a week.".into(),
                },
            });
            FriendsView {
                state: if !signed_in {
                    0
                } else if !state.loaded {
                    1
                } else if me.is_none() {
                    2
                } else {
                    3
                },
                friends: list
                    .friends
                    .iter()
                    .map(|f| {
                        let activity = f.activity.as_ref();
                        FriendLine {
                            person: person(&f.profile),
                            song: activity.map(|a| crate::pages::item(&a.song)),
                            title: activity.map(|a| a.song.title.clone()).unwrap_or_default(),
                            artist: activity.map(|a| a.song.subtitle.clone()).unwrap_or_default(),
                            ago: activity.map(|a| friends::ago(a, now)).unwrap_or_default(),
                            playing: activity.is_some_and(|a| a.playing),
                            party: f.party.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                            asked: state.asked.has(&f.profile.account_id),
                            invited: state.invited.has(&f.profile.account_id),
                            beside: crate::party::has(f, &list.friends),
                            lastfm: f.lastfm.clone().unwrap_or_default(),
                        }
                    })
                    .collect(),
                requests: list.incoming.iter().map(|p| FriendUser { person: person(p), standing: 3 }).collect(),
                outgoing: list.outgoing.iter().map(|p| FriendUser { person: person(p), standing: 2 }).collect(),
                popups: state.popups.iter().map(popup_view).collect(),
                me,
                hosting,
                // A failure is shown only once fetching again hasn't
                // mended it: not while a new fetch is under way.
                note: if FETCHING.load(Ordering::SeqCst) { String::new() } else { state.note.clone() },
            }
        })
    }

    /// Changes whenever `friends_view` would show something new.
    pub fn friends_version(&self) -> u64 {
        VERSION.load(Ordering::SeqCst)
    }

    /// Fetches everything again (the screen opened, or pulled down).
    pub fn friends_refresh(&self) {
        refresh();
    }

    /// Popups not yet shown as a notification, once each: the app posts
    /// them when it isn't on screen.
    pub fn friends_take_alerts(&self) -> Vec<FriendPopup> {
        with(|state| std::mem::take(&mut state.alerts))
    }

    /// A Party a host let this account into, once: the app asks where to listen.
    pub fn friends_take_join(&self) -> Option<String> {
        with(|state| state.join.take())
    }

    /// Picks a username and the name friends see, the first time, with the
    /// picture (a small JPEG or WebP the app made from the YouTube Music
    /// one) when there is one. Blocks.
    pub fn friends_create(&self, username: String, name: String, picture: Option<Vec<u8>>) -> Result<(), TonearmError> {
        let me = friends::create(&username, &name).map_err(failed)?;
        let me = match picture {
            Some(bytes) => friends::set_picture(&bytes).unwrap_or(me),
            None => me,
        };
        with(|state| {
            state.book.me = Some(me);
            state.loaded = true;
        });
        bump();
        fetch();
        Ok(())
    }

    /// Edit profile's Save: the name and username together, whichever changed. Blocks.
    pub fn friends_save_profile(&self, name: String, username: String) -> Result<(), TonearmError> {
        let Some(me) = with(|state| state.book.me.clone()) else { return Ok(()) };
        let name = name.trim().to_string();
        let username = friends::clean_username(&username);
        if name.is_empty() {
            return Err(failed("Give a name".into()));
        }
        if let Some(problem) = friends::username_problem(&username) {
            return Err(failed(problem.into()));
        }
        let mut changes = serde_json::Map::new();
        if name != me.profile.display_name {
            changes.insert("display_name".into(), name.into());
        }
        if username != me.profile.username {
            changes.insert("username".into(), username.into());
        }
        if changes.is_empty() {
            return Ok(());
        }
        let me = friends::change(serde_json::Value::Object(changes)).map_err(failed)?;
        with(|state| state.book.me = Some(me));
        bump();
        Ok(())
    }

    /// The Listening activity switch. Blocks.
    pub fn friends_set_sharing(&self, on: bool) -> Result<(), TonearmError> {
        let me = friends::change(serde_json::json!({ "sharing": on })).map_err(failed)?;
        with(|state| state.book.me = Some(me));
        bump();
        Ok(())
    }

    /// Let friends see my Last.fm stats, with the Last.fm account linked
    /// now (the server only keeps the name). Blocks.
    pub fn friends_set_lastfm_show(&self, on: bool) -> Result<(), TonearmError> {
        let linked = self.service_settings.lock().unwrap().lastfm_user.clone();
        let mut changes = serde_json::json!({ "show_lastfm": on });
        if on && !linked.is_empty() {
            changes["lastfm_user"] = linked.into();
        }
        let me = friends::change(changes).map_err(failed)?;
        with(|state| state.book.me = Some(me));
        bump();
        Ok(())
    }

    /// My Last.fm stats over a period (0 week, 1 month, 2 year, 3 all
    /// time). Blocks for a few calls to Last.fm; kept for an hour.
    pub fn lastfm_stats(&self, period: u32) -> Result<LastfmStats, TonearmError> {
        let user = self.service_settings.lock().unwrap().lastfm_user.clone();
        if user.is_empty() {
            return Err(failed("Link Last.fm in Settings to see your stats".into()));
        }
        self.lastfm_stats_of(user, period)
    }

    /// Anyone's Last.fm stats by their Last.fm name: a friend's, from
    /// `FriendLine::lastfm`. Blocks, as `lastfm_stats`.
    pub fn lastfm_stats_of(&self, user: String, period: u32) -> Result<LastfmStats, TonearmError> {
        let stats = lastfm_stats::stats(&user, lastfm_stats::Period::from_index(period)).map_err(failed)?;
        let rows = |list: &[lastfm_stats::Top]| {
            list.iter()
                .map(|top| LastfmRow { name: top.name.clone(), detail: top.artist.clone(), plays: lastfm_stats::plays_text(top.plays), image: top.image.clone() })
                .collect()
        };
        Ok(LastfmStats {
            scrobbles: lastfm_stats::thousands(stats.scrobbles),
            since: lastfm_stats::year_of(stats.since).map(|y| y.to_string()).unwrap_or_default(),
            artists: rows(&stats.artists),
            songs: rows(&stats.songs),
            albums: rows(&stats.albums),
        })
    }

    /// The profile picture: a small JPEG or WebP, or None to take it away. Blocks.
    pub fn friends_set_picture(&self, picture: Option<Vec<u8>>) -> Result<(), TonearmError> {
        let me = match picture {
            Some(bytes) => friends::set_picture(&bytes),
            None => friends::clear_picture(),
        }
        .map_err(failed)?;
        with(|state| state.book.me = Some(me));
        bump();
        Ok(())
    }

    /// Usernames starting with `query`, or the one in a pasted friend link. Blocks.
    pub fn friends_search(&self, query: String) -> Result<Vec<FriendUser>, TonearmError> {
        let users = match friends::username_from(&query).filter(|_| query.contains('/')) {
            Some(username) => vec![friends::user(&username).map_err(failed)?],
            None => friends::search(&query).map_err(failed)?,
        };
        Ok(users
            .iter()
            .map(|u| FriendUser { person: person(&u.profile), standing: if u.you { 4 } else { standing(u.standing) } })
            .collect())
    }

    /// Asks someone to be friends, or accepts their request. What to tell the user. Blocks.
    pub fn friends_add(&self, username: String) -> Result<String, TonearmError> {
        let username = friends::clean_username(&username);
        let now = friends::add(&username).map_err(failed)?;
        with(|state| {
            state.popups.retain(|p| p.from.username != username || p.ask.is_some());
        });
        fetch();
        Ok(match now {
            Standing::Friends => format!("You and @{username} are friends"),
            _ => format!("Friend request sent to @{username}"),
        })
    }

    /// Declines a request, if it still waits: one accepted on another device
    /// meanwhile stays a friendship. What to tell the user (empty for
    /// nothing). Blocks.
    pub fn friends_decline(&self, id: String) -> Result<String, TonearmError> {
        let name = with(|state| {
            let list = state.book.list.as_ref();
            list.and_then(|l| l.incoming.iter().find(|p| p.account_id == id)).map(|p| p.display_name.clone())
        });
        let now = friends::decline(&id).map_err(failed)?;
        with(|state| {
            state.book.forget_request(&id);
            state.popups.retain(|p| p.id != format!("r:{id}"));
        });
        bump();
        fetch();
        Ok(match (now, name) {
            (Standing::Friends, Some(name)) => format!("You and {name} are already friends"),
            _ => String::new(),
        })
    }

    /// The ids of the popups still waiting for an answer: a notification
    /// for one that's gone (answered on another device) is taken back.
    pub fn friends_popup_ids(&self) -> Vec<String> {
        with(|state| state.popups.iter().map(|p| p.id.clone()).collect())
    }

    /// Declines a request, takes one back, or ends a friendship. Blocks.
    pub fn friends_remove(&self, id: String) -> Result<(), TonearmError> {
        friends::remove(&id).map_err(failed)?;
        with(|state| {
            state.book.forget_request(&id);
            state.popups.retain(|p| p.id != format!("r:{id}"));
        });
        bump();
        fetch();
        Ok(())
    }

    /// Takes back this account's request, unless it was accepted meanwhile.
    /// What to tell the user, if anything. Blocks.
    pub fn friends_take_back(&self, id: String) -> Result<String, TonearmError> {
        let standing = friends::take_back(&id).map_err(failed)?;
        fetch();
        Ok(if standing == Standing::Friends { "You're already friends".into() } else { String::new() })
    }

    /// Asks to join the Party a friend hosts. What to tell the user. Blocks.
    pub fn friends_ask(&self, id: String) -> Result<String, TonearmError> {
        let name = with(|state| state.book.friend(&id).map(|f| f.profile.display_name.clone())).unwrap_or_default();
        friends::ask_to_join(&id).map_err(failed)?;
        with(|state| state.asked.insert(id));
        bump();
        Ok(format!("Asked {name} to let you in"))
    }

    /// Invites a friend to the Party this phone hosts. What to tell the user. Blocks.
    pub fn friends_invite(&self, id: String) -> Result<String, TonearmError> {
        let name = with(|state| state.book.friend(&id).map(|f| f.profile.display_name.clone())).unwrap_or_default();
        friends::invite(&id).map_err(failed)?;
        with(|state| state.invited.insert(id));
        bump();
        Ok(format!("Invited {name}"))
    }

    /// A popup's button, in the app or on a notification. Blocks.
    pub fn friends_answer(&self, id: String, yes: bool) -> Result<FriendAnswer, TonearmError> {
        let answer = self.answer(&id, yes);
        with(|state| state.popups.retain(|p| p.id != id));
        bump();
        answer
    }

    /// A popup put away without an answer (its ×): it stays in the list.
    pub fn friends_dismiss(&self, id: String) {
        with(|state| state.popups.retain(|p| p.id != id));
        bump();
    }

    /// This account's friend link as a QR code.
    pub fn friends_qr(&self, username: String) -> Option<QrMatrix> {
        friends::qr(&username).map(|qr| QrMatrix { size: qr.size as u32, dark: qr.dark })
    }

    /// The username in a friend link (`tonearm.eli-zac.dev/u/…` or
    /// `tonearm://friend/…`), or None if it isn't one.
    pub fn friends_username_from(&self, text: String) -> Option<String> {
        let text = text.trim();
        text.contains("://").then(|| friends::username_from(text)).flatten()
    }

    /// Why a username can't be one, before asking the server, or None.
    pub fn friends_username_problem(&self, username: String) -> Option<String> {
        friends::username_problem(&username).map(str::to_string)
    }
}

impl Tonearm {
    /// The answer itself. The popup stays until it is through, its button busy.
    fn answer(&self, id: &str, yes: bool) -> Result<FriendAnswer, TonearmError> {
        let popup = with(|state| state.popups.iter().find(|p| p.id == id).map(|p| (p.from.username.clone(), p.ask.clone())));
        if let Some(account_id) = id.strip_prefix("r:") {
            let username = popup.map(|(username, _)| username).unwrap_or_default();
            let note = if yes && !username.is_empty() {
                self.friends_add(username)?
            } else {
                self.friends_decline(account_id.to_string())?
            };
            return Ok(FriendAnswer { join: None, note });
        }
        let ask = popup.and_then(|(_, ask)| ask).or_else(|| with(|state| state.book.ask(id).cloned()));
        let Some(ask) = ask else { return Ok(FriendAnswer { join: None, note: String::new() }) };
        with(|state| state.book.forget_ask(&ask.id));
        friends::answer(&ask, yes).map_err(failed)?;
        Ok(match (ask.kind, yes) {
            (AskKind::Invite, true) => FriendAnswer { join: Some(ask.party.link.clone()), note: String::new() },
            (AskKind::Ask, true) => FriendAnswer { join: None, note: format!("{} can join now", ask.from.display_name) },
            _ => FriendAnswer { join: None, note: String::new() },
        })
    }
}
