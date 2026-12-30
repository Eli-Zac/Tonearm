//! Mix mode on playlists, and the transition editor.
//!
//! A playlist in mix mode shows each song's tempo and key, and a chip
//! between songs naming the transition from one into the next: Auto, or a
//! style chosen in the editor. Songs played from it mix into each other
//! even with crossfade off. The choices are kept per pair of songs in the
//! library database, so a transition sounds the same wherever the two meet.

use crate::analysis::Analysis;
use crate::innertube::model::Item;
use crate::transition::{self, Preset, Settings};
use crate::{credits, library, on_ui, App, AppWindow, MixSong, Place, PlayingFrom, SaveChoice};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    /// The open editor played a preview of its own. Closing it ends only
    /// such a preview: one a row's play button started before it opened
    /// plays on.
    static EDITOR_PLAYED: Cell<bool> = const { Cell::new(false) };
}
use std::time::Instant;

use tonearm_core::mix_editor::{save_menu, to_keep, SaveAct, Shown, Verified, PREVIEW_LEAD};
use tonearm_core::queue::Queue;
use tonearm_core::undo::History;

/// How long after a preview starts its lead-in still follows the plan.
const REALIGN_FOR: std::time::Duration = std::time::Duration::from_secs(20);

/// The queue and the place in it, set aside while the editor's preview plays
/// its two songs alone, and whether it was playing.
pub struct Held {
    pub session: tonearm_core::session::Session,
    pub(crate) playing_from: PlayingFrom,
    pub(crate) playing: bool,
}

/// A preview under way: how to find its place on the editor's picture.
pub struct PreviewTrack {
    from: String,
    to: String,
    /// Where the mix starts in the song going out, and the next song
    /// starts from, in each song's own seconds.
    out_start: f64,
    in_from: f64,
    /// The next song's speed through the mix.
    speed: f64,
    /// The picture's left and right edges, in seconds of the transition.
    left: f64,
    right: f64,
    /// When the preview began, as only its own lead-in is moved.
    began: Instant,
}

/// The transition being edited.
pub struct Editing {
    from: Item,
    to: Item,
    /// As shown, and as saved, to tell whether there is anything to save.
    settings: Settings,
    saved: Settings,
    /// The editor's undo and redo.
    history: History<Settings>,
    /// Opened on a reported mix or from the Mix studio, where verifying is
    /// the usual end.
    to_verify: bool,
    /// The verified mix for the pair and whether one is kept here, read
    /// once, as the editor redraws with every drag.
    verified: Option<Settings>,
    has_own: bool,
}

/// What the editor shows of a mix, and how far apart in it the beats are that
/// a dragged song snaps to, the old song's and the new one's.
struct EditorView {
    data: tonearm_core::mix_editor::EditorData,
    snap_step: f64,
    in_step: f64,
}

