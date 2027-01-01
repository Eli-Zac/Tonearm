//! Downloads and the cache, as the window shows them: toasts, the
//! Downloads page and the storage card in Settings. The work itself is in
//! `offline`.

use crate::innertube::model::Item;
use crate::offline::{self, lists, smart, Event, Start};
use std::rc::Rc;

/// What a download was asked for.
pub enum Download {
    Songs(Vec<Item>),
    /// An album or playlist whole.
    List(Item),
}

impl crate::App {
    /// Sends download events to the window.
    pub fn listen_for_downloads() {
        offline::listen(|event| crate::on_ui(move |app| app.download_event(event)));
    }

    fn download_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Progress(id) => self.show_download_progress(&id),
            Event::Changed => self.downloads_changed(),
            Event::Finished {
                item,
                result,
                n,
                total,
                quiet,
            } => {
                match result {
                    _ if quiet => {}
                    Ok(()) if total == 1 => self.toast_icon(crate::ToastIcon::Download, format!("Downloaded {}", item.title)),
                    Ok(()) if n + 1 == total => self.toast_icon(crate::ToastIcon::Download, format!("Downloaded {total} songs")),
                    Ok(()) => {}
                    Err(message) => {
                        self.toast_problem(format!("Could not download {}: {message}", item.title))
                    }
                }
                self.downloads_changed();
            }
        }
    }

    /// Downloads songs in the background. Songs already saved or on their
    /// way are skipped.
    pub fn download_items(self: &Rc<Self>, items: Vec<Item>) {
        self.start_download(Download::Songs(items), false);
    }

    /// Downloads an album or playlist whole, kept up to date from then on.
    pub fn download_list(self: &Rc<Self>, item: Item) {
        self.start_download(Download::List(item), false);
    }

    /// Starts a download, asking first when it won't fit on the computer,
    /// unless it is to go ahead `anyway`.
    pub(crate) fn start_download(self: &Rc<Self>, what: Download, anyway: bool) {
        let item = match &what {
            Download::Songs(songs) => {
                let start = offline::start(songs.clone(), anyway);
                return self.download_started(what, start);
            }
            Download::List(item) => item.clone(),
        };
        let (client, http) = (self.client.clone(), self.http.clone());
        self.api.run(move || {
            let result = lists::download(&client, &http, &item, anyway);
            crate::on_ui(move |app| match result {
                Ok(start) => app.download_started(what, start),
                Err(message) => app.toast_problem(message),
            });
        });
    }

    fn download_started(self: &Rc<Self>, what: Download, start: Start) {
        match start {
            Start::Coming(fresh) => self.on_their_way(&fresh),
            Start::NoRoom(ask) => self.ask_download_anyway(what, &ask),
        }
    }

    /// Lets go of a downloaded album or playlist, and of its songs nothing
    /// else keeps.
    pub fn remove_download_list(self: &Rc<Self>, page_id: String, title: String) {
        self.disk.run(move || {
            let gone = lists::forget(&page_id);
            crate::on_ui(move |app| {
                // Turned off rather than taken away: nothing to undo.
                if page_id == offline::smart::ID {
                    app.toast_icon(crate::ToastIcon::Removed, match gone {
                        0 => "Removed from downloads".to_string(),
                        1 => "Removed 1 song from downloads".into(),
                        n => format!("Removed {n} songs from downloads"),
                    });
                } else {
                    app.told_removed(title);
                }
                app.show_smart_downloads();
            });
        });
    }

    /// Says a download is gone, with an Undo that brings its files back.
    fn told_removed(self: &Rc<Self>, title: String) {
        self.toast_icon_with(crate::ToastIcon::Removed, format!("Removed {title} from downloads"), "Undo", |app| {
            app.disk.run(|| {
                let back = offline::undo::put_back();
                crate::on_ui(move |app| {
                    if !back {
                        app.toast_problem("The files are gone already");
                    }
                    app.downloads_changed();
                    app.show_smart_downloads();
                });
            });
        });
    }

    /// Downloads go on from last time, and the lists among them are kept up
    /// to date.
    pub fn begin_downloads(&self) {
        if let Some(resolver) = self.resolver.clone() {
            offline::begin(resolver, self.http.clone(), crate::music_video::metered);
            lists::begin(&self.client, crate::music_video::metered);
        }
        self.show_smart_downloads();
        self.ui.set_downloads_metered(!offline::wifi_only());
    }

    fn show_smart_downloads(&self) {
        self.ui.set_smart_choice(smart::choice() as i32);
        self.ui.set_smart_last(smart::last_choice() as i32);
    }

    pub fn set_smart_choice(self: &Rc<Self>, choice: i32) {
        let client = self.client.clone();
        self.api.run(move || smart::set_choice(&client, choice.max(0) as usize));
    }

    fn on_their_way(self: &Rc<Self>, fresh: &[Item]) {
        let said = offline::on_their_way(fresh);
        if fresh.is_empty() {
            return self.toast(said);
        }
        self.toast_icon(crate::ToastIcon::Download, said);
        self.downloads_changed();
    }

    /// Fills in the artist of downloads saved without one, from their
    /// album pages. Quiet, and a no-op once every song is credited.
    pub fn repair_downloads(self: &Rc<Self>) {
        let client = self.client.clone();
        self.api.run(move || {
            if offline::repair(&client) {
                crate::on_ui(|app| app.downloads_changed());
            }
        });
    }

    /// Downloads a song, or removes it when it is already downloaded.
    pub fn toggle_download(self: &Rc<Self>, item: Item) {
        let Some(video_id) = item.video_id.clone() else {
            return;
        };
        if offline::is_downloaded(&video_id) {
            self.remove_download(&video_id);
        } else if !offline::is_downloading(&video_id) {
            self.download_items(vec![item]);
        }
    }

    pub fn remove_download(self: &Rc<Self>, video_id: &str) {
        let title = offline::title_of(video_id).unwrap_or_default();
        self.remove_downloads(vec![video_id.to_string()], title);
    }

    /// Deletes these songs' files, named `title` together.
    pub fn remove_downloads(self: &Rc<Self>, songs: Vec<String>, title: String) {
        self.disk.run(move || {
            offline::remove(&songs);
            crate::on_ui(move |app| {
                app.told_removed(title);
                app.downloads_changed();
            });
        });
    }

    /// Fetches the whole next track into the cache, so it starts at once
    /// and keeps playing if the connection drops.
    pub fn cache_ahead(self: &Rc<Self>, video_id: String) {
        if offline::cache_limit_mb() == 0 || offline::has_local(&video_id) {
            return;
        }
        let Some(resolver) = self.resolver.clone() else {
            return;
        };
        self.for_song(move || offline::fetch_ahead(resolver.as_ref(), &video_id));
    }

    /// Refreshes whatever shows what is downloaded: the Downloads page if
    /// it is open, and the storage line in Settings.
    pub fn downloads_changed(self: &Rc<Self>) {
        self.show_storage();
        self.refresh_downloaded();
        let on_downloads = matches!(self.history.borrow().last(), Some(crate::Route::Downloads))
            && self.ui.get_nav() != 3;
        if on_downloads {
            self.open(crate::Route::Downloads, false);
        }
    }

    /// The storage card in Settings.
    pub fn show_storage(&self) {
        self.ui.set_storage_note(offline::storage_note().into());
        self.ui.set_cache_choice(offline::cache_choice() as i32);
        self.ui.set_cache_last(offline::cache_last_choice() as i32);
    }

    pub fn set_cache_choice(self: &Rc<Self>, choice: i32) {
        let mb = offline::choice_mb(choice);
        self.disk.run(move || {
            offline::set_cache_limit_mb(mb);
            crate::on_ui(|app| app.show_storage());
        });
    }

    pub fn clear_cache(self: &Rc<Self>) {
        let Some(doing) = self.begin("clear-cache") else { return };
        self.disk.run(move || {
            offline::clear_cache();
            crate::on_ui(move |app| {
                drop(doing);
                app.show_storage();
                app.toast_icon(crate::ToastIcon::Done, "Cache cleared");
            });
        });
    }
}
