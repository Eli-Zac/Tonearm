//! Which Google account YouTube Music is signed in to, here and on the
//! Tonearm account's other devices.
//!
//! One Tonearm account can go with several Google accounts. What comes from
//! YouTube Music (likes, playlists, its suggestions, plays owed to its
//! history, pairs with Spotify playlists) belongs to a Google account, and
//! is dropped or set aside when another signs in here. What comes from
//! listening belongs to the Tonearm account (`history::elsewhere`).
//!
//! The account's devices tell each other whose Google account each uses:
//! its name and picture, never the sign in.

use crate::innertube::parse::Account;
use crate::innertube::Client;
use crate::store;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The Google accounts this device has known.
const KNOWN: &str = "youtube-accounts";
/// What the other devices use, by device id.
const OTHERS: &str = "youtube-devices";
/// In the account's settings, `youtube/<device id>` holds a [`Who`] as JSON.
pub(crate) const SYNCED: &str = "youtube/";

/// A Google account, as YouTube Music shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Who {
    /// A fingerprint of YouTube's own id for it, empty when it gave none.
    id: String,
    pub name: String,
    pub handle: String,
    pub photo: String,
}

impl Who {
    /// "Eli (@eli)": two accounts often share a name.
    pub fn line(&self) -> String {
        match (self.name.as_str(), self.handle.as_str()) {
            (name, "") => name.to_string(),
            ("", handle) => handle.to_string(),
            (name, handle) => format!("{name} ({handle})"),
        }
    }

    fn same(&self, other: &Who) -> bool {
        let both = |a: &str, b: &str| !a.is_empty() && !b.is_empty();
        if both(&self.id, &other.id) {
            self.id == other.id
        } else if both(&self.handle, &other.handle) {
            self.handle.eq_ignore_ascii_case(&other.handle)
        } else {
            self.name == other.name
        }
    }

    fn to_json(&self) -> Value {
        json!({ "id": self.id, "name": self.name, "handle": self.handle, "photo": self.photo })
    }

    fn from_json(v: &Value) -> Who {
        let text = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        Who { id: text("id"), name: text("name"), handle: text("handle"), photo: text("photo") }
    }
}

impl From<&Account> for Who {
    fn from(account: &Account) -> Who {
        let id = match account.id.as_str() {
            "" => String::new(),
            id => Sha256::digest(id).iter().take(12).map(|b| format!("{b:02x}")).collect(),
        };
        Who { id, name: account.name.clone(), handle: account.handle.clone(), photo: account.photo.clone() }
    }
}

/// The accounts known here. One's place in the list never changes: it is
/// what `syncing::Pair::google` holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    list: Vec<Who>,
    /// The one this device's things are of: signed in, or signed in last.
    here: Option<usize>,
    /// Someone signed in and YouTube hasn't yet said who.
    unsure: bool,
    /// The one kept to when asked about the other devices'.
    apart: Option<usize>,
}

impl Known {
    fn load() -> Known {
        let v = read(KNOWN);
        let list: Vec<Who> = v["list"].as_array().into_iter().flatten().map(Who::from_json).collect();
        let place = |name: &str| v[name].as_u64().map(|n| n as usize).filter(|n| *n < list.len());
        Known { here: place("here"), apart: place("apart"), unsure: v["unsure"].as_bool().unwrap_or(false), list }
    }

    fn save(&self) {
        let list: Vec<Value> = self.list.iter().map(Who::to_json).collect();
        store::save_soon(KNOWN, &json!({ "list": list, "here": self.here, "unsure": self.unsure, "apart": self.apart }).to_string());
    }

    fn who(&self) -> Option<&Who> {
        self.list.get(self.here?).filter(|_| !self.unsure)
    }

    fn apart(&self) -> bool {
        self.apart.is_some() && self.apart == self.here
    }

    /// Takes in who is signed in. Whether that is someone else than before.
    fn arrived(&mut self, who: Who) -> bool {
        let before = self.here;
        let place = match self.list.iter().position(|known| known.same(&who)) {
            Some(place) => {
                let id = if who.id.is_empty() { std::mem::take(&mut self.list[place].id) } else { who.id.clone() };
                self.list[place] = Who { id, ..who };
                place
            }
            None => {
                self.list.push(who);
                self.list.len() - 1
            }
        };
        self.here = Some(place);
        self.unsure = false;
        before.is_some_and(|before| before != place)
    }
}

/// What another device told the account.
#[derive(Clone, Debug, PartialEq)]
struct Theirs {
    who: Who,
    /// It was asked about the others and keeps to its own.
    apart: bool,
}

impl Theirs {
    fn to_json(&self) -> Value {
        let mut v = self.who.to_json();
        v["apart"] = json!(self.apart);
        v
    }

    fn from_json(v: &Value) -> Option<Theirs> {
        let who = Who::from_json(v);
        (!who.name.is_empty() || !who.handle.is_empty()).then(|| Theirs { who, apart: v["apart"].as_bool().unwrap_or(false) })
    }
}

