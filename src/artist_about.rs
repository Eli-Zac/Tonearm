//! Now playing's About the artist: the playing song's first artist as their
//! page's header has them (picture, audience, words), with Follow.

use std::rc::Rc;

use slint::Image;

use tonearm_core::now_panel::{self, Artist};

use crate::innertube::model::Item;
use crate::{on_ui, page_keep, App, ArtistAbout, Route, Target};

/// How wide the picture is fetched: the panel at its widest.
pub(crate) const PICTURE_WIDTH: u32 = 520;

impl App {
    /// Shows the card for `item`'s first artist. Not found ahead, it keeps
    /// its size with bones in it until they come.
    pub(crate) fn load_artist_about(self: &Rc<Self>, item: &Item, generation: u64) {
        let known = now_panel::artist_known(item);
        let found = known.is_some();
        *self.artist_about.borrow_mut() = known;
        if found {
            return self.show_artist_about(generation);
        }
        if item.artists.is_empty() {
            self.ui.set_artist_about(ArtistAbout::default());
            return;
        }
        self.ui.set_artist_about(ArtistAbout { shown: true, pending: true, ..ArtistAbout::default() });
        let (client, item) = (self.client.clone(), item.clone());
        self.for_song(move || {
            let artist = now_panel::artist(&client, &item);
            on_ui(move |app| {
                if app.player.borrow().generation != generation {
                    return;
                }
                if artist.is_none() {
                    app.ui.set_artist_about(ArtistAbout::default());
                    return;
                }
                *app.artist_about.borrow_mut() = artist;
                app.show_artist_about(generation);
            });
        });
    }

    fn show_artist_about(self: &Rc<Self>, generation: u64) {
        let (data, thumb) = {
            let shown = self.artist_about.borrow();
            let Some(Artist { id, header }) = shown.as_ref() else { return };
            let data = ArtistAbout {
                shown: true,
                id: id.as_str().into(),
                name: header.title.as_str().into(),
                line: header.meta.as_str().into(),
                about: header.about.as_str().into(),
                can_follow: self.client.signed_in() && header.subscribed.is_some() && header.channel_id.is_some(),
                followed: header.subscribed == Some(true),
                ..ArtistAbout::default()
            };
            (data, header.thumb.clone())
        };
        self.ui.set_artist_about(data);
        let target = Target::ArtistAbout { generation };
        if let Some(image) = self.whole_thumb(&thumb, PICTURE_WIDTH, target) {
            self.place_thumb(target, image);
        }
    }

    pub(crate) fn place_artist_about(&self, generation: u64, picture: Image) {
        if self.player.borrow().generation != generation {
            return;
        }
        let mut data = self.ui.get_artist_about();
        data.picture = picture;
        data.has_picture = true;
        self.ui.set_artist_about(data);
    }

    /// Follows the card's artist, or stops.
    pub fn toggle_follow_about(self: &Rc<Self>) {
        let wanted = self.artist_about.borrow().as_ref().and_then(|shown| {
            let channel = shown.header.channel_id.clone()?;
            Some((channel, shown.header.subscribed != Some(true), shown.id.clone()))
        });
        if let Some((channel, follow, id)) = wanted {
            page_keep::forget(&Route::Browse { id, params: None });
            self.follow(channel, follow);
        }
    }

    /// Shows `channel` followed or not on the card, when it is the card's
    /// artist (see `App::show_followed`).
    pub(crate) fn show_followed_about(&self, channel: &str, follow: bool) {
        now_panel::followed(channel, follow);
        let mut shown = self.artist_about.borrow_mut();
        let Some(header) = shown.as_mut().map(|shown| &mut shown.header) else { return };
        if header.channel_id.as_deref() != Some(channel) {
            return;
        }
        header.subscribed = Some(follow);
        let mut data = self.ui.get_artist_about();
        data.followed = follow;
        self.ui.set_artist_about(data);
    }
}
