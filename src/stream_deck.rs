//! A Stream Deck controlling Tonearm: the open Tonearm's side of it.
//!
//! The Stream Deck app runs our plugin, a copy of Tonearm with no window
//! (`stream_deck_plugin`), which connects here over a `LocalLink` and stays
//! connected. Both ends write a JSON message a line. The plugin says what a
//! key asked for; here says what plays, whenever that changes.
//!
//! The plugin is put in the Stream Deck app from Settings, and replaced when
//! it turns out to be another version than the Tonearm it connects to.

use crate::innertube::model::{Item, Kind};
use crate::innertube::Client;
use crate::local_link::{copy_app_to, LocalLink};
use crate::menu::Then;
use crate::stream_deck_plugin::ACTIONS;
use crate::{assistants::ask, on_ui, store, App, ToastIcon};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tonearm_core::dj::live;
use tonearm_core::queue::Step;

/// Where the open Tonearm listens, and the key to it.
pub const LINK: &str = "stream-deck-link";
/// The Tonearm a key opens when none is.
pub const APP: &str = "stream-deck-app";
const SWITCH: &str = "stream-deck";
/// The plugin's id, and the start of its keys'.
pub const ID: &str = "app.tonearm.deck";
/// In the plugin's folder: which Tonearm it is a copy of.
pub const COPY_OF: &str = "copy-of.txt";
const EXE: &str = "tonearm-deck.exe";
/// How often what plays is compared with what the keys were told.
const LOOK: Duration = Duration::from_millis(250);

/// This computer's own, as the deck is plugged into it.
pub fn is_on() -> bool {
    store::load_switch(SWITCH, false)
}

/// The Stream Deck app's folder, if it is on this computer.
fn deck_folder() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("Elgato").join("StreamDeck")).filter(|folder| folder.is_dir())
}

/// Our plugin's folder in the Stream Deck app, once it is added.
fn plugin_folder() -> Option<PathBuf> {
    Some(deck_folder()?.join("Plugins").join(format!("{ID}.sdPlugin"))).filter(|folder| folder.join("manifest.json").is_file())
}

/// Tells this Tonearm from any other build.
fn this_app() -> Result<String, String> {
    let about = std::env::current_exe().and_then(std::fs::metadata).map_err(|e| e.to_string())?;
    let at = about.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
    Ok(format!("{} {} {}", env!("CARGO_PKG_VERSION"), about.len(), at.as_millis()))
}

/// The plugin's files, all but the copy of Tonearm.
fn files() -> Result<Vec<(String, Vec<u8>)>, String> {
    let keys: Vec<Value> = ACTIONS
        .iter()
        .map(|(action, id, name, about)| {
            let mut key = json!({
                "UUID": format!("{ID}.{id}"),
                "Name": name,
                "Tooltip": about,
                "Icon": id,
                "Controllers": ["Keypad"],
                "UserTitleEnabled": false,
                "States": [{ "Image": format!("{id}-key"), "ShowTitle": false }],
            });
            if action.has_choice() {
                key["PropertyInspectorPath"] = json!("choose.html");
            }
            key
        })
        .collect();
    let manifest = json!({
        "UUID": ID,
        "Name": "Tonearm",
        "Description": "Shows what Tonearm plays on your keys, and controls it.",
        "Author": "Tonearm",
        "URL": "https://github.com/Eli-Zac/tonearm",
        // Its last part is how many keys there are, so that adding some
        // makes it newer, and the plugin can tell which ones the app has.
        "Version": format!("{}.{}", env!("CARGO_PKG_VERSION"), ACTIONS.len()),
        "SDKVersion": 2,
        "Software": { "MinimumVersion": "6.4" },
        "OS": [{ "Platform": "windows", "MinimumVersion": "10" }],
        "CodePath": EXE,
        "CodePathWin": EXE,
        "Icon": "plugin",
        "Category": "Tonearm",
        "CategoryIcon": "category",
        "Actions": keys,
    });
    let mut files = crate::stream_deck_keys::listed();
    files.push(("manifest.json".into(), serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?));
    files.push(("choose.html".into(), include_bytes!("stream_deck_choose.html").to_vec()));
    files.push((COPY_OF.into(), this_app()?.into_bytes()));
    Ok(files)
}

