//! Sharing a transition as a link (docs/transition-share.md): Share
//! transition in the playing song's menu and in the mix editor, and
//! opening a shared link, which plays the two songs mixed as shared.

use crate::{on_ui, App};
use std::rc::Rc;
use tonearm_core::innertube::model::Item;
use tonearm_core::next_song::Mixing;
use tonearm_core::transition::{Preset, Settings};
use tonearm_core::transition_share;

/// For this long into a song that mixed in, Share transition shares that
/// mix rather than the next one.
const JUST_MIXED: f32 = 60.0;

impl App {
    /// The mix the playing song's Share transition means: the one it came
    /// in by, early in the song, otherwise the one into the next song.
    /// None unless the songs mix.
    pub(crate) fn share_pair(&self) -> Option<(Item, Item)> {
        if !matches!(self.mixing(), Mixing::Mix(_)) {
            return None;
        }
        let position = self.audio.status.position_ms.load(std::sync::atomic::Ordering::SeqCst) as f32 / 1000.0;
        let player = self.player.borrow();
        let items = player.queue.items();
        let at = player.queue.index();
        let song = |i: usize| items.get(i).filter(|item| item.video_id.is_some()).cloned();
        if position < JUST_MIXED && at > 0 {
            if let (Some(a), Some(b)) = (song(at - 1), song(at)) {
                return Some((a, b));
            }
        }
        Some((song(at)?, song(player.queue.follows()?)?))
    }

    /// The playing song's Share transition.
    pub(crate) fn share_playing_transition(self: &Rc<Self>) {
        let Some((out, inn)) = self.share_pair() else {
            self.toast("Nothing is mixing right now");
            return;
        };
        let settings = self.transition_settings(out.video_id.as_deref().unwrap_or_default(), inn.video_id.as_deref().unwrap_or_default());
        self.share_between(out, inn, settings);
    }

    /// Renders and uploads the mix from `out` into `inn` by `settings`, off
    /// the UI thread, then puts its link on the clipboard.
    pub(crate) fn share_between(self: &Rc<Self>, out: Item, inn: Item, settings: Settings) {
        let Some(resolver) = self.resolver.clone() else {
            self.toast("Playback is not set up yet");
            return;
        };
        let seconds = self.mix_length();
        self.toast("Making a link to the transition…");
        self.api.run(move || {
            let auto = settings.preset == Preset::Auto;
            let result = transition_share::share(resolver.as_ref(), &out, &inn, settings, seconds, auto);
            on_ui(move |app| match result {
                Ok(link) if crate::party::copy_text(&link) => app.toast("Link to the transition copied"),
                Ok(link) => app.toast(format!("Share this link: {link}")),
                Err(e) => app.toast_problem(format!("Couldn't share the transition: {e}")),
            });
        });
    }

    /// A shared transition's link: plays its first song from a little
    /// before the mix, mixing into the second as it was shared.
    pub(crate) fn open_shared_transition(self: &Rc<Self>, id: String) {
        self.toast("Opening the shared transition…");
        self.api.run(move || {
            let result = transition_share::open(&id);
            on_ui(move |app| match result {
                Ok(shared) => app.play_shared_transition(shared),
                Err(e) => app.toast_problem(format!("Couldn't open the transition: {e}")),
            });
        });
    }

    fn play_shared_transition(self: &Rc<Self>, shared: transition_share::Opened) {
        let (Some(a), Some(b)) = (shared.out.video_id.clone(), shared.inn.video_id.clone()) else { return };
        // As a remote's transition play button does: these two, mixed by
        // the shared settings while either plays.
        *self.previewing.borrow_mut() = Some((a, b, shared.settings));
        self.forget_plan();
        self.start_queue(
            vec![shared.out, shared.inn],
            0,
            crate::PlayingFrom::keyed(crate::tonearm_connect::CONNECT_MIX_KEY),
            false,
            Some(shared.start as f32),
        );
    }
}
