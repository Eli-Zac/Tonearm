//! Which clips play in place of the cover: found ahead for the song up next,
//! and left running into a song that has the same ones.

use crate::{animated_art, canvas, canvas_keys, credits_with_album, on_ui, App, Motion};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tonearm_core::innertube::{self, model::Item};
use tonearm_core::settings::CoverKind;

/// How many songs' clips are remembered.
const MOST: usize = 30;

/// The files a song has: Apple's moving cover of its album, and its Canvas.
#[derive(Clone, Default)]
pub struct Clips {
    apple: Option<PathBuf>,
    spotify: Option<PathBuf>,
}

/// Which of them the settings ask for.
#[derive(Clone, Copy, PartialEq)]
struct Wants {
    apple: bool,
    canvas: bool,
    /// The Canvas is only for a song with no moving cover.
    apple_first: bool,
}

/// What was found for a song.
pub struct Known {
    video_id: String,
    album: Option<String>,
    wants: Wants,
    clips: Clips,
}

/// One clip to play, and the views it is for.
#[derive(Clone, PartialEq)]
pub struct Shown {
    path: PathBuf,
    panel: bool,
    wide: bool,
    canvas: bool,
}

impl Shown {
    fn is(&self, motion: &Motion) -> bool {
        motion.path == self.path && motion.panel == self.panel && motion.wide == self.wide
    }
}

/// The clips for `App::canvas` and `App::wide`.
pub type Plan = [Option<Shown>; 2];

fn plan(clips: Clips, order: &[CoverKind]) -> Plan {
    let has = |kind: &CoverKind| match kind {
        CoverKind::Animated => clips.apple.clone(),
        CoverKind::Canvas => clips.spotify.clone(),
    };
    let first = order.iter().find_map(|kind| Some((has(kind)?, *kind == CoverKind::Canvas)));
    let (in_panel, canvas) = first.map_or((None, false), |(path, canvas)| (Some(path), canvas));
    // A Canvas is too tall for the expanded view.
    let in_wide = order.contains(&CoverKind::Animated).then(|| has(&CoverKind::Animated)).flatten();
    // One that both views show plays once for both.
    let both = in_panel.is_some() && in_panel == in_wide;
    [
        in_panel.map(|path| Shown { path, panel: true, wide: both, canvas }),
        in_wide.filter(|_| !both).map(|path| Shown { path, panel: false, wide: true, canvas: false }),
    ]
}

impl App {
    fn wants(&self, item: &Item) -> Wants {
        let order = self.cover_order.borrow();
        let (_, album, _) = credits_with_album(item);
        Wants {
            apple: order.contains(&CoverKind::Animated) && !(album.is_empty() && item.title.is_empty()),
            canvas: order.contains(&CoverKind::Canvas) && !self.settings.borrow().spotify_cookie.is_empty() && !item.title.is_empty(),
            apple_first: order.first() == Some(&CoverKind::Animated),
        }
    }

    /// What plays for `item`, when that is known already.
    pub(crate) fn clip_plan(&self, item: &Item) -> Option<Plan> {
        // A music video plays instead.
        if innertube::wide_art(item) && tonearm_core::settings::videos() != tonearm_core::settings::VIDEOS_OFF {
            return None;
        }
        let wants = self.wants(item);
        let known = self.known_clips.borrow();
        let album = item.album.as_ref().map(|(_, id)| id);
        // A moving cover is its album's, so any song from there will do.
        let found = known.iter().rev().find(|k| {
            let any_song = !wants.canvas || wants.apple_first && k.clips.apple.is_some();
            k.wants == wants && (item.video_id.as_ref() == Some(&k.video_id) || any_song && album.is_some() && k.album.as_ref() == album)
        })?;
        let clips = found.clips.clone();
        let kept = [&clips.apple, &clips.spotify].into_iter().flatten().all(|path| path.is_file());
        kept.then(|| plan(clips, &self.cover_order.borrow()))
    }

