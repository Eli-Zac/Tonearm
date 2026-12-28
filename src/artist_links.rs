//! An artist's links to other sites, under their About at the foot of their
//! page (the core's `artist_links`).

use super::*;
use tonearm_core::artist_links::{self, Link, Site};

/// The kind of the row they are in.
pub(crate) const ROW: i32 = 23;

impl App {
    /// Puts an artist's links on their page: at once when known, else when
    /// they come, at its end, so nothing on it moves.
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
                    app.tally_rows();
                }
            });
        });
    }

    fn show_artist_links(&self, links: Vec<Link>) {
        let rows = self.page.borrow().rows.clone();
        if links.is_empty() || rows.iter().any(|r| r.kind == ROW) {
            return;
        }
        // Without words about them there is no About yet.
        if !rows.iter().any(|r| r.kind == 5) {
            rows.push(RowData { kind: 0, title: "About".into(), ..RowData::default() });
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
        rows.push(RowData { kind: ROW, links: ModelRc::new(VecModel::from(links.collect::<Vec<_>>())), ..RowData::default() });
    }
}