/// Makes the plugin in the Stream Deck app a copy of this Tonearm.
fn bring_up_to_date(folder: &Path) -> Result<(), String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if std::fs::read_to_string(folder.join(COPY_OF)).is_ok_and(|kept| Ok(kept) == this_app()) {
        return Ok(());
    }
    copy_app_to(&folder.join(EXE))?;
    for (name, bytes) in files()? {
        std::fs::write(folder.join(name), bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The plugin as one file, which the Stream Deck app installs when opened.
fn installer_path() -> Option<PathBuf> {
    Some(store::data_dir()?.join("Tonearm.streamDeckPlugin"))
}

fn write_installer() -> Result<PathBuf, String> {
    let path = installer_path().ok_or("No data folder")?;
    let exe = std::env::current_exe().and_then(std::fs::read).map_err(|e| e.to_string())?;
    let mut files = files()?;
    files.push((EXE.into(), exe));
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    zip(std::io::BufWriter::new(file), &files).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Writes `files` into the plugin's folder in a zip, as they are.
fn zip(mut out: impl Write, files: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    let too_big = |_| std::io::Error::other("too big for a zip");
    let (mut at, mut list) = (0u32, Vec::new());
    for (name, bytes) in files {
        let name = format!("{ID}.sdPlugin/{name}");
        let size = u32::try_from(bytes.len()).map_err(too_big)?;
        // Version 2.0, no flags, stored, 1 January 2026 at midnight.
        let mut about = Vec::new();
        for part in [20u16, 0, 0, 0, (46 << 9) | (1 << 5) | 1] {
            about.extend(part.to_le_bytes());
        }
        for part in [tonearm_core::recognise::crc32(bytes), size, size] {
            about.extend(part.to_le_bytes());
        }
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0; 2]);
        out.write_all(b"PK\x03\x04")?;
        out.write_all(&about)?;
        out.write_all(name.as_bytes())?;
        out.write_all(bytes)?;
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&about);
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
        at = u32::try_from(4 + about.len() + name.len() + bytes.len()).ok().and_then(|n| at.checked_add(n)).ok_or_else(|| std::io::Error::other("too big for a zip"))?;
    }
    out.write_all(&list)?;
    out.write_all(b"PK\x05\x06\0\0\0\0")?;
    for _ in 0..2 {
        out.write_all(&(files.len() as u16).to_le_bytes())?;
    }
    out.write_all(&(list.len() as u32).to_le_bytes())?;
    out.write_all(&at.to_le_bytes())?;
    out.write_all(&[0; 2])?;
    out.flush()
}

// -------------------------------------------------------- the connection

/// Answers the plugin until it goes, or `stop` is set.
fn serve(stream: TcpStream, key: &str, stop: &AtomicBool, client: &Arc<Client>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let (Ok(mut out), Ok(both)) = (stream.try_clone(), stream.try_clone()) else { return };
    let mut lines = BufReader::new(stream);
    let read = |lines: &mut BufReader<TcpStream>| {
        let mut line = String::new();
        lines.read_line(&mut line).ok().filter(|&n| n > 0)?;
        serde_json::from_str::<Value>(&line).ok()
    };
    // Anyone without the key hears nothing.
    let Some(hello) = read(&mut lines).filter(|hello| hello["key"].as_str() == Some(key)) else { return };
    let mut say = |message: Value| writeln!(out, "{message}").is_ok();
    if this_app().is_ok_and(|mine| hello["copy_of"].as_str() != Some(&mine)) {
        if let Some(folder) = plugin_folder() {
            match bring_up_to_date(&folder) {
                // The Stream Deck app starts the new one once this one ends.
                Ok(()) => {
                    say(json!({ "restart": true }));
                    return;
                }
                Err(e) => eprintln!("updating the Stream Deck plugin: {e}"),
            }
        }
    }
    // The Stream Deck app reads which keys there are only when it adds the
    // plugin or starts, so an update's new ones may be missing from it.
    let missing = hello["keys"].as_u64().is_some_and(|known| known < ACTIONS.len() as u64);
    on_ui(move |app| app.ui.set_stream_deck_new_keys(missing));
    if let Some(installer) = installer_path().filter(|_| !missing) {
        let _ = std::fs::remove_file(installer);
    }
    // On the reading copy: on Windows each keeps its own.
    let _ = lines.get_ref().set_read_timeout(None);
    // None asks for a look at what plays now, as after a key's press.
    let (tell, told) = mpsc::channel::<Option<Value>>();
    let (client, pressed) = (client.clone(), tell.clone());
    // Ends with the connection.
    let _ = std::thread::Builder::new().name("stream-deck-keys".into()).spawn(move || {
        while let Some(asked) = read(&mut lines) {
            if asked["do"] == "devices" {
                let _ = pressed.send(Some(json!({ "devices": crate::assistant_devices::names().unwrap_or_default() })));
                continue;
            }
            if asked["do"] == "lists" {
                let (client, answer) = (client.clone(), pressed.clone());
                std::thread::spawn(move || answer.send(Some(json!({ "lists": lists(&client) }))));
                continue;
            }
            // Moving to another device takes a while, and holds up no key.
            if asked["do"] == "device" {
                let answer = pressed.clone();
                std::thread::spawn(move || done(&answer, &asked));
            } else {
                done(&pressed, &asked);
            }
        }
        let _ = pressed.send(Some(Value::Null));
    });
    drop(tell);
    let mut shown = Value::Null;
    while !stop.load(Ordering::SeqCst) {
        match told.recv_timeout(LOOK) {
            Ok(Some(Value::Null)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Some(message)) => {
                if !say(message) {
                    break;
                }
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Timeout) => {
                let Ok(now) = ask(showing) else { continue };
                if now != shown {
                    if !say(json!({ "now": now })) {
                        break;
                    }
                    shown = now;
                }
            }
        }
    }
    let _ = both.shutdown(std::net::Shutdown::Both);
}

