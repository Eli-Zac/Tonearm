//! Now playing's About the artist: the playing song's first artist as their
//! page's header has them (picture, audience, words), with Follow. The
//! header is kept, so the next song by the same artist asks nothing.

use std::rc::Rc;

use slint::Image;

use crate::innertube::model::{Header, Item, PageKind};
use crate::{on_ui, page_keep, App, ArtistAbout, Route, Target};

/// The artist the card shows: their page's id and its header.
pub(crate) struct Shown {
    id: String,
    header: Header,
}

/// How wide the picture is fetched: the panel at its widest.
const PICTURE_WIDTH: u32 = 520;

impl App {
    /// Shows the card for `item`'s first artist, fetching their page unless
    /// it is the artist shown already. Until it comes, the card keeps its
    /// size with bones in it.
    pub(crate) fn load_artist_about(self: &Rc<Self>, item: &Item, generation: u64) {
        let Some((name, id)) = item.artists.first().cloned() else {
            *self.artist_about.borrow_mut() = None;
            self.ui.set_artist_about(ArtistAbout::default());
            return;
        };
        let known = self.artist_about.borrow().as_ref().is_some_and(|shown| id.as_deref() == Some(shown.id.as_str()));
        if known {
            return self.show_artist_about(generation);
        }
        *self.artist_about.borrow_mut() = None;
        self.ui.set_artist_about(ArtistAbout { shown: true, pending: true, ..ArtistAbout::default() });
        let client = self.client.clone();
        self.api.run(move || {
            let id = id.or_else(|| tonearm_core::youtube_songs::artist_named(&client, &name));
            let header = id
                .as_deref()
                .and_then(|id| client.browse(id, None).ok())
                .and_then(|page| page.header)
                .filter(|header| header.kind == PageKind::Artist);
            on_ui(move |app| {
                if app.player.borrow().generation != generation {
                    return;
                }
                let (Some(id), Some(header)) = (id, header) else {
                    app.ui.set_artist_about(ArtistAbout::default());
                    return;
                };
                *app.artist_about.borrow_mut() = Some(Shown { id, header });
                app.show_artist_about(generation);
            });
        });
    }

    fn show_artist_about(self: &Rc<Self>, generation: u64) {
        let (data, thumb) = {
            let shown = self.artist_about.borrow();
            let Some(Shown { id, header }) = shown.as_ref() else { return };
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
        if let Some(image) = self.wide_thumb(&thumb, PICTURE_WIDTH, target) {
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
