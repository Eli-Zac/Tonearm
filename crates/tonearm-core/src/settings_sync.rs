//! Keeps the settings both apps share, and the pins in Quick access, the same
//! on every device signed in to the Tonearm account.
//!
//! Each setting (and each pin) is one key on the server, and the newest
//! change to a key wins. This device remembers what it last agreed with the
//! server (`sync-state`), so a key whose local value differs from that is a
//! change made here since. A device that has never synced pulls first, so
//! joining an account takes its settings instead of overwriting them.

use crate::account;
use crate::library;
use crate::transition::Settings;
use crate::quick_access::QuickAccess;
use crate::store::{self, Reading};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Settings kept in the store under their own name, the same on desktop and
/// phone. Things about one device (close to tray, menu collapsed) stay out.
const KEYS: [&str; 22] = [
    // Which setup pages are done (`onboarding`).
    crate::onboarding::KEY,
    // Whether AI assistants may control the account's devices.
    crate::settings::ASSISTANTS,
    "crossfade",
    "crossfade-manual",
    "crossfade-mode",
    "levelling",
    "translate",
    "cover-choices",
    "music-videos",
    "video-lyrics",
    "cover-pulse",
    crate::settings::MOVING_PAGES,
    crate::season::KEY,
    "cast-lyrics",
    "cast-cover",
    "cast-titles",
    "cast-queue",
    // What stealth mode hides and when it turns off (`stealth::config`).
    "stealth",
    crate::settings::DEV_STATUS[0].0,
    crate::settings::DEV_STATUS[1].0,
    crate::settings::DEV_STATUS[2].0,
    crate::settings::DEV_STATUS[3].0,
];
/// Settings kept inside the services settings (with keys and sign-ins that
/// never sync): the account key, and the field it is.
const SERVICE_KEYS: [(&str, &str); 3] = [
    ("discord-status", "discord_status"),
    ("discord-party-button", "discord_party_button"),
    ("discord-plays", "discord_plays"),
];

fn service_field<'a>(settings: &'a mut crate::services::Settings, field: &str) -> Option<&'a mut String> {
    match field {
        "discord_status" => Some(&mut settings.discord_status),
        "discord_party_button" => Some(&mut settings.discord_party_button),
        "discord_plays" => Some(&mut settings.discord_plays),
        _ => None,
    }
}

/// A pin is the key `pin/<page id>` holding the item as JSON.
const PIN: &str = "pin/";
/// Quick access's order and folders (`QuickAccess::layout`), one key of
/// their own: versions before folders rewrite pins without them, and never
/// touch a key they don't know.
const LAYOUT: &str = "quick-access-layout";
/// A transition chosen by hand is `transition/<from video id>/<to video id>`
/// holding its settings as JSON. Back to Auto deletes it.
const TRANSITION: &str = "transition/";
/// A playlist with mix mode on is `mix/<playlist id>` (without "VL").
const MIX: &str = "mix/";
/// When a playlist, album or artist was last played is `played/<page id>`
/// (without "VL"), in unix seconds.
const PLAYED: &str = "played/";
const STATE: &str = "sync-state";
/// What the account signed out of last had agreed with this device.
const LEFT: &str = "sync-left";
/// The most changes the server takes in one request.
const CHANGES_PER_CALL: usize = 100;

static LOCK: Mutex<()> = Mutex::new(());

/// Where this device and the server last agreed.
#[derive(Default)]
struct State {
    since: i64,
    base: BTreeMap<String, String>,
    /// The library file agreed on (`library::Kept::id`); 0 when not known.
    library: i32,
}

fn load_state() -> Option<State> {
    let value: Value = serde_json::from_str(&store::load(STATE)?).ok()?;
    Some(State {
        since: value["since"].as_i64().unwrap_or(0),
        base: value["base"]
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        library: value["library"].as_i64().unwrap_or(0) as i32,
    })
}

fn state_text(state: &State) -> String {
    json!({ "since": state.since, "base": state.base, "library": state.library }).to_string()
}

/// The keys whose place on this device couldn't be read just now. Missing
/// there says nothing: it must never reach the account as a deletion.
#[derive(Default)]
struct Unread {
    /// Left alone until they can be read again.
    later: Vec<&'static str>,
    /// Gone from this device: taken from the account again.
    lost: Vec<&'static str>,
}