/// What the keys show.
fn showing(app: &Rc<App>) -> Value {
    let ui = &app.ui;
    let mut more = json!({
        "song": null,
        "from": "",
        "volume": ui.get_connect_volume().then(|| (ui.get_volume() * 100.0).round() as u8),
        "sleep": ui.get_sleep_text().as_str(),
        "views": app.views_open(),
    });
    if !ui.get_has_track() {
        return more;
    }
    let seconds = tonearm_core::words::clock_parse(ui.get_duration_text().as_str()).unwrap_or(0) as f32;
    // Until the next song starts to mix in, or this one ends.
    let left = ((ui.get_fade_from() - ui.get_progress()).max(0.0) * seconds).ceil();
    let (cover, next, previous, coming, repeats) = {
        let player = app.player.borrow();
        let queue = &player.queue;
        let cover = |at: Option<usize>| at.and_then(|at| queue.items().get(at)).map(|item| item.thumb.clone());
        // Where Next goes, even while one song repeats.
        let after = match queue.next() {
            Step::Play(at) if at != queue.index() => Some(at),
            _ => None,
        };
        let coming = after.and_then(|at| queue.items().get(at)).map(|item| item.title.clone());
        (cover(Some(queue.index())), cover(after), cover(queue.index().checked_sub(1)), coming, queue.follows().is_none())
    };
    let song = json!({
        "song": ui.get_track_title().as_str(),
        "cover": cover,
        "next": next,
        "previous": previous,
        "playing": ui.get_playing() || ui.get_buffering(),
        "liked": ui.get_liked(),
        // In steps of the bar, so a key is only drawn again when it moves.
        "place": (ui.get_progress().clamp(0.0, 1.0) * crate::stream_deck_keys::STEPS) as u8,
        "from": app.shown_from(),
        "coming": coming,
        // A song that repeats never gets to it.
        "left": if repeats { String::new() } else { tonearm_core::words::clock_seconds(left) },
        "on": app.playing_on(),
        "shuffle": app.shuffle_said(),
        "repeat": app.repeat_said(),
        "vocals": ui.get_singing_available().then(|| (ui.get_singing() * 100.0).round() as u8),
    });
    if let (Some(all), Value::Object(song)) = (more.as_object_mut(), song) {
        all.extend(song);
    }
    more
}

/// Carries out what a key asked for, and answers when it couldn't.
fn done(answer: &mpsc::Sender<Option<Value>>, asked: &Value) {
    if let Err(why) = carry_out(asked) {
        eprintln!("a Stream Deck key: {why}");
        let _ = answer.send(Some(json!({ "failed": asked["key"] })));
    }
    let _ = answer.send(None);
}

