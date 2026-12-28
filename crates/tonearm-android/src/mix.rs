use crate::{pages, song, Song, Tonearm, TonearmError};
use std::sync::atomic::Ordering;
use tonearm_core::analysis::Analysis;
use tonearm_core::queue::Queue;
use tonearm_core::transition::{self, Settings};

/// The queue and the place in it, set aside while the editor's preview plays
/// its two songs alone, and whether it was playing.
pub(crate) struct Held {
    pub(crate) session: tonearm_core::session::Session,
    pub(crate) playing: bool,
}

/// Tempo, key and transition label shown under a song in mix mode.
#[derive(uniffi::Record, Clone, Debug)]
pub struct MixRow {
    pub from_video_id: String,
    pub to_video_id: Option<String>,
    pub bpm: String,
    pub key: String,
    pub key_color: u32,
    pub transition: String,
    pub analyzing: bool,
    /// Why there is no tempo and key yet, as the desktop's playlist says
    /// it: 0 nothing to say, 1 being analysed here, 2 queued, 3 waiting for a
    /// play, 4 coming from the community's analyses on the server.
    pub analysis_state: u32,
    /// How far along the analysis is, 0 to 1, while it is being analysed.
    pub analysis_fraction: f32,
    /// The correction library has a mix for the pair, whoever kept it.
    pub verified: bool,
}

/// A song's tempo and key in the queue.
#[derive(uniffi::Record, Clone, Debug)]
pub struct SongTempo {
    /// "128", or empty.
    pub bpm: String,
    /// Its Camelot name, or empty.
    pub key: String,
    pub key_color: u32,
}

/// One line of a developer's Save menu (`mix_editor::SaveChoice`).
#[derive(uniffi::Record, Clone, Debug)]
pub struct SaveChoiceView {
    pub act: i32,
    pub title: String,
    pub line: String,
    pub enabled: bool,
    pub danger: bool,
}

