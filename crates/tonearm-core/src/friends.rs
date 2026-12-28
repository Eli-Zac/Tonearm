//! Friends: a Tonearm account's profile (@username, display name, picture),
//! friends and their requests, Friend activity (what each friend plays), and
//! Party invites and asks to join between friends. The plan is
//! `docs/friends.md`; the server's side is `server/src/friends.ts`.
//!
//! The calls here are requests and answers. What happens live (a friend's
//! song changes, a request or invite arrives) comes over Tonearm Connect's
//! connection as [`Update`]s (`connect::Event::Friends`), since that is the
//! account's one live line to the server.

use crate::account::{self, Qr};
use crate::innertube::agent;
use crate::innertube::model::Item;
use serde_json::{json, Value};
use std::time::Duration;

/// Where friend links point: the site's page for a username, which opens the
/// app or, without it, shows the profile with a download link.
pub const LINK_BASE: &str = "https://tonearm.eli-zac.dev/u/";

/// The largest picture the server takes.
pub const MAX_PICTURE: usize = 64 * 1024;

/// What anyone can see of an account.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub account_id: String,
    /// Lowercase, without the @.
    pub username: String,
    pub display_name: String,
    /// The picture's address (open, so any image loader can fetch it), if it has one.
    pub picture: Option<String>,
}

/// This account's own profile, with its settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Me {
    pub profile: Profile,
    /// False: hidden from everyone's Friend activity.
    pub sharing: bool,
    /// In a private session until then (ms since 1970).
    pub private_until: Option<u64>,
    /// The friend link to share.
    pub link: String,
    /// When the username may change again, if it can't now (ms since 1970).
    pub username_change_at: Option<u64>,
    /// The Last.fm username kept on the profile, for friends to read stats.
    pub lastfm_user: Option<String>,
    /// Friends may see the Last.fm stats.
    pub show_lastfm: bool,
}

impl Me {
    /// Whether friends see what this account plays now.
    pub fn shown(&self, now_ms: u64) -> bool {
        self.sharing && self.private_until.map_or(true, |until| until <= now_ms)
    }
}

/// What a friend plays, or last played.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub song: Item,
    pub playing: bool,
    /// When it started playing, or stopped (ms since 1970, the server's clock).
    pub at: u64,
}

/// A Party a friend hosts, or one an invite or ask is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Party {
    /// As `K7Q-M4P`.
    pub code: String,
    pub name: String,
    pub link: String,
}

/// A friend, as Friend activity shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Friend {
    pub profile: Profile,
    /// None when they share nothing, are in a private session, or never played.
    pub activity: Option<Activity>,
    /// The Party they host, when they share.
    pub party: Option<Party>,
    /// Their Last.fm username, when they share their stats.
    pub lastfm: Option<String>,
}

impl Friend {
    /// Whether they are in the Party this device is in, whose code and
    /// members these are: its host, or a guest, who is known only by the
    /// name they joined with.
    ///
    /// The apps join under the first name alone, which counts when none of
    /// the other `friends` has it too.
    pub fn is_beside(&self, code: &str, members: &[crate::party::Member], friends: &[Friend]) -> bool {
        let first = |f: &Friend| f.profile.display_name.split_whitespace().next().unwrap_or_default().to_string();
        let mine = first(self);
        let shared = friends.iter().any(|f| f.profile.account_id != self.profile.account_id && first(f) == mine);
        match &self.party {
            Some(party) => party.code == code,
            None => members.iter().any(|m| !m.host && (m.name == self.profile.display_name || (!shared && m.name == mine))),
        }
    }
}

/// How this account stands with another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    None,
    Friends,
    /// This account asked; they haven't answered.
    Sent,
    /// They asked; this account hasn't answered.
    Received,
}

impl Standing {
    fn from(text: &str) -> Standing {
        match text {
            "friends" => Standing::Friends,
            "sent" => Standing::Sent,
            "received" => Standing::Received,
            _ => Standing::None,
        }
    }
}

/// Someone looked up by username or found in a search.
#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub profile: Profile,
    pub standing: Standing,
    /// It is this account.
    pub you: bool,
}

/// What an [`Ask`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskKind {
    /// A friend invites this account to the Party they host: Join or Not now.
    Invite,
    /// A friend asks to join the Party this account hosts: Let in or Decline.
    Ask,
}

/// An invite or an ask waiting for this account's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub id: String,
    pub kind: AskKind,
    pub from: Profile,
    pub party: Party,
    pub created: u64,
}