/// A key's colour on the Camelot wheel: round the hue circle by number,
/// paler for the majors.
pub fn key_color(camelot: &str) -> slint::Color {
    let color = tonearm_core::mix_editor::key_color(camelot);
    slint::Color::from_rgb_u8((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn choices<T>(list: &[(T, &str)]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(list.iter().map(|(_, name)| SharedString::from(*name)).collect::<Vec<_>>()))
}

impl App {
    /// Whether the open page is a playlist in mix mode.
    fn page_mixing(&self) -> bool {
        self.ui.get_header().mixing
    }

    /// Marks a playlist's header as able to mix, and whether it does.
    pub fn show_mix_header(&self, data: &mut crate::PageHeader, playlist: bool) {
        let key = self.page_key();
        // Tonearm Mixes always mix: the button stays on.
        data.mix_locked = playlist && tonearm_core::dj::is_dj(&key);
        data.can_mix = playlist;
        data.mixing = playlist && (data.mix_locked || self.mixed_playlists.borrow().contains(&key));
    }

    /// The Mix button on a playlist.
    pub fn toggle_mix(self: &Rc<Self>) {
        let key = self.page_key();
        if key.is_empty() || tonearm_core::dj::is_dj(&key) {
            return;
        }
        let on = !self.mixed_playlists.borrow().contains(&key);
        self.set_playlist_mix(key, on);
    }

    /// Mix mode on or off for the playlist `key`, open or not.
    pub(crate) fn set_playlist_mix(self: &Rc<Self>, key: String, on: bool) {
        if on {
            self.mixed_playlists.borrow_mut().insert(key.clone());
        } else {
            self.mixed_playlists.borrow_mut().remove(&key);
        }
        library::note_mixed(&key, on);
        {
            let key = key.clone();
            self.disk.run(move || library::set_playlist_mix(&key, on));
        }
        // The sidebar's mark and "Mixed playlist" line follow at once.
        self.show_quick_access();
        // To the Tonearm account, for the other devices.
        self.sync_settings_soon();
        let open = self.page_key() == key;
        if open {
            let mut header = self.ui.get_header();
            header.mixing = on;
            self.ui.set_header(header);
        }
        if self.playing_from.borrow().key == key {
            self.forget_plan();
        }
        if open {
            self.show_mix_rows();
        }
        if on {
            self.toast_icon(crate::ToastIcon::Mix, "Mix mode on");
        }
    }

    /// Fills in each song's tempo and key and the transition chips, on a
    /// playlist in mix mode. Songs not analyzed yet say why. With `queue`,
    /// songs already on this computer are queued for analysis first.
    pub fn show_mix_rows(&self) {
        self.mix_rows(true, None);
        // Transition chips came or went, and rows with them, as when
        // Recommended fills: the list's height changed.
        self.tally_rows();
    }

    /// As `show_mix_rows`, for songs found late in a long list: only those
    /// page items and the rows before them (their chip points at the next
    /// song) are looked at, not the whole list.
    pub fn show_mix_rows_of(&self, changed: &std::collections::HashSet<usize>) {
        self.mix_rows(true, Some(changed));
        self.tally_rows();
    }

    /// As `show_mix_rows`, for the analyzer's news: queues nothing more.
    pub fn refresh_mix_rows(&self) {
        self.mix_rows(false, None);
    }

    /// As `refresh_mix_rows`, for the songs still without a tempo and key and
    /// the one the news is about: the analyzer sends news many times a song,
    /// and a whole long list read each time held the window up.
    pub fn refresh_waiting_rows(&self, video_id: Option<&str>) {
        let waiting = {
            let page = self.page.borrow();
            let rows = page.rows.clone();
            self.page_songs()
                .iter()
                .filter(|(id, item)| {
                    (video_id.is_some() && item.video_id.as_deref() == video_id)
                        || matches!(page.places.get(*id), Some(Place::Row(row)) if rows.row_data(*row).is_some_and(|d| d.analysis != 0))
                })
                .map(|(id, _)| *id)
                .collect()
        };
        self.mix_rows(false, Some(&waiting));
    }

    fn mix_rows(&self, queue: bool, only: Option<&std::collections::HashSet<usize>>) {
        // Out of mix mode the rows keep what they had, so they can close the
        // room for it smoothly rather than be emptied first.
        if !self.page_mixing() {
            return;
        }
        let mut songs = self.page_songs();
        // A row's chip names the song after it, so the row before a changed
        // one is as stale as the changed one.
        let wanted: Vec<bool> = match only {
            None => vec![true; songs.len()],
            Some(only) => (0..songs.len())
                .map(|n| only.contains(&songs[n].0) || songs.get(n + 1).is_some_and(|(next, _)| only.contains(next)))
                .collect(),
        };
        let next_ids: Vec<Option<String>> = (0..songs.len()).map(|n| songs.get(n + 1).and_then(|(_, i)| i.video_id.clone())).collect();
        let positions: Vec<usize> = (0..songs.len()).filter(|n| wanted[*n]).collect();
        songs = positions.iter().map(|n| songs[*n].clone()).collect();
        let ids: Vec<String> = songs.iter().filter_map(|(_, item)| item.video_id.clone()).collect();
        let summaries = library::summaries(&ids);
        // Songs already on this computer can be worked out now, so they
        // show as waiting rather than missing.
        // Videos are never analysed, as when they play.
        if queue {
            let song_ids = songs
                .iter()
                .filter(|(_, item)| !tonearm_core::innertube::is_video(item))
                .filter_map(|(_, item)| item.video_id.as_ref());
            for id in song_ids {
                if !summaries.contains_key(id) {
                    crate::analysis::request(id);
                }
            }
        }
        // The playlist's own songs not on this computer are fetched for the
        // analyzer too, ahead of the suggestions under it, so its mixes are
        // ready before it plays them. Ten at a time keeps a long playlist
        // from fetching everything.
        let ahead: Vec<String> = if queue {
            songs
                .iter()
                .filter(|(_, item)| !tonearm_core::innertube::is_video(item))
                .filter_map(|(_, item)| item.video_id.clone())
                .filter(|id| {
                    !summaries.contains_key(id) && crate::analysis::progress(id) == crate::analysis::Progress::Idle
                })
                .take(10)
                .collect()
        } else {
            Vec::new()
        };
        let pairs: Vec<(&str, &str)> = songs
            .iter()
            .enumerate()
            .map(|(at, (_, item))| (item.video_id.as_deref().unwrap_or(""), next_ids[positions[at]].as_deref().unwrap_or("")))
            .collect();
        let mixes = library::pair_mixes(&pairs);
        let page = self.page.borrow();
        let rows = page.rows.clone();
        for (at, (id, item)) in songs.iter().enumerate() {
            let Some(Place::Row(row)) = page.places.get(*id) else {
                continue;
            };
            let Some(mut data) = rows.row_data(*row) else {
                continue;
            };
            let video_id = item.video_id.as_deref().unwrap_or("");
            let (bpm, camelot) = summaries.get(video_id).map(library::Summary::shown).unwrap_or_default();
            // 0 known, 1 being analyzed here, 2 waiting, 3 nothing to
            // analyze yet, 4 coming from the community's analyses.
            // A video is never analysed, so it waits for nothing: its
            // tempo and key are just left empty.
            let video = tonearm_core::innertube::is_video(item);
            let state = if video || summaries.contains_key(video_id) {
                0
            } else {
                match crate::analysis::progress(video_id) {
                    crate::analysis::Progress::Working => 1,
                    crate::analysis::Progress::Waiting => 2,
                    // Its sound is on its way to the analyzer.
                    crate::analysis::Progress::Idle if ahead.iter().any(|a| a == video_id) || crate::recommend::is_fetching(video_id) => 2,
                    crate::analysis::Progress::Idle => 3,
                    crate::analysis::Progress::Fetching => 4,
                }
            };
            let fraction = if state == 1 { crate::analysis::fraction(video_id) } else { 0.0 };
            let next = next_ids[positions[at]].as_deref();
            let mix = match next {
                Some(_) => mixes[at].0.as_ref().map_or("Auto", |s| s.label()).to_string(),
                None => String::new(),
            };
            // A mix the correction library has for the pair, whoever kept it.
            let verified = next.is_some() && mixes[at].1;
            if data.bpm.as_str() == bpm
                && data.camelot.as_str() == camelot
                && data.mix.as_str() == mix
                && data.mix_verified == verified
                && data.analysis == state
                && (data.analysis_progress - fraction).abs() < 0.005
            {
                continue;
            }
            data.key_color = key_color(&camelot);
            data.bpm = bpm.into();
            data.camelot = camelot.into();
            data.mix = mix.into();
            data.mix_verified = verified;
            data.analysis = state;
            data.analysis_progress = fraction;
            rows.set_row_data(*row, data);
        }
        // Suggestions under the playlist: tempo and key too, but no chip.
        let extras: Vec<(usize, String)> = page
            .items
            .iter()
            .zip(&page.places)
            .filter_map(|(item, place)| match place {
                Place::Extra(row) => item.video_id.clone().map(|v| (*row, v)),
                _ => None,
            })
            .collect();
        drop(page);
        // Songs found late are the list's own: the suggestions under it are
        // as they were.
        if only.is_some() && queue {
            return;
        }
        let extra_ids: Vec<String> = extras.iter().map(|(_, v)| v.clone()).collect();
        let summaries = if extras.is_empty() { Default::default() } else { library::summaries(&extra_ids) };
        if queue {
            // One queue, the playlist's own songs first.
            let missing = extra_ids.iter().filter(|v| !summaries.contains_key(*v)).cloned();
            self.analyze_recommended(ahead.into_iter().chain(missing).collect());
        }
        if extras.is_empty() {
            return;
        }
        for (row, video_id) in extras {
            let Some(mut data) = rows.row_data(row) else {
                continue;
            };
            let (bpm, camelot) = summaries.get(&video_id).map(library::Summary::shown).unwrap_or_default();
            let state = if summaries.contains_key(&video_id) {
                0
            } else {
                match crate::analysis::progress(&video_id) {
                    crate::analysis::Progress::Working => 1,
                    crate::analysis::Progress::Waiting => 2,
                    crate::analysis::Progress::Fetching => 4,
                    // Its sound is still being fetched for the analyzer.
                    crate::analysis::Progress::Idle if crate::recommend::is_fetching(&video_id) => 2,
                    crate::analysis::Progress::Idle => 3,
                }
            };
            let fraction = if state == 1 { crate::analysis::fraction(&video_id) } else { 0.0 };
            if data.bpm.as_str() == bpm
                && data.camelot.as_str() == camelot
                && data.analysis == state
                && (data.analysis_progress - fraction).abs() < 0.005
            {
                continue;
            }
            data.key_color = key_color(&camelot);
            data.bpm = bpm.into();
            data.camelot = camelot.into();
            data.analysis = state;
            data.analysis_progress = fraction;
            rows.set_row_data(row, data);
        }
    }

    // ---------------------------------------------------------------- editor

    /// Hovering a queued or not yet analyzed song offers this: analyzes it
    /// before anything else waiting. A song not on this computer has its
    /// sound fetched first.
    pub fn analyse_now(self: &Rc<Self>, id: usize) {
        let Some(video_id) = self.page.borrow().items.get(id).and_then(|i| i.video_id.clone()) else {
            return;
        };
        if crate::offline::saved_file(&video_id).is_some() {
            crate::analysis::request_at(&video_id, crate::analysis::Priority::Now);
        } else {
            self.analyze_now(video_id);
        }
        self.refresh_mix_rows();
    }

    /// The chip under a song: edits the transition into the song after it.
    pub fn edit_mix(self: &Rc<Self>, id: usize) {
        if self.ask_to_swap(id, false) {
            return;
        }
        self.open_row_editor(id);
    }

    /// Whether the editor is open on the transition after the song `id`.
    /// None when the editor is not open.
    fn editor_on(&self, id: usize) -> Option<bool> {
        if self.ui.get_panel() != 4 {
            return None;
        }
        let editing = self.editing.borrow();
        let e = editing.as_ref()?;
        let songs = self.page_songs();
        let n = songs.iter().position(|(i, _)| *i == id);
        let pair = n.and_then(|n| Some((&songs.get(n)?.1, &songs.get(n + 1)?.1)));
        Some(pair.is_some_and(|(a, b)| a.video_id == e.from.video_id && b.video_id == e.to.video_id))
    }

    /// Before the editor moves to the transition after the song `id`: with
    /// changes not saved on another, asks first, and true. A Discard comes
    /// back to `swap_mix`.
    fn ask_to_swap(&self, id: usize, play: bool) -> bool {
        let ask = self.editor_on(id) == Some(false) && self.ui.get_mix_changed();
        if ask {
            self.ui.invoke_ask_mix_swap(id as i32, play);
        }
        ask
    }

    /// The changes in the editor discarded for the transition after the
    /// song `id`: opens that one, and plays it when `play` was clicked.
    pub fn swap_mix(self: &Rc<Self>, id: usize, play: bool) {
        self.open_row_editor(id);
        if play {
            self.preview_mix(id);
        }
    }

    fn open_row_editor(self: &Rc<Self>, id: usize) {
        let songs = self.page_songs();
        let Some(n) = songs.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let (Some((_, from)), Some((_, to))) = (songs.get(n), songs.get(n + 1)) else {
            return;
        };
        let (from, to) = (from.clone(), to.clone());
        self.open_editor(id, &from, songs[n + 1].0, &to);
    }

    /// For testing the editor without a mixed playlist:
    /// `TONEARM_TEST_MIX=<video id>,<video id>` opens it on those two songs
    /// as the app starts. Their names show as their ids.
    pub fn test_mix_editor(self: &Rc<Self>) {
        let Some(pair) = std::env::var("TONEARM_TEST_MIX").ok() else {
            return;
        };
        let mut ids = pair.split(',').map(str::trim);
        let (Some(a), Some(b)) = (ids.next(), ids.next()) else {
            return;
        };
        let song = |id: &str| Item { title: id.to_string(), video_id: Some(id.to_string()), ..Default::default() };
        self.open_editor(usize::MAX, &song(a), usize::MAX, &song(b));
    }

    /// The editor on the transition from `from` into `to`; the ids are
    /// their places on the page, for their covers.
    pub(crate) fn open_editor(self: &Rc<Self>, from_id: usize, from: &Item, to_id: usize, to: &Item) {
        let to_verify = self.edit_to_verify.take();
        let (Some(a), Some(b)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return;
        };
        let saved = library::played_mix(a, b).unwrap_or_else(|| self.auto_settings(a, b));
        self.ui.set_mix_problem("".into());
        // A song with no analysis yet gets one now, so its waveform fills in
        // where the editor shows a skeleton.
        for id in [a, b] {
            if self.analysis_of(id).is_none() {
                self.analyse_first(id);
            }
        }
        let songs = [a.to_string(), b.to_string()];
        self.api.run(move || {
            // Not a short circuit: both are wanted.
            if songs.iter().filter(|id| tonearm_core::karaoke::singing::find(id)).count() > 0 {
                on_ui(|app| app.show_editor());
            }
        });
        EDITOR_PLAYED.set(false);
        *self.editing.borrow_mut() = Some(Editing {
            from: from.clone(),
            to: to.clone(),
            settings: saved,
            saved,
            history: History::default(),
            to_verify,
            verified: library::library_mix(a, b),
            has_own: library::transition(a, b).is_some(),
        });
        let ui = &self.ui;
        ui.set_mix_presets(ModelRc::new(VecModel::from(
            Preset::OFFERED.iter().map(|p| SharedString::from(p.name())).collect::<Vec<_>>(),
        )));
        ui.set_mix_volumes(choices(&transition::VOLUME_CHOICES));
        ui.set_mix_eqs(choices(&transition::EQ_CHOICES));
        ui.set_mix_filters(choices(&transition::FILTER_CHOICES));
        ui.set_mix_effects(choices(&transition::EFFECT_CHOICES));
        ui.set_mix_loops(choices(&transition::LOOP_CHOICES));
        ui.set_mix_lengths(choices(&transition::LENGTH_CHOICES));
        ui.set_mix_from(self.mix_song(from_id, from, false));
        ui.set_mix_to(self.mix_song(to_id, to, true));
        ui.set_mix_loading(self.editor_analysing());
        self.show_editor();
        ui.invoke_open_mix_panel();
    }

    /// The seek bar band's Edit transition: the editor on the mix from the
    /// song playing into the one after it, or on the mix playing now while
    /// one does, here or, as a remote, on the device it controls.
    pub(crate) fn edit_next_mix(self: &Rc<Self>) {
        let pair = if self.connect_showing() {
            self.connect_remote_pair()
        } else if let Some(pair) = self.mix_playing_pair() {
            Some(pair)
        } else {
            let next = self.crossfade_target().map(|(at, _)| at);
            let player = self.player.borrow();
            player.queue.current().cloned().zip(next.and_then(|at| player.queue.items().get(at).cloned()))
        };
        match pair {
            Some((from, to)) => self.open_editor(usize::MAX, &from, usize::MAX, &to),
            None => self.toast("Nothing plays after this song"),
        }
    }

    /// Whether the mix ahead can be turned off for this play: one played
    /// here, not on the device this one shows or by a Party's host, and not
    /// already under way.
    pub(crate) fn can_skip_mix(&self) -> bool {
        !self.connect_showing() && !self.party_guest() && self.mix_playing_pair().is_none() && self.mixing().is_mix() && self.crossfade_target().is_some()
    }

    /// The playing song plays to its end this time, and the next one starts
    /// after it, unmixed. Played again, they mix as ever.
    pub(crate) fn skip_next_mix(self: &Rc<Self>) {
        // The menu may have been open while the mix began.
        if !self.can_skip_mix() {
            return self.toast("The mix has already started");
        }
        let Some((_, next)) = self.crossfade_target() else { return };
        *self.skipped_mix.borrow_mut() = Some((self.player.borrow().generation, next));
        self.toast_with("These two songs won't mix this time", "Undo", |app| {
            app.skipped_mix.borrow_mut().take();
        });
    }

    /// Whether the mix from this play of the song into the one now next was
    /// turned off.
    pub(crate) fn mix_skipped(&self) -> bool {
        let skipped = self.skipped_mix.borrow();
        let Some((generation, next)) = skipped.as_ref() else { return false };
        *generation == self.player.borrow().generation && self.crossfade_target().is_some_and(|(_, id)| id == *next)
    }

    /// The song going out and the one coming in while a mix plays: the
    /// queue has already moved on to the new song by then.
    fn mix_playing_pair(&self) -> Option<(Item, Item)> {
        let id = self
            .outgoing
            .borrow()
            .as_ref()
            .filter(|o| o.mix && Instant::now() < o.until)
            .map(|o| o.video_id.clone())?;
        let player = self.player.borrow();
        let to = player.queue.current().cloned()?;
        // The nearest song before the new one, as the queue can hold a song twice.
        let at = player.queue.index().min(player.queue.items().len());
        let from = player.queue.items()[..at].iter().rev().find(|i| i.video_id.as_deref() == Some(id.as_str())).cloned()?;
        Some((from, to))
    }

    /// Analyses a song ahead of everything else waiting. One saved here is
    /// queued; any other has its sound fetched first, as it would not be
    /// analysed before it was played.
    pub(crate) fn analyse_first(&self, id: &str) {
        if crate::offline::saved_file(id).is_some() {
            crate::analysis::request_at(id, crate::analysis::Priority::Now);
        } else {
            self.analyze_now(id.to_string());
        }
    }

    /// Whether the editor is open on a transition with a song still to be
    /// analysed. Its preview can not start until both are.
    fn editor_analysing(&self) -> bool {
        self.editing.borrow().is_some() && self.ui.get_mix_problem().is_empty() && {
            let ui = &self.ui;
            !ui.get_mix_from().analysed || !ui.get_mix_to().analysed
        }
    }

    /// A song of the transition being edited can't be fetched, so it won't
    /// be analysed: the editor says why, and stops waiting for it.
    pub(crate) fn editor_song_failed(&self, video_id: &str, message: &str) {
        let of_editor = self.editing.borrow().as_ref().is_some_and(|e| [&e.from, &e.to].iter().any(|s| s.video_id.as_deref() == Some(video_id)));
        if of_editor {
            self.ui.set_mix_problem(message.into());
            self.ui.set_mix_loading(false);
        }
    }

    /// Each tick: while the editor waits on an analysis, its play button
    /// shows the outline running round it, as when the songs are opening.
    /// `show_playhead` does the same once a song has loaded, and this is for
    /// when none has.
    pub fn show_editor_loading(&self) {
        if !self.editor_analysing() {
            // The editor closed while it waited: nothing to load.
            if self.ui.get_mix_loading() && self.editing.borrow().is_none() && !self.ui.get_buffering() {
                self.ui.set_mix_loading(false);
            }
            return;
        }
        let ui = &self.ui;
        if !ui.get_mix_loading() {
            ui.set_mix_loading(true);
        }
        let from = self.spinner_from.get().unwrap_or_else(Instant::now);
        self.spinner_from.set(Some(from));
        let turn = from.elapsed().as_secs_f64() % 1.0;
        ui.set_mix_spinner(spinner(turn).into());
    }

    /// An analysis finished. If the editor has that song open, its tempo, key
    /// and waveform fill in where the skeleton was, and an Auto transition
    /// follows what the songs turned out to be.
    pub fn editor_analysis_ready(&self, video_id: &str) {
        let (from, to) = {
            let editing = self.editing.borrow();
            let Some(e) = editing.as_ref() else {
                return;
            };
            (e.from.video_id.clone(), e.to.video_id.clone())
        };
        if from.as_deref() != Some(video_id) && to.as_deref() != Some(video_id) {
            return;
        }
        let ui = &self.ui;
        for (id, get, set) in [
            (
                from.as_deref(),
                AppWindow::get_mix_from as fn(&AppWindow) -> MixSong,
                AppWindow::set_mix_from as fn(&AppWindow, MixSong),
            ),
            (to.as_deref(), AppWindow::get_mix_to, AppWindow::set_mix_to),
        ] {
            let Some(id) = id else { continue };
            let found = self.analysis_of(id);
            let summary = tonearm_core::mix_editor::song_info(found.as_deref());
            let mut song = get(ui);
            song.bpm = summary.bpm.into();
            song.camelot = summary.camelot.into();
            song.key_color = slint::Color::from_rgb_u8(
                (summary.key_color >> 16) as u8,
                (summary.key_color >> 8) as u8,
                summary.key_color as u8,
            );
            song.analysed = found.is_some();
            set(ui, song);
        }
        // Both ready: the play button stops loading.
        ui.set_mix_loading(self.editor_analysing());
        if let (Some(a), Some(b)) = (from.as_deref(), to.as_deref()) {
            let auto = self.auto_settings(a, b);
            if let Some(e) = self.editing.borrow_mut().as_mut() {
                if e.settings.preset == Preset::Auto {
                    let bars = e.settings.bars;
                    e.settings = auto;
                    e.settings.bars = bars;
                }
                if e.saved.preset == Preset::Auto {
                    e.saved = auto;
                }
            }
        }
        self.show_editor();
    }

    /// What Auto picks for two songs.
    fn auto_settings(&self, from: &str, to: &str) -> Settings {
        let out = self.analysis_of(from);
        let inn = self.analysis_of(to);
        Settings::auto(out.as_deref(), inn.as_deref(), true)
    }

    /// One side of the editor: `to` for the song mixed into. Its cover is
    /// the page row's at `id`, or for a song not on the page (from the seek
    /// bar or Mixes to fix) fetched from its own.
    fn mix_song(self: &Rc<Self>, id: usize, item: &Item, to: bool) -> MixSong {
        let art = {
            let page = self.page.borrow();
            match page.places.get(id) {
                Some(Place::Row(row)) => page.rows.row_data(*row).map(|r| (r.item.art, r.item.has_art)),
                _ => None,
            }
        };
        let art = art.or_else(|| {
            let video_id = item.video_id.as_deref().and_then(|v| <[u8; 11]>::try_from(v.as_bytes()).ok())?;
            let image = self.thumb(&item.thumb, 48, crate::Target::EditorCover { to, video_id })?;
            Some((image, true))
        });
        let found = item.video_id.as_deref().and_then(|v| self.analysis_of(v));
        let summary = tonearm_core::mix_editor::song_info(found.as_deref());
        let (art, has_art) = art.unwrap_or_default();
        MixSong {
            title: item.title.as_str().into(),
            artist: credits(item).0.into(),
            art,
            has_art,
            bpm: summary.bpm.into(),
            key_color: slint::Color::from_rgb_u8(
                (summary.key_color >> 16) as u8,
                (summary.key_color >> 8) as u8,
                summary.key_color as u8,
            ),
            camelot: summary.camelot.into(),
            analysed: found.is_some(),
            // `show_editor` fills it in, as it depends on the choices.
            warning: Default::default(),
        }
    }

    /// An editor cover came in: shown if the editor is still on that song.
    pub(crate) fn show_editor_cover(&self, to: bool, video_id: &str, image: slint::Image) {
        let still = self.editing.borrow().as_ref().is_some_and(|e| {
            let side = if to { &e.to } else { &e.from };
            side.video_id.as_deref() == Some(video_id)
        });
        if !still {
            return;
        }
        let (get, set): (fn(&AppWindow) -> MixSong, fn(&AppWindow, MixSong)) =
            if to { (AppWindow::get_mix_to, AppWindow::set_mix_to) } else { (AppWindow::get_mix_from, AppWindow::set_mix_from) };
        let mut song = get(&self.ui);
        song.art = image;
        song.has_art = true;
        set(&self.ui, song);
    }

    /// Plays the end of the song `id` into the one after it on the page,
    /// through their transition. The rest of the page follows as the queue,
    /// in order.
    pub fn preview_mix(self: &Rc<Self>, id: usize) {
        let songs = self.page_songs();
        let Some(n) = songs.iter().position(|(i, _)| *i == id) else {
            return;
        };
        let (Some((_, from)), Some((_, to))) = (songs.get(n), songs.get(n + 1)) else {
            return;
        };
        let (Some(a), Some(b)) = (from.video_id.clone(), to.video_id.clone()) else {
            return;
        };
        self.preview_starting(from, to);
        let items: Vec<Item> = songs[n..].iter().map(|(_, item)| item.clone()).collect();
        let from = self.playing_from_here();
        self.when_analysed([a, b], move |app| app.play_preview(items, from, None));
        self.ui.set_mix_waiting_row(id as i32);
    }

    /// Plays `items`' first song from just before it mixes into the second,
    /// the rest following as the queue from `playing_from`.
    fn play_preview(self: &Rc<Self>, items: Vec<Item>, playing_from: PlayingFrom, settings: Option<Settings>) {
        let (Some(from), Some(to)) = (items.first(), items.get(1)) else {
            return;
        };
        let (Some(a), Some(b)) = (from.video_id.clone(), to.video_id.clone()) else {
            return;
        };
        let settings_given = settings.is_some();
        *self.previewing.borrow_mut() = settings.map(|s| (a.clone(), b.clone(), s));
        self.forget_plan();
        let chosen = self.transition_settings(&a, &b);
        let out = self.analysis_of(&a);
        let inn = self.analysis_of(&b);
        let length = out.as_ref().map_or(credits(from).1 as f64, |x| x.length as f64);
        let voices = transition::Voices::of(&a, &b);
        let run = tonearm_core::mix_editor::preview_run(chosen, out.as_deref(), length, inn.as_deref(), self.mix_length(), Some(&voices));
        eprintln!("preview: {a} into {b} at {:.1} s, from {:.1}, analysed {} {}", run.out_start, run.start, out.is_some(), inn.is_some());
        let track = PreviewTrack {
            from: a.clone(),
            to: b.clone(),
            out_start: run.out_start,
            in_from: run.in_from,
            speed: run.in_speed,
            left: run.left,
            right: run.right,
            began: Instant::now(),
        };
        let start = run.start as f32;
        // Out of the song playing it is only a seek.
        let seeks = self.plays_into(items.first(), items.get(1));
        let play = move |app: &Rc<App>| {
            STARTING.with(|s| {
                if let Some(s) = s.borrow_mut().as_mut().filter(|s| s.song == track.from) {
                    s.started = Some(Instant::now());
                }
            });
            *app.preview_track.borrow_mut() = Some(PreviewTrack { began: Instant::now(), ..track });
            // The editor's preview (it comes with the choices on screen)
            // plays the pair alone and sets the queue aside; the page's play
            // button starts a queue.
            app.preview_start.set(settings_given);
            app.start_queue(items, 0, playing_from, false, Some(start));
        };
        if seeks {
            play(self);
        } else {
            self.open_ahead(a, start, play);
        }
    }

    /// Whether `from` is the song playing, with `to` after it.
    pub(crate) fn plays_into(&self, from: Option<&Item>, to: Option<&Item>) -> bool {
        let player = self.player.borrow();
        let queue = &player.queue;
        let id = |item: Option<&Item>| item.and_then(|i| i.video_id.clone());
        let playing = id(queue.current());
        playing.is_some() && playing == id(from) && id(queue.follows().and_then(|n| queue.items().get(n))) == id(to)
    }

    /// The preview on its way won't play: its row's spinner goes.
    pub(crate) fn preview_not_starting(&self) {
        STARTING.with(|s| s.borrow_mut().take());
    }

    /// Where the preview of `from` into `to` starts, in seconds of `from`,
    /// while one is on. In its lead-in `to` may be another version of the
    /// song: a music video is swapped for its song as it comes up.
    pub(crate) fn preview_start(&self, from: &str, to: &str) -> Option<f32> {
        let track = self.preview_track.borrow();
        let track = track.as_ref().filter(|t| t.from == from && (t.to == to || t.began.elapsed() < REALIGN_FOR))?;
        Some((track.out_start - PREVIEW_LEAD).max(0.0) as f32)
    }

    /// Each tick of a preview's lead-in: if the player has since planned the
    /// mix elsewhere (as the songs' lyrics came in), the preview moves to
    /// just before where it now is.
    pub(crate) fn preview_realign(self: &Rc<Self>, position: f32, duration: f32) {
        let Some((from, out_start)) = self
            .preview_track
            .borrow()
            .as_ref()
            .filter(|t| t.began.elapsed() < REALIGN_FOR)
            .map(|t| (t.from.clone(), t.out_start))
        else {
            return;
        };
        // Only in the lead-in: not once the mix begins, nor after a seek or
        // a play from the top took it elsewhere.
        let position = position as f64;
        let lead_in = out_start - PREVIEW_LEAD - 2.0..out_start - 0.5;
        if self.playing_id().as_deref() != Some(from.as_str()) || !lead_in.contains(&position) || duration <= 0.0 {
            return;
        }
        let Some((_, plan)) = self.crossfade_target().and_then(|(_, next)| self.mix_plan(&next, duration)) else {
            return;
        };
        let moved = plan.out_at.unwrap_or(duration as f64 - plan.length);
        if (moved - out_start).abs() < 1.0 {
            return;
        }
        if let Some(t) = self.preview_track.borrow_mut().as_mut() {
            t.out_start = moved;
            t.in_from = plan.in_from;
        }
        self.seek_to((moved - PREVIEW_LEAD).max(0.0) as f32);
    }

    /// Moves the editor's playhead while a preview of its transition plays,
    /// from where the playing song is, `seconds` in.
    pub fn show_playhead(&self, seconds: f32) {
        let ui = &self.ui;
        let playing = ui.get_playing();
        let found = self.preview_time(seconds as f64);
        // The transition's own time runs at one second a second, whatever
        // speed the songs play at, so the playhead runs on a clock of its
        // own. Position reports come in steps, and the song coming in runs
        // a little fast or slow, so it leans towards them rather than
        // jumping, and only snaps on a big change, as after a seek.
        let t = found.map(|(target, _)| {
            let now = Instant::now();
            // Where the report comes from changes at the start of the mix, as
            // the next song takes over. Its first positions are unsteady, so
            // for a moment the clock runs on alone.
            let settling = {
                let id = self.playing_id().unwrap_or_default();
                let mut song = self.playhead_song.borrow_mut();
                if song.0 != id {
                    *song = (id, now);
                }
                song.1.elapsed().as_secs_f64() < 0.6
            };
            let t = match self.playhead_clock.get() {
                Some((last, at)) => {
                    let predicted = last + if playing { at.elapsed().as_secs_f64() } else { 0.0 };
                    let off = target - predicted;
                    // The new song still waiting to start says nothing.
                    if target.is_nan() {
                        predicted
                    } else if settling && off.abs() < 2.0 {
                        predicted
                    } else if off.abs() > 1.5 {
                        target
                    } else {
                        predicted + off * 0.05
                    }
                }
                None if target.is_nan() => 0.0,
                None => target,
            };
            self.playhead_clock.set(Some((t, now)));
            t
        });
        if t.is_none() {
            self.playhead_clock.set(None);
        }
        // Slint moves it on between these updates, at `rate`.
        match t.zip(found) {
            Some((t, (_, (left, right)))) => {
                let at = ((t - left) / (right - left)) as f32;
                let rate = if playing { (1.0 / (right - left)) as f32 } else { 0.0 };
                ui.invoke_set_playhead(at, rate);
            }
            None if ui.get_mix_head_at() > -5.0 => ui.invoke_set_playhead(-10.0, 0.0),
            None => {}
        }
        // Stop stays stop for as long as either song of the preview plays,
        // past the picture too, as the song plays on.
        let in_preview = self.in_preview();
        let previewing = in_preview && playing;
        if ui.get_mix_previewing() != previewing {
            ui.set_mix_previewing(previewing);
        }
        // Starting up: the song or its link is still loading.
        let loading = self.editor_analysing() || (in_preview && !playing && ui.get_buffering());
        if ui.get_mix_loading() != loading {
            ui.set_mix_loading(loading);
        }
        if loading {
            let from = self.spinner_from.get().unwrap_or_else(Instant::now);
            self.spinner_from.set(Some(from));
            // A turn a second.
            let turn = from.elapsed().as_secs_f64() % 1.0;
            ui.set_mix_spinner(spinner(turn).into());
        } else {
            self.spinner_from.set(None);
        }
    }

    /// Whether a preview of the transition being edited plays: one of its
    /// two songs is the song playing.
    pub(crate) fn in_preview(&self) -> bool {
        let track = self.preview_track.borrow();
        let Some(track) = track.as_ref() else {
            return false;
        };
        let editing = self.editing.borrow();
        let matches = editing.as_ref().is_some_and(|e| {
            e.from.video_id.as_deref() == Some(&track.from) && e.to.video_id.as_deref() == Some(&track.to)
        });
        let playing = self.playing_id();
        matches && (playing.as_deref() == Some(&track.from) || playing.as_deref() == Some(&track.to))
    }

    /// Where a preview of the transition being edited has got to, in
    /// seconds of the transition, with the picture's edges. None unless one
    /// of its two songs plays, and the song coming in is not past it yet.
    fn preview_time(&self, seconds: f64) -> Option<(f64, (f64, f64))> {
        let track = self.preview_track.borrow();
        let track = track.as_ref()?;
        let editing = self.editing.borrow();
        let e = editing.as_ref()?;
        if e.from.video_id.as_deref() != Some(&track.from) || e.to.video_id.as_deref() != Some(&track.to) {
            return None;
        }
        let playing = self.playing_id()?;
        let t = if playing == track.from {
            seconds - track.out_start
        } else if playing == track.to && track.in_from < 0.0 && seconds <= 0.0 {
            // Waiting to start, half way into the mix: the playhead runs on.
            return Some((f64::NAN, (track.left, track.right)));
        } else if playing == track.to {
            (seconds - track.in_from) / track.speed
        } else {
            return None;
        };
        (t <= track.right).then_some((t, (track.left, track.right)))
    }

    /// The play button beside a transition chip: plays that transition's
    /// preview. It doesn't open the editor, but one already open moves to
    /// the transition played.
    pub fn preview_row_mix(self: &Rc<Self>, id: usize) {
        match self.editor_on(id) {
            None => self.preview_mix(id),
            // As it is on screen, changes and all, but not the editor's own:
            // closing the editor leaves it playing.
            Some(true) => self.play_editing(),
            Some(false) if self.ask_to_swap(id, true) => {}
            Some(false) => self.swap_mix(id, true),
        }
    }

    /// The editor's play button: a preview, or with one playing, pause and
    /// play.
    pub fn preview_editing(self: &Rc<Self>) {
        // Nothing to preview until both songs are analysed: the button is
        // loading till then.
        if self.editor_analysing() {
            return;
        }
        // Playing, it stops. Otherwise it starts over, 5 s before the switch.
        if self.ui.get_mix_previewing() {
            self.toggle_play();
            return;
        }
        self.start_editing_preview();
    }

    /// The editor's own preview of the transition being edited: the queue
    /// stays set aside until the editor closes (`Held`).
    fn start_editing_preview(self: &Rc<Self>) {
        EDITOR_PLAYED.set(true);
        self.play_editing();
    }

    /// Plays the transition being edited, as it is on screen: the two songs
    /// alone, the queue set aside.
    fn play_editing(self: &Rc<Self>) {
        let editing = self.editing.borrow().as_ref().map(|e| (e.from.clone(), e.to.clone(), e.settings));
        let Some((from, to, settings)) = editing else {
            return;
        };
        self.preview_pair(from, to, settings);
    }

    /// Sets the queue aside for a preview of the pair alone.
    pub(crate) fn hold_queue(&self) {
        if self.held.borrow().is_some() {
            return;
        }
        let Some(session) = self.current_session() else {
            return;
        };
        let playing = self.audio.status.state.load(std::sync::atomic::Ordering::SeqCst) == crate::audio::PLAYING;
        eprintln!("preview: queue set aside, {} songs, song {} at {:.0} s, playing {playing}", session.queue.len(), session.index, session.position);
        *self.held.borrow_mut() = Some(Held { session, playing_from: self.kept_from(), playing });
    }

    /// Runs `change` on the queue set aside for a preview. None without one.
    pub(crate) fn change_held<R>(&self, change: impl FnOnce(&mut Queue<Item>) -> R) -> Option<R> {
        let mut held = self.held.borrow_mut();
        held.as_mut().map(|held| held.session.change_queue(|item| Some(item.clone()), Item::clone, change))
    }

    /// The editor closed: the queue set aside comes back, with its song at
    /// the place it was, playing again if it was playing.
    pub fn editor_left(self: &Rc<Self>) {
        if EDITOR_PLAYED.replace(false) {
            self.end_preview();
        }
    }

    /// Ends the preview: the queue set aside comes back as `editor_left`
    /// says.
    pub fn end_preview(self: &Rc<Self>) {
        self.drop_ahead();
        self.connect_end_preview();
        if let Some(index) = self.put_held_back() {
            self.play_index(index);
        }
    }

    /// Puts the queue set aside for a preview back, paused at its place.
    /// The song to play on from, if it was playing.
    pub(crate) fn put_held_back(self: &Rc<Self>) -> Option<usize> {
        let held = self.held.borrow_mut().take()?;
        self.previewing.borrow_mut().take();
        self.preview_track.borrow_mut().take();
        // As a session handed over from another device comes in: the sound
        // stops, the session is shown paused at its place, and play carries
        // on from there if it was playing.
        self.play_hold.set(false);
        self.audio.stop();
        self.player.borrow_mut().generation += 1;
        let index = held.session.index;
        eprintln!("preview: queue put back, {} songs, song {index} at {:.0} s, playing again {}", held.session.queue.len(), held.session.position, held.playing);
        self.apply_session(held.session, held.playing_from);
        held.playing.then_some(index)
    }

    /// What every preview does on the click, before the analyses are in:
    /// asks for both songs' lyrics, as their singing moves the mix
    /// (`Voices`) and must be known when the preview is planned, and starts
    /// the spinner, which lasts until the song is heard here or on the
    /// device this one controls. Set first, as a preview with both analyses
    /// plays at once.
    fn preview_starting(&self, from: &Item, to: &Item) {
        self.drop_ahead();
        for item in [from, to] {
            let (artist, seconds) = credits(item);
            tonearm_core::vocals::prefetch(&self.client, item.video_id.as_deref().unwrap_or_default(), &item.title, &artist, seconds);
        }
        let song = from.video_id.clone().unwrap_or_default();
        STARTING.with(|s| *s.borrow_mut() = Some(Starting { song, clicked: Instant::now(), started: None }));
    }

    /// Plays `from` into `to` with `settings`, just the two of them, from
    /// just before the mix.
    fn preview_pair(self: &Rc<Self>, from: Item, to: Item, settings: Settings) {
        let (Some(a), Some(b)) = (from.video_id.clone(), to.video_id.clone()) else {
            return;
        };
        self.preview_starting(&from, &to);
        self.when_analysed([a, b], move |app| {
            app.play_preview(vec![from, to], PlayingFrom::keyed(crate::tonearm_connect::CONNECT_MIX_KEY), Some(settings))
        });
    }

    /// About how long mixes last, in seconds.
    pub(crate) fn mix_length(&self) -> f64 {
        tonearm_core::next_song::mix_length(self.crossfade.get())
    }

    /// A preset chip in the editor.
    pub fn mix_preset_picked(self: &Rc<Self>, index: usize) {
        let analyses = self.editor_analyses();
        self.update_mix(|settings| {
            tonearm_core::mix_editor::pick_preset(settings, index, analyses.0.as_deref(), analyses.1.as_deref())
        });
    }

    pub fn mix_choice_picked(self: &Rc<Self>, part: u8, index: usize) {
        self.update_mix(|settings| tonearm_core::mix_editor::pick_choice(settings, part as usize, index));
    }

    /// The mouse on a line of a choice's menu: the picture shows the mix as
    /// it would be with it, and as it is again once the mouse is on none.
    /// Nothing is changed, nor what plays.
    pub fn mix_choice_tried(&self, part: usize, index: Option<usize>) {
        use tonearm_core::mix_editor::{pick_choice, pick_vocals, CHOICE_VOCALS};
        let mapped = self.editor_mapped();
        let editing = self.editing.borrow();
        let Some(e) = editing.as_ref() else {
            return;
        };
        let tried = index.and_then(|i| match part {
            CHOICE_VOCALS => pick_vocals(e.settings, i, &mapped).ok(),
            _ => pick_choice(e.settings, part, i).ok(),
        });
        self.show_picture(self.view_of(e, tried.unwrap_or(e.settings)).data.picture);
    }

    pub fn mix_vocals_picked(self: &Rc<Self>, index: usize) {
        let mapped = self.editor_mapped();
        self.update_mix(|settings| tonearm_core::mix_editor::pick_vocals(settings, index, &mapped));
    }

    pub fn mix_vocals_moved(self: &Rc<Self>, side: usize, at: f64) {
        self.update_mix(|settings| Ok(tonearm_core::mix_editor::move_vocals(settings, side, at)));
    }

    /// A song dragged along the picture by `seconds` of the transition:
    /// the mix moves within the song going out, or the song coming in
    /// starts from somewhere else in itself.
    /// It lands on the nearest beat, unless `exact`, as with Shift held,
    /// for fine timing.
    pub fn mix_dragged(self: &Rc<Self>, side: i32, seconds: f64, exact: bool) {
        let analyses = self.editor_analyses();
        let length = self.editing_length(&analyses.0);
        let voices = self.editor_voices();
        self.update_mix(|settings| {
            tonearm_core::mix_editor::drag(
                settings,
                side as usize,
                seconds,
                exact,
                analyses.0.as_deref(),
                length,
                analyses.1.as_deref(),
                self.mix_length(),
                voices.as_ref(),
            )
        });
    }

    /// The editor's Share: a link to the transition as it is on screen,
    /// saved or not.
    pub fn share_editing(self: &Rc<Self>) {
        let editing = self.editing.borrow().as_ref().map(|e| (e.from.clone(), e.to.clone(), e.settings));
        if let Some((from, to, settings)) = editing {
            self.share_between(from, to, settings);
        }
    }

    pub fn mix_beatmatch_toggled(self: &Rc<Self>) {
        let can = self.ui.get_mix_can_beatmatch();
        self.update_mix(|settings| Ok(tonearm_core::mix_editor::toggle_beatmatch(settings, can)));
    }

    pub fn mix_key_lock_toggled(self: &Rc<Self>) {
        let can = self.ui.get_mix_can_beatmatch();
        self.update_mix(|settings| Ok(tonearm_core::mix_editor::toggle_key_lock(settings, can)));
    }

    fn editor_analyses(&self) -> (Option<Rc<Analysis>>, Option<Rc<Analysis>>) {
        let editing = self.editing.borrow();
        let Some(e) = editing.as_ref() else { return (None, None) };
        (
            e.from.video_id.as_deref().and_then(|v| self.analysis_of(v)),
            e.to.video_id.as_deref().and_then(|v| self.analysis_of(v)),
        )
    }

    /// When each song being edited sings, as far as their lyrics are
    /// known, so the editor shows the mix as it will play.
    fn editor_voices(&self) -> Option<tonearm_core::transition::Voices> {
        let editing = self.editing.borrow();
        let e = editing.as_ref()?;
        Some(tonearm_core::transition::Voices::of(e.from.video_id.as_deref()?, e.to.video_id.as_deref()?))
    }

    /// When each song being edited sings by its better vocals map.
    fn editor_mapped(&self) -> tonearm_core::transition::Voices {
        let editing = self.editing.borrow();
        let id = |item: &Item| item.video_id.clone().unwrap_or_default();
        editing.as_ref().map_or_else(Default::default, |e| tonearm_core::transition::Voices::mapped(&id(&e.from), &id(&e.to)))
    }

    fn editing_length(&self, out: &Option<Rc<Analysis>>) -> f64 {
        let editing = self.editing.borrow();
        editing
            .as_ref()
            .map(|e| out.as_ref().map_or(credits(&e.from).1 as f64, |a| a.length as f64))
            .unwrap_or_default()
    }

    fn update_mix(self: &Rc<Self>, change: impl FnOnce(Settings) -> Result<Settings, String>) {
        let Some(settings) = self.editing.borrow().as_ref().map(|e| e.settings) else {
            return;
        };
        let Ok(changed) = change(settings) else {
            return;
        };
        if changed == settings {
            return;
        }
        if let Some(editing) = self.editing.borrow_mut().as_mut() {
            editing.history.changed(settings);
            editing.settings = changed;
        }
        self.after_mix_change();
    }

    /// Undo in the editor: back to the settings before the last change.
    pub fn mix_undo(self: &Rc<Self>) {
        let moved = self.editing.borrow_mut().as_mut().is_some_and(|e| {
            let Some(back) = e.history.undo(e.settings) else { return false };
            e.settings = back;
            true
        });
        if moved {
            self.after_mix_change();
        }
    }

    /// Redo in the editor: the change undone last, again.
    pub fn mix_redo(self: &Rc<Self>) {
        let moved = self.editing.borrow_mut().as_mut().is_some_and(|e| {
            let Some(again) = e.history.redo(e.settings) else { return false };
            e.settings = again;
            true
        });
        if moved {
            self.after_mix_change();
        }
    }

    fn after_mix_change(self: &Rc<Self>) {
        self.show_editor();
        // A preview playing starts over, to hear the change, still closing
        // with the editor only if the editor started it.
        if self.ui.get_mix_previewing() {
            self.play_editing();
        }
    }

    /// The Save button, or a choice of its menu (`SaveAct`'s number). Only a
    /// developer's menu verifies, as the server also holds.
    pub fn mix_save_chosen(self: &Rc<Self>, act: i32) {
        let Some(act) = SaveAct::from_number(act) else {
            return;
        };
        if act != SaveAct::Save && !self.ui.get_developer() {
            return;
        }
        match act {
            SaveAct::Save => self.mix_save(false),
            SaveAct::SaveVerify => self.mix_save(true),
            SaveAct::Verify | SaveAct::Remove => {
                let pair = self.editing.borrow().as_ref().and_then(|e| e.from.video_id.clone().zip(e.to.video_id.clone()));
                if let Some((from, to)) = pair {
                    self.verify_mix(&from, &to, act == SaveAct::Verify);
                }
            }
        }
    }

    /// A developer's Save button and Verified row, from how the mix in the
    /// editor compares with the one kept here and the verified one.
    fn show_save_menu(&self, e: &Editing) {
        let ui = &self.ui;
        if !ui.get_developer() {
            ui.set_mix_save_choices(ModelRc::new(VecModel::from(Vec::new())));
            ui.set_mix_save_label("Save".into());
            ui.set_mix_save_act(0);
            ui.set_mix_save_menu_live(false);
            return;
        }
        let verified = Verified::of(e.verified.as_ref(), &e.settings);
        let analysed = [&e.from, &e.to].into_iter().all(|song| song.video_id.as_deref().is_some_and(|id| self.analysis_of(id).is_some()));
        let menu = save_menu(Shown::of(&e.settings, analysed), e.settings != e.saved, e.has_own, verified, e.to_verify);
        ui.set_mix_save_label(menu.label.into());
        ui.set_mix_save_act(menu.primary.number());
        ui.set_mix_save_menu_live(menu.choices.iter().any(|c| c.enabled));
        let choices: Vec<SaveChoice> = menu
            .choices
            .iter()
            .map(|c| SaveChoice {
                act: c.act.number(),
                title: c.title.into(),
                line: c.line.into(),
                enabled: c.enabled,
                danger: c.danger,
            })
            .collect();
        ui.set_mix_save_choices(ModelRc::new(VecModel::from(choices)));
    }

    /// The Save menu and Verified row again, as the verified mixes changed.
    pub(crate) fn refresh_save_menu(&self) {
        if let Some(e) = self.editing.borrow_mut().as_mut() {
            if let (Some(a), Some(b)) = (e.from.video_id.as_deref(), e.to.video_id.as_deref()) {
                e.verified = library::library_mix(a, b);
            }
            self.show_save_menu(e);
        }
    }

    /// Keeps the transition being edited (see `to_keep`), and with `verify`
    /// verifies it as well (a developer's).
    fn mix_save(self: &Rc<Self>, verify: bool) {
        let Some(editing) = self.editing.borrow_mut().take() else {
            return;
        };
        let (Some(from), Some(to)) = (editing.from.video_id.clone(), editing.to.video_id.clone()) else {
            return;
        };
        let keep = to_keep(editing.settings, verify);
        library::keep_transition(&from, &to, keep);
        if verify && keep.is_some() {
            self.verify_mix(&from, &to, true);
        }
        self.settle_saved_mix(&from, &to, keep);
        self.sync_settings_soon();
        self.previewing.borrow_mut().take();
        self.forget_plan();
        self.ui.invoke_close_mix_panel();
        self.show_mix_rows();
    }

    /// Keeps a transition an assistant made, None for Auto again. Not while
    /// the editor is open on the two songs, as saving there would undo it.
    pub(crate) fn keep_assistants_mix(self: &Rc<Self>, from: &str, to: &str, settings: Option<Settings>) -> Result<(), String> {
        let same = |a: Option<&str>, b: Option<&str>| a == Some(from) && b == Some(to);
        if self.editing.borrow().as_ref().is_some_and(|e| same(e.from.video_id.as_deref(), e.to.video_id.as_deref())) {
            return Err("The user has this transition open in the editor. Ask them to close it first.".into());
        }
        library::keep_transition(from, to, settings);
        self.sync_settings_soon();
        let heard = self.previewing.borrow().as_ref().is_some_and(|(a, b, _)| same(Some(a.as_str()), Some(b.as_str())));
        if heard {
            self.previewing.borrow_mut().take();
        }
        self.forget_plan();
        self.show_mix_rows();
        Ok(())
    }

    /// Plays `from` into `to` from a little before their mix, the queue going
    /// on after them: the mix saved for them, or with `auto` the one Auto
    /// makes, whatever is saved, which stays as it is.
    pub(crate) fn hear_mix_as(self: &Rc<Self>, from: Item, to: Item, auto: bool) {
        let (Some(a), Some(b)) = (from.video_id.clone(), to.video_id.clone()) else {
            return;
        };
        if self.when_analysed([a, b], move |app| app.hear_mix_now(from, to, auto)) {
            self.toast_icon(crate::ToastIcon::Mix, "Getting the mix ready");
        }
    }

    fn hear_mix_now(self: &Rc<Self>, from: Item, to: Item, auto: bool) {
        let (Some(a), Some(b)) = (from.video_id.clone(), to.video_id.clone()) else {
            return;
        };
        self.previewing.borrow_mut().take();
        let chosen = if auto {
            transition::Settings::auto(self.analysis_of(&a).as_deref(), self.analysis_of(&b).as_deref(), true)
        } else {
            self.transition_settings(&a, &b)
        };
        let (out, inn) = (self.analysis_of(&a), self.analysis_of(&b));
        let length = out.as_ref().map_or(credits(&from).1 as f64, |x| x.length as f64);
        let voices = transition::Voices::of(&a, &b);
        let start = tonearm_core::mix_editor::preview_run(chosen, out.as_deref(), length, inn.as_deref(), self.mix_length(), Some(&voices)).start;
        *self.previewing.borrow_mut() = Some((a.clone(), b.clone(), chosen));
        self.forget_plan();
        let rest: Vec<Item> = {
            let player = self.player.borrow();
            let ahead = player.queue.items().iter().skip(player.queue.index());
            // The two themselves come first, so not again at the front.
            let pair = |i: &&Item| i.video_id.as_ref() == Some(&a) || i.video_id.as_ref() == Some(&b);
            ahead.skip_while(pair).cloned().collect()
        };
        let items = [from, to].into_iter().chain(rest).collect();
        self.start_queue(items, 0, PlayingFrom::keyed(crate::tonearm_connect::CONNECT_MIX_KEY), false, Some(start as f32));
    }

    /// The editor picture took a new shape on screen (the panel, full
    /// screen, the window resized): drawn again to it, as its paths keep
    /// their shape rather than stretch.
    pub fn set_picture_shape(&self, shape: f32) {
        if !(shape > 1.0) || (shape - self.mix_shape.get()).abs() < 1.0 {
            return;
        }
        self.mix_shape.set(shape);
        if self.editing.borrow().is_some() {
            self.show_editor();
        }
    }

    /// The mix of the songs being edited, were it made with `s`.
    fn view_of(&self, e: &Editing, s: Settings) -> EditorView {
        let out = e.from.video_id.as_deref().and_then(|v| self.analysis_of(v));
        let inn = e.to.video_id.as_deref().and_then(|v| self.analysis_of(v));
        let out_length = out.as_ref().map_or(credits(&e.from).1 as f64, |a| a.length as f64);
        let snap_step = tonearm_core::mix_editor::drag_step(&s, out.as_deref(), out_length, inn.as_deref(), self.mix_length(), false);
        let voices = e
            .from
            .video_id
            .as_deref()
            .zip(e.to.video_id.as_deref())
            .map(|(a, b)| tonearm_core::transition::Voices::of(a, b));
        let data = tonearm_core::mix_editor::editor_data_at(
            s,
            e.saved,
            out.as_deref(),
            out_length,
            inn.as_deref(),
            self.mix_length(),
            snap_step,
            voices.as_ref(),
            &self.editor_mapped(),
            self.mix_shape.get() as f64,
        );
        let in_step = tonearm_core::transition::in_lane_step(&s, out.as_deref(), out_length, inn.as_deref(), self.mix_length());
        EditorView { data, snap_step, in_step }
    }

    /// Puts the transition being edited on screen: its choices, what the
    /// songs allow, and the picture.
    fn show_editor(&self) {
        let editing = self.editing.borrow();
        let Some(e) = editing.as_ref() else {
            return;
        };
        let s = e.settings;
        let ui = &self.ui;
        let EditorView { data, snap_step, in_step } = self.view_of(e, s);
        ui.set_mix_preset(data.preset_selected);
        ui.set_mix_length(data.choices[0].selected as i32);
        ui.set_mix_volume(data.choices[1].selected as i32);
        ui.set_mix_eq(data.choices[2].selected as i32);
        ui.set_mix_filter(data.choices[3].selected as i32);
        ui.set_mix_effect(data.choices[4].selected as i32);
        ui.set_mix_loop(data.choices[5].selected as i32);
        let vocals = &data.choices[tonearm_core::mix_editor::CHOICE_VOCALS];
        ui.set_mix_vocals(ModelRc::new(VecModel::from(vocals.options.iter().map(SharedString::from).collect::<Vec<_>>())));
        ui.set_mix_vocal(vocals.selected as i32);
        ui.set_mix_beatmatch(s.beatmatch);
        ui.set_mix_key_lock(s.key_lock);
        ui.set_mix_changed(data.changed);
        self.show_save_menu(e);
        ui.set_mix_can_undo(e.history.can_undo());
        ui.set_mix_can_redo(e.history.can_redo());
        // Whether the songs could be beat matched at all, whatever the
        // toggle says. When not, the tempos say why and the toggle is off.
        ui.set_mix_can_beatmatch(data.can_beatmatch);
        let warning = data.why_unmatched;
        // The beat lines a dragged song snaps to, a beat apart.
        ui.set_mix_snap_step(snap_step as f32);
        ui.set_mix_in_snap_step(in_step as f32);

        for (get, set) in [
            (AppWindow::get_mix_from as fn(&AppWindow) -> MixSong, AppWindow::set_mix_from as fn(&AppWindow, MixSong)),
            (AppWindow::get_mix_to, AppWindow::set_mix_to),
        ] {
            let mut song = get(ui);
            if song.warning.as_str() != warning {
                song.warning = warning.as_str().into();
                set(ui, song);
            }
        }
        self.show_picture(data.picture);
    }

    fn show_picture(&self, picture: tonearm_core::mix_editor::Picture) {
        let ui = &self.ui;
        let width = self.mix_shape.get();
        ui.set_mix_span(picture.span);
        ui.set_mix_out_wave(picture.out_wave.into());
        ui.set_mix_out_low(picture.out_low.into());
        ui.set_mix_in_wave(picture.in_wave.into());
        ui.set_mix_in_low(picture.in_low.into());
        ui.set_mix_card_from(picture.card_from);
        ui.set_mix_card_to(picture.card_to);
        ui.set_mix_volume_path(picture.volume.into());
        ui.set_mix_bass_path(picture.bass.into());
        ui.set_mix_filter_path(picture.filter.into());
        ui.set_mix_fx_path(picture.effect.into());
        ui.set_mix_loop_first_path(picture.loop_first.into());
        ui.set_mix_loop_rest_path(picture.loop_rest.into());
        ui.set_mix_out_sung(picture.out_sung.into());
        ui.set_mix_in_sung(picture.in_sung.into());
        ui.set_mix_out_sung_until(picture.out_sung_until.unwrap_or(-1.0));
        ui.set_mix_in_sung_from(picture.in_sung_from.unwrap_or(-1.0));
        ui.set_mix_units(width);
        let marks = |list: &[(f32, i32)]| {
            ModelRc::new(VecModel::from(list.iter().map(|&(x, n)| crate::MixMark { x: x / width, n }).collect::<Vec<_>>()))
        };
        ui.set_mix_out_marks(marks(&picture.out_marks));
        ui.set_mix_in_marks(marks(&picture.in_marks));
        ui.set_mix_bars_path(picture.bars.into());
        ui.set_mix_beats_path(picture.beats.into());
        ui.set_mix_centre_path(picture.centre.into());
    }
}

/// A piece of the play button's rounded outline, `turn` of the way round
/// from the top middle, a quarter of it long. The outline sits in a 52 by
/// 40 box, one pixel in, with corners of 12.
fn spinner(turn: f64) -> String {
    let (x0, y0, w, h, r) = (1.0, 1.0, 50.0, 38.0, 12.0);
    let (straight_w, straight_h) = (w - 2.0 * r, h - 2.0 * r);
    let corner = std::f64::consts::FRAC_PI_2 * r;
    let length = 2.0 * (straight_w + straight_h) + 4.0 * corner;
    // A point `d` along the outline, clockwise from the top middle.
    let point = |d: f64| -> (f64, f64) {
        let mut d = d.rem_euclid(length);
        let arc = |cx: f64, cy: f64, from: f64, d: f64| {
            let a = from + d / r;
            (cx + r * a.cos(), cy + r * a.sin())
        };
        let half = straight_w / 2.0;
        let segments: [(f64, &dyn Fn(f64) -> (f64, f64)); 9] = [
            (half, &|d| (x0 + r + half + d, y0)),
            (corner, &|d| arc(x0 + w - r, y0 + r, -std::f64::consts::FRAC_PI_2, d)),
            (straight_h, &|d| (x0 + w, y0 + r + d)),
            (corner, &|d| arc(x0 + w - r, y0 + h - r, 0.0, d)),
            (straight_w, &|d| (x0 + w - r - d, y0 + h)),
            (corner, &|d| arc(x0 + r, y0 + h - r, std::f64::consts::FRAC_PI_2, d)),
            (straight_h, &|d| (x0, y0 + h - r - d)),
            (corner, &|d| arc(x0 + r, y0 + r, std::f64::consts::PI, d)),
            (half, &|d| (x0 + r + d, y0)),
        ];
        for (span, at) in segments {
            if d <= span {
                return at(d);
            }
            d -= span;
        }
        (x0 + r + half, y0)
    };
    let start = turn * length;
    let piece = length / 4.0;
    let mut path = String::new();
    for i in 0..=24 {
        let (x, y) = point(start + piece * i as f64 / 24.0);
        path.push_str(&format!("{} {x:.2} {y:.2} ", if i == 0 { 'M' } else { 'L' }));
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spinner_stays_on_the_outline() {
        for step in 0..40 {
            let path = spinner(step as f64 / 40.0);
            let numbers: Vec<f64> = path.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            for pair in numbers.chunks(2) {
                let (x, y) = (pair[0], pair[1]);
                assert!((0.9..=51.1).contains(&x) && (0.9..=39.1).contains(&y), "({x}, {y})");
                // On an edge, or on a corner's arc.
                let on_edge = (x - 1.0).abs() < 0.01 || (x - 51.0).abs() < 0.01 || (y - 1.0).abs() < 0.01 || (y - 39.0).abs() < 0.01;
                let cx = if x < 26.0 { 13.0 } else { 39.0 };
                let cy = if y < 20.0 { 13.0 } else { 27.0 };
                let on_arc = (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - 12.0).abs() < 0.01;
                assert!(on_edge || on_arc, "({x}, {y}) is off the outline");
            }
        }
    }
}

// ------------------------------------------------------------ waiting for a mix

/// A mix to play once both its songs are analysed. `turn` tells this wait
/// from a later one, so an old wait's timeout leaves a newer one be.
struct MixWait {
    ids: [String; 2],
    // Songs whose analysis finished or was given up on, by id.
    settled: Vec<String>,
    turn: u32,
    play: Box<dyn FnOnce(&Rc<App>)>,
}

thread_local! {
    static MIX_WAIT: RefCell<Option<MixWait>> = const { RefCell::new(None) };
}

impl App {
    /// Runs `play` once both songs are analysed: where a mix starts comes
    /// from their beats and sections, so without them a preview would start
    /// from a guess near the end. Analyses are asked of the community first,
    /// then worked out here. A song that can't be analysed, or a minute
    /// gone, plays it with what there is. A newer mix replaces one waiting.
    /// Whether it waits, for the caller to show that it does.
    fn when_analysed(self: &Rc<Self>, ids: [String; 2], play: impl FnOnce(&Rc<App>) + 'static) -> bool {
        // Whatever waited gives way, its row's spinner too.
        self.ui.set_mix_waiting_row(-1);
        let missing: Vec<String> = ids.iter().filter(|id| self.analysis_of(id).is_none()).cloned().collect();
        if missing.is_empty() {
            MIX_WAIT.with(|w| w.borrow_mut().take());
            play(self);
            return false;
        }
        let turn = MIX_WAIT.with(|w| {
            let mut w = w.borrow_mut();
            let turn = w.as_ref().map_or(0, |w| w.turn) + 1;
            *w = Some(MixWait { ids, settled: Vec::new(), turn, play: Box::new(play) });
            turn
        });
        std::thread::spawn(move || {
            tonearm_core::analysis_share::fetch_many(&missing);
            on_ui(move |app| {
                for id in &missing {
                    // Saved by the fetch, if found: no longer known as missing.
                    app.unanalyzed.borrow_mut().remove(id);
                    if app.analysis_of(id).is_none() {
                        app.analyse_first(id);
                    }
                }
                app.play_waiting_mix(None);
            });
            std::thread::sleep(std::time::Duration::from_secs(60));
            on_ui(move |app| app.play_waiting_mix(Some(turn)));
        });
        true
    }

    /// The analyzer finished a song or gave up on it.
    pub(crate) fn mix_wait_settled(self: &Rc<Self>, video_id: &str) {
        MIX_WAIT.with(|w| {
            if let Some(w) = w.borrow_mut().as_mut().filter(|w| w.ids.iter().any(|id| id == video_id)) {
                w.settled.push(video_id.to_string());
            }
        });
        self.play_waiting_mix(None);
    }

    /// Plays the waiting mix once both songs are settled, or when the wait
    /// `timed_out` names is the one still waiting.
    fn play_waiting_mix(self: &Rc<Self>, timed_out: Option<u32>) {
        let ready = MIX_WAIT.with(|w| {
            let mut w = w.borrow_mut();
            let done = w.as_ref().is_some_and(|w| {
                Some(w.turn) == timed_out || w.ids.iter().all(|id| w.settled.contains(id) || self.analysis_of(id).is_some())
            });
            if done { w.take() } else { None }
        });
        if let Some(w) = ready {
            (w.play)(self);
        }
    }

    /// Each tick: a row's spinner goes once its song plays, here or on the
    /// device this one controls (whose song shows only once that device
    /// says so), or when it never did: the listener played something else,
    /// or it took too long.
    pub(crate) fn mix_start_tick(&self) {
        let ui = &self.ui;
        if ui.get_mix_waiting_row() < 0 {
            return;
        }
        let heard = {
            let song = ui.global::<crate::Now>().get_song();
            move |s: &Starting| song.as_str() == s.song
        };
        let playing = ui.get_playing() && !ui.get_buffering();
        let done = STARTING.with(|s| {
            s.borrow().as_ref().is_none_or(|s| {
                let settled = s.started.is_some_and(|at| at.elapsed() > START_SETTLE);
                (settled && playing && heard(s))
                    || s.started.is_some_and(|at| at.elapsed() > START_GIVE_UP)
                    || s.clicked.elapsed() > WAIT_GIVE_UP
            })
        });
        if done {
            // Heard: from here the row's mix plays, lead-in and all.
            let row = ui.get_mix_waiting_row();
            if let Some(s) = STARTING.with(|s| s.borrow_mut().take()).filter(|s| playing && heard(s)) {
                PREVIEWED.with(|p| *p.borrow_mut() = Some((row, s.song)));
            }
            ui.set_mix_waiting_row(-1);
        }
    }

    /// Each tick: the page row whose mix is heard now, for its play button's
    /// bars: the song mixing out, while the next song on the page is the
    /// one it mixes into, or a previewed mix's first song, still before it.
    pub(crate) fn mix_row_tick(&self, position: f64) {
        let now = self.ui.global::<crate::Now>();
        let (from, song) = (now.get_fade_from(), now.get_song());
        // Back before the lead-in, as when the song is played from the top
        // again: the song has its bars back.
        let before = self
            .preview_track
            .borrow()
            .as_ref()
            .is_some_and(|t| song.as_str() == t.from && position < t.out_start - PREVIEW_LEAD - 3.0);
        let previewed = PREVIEWED.with(|p| {
            let mut p = p.borrow_mut();
            if p.as_ref().is_some_and(|(_, a)| (song.as_str() != a && from.as_str() != a) || before) {
                *p = None;
            }
            p.as_ref().filter(|(_, a)| from.is_empty() && song.as_str() == a).map(|(row, _)| *row)
        });
        let row = previewed.or_else(|| {
            if from.is_empty() {
                return None;
            }
            let page = self.page.borrow();
            let mut songs: Vec<(usize, usize, &str)> = page
                .items
                .iter()
                .zip(&page.places)
                .enumerate()
                .filter_map(|(id, (item, place))| match (place, item.video_id.as_deref()) {
                    (Place::Row(row), Some(v)) => Some((*row, id, v)),
                    _ => None,
                })
                .collect();
            songs.sort_by_key(|(row, ..)| *row);
            songs.windows(2).find(|w| w[0].2 == from.as_str() && w[1].2 == song.as_str()).map(|w| w[0].1 as i32)
        });
        let row = row.unwrap_or(-1);
        if self.ui.get_mix_playing_row() != row {
            self.ui.set_mix_playing_row(row);
        }
    }
}

thread_local! {
    /// A previewed mix's page row and first song, once that song is heard.
    static PREVIEWED: RefCell<Option<(i32, String)>> = const { RefCell::new(None) };
}

/// A row's preview on its way: its first song, when it was clicked, and
/// when it was handed to the player (after any wait for analyses).
struct Starting {
    song: String,
    clicked: Instant,
    started: Option<Instant>,
}

thread_local! {
    static STARTING: RefCell<Option<Starting>> = const { RefCell::new(None) };
}

// After the player is given the preview, how long before its playing state
// counts (the old song may still read as playing for a moment), and how
// long before the spinner gives up on it, or on the whole wait.
const START_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);
const START_GIVE_UP: std::time::Duration = std::time::Duration::from_secs(20);
const WAIT_GIVE_UP: std::time::Duration = std::time::Duration::from_secs(90);