fn read(name: &str) -> Value {
    store::load(name).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Runs `work` on the accounts known, saving what it changes.
fn known<T>(work: impl FnOnce(&mut Known) -> T) -> T {
    static KEPT: Mutex<Option<Known>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let known = kept.get_or_insert_with(Known::load);
    let before = known.clone();
    let out = work(known);
    if *known != before {
        known.save();
    }
    out
}

/// Runs `work` on what the other devices use, saving what it changes.
fn others<T>(work: impl FnOnce(&mut BTreeMap<String, Theirs>) -> T) -> T {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let kept = read(OTHERS);
    let mut all: BTreeMap<String, Theirs> =
        kept.as_object().into_iter().flatten().filter_map(|(id, v)| Some((id.clone(), Theirs::from_json(v)?))).collect();
    let before = all.clone();
    let out = work(&mut all);
    if all != before {
        let text = Value::Object(all.iter().map(|(id, theirs)| (id.clone(), theirs.to_json())).collect::<Map<_, _>>()).to_string();
        store::save_soon(OTHERS, &text);
    }
    out
}

// ----------------------------------------------------------- signing in

/// Someone is signing in: who is unknown until [`arrived`] or [`settle`].
pub fn arriving() {
    known(|k| k.unsure = true);
}

/// The sign in did not take, and the one before is back.
pub fn stayed() {
    known(|k| k.unsure = false);
}

/// YouTube Music says who is signed in. Someone else than before finds
/// nothing of theirs. Whether there is something to tell the account's
/// devices. Blocks on files.
pub fn arrived(account: &Account) -> bool {
    // Only now, as an attempt YouTube turns away is no end to going without.
    crate::onboarding::ask_again(crate::onboarding::Step::YouTube);
    let (before, changed, news) = known(|k| {
        let before = k.clone();
        let changed = k.arrived(account.into());
        (before.here.or(k.here), changed, *k != before)
    });
    if let Some(before) = before {
        crate::syncing::adopt(before);
    }
    if changed {
        forget_things();
        crate::outbox::forget_plays();
    }
    news
}

/// Signed out of YouTube Music here. Plays still owed wait for the same
/// account to come back.
pub fn left() {
    forget_things();
}

/// Drops what is kept here of the account's library and suggestions.
fn forget_things() {
    crate::your_songs::forget();
    crate::liked_by::forget();
    crate::my_playlists::forget();
    crate::now_panel::forget_artists();
    crate::innertube::forget_held();
    crate::quick_access::forget_suggested();
    crate::dj::forget_songs();
}

/// Whether it is known who is signed in, asking YouTube Music when it isn't.
/// Whatever writes to the account checks this first. Blocks.
pub fn settle(client: &Client) -> bool {
    if !client.signed_in() {
        return false;
    }
    if !known(|k| k.unsure) {
        return true;
    }
    match client.account() {
        Ok(Some(account)) => {
            arrived(&account);
            true
        }
        _ => false,
    }
}

/// The place of this device's account among those it has known.
pub(crate) fn place() -> Option<usize> {
    known(|k| k.here)
}

/// Why a playlist opened with nothing in it. None when it can only be gone:
/// signed out, or with several Google accounts, it may be private.
pub fn why_empty(client: &Client) -> Option<&'static str> {
    if !client.signed_in() {
        Some("Sign in to YouTube Music to open this playlist")
    } else if known(|k| k.unsure || k.list.len() > 1) || different().is_some() {
        Some("This playlist may be private to another Google account")
    } else {
        None
    }
}

// ----------------------------------------------------- the other devices

fn signed_in() -> bool {
    store::load("session").is_some()
}

/// Every device's, as the account's settings hold them.
pub(crate) fn synced() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> =
        others(|all| all.iter().map(|(id, theirs)| (format!("{SYNCED}{id}"), theirs.to_json().to_string())).collect());
    let mine = known(|k| Some(Theirs { who: k.who()?.clone(), apart: k.apart() }));
    if let (Some(mine), Some(account), true) = (mine, crate::account::current(), signed_in()) {
        all.push((format!("{SYNCED}{}", account.device_id), mine.to_json().to_string()));
    }
    all
}

/// How what [`synced`] gives of the others reads.
pub(crate) fn reading() -> store::Reading {
    store::reading(OTHERS)
}

/// Takes another device's from the account's settings.
pub(crate) fn take_synced(device: &str, value: Option<&str>) {
    if crate::account::current().is_some_and(|account| account.device_id == device) {
        return;
    }
    let theirs = value.and_then(|v| Theirs::from_json(&serde_json::from_str(v).ok()?));
    others(|all| match theirs {
        Some(theirs) => all.insert(device.to_string(), theirs),
        None => all.remove(device),
    });
}

/// Drops those of devices no longer in the account.
pub(crate) fn keep_devices(ids: &[&str]) {
    others(|all| all.retain(|id, _| ids.contains(&id.as_str())));
}

/// This device left the Tonearm account.
pub(crate) fn forget_devices() {
    store::clear(OTHERS);
    known(|k| k.apart = None);
}

