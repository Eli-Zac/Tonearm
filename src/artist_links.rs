//! An artist's links to other sites, in their page's header (the core's
//! `artist_links`).

use super::*;
use tonearm_core::artist_links::{self, Link, Site};

impl App {
    /// Puts an artist's links on their page: at once when known, else when
    /// they come. The header keeps a place for them, so nothing moves.
    pub(crate) fn find_artist_links(self: &Rc<Self>, generation: u64) {
        let Some(channel) = self.page.borrow().header.as_ref().and_then(|h| h.channel_id.clone()) else { return };
        if let Some(links) = artist_links::known(&channel) {
            return self.show_artist_links(links);
        }
        self.api.run(move || {
            let links = artist_links::fetch(&channel);
            on_ui(move |app| {
                if app.page.borrow().generation == generation {
                    app.show_artist_links(links);
                }
            });
        });
    }

    fn show_artist_links(&self, links: Vec<Link>) {
        if links.is_empty() {
            return;
        }
        let icons = self.ui.global::<Icons>();
        let icon = |site| match site {
            Site::Website => icons.get_globe(),
            Site::Instagram => icons.get_instagram(),
            Site::TikTok => icons.get_tiktok(),
            Site::X => icons.get_x_logo(),
            Site::Facebook => icons.get_facebook(),
            Site::YouTube => icons.get_youtube(),
            Site::SoundCloud => icons.get_soundcloud(),
            Site::Spotify => icons.get_spotify(),
            Site::AppleMusic => icons.get_apple_music(),
        };
        let links = links.into_iter().map(|l| ArtistLink { icon: icon(l.site), name: l.site.name().into(), url: l.url.into() });
        let mut data = self.ui.get_header();
        data.links = ModelRc::new(VecModel::from(links.collect::<Vec<_>>()));
        self.ui.set_header(data);
    }
}
