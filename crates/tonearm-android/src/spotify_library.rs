//! Your Spotify playlists and Liked Songs. The core reads them with the
//! sign in Settings keeps, and nothing here changes them. Each song is
//! matched to its YouTube Music song to play, as on the desktop: four at a
//! time while the playlist is open or playing, and what plays from it fills
//! in as the matches come.

use crate::{pages, song, Item, Page, Tonearm, TonearmError};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tonearm_core::innertube::{self, model};
use tonearm_core::offline;
use tonearm_core::queue::{shuffled, Queue};
use tonearm_core::spotify::{self, Track};

const WORKERS: u32 = 4;

#[derive(Default)]
pub(crate) struct Spotify {
    /// The playlists opened since the app started, by browse id.
    jobs: HashMap<String, Job>,
    /// The one last looked at.
    open: String,
    playing: Option<Playing>,
}

type Job = Arc<Mutex<Matching>>;

/// A playlist's songs as they are matched.
struct Matching {
    tracks: Vec<Track>,
    /// By track: its YouTube Music song, None where there is none, or
    /// nothing yet.
    answers: Vec<Option<Option<model::Item>>>,
    /// Being looked for now, or tried and the search failed.
    taken: Vec<bool>,
    failed: Vec<bool>,
    /// Matching goes on from here, then wraps: the song last tapped, so
    /// what comes after it is ready first.
    focus: usize,
    workers: u32,
}

impl Matching {
    fn new(tracks: Vec<Track>) -> Self {
        let count = tracks.len();
        Matching {
            answers: tracks.iter().map(spotify::known).collect(),
            tracks,
            taken: vec![false; count],
            failed: vec![false; count],
            focus: 0,
            workers: 0,
        }
    }

    /// A downloaded playlist's songs, read from the phone: all found.
    fn here(songs: &[model::Item]) -> Self {
        let track = |song: &model::Item| Track {
            id: song.video_id.clone().unwrap_or_default(),
            title: song.title.clone(),
            artists: song.artists.iter().map(|(name, _)| name.clone()).collect(),
            album: song.album.as_ref().map(|(name, _)| name.clone()).unwrap_or_default(),
            thumb: song.thumb.clone(),
            duration_ms: (song.duration_secs() * 1000.0) as u64,
            explicit: song.explicit,
            ..Track::default()
        };
        Matching { answers: songs.iter().map(|song| Some(Some(song.clone()))).collect(), ..Matching::new(songs.iter().map(track).collect()) }
    }

    /// The next song to look for.
    fn claim(&mut self) -> Option<(usize, Track)> {
        let count = self.tracks.len();
        let index = (0..count)
            .map(|n| (self.focus + n) % count)
            .find(|&i| self.answers[i].is_none() && !self.taken[i])?;
        self.taken[index] = true;
        Some((index, self.tracks[index].clone()))
    }

    /// Takes in what a search for the song said.
    fn answer(&mut self, index: usize, found: Option<model::Item>) {
        // Not remembered means the search failed, not that it's missing.
        if found.is_none() && spotify::known(&self.tracks[index]).is_none() {
            self.failed[index] = true;
        } else {
            self.answers[index] = Some(found);
            self.failed[index] = false;
        }
    }

    /// Songs not looked for yet.
    fn left(&self) -> usize {
        (0..self.tracks.len()).filter(|&i| self.answers[i].is_none() && !self.failed[i]).count()
    }

    /// The row for a song: Spotify's names, playable once it is matched.
    fn row(&self, index: usize) -> model::Item {
        let found = self.answers[index].as_ref().and_then(Option::as_ref);
        spotify::song_item(&self.tracks[index], found)
    }

    fn matched(&self, index: usize) -> bool {
        matches!(self.answers[index], Some(Some(_)))
    }
}

/// The queue playing from a playlist that may still be matching.
struct Playing {
    job: Job,
    /// The songs already put in the queue, by track, with their video ids.
    placed: HashMap<usize, String>,
    /// Started with the shuffle button: later songs go in anywhere ahead.
    shuffled: bool,
}

