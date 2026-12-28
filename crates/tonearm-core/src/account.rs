//! A Tonearm account: sign in with an emailed code, see and remove this
//! account's devices. The server is `server/` in this repository.
//!
//! The server's address is one constant here, `DEFAULT_SERVER`. A server that
//! moves says so in `GET /v1/config`, and every app that talks to it after
//! that follows; `TONEARM_ACCOUNT_SERVER` points a test copy elsewhere.

use crate::innertube::agent;
use crate::store;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_SERVER: &str = "https://api.tonearm.eli-zac.dev";

/// An error, written to follow another's colon, as a sentence of its own.
pub fn sentence(error: &str) -> String {
    let mut letters = error.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Where the account server is: the environment's choice, else the address
/// the server last gave, else `DEFAULT_SERVER`.
pub fn server() -> String {
    if let Ok(url) = std::env::var("TONEARM_ACCOUNT_SERVER") {
        return url.trim_end_matches('/').to_string();
    }
    store::load("account-server")
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| url.starts_with("https://"))
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

/// Who this device is signed in as.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub email: String,
    pub account_id: String,
    pub device_id: String,
}

/// One of the account's devices.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// "phone", "tablet" or "computer".
    pub kind: String,
    /// Make and model, as the device gave it. Empty when unknown.
    pub model: String,
    /// Milliseconds since 1970.
    pub created: i64,
    pub last_seen: i64,
    /// This device.
    pub current: bool,
}

/// The account this device is signed in to, if any.
pub fn current() -> Option<Account> {
    let value: Value = serde_json::from_str(&store::load("account")?).ok()?;
    store::load("account-token").filter(|t| !t.is_empty())?;
    Some(Account {
        email: value["email"].as_str()?.to_string(),
        account_id: value["account_id"].as_str()?.to_string(),
        device_id: value["device_id"].as_str()?.to_string(),
    })
}

/// What an app knows about the device it runs on and the core can't: its name
/// and model. The Android app gives them at start (`Build`); a computer's are
/// read from Windows.
static DEVICE: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();

/// Tells the core this device's name and model, as the account's list shows
/// them. Call once, before signing in. Later calls change nothing.
pub fn set_device(name: &str, model: &str) {
    let _ = DEVICE.set((name.trim().to_string(), model.trim().to_string()));
}

/// The app's version, as its releases name it ("0.25.1"). The app gives it
/// at start; the account server's dashboard shows it for each device.
static APP_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Tells the core the app's version. Call once, at start.
pub fn set_app_version(version: &str) {
    let _ = APP_VERSION.set(version.trim().trim_start_matches('v').to_string());
}

/// The `x-tonearm-client` header: this device's system and app version.
fn client_header() -> Option<String> {
    let version = APP_VERSION.get().filter(|v| !v.is_empty())?;
    let system = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    Some(format!("{system} {version}"))
}

/// "phone" or "computer", for the list's icon.
pub fn device_kind() -> &'static str {
    if cfg!(target_os = "android") { "phone" } else { "computer" }
}

/// A short name for this device in the account's list.
pub fn device_name() -> String {
    if let Some((name, _)) = DEVICE.get().filter(|(name, _)| !name.is_empty()) {
        return name.clone();
    }
    if cfg!(target_os = "android") {
        return "Phone".to_string();
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "Computer".to_string())
}

/// This device's make and model ("Samsung SM-S908E", "LENOVO 82JW"), or empty
/// when it can't be found.
pub fn device_model() -> String {
    if let Some((_, model)) = DEVICE.get().filter(|(_, model)| !model.is_empty()) {
        return model.clone();
    }
    #[cfg(windows)]
    {
        static MODEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        return MODEL.get_or_init(windows_model).clone();
    }
    #[cfg(not(windows))]
    String::new()
}

/// The computer's maker and model from its BIOS entry in the registry.
#[cfg(windows)]
fn windows_model() -> String {
    use std::os::windows::process::CommandExt;
    let read = |name: &str| -> String {
        std::process::Command::new("reg")
            .args(["query", r"HKLM\HARDWARE\DESCRIPTION\System\BIOS", "/v", name])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.split_once("REG_SZ").map(|(_, value)| value.trim().to_string()))
            })
            .unwrap_or_default()
    };
    let (maker, model) = (read("SystemManufacturer"), read("SystemProductName"));
    // Boards that never filled these in say so.
    let junk = |text: &str| {
        let lower = text.to_lowercase();
        text.is_empty() || lower.contains("o.e.m") || lower.contains("system product") || lower.contains("system manufacturer")
    };
    match (junk(&maker), junk(&model)) {
        (_, true) => String::new(),
        (true, false) => model,
        (false, false) if model.to_lowercase().starts_with(&maker.to_lowercase()) => model,
        (false, false) => format!("{maker} {model}"),
    }
}

