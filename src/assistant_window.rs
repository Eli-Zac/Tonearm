//! `control_window`: an AI assistant opening and closing what Tonearm's
//! window shows, as its own buttons do. One tool for all of it, so the user
//! allows it once.

use crate::assistants::ask;
use crate::App;
use slint::ComponentHandle;
use std::rc::Rc;

/// Each view's name to the assistant, its name in an answer, and its side
/// panel where it is one.
const VIEWS: [(&str, &str, Option<i32>); 10] = [
    ("full_screen", "full screen", None),
    ("expanded", "expanded Now playing", None),
    ("mini_player", "the mini player", None),
    ("side_menu", "the side menu", None),
    ("now_playing", "the Now playing panel", Some(3)),
    ("queue", "the queue", Some(1)),
    ("lyrics", "the lyrics", Some(2)),
    ("devices", "the Devices panel", Some(5)),
    ("friend_activity", "Friend activity", Some(6)),
    ("party", "the Party panel", Some(7)),
];

pub(crate) fn names() -> Vec<&'static str> {
    VIEWS.iter().map(|(name, ..)| *name).collect()
}

pub(crate) fn show(view: &str, on: bool) -> Result<String, String> {
    let &(view, told, panel) = VIEWS.iter().find(|(name, ..)| *name == view).ok_or_else(|| format!("The view is one of {}.", names().join(", ")))?;
    ask(move |app| app.show_view(view, panel, on, true))??;
    Ok(format!("{} {told}.", if on { "Showing" } else { "Closed" }))
}

/// Opens a view, or closes it when it is open. The window stays where it is,
/// behind others or minimised, but for full screen, which is there to be seen.
pub(crate) fn toggle(view: &str) -> Result<(), String> {
    let &(view, _, panel) = VIEWS.iter().find(|(name, ..)| *name == view).ok_or("no such view")?;
    ask(move |app| {
        let (open, full) = (app.views_open(), view == "full_screen");
        // Full screen can't be left while minimised, which hides the place to go back to.
        if open.contains(&"full_screen") && view != "mini_player" && (app.hidden.get() || app.ui.window().is_minimized()) {
            app.surface_window();
            if full {
                return Ok(());
            }
        }
        let on = !open.contains(&view);
        app.show_view(view, panel, on, full)?;
        if on && full {
            app.surface_window();
        }
        Ok(())
    })?
}

impl App {
    /// The views open now, as `VIEWS` names them, in sight or not.
    pub(crate) fn views_open(&self) -> Vec<&'static str> {
        let ui = &self.ui;
        let open = |view: &str, panel: Option<i32>| match (view, panel) {
            ("mini_player", _) => self.mini_open(),
            (_, Some(panel)) => ui.get_panel() == panel,
            ("full_screen", _) => ui.get_song_full() || ui.get_video_full(),
            ("expanded", _) => ui.get_np_expanded(),
            _ => !ui.get_menu_collapsed(),
        };
        VIEWS.iter().filter(|(view, _, panel)| open(view, *panel)).map(|(view, ..)| *view).collect()
    }

    /// `surface`: a window out of sight comes up to show it.
    fn show_view(self: &Rc<Self>, view: &str, panel: Option<i32>, on: bool, surface: bool) -> Result<(), String> {
        let ui = &self.ui;
        let song = matches!(view, "full_screen" | "expanded" | "mini_player");
        if on && song && !ui.get_has_track() {
            return Err("Nothing is playing to show.".into());
        }
        if on && panel == Some(7) && self.party.borrow().is_none() {
            return Err("There is no Party on.".into());
        }
        if surface && on && view != "mini_player" && (self.hidden.get() || ui.window().is_minimized()) {
            self.surface_window();
        }
        // The rest of the window is behind what is in full screen.
        if on && !matches!(view, "full_screen" | "mini_player") {
            self.set_video_full(false);
            self.set_song_full(false);
        }
        match (view, panel) {
            (_, Some(panel)) if on => ui.invoke_open_panel(panel),
            (_, Some(panel)) => ui.invoke_close_panel(panel),
            ("full_screen", _) if on && ui.get_track_video() => self.set_video_full(true),
            ("full_screen", _) if on => self.set_song_full(true),
            ("full_screen", _) => {
                self.set_video_full(false);
                self.set_song_full(false);
            }
            ("expanded", _) if on => {
                ui.invoke_open_big_lyrics();
                self.load_lyrics();
            }
            ("expanded", _) => ui.set_np_expanded(false),
            ("mini_player", _) if self.mini_open() != on => {
                self.toggle_mini();
                #[cfg(windows)]
                if let Some(mini) = self.mini.borrow().as_ref() {
                    crate::taskbar::stop_flashing(mini.window.window());
                }
            }
            ("side_menu", _) => {
                ui.set_menu_collapsed(!on);
                ui.invoke_menu_collapsed_changed(!on);
            }
            _ => {}
        }
        Ok(())
    }
}