/// Whether `device` uses the same Google account as this one.
pub(crate) fn shared_with(device: &str) -> bool {
    let theirs = others(|all| all.get(device).map(|theirs| theirs.who.clone()));
    known(|k| k.who().zip(theirs.as_ref()).is_some_and(|(here, theirs)| here.same(theirs)))
}

/// The most used, one from a device that keeps to its own last.
fn most_used(all: &[Theirs]) -> Option<Who> {
    let used = |who: &Who| all.iter().filter(|theirs| theirs.who.same(who)).count();
    all.iter().max_by_key(|theirs| (!theirs.apart, used(&theirs.who))).map(|theirs| theirs.who.clone())
}

/// The Google account the other devices use. None when none says.
pub fn usual() -> Option<Who> {
    most_used(&others(|all| all.values().cloned().collect::<Vec<_>>()))
}

/// "Your other devices use Eli (@eli).", when this one uses another or is
/// signed out. Empty otherwise.
pub fn note() -> String {
    let theirs = if signed_in() { different() } else { usual() };
    theirs.map(|who| format!("Your other devices use {}.", who.line())).unwrap_or_default()
}

/// Which account to use here, as both apps ask it.
pub struct Question {
    pub title: &'static str,
    pub about: String,
}

/// The account the other devices use, when this one is signed in to another.
pub fn different() -> Option<Who> {
    let here = known(|k| k.who().cloned()).filter(|_| signed_in())?;
    usual().filter(|usual| !usual.same(&here))
}

/// The question, while it is still to be asked: once for each account, and
/// not when another device was asked about this one. Checks that the others
/// are still the account's devices. Blocks.
pub fn to_ask() -> Option<Question> {
    let ask = || {
        let here = known(|k| k.who().filter(|_| !k.apart()).cloned()).filter(|_| signed_in())?;
        let open: Vec<Theirs> = others(|all| all.values().filter(|theirs| !theirs.apart).cloned().collect());
        if open.iter().any(|theirs| theirs.who.same(&here)) { None } else { Some((here, most_used(&open)?)) }
    };
    ask()?;
    crate::account::devices().ok()?;
    let (here, theirs) = ask()?;
    Some(Question {
        title: "Use the same YouTube Music account?",
        about: format!(
            "Your other devices use {}. This one is signed in to {}, so its likes and playlists are different.",
            theirs.line(),
            here.line()
        ),
    })
}

/// It was asked, whatever the answer: signing in to the other account asks
/// nothing, and staying with this one is not asked about again.
pub fn answered() {
    known(|k| k.apart = k.here);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(id: &str, name: &str, handle: &str) -> Who {
        Who { id: id.into(), name: name.into(), handle: handle.into(), photo: String::new() }
    }

    #[test]
    fn an_account_is_known_by_its_id_then_its_handle_then_its_name() {
        assert!(who("1", "Eli", "@eli").same(&who("1", "Eli Z", "@new")));
        assert!(!who("1", "Eli", "@eli").same(&who("2", "Eli", "@eli")));
        assert!(who("", "Eli", "@eli").same(&who("2", "Eli Z", "@Eli")));
        assert!(!who("", "Eli", "@eli").same(&who("", "Eli", "@school")));
        assert!(who("", "Eli", "").same(&who("", "Eli", "@eli")));
    }

    #[test]
    fn only_someone_else_signing_in_is_a_change() {
        let mut known = Known::default();
        assert!(!known.arrived(who("1", "Eli", "@eli")));
        known.unsure = true;
        assert!(known.who().is_none());
        assert!(!known.arrived(who("", "Eli Z", "@eli")));
        // The id stays when an answer comes without one.
        assert_eq!(known.list, [who("1", "Eli Z", "@eli")]);
        assert!(known.arrived(who("2", "School", "@school")));
        assert!(known.arrived(who("1", "Eli", "@eli")));
        assert_eq!((known.here, known.list.len()), (Some(0), 2));
    }

    #[test]
    fn keeping_to_an_account_is_only_for_that_account() {
        let mut known = Known::default();
        assert!(!known.apart());
        known.arrived(who("1", "Eli", "@eli"));
        known.apart = known.here;
        assert!(known.apart());
        known.arrived(who("2", "School", "@school"));
        assert!(!known.apart());
    }

    #[test]
    fn the_usual_account_is_the_one_most_devices_use() {
        let theirs = |who: &Who, apart| Theirs { who: who.clone(), apart };
        let (home, school) = (who("1", "Eli", "@eli"), who("2", "School", "@school"));
        assert_eq!(most_used(&[theirs(&school, false), theirs(&home, false), theirs(&home, false)]), Some(home.clone()));
        assert_eq!(most_used(&[theirs(&school, true), theirs(&school, true), theirs(&home, false)]), Some(home));
        assert_eq!(most_used(&[theirs(&school, true)]), Some(school));
        assert_eq!(most_used(&[]), None);
    }

    #[test]
    fn what_a_device_tells_reads_back() {
        let theirs = Theirs { who: who("1", "Eli", "@eli"), apart: true };
        assert_eq!(Theirs::from_json(&theirs.to_json()), Some(theirs));
        assert_eq!(Theirs::from_json(&json!({})), None);
    }
}