/// What the server is told about this device when it signs in.
fn device_json(device: &str) -> Value {
    let name = if device.trim().is_empty() { device_name() } else { device.trim().to_string() };
    json!({ "device": name, "kind": device_kind(), "model": device_model() })
}

/// Asks for a sign-in code to be emailed.
pub fn request_code(email: &str) -> Result<(), String> {
    let email = email.trim();
    let sent = call("POST", "/v1/auth/code", None, Some(json!({ "email": email }))).map(|_| ());
    // Refused for one just sent, whose answer may have been lost: it is in
    // the mail all the same.
    if sent.as_ref().err().is_none_or(|why| why.contains("a code was just sent")) {
        store::save_soon(CODE_SENT, &format!("{} {email}", crate::party::now_ms()));
    }
    sent
}

const CODE_SENT: &str = "code-sent";

/// The address a sign-in code was sent to, while it still works: the page
/// left or the app closed meanwhile, its box for the code shows again.
pub fn code_waiting() -> Option<String> {
    let kept = store::load(CODE_SENT)?;
    sent_lately(&kept, crate::party::now_ms()).map(str::to_string)
}

fn sent_lately(kept: &str, now: u64) -> Option<&str> {
    let (at, email) = kept.split_once(' ')?;
    (now.abs_diff(at.parse().ok()?) < 10 * 60_000).then_some(email)
}

/// Swaps the emailed code for this device's sign-in. `device` names it in the
/// account's list (`device_name()` if empty).
pub fn sign_in(email: &str, code: &str, device: &str) -> Result<Account, String> {
    let mut body = device_json(device);
    body["email"] = json!(email.trim());
    body["code"] = json!(code.trim());
    keep(&call("POST", "/v1/auth/verify", None, Some(body))?)
}

/// A code for a new device to join this account with, shown as `XXXX-XXXX`
/// (and as a QR code by the apps). Works once, for `expires_in` seconds.
pub struct PairCode {
    pub code: String,
    pub expires_in: u32,
}

/// Makes a pairing code. This device must be signed in.
pub fn pair_start() -> Result<PairCode, String> {
    let token = store::load("account-token").ok_or("Not signed in")?;
    let answer = call("POST", "/v1/pair/start", Some(&token), Some(json!({})))?;
    Ok(PairCode {
        code: answer["code"].as_str().ok_or("Unexpected answer from the server")?.to_string(),
        expires_in: answer["expires_in"].as_u64().unwrap_or(300) as u32,
    })
}

/// Joins an account with a code another device made, typed or scanned.
pub fn pair_claim(code: &str, device: &str) -> Result<Account, String> {
    let mut body = device_json(device);
    body["code"] = json!(code.trim());
    keep(&call("POST", "/v1/pair/claim", None, Some(body))?)
}

/// A QR code as rows of modules, `size` by `size`, true where dark. The
/// apps draw it; they add the blank border themselves.
#[derive(Clone, Debug, PartialEq)]
pub struct Qr {
    pub size: usize,
    pub dark: Vec<bool>,
}

/// The QR code for a pairing code: what a phone scans to join without typing.
pub fn pair_qr(code: &str) -> Option<Qr> {
    let code = qrcode::QrCode::new(format!("tonearm://pair?code={}", code.trim()).as_bytes()).ok()?;
    Some(Qr {
        size: code.width(),
        dark: code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect(),
    })
}

/// The pairing code in what a scan read: the `tonearm://pair?code=` link a
/// QR code carries, or a bare code. None for anything else.
pub fn pair_code_from_scan(text: &str) -> Option<String> {
    let text = text.trim();
    let code = match text.split_once("code=") {
        Some((head, code)) if head.starts_with("tonearm://pair") => code.split('&').next()?,
        _ if !text.contains("://") => text,
        _ => return None,
    };
    let clean: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    (clean.len() == 8).then(|| format!("{}-{}", &clean[..4], &clean[4..]))
}

/// Saves a sign-in the server gave.
fn keep(answer: &Value) -> Result<Account, String> {
    let text = |key: &str| answer[key].as_str().map(str::to_string).ok_or("Unexpected answer from the server");
    let account = Account {
        email: text("email")?,
        account_id: text("account_id")?,
        device_id: text("device_id")?,
    };
    store::save("account-token", &text("token")?)?;
    store::clear(CODE_SENT);
    store::save(
        "account",
        &json!({ "email": account.email, "account_id": account.account_id, "device_id": account.device_id }).to_string(),
    )?;
    crate::onboarding::set_without_account(false);
    Ok(account)
}