/// How a playlist's matching stands.
#[derive(uniffi::Record)]
pub struct SpotifyMatches {
    /// Every row in the playlist's order, with a video id once matched.
    pub items: Vec<Item>,
    /// How many songs have been looked for.
    pub done: u32,
    pub left: u32,
    /// Looked for and not on YouTube Music.
    pub missing: u32,
}

/// The core words its errors for the desktop, where the sign in is a cookie
/// copied by hand.
fn said(message: String) -> TonearmError {
    if message.contains("sp_dc") {
        "Spotify signed Tonearm out. Connect it again in Settings.".to_string().into()
    } else {
        message.into()
    }
}

fn failure(message: &str) -> TonearmError {
    message.to_string().into()
}

/// A number from 0 to below `n`, different from call to call.
fn random_below(n: usize) -> usize {
    shuffled((0..n).collect::<Vec<_>>()).first().copied().unwrap_or(0)
}

impl Tonearm {
    pub(crate) fn spotify_cookie(&self) -> String {
        self.service_settings.lock().unwrap().spotify_cookie.clone()
    }

    /// A Spotify playlist's page, or Liked Songs', for `browse`. A downloaded
    /// one that can't be had, as with no connection, opens from what is here.
    pub(crate) fn spotify_page(&self, id: &str) -> Result<Page, TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        let (page, tracks) = match spotify::page(&http, &self.spotify_cookie(), id) {
            Ok(came) => came,
            Err(error) => {
                let page = offline::lists::here(id).ok_or_else(|| said(error))?;
                let here = Matching::here(&page.shelves[0].items);
                self.spotify.lock().unwrap().jobs.insert(id.to_string(), Arc::new(Mutex::new(here)));
                return Ok(pages::page(&page));
            }
        };
        let mut state = self.spotify.lock().unwrap();
        let same = state.jobs.get(id).is_some_and(|job| {
            let job = job.lock().unwrap();
            job.tracks.iter().map(|t| &t.id).eq(tracks.iter().map(|t| &t.id))
        });
        if !same && !tracks.is_empty() {
            state.jobs.insert(id.to_string(), Arc::new(Mutex::new(Matching::new(tracks))));
        }
        Ok(pages::page(&page))
    }

    /// Forgets what was read, when the account signed in changes.
    pub(crate) fn forget_spotify(&self) {
        *self.spotify.lock().unwrap() = Spotify::default();
        spotify::account_changed();
    }

    /// Something else is playing now: nothing more goes in the queue.
    pub(crate) fn stop_spotify_filling(&self) {
        self.spotify.lock().unwrap().playing = None;
    }

    /// Whether songs are still on their way into the queue, so the radio
    /// that follows a queue's end waits for them.
    pub(crate) fn spotify_filling(&self) -> bool {
        let state = self.spotify.lock().unwrap();
        state.playing.as_ref().is_some_and(|p| p.job.lock().unwrap().left() > 0)
    }

    /// How many of a Spotify playlist's songs are still to be looked for.
    pub(crate) fn spotify_left(&self, id: &str) -> usize {
        let state = self.spotify.lock().unwrap();
        state.jobs.get(id).map_or(0, |job| job.lock().unwrap().left())
    }

    /// Whether a Party's host waits for their turn to hear the song `id`, with
    /// the rest of its list behind the queue.
    fn spotify_waits(&self, id: &str) -> bool {
        if !crate::party::host_mode().host_waits() {
            return false;
        }
        let queue = self.queue.lock().unwrap();
        !queue.dj() && queue.queued_items().iter().any(|s| s.video_id == id)
    }

    /// Matching is only worth its data for the playlist looked at or played.
    fn spotify_wanted(&self, job: &Job) -> bool {
        let state = self.spotify.lock().unwrap();
        state.playing.as_ref().is_some_and(|p| Arc::ptr_eq(&p.job, job))
            || state.jobs.get(&state.open).is_some_and(|open| Arc::ptr_eq(open, job))
    }

    /// Starts matching a playlist, unless it is under way.
    fn spotify_run(self: &Arc<Self>, job: &Job) {
        {
            let mut matching = job.lock().unwrap();
            if matching.workers > 0 || matching.left() == 0 {
                return;
            }
            matching.workers = WORKERS;
        }
        for _ in 0..WORKERS {
            let (me, job) = (self.clone(), job.clone());
            std::thread::spawn(move || {
                while me.spotify_wanted(&job) {
                    let Some((index, track)) = job.lock().unwrap().claim() else { break };
                    let found = spotify::find(&me.client, &track);
                    job.lock().unwrap().answer(index, found);
                    me.spotify_fill();
                }
                let mut matching = job.lock().unwrap();
                matching.workers -= 1;
                if matching.workers == 0 {
                    spotify::save_matches();
                }
            });
        }
    }

    /// Puts songs matched since into the queue playing from their playlist:
    /// each before the first later song already there, else at the end.
    fn spotify_fill(&self) {
        let mut state = self.spotify.lock().unwrap();
        let Some(playing) = state.playing.as_mut() else { return };
        let matching = playing.job.lock().unwrap();
        let new: Vec<usize> = (0..matching.tracks.len())
            .filter(|&i| matching.matched(i) && !playing.placed.contains_key(&i))
            .collect();
        if new.is_empty() {
            return;
        }
        {
            let mut queue = self.queue.lock().unwrap();
            for index in new {
                let Some(found) = song(&matching.row(index)) else { continue };
                let id = found.video_id.clone();
                if !queue.items().iter().any(|s| s.video_id == id) {
                    let at = if playing.shuffled || queue.shuffle() {
                        // Never among the songs the user queued.
                        let first = queue.queued_end();
                        first + random_below(queue.items().len() - first + 1)
                    } else {
                        place(&queue, &playing.placed, index)
                    };
                    queue.insert(at, found);
                }
                playing.placed.insert(index, id);
            }
        }
        self.changed();
    }
}

