//! Sharing a transition as a link (docs/transition-share.md): Share
//! transition in the playing song's menu and in the mix editor, and
//! opening a shared link, which plays the two songs mixed as shared.

use crate::{mix::MixSettings, pages, song, song_item, PreviewMix, Tonearm, TonearmError};
use std::sync::atomic::Ordering;
use tonearm_core::innertube::model::Item;
use tonearm_core::next_song::Mixing;
use tonearm_core::transition::{Preset, Settings};
use tonearm_core::transition_share;

/// For this long into a song that mixed in, Share transition shares that
/// mix rather than the next one.
const JUST_MIXED_MS: u64 = 60_000;

impl Tonearm {
    /// The mix the playing song's Share transition means: the one it came
    /// in by, early in the song, otherwise the one into the next song.
    /// None unless the songs mix.
    pub(crate) fn share_pair(&self) -> Option<(Item, Item)> {
        if !matches!(self.mixing(), Mixing::Mix(_)) {
            return None;
        }
        let position = self.audio.status.position_ms.load(Ordering::SeqCst);
        let queue = self.queue.lock().unwrap();
        let items = queue.items();
        let at = queue.index();
        if position < JUST_MIXED_MS && at > 0 {
            if let (Some(a), Some(b)) = (items.get(at - 1), items.get(at)) {
                return Some((song_item(a), song_item(b)));
            }
        }
        let next = queue.follows()?;
        Some((song_item(items.get(at)?), song_item(items.get(next)?)))
    }

    /// The settings the player mixes `out` into `inn` by: a preview's, or
    /// the pair's own.
    fn share_settings(&self, out: &str, inn: &str) -> Settings {
        let preview = self
            .preview_mix
            .lock()
            .unwrap()
            .as_ref()
            .filter(|p| p.from == out && p.to == inn)
            .map(|p| p.settings);
        let (a, b) = (tonearm_core::library::analysis(out), tonearm_core::library::analysis(inn));
        tonearm_core::transition::settings_between(out, inn, true, a.as_ref(), b.as_ref(), preview)
    }

    fn share(&self, out: &Item, inn: &Item, settings: Settings) -> Result<String, TonearmError> {
        let seconds = tonearm_core::next_song::mix_length(tonearm_core::settings::crossfade());
        let auto = settings.preset == Preset::Auto;
        Ok(transition_share::share(self.resolver.as_ref(), out, inn, settings, seconds, auto)?)
    }
}

#[uniffi::export]
impl Tonearm {
    /// Whether the playing song's menu offers Share transition.
    pub fn can_share_transition(&self) -> bool {
        self.share_pair().is_some()
    }

    /// The playing song's Share transition: renders and uploads the mix,
    /// and answers its link. Blocks for a few seconds.
    pub fn share_playing_transition(&self) -> Result<String, TonearmError> {
        let (out, inn) = self.share_pair().ok_or_else(|| "Nothing is mixing right now".to_string())?;
        let settings = self.share_settings(out.video_id.as_deref().unwrap_or_default(), inn.video_id.as_deref().unwrap_or_default());
        self.share(&out, &inn, settings)
    }

    /// The mix editor's Share: the transition as it is on screen, saved or
    /// not. Blocks for a few seconds.
    pub fn share_edited_transition(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
    ) -> Result<String, TonearmError> {
        let settings = Settings::try_from(&settings)?;
        self.share(&pages::core_item(&from), &pages::core_item(&to), settings)
    }

    /// The id in a shared transition's link, or None for any other link.
    pub fn transition_id_from(&self, link: String) -> Option<String> {
        transition_share::id_from_link(&link)
    }

    /// A shared transition's link: plays its first song from a little
    /// before the mix, mixing into the second as it was shared. Blocks
    /// while it looks the link up.
    pub fn open_shared_transition(&self, id: String) -> Result<(), TonearmError> {
        let shared = transition_share::open(&id)?;
        let (Some(out), Some(inn)) = (song(&shared.out), song(&shared.inn)) else {
            return Err("This link has no songs".to_string().into());
        };
        // As a remote's transition play button does: these two, from that
        // far in, mixed by the shared settings while either plays.
        let start_ms = (shared.start * 1000.0) as u64;
        *self.resume_at.lock().unwrap() = Some((out.video_id.clone(), start_ms));
        let (from, to) = (out.video_id.clone(), inn.video_id.clone());
        self.start_list(vec![out, inn], 0, None, true, true)?;
        *self.preview_mix.lock().unwrap() = Some(PreviewMix {
            from,
            to,
            settings: shared.settings,
            out_start: 0.0,
            in_from: 0.0,
            speed: 1.0,
            left: 0.0,
            right: 0.0,
        });
        self.plans.lock().unwrap().forget();
        Ok(())
    }
}