/// A developer's Save button and its menu (`mix_editor::SaveMenu`).
#[derive(uniffi::Record, Clone, Debug)]
pub struct SaveMenuView {
    pub primary: i32,
    pub label: String,
    pub choices: Vec<SaveChoiceView>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixSettings {
    pub preset: u32,
    pub volume: u32,
    pub eq: u32,
    pub filter: u32,
    pub effect: u32,
    pub looping: u32,
    pub beatmatch: bool,
    pub key_lock: bool,
    pub out_shift: f64,
    pub in_shift: f64,
    pub bars: u32,
    /// Which way of finding mix points the shifts count from; passed back
    /// as it came.
    pub timing: u8,
    /// Rides the tempo (Automix's Experimental style); passed back as it
    /// came.
    #[uniffi(default = false)]
    pub ride: bool,
    /// The mix's exact song times when dragged by hand, as JSON, or empty;
    /// passed back as it came.
    #[uniffi(default = "")]
    pub fixed: String,
    /// Where through the mix, 0 to 1, the old song's singing stops and the
    /// new one's starts; none where a song keeps its own.
    #[uniffi(default = None)]
    pub vocals_out: Option<f64>,
    #[uniffi(default = None)]
    pub vocals_in: Option<f64>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixEditorChoice {
    pub title: String,
    pub options: Vec<String>,
    pub selected: u32,
    pub accent: u32,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixEditorSong {
    pub bpm: String,
    pub camelot: String,
    pub key_color: u32,
    pub analyzing: bool,
    /// Whether the song has been analysed. Without it the picture has no
    /// waveform to draw, so the editor shows a skeleton of one.
    pub analysed: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixPalette {
    pub out_wave: u32,
    pub in_wave: u32,
    pub low: u32,
    pub volume: u32,
    pub bass: u32,
    pub filter: u32,
    pub effect: u32,
    pub looping: u32,
    pub vocals: u32,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixPicture {
    pub card_from: f32,
    pub card_to: f32,
    pub span: f32,
    pub out_wave: String,
    pub out_low: String,
    pub in_wave: String,
    pub in_low: String,
    pub volume: String,
    pub bass: String,
    pub filter: String,
    pub effect: String,
    /// The box over the song going out for the part of it that loops, and
    /// the faint copies of it the rest of the mix repeats it through.
    pub loop_first: String,
    pub loop_rest: String,
    /// A bar for each stretch each song sings, over three pictures' width,
    /// and where the old song's singing stops and the new one's starts, 0 to
    /// 1 across the picture.
    pub out_sung: String,
    pub in_sung: String,
    pub out_sung_until: Option<f32>,
    pub in_sung_from: Option<f32>,
    pub bars: String,
    pub beats: String,
    pub centre: String,
    pub left: f64,
    pub right: f64,
    pub in_speed: f64,
    /// Seconds of the transition between the beat lines a dragged song
    /// snaps to.
    pub step: f64,
    pub out_start: f64,
    pub in_from: f64,
    /// Each song's own beats as drawn: x in the picture's 340 units, then
    /// the beat's number from a bar's start, in pairs. The marks shown on
    /// a song while it is dragged.
    pub out_marks: Vec<f32>,
    pub in_marks: Vec<f32>,
    pub palette: MixPalette,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct MixEditorData {
    pub settings: MixSettings,
    pub presets: Vec<String>,
    pub preset_selected: i32,
    pub choices: Vec<MixEditorChoice>,
    pub changed: bool,
    /// The Save button and its menu, which only a developer's account shows.
    pub save_menu: SaveMenuView,
    /// The correction library has a mix for the pair.
    pub verified: bool,
    pub can_beatmatch: bool,
    pub why_unmatched: String,
    pub beatmatch: bool,
    pub key_lock: bool,
    pub from: MixEditorSong,
    pub to: MixEditorSong,
    pub picture: MixPicture,
}

impl From<Settings> for MixSettings {
    fn from(settings: Settings) -> Self {
        use transition::*;
        Self {
            preset: Preset::OFFERED
                .iter()
                .position(|preset| *preset == settings.preset)
                .map_or(Preset::OFFERED.len() as u32, |index| index as u32),
            volume: index_of(&VOLUME_CHOICES, settings.volume) as u32,
            eq: index_of(&EQ_CHOICES, settings.eq) as u32,
            filter: index_of(&FILTER_CHOICES, settings.filter) as u32,
            effect: index_of(&EFFECT_CHOICES, settings.effect) as u32,
            looping: index_of(&LOOP_CHOICES, settings.looping) as u32,
            beatmatch: settings.beatmatch,
            key_lock: settings.key_lock,
            out_shift: settings.out_shift,
            in_shift: settings.in_shift,
            bars: settings.bars,
            timing: settings.timing,
            ride: settings.ride,
            fixed: settings.fixed.map_or_else(String::new, |f| f.to_json().to_string()),
            vocals_out: settings.vocals.out_until,
            vocals_in: settings.vocals.in_from,
        }
    }
}

impl TryFrom<&MixSettings> for Settings {
    type Error = String;

    fn try_from(settings: &MixSettings) -> Result<Self, Self::Error> {
        use transition::*;
        let index = settings.preset as usize;
        let preset = match Preset::OFFERED.get(index) {
            Some(preset) => *preset,
            None if index == Preset::OFFERED.len() => Preset::Custom,
            None => return Err("Unknown transition preset".into()),
        };
        if !LENGTH_CHOICES.iter().any(|(bars, _)| *bars == settings.bars) {
            return Err("Unknown transition length".into());
        }
        if !settings.out_shift.is_finite() || !settings.in_shift.is_finite() {
            return Err("Transition timing must be finite".into());
        }
        Ok(Settings {
            preset,
            volume: choice_at(&VOLUME_CHOICES, settings.volume)?,
            eq: choice_at(&EQ_CHOICES, settings.eq)?,
            filter: choice_at(&FILTER_CHOICES, settings.filter)?,
            effect: choice_at(&EFFECT_CHOICES, settings.effect)?,
            looping: choice_at(&LOOP_CHOICES, settings.looping)?,
            beatmatch: settings.beatmatch,
            key_lock: settings.key_lock,
            out_shift: settings.out_shift,
            in_shift: settings.in_shift,
            bars: settings.bars,
            timing: settings.timing,
            ride: settings.ride,
            assistant: false,
            fixed: serde_json::from_str(&settings.fixed).ok().and_then(|v| Fixed::from_json(&v)),
            vocals: tonearm_core::mix::Vocals { out_until: settings.vocals_out, in_from: settings.vocals_in },
        })
    }
}

fn choice_at<T: Copy>(values: &[(T, &str)], index: u32) -> Result<T, String> {
    values.get(index as usize).map(|(value, _)| *value).ok_or_else(|| "Unknown transition choice".to_string())
}

fn analysis(item: &pages::Item) -> Option<Analysis> {
    let id = item.video_id.as_deref()?;
    tonearm_core::analysis::request(id);
    tonearm_core::library::analysis(id)
}

/// When each song last had its sound fetched for the analyzer here, so the
/// editor asking again on every look does not fetch it again.
fn fetched() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, std::time::Instant>> {
    static FETCHED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> =
        std::sync::OnceLock::new();
    FETCHED.get_or_init(Default::default).lock().unwrap()
}

/// The songs whose sound couldn't be fetched when last tried.
fn unfetched() -> std::sync::MutexGuard<'static, std::collections::HashSet<String>> {
    static UNFETCHED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    UNFETCHED.get_or_init(Default::default).lock().unwrap()
}

/// How long before a song whose fetch failed is tried again.
const FETCH_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

fn settings_for(from: &pages::Item, to: &pages::Item, out: Option<&Analysis>, inn: Option<&Analysis>) -> Settings {
    from.video_id
        .as_deref()
        .zip(to.video_id.as_deref())
        .and_then(|(from, to)| tonearm_core::library::played_mix(from, to))
        .unwrap_or_else(|| Settings::auto(out, inn, true))
}

/// When each of two songs sings, as far as their lyrics are known, so the
/// editor shows the mix as it will play.
fn voices_of(from: &pages::Item, to: &pages::Item) -> Option<transition::Voices> {
    Some(transition::Voices::of(from.video_id.as_deref()?, to.video_id.as_deref()?))
}

/// When each of two songs sings by its better vocals map, as far as those
/// are here (`mix_editor_find_vocals`).
fn mapped(from: &pages::Item, to: &pages::Item) -> transition::Voices {
    transition::Voices::mapped(from.video_id.as_deref().unwrap_or_default(), to.video_id.as_deref().unwrap_or_default())
}

fn editor_data(
    from: &pages::Item,
    to: &pages::Item,
    settings: Settings,
    saved: Settings,
    out: Option<&Analysis>,
    inn: Option<&Analysis>,
) -> MixEditorData {
    let out_length = out.as_ref().map_or(crate::lyrics::seconds_of(&from.duration) as f64, |a| a.length as f64);
    let mix_length = tonearm_core::next_song::mix_length(tonearm_core::settings::crossfade());
    let step = tonearm_core::mix_editor::drag_step(&settings, out, out_length, inn, mix_length, false);
    let voices = voices_of(from, to);
    let data = tonearm_core::mix_editor::editor_data(settings, saved, out, out_length, inn, mix_length, step, voices.as_ref(), &mapped(from, to));
    let ids = from.video_id.as_deref().zip(to.video_id.as_deref());
    let library_mix = ids.and_then(|(a, b)| tonearm_core::library::library_mix(a, b));
    let has_own = ids.is_some_and(|(a, b)| tonearm_core::library::transition(a, b).is_some());
    let verified = tonearm_core::mix_editor::Verified::of(library_mix.as_ref(), &settings);
    let shown = tonearm_core::mix_editor::Shown::of(&settings, out.is_some() && inn.is_some());
    let menu = tonearm_core::mix_editor::save_menu(shown, data.changed, has_own, verified, false);
    MixEditorData {
        save_menu: SaveMenuView {
            primary: menu.primary.number(),
            label: menu.label.to_string(),
            choices: menu
                .choices
                .iter()
                .map(|c| SaveChoiceView {
                    act: c.act.number(),
                    title: c.title.to_string(),
                    line: c.line.to_string(),
                    enabled: c.enabled,
                    danger: c.danger,
                })
                .collect(),
        },
        verified: library_mix.is_some(),
        settings: settings.into(),
        presets: data.presets,
        preset_selected: data.preset_selected,
        choices: data
            .choices
            .into_iter()
            .map(|choice| MixEditorChoice {
                title: choice.title,
                options: choice.options,
                selected: choice.selected as u32,
                accent: choice.accent,
            })
            .collect(),
        changed: data.changed,
        can_beatmatch: data.can_beatmatch,
        why_unmatched: data.why_unmatched,
        beatmatch: data.beatmatch,
        key_lock: data.key_lock,
        from: MixEditorSong {
            bpm: data.from.bpm,
            camelot: data.from.camelot,
            key_color: data.from.key_color,
            analyzing: from
                .video_id
                .as_deref()
                .is_some_and(|id| tonearm_core::analysis::progress(id) != tonearm_core::analysis::Progress::Idle),
            analysed: out.is_some(),
        },
        to: MixEditorSong {
            bpm: data.to.bpm,
            camelot: data.to.camelot,
            key_color: data.to.key_color,
            analyzing: to
                .video_id
                .as_deref()
                .is_some_and(|id| tonearm_core::analysis::progress(id) != tonearm_core::analysis::Progress::Idle),
            analysed: inn.is_some(),
        },
        picture: MixPicture {
            card_from: data.picture.card_from,
            card_to: data.picture.card_to,
            span: data.picture.span,
            out_wave: data.picture.out_wave,
            out_low: data.picture.out_low,
            in_wave: data.picture.in_wave,
            in_low: data.picture.in_low,
            volume: data.picture.volume,
            bass: data.picture.bass,
            filter: data.picture.filter,
            effect: data.picture.effect,
            loop_first: data.picture.loop_first,
            loop_rest: data.picture.loop_rest,
            out_sung: data.picture.out_sung,
            in_sung: data.picture.in_sung,
            out_sung_until: data.picture.out_sung_until,
            in_sung_from: data.picture.in_sung_from,
            bars: data.picture.bars,
            beats: data.picture.beats,
            centre: data.picture.centre,
            left: data.picture.left,
            right: data.picture.right,
            in_speed: data.picture.in_speed,
            step: data.picture.step,
            out_start: data.picture.out_start,
            in_from: data.picture.in_from,
            out_marks: data.picture.out_marks.iter().flat_map(|&(x, n)| [x, n as f32]).collect(),
            in_marks: data.picture.in_marks.iter().flat_map(|&(x, n)| [x, n as f32]).collect(),
            palette: MixPalette {
                out_wave: data.picture.palette.out_wave,
                in_wave: data.picture.palette.in_wave,
                low: data.picture.palette.low,
                volume: data.picture.palette.volume,
                bass: data.picture.palette.bass,
                filter: data.picture.palette.filter,
                effect: data.picture.palette.effect,
                looping: data.picture.palette.looping,
                vocals: data.picture.palette.vocals,
            },
        },
    }
}

impl Tonearm {
    /// Blocks until each song is analysed: where a mix starts comes from
    /// their beats and sections, so without them a preview would start from
    /// a guess near the end. Analyses are asked of the community first, then
    /// worked out here; after a minute it goes on with what there is.
    fn wait_for_analyses(&self, items: &[&pages::Item]) {
        let missing = |items: &[&pages::Item]| -> Vec<String> {
            items
                .iter()
                .filter_map(|item| item.video_id.clone())
                .filter(|id| !tonearm_core::library::has_analysis(id))
                .collect()
        };
        let ids = missing(items);
        if ids.is_empty() {
            return;
        }
        tonearm_core::analysis_share::fetch_many(&ids);
        for item in items {
            // Queues one saved here; fetches the sound of any other.
            let _ = analysis(item);
            self.analyse_for_editor(item);
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !missing(items).is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }

    /// The analyzer only takes songs saved on the phone, or ones just played.
    /// The editor wants both of its songs now, so one that is neither has its
    /// sound fetched and handed over, ahead of everything waiting.
    fn analyse_for_editor(&self, item: &pages::Item) {
        let Some(id) = item.video_id.clone() else {
            return;
        };
        if tonearm_core::library::has_analysis(&id) || tonearm_core::offline::saved_file(&id).is_some() {
            return;
        }
        {
            let mut tried = fetched();
            if tried.get(&id).is_some_and(|at| at.elapsed() < FETCH_RETRY) {
                return;
            }
            tried.insert(id.clone(), std::time::Instant::now());
        }
        let resolver = self.resolver.clone();
        let _ = std::thread::Builder::new().name("analyse-editor".into()).spawn(move || {
            let bytes = resolver
                .resolve(&id)
                .and_then(|stream| tonearm_core::audio::fetch_all(&stream.url, &stream.headers));
            match bytes {
                Ok(bytes) => {
                    unfetched().remove(&id);
                    tonearm_core::analysis::submit_at(&id, &bytes, tonearm_core::analysis::Priority::Now);
                }
                Err(message) => {
                    eprintln!("tonearm: analysing {id} for the editor: {message}");
                    unfetched().insert(id);
                }
            }
        });
    }
}

#[uniffi::export]
impl Tonearm {
    /// Whether the editor waits on a song whose sound couldn't be fetched.
    pub fn mix_editor_no_sound(&self, from: pages::Item, to: pages::Item) -> bool {
        let failed = unfetched();
        [from.video_id, to.video_id].into_iter().flatten().any(|id| failed.contains(&id) && !tonearm_core::library::has_analysis(&id))
    }

    /// Drops every saved analysis, for testing the shared ones on the
    /// server: `am start -n app.tonearm/.MainActivity --ez forget_analyses true`.
    pub fn forget_analyses(&self) -> u32 {
        let gone = tonearm_core::library::forget_analyses() as u32;
        self.forget_fade();
        gone
    }

    /// Whether a playlist has mix mode on.
    pub fn playlist_mix_enabled(&self, playlist_id: String) -> bool {
        tonearm_core::dj::mixed_playlists().contains(&playlist_id)
    }

    /// As `playlist_mix_enabled`, by a page's id too and without asking the
    /// database each time, so a list on its way is laid out for it.
    pub fn playlist_mixes(&self, page_id: String) -> bool {
        tonearm_core::dj::is_mixed(&page_id)
    }

    /// Turns a playlist's mix mode on or off.
    pub fn set_playlist_mix(&self, playlist_id: String, on: bool) {
        tonearm_core::library::set_playlist_mix(&playlist_id, on);
        let current = self.playlist_origin.lock().unwrap().as_deref() == Some(playlist_id.as_str());
        if current {
            self.mix_mode.store(on, Ordering::SeqCst);
            self.analyze_when_needed();
            self.forget_fade();
        } else if !on {
            self.analyze_when_needed();
        }
    }

    /// Starts a song from a playlist page, retaining the playlist as the
    /// queue's source even when mix mode is currently off.
    pub fn play_list_from_playlist(
        &self,
        items: Vec<pages::Item>,
        index: u32,
        playlist_id: String,
        all: bool,
    ) -> Result<(), TonearmError> {
        let start = items.iter().take(index as usize).filter(|item| item.video_id.is_some()).count();
        let songs: Vec<Song> = items
            .iter()
            .map(pages::core_item)
            .filter_map(|item| song(&item))
            .collect();
        if !all && self.party_guest_tap(&songs, start) {
            return Ok(());
        }
        self.set_queue_from_playlist(songs, start as u32, Some(playlist_id))
    }

    /// Goes up whenever an analysis starts, moves on or finishes, so an
    /// open playlist knows to fetch its `mix_rows` again.
    pub fn analysis_version(&self) -> u64 {
        tonearm_core::analysis::version()
    }

    /// The tempo and key of each of `video_ids` that has been analysed.
    pub fn song_tempos(&self, video_ids: Vec<String>) -> std::collections::HashMap<String, SongTempo> {
        tonearm_core::library::summaries(&video_ids)
            .into_iter()
            .map(|(id, summary)| {
                let (bpm, key) = summary.shown();
                (id, SongTempo { bpm, key_color: tonearm_core::mix_editor::key_color(&key), key })
            })
            .collect()
    }

    /// The tempo and key heard right now, while a mix changes them; empty
    /// while none is under way or the song leading it has no analysis.
    pub fn mix_heard(&self) -> Option<SongTempo> {
        if self.mix_under_way(false).length_ms == 0 && !self.audio.status.mix_settling() {
            return None;
        }
        let heard = self.audio.status.mix_heard()?;
        let (bpm, key) = heard.shown(self.mixing.lock().unwrap().as_ref()?.songs)?;
        Some(SongTempo { bpm, key_color: tonearm_core::mix_editor::key_color(&key), key })
    }

    /// A song's line in the queue, the same on both apps.
    pub fn queue_line(&self, song: crate::Song) -> String {
        tonearm_core::queue::line(&song.artist, &song.duration)
    }

    /// Mix metadata for the ordered songs of a playlist.
    /// `songs` are the playlist's rows that play, in order. Videos among
    /// them are never analysed, as on the computer: their tempo and key
    /// are left empty, waiting for nothing.
    pub fn mix_rows(&self, playlist_id: String, songs: Vec<pages::Item>) -> Vec<MixRow> {
        if !self.playlist_mix_enabled(playlist_id) {
            return Vec::new();
        }
        tonearm_core::analysis::set_enabled(true);
        let video_ids: Vec<String> = songs.iter().filter_map(|s| s.video_id.clone()).collect();
        let videos: std::collections::HashSet<&str> = songs
            .iter()
            .filter(|s| tonearm_core::innertube::is_video(&pages::core_item(s)))
            .filter_map(|s| s.video_id.as_deref())
            .collect();
        let summaries = tonearm_core::library::summaries(&video_ids);
        for id in &video_ids {
            if !summaries.contains_key(id) && !videos.contains(id.as_str()) {
                tonearm_core::analysis::request(id);
            }
        }
        video_ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let summary = summaries.get(id);
                let next = video_ids.get(index + 1);
                let transition = next
                    .and_then(|next| tonearm_core::library::transition(id, next))
                    .map_or_else(|| if next.is_some() { "Auto" } else { "" }.to_string(), |s| s.label().to_string());
                let (bpm, key) = summary.map(tonearm_core::library::Summary::shown).unwrap_or_default();
                MixRow {
                    from_video_id: id.clone(),
                    to_video_id: next.cloned(),
                    bpm,
                    key_color: tonearm_core::mix_editor::key_color(&key),
                    key,
                    transition,
                    analyzing: summary.is_none()
                        && tonearm_core::analysis::progress(id) != tonearm_core::analysis::Progress::Idle,
                    analysis_state: match summary {
                        Some(_) => 0,
                        None if videos.contains(id.as_str()) => 0,
                        None => match tonearm_core::analysis::progress(id) {
                            tonearm_core::analysis::Progress::Working => 1,
                            tonearm_core::analysis::Progress::Waiting => 2,
                            tonearm_core::analysis::Progress::Idle => 3,
                            tonearm_core::analysis::Progress::Fetching => 4,
                        },
                    },
                    verified: next.is_some_and(|next| tonearm_core::library::has_library_mix(id, next)),
                    analysis_fraction:tonearm_core::analysis::fraction(id),
                }
            })
            .collect()
    }

    /// Loads the transition editor's plain data for two songs.
    pub fn mix_editor(&self, from: pages::Item, to: pages::Item) -> Result<MixEditorData, TonearmError> {
        let (Some(from_id), Some(to_id)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        tonearm_core::analysis::set_enabled(true);
        let out = analysis(&from);
        let inn = analysis(&to);
        self.analyse_for_editor(&from);
        self.analyse_for_editor(&to);
        let saved = settings_for(&from, &to, out.as_ref(), inn.as_ref());
        let initial = tonearm_core::library::transition(from_id, to_id).unwrap_or(saved);
        Ok(editor_data(&from, &to, initial, saved, out.as_ref(), inn.as_ref()))
    }

    pub fn mix_editor_view(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
    ) -> Result<MixEditorData, TonearmError> {
        let (Some(from_id), Some(to_id)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        tonearm_core::analysis::set_enabled(true);
        let out = analysis(&from);
        let inn = analysis(&to);
        self.analyse_for_editor(&from);
        self.analyse_for_editor(&to);
        let saved = settings_for(&from, &to, out.as_ref(), inn.as_ref());
        let current = Settings::try_from(&settings)?;
        let _ = (from_id, to_id);
        Ok(editor_data(&from, &to, current, saved, out.as_ref(), inn.as_ref()))
    }

    pub fn mix_editor_preset(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
        index: u32,
    ) -> Result<MixSettings, TonearmError> {
        let (Some(_), Some(_)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        tonearm_core::analysis::set_enabled(true);
        let out = analysis(&from);
        let inn = analysis(&to);
        let current = Settings::try_from(&settings)?;
        Ok(tonearm_core::mix_editor::pick_preset(current, index as usize, out.as_ref(), inn.as_ref())?.into())
    }

    /// The choice at `index` of row `part` of the editor's data.
    pub fn mix_editor_choice(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
        part: u32,
        index: u32,
    ) -> Result<MixSettings, TonearmError> {
        use tonearm_core::mix_editor::{pick_choice, pick_vocals, CHOICE_VOCALS};
        let settings = Settings::try_from(&settings)?;
        Ok(match part as usize {
            CHOICE_VOCALS => pick_vocals(settings, index as usize, &mapped(&from, &to))?,
            part => pick_choice(settings, part, index as usize)?,
        }
        .into())
    }

    /// Gets the songs' better vocals maps, which say what the Vocals row
    /// offers. Whether either has one. Blocks on the network.
    pub fn mix_editor_find_vocals(&self, from: pages::Item, to: pages::Item) -> bool {
        let found = [from, to].map(|song| song.video_id.is_some_and(|id| tonearm_core::karaoke::singing::find(&id)));
        found.contains(&true)
    }

    /// Moves where the old song's singing stops (`side` 0) or the new one's
    /// starts to `at`, 0 to 1 through the mix.
    pub fn mix_editor_move_vocals(&self, settings: MixSettings, side: u32, at: f64) -> Result<MixSettings, TonearmError> {
        Ok(tonearm_core::mix_editor::move_vocals(Settings::try_from(&settings)?, side as usize, at).into())
    }

    pub fn mix_editor_drag(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
        side: u32,
        seconds: f64,
        exact: bool,
    ) -> Result<MixSettings, TonearmError> {
        let (Some(_), Some(_)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        if !seconds.is_finite() {
            return Err("Transition timing must be finite".to_string().into());
        }
        tonearm_core::analysis::set_enabled(true);
        let out = analysis(&from);
        let inn = analysis(&to);
        let out_length = out.as_ref().map_or(crate::lyrics::seconds_of(&from.duration) as f64, |a| a.length as f64);
        let mix_length = tonearm_core::next_song::mix_length(tonearm_core::settings::crossfade());
        Ok(tonearm_core::mix_editor::drag(
            Settings::try_from(&settings)?,
            side as usize,
            seconds,
            exact,
            out.as_ref(),
            out_length,
            inn.as_ref(),
            mix_length,
            voices_of(&from, &to).as_ref(),
        )?
        .into())
    }

    pub fn mix_editor_beatmatch(&self, settings: MixSettings, can_beatmatch: bool) -> Result<MixSettings, TonearmError> {
        Ok(tonearm_core::mix_editor::toggle_beatmatch(Settings::try_from(&settings)?, can_beatmatch).into())
    }

    pub fn mix_editor_key_lock(&self, settings: MixSettings, can_beatmatch: bool) -> Result<MixSettings, TonearmError> {
        Ok(tonearm_core::mix_editor::toggle_key_lock(Settings::try_from(&settings)?, can_beatmatch).into())
    }

    /// Keeps the mix of the editor, to be verified next with `verify`.
    pub fn set_transition(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
        verify: bool,
    ) -> Result<(), TonearmError> {
        let (Some(from_id), Some(to_id)) = (from.video_id.as_deref(), to.video_id.as_deref()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        let settings = Settings::try_from(&settings)?;
        tonearm_core::library::keep_transition(from_id, to_id, tonearm_core::mix_editor::to_keep(settings, verify));
        self.preview_mix.lock().unwrap().take();
        self.forget_fade();
        Ok(())
    }

    /// Whether the account is a developer's, who gets Edit transition's
    /// Share this fix (docs/automix-plan.md, step 2). Asked of the server
    /// once at start; the editor reads the answer with `mix_developer_known`.
    pub fn mix_developer(&self) -> bool {
        tonearm_core::mix_report::is_developer()
    }

    /// The last answer of `mix_developer`, at once.
    pub fn mix_developer_known(&self) -> bool {
        tonearm_core::mix_lessons::is_developer()
    }

    /// Puts the pair's mix kept here into the correction library (`verify`),
    /// or takes the pair out of it, as the Save menu does. A developer's
    /// account only, as the server also holds.
    pub fn verify_mix(&self, from: pages::Item, to: pages::Item, verify: bool) -> Result<(), TonearmError> {
        let (Some(a), Some(b)) = (from.video_id.as_deref(), to.video_id.as_deref()) else { return Ok(()) };
        if !(tonearm_core::mix_lessons::is_developer() || tonearm_core::mix_report::is_developer()) {
            return Ok(());
        }
        tonearm_core::mix_library::share(a, b, verify).map_err(Into::into)
    }

    /// Whether both songs are analysed, so a preview of their mix starts at
    /// once; otherwise it waits for them, and the app says so.
    pub fn mix_analysed(&self, from: pages::Item, to: pages::Item) -> bool {
        [from, to].iter().all(|item| item.video_id.as_deref().is_some_and(tonearm_core::library::has_analysis))
    }

    /// Plays two songs from just before their edited transition, once both
    /// are analysed (see `wait_for_analyses`).
    pub fn preview_transition(
        &self,
        from: pages::Item,
        to: pages::Item,
        settings: MixSettings,
        rest: Vec<pages::Item>,
    ) -> Result<(), TonearmError> {
        let current = Settings::try_from(&settings)?;
        // A music video that wouldn't show plays as its song, so that is what
        // the preview is planned from.
        let [from, to] = [from, to].map(|item| {
            tonearm_core::song_version::instead_of(&self.client, &pages::core_item(&item)).map_or(item, |song| pages::item(&song))
        });
        let (Some(from_id), Some(to_id)) = (from.video_id.clone(), to.video_id.clone()) else {
            return Err("Both songs need a video id".to_string().into());
        };
        self.wait_for_analyses(&[&from, &to]);
        let out = analysis(&from);
        let inn = analysis(&to);
        let duration = out.as_ref().map_or(crate::lyrics::seconds_of(&from.duration) as f64, |a| a.length as f64);
        let mix_length = tonearm_core::next_song::mix_length(tonearm_core::settings::crossfade());
        let voices = transition::Voices::of(&from_id, &to_id);
        let run = tonearm_core::mix_editor::preview_run(current, out.as_ref(), duration, inn.as_ref(), mix_length, Some(&voices));
        // `rest` is what follows the pair in the list it was heard from.
        let songs = [from, to]
            .into_iter()
            .chain(rest)
            .map(|item| pages::core_item(&item))
            .filter_map(|item| song(&item))
            .collect::<Vec<_>>();
        if songs.len() < 2 {
            return Err("Both songs need a video id".to_string().into());
        }
        let start_ms = (run.start * 1000.0) as u64;
        let preview = crate::PreviewMix {
            from: from_id.clone(),
            to: to_id,
            settings: current,
            out_start: run.out_start,
            in_from: run.in_from,
            speed: run.in_speed,
            left: run.left,
            right: run.right,
        };
        // A remote: the active device plays it, from the same place, mixed.
        // Kept here too, so the editor's playhead follows that device.
        // Its choices go too, saved or not, so the device plays the mix
        // this editor shows.
        if self.connect_play_list(&songs, 0, Some(start_ms), true, Some(&current), true) {
            *self.preview_mix.lock().unwrap() = Some(preview);
            return Ok(());
        }
        *self.resume_at.lock().unwrap() = Some((from_id, start_ms));
        // The pair alone, with the queue set aside until the editor closes.
        self.preview_start.store(true, Ordering::SeqCst);
        self.set_queue_from_playlist(songs, 0, None)?;
        *self.preview_mix.lock().unwrap() = Some(preview);
        // The old plan for the pair was for other settings.
        self.plans.lock().unwrap().forget();
        self.mix_mode.store(true, Ordering::SeqCst);
        tonearm_core::analysis::set_enabled(true);
        Ok(())
    }

    /// Puts the queue set aside for a preview back, paused at its place.
    /// Whether it was playing, or None with none set aside.
    pub(crate) fn put_held_back(&self) -> Option<bool> {
        if self.held.lock().unwrap().is_none() {
            return None;
        }
        self.silence();
        // Locked until the queue is back: till then the player has the
        // preview's pair, which the Party's votes must not go by, and a song
        // added now waits to go in the queue itself (see `with_own_queue`).
        let mut held = self.held.lock().unwrap();
        let Held { session, playing } = held.take()?;
        self.apply_session(session);
        Some(playing)
    }

    /// Stops the sound for another queue to come in. A song still being found
    /// doesn't start after.
    pub(crate) fn silence(&self) {
        let _turn = self.turn.lock().unwrap();
        self.new_request();
        self.seek_hold.clear();
        self.audio.stop();
        self.loading.store(false, Ordering::SeqCst);
    }

    /// Sets the queue aside for a preview of the pair alone.
    pub(crate) fn hold_queue(&self) {
        if self.held.lock().unwrap().is_some() {
            return;
        }
        let state = self.audio.status.state.load(Ordering::SeqCst);
        if let Some(session) = self.session_now(state) {
            *self.held.lock().unwrap() = Some(Held { session, playing: state == tonearm_core::audio::PLAYING });
        }
    }

    /// The editor closed: the queue set aside comes back, with its song at
    /// the place it was, playing again if it was playing. Also what another
    /// device's editor asks when its preview played here.
    pub fn end_mix_preview(&self) {
        self.connect_end_preview();
        let was_playing = self.put_held_back();
        // The player is the host's or another device's now.
        if crate::party::guest() || self.connect_remote_view().is_some() {
            self.preview_mix.lock().unwrap().take();
            return;
        }
        match was_playing {
            Some(true) => {
                let _ = self.play_current();
            }
            Some(false) => {}
            // With no queue to put back (none was playing), the preview
            // just stops where it is.
            None => {
                if self.preview_mix.lock().unwrap().take().is_some() {
                    self.audio.pause();
                }
            }
        }
    }

    /// Where the active preview is in the editor's picture, 0 to 1; NaN
    /// while the song coming in waits to start.
    pub fn mix_preview_position(&self) -> Option<f32> {
        let preview = self.preview_mix.lock().unwrap();
        let preview = preview.as_ref()?;
        let (video_id, position) = self.preview_heard()?;
        let at = if video_id == preview.from {
            position - preview.out_start
        } else if video_id == preview.to && preview.in_from < 0.0 && position <= 0.0 {
            // The song coming in is still waiting to start, part way into the
            // mix: NaN tells the playhead to run on by its own clock.
            return Some(f32::NAN);
        } else if video_id == preview.to {
            (position - preview.in_from) / preview.speed
        } else {
            return None;
        };
        (at >= preview.left && at <= preview.right)
            .then_some(((at - preview.left) / (preview.right - preview.left)) as f32)
    }

    /// Whether a preview plays: one of its two songs is the song playing,
    /// and it has not ended or failed.
    pub fn mix_preview_active(&self) -> bool {
        let preview = self.preview_mix.lock().unwrap();
        let Some(preview) = preview.as_ref() else {
            return false;
        };
        let Some((video_id, _)) = self.preview_heard() else {
            return false;
        };
        if video_id != preview.from && video_id != preview.to {
            return false;
        }
        // A remote's device says only whether it plays: paused counts, as
        // here, until another song comes on.
        if self.connect_remote_view().is_some() {
            return true;
        }
        !matches!(
            self.audio.status.state.load(Ordering::SeqCst),
            tonearm_core::audio::ENDED | tonearm_core::audio::FAILED
        )
    }
}

impl Tonearm {
    /// Does `change` to the queue the user has: during a preview, the one set
    /// aside for it, so songs added meanwhile are there when it comes back.
    pub(crate) fn with_own_queue<R>(&self, change: impl FnOnce(&mut Queue<Song>) -> R) -> R {
        let mut held = self.held.lock().unwrap();
        match held.as_mut() {
            Some(held) => held.session.change_queue(crate::resume::from_saved, crate::resume::to_saved, change),
            None => change(&mut self.queue.lock().unwrap()),
        }
    }

    /// The song heard and where in it, in seconds: this phone's, or, while
    /// it is a Tonearm Connect remote, the active device's as it last said
    /// and run on since.
    fn preview_heard(&self) -> Option<(String, f64)> {
        if let Some(remote) = self.connect_remote_view() {
            let song = remote.songs.first()?;
            return Some((song.video_id.clone(), remote.clock.position_ms() as f64 / 1000.0));
        }
        let song = self.current_song()?;
        // What is heard, not what the mixer has made: while casting, the
        // device plays the stream a moment behind it.
        let status = &self.audio.status;
        let position = status
            .position_ms
            .load(Ordering::SeqCst)
            .saturating_sub(status.lag_ms.load(Ordering::SeqCst)) as f64
            / 1000.0;
        Some((song.video_id, position))
    }
}