fn place(queue: &Queue<crate::Song>, placed: &HashMap<usize, String>, index: usize) -> usize {
    let later: HashSet<&String> = placed.iter().filter(|(&i, _)| i > index).map(|(_, id)| id).collect();
    let at = queue
        .items()
        .iter()
        .position(|s| later.contains(&s.video_id))
        .unwrap_or(queue.items().len());
    // Never among the songs the user queued. One from before the song
    // playing still goes behind it.
    if at > queue.index() { at.max(queue.queued_end()) } else { at }
}

#[uniffi::export]
impl Tonearm {
    /// Liked Songs, then your Spotify playlists, in your library's order.
    /// Each opens with `browse`.
    pub fn spotify_library(&self) -> Result<Vec<Item>, TonearmError> {
        let http = innertube::agent(Duration::from_secs(20));
        let shelf = spotify::library_shelf(&http, &self.spotify_cookie()).map_err(said)?;
        Ok(shelf.items.iter().map(pages::item).collect())
    }

    /// For the open Spotify page, polled: keeps its matching going, and
    /// gives its rows when more than `seen` songs have been looked for.
    pub fn spotify_matches(self: Arc<Self>, id: String, seen: u32) -> Option<SpotifyMatches> {
        let (job, opened) = {
            let mut state = self.spotify.lock().unwrap();
            let job = state.jobs.get(&id)?.clone();
            let opened = state.open != id;
            state.open = id;
            (job, opened)
        };
        // Coming to the page again tries the failed searches again.
        if opened || seen == u32::MAX {
            let mut matching = job.lock().unwrap();
            if matching.workers == 0 {
                matching.taken.fill(false);
                matching.failed.fill(false);
            }
        }
        self.spotify_run(&job);
        let matching = job.lock().unwrap();
        let count = matching.tracks.len();
        let done = (count - matching.left()) as u32;
        if done == seen {
            return None;
        }
        Some(SpotifyMatches {
            items: (0..count).map(|i| pages::item(&matching.row(i))).collect(),
            done,
            left: matching.left() as u32,
            missing: matching.answers.iter().filter(|a| matches!(a, Some(None))).count() as u32,
        })
    }