/// Everything Friends shows: friends, requests both ways, and waiting asks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// Playing first, then the most recent, then by name.
    pub friends: Vec<Friend>,
    /// Requests to this account.
    pub incoming: Vec<Profile>,
    /// Requests this account sent.
    pub outgoing: Vec<Profile>,
    pub asks: Vec<Ask>,
}

/// Something that happened, from the account's hub.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// A friend's activity or Party changed.
    Friend(Friend),
    /// Someone asked to be friends.
    Request(Profile),
    /// The friends or requests changed (accepted, removed, declined): fetch [`list`] again.
    Changed,
    /// A friend invites this account to their Party.
    Invite(Ask),
    /// A friend asks to join the Party this account hosts.
    JoinAsk(Ask),
    /// The host answered this account's ask: with `let_in`, join `party`.
    Answered { id: String, let_in: bool, from: Profile, party: Option<Party> },
    /// An invite or ask was answered on another device, or sent again: drop its popup.
    AskGone(String),
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn profile(v: &Value) -> Option<Profile> {
    let account_id = text(v, "account_id");
    let username = text(v, "username");
    if account_id.is_empty() || username.is_empty() {
        return None;
    }
    let display_name = match text(v, "display_name") {
        name if name.is_empty() => username.clone(),
        name => name,
    };
    Some(Profile { account_id, username, display_name, picture: v["picture"].as_str().filter(|p| !p.is_empty()).map(str::to_string) })
}

fn party(v: &Value) -> Option<Party> {
    let code = text(v, "code");
    (!code.is_empty()).then(|| Party { link: text(v, "link"), name: text(v, "name"), code })
}

fn activity(v: &Value) -> Option<Activity> {
    Some(Activity {
        song: crate::party::song_from(&v["song"])?,
        playing: v["playing"].as_bool().unwrap_or(false),
        at: v["at"].as_u64().unwrap_or(0),
    })
}

fn friend(v: &Value) -> Option<Friend> {
    Some(Friend {
        profile: profile(v)?,
        activity: activity(&v["activity"]),
        party: party(&v["party"]),
        lastfm: v["lastfm"].as_str().filter(|n| !n.is_empty()).map(str::to_string),
    })
}

fn ask(v: &Value) -> Option<Ask> {
    let id = text(v, "id");
    if id.is_empty() {
        return None;
    }
    Some(Ask {
        id,
        kind: if v["kind"] == "ask" { AskKind::Ask } else { AskKind::Invite },
        from: profile(&v["from"])?,
        party: party(&v["party"])?,
        created: v["created"].as_u64().unwrap_or(0),
    })
}

fn user_of(v: &Value) -> Option<User> {
    Some(User {
        profile: profile(v)?,
        standing: Standing::from(v["friend"].as_str().unwrap_or_default()),
        you: v["you"].as_bool().unwrap_or(false),
    })
}

fn list_from(v: &Value) -> List {
    let many = |key: &str, each: fn(&Value) -> Option<Profile>| -> Vec<Profile> {
        v[key].as_array().map(|a| a.iter().filter_map(each).collect()).unwrap_or_default()
    };
    List {
        friends: v["friends"].as_array().map(|a| a.iter().filter_map(friend).collect()).unwrap_or_default(),
        incoming: many("incoming", profile),
        outgoing: many("outgoing", profile),
        asks: v["asks"].as_array().map(|a| a.iter().filter_map(ask).collect()).unwrap_or_default(),
    }
}

fn me_from(v: &Value) -> Option<Me> {
    Some(Me {
        profile: profile(v)?,
        sharing: v["sharing"].as_bool().unwrap_or(true),
        private_until: v["private_until"].as_u64(),
        link: match text(v, "link") {
            l if l.is_empty() => link(&text(v, "username")),
            l => l,
        },
        username_change_at: v["username_change_at"].as_u64(),
        lastfm_user: v["lastfm_user"].as_str().filter(|n| !n.is_empty()).map(str::to_string),
        show_lastfm: v["show_lastfm"].as_bool().unwrap_or(false),
    })
}

/// A message from the hub as an update. None for anything that isn't Friends'.
pub fn update_from(v: &Value) -> Option<Update> {
    Some(match v["type"].as_str()? {
        "friend" => Update::Friend(friend(&v["friend"])?),
        "friend_request" => Update::Request(profile(&v["from"])?),
        "friends_changed" => Update::Changed,
        "party_invite" => Update::Invite(ask(&v["ask"])?),
        "join_ask" => Update::JoinAsk(ask(&v["ask"])?),
        "ask_answered" => Update::Answered {
            id: text(v, "id"),
            let_in: v["let_in"].as_bool().unwrap_or(false),
            from: profile(&v["from"])?,
            party: party(&v["party"]),
        },
        "ask_gone" => Update::AskGone(text(v, "id")),
        _ => return None,
    })
}