/// Signs this device out, here and at the server (which can fail silently:
/// being signed out here is what matters).
pub fn sign_out() {
    if let Some(token) = store::load("account-token") {
        let _ = call("POST", "/v1/auth/logout", Some(&token), Some(json!({})));
    }
    forget();
}

/// The account's devices, this one marked.
pub fn devices() -> Result<Vec<Device>, String> {
    let token = store::load("account-token").ok_or("Not signed in")?;
    follow_move();
    let answer = call("GET", "/v1/devices", Some(&token), None)?;
    let current = answer["current"].as_str().unwrap_or_default().to_string();
    let devices: Vec<Device> = answer["devices"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|d| {
                    let id = d["id"].as_str()?.to_string();
                    Some(Device {
                        current: id == current,
                        id,
                        name: d["name"].as_str().unwrap_or("Device").to_string(),
                        kind: d["kind"].as_str().unwrap_or("computer").to_string(),
                        model: d["model"].as_str().unwrap_or_default().to_string(),
                        created: d["created"].as_i64().unwrap_or(0),
                        last_seen: d["last_seen"].as_i64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if !devices.is_empty() {
        let ids: Vec<&str> = devices.iter().map(|d| d.id.as_str()).collect();
        crate::youtube_account::keep_devices(&ids);
        crate::history::keep_devices(&ids);
    }
    Ok(devices)
}

/// Signs another device out of the account. Removing this one signs it out.
pub fn remove_device(id: &str) -> Result<(), String> {
    let token = store::load("account-token").ok_or("Not signed in")?;
    call("DELETE", &format!("/v1/devices/{id}"), Some(&token), None)?;
    if current().is_some_and(|a| a.device_id == id) {
        forget();
    }
    Ok(())
}

/// An AI assistant connected to the account through the cloud
/// (docs/assistants-cloud.md).
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectedAssistant {
    pub id: String,
    /// The name it registered with, such as "Claude".
    pub name: String,
    /// When it was connected and last used, ms (last used to the hour).
    pub created: i64,
    pub last_used: i64,
}

/// The assistants connected to the account, oldest first.
pub fn assistants() -> Result<Vec<ConnectedAssistant>, String> {
    let token = token().ok_or("Not signed in")?;
    let answer = call("GET", "/v1/assistants", Some(&token), None)?;
    Ok(answer["assistants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(ConnectedAssistant {
                id: a["id"].as_str()?.to_string(),
                name: a["name"].as_str().unwrap_or("AI assistant").to_string(),
                created: a["created"].as_i64().unwrap_or(0),
                last_used: a["last_used"].as_i64().unwrap_or(0),
            })
        })
        .collect())
}

/// Disconnects an assistant: it has to sign in again to control Tonearm.
pub fn disconnect_assistant(id: &str) -> Result<(), String> {
    let token = token().ok_or("Not signed in")?;
    call("DELETE", &format!("/v1/assistants/{id}"), Some(&token), None)?;
    Ok(())
}

/// The sign-in token, for the other account calls (settings sync).
pub(crate) fn token() -> Option<String> {
    store::load("account-token").filter(|t| !t.is_empty())
}

/// An authorised or open call to the server, answering its JSON. A 401 on an
/// authorised call means the account dropped this device: sign out here too.
pub(crate) fn call(method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, String> {
    call_coded(method, path, token, body).map_err(|(_, message)| message)
}

/// `call`, with the server's status code kept on a failure: 0 when the
/// server couldn't be reached.
pub(crate) fn call_coded(method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, (u16, String)> {
    let url = format!("{}{path}", server());
    let send = || {
        let mut request = agent(Duration::from_secs(20)).request(method, &url);
        if let Some(token) = token {
            request = request.set("authorization", &format!("Bearer {token}"));
        }
        if let Some(client) = client_header() {
            request = request.set("x-tonearm-client", &client);
        }
        match &body {
            Some(body) => request.send_json(body.clone()),
            None => request.call(),
        }
    };
    let mut result = send();
    // A phone's connection waking from sleep often drops the first request:
    // a read is tried once more after a moment before it counts as failed.
    // (Only a read: a change might have gone through.)
    if method == "GET" && matches!(result, Err(ureq::Error::Transport(_))) {
        std::thread::sleep(Duration::from_millis(1500));
        result = send();
    }
    if let Ok(answer) | Err(ureq::Error::Status(_, answer)) = &result {
        crate::season::note_time(answer);
    }
    note_health(result.as_ref().err());
    match result {
        Ok(response) => response.into_json::<Value>().map_err(|e| (0, e.to_string())),
        Err(ureq::Error::Status(code, response)) => {
            if code == 401 && token.is_some() {
                forget();
            }
            let message = response
                .into_json::<Value>()
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string));
            Err((code, sentence(&message.unwrap_or_else(|| format!("The server answered {code}")))))
        }
        Err(e) => Err((0, format!("Couldn't reach the Tonearm server: {e}"))),
    }
}

/// A number from 0 to 1, for waits that shouldn't all end together.
pub(crate) fn chance() -> f32 {
    use std::hash::{BuildHasher, Hasher};
    (std::hash::RandomState::new().build_hasher().finish() % 1000) as f32 / 1000.0
}

/// How long the server is left alone, and until when.
static RESTING: Mutex<Option<(Duration, Instant)>> = Mutex::new(None);

/// A server over its limit or failing is left alone for a while, longer
/// each time.
fn note_health(failed: Option<&ureq::Error>) {
    let mut resting = RESTING.lock().unwrap_or_else(|e| e.into_inner());
    *resting = match failed {
        Some(ureq::Error::Status(429 | 500.., _)) => {
            let wait = resting.map_or(Duration::from_secs(60), |(wait, _)| (wait * 2).min(Duration::from_secs(900)));
            Some((wait, Instant::now() + wait))
        }
        Some(ureq::Error::Transport(_)) => *resting,
        _ => None,
    };
}

/// Whether to hold off what is asked for only by the clock, not by a person.
pub fn resting() -> bool {
    RESTING.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(_, until)| Instant::now() < until)
}