/// Does what a key asked for. Off the UI thread, as some of it waits.
fn carry_out(asked: &Value) -> Result<(), String> {
    let text = |name: &str| asked[name].as_str().unwrap_or_default().to_string();
    match asked["do"].as_str().unwrap_or_default() {
        "device" => {
            // There already: back to this computer.
            let (name, on) = (text("name"), ask(|app| app.playing_on())?);
            crate::assistant_devices::play_on(if name == on { "this computer" } else { &name }).map(|_| ())
        }
        "sleep" => {
            let id = text("id");
            let set = match id.parse::<u64>() {
                _ if ask(|app| !app.ui.get_sleep_text().is_empty())? => json!({ "minutes": 0 }),
                Ok(minutes) => json!({ "minutes": minutes }),
                Err(_) => json!({ "end_of": id }),
            };
            crate::assistant_playback::sleep_timer(&set).map(|_| ())
        }
        "view" => {
            let id = text("id");
            let named = id.clone();
            let open = ask(move |app| {
                let open = app.views_open().iter().any(|view| *view == named);
                if !open && named != "mini_player" {
                    app.surface_window();
                }
                open
            })?;
            crate::assistant_window::show(&id, !open).map(|_| ())
        }
        _ => {
            let asked = asked.clone();
            ask(move |app| press(app, &asked))?
        }
    }
}

/// What a key does at once, on the UI thread.
fn press(app: &Rc<App>, asked: &Value) -> Result<(), String> {
    let playing = app.ui.get_has_track();
    match asked["do"].as_str().unwrap_or_default() {
        "show" => app.surface_window(),
        "dj" => {
            app.surface_window();
            app.dj_show();
        }
        "volume" => {
            if !app.ui.get_connect_volume() {
                return Err("the device playing keeps its volume to itself".into());
            }
            app.set_volume(app.ui.get_volume() + asked["by"].as_f64().unwrap_or(0.0) as f32 / 100.0);
        }
        "shuffle" | "repeat" => {
            if app.party_showing() || app.ui.get_connect_remote() == "" && app.player.borrow().queue.dj() {
                return Err("the Party's host or Tonearm DJ picks what comes next".into());
            }
            if asked["do"] == "shuffle" { app.toggle_shuffle() } else { app.cycle_repeat() }
        }
        "vocals" if playing => {
            app.show_singing();
            if !app.ui.get_singing_available() {
                return Err("the vocals can't be turned down where this plays".into());
            }
            app.toggle_singing();
        }
        "play" => {
            // Its picker says what it still needs, as an account.
            if asked["id"] == live::ID && !live::open() {
                app.surface_window();
            }
            let text = |name: &str| asked[name].as_str().unwrap_or_default().to_string();
            let item = Item { kind: Kind::Playlist, title: text("title"), thumb: text("cover"), browse_id: Some(text("id")), ..Item::default() };
            app.change_by("Stream Deck");
            if asked["shuffle"] == true {
                app.collection(item, Then::Shuffle);
            } else {
                app.play_card(item);
            }
        }
        "toggle" if playing => app.toggle_play(),
        "next" if playing => app.change_by("Stream Deck").next(),
        "previous" if playing => app.change_by("Stream Deck").previous(),
        "like" if playing => app.toggle_like(),
        "jump" if playing => {
            let length = tonearm_core::words::clock_parse(app.ui.get_duration_text().as_str()).unwrap_or(0) as f32;
            let to = app.ui.get_progress() * length + asked["seconds"].as_f64().unwrap_or(0.0) as f32;
            if length > 0.0 {
                app.seek_to(to.clamp(0.0, length));
            }
        }
        _ => {}
    }
    Ok(())
}

/// What a Play this key can play: today's Tonearm Mixes, then your
/// playlists.
fn lists(client: &Client) -> Value {
    let one = |id: &str, title: &str, cover: String| json!({ "id": id, "title": title, "cover": cover });
    let mixes: Vec<Value> = tonearm_core::dj::current().iter().map(|mix| one(&mix.id, &mix.title, mix.look.cover())).collect();
    let playlists: Vec<Value> = tonearm_core::my_playlists::cards(client)
        .iter()
        .filter_map(|item| Some(one(item.browse_id.as_deref()?, &item.title, item.thumb.clone())))
        .collect();
    json!([{ "name": "Tonearm Mixes", "lists": mixes }, { "name": "Playlists", "lists": playlists }])
}

