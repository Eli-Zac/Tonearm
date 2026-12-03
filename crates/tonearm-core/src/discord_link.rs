//! Discord presence through the Tonearm account. The account links its
//! Discord once (Discord's own sign-in in a browser, finished by the account
//! server), and from then on whichever of its devices plays sends what it
//! plays to the server, which sets it on Discord. No Discord app has to run
//! anywhere. The server side is `server/src/discord.ts`.
//!
//! A device that isn't signed in to the account, or whose account has no
//! Discord link, shows presence through a Discord app on the device as
//! before (`services.rs`).

use crate::{account, store};
use serde_json::{json, Value};

/// Whether the account has Discord linked, and as whom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub linked: bool,
    /// The Discord account's name, for "Linked as ...". Empty when not linked.
    pub username: String,
}

const KEY: &str = "discord-link";

/// What this device last heard about the link, without asking the server.
/// Not linked while this device isn't signed in to the account.
pub fn cached() -> Link {
    if account::current().is_none() {
        return Link::default();
    }
    store::load(KEY)
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|v| Link {
            linked: v["linked"].as_bool().unwrap_or(false),
            username: v["username"].as_str().unwrap_or_default().to_string(),
        })
        .unwrap_or_default()
}

/// Presence goes through the account rather than a Discord app here.
pub fn linked() -> bool {
    cached().linked
}

fn keep(link: &Link) {
    let _ = store::save(KEY, &json!({ "linked": link.linked, "username": link.username }).to_string());
}

/// Forgets the link here, as when this device signs out of the account.
pub(crate) fn forget() {
    store::clear(KEY);
}

/// Asks the server whether the account has Discord linked, and remembers it.
/// Not linked (and no error) while this device isn't signed in.
pub fn refresh() -> Result<Link, String> {
    let Some(token) = account::token() else {
        forget();
        return Ok(Link::default());
    };
    let answer = account::call("GET", "/v1/discord", Some(&token), None)?;
    let link = Link {
        linked: answer["linked"].as_bool().unwrap_or(false),
        username: answer["username"].as_str().unwrap_or_default().to_string(),
    };
    keep(&link);
    Ok(link)
}

/// Starts linking: the Discord page to open in a browser. The link is made
/// when the user approves there; poll [`refresh`] until it says linked.
pub fn begin() -> Result<String, String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    let answer = account::call("POST", "/v1/discord/link", Some(&token), Some(json!({})))?;
    answer["url"].as_str().map(str::to_string).ok_or_else(|| "Unexpected answer from the server".to_string())
}

/// Unlinks Discord from the account, for every device. The server clears the
/// status and tells Discord to forget the sign-in.
pub fn unlink() -> Result<(), String> {
    let token = account::token().ok_or("Sign in to your Tonearm account first")?;
    account::call("DELETE", "/v1/discord", Some(&token), None)?;
    keep(&Link::default());
    Ok(())
}

/// What a device sends the server for its status.
pub(crate) fn presence_json(p: &crate::services::Presence) -> Value {
    json!({
        "title": p.title,
        "artist": p.artist,
        "album": p.album,
        "art": p.art,
        "start": p.start,
        "end": p.end,
        "display": p.display,
        "party": p.party,
        "plays": p.plays,
    })
}

/// How a status reached the server.
#[derive(Debug, PartialEq)]
pub(crate) enum Sent {
    /// Discord shows it (or it was cleared).
    Shown,
    /// The account has no Discord link any more: show presence locally.
    Unlinked,
    /// It didn't get through; try again later.
    Failed,
}

/// Sends this device's status (None: it stopped or paused) to the server.
pub(crate) fn send(presence: Option<&crate::services::Presence>) -> Sent {
    let Some(token) = account::token() else { return Sent::Unlinked };
    let body = json!({ "presence": presence.map(presence_json) });
    match account::call("PUT", "/v1/discord/presence", Some(&token), Some(body)) {
        Ok(answer) if answer["linked"].as_bool() == Some(false) => {
            keep(&Link::default());
            Sent::Unlinked
        }
        Ok(_) => Sent::Shown,
        Err(message) => {
            eprintln!("discord through the account: {message}");
            if account::current().is_none() {
                Sent::Unlinked
            } else {
                Sent::Failed
            }
        }
    }
}