impl Unread {
    fn now(library_agreed: i32, library: Option<i32>) -> Self {
        let mut unread = Unread::default();
        let mut note = |reading: Reading, keys: &[&'static str]| match reading {
            Reading::Fine => {}
            Reading::Later => unread.later.extend(keys),
            Reading::Lost => unread.lost.extend(keys),
        };
        KEYS.iter().for_each(|key| note(store::reading(key), &[key]));
        note(store::reading("services"), &SERVICE_KEYS.map(|(key, _)| key));
        note(QuickAccess::reading(), &[PIN, LAYOUT]);
        let library = match library {
            None => Reading::Later,
            Some(id) if library_agreed != 0 && library_agreed != id => Reading::Lost,
            Some(_) => Reading::Fine,
        };
        note(library, &[TRANSITION, MIX, PLAYED]);
        note(crate::youtube_account::reading(), &[crate::youtube_account::SYNCED]);
        crate::history::reading().into_iter().for_each(|reading| note(reading, &[crate::history::SYNCED]));
        unread
    }

    /// Whether a key is one of `keys`, or under one ending in "/".
    fn has(keys: &[&str], key: &str) -> bool {
        keys.iter().any(|k| if k.ends_with('/') { key.starts_with(k) } else { *k == key })
    }

    fn waits(&self, key: &str) -> bool {
        Self::has(&self.later, key)
    }

    /// Forgets what was agreed about lost keys, so the account's come back.
    /// Whether there was anything.
    fn forget_lost(&self, state: &mut State) -> bool {
        let before = state.base.len();
        // An empty layout only says none was agreed yet.
        state.base.retain(|key, value| value.is_empty() || !Self::has(&self.lost, key));
        let forgot = state.base.len() != before;
        if forgot {
            state.since = 0;
        }
        forgot
    }

    /// What changed here since it was agreed: a key's new value, or None for
    /// one removed.
    fn changes(&self, local: &BTreeMap<String, String>, base: &BTreeMap<String, String>) -> BTreeMap<String, Option<String>> {
        local
            .keys()
            .chain(base.keys())
            .filter(|key| local.get(*key) != base.get(*key) && !self.waits(key))
            // Lost isn't removed, and a lost layout's stand-in nobody chose.
            .filter(|key| !Self::has(&self.lost, key) || local.contains_key(*key) && *key != LAYOUT)
            // Never agreed: the account's layout is pulled first, so a device
            // new to it can't overwrite another's folders with none.
            .filter(|key| *key != LAYOUT || base.contains_key(LAYOUT))
            .map(|key| (key.clone(), local.get(key).cloned()))
            .collect()
    }
}

/// Forgets what was agreed, as signing out does, but notes what was the
/// account's, so another one signed in to here doesn't get it.
pub(crate) fn forget() {
    if let (Some(account), Some(state)) = (account::current(), load_state()) {
        store::save_soon(LEFT, &json!({ "account": account.account_id, "base": state.base }).to_string());
    }
    store::clear(STATE);
}

/// What on this device is still as the account signed out of had it, when
/// the one signed in to is another. Nothing for the same account.
fn left_by_another(left: Option<&str>, account_id: &str, local: &BTreeMap<String, String>) -> Vec<String> {
    let Some(left) = left.and_then(|t| serde_json::from_str::<Value>(t).ok()) else { return Vec::new() };
    if left["account"].as_str() == Some(account_id) {
        return Vec::new();
    }
    let Some(base) = left["base"].as_object() else { return Vec::new() };
    local.iter().filter(|(key, value)| base.get(*key).and_then(Value::as_str) == Some(value)).map(|(key, _)| key.clone()).collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Everything that syncs, as it is on this device.
fn read_local() -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for key in KEYS {
        if let Some(value) = store::load(key) {
            all.insert(key.to_string(), value);
        }
    }
    let mut services = crate::services::Settings::load();
    for (key, field) in SERVICE_KEYS {
        if let Some(value) = service_field(&mut services, field).filter(|v| !v.is_empty()) {
            all.insert(key.to_string(), value.clone());
        }
    }
    let pins = QuickAccess::load();
    for item in pins.items() {
        if let Some(id) = &item.browse_id {
            all.insert(format!("{PIN}{id}"), pins.pin_json(item).to_string());
        }
    }
    all.insert(LAYOUT.to_string(), pins.layout().to_string());
    if let Some(kept) = library::kept() {
        for (from, to, settings) in kept.transitions {
            all.insert(format!("{TRANSITION}{from}/{to}"), settings);
        }
        for id in kept.mixed {
            all.insert(format!("{MIX}{}", id.strip_prefix("VL").unwrap_or(&id)), "on".into());
        }
        for (id, at) in kept.played {
            all.insert(format!("{PLAYED}{id}"), at.to_string());
        }
    }
    all.extend(crate::youtube_account::synced());
    all.extend(crate::history::synced());
    all
}