    /// Plays a Spotify playlist: from the song at `index`, or with none
    /// from its start, or shuffled. Songs not matched yet join the queue
    /// as they are found.
    pub fn spotify_play(self: Arc<Self>, id: String, index: Option<u32>, shuffle: bool) -> Result<(), TonearmError> {
        let job = self.spotify.lock().unwrap().jobs.get(&id).cloned();
        let job = job.ok_or_else(|| failure("Nothing to play here"))?;
        let count = job.lock().unwrap().tracks.len();
        let start = match index {
            Some(index) => (index as usize).min(count.saturating_sub(1)),
            None if shuffle => {
                let matching = job.lock().unwrap();
                let ready: Vec<usize> = (0..count).filter(|&i| matching.matched(i)).collect();
                match ready.len() {
                    0 => random_below(count),
                    n => ready[random_below(n)],
                }
            }
            None => 0,
        };
        job.lock().unwrap().focus = start;
        // The song to start on is looked for here, ahead of the rest. A
        // play button moves on past songs that are missing.
        let tries = if index.is_some() { 1 } else { count.min(10) };
        let mut first = None;
        for at in (0..tries).map(|n| (start + n) % count) {
            let (known, track) = {
                let matching = job.lock().unwrap();
                (matching.answers[at].clone(), matching.tracks[at].clone())
            };
            let found = match known {
                Some(found) => found,
                None => {
                    let found = spotify::find(&self.client, &track);
                    let mut matching = job.lock().unwrap();
                    matching.answer(at, found.clone());
                    if matching.failed[at] {
                        return Err(failure("Couldn't search YouTube Music. Check your connection."));
                    }
                    found
                }
            };
            if found.is_some() {
                first = Some(at);
                break;
            }
        }
        let first = first.ok_or_else(|| {
            failure(if index.is_some() {
                "That song isn't on YouTube Music"
            } else {
                "Nothing here was found on YouTube Music yet"
            })
        })?;
        let (songs, at, mut placed) = {
            let matching = job.lock().unwrap();
            let mut ready: Vec<(usize, crate::Song)> = (0..count)
                .filter(|&i| matching.matched(i))
                .filter_map(|i| song(&matching.row(i)).map(|s| (i, s)))
                .collect();
            if shuffle {
                ready = shuffled(ready);
                if let Some(at) = ready.iter().position(|(i, _)| *i == first) {
                    ready.swap(0, at);
                }
            }
            let at = ready.iter().position(|(i, _)| *i == first).unwrap_or(0);
            let placed: HashMap<usize, String> = ready.iter().map(|(i, s)| (*i, s.video_id.clone())).collect();
            (ready.into_iter().map(|(_, s)| s).collect::<Vec<_>>(), at, placed)
        };
        let chosen = songs.get(at).map(|s| s.video_id.clone()).unwrap_or_default();
        // Mix mode is kept under the page's own id ("spotify:..."), as a
        // YouTube Music playlist's is under its id.
        let mixed = tonearm_core::dj::mixed_playlists().contains(&id);
        if index.is_some() && self.party_guest_tap(&songs, at) {
            return Ok(());
        }
        self.start_list(songs, at as u32, Some(id.clone()), false, mixed)?;
        if crate::party::guest() {
            let left = self.spotify_left(&id);
            if left > 0 {
                crate::party::note(tonearm_core::party_list::still_matching(left));
            }
            return Ok(());
        }
        // A remote's pick went to the other device.
        let own = self.remote_view().is_none();
        let plays = own && self.current_song().is_some_and(|s| s.video_id == chosen);
        let waits = own && !plays && self.spotify_waits(&chosen);
        if waits && !shuffle && !self.queue.lock().unwrap().shuffle() {
            // The list carries on from the song picked: those before it,
            // found later, stay out as the ones found already do.
            for before in 0..first {
                placed.entry(before).or_default();
            }
        }
        if plays || waits {
            self.spotify.lock().unwrap().playing = Some(Playing { job: job.clone(), placed, shuffled: shuffle });
            self.spotify_run(&job);
            self.spotify_fill();
        }
        Ok(())
    }
}