/// Why `name` can't be a username, or None when it can. Leading @ and case
/// don't matter (see [`clean_username`]). The server has the last word, as
/// it also keeps some names back.
pub fn username_problem(name: &str) -> Option<&'static str> {
    let name = clean_username(name);
    let ok_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.';
    if name.chars().count() < 3 {
        Some("A username needs at least 3 characters")
    } else if name.chars().count() > 20 {
        Some("A username can have at most 20 characters")
    } else if !name.chars().all(ok_char) || name.starts_with('.') || name.ends_with('.') || name.contains("..") {
        Some("A username can have letters, numbers, _ and . (not at the start or end)")
    } else {
        None
    }
}

/// A username as typed: without spaces or a leading @, lowercase.
pub fn clean_username(name: &str) -> String {
    name.trim().trim_start_matches('@').to_lowercase()
}

/// The friend link for a username.
pub fn link(username: &str) -> String {
    format!("{LINK_BASE}{}", clean_username(username))
}

/// The QR code for a username: its friend link, so a phone's own camera app can open it.
pub fn qr(username: &str) -> Option<Qr> {
    let made = qrcode::QrCode::new(link(username).as_bytes()).ok()?;
    Some(Qr { size: made.width(), dark: made.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect() })
}

/// The username in a scan, a pasted friend link (`https://…/u/name` or
/// `tonearm://friend/name`) or a typed `@name`. None for anything else.
pub fn username_from(text: &str) -> Option<String> {
    let text = text.trim();
    let name = if let Some(rest) = text.strip_prefix(LINK_BASE).or_else(|| text.strip_prefix("tonearm://friend/")) {
        rest.split(['?', '#', '/']).next()?
    } else if text.contains("://") {
        return None;
    } else {
        text
    };
    let name = clean_username(name);
    username_problem(&name).is_none().then_some(name)
}

fn token() -> Result<String, String> {
    account::token().ok_or_else(|| "Sign in to your Tonearm account first".to_string())
}

fn call(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    account::call(method, path, Some(&token()?), body)
}

/// Capitalises the server's message, as the apps show it.
fn sentence(message: String) -> String {
    let mut letters = message.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or(message)
}

/// This account's profile. None when it hasn't picked a username yet.
pub fn me() -> Result<Option<Me>, String> {
    let answer = call("GET", "/v1/profile", None).map_err(sentence)?;
    if me_from(&answer).is_none() {
        forget_you();
        return Ok(None);
    }
    keep_you(&answer).map(Some)
}

const YOU: &str = "profile";

/// This account's profile as the server last gave it, so the apps show who
/// "you" are at once and offline. None signed out, or with no username yet.
pub fn you() -> Option<Profile> {
    account::current()?;
    profile(&serde_json::from_str(&crate::store::load(YOU)?).ok()?)
}

/// Reads the server's answer about this account's profile, keeping it.
fn keep_you(answer: &Value) -> Result<Me, String> {
    let me = me_from(answer).ok_or("The server's answer had no profile")?;
    crate::store::save_soon(YOU, &answer.to_string());
    Ok(me)
}

pub(crate) fn forget_you() {
    crate::store::clear(YOU);
}

/// Makes this account's profile, the first time: a username and the name
/// friends see (the YouTube Music name to start with).
pub fn create(username: &str, display_name: &str) -> Result<Me, String> {
    if let Some(problem) = username_problem(username) {
        return Err(problem.to_string());
    }
    change(json!({ "username": clean_username(username), "display_name": display_name.trim() }))
}

/// Changes any of the profile's settings: `username`, `display_name`,
/// `sharing` (bool) and `private_until` (ms, or null to end a private session).
pub fn change(changes: Value) -> Result<Me, String> {
    keep_you(&call("PUT", "/v1/profile", Some(changes)).map_err(sentence)?)
}