impl App {
    /// Opens the connection as the app starts, if the setting is on.
    pub(crate) fn stream_deck_begin(self: &Rc<Self>) {
        let on = is_on();
        self.ui.set_stream_deck_on(on);
        if on {
            self.stream_deck_open();
        }
    }

    fn stream_deck_open(self: &Rc<Self>) {
        let client = self.client.clone();
        match LocalLink::open(LINK, move |stream, key, stop| serve(stream, key, stop, &client)) {
            Ok(link) => *self.stream_deck.borrow_mut() = Some(link),
            Err(message) => self.toast_problem(format!("Stream Deck can't connect: {message}")),
        }
        self.disk.run(|| {
            if let Ok(exe) = std::env::current_exe() {
                let _ = store::save(APP, &exe.to_string_lossy());
            }
        });
    }

    pub(crate) fn set_stream_deck(self: &Rc<Self>, on: bool) {
        // At once: the plugin reads it to tell off from closed.
        let _ = store::save(SWITCH, if on { "1" } else { "0" });
        self.stream_deck.borrow_mut().take();
        if on {
            self.stream_deck_open();
        }
    }

    /// Looks for the Stream Deck app and our keys in it, for the page.
    pub(crate) fn stream_deck_look(self: &Rc<Self>) {
        self.ui.set_stream_deck_here(deck_folder().is_some());
        self.ui.set_stream_deck_added(plugin_folder().is_some());
    }

    /// Hands the plugin to the Stream Deck app, which asks before adding it.
    pub(crate) fn stream_deck_add(self: &Rc<Self>) {
        self.disk.run(|| {
            let opened = write_installer().and_then(|path| std::process::Command::new("explorer.exe").arg(path).spawn().map_err(|e| e.to_string()));
            on_ui(move |app| match opened {
                Ok(_) => {
                    app.toast_icon(ToastIcon::Done, "Say yes in the Stream Deck app to add the keys");
                    app.stream_deck_wait(120);
                }
                Err(message) => app.toast_problem(format!("Couldn't add the keys: {message}")),
            });
        });
    }

    /// Looks each second, `times` over, until the keys are added.
    fn stream_deck_wait(self: &Rc<Self>, times: u32) {
        self.stream_deck_look();
        if times > 0 && (!self.ui.get_stream_deck_added() || self.ui.get_stream_deck_new_keys()) {
            slint::Timer::single_shot(Duration::from_secs(1), move || on_ui(move |app| app.stream_deck_wait(times - 1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugin_has_every_file_it_names() {
        let files = files().unwrap();
        let has = |name: String| files.iter().any(|(file, _)| *file == name);
        let manifest: Value = serde_json::from_slice(&files.iter().find(|(name, _)| name == "manifest.json").unwrap().1).unwrap();
        assert!(has("plugin.png".into()) && has("category.png".into()) && has(COPY_OF.into()));
        for key in manifest["Actions"].as_array().unwrap() {
            assert!(has(format!("{}.png", key["Icon"].as_str().unwrap())), "{key}");
            assert!(has(format!("{}@2x.png", key["States"][0]["Image"].as_str().unwrap())), "{key}");
            assert!(key["PropertyInspectorPath"].as_str().is_none_or(|page| has(page.into())));
        }
        assert_eq!(manifest["Version"].as_str().unwrap().split('.').count(), 4);
    }

    /// Windows' own tar reads the zip back.
    #[test]
    #[cfg(windows)]
    fn the_installer_unpacks() {
        let folder = std::env::temp_dir().join("tonearm-deck-zip-test");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let files = vec![("manifest.json".to_string(), b"{}".to_vec()), (EXE.to_string(), vec![7; 70_000])];
        zip(std::fs::File::create(folder.join("a.zip")).unwrap(), &files).unwrap();
        let tar = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("System32").join("tar.exe");
        assert!(std::process::Command::new(tar).args(["-xf", "a.zip"]).current_dir(&folder).status().unwrap().success());
        for (name, bytes) in &files {
            assert_eq!(&std::fs::read(folder.join(format!("{ID}.sdPlugin")).join(name)).unwrap(), bytes);
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}