    /// Finds `item`'s clips on a worker, unless Settings ask for none, then
    /// runs `done`.
    pub(crate) fn find_clips(&self, item: &Item, done: impl FnOnce(&Rc<App>, Clips) + Send + 'static) {
        let wants = self.wants(item);
        let Some(video_id) = item.video_id.clone().filter(|_| wants.apple || wants.canvas) else { return };
        let (http, keys, title) = (self.http.clone(), canvas_keys(&self.settings.borrow()), item.title.clone());
        let (artist, album, _) = credits_with_album(item);
        let album_id = item.album.as_ref().map(|(_, id)| id.clone());
        self.for_song(move || {
            // Tried again the next time when it couldn't be looked up.
            let mut sure = true;
            let mut found = |what: &str, wanted: bool, look: &dyn Fn() -> Result<Option<PathBuf>, String>| {
                if !wanted {
                    return None;
                }
                look().unwrap_or_else(|message| {
                    eprintln!("{what}: {message}");
                    sure = false;
                    None
                })
            };
            let apple = found("animated cover", wants.apple, &|| animated_art::fetch(&http, &album, &title, &artist));
            let canvas = wants.canvas && !(wants.apple_first && apple.is_some());
            let spotify = found("canvas", canvas, &|| canvas::fetch(&http, &keys, &title, &artist));
            let clips = Clips { apple, spotify };
            on_ui(move |app| {
                if sure {
                    let mut known = app.known_clips.borrow_mut();
                    known.retain(|k| k.video_id != video_id);
                    known.push(Known { video_id, album: album_id, wants, clips: clips.clone() });
                    if known.len() > MOST {
                        known.remove(0);
                    }
                }
                done(app, clips);
            });
        });
    }

    /// Plays `clips` as Settings say now. One already playing plays on.
    pub(crate) fn show_clips(self: &Rc<Self>, clips: Clips) {
        let plan = plan(clips, &self.cover_order.borrow());
        self.show_plan(plan);
    }

    pub(crate) fn show_plan(self: &Rc<Self>, plan: Plan) {
        self.ui.set_track_canvas(plan[0].as_ref().is_some_and(|shown| shown.canvas));
        for (slot, shown) in [&self.canvas, &self.wide].into_iter().zip(plan) {
            let Some(shown) = shown else { continue };
            let (floor, most) = if shown.canvas { (canvas::WIDTH, 720) } else { (animated_art::WIDTH, animated_art::MAX_SIDE) };
            let width = self.cover_width(floor, most);
            // Drawn larger now, it is opened again and carries on from its
            // place; its last frame stays until the first new one.
            let playing = slot.borrow().as_ref().filter(|m| shown.is(m)).map(|m| (m.width, m.clip.place()));
            if playing.is_some_and(|(had, _)| had >= width) {
                continue;
            }
            let from = playing.map_or(Duration::ZERO, |(_, place)| place);
            let motion = self.start_clip(shown.path, width, shown.panel, shown.wide, from);
            *slot.borrow_mut() = Some(motion);
        }
    }

    /// Whether each of the clips playing is one that `plan` has too.
    pub(crate) fn clips_kept(&self, plan: Option<&Plan>) -> [bool; 2] {
        let kept = |slot: usize| {
            let motion = [&self.canvas, &self.wide][slot].borrow();
            plan.and_then(|plan| plan[slot].as_ref()).zip(motion.as_ref()).is_some_and(|(shown, motion)| shown.is(motion))
        };
        [kept(0), kept(1)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_kind_a_song_has_shows() {
        use CoverKind::{Animated, Canvas};
        let (apple, spotify) = (Some(PathBuf::from("a.mp4")), Some(PathBuf::from("s.mp4")));
        let both = Clips { apple: apple.clone(), spotify: spotify.clone() };
        // Each clip as its name, then whether the panel and the expanded view show it.
        let views = |clips: &Clips, order: &[CoverKind]| plan(clips.clone(), order).map(|shown| shown.map(|s| (s.path.to_string_lossy().into_owned(), s.panel, s.wide)));
        let (a, s) = (|panel, wide| Some(("a.mp4".to_string(), panel, wide)), Some(("s.mp4".to_string(), true, false)));
        assert_eq!(views(&both, &[Canvas, Animated]), [s.clone(), a(false, true)]);
        // One both views show plays once for both.
        assert_eq!(views(&both, &[Animated, Canvas]), [a(true, true), None]);
        assert_eq!(views(&both, &[Canvas]), [s.clone(), None]);
        assert_eq!(views(&Clips { apple, spotify: None }, &[Canvas, Animated]), [a(true, true), None]);
        assert_eq!(views(&Clips { apple: None, spotify }, &[Animated, Canvas]), [s, None]);
        assert_eq!(views(&both, &[]), [None, None]);
    }
}