/// Puts the server's value for `key` on this device (None removes it).
fn write_local(key: &str, value: Option<&str>) {
    if let Some(id) = key.strip_prefix(PIN) {
        let mut list = QuickAccess::load();
        match value.and_then(|v| serde_json::from_str::<Value>(v).ok()) {
            // Its folder comes with the layout.
            Some(json) => list.put_synced(&json),
            None => list.remove(id),
        }
        QuickAccess::save(list.serialize());
    } else if key == LAYOUT {
        if let Some(layout) = value.and_then(|v| serde_json::from_str::<Value>(v).ok()) {
            let mut list = QuickAccess::load();
            list.apply_layout(&layout);
            QuickAccess::save(list.serialize());
        }
    } else if let Some((from, to)) = key.strip_prefix(TRANSITION).and_then(|pair| pair.split_once('/')) {
        // Settings this version can't read (from a newer one) are left alone.
        match value.map(Settings::from_json) {
            Some(Some(settings)) => library::set_transition(from, to, Some(settings)),
            Some(None) => {}
            None => library::set_transition(from, to, None),
        }
    } else if let Some(id) = key.strip_prefix(MIX) {
        // Both forms, as each app looks a playlist up by its own.
        match value {
            Some(_) => {
                library::set_playlist_mix(id, true);
                // Not for a page of the app's own, as the desktop's Downloads.
                if !id.contains(':') {
                    library::set_playlist_mix(&format!("VL{id}"), true);
                }
            }
            None => library::set_playlist_mix(id, false),
        }
    } else if let Some(id) = key.strip_prefix(PLAYED) {
        match value {
            Some(at) => {
                if let Ok(at) = at.parse() {
                    library::set_page_played(id, Some(at));
                }
            }
            None => library::forget_page_played(id),
        }
    } else if let Some(device) = key.strip_prefix(crate::youtube_account::SYNCED) {
        crate::youtube_account::take_synced(device, value);
    } else if let Some(device) = key.strip_prefix(crate::history::SYNCED) {
        crate::history::take_synced(device, value);
    } else if let Some((_, field)) = SERVICE_KEYS.iter().find(|(k, _)| *k == key) {
        let mut services = crate::services::Settings::load();
        if let Some(slot) = service_field(&mut services, field) {
            *slot = value.unwrap_or("").to_string();
            let _ = services.save();
        }
    } else if key == crate::onboarding::KEY {
        crate::onboarding::take_synced(value.unwrap_or_default());
    } else if KEYS.contains(&key) {
        // A sync that turns crossfade off keeps the length it had here.
        let crossfade = key == "crossfade";
        if crossfade {
            crate::settings::keep_crossfade();
        }
        match value {
            Some(v) => {
                store::save_soon(key, v);
            }
            None => store::clear(key),
        }
        if crossfade {
            crate::settings::keep_crossfade();
        }
        crate::settings::reread(key);
    }
}

/// What the server answers about a key.
struct Remote {
    key: String,
    value: Option<String>,
    updated: i64,
}

