//! Who "you" are on this computer: the Tonearm profile, else the YouTube
//! Music account, so changing Google accounts doesn't change you. And what
//! is said when the Tonearm account's other devices use another one
//! (`tonearm_core::youtube_account`).

use super::*;
use tonearm_core::{friends, youtube_account};

/// As the account button and the profile page show you. Empty signed out.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct You {
    name: String,
    handle: String,
    pub(super) photo: String,
}

impl App {
    /// Shows you as you are now. Does nothing when that hasn't changed.
    pub(crate) fn show_you(self: &Rc<Self>) {
        let now = match friends::you() {
            Some(profile) => You {
                name: profile.display_name,
                handle: format!("@{}", profile.username),
                photo: profile.picture.unwrap_or_default(),
            },
            None => You {
                name: self.ui.get_account_name().into(),
                handle: self.ui.get_account_handle().into(),
                photo: self.account_photo.borrow().clone(),
            },
        };
        if *self.you.borrow() == now {
            return;
        }
        self.ui.set_you_name(now.name.as_str().into());
        self.ui.set_you_handle(now.handle.as_str().into());
        let photo = now.photo.clone();
        // The old picture stays until the new one is in.
        if self.you.replace(now).photo == photo {
            return;
        }
        let picture = self.you_picture.get() + 1;
        self.you_picture.set(picture);
        if photo.is_empty() {
            self.ui.set_account_has_art(false);
            self.ui.set_profile_has_art(false);
            return;
        }
        if let Some(image) = self.thumb(&photo, 48, Target::Account { picture }) {
            self.ui.set_account_art(image);
            self.ui.set_account_has_art(true);
        }
        self.show_profile_photo();
    }

    /// Which account the other devices use, on Settings' YouTube Music page
    /// and the setup screen's.
    pub(crate) fn show_youtube_note(&self) {
        self.ui.set_youtube_note(youtube_account::note().into());
    }

    /// Asks which account to use here, unless something else is open: then
    /// the next sync does.
    pub(crate) fn youtube_ask(&self, question: youtube_account::Question) {
        if self.ui.get_overlay_open() {
            return;
        }
        self.ui.set_youtube_ask_title(question.title.into());
        self.ui.set_youtube_ask_about(question.about.into());
        self.ui.set_youtube_ask_open(true);
    }

    pub(crate) fn youtube_ask_answer(self: &Rc<Self>, switch: bool) {
        self.ui.set_youtube_ask_open(false);
        youtube_account::answered();
        self.sync_settings_soon();
        if switch {
            self.open_sign_in();
        }
    }
}