/// Forgets the account here only.
fn forget() {
    // First, as it notes whose settings these were.
    crate::settings_sync::forget();
    store::clear("account-token");
    store::clear("account");
    crate::youtube_account::forget_devices();
    crate::history::forget_devices();
    crate::friends::forget_you();
    crate::listening::forget();
    crate::discord_link::forget();
}

/// Whether an hour has gone by since `asked`, which then is now.
pub fn hourly(asked: &Mutex<Option<Instant>>) -> bool {
    let mut asked = asked.lock().unwrap_or_else(|e| e.into_inner());
    let due = asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(3600));
    if due {
        *asked = Some(Instant::now());
    }
    due
}

/// If the server says it lives elsewhere now, remembers that.
pub(crate) fn follow_move() {
    static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
    if !hourly(&ASKED) {
        return;
    }
    let Ok(config) = call("GET", "/v1/config", None, None) else { return };
    let Some(host) = config["host"].as_str() else { return };
    let url = format!("https://{}", host.trim_matches('/'));
    let valid = host.contains('.') && !host.contains(['/', ' ', '@', ':']);
    if valid && url != server() {
        let _ = store::save("account-server", &url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_waits_for_ten_minutes() {
        assert_eq!(sent_lately("1000000 me@example.com", 1_300_000), Some("me@example.com"));
        assert_eq!(sent_lately("1000000 me@example.com", 1_600_001), None);
        assert_eq!(sent_lately("", 5), None);
    }

    #[test]
    fn the_server_defaults_to_the_constant() {
        if std::env::var("TONEARM_ACCOUNT_SERVER").is_err() {
            assert!(server().starts_with("https://"));
        }
    }

    #[test]
    fn a_scan_gives_the_pairing_code() {
        assert_eq!(pair_code_from_scan("tonearm://pair?code=TG2G-P6SE").as_deref(), Some("TG2G-P6SE"));
        assert_eq!(pair_code_from_scan(" tg2gp6se ").as_deref(), Some("TG2G-P6SE"));
        assert_eq!(pair_code_from_scan("https://example.com/?code=TG2GP6SE"), None);
        assert_eq!(pair_code_from_scan("tonearm://pair?code=short"), None);
    }

    #[test]
    fn a_pairing_qr_is_square() {
        let qr = pair_qr("TG2G-P6SE").unwrap();
        assert_eq!(qr.dark.len(), qr.size * qr.size);
        assert!(qr.dark.iter().any(|&d| d) && qr.dark.iter().any(|&d| !d));
    }

    #[test]
    fn a_device_name_says_what_it_is() {
        assert!(!device_name().is_empty());
        assert!(["phone", "computer"].contains(&device_kind()));
    }
}