/// Sets the picture: a JPEG or WebP of at most [`MAX_PICTURE`] bytes (the
/// apps make a small square one first).
pub fn set_picture(bytes: &[u8]) -> Result<Me, String> {
    let kind = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return Err("The picture has to be a JPEG or WebP".into());
    };
    if bytes.len() > MAX_PICTURE {
        return Err("The picture is too large".into());
    }
    let url = format!("{}/v1/profile/picture", account::server());
    let result = agent(Duration::from_secs(30))
        .put(&url)
        .set("authorization", &format!("Bearer {}", token()?))
        .set("content-type", kind)
        .send_bytes(bytes);
    let answer: Value = match result {
        Ok(response) => response.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(code, response)) => {
            let message = response.into_json::<Value>().ok().and_then(|v| v["error"].as_str().map(str::to_string));
            return Err(sentence(message.unwrap_or_else(|| format!("The server answered {code}"))));
        }
        Err(e) => return Err(format!("Couldn't reach the Tonearm server: {e}")),
    };
    keep_you(&answer)
}

/// Takes the picture away.
pub fn clear_picture() -> Result<Me, String> {
    keep_you(&call("DELETE", "/v1/profile/picture", None).map_err(sentence)?)
}

/// Someone by username (as typed, or from [`username_from`]).
pub fn user(username: &str) -> Result<User, String> {
    let name = clean_username(username);
    let answer = call("GET", &format!("/v1/users/{name}"), None).map_err(sentence)?;
    user_of(&answer).ok_or_else(|| "No one has that username".to_string())
}

/// Usernames starting with `query` (at least 2 characters), up to 10.
pub fn search(query: &str) -> Result<Vec<User>, String> {
    let q = clean_username(query);
    if q.chars().count() < 2 {
        return Ok(Vec::new());
    }
    let encoded: String = q.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.').collect();
    let answer = call("GET", &format!("/v1/users?q={encoded}"), None).map_err(sentence)?;
    Ok(answer["users"].as_array().map(|a| a.iter().filter_map(user_of).collect()).unwrap_or_default())
}

/// Friends, requests and waiting asks.
pub fn list() -> Result<List, String> {
    Ok(list_from(&call("GET", "/v1/friends", None).map_err(sentence)?))
}

/// Asks someone to be friends, or accepts their request. Says how the two stand after.
pub fn add(username: &str) -> Result<Standing, String> {
    let answer = call("POST", "/v1/friends", Some(json!({ "username": clean_username(username) }))).map_err(sentence)?;
    Ok(Standing::from(answer["friend"].as_str().unwrap_or_default()))
}

/// Declines their request, takes back this account's, or ends the friendship.
pub fn remove(account_id: &str) -> Result<(), String> {
    call("DELETE", &format!("/v1/friends/{account_id}"), None).map_err(sentence)?;
    Ok(())
}

/// Takes back this account's request, or declines theirs, unless it was
/// accepted meanwhile: that stays a friendship. How the two stand after.
pub fn take_back(account_id: &str) -> Result<Standing, String> {
    if list()?.friends.iter().any(|f| f.profile.account_id == account_id) {
        return Ok(Standing::Friends);
    }
    remove(account_id)?;
    Ok(Standing::None)
}

/// Declines their request, if it still waits: one already accepted on
/// another device (a notification left over) stays a friendship. How the
/// two stand after.
pub fn decline(account_id: &str) -> Result<Standing, String> {
    let answer = call("DELETE", &format!("/v1/friends/{account_id}?decline=1"), None).map_err(sentence)?;
    Ok(Standing::from(answer["friend"].as_str().unwrap_or_default()))
}

/// Invites a friend to the Party this account hosts.
pub fn invite(account_id: &str) -> Result<(), String> {
    call("POST", &format!("/v1/friends/{account_id}/invite"), Some(json!({}))).map_err(sentence)?;
    Ok(())
}

/// Asks to join the Party a friend hosts. Their answer comes as [`Update::Answered`].
pub fn ask_to_join(account_id: &str) -> Result<(), String> {
    call("POST", &format!("/v1/friends/{account_id}/ask"), Some(json!({}))).map_err(sentence)?;
    Ok(())
}

/// The answer to an [`Ask`]: for an ask to join, `let_in` true lets them
/// in; for an invite, it says whether this account is joining (the app then
/// joins the invite's Party itself).
pub fn answer(ask: &Ask, let_in: bool) -> Result<(), String> {
    let answer = match (ask.kind, let_in) {
        (AskKind::Ask, true) => "let_in",
        (AskKind::Ask, false) => "decline",
        (AskKind::Invite, true) => "join",
        (AskKind::Invite, false) => "dismiss",
    };
    match call("POST", &format!("/v1/asks/{}", ask.id), Some(json!({ "answer": answer }))).map_err(sentence) {
        // Saying no to one that ended meanwhile: nothing is left to do.
        Err(e) if !let_in && e == "That has gone" => Ok(()),
        said => said.map(|_| ()),
    }
}

