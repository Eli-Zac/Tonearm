//! What the queue thread does a few times a second while songs play, as the
//! desktop's tick does: levelling each song's loudness, crossfading into
//! the next song (or starting it gaplessly with crossfade off), and telling
//! Last.fm and the listening history what was played.

use crate::{song_item, Song, Tonearm};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tonearm_core::listen::Moment;
use tonearm_core::{audio, history, next_song, offline, services};

/// Now, in Unix seconds, as Discord's timer counts.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}


#[cfg(target_os = "android")]
#[link(name = "log")]
extern "C" {
    fn __android_log_write(priority: i32, tag: *const u8, text: *const u8) -> i32;
}

/// A line in logcat under the tag `Tonearm`, for what a skip did, and in the
/// log file Settings saves a copy of. Nothing in logcat off Android, where
/// the bindings are generated.
pub(crate) fn log(line: &str) {
    crate::app_log::write(line);
    #[cfg(target_os = "android")]
    {
        let mut text: Vec<u8> = line.bytes().filter(|b| *b != 0).collect();
        text.push(0);
        // SAFETY: both strings are NUL terminated and outlive the call.
        unsafe { __android_log_write(4, b"Tonearm\0".as_ptr(), text.as_ptr()) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = line;
}

/// How a song chosen by hand got on.
pub(crate) enum Faded {
    /// The old song is mixing into it.
    Done,
    /// A newer request took over.
    Superseded,
    /// No mix: start it the plain way. Gives the input back.
    Cut(audio::Input),
}

/// The song opened ahead, to crossfade or follow into.
pub(crate) struct FadeNext {
    /// Names it to the audio engine.
    token: u64,
    /// The engine generation of the song it follows.
    generation: u64,
    /// Its queue place and video id, to notice the queue changing.
    index: usize,
    video_id: String,
    /// Handed to the engine to start gaplessly when this song ends.
    armed: bool,
}

/// A song as Last.fm and Discord are told of it. `seconds` is its length as
/// the player knows it, 0 for as listed.
pub(crate) fn service_track(song: &Song, seconds: f32, position: f32) -> services::Track {
    let artists = song_item(song).artists;
    services::Track {
        title: song.title.clone(),
        lead_artist: tonearm_core::listen::lead_artist(&artists, &song.artist),
        // Every artist, as Spotify lists them on Discord.
        artist: if artists.len() > 1 {
            artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")
        } else {
            song.artist.clone()
        },
        album: song.album.clone(),
        seconds: if seconds > 0.0 { seconds } else { crate::lyrics::seconds_of(&song.duration) },
        art: song.cover.clone(),
        position,
    }
}

impl Tonearm {
    /// One tick of the queue thread.
    pub(crate) fn tick(self: &Arc<Self>) {
        let status = &self.audio.status;
        // A song the engine started gaplessly: the queue moves on to it.
        let followed = status.followed.swap(0, Ordering::SeqCst);
        if followed != 0 {
            self.followed(followed);
        }
        let generation = status.generation.load(Ordering::SeqCst);
        let state = status.state.load(Ordering::SeqCst);
        let playing = state == audio::PLAYING;
        let duration = status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        if playing && self.gained.swap(generation, Ordering::SeqCst) != generation {
            self.apply_gain(generation);
        }
        self.track_listening(generation, playing, duration);
        self.cast_now_playing();
        // Loading, the last song still plays, not the queue's.
        let playing = playing && !self.loading.load(Ordering::SeqCst);
        self.put_back.lock().unwrap().tick(playing, std::time::Instant::now());
        if playing {
            self.crossfade_check(generation, duration);
        }
    }

    // ------------------------------------------------------------ levelling

    /// The gain that brings `video_id` to the chosen loudness. One while
    /// levelling is off or its loudness is not known yet.
    fn gain_for(&self, video_id: &str) -> f32 {
        let lkfs = self.loudness.lock().unwrap().get(video_id).copied().flatten();
        tonearm_core::settings::levelling_gain(self.levelling.load(Ordering::SeqCst), lkfs)
    }

    /// Sends the song under `generation` its levelling gain, looking its
    /// loudness up first when that is not known yet.
    pub(crate) fn apply_gain(self: &Arc<Self>, generation: u64) {
        let Some(video_id) = self.current_song().map(|s| s.video_id) else { return };
        let known = self.loudness.lock().unwrap().contains_key(&video_id);
        if known {
            self.audio.gain(generation, self.gain_for(&video_id));
            return;
        }
        // Asked once: None marks it asked.
        self.loudness.lock().unwrap().insert(video_id.clone(), None);
        let worker = self.clone();
        std::thread::spawn(move || {
            let lkfs = worker.client.loudness(&video_id).ok().flatten();
            {
                let mut known = worker.loudness.lock().unwrap();
                if known.len() > 500 {
                    known.clear();
                }
                known.insert(video_id.clone(), lkfs);
            }
            worker.audio.gain(generation, worker.gain_for(&video_id));
        });
    }

    // ------------------------------------------------------------ crossfade

    /// Opens the next song ahead of the end, and once the playing song
    /// reaches the fade or mix, moves on into it, as core's
    /// `next_song::decide` says. With crossfade off the next song is handed
    /// to the engine to start the moment this one ends.
    fn crossfade_check(self: &Arc<Self>, generation: u64, duration: f32) {
        // The sleep timer stops after this song, so nothing follows it,
        // and a song armed to follow is called off.
        if self.sleeps_after_song() {
            if self.fade.lock().unwrap().take().is_some_and(|n| n.armed) {
                self.audio.unfollow();
            }
            // Nothing follows here, so no mix for Party guests either.
            crate::party::note_host_mix(None, None, 0.0);
            return;
        }
        self.scheduled_check(generation, duration);
    }

    /// How the playing song runs into the next one: gapless, a Basic or
    /// Automix crossfade (mixes in its Experimental style), or a mix in a
    /// playlist with mix mode on or a preview, which mix even with
    /// crossfade off.
    pub(crate) fn mixing(&self) -> next_song::Mixing {
        let mix = self.mix_mode.load(Ordering::SeqCst) || self.preview_mix.lock().unwrap().is_some();
        next_song::mixing(self.crossfade.load(Ordering::SeqCst), self.crossfade_automix.load(Ordering::SeqCst), mix)
    }

    /// Runs the analyzer only while something uses it: mix mode, a preview
    /// or an Automix crossfade. It is off otherwise, to spare the battery.
    /// The mix editor turns it on for itself while open.
    pub(crate) fn analyze_when_needed(&self) {
        tonearm_core::analysis::set_enabled(self.mixing().is_mix());
    }

    /// How long a song started by hand crossfades from the one playing, in
    /// seconds, or None when it should simply start: the setting is off, the
    /// crossfade is off, nothing is playing, or too little of the old song is
    /// left to fade. A short song left shortens the fade to what it has.
    pub(crate) fn manual_fade_seconds(&self) -> Option<f32> {
        let status = &self.audio.status;
        next_song::hand_fade_seconds(
            self.crossfade_manual.load(Ordering::SeqCst),
            self.hand_crossfade(),
            status.state.load(Ordering::SeqCst) == audio::PLAYING,
            status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0,
            status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0,
        )
    }

    /// The crossfade seconds a song picked by hand fades over: in a mix,
    /// the mix's own, so it mixes even with the crossfade off.
    fn hand_crossfade(&self) -> u32 {
        match self.mixing() {
            next_song::Mixing::Mix(seconds) => seconds.round() as u32,
            _ => self.crossfade.load(Ordering::SeqCst),
        }
    }

    /// Opens `input` in the background and mixes the playing song into it,
    /// as a song chosen by hand does. The queue has already moved to it.
    /// Waits for it to open, but gives way to a newer request.
    pub(crate) fn fade_into(&self, input: audio::Input, seconds: f32, request: u64) -> Faded {
        let token = {
            let Some(_turn) = self.turn_for(request) else { return Faded::Superseded };
            // A song armed to follow would start in this one's place.
            if self.fade.lock().unwrap().take().is_some_and(|n| n.armed) {
                self.audio.unfollow();
            }
            let token = self.fade_token.fetch_add(1, Ordering::SeqCst) + 1;
            self.audio.prepare(input.clone(), token);
            token
        };
        let status = &self.audio.status;
        let waited = std::time::Instant::now();
        while status.prepared.load(Ordering::SeqCst) != token {
            if self.request.load(Ordering::SeqCst) != request {
                log("manual fade: superseded by a newer request");
                return Faded::Superseded;
            }
            if waited.elapsed() > next_song::HAND_FADE_WAIT {
                log("manual fade: the song did not open in time, cutting");
                return Faded::Cut(input);
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        // The old song went on playing meanwhile: what is left of it now.
        let duration = status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let position = status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let left = duration - position;
        let playing = status.state.load(Ordering::SeqCst) == audio::PLAYING;
        let Some(left_fade) = next_song::hand_fade_seconds(true, self.hand_crossfade(), playing, duration, position) else {
            log("manual fade: nothing left of the old song, cutting");
            return Faded::Cut(input);
        };
        let seconds = seconds.min(left_fade);
        log(&format!(
            "manual fade: mixing over {seconds:.1} s, opened in {} ms, {left:.1} s of the old song left",
            waited.elapsed().as_millis()
        ));
        // In a mix, a quick beat matched mix when the two songs allow it.
        let m = self.mixing();
        let quick = if m.is_mix() {
            let from = self.sounding.lock().unwrap().clone();
            let to = self.current_song().map(|s| s.video_id);
            let out = from.as_deref().and_then(tonearm_core::library::analysis);
            let inn = to.as_deref().and_then(tonearm_core::library::analysis);
            next_song::hand_mix(out.as_ref(), inn.as_ref(), duration, position)
        } else {
            None
        };
        let plan = quick.unwrap_or_else(|| next_song::hand_plan(duration, seconds));
        let Some(_turn) = self.turn_for(request) else { return Faded::Superseded };
        let index = self.queue.lock().unwrap().index();
        let to = self.current_song().map(|s| s.video_id).unwrap_or_default();
        *self.mix_in.lock().unwrap() = m.is_mix().then(|| (to, next_song::mix_in_span(&plan)));
        self.mix_into(token, index, plan, m.is_mix());
        self.loading.store(false, Ordering::SeqCst);
        Faded::Done
    }

    /// Plays the crossfade, or the saved or automatic transition of a mixed
    /// playlist, as core's `next_song::decide` says, with the plan for each
    /// pair worked out once and kept.
    fn scheduled_check(self: &Arc<Self>, generation: u64, duration: f32) {
        let target = {
            let queue = self.queue.lock().unwrap();
            queue.follows().and_then(|i| queue.items().get(i).map(|s| (i, s.video_id.clone())))
        };
        let next_video = {
            let queue = self.queue.lock().unwrap();
            target.as_ref().and_then(|(i, _)| queue.items().get(*i)).is_some_and(|s| s.is_video)
        };
        let m = self.mixing();
        let mut planned = None;
        let status = &self.audio.status;
        // Where a seek is going, not the place before it, which could be
        // where the mix starts.
        let position = self.seek_hold.heading(status.position_ms.load(Ordering::SeqCst)) as f32 / 1000.0;
        if let (Some((_, video_id)), true) = (&target, duration > 0.0) {
            let Some(current) = self.current_song() else {
                return;
            };
            let playing = current.video_id;
            // Songs only, as on the computer: videos are never analysed.
            // Ahead of everything else, even streamed: taken as soon as
            // their download is whole.
            if m.is_mix() && !current.is_video {
                tonearm_core::analysis::want_soon(&playing, tonearm_core::analysis::Priority::Playing);
            }
            if m.is_mix() && !next_video {
                tonearm_core::analysis::want_soon(video_id, tonearm_core::analysis::Priority::Next);
            }
            // Read before the cache is locked: the editor locks them the
            // other way round.
            let preview = self
                .preview_mix
                .lock()
                .unwrap()
                .as_ref()
                .filter(|mix| mix.from == playing && &mix.to == video_id)
                .map(|mix| mix.settings);
            planned = self.plans.lock().unwrap().plan_at(&playing, video_id, m, Some((position, duration)), || {
                let out = tonearm_core::library::analysis(&playing);
                let inn = tonearm_core::library::analysis(video_id);
                let saved = next_song::saved_for(m, &playing, video_id, preview.is_some());
                // A mix keeps two voices apart once the songs' synced lyrics
                // are in; asked for now, they plan the mix again as they come.
                if m.is_mix() {
                    let queue = self.queue.lock().unwrap();
                    for id in [playing.as_str(), video_id.as_str()] {
                        if let Some(song) = queue.items().iter().find(|s| s.video_id == id) {
                            let seconds = crate::lyrics::seconds_of(&song.duration);
                            tonearm_core::vocals::prefetch(&self.client, id, &song.title, &song.artist, seconds);
                        }
                    }
                }
                let voices = tonearm_core::transition::Voices::of(&playing, video_id);
                let pair =
                    next_song::Pair { out: out.as_ref(), inn: inn.as_ref(), saved, preview, voices: Some(&voices) };
                next_song::plan_next_at(m, &pair, duration, position)
            });
        }
        // The mix a Party host plays, for guests listening along to play too.
        crate::party::note_host_mix(target.as_ref().map(|(_, id)| id.as_str()), planned.as_ref(), duration);
        // For the shine on the seek bar: what is left of the mix this song
        // came in on, then where the mix out of it will really start. Mixes
        // and Automix crossfades.
        let next_span = planned
            .as_ref()
            .filter(|_| m.is_mix())
            .and_then(|(_, plan)| next_song::mix_span_at(duration, position, plan));
        *self.mix_mark.lock().unwrap() = self.current_song().and_then(|song| {
            let mixing_in = self
                .mix_in
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(id, _)| *id == song.video_id)
                .map(|(_, span)| *span);
            next_song::seek_band(position, mixing_in, next_span).map(|at| (song.video_id, at))
        });
        let opened = target.as_ref().and_then(|(index, video_id)| {
            self.fade
                .lock()
                .unwrap()
                .as_ref()
                .filter(|n| n.generation == generation && n.index == *index && &n.video_id == video_id)
                .map(|n| (n.token, n.armed))
        });
        let next = match opened {
            Some((token, armed)) => next_song::Next::of(true, status.prepared.load(Ordering::SeqCst) == token, armed),
            None => next_song::Next::Closed,
        };
        let tick = next_song::Tick {
            position,
            duration,
            mixing: m,
            follows: target.is_some(),
            plan: planned.as_ref(),
            next,
        };
        match next_song::decide(&tick) {
            next_song::Action::Wait => {}
            next_song::Action::Drop => {
                if self.fade.lock().unwrap().take().is_some_and(|n| n.armed) {
                    self.audio.unfollow();
                }
                // Nothing follows the last song of a preview, which is the
                // one mixed into. The preview goes on while either of its
                // songs plays, so the editor keeps its playhead and stop
                // button through the mix and past it.
                let in_preview = {
                    let preview = self.preview_mix.lock().unwrap();
                    let song = self.current_song();
                    preview
                        .as_ref()
                        .zip(song)
                        .is_some_and(|(p, s)| s.video_id == p.from || s.video_id == p.to)
                };
                // A remote's preview plays on the active device, whose songs
                // this phone's player knows nothing of: the editor ends it.
                let remote = self.connect_remote_view().is_some();
                if !in_preview && !remote && self.preview_mix.lock().unwrap().take().is_some() {
                    self.mix_mode.store(false, Ordering::SeqCst);
                    self.analyze_when_needed();
                }
            }
            next_song::Action::Prepare => {
                // A song lined up to follow gaplessly that isn't next any
                // more (taken out, moved) must not still start.
                if self.fade.lock().unwrap().take().is_some_and(|n| n.armed) {
                    self.audio.unfollow();
                }
                if let Some((index, video_id)) = target {
                    self.prepare_next(generation, index, video_id);
                }
            }
            next_song::Action::Follow => {
                if let (Some((_, video_id)), Some((token, _))) = (target, opened) {
                    self.audio.follow(token, self.gain_for(&video_id));
                    if let Some(next) = self.fade.lock().unwrap().as_mut() {
                        next.armed = true;
                    }
                }
            }
            next_song::Action::Start { plan, show_mix } => {
                if let (Some((index, video_id)), Some((token, _))) = (target, opened) {
                    // Planning took a while: a song skipped to meanwhile wins.
                    let _turn = self.turn.lock().unwrap();
                    let queue = self.queue.lock().unwrap();
                    let still = queue.follows() == Some(index) && queue.items().get(index).is_some_and(|s| s.video_id == video_id);
                    drop(queue);
                    if self.loading.load(Ordering::SeqCst) || !still {
                        return;
                    }
                    self.fade.lock().unwrap().take();
                    self.note_mix(m, &video_id, &plan);
                    *self.mix_in.lock().unwrap() =
                        m.is_mix().then(|| (video_id, next_song::mix_in_span(&plan)));
                    self.mix_into(token, index, plan, show_mix);
                }
            }
        }
    }

    /// Opens the song at `index` in the engine, ready to fade in.
    fn prepare_next(self: &Arc<Self>, generation: u64, index: usize, video_id: String) {
        let token = self.fade_token.fetch_add(1, Ordering::SeqCst) + 1;
        let old = self.fade.lock().unwrap().replace(FadeNext {
            token,
            generation,
            index,
            video_id: video_id.clone(),
            armed: false,
        });
        // A song armed for the old order would start in its place.
        if old.is_some_and(|n| n.armed) {
            self.audio.unfollow();
        }
        if let Some(path) = offline::local_file(&video_id) {
            self.audio.prepare(audio::Input::File(path), token);
            return;
        }
        let worker = self.clone();
        std::thread::spawn(move || {
            let mut video_id = video_id;
            // A music video that wouldn't show opens as its song.
            let queued = worker.queue.lock().unwrap().items().get(index).cloned().filter(|s| s.video_id == video_id);
            if let Some(instead) = queued.and_then(|s| worker.song_instead(&s)) {
                if !worker.fade.lock().unwrap().as_ref().is_some_and(|n| n.token == token) {
                    return;
                }
                if worker.swap_version(Some(index), &video_id, &instead) {
                    if let Some(next) = worker.fade.lock().unwrap().as_mut().filter(|n| n.token == token) {
                        next.video_id = instead.video_id.clone();
                    }
                    worker.changed();
                    video_id = instead.video_id;
                    if let Some(path) = offline::local_file(&video_id) {
                        worker.audio.prepare(audio::Input::File(path), token);
                        return;
                    }
                }
            }
            // A lossless file on a computer at home, when one has it.
            if let Some((url, headers, _)) = tonearm_core::library_share::song(&video_id) {
                if worker.fade.lock().unwrap().as_ref().is_some_and(|n| n.token == token) {
                    worker.audio.prepare(audio::Input::Http { url, headers, cache_as: None }, token);
                }
                return;
            }
            let result = worker.resolver.resolve(&video_id);
            if let Ok(stream) = &result {
                crate::status::note_stream(&video_id, &stream.url);
            }
            let still = worker.fade.lock().unwrap().as_ref().is_some_and(|n| n.token == token);
            match result {
                Ok(stream) if still => worker.audio.prepare(
                    audio::Input::Http {
                        url: stream.url,
                        headers: stream.headers,
                        cache_as: Some(video_id),
                    },
                    token,
                ),
                // Left in place, so it is not tried again every tick.
                Err(message) => eprintln!("tonearm: crossfade: {message}"),
                _ => {}
            }
        });
    }

    /// The engine started the armed next song gaplessly.
    fn followed(self: &Arc<Self>, token: u64) {
        let _turn = self.turn.lock().unwrap();
        let next = self.fade.lock().unwrap().take();
        let Some(next) = next.filter(|n| n.token == token) else { return };
        let generation = self.move_on(next.index);
        self.audio.adopt(generation);
    }

    /// Moves on to the song at `index`, mixing into it with `plan`. For a
    /// mix (`show_mix`, mix mode or a preview) it notes when the mix started
    /// and how long it runs, for Now Playing's mix animation; a plain
    /// crossfade just fades.
    /// Keeps the mix starting into `next_id` as the last one heard, for
    /// Report last mix, and counts it.
    fn note_mix(&self, m: next_song::Mixing, next_id: &str, plan: &tonearm_core::mix::Transition) {
        let Some(from) = self.sounding.lock().unwrap().clone() else { return };
        let settings = if m.is_mix() { self.plans.lock().unwrap().settings(&from, next_id) } else { None };
        let queue = self.queue.lock().unwrap();
        let side = |id: &str| {
            let song = queue.items().iter().find(|s| s.video_id == id);
            tonearm_core::mix_report::Side {
                video_id: id.to_string(),
                title: song.map(|s| s.title.clone()).unwrap_or_default(),
                artist: song.map(|s| s.artist.clone()).unwrap_or_default(),
            }
        };
        let (a, b) = (side(&from), side(next_id));
        drop(queue);
        tonearm_core::mix_report::started(a, b, settings, plan);
    }

    fn mix_into(&self, token: u64, index: usize, plan: tonearm_core::mix::Transition, show_mix: bool) {
        let ids = {
            let queue = self.queue.lock().unwrap();
            let id = |song: Option<&crate::Song>| song.map(|s| s.video_id.clone()).unwrap_or_default();
            [id(queue.current()), id(queue.items().get(index))]
        };
        let found = tonearm_core::library::summaries(&ids);
        let songs = (found.get(&ids[0]).copied(), found.get(&ids[1]).copied());
        let generation = self.move_on(index);
        let length_ms = (plan.length * 1000.0).max(0.0) as u64;
        *self.mixing.lock().unwrap() =
            (show_mix || self.mixing().is_mix()).then(|| crate::MixShown {
                generation,
                started: std::time::Instant::now(),
                length_ms,
                animate: show_mix,
                songs,
            });
        self.audio.crossfade(token, generation, plan);
    }

    /// Moves the queue on to `index`, which the engine is starting, under a
    /// new generation.
    fn move_on(&self, index: usize) -> u64 {
        let status = &self.audio.status;
        log(&format!(
            "song change: mixed or followed on at {:.1} of {:.1} s",
            status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0,
            status.duration_ms.load(Ordering::SeqCst) as f32 / 1000.0
        ));
        self.dj_over(1.0, 1.0);
        {
            let mut queue = self.queue.lock().unwrap();
            queue.go(index);
            *self.sounding.lock().unwrap() = queue.current().map(|s| s.video_id.clone());
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.seek_hold.clear();
        self.changed();
        generation
    }

    /// The crossfade setting changed: the next song's place is planned again.
    pub(crate) fn forget_fade(&self) {
        if self.fade.lock().unwrap().take().is_some_and(|n| n.armed) {
            self.audio.unfollow();
        }
        self.plans.lock().unwrap().forget();
    }

    // ------------------------------------------------------------ listening

    /// Tells Last.fm what is going on, and keeps the listening history, as
    /// the desktop's `track_listening`.
    fn track_listening(self: &Arc<Self>, generation: u64, playing: bool, duration: f32) {
        let video_id = self.current_song().map(|song| song.video_id).unwrap_or_default();
        let position = self.audio.status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let moments = self.listen.lock().unwrap().tick(generation, &video_id, playing, duration, position);
        for moment in moments {
            match moment {
                Moment::Started => {
                    let Some(song) = self.current_song() else { continue };
                    self.remember(&song, 0.25);
                    self.played_here(&song.video_id);
                    let position = self.audio.status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
                    let item = song_item(&song);
                    self.services.send(services::Event::Started(service_track(&song, duration, position)));
                    // A song from a search row or a card, or a music video,
                    // comes without its album: Discord and Last.fm get it
                    // once found (`song_version::album_of`).
                    if song.album.is_empty() {
                        let mut item = item.clone();
                        if song.is_video {
                            item.subtitle = format!("Video • {}", item.subtitle);
                        }
                        let worker = self.clone();
                        let title = song.title.clone();
                        std::thread::spawn(move || {
                            if let Some((album, _)) = tonearm_core::song_version::album_of(&worker.client, &item) {
                                worker.services.send(services::Event::Album { title, album });
                            }
                        });
                    }
                    // Discord has the song at the player's place in it. If
                    // that drifts, `keep_presence_true` corrects it.
                    let long_ago = std::time::Instant::now()
                        .checked_sub(std::time::Duration::from_secs(60))
                        .unwrap_or_else(std::time::Instant::now);
                    *self.presence.lock().unwrap() = (Some(unix_now().saturating_sub(position.round() as u64)), long_ago);
                }
                Moment::Scrobble => self.services.send(services::Event::Scrobble),
                Moment::Counted(play) => {
                    let song = self.current_song();
                    if let Some(song) = &song {
                        if let Some(from) = self.own_playing_from().filter(|_| !self.past_list()) {
                            self.taste.lock().unwrap().played_from(&from.key);
                        }
                        self.remember(song, 0.75);
                        let (play, item) = (play.clone(), song_item(song));
                        std::thread::spawn(move || tonearm_core::listening::counted(&play, &item));
                    }
                    // And in YouTube Music, as a play in its own player
                    // would be.
                    if self.client.signed_in() && !play.video_id.is_empty() {
                        let (title, artist) = song.map(|s| (s.title, s.artist)).unwrap_or_default();
                        std::thread::spawn(move || tonearm_core::outbox::keep_play(play, title, artist));
                    }
                }
                Moment::Heard(play) => {
                    std::thread::spawn(move || tonearm_core::listening::heard(&play));
                }
                Moment::Ended(play) => {
                    let worker = self.clone();
                    std::thread::spawn(move || {
                        tonearm_core::listening::heard(&play);
                        tonearm_core::outbox::play_ended(play);
                        if let Some(last) = tonearm_core::outbox::send_plays(&worker.client).last() {
                            worker.history_top_is(last);
                        }
                    });
                }
                Moment::Paused => {
                    self.services.send(services::Event::Paused);
                    *self.presence.lock().unwrap() = (None, std::time::Instant::now());
                }
                Moment::Resumed => {
                    let position = self.audio.status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
                    self.services.send(services::Event::Resumed { position });
                    *self.presence.lock().unwrap() =
                        (Some(unix_now().saturating_sub(position.round() as u64)), std::time::Instant::now());
                }
            }
        }
        self.keep_presence_true(playing);
    }

    /// Keeps what Discord shows true to what is playing, whatever happened
    /// since it was last told: a seek, a stall, a song begun partway in, or
    /// a pause or end that was missed. Discord is only told when it is wrong,
    /// and no more than once in two seconds, as it limits how often a status
    /// may change.
    fn keep_presence_true(&self, playing: bool) {
        let mut shown = self.presence.lock().unwrap();
        if !playing {
            if shown.0.take().is_some() {
                self.services.send(services::Event::Paused);
                shown.1 = std::time::Instant::now();
            }
            return;
        }
        let position = self.audio.status.position_ms.load(Ordering::SeqCst) as f32 / 1000.0;
        let start = unix_now().saturating_sub(position.round() as u64);
        // Off by more than a second is seen. Two was, and was 2 s ahead.
        let wrong = shown.0.map_or(true, |s| s.abs_diff(start) > 1);
        if wrong && shown.1.elapsed() >= std::time::Duration::from_secs(2) {
            self.services.send(services::Event::Resumed { position });
            *shown = (Some(start), std::time::Instant::now());
        }
    }

    fn remember(&self, song: &crate::Song, weight: f64) {
        let text = {
            let mut taste = self.taste.lock().unwrap();
            taste.record(&song_item(song), weight);
            taste.serialize()
        };
        history::History::save(text);
    }
}