fn remotes(answer: &Value) -> Vec<Remote> {
    answer["settings"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    Some(Remote {
                        key: e["key"].as_str()?.to_string(),
                        value: e["value"].as_str().map(str::to_string),
                        updated: e["updated"].as_i64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Makes this device's settings and the account's the same. Returns the keys
/// that changed here, so the app can reload what it shows ("pin/..." for pins).
/// Safe to call from any thread; calls run one after another.
pub fn sync() -> Result<Vec<String>, String> {
    let had_layout = load_state().is_some_and(|s| s.base.contains_key(LAYOUT));
    let mut changed = sync_once()?;
    if !had_layout {
        changed.extend(sync_once()?);
    }
    // Only once the account's switch is known to be missing, so another
    // device turning it off isn't overruled. Sent at once.
    if crate::settings::adopt_assistants_switch() {
        changed.push(crate::settings::ASSISTANTS.to_string());
        changed.extend(sync_once()?);
        changed.sort();
        changed.dedup();
    }
    // A mix dragged on an older version comes without its exact times.
    if changed.iter().any(|k| k.starts_with(TRANSITION)) {
        library::freeze_saved_mixes();
    }
    Ok(changed)
}

fn sync_once() -> Result<Vec<String>, String> {
    let token = account::token().ok_or("Not signed in")?;
    account::follow_move();
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed: Vec<String> = Vec::new();

    let first = load_state();
    let mut state = first.unwrap_or_default();
    let first = state.since == 0 && state.base.is_empty();
    let library = library::kept().map(|kept| kept.id);
    let unread = Unread::now(state.library, library);
    let forgot = unread.forget_lost(&mut state);
    state.library = library.unwrap_or(state.library);
    if forgot {
        eprintln!("settings sync: {:?} could not be read, taken from the account again", unread.lost);
        // On disk before anything comes back: stopped halfway, what isn't
        // back yet would look removed.
        store::save(STATE, &state_text(&state))?;
    }

    // Apply server entries here, remembering each as agreed. The layout
    // last, so it finds the pins it orders.
    let mut apply = |state: &mut State, mut entries: Vec<Remote>| {
        entries.sort_by_key(|r| r.key == LAYOUT);
        for remote in entries {
            if unread.waits(&remote.key) {
                continue;
            }
            if state.base.get(&remote.key) == remote.value.as_ref() && !first {
                continue;
            }
            // A new device keeps what it has when the account has deleted it.
            if first && remote.value.is_none() {
                continue;
            }
            let local = read_local();
            if local.get(&remote.key) != remote.value.as_ref() {
                write_local(&remote.key, remote.value.as_deref());
                changed.push(remote.key.clone());
            }
            match remote.value {
                Some(_) => {
                    // What it reads back as, which can differ in form from what was sent.
                    if let Some(v) = read_local().remove(&remote.key) {
                        state.base.insert(remote.key, v);
                    }
                }
                None => {
                    state.base.remove(&remote.key);
                }
            }
        }
    };

    // Pull what changed elsewhere first: a device that was away never sends
    // its old copy of a key over a newer one it hasn't seen, as a laptop's
    // Quick access without folders once did over folders made elsewhere.
    // A key changed both here and elsewhere takes the other device's.
    let answer = account::call("GET", &format!("/v1/settings?since={}", state.since), Some(&token), None)?;
    let account_id = account::current().map(|a| a.account_id).unwrap_or_default();
    // Another account's pins, mixes and plays go: it keeps them itself.
    let theirs = if first { left_by_another(store::load(LEFT).as_deref(), &account_id, &read_local()) } else { Vec::new() };
    let gone: Vec<&String> = theirs.iter().filter(|key| Unread::has(&[PIN, TRANSITION, MIX, PLAYED], key)).collect();
    for key in &gone {
        write_local(key, None);
    }
    apply(&mut state, remotes(&answer));
    state.since = answer["now"].as_i64().unwrap_or(state.since);

    // Push what changed here. Another account's settings stay on this
    // device, but don't go up as changes of this one's.
    let mut local = read_local();
    for key in theirs.iter().filter(|key| *key != LAYOUT) {
        if let (Some(value), None) = (local.get(key), state.base.get(key)) {
            state.base.insert(key.clone(), value.clone());
        }
    }
    local.extend(crate::history::opened_here());
    // By the server's clock: a change made with this device's clock behind
    // would lose to the value it replaces.
    let now = answer["now"].as_i64().unwrap_or_else(now_ms);
    let mut unread_now = Unread::now(state.library, library::kept().map(|kept| kept.id));
    unread_now.later.extend(&unread.later);
    let mut sent = unread_now.changes(&local, &state.base);
    if sent.values().any(Option::is_none) {
        // Nothing is taken from the account on the word of one reading.
        let again = read_local();
        sent.retain(|key, value| value.is_some() || !again.contains_key(key));
    }
    // In batches the server takes; each one's answer is settled as it comes.
    let batches: Vec<Vec<(&String, &Option<String>)>> =
        sent.iter().collect::<Vec<_>>().chunks(CHANGES_PER_CALL).map(<[_]>::to_vec).collect();
    for batch in batches {
        let changes: Vec<Value> = batch
            .iter()
            .map(|(key, value)| json!({ "key": key, "value": value, "updated": now }))
            .collect();
        // One refused (the account full, say) stops the pushing: what
        // wasn't sent goes again next time.
        let answer = match account::call("PUT", "/v1/settings", Some(&token), Some(json!({ "changes": changes }))) {
            Ok(answer) => answer,
            Err(e) => {
                eprintln!("settings sync: {e}");
                break;
            }
        };
        for remote in remotes(&answer) {
            let ours = sent.get(&remote.key);
            if ours == Some(&remote.value) && remote.updated >= now {
                // Ours stands.
                match remote.value {
                    Some(v) => state.base.insert(remote.key, v),
                    None => state.base.remove(&remote.key),
                };
            } else if ours.is_some() {
                // Someone else's change to the key is newer: theirs wins.
                state.base.remove(&remote.key);
                apply(&mut state, vec![remote]);
            }
        }
    }

    // The account had no layout: this device's goes up next time.
    state.base.entry(LAYOUT.to_string()).or_default();

    if !unread_now.later.is_empty() {
        // What came for them was passed over: everything is asked for again.
        state.since = 0;
    }
    store::save_soon(STATE, &state_text(&state));
    store::clear(LEFT);
    changed.extend(gone.into_iter().cloned());
    changed.sort();
    changed.dedup();
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        let list = remotes(&json!({"settings": [
            {"key": "crossfade", "value": "4", "updated": 7},
            {"key": "levelling", "value": null, "updated": 9}
        ]}));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].value.as_deref(), Some("4"));
        assert_eq!(list[1].value, None);
        assert_eq!(list[1].updated, 9);
    }

    fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// A file that couldn't be read once deleted its pins and mixes from the
    /// account, and so from every device.
    #[test]
    fn what_cannot_be_read_is_never_removed_from_the_account() {
        let base = map(&[("pin/a", "{}"), (LAYOUT, "[a]"), ("mix/p", "on"), ("crossfade", "4"), ("levelling", "1")]);
        let local = map(&[(LAYOUT, "[]"), ("crossfade", "6")]);
        // All read well: what is missing was removed here.
        let sent = Unread::default().changes(&local, &base);
        assert_eq!(sent.len(), 5);
        assert_eq!(sent["pin/a"], None);

        for unread in [
            Unread { later: vec![PIN, LAYOUT, MIX], lost: vec![] },
            Unread { later: vec![], lost: vec![PIN, LAYOUT, MIX] },
        ] {
            let sent = unread.changes(&local, &base);
            assert_eq!(sent.keys().collect::<Vec<_>>(), ["crossfade", "levelling"], "{:?}", unread.lost);
        }
    }

    #[test]
    fn what_was_lost_is_asked_for_again() {
        let base = map(&[("pin/a", "{}"), (LAYOUT, "[a]"), ("mix/p", "on")]);
        let mut state = State { since: 9, base, library: 1 };
        let unread = Unread { later: vec![MIX], lost: vec![PIN, LAYOUT] };
        assert!(unread.forget_lost(&mut state));
        assert_eq!((state.since, state.base.keys().collect::<Vec<_>>()), (0, vec![&"mix/p".to_string()]));
        // With nothing agreed about them there is nothing to ask for.
        state = State { since: 9, base: map(&[(LAYOUT, "")]), library: 1 };
        assert!(!unread.forget_lost(&mut state));
        assert_eq!(state.since, 9);
    }

    #[test]
    fn another_accounts_things_are_told_from_ones_own() {
        let left = json!({ "account": "a", "base": { "pin/x": "{}", "translate": "de", "levelling": "1" } }).to_string();
        // Pinned, and a setting changed, after signing out: whoever signs in next made those.
        let local = map(&[("pin/x", "{}"), ("pin/new", "{}"), ("translate", "de"), ("levelling", "0")]);
        assert_eq!(left_by_another(Some(&left), "b", &local), ["pin/x", "translate"]);
        assert!(left_by_another(Some(&left), "a", &local).is_empty());
        assert!(left_by_another(None, "b", &local).is_empty());
    }

    #[test]
    fn a_new_library_file_is_a_lost_one() {
        assert!(Unread::now(7, Some(8)).lost.contains(&MIX));
        assert!(Unread::now(7, None).later.contains(&MIX));
        for unread in [Unread::now(7, Some(7)), Unread::now(0, Some(7))] {
            assert!(!Unread::has(&unread.lost, "mix/p") && !unread.waits("mix/p"));
        }
    }
}