/// Something for the app to show the person: a popup for a request, an
/// invite or an ask, the host's answer, a popup to take down, or a reason to
/// fetch the list again.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Request(Profile),
    Ask(Ask),
    Answered { let_in: bool, from: Profile, party: Option<Party> },
    /// An ask answered on another device, or sent again: its popup goes.
    Gone(String),
    /// Fetch [`list`] again and hand it to [`Book::set_list`].
    Refetch,
}

/// The friends asked to join their Party, or invited to this one, each until
/// the ask runs out on the server (ASK_LIFE_MS there).
#[derive(Clone, Debug, Default)]
pub struct Asked(std::collections::HashMap<String, std::time::Instant>);

impl Asked {
    const LIFE: Duration = Duration::from_secs(30 * 60);

    pub fn insert(&mut self, account_id: String) {
        self.0.insert(account_id, std::time::Instant::now());
    }

    pub fn has(&self, account_id: &str) -> bool {
        self.0.get(account_id).is_some_and(|at| at.elapsed() < Self::LIFE)
    }

    pub fn remove(&mut self, account_id: &str) {
        self.0.remove(account_id);
    }

    /// Those who came have answered, so once they leave they can be invited
    /// again.
    pub fn answered(&mut self, came: impl Fn(&str) -> bool) {
        self.0.retain(|id, _| !came(id));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// What an app keeps of Friends, shared by the computer and the phone: the
/// profile, the list, and which requests and asks it has already shown, so
/// a fetch and a live update never pop the same one up twice.
#[derive(Debug, Default)]
pub struct Book {
    /// None until fetched, or while the account has no username.
    pub me: Option<Me>,
    /// None until the first fetch.
    pub list: Option<List>,
    shown: std::collections::HashSet<String>,
}

/// Playing first, then the most recent, then by name, as the server sorts.
fn sort(friends: &mut [Friend]) {
    friends.sort_by(|x, y| {
        let playing = |f: &Friend| f.activity.as_ref().is_some_and(|a| a.playing);
        let at = |f: &Friend| f.activity.as_ref().map_or(0, |a| a.at);
        playing(y)
            .cmp(&playing(x))
            .then(at(y).cmp(&at(x)))
            .then_with(|| x.profile.display_name.to_lowercase().cmp(&y.profile.display_name.to_lowercase()))
    });
}

impl Book {
    /// A list just fetched: kept, with a notice for each request or ask not shown yet.
    pub fn set_list(&mut self, list: List) -> Vec<Notice> {
        let mut notices = Vec::new();
        // Requests and asks answered elsewhere (another device, or they took
        // them back): their popups go, and a new request later shows again.
        if let Some(old) = &self.list {
            for profile in &old.incoming {
                if !list.incoming.iter().any(|p| p.account_id == profile.account_id) {
                    self.shown.remove(&format!("r:{}", profile.account_id));
                    notices.push(Notice::Gone(format!("r:{}", profile.account_id)));
                }
            }
            for ask in &old.asks {
                if !list.asks.iter().any(|a| a.id == ask.id) {
                    notices.push(Notice::Gone(ask.id.clone()));
                }
            }
        }
        for profile in &list.incoming {
            if self.shown.insert(format!("r:{}", profile.account_id)) {
                notices.push(Notice::Request(profile.clone()));
            }
        }
        for ask in &list.asks {
            if self.shown.insert(format!("a:{}", ask.id)) {
                notices.push(Notice::Ask(ask.clone()));
            }
        }
        self.list = Some(list);
        notices
    }

    /// An update from the hub, applied to the list.
    pub fn apply(&mut self, update: Update) -> Vec<Notice> {
        let list = self.list.get_or_insert_with(List::default);
        match update {
            Update::Friend(friend) => {
                match list.friends.iter_mut().find(|f| f.profile.account_id == friend.profile.account_id) {
                    Some(known) => *known = friend,
                    // Someone not on the list yet: it changed, so fetch it.
                    None => return vec![Notice::Refetch],
                }
                sort(&mut list.friends);
                Vec::new()
            }
            Update::Request(profile) => {
                if !list.incoming.iter().any(|p| p.account_id == profile.account_id) {
                    list.incoming.push(profile.clone());
                }
                if self.shown.insert(format!("r:{}", profile.account_id)) {
                    vec![Notice::Request(profile)]
                } else {
                    Vec::new()
                }
            }
            Update::Changed => vec![Notice::Refetch],
            Update::Invite(ask) | Update::JoinAsk(ask) => {
                list.asks.retain(|a| a.id != ask.id);
                list.asks.push(ask.clone());
                if self.shown.insert(format!("a:{}", ask.id)) {
                    vec![Notice::Ask(ask)]
                } else {
                    Vec::new()
                }
            }
            Update::Answered { let_in, from, party, .. } => vec![Notice::Answered { let_in, from, party }],
            Update::AskGone(id) => {
                list.asks.retain(|a| a.id != id);
                vec![Notice::Gone(id)]
            }
        }
    }

    /// A request answered or an ask answered here: off the list at once.
    pub fn forget_request(&mut self, account_id: &str) {
        // A new request from them later shows again.
        self.shown.remove(&format!("r:{account_id}"));
        if let Some(list) = &mut self.list {
            list.incoming.retain(|p| p.account_id != account_id);
        }
    }

    pub fn forget_ask(&mut self, id: &str) {
        if let Some(list) = &mut self.list {
            list.asks.retain(|a| a.id != id);
        }
    }

    /// The friend with this account id.
    pub fn friend(&self, account_id: &str) -> Option<&Friend> {
        self.list.as_ref()?.friends.iter().find(|f| f.profile.account_id == account_id)
    }

    /// The waiting ask with this id.
    pub fn ask(&self, id: &str) -> Option<&Ask> {
        self.list.as_ref()?.asks.iter().find(|a| a.id == id)
    }

    /// Signed out: everything goes.
    pub fn clear(&mut self) {
        *self = Book::default();
    }
}

/// The end of today, local time, for a private session "for the rest of the
/// day" (ms since 1970). `offset_s` is the local zone's offset from UTC.
pub fn end_of_day(now_ms: u64, offset_s: i64) -> u64 {
    let day = 86_400_000i64;
    let local = now_ms as i64 + offset_s * 1000;
    (local - local.rem_euclid(day) + day - offset_s * 1000).max(0) as u64
}

/// The first letter of a name, for a picture's stand-in.
pub fn letter(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// "Listening now", or how long ago a friend's song was: "3 min", "2 hr", "4 d".
pub fn ago(activity: &Activity, now_ms: u64) -> String {
    if activity.playing {
        return "Listening now".into();
    }
    let minutes = now_ms.saturating_sub(activity.at) / 60_000;
    match minutes {
        0 => "Just now".into(),
        m if m < 60 => format!("{m} min"),
        m if m < 60 * 24 => format!("{} hr", m / 60),
        m => format!("{} d", m / (60 * 24)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eli() -> Value {
        json!({ "account_id": "a1", "username": "eli", "display_name": "Eli", "picture": null })
    }

    #[test]
    fn usernames_are_checked_as_the_server_does() {
        assert_eq!(username_problem("@Eli_Zac"), None);
        assert_eq!(username_problem("eli.zac"), None);
        assert!(username_problem("el").is_some());
        assert!(username_problem(".eli").is_some());
        assert!(username_problem("eli.").is_some());
        assert!(username_problem("e..li").is_some());
        assert!(username_problem("eli zac").is_some());
        assert!(username_problem("ëli").is_some());
        assert!(username_problem(&"a".repeat(21)).is_some());
    }

    #[test]
    fn a_friend_link_gives_the_username() {
        assert_eq!(username_from("https://tonearm.eli-zac.dev/u/Eli_Zac").as_deref(), Some("eli_zac"));
        assert_eq!(username_from("tonearm://friend/eli?x=1").as_deref(), Some("eli"));
        assert_eq!(username_from(" @eli ").as_deref(), Some("eli"));
        assert_eq!(username_from("https://example.com/u/eli"), None);
        assert_eq!(username_from("no way"), None);
        assert_eq!(link("@Eli"), "https://tonearm.eli-zac.dev/u/eli");
        let qr = qr("eli").unwrap();
        assert_eq!(qr.dark.len(), qr.size * qr.size);
    }

    #[test]
    fn the_list_reads_friends_requests_and_asks() {
        let answer = json!({
            "friends": [{
                "account_id": "a2", "username": "sam", "display_name": "Sam", "picture": "https://x/p.jpg",
                "activity": { "song": { "video_id": "v1", "title": "Guide Light", "artists": ["Wisp"], "artist_ids": ["UCw"], "album": { "name": "Pandora", "id": "MPREb_p" }, "art": "https://x/a.jpg", "duration_ms": 200000 }, "playing": true, "at": 5 },
                "party": { "code": "K7Q-M4P", "name": "Sam's Party", "link": "https://tonearm.eli-zac.dev/party/K7Q-M4P" }
            }, { "account_id": "a3", "username": "jo", "display_name": "", "activity": null, "party": null }],
            "incoming": [eli()],
            "outgoing": [],
            "asks": [{ "id": "q1", "kind": "ask", "from": eli(), "party": { "code": "K7Q-M4P", "name": "Mine", "link": "l" }, "created": 9 }]
        });
        let list = list_from(&answer);
        assert_eq!(list.friends.len(), 2);
        let sam = &list.friends[0];
        // The artist and album keep their pages, so the song's menu links them.
        let song = &sam.activity.as_ref().unwrap().song;
        assert_eq!(song.video_id.as_deref(), Some("v1"));
        assert_eq!(song.subtitle, "Wisp");
        assert_eq!(song.artists, vec![("Wisp".to_string(), Some("UCw".to_string()))]);
        assert_eq!(song.album, Some(("Pandora".to_string(), "MPREb_p".to_string())));
        assert!(sam.activity.as_ref().unwrap().playing);
        assert_eq!(sam.party.as_ref().unwrap().code, "K7Q-M4P");
        // A friend without a display name shows the username.
        assert_eq!(list.friends[1].profile.display_name, "jo");
        assert_eq!(list.friends[1].activity, None);
        assert_eq!(list.incoming[0].username, "eli");
        assert_eq!(list.asks[0].kind, AskKind::Ask);
    }

    #[test]
    fn a_friend_in_this_devices_party_is_known() {
        let friend = |party: Value| list_from(&json!({ "friends": [{ "account_id": "a2", "username": "sam", "display_name": "Sam", "party": party }] })).friends.remove(0);
        let member = |name: &str, host| crate::party::Member { id: name.into(), name: name.into(), host, added: 0, online: true };
        let hosts = friend(json!({ "code": "K7Q-M4P", "name": "P", "link": "l" }));
        assert!(hosts.is_beside("K7Q-M4P", &[], &[]));
        assert!(!hosts.is_beside("AAA-AAA", &[], &[]));
        let guest = friend(Value::Null);
        assert!(guest.is_beside("K7Q-M4P", &[member("Eli", true), member("Sam", false)], &[]));
        assert!(!guest.is_beside("K7Q-M4P", &[member("Eli", true)], &[]));
        // Joined under the first name alone.
        let mut full = guest.clone();
        full.profile.display_name = "Sam Lee".into();
        assert!(full.is_beside("K7Q-M4P", &[member("Sam", false)], std::slice::from_ref(&full)));
        // Two friends called Sam: which one is there isn't known.
        let mut other = full.clone();
        other.profile.account_id = "someone-else".into();
        assert!(!full.is_beside("K7Q-M4P", &[member("Sam", false)], &[full.clone(), other]));
    }

    #[test]
    fn an_ask_can_be_sent_again_once_it_ran_out() {
        let mut asked = Asked::default();
        asked.insert("a".into());
        assert!(asked.has("a") && !asked.has("b"));
        if let Some(long_ago) = std::time::Instant::now().checked_sub(Asked::LIFE) {
            asked.0.insert("a".into(), long_ago);
            assert!(!asked.has("a"));
        }
        asked.insert("a".into());
        asked.remove("a");
        assert!(!asked.has("a"));
        // One who came and left again can be invited once more.
        asked.insert("a".into());
        asked.insert("b".into());
        asked.answered(|id| id == "a");
        assert!(!asked.has("a") && asked.has("b"));
    }

    #[test]
    fn the_hubs_friend_messages_become_updates() {
        assert!(matches!(update_from(&json!({ "type": "friends_changed" })), Some(Update::Changed)));
        assert!(matches!(update_from(&json!({ "type": "friend_request", "from": eli() })), Some(Update::Request(p)) if p.username == "eli"));
        let ask = json!({ "id": "q1", "kind": "invite", "from": eli(), "party": { "code": "K7Q-M4P", "name": "P", "link": "l" }, "created": 1 });
        assert!(matches!(update_from(&json!({ "type": "party_invite", "ask": ask })), Some(Update::Invite(a)) if a.kind == AskKind::Invite));
        let answered = update_from(&json!({
            "type": "ask_answered", "id": "q1", "let_in": true, "from": eli(),
            "party": { "code": "K7Q-M4P", "name": "P", "link": "l" }
        }));
        assert!(matches!(answered, Some(Update::Answered { let_in: true, party: Some(_), .. })));
        assert!(matches!(update_from(&json!({ "type": "ask_gone", "id": "q1" })), Some(Update::AskGone(id)) if id == "q1"));
        assert_eq!(update_from(&json!({ "type": "state" })), None);
    }

    #[test]
    fn a_private_session_hides_until_it_ends() {
        let me = Me {
            profile: profile(&eli()).unwrap(),
            sharing: true,
            private_until: Some(1000),
            link: link("eli"),
            username_change_at: None,
            lastfm_user: None,
            show_lastfm: false,
        };
        assert!(!me.shown(999));
        assert!(me.shown(1000));
        assert!(!Me { sharing: false, private_until: None, ..me }.shown(0));
    }

    #[test]
    fn the_book_shows_each_request_and_ask_once() {
        let mut book = Book::default();
        let list = list_from(&json!({
            "friends": [], "incoming": [eli()], "outgoing": [],
            "asks": [{ "id": "q1", "kind": "invite", "from": eli(), "party": { "code": "K7Q-M4P", "name": "P", "link": "l" }, "created": 1 }]
        }));
        assert_eq!(book.set_list(list.clone()).len(), 2);
        // Fetched again, or pushed again: nothing new to show.
        assert!(book.set_list(list).is_empty());
        assert!(book.apply(Update::Request(profile(&eli()).unwrap())).is_empty());
        assert_eq!(book.apply(Update::AskGone("q1".into())), vec![Notice::Gone("q1".into())]);
        assert!(book.list.as_ref().unwrap().asks.is_empty());
        assert_eq!(book.apply(Update::Changed), vec![Notice::Refetch]);
    }

    #[test]
    fn a_request_answered_elsewhere_takes_its_popup_away() {
        let mut book = Book::default();
        let waiting = list_from(&json!({ "friends": [], "incoming": [eli()], "outgoing": [], "asks": [] }));
        assert_eq!(book.set_list(waiting.clone()).len(), 1);
        // Accepted on the phone: the computer's next list has no request.
        let answered = list_from(&json!({ "friends": [], "incoming": [], "outgoing": [], "asks": [] }));
        assert_eq!(book.set_list(answered), vec![Notice::Gone("r:a1".into())]);
        // A new request later shows again.
        assert_eq!(book.set_list(waiting).len(), 1);
    }

    #[test]
    fn a_friends_song_moves_them_up() {
        let mut book = Book::default();
        let friend = |id: &str, name: &str, playing: bool, at: u64| {
            json!({ "account_id": id, "username": name, "display_name": name,
                "activity": { "song": { "video_id": "v", "title": "T" }, "playing": playing, "at": at } })
        };
        book.set_list(list_from(&json!({ "friends": [friend("a", "ann", false, 9), friend("b", "bea", false, 5)] })));
        let update = update_from(&json!({ "type": "friend", "friend": friend("b", "bea", true, 10) })).unwrap();
        assert!(book.apply(update).is_empty());
        assert_eq!(book.list.as_ref().unwrap().friends[0].profile.account_id, "b");
        // Someone the list doesn't have yet: fetch it again.
        let stranger = update_from(&json!({ "type": "friend", "friend": friend("c", "cy", true, 11) })).unwrap();
        assert_eq!(book.apply(stranger), vec![Notice::Refetch]);
    }

    #[test]
    fn the_day_ends_at_local_midnight() {
        // 2026-12-02 10:00 UTC; Sydney (+11 h) is at 21:00, so its day ends 3 h on.
        let now = 1_796_205_600_000;
        assert_eq!(end_of_day(now, 11 * 3600), now + 3 * 3_600_000);
        assert_eq!(end_of_day(now, 0), now + 14 * 3_600_000);
        assert_eq!(letter("  eli"), "E");
        assert_eq!(letter("—"), "?");
    }

    #[test]
    fn ago_reads_like_spotify() {
        let song = Item::default();
        let at = |playing, at| Activity { song: song.clone(), playing, at };
        assert_eq!(ago(&at(true, 0), 10_000_000), "Listening now");
        assert_eq!(ago(&at(false, 0), 30_000), "Just now");
        assert_eq!(ago(&at(false, 0), 5 * 60_000), "5 min");
        assert_eq!(ago(&at(false, 0), 3 * 3_600_000), "3 hr");
        assert_eq!(ago(&at(false, 0), 50 * 3_600_000), "2 d");
    }
}
