//! Turns a video id into an audio stream URL.
//!
//! We ask InnerTube's `player` endpoint ourselves (`innertube::player`), as
//! a few clients that need no proof-of-origin token, and solve the player
//! script's challenges with `innertube::challenge`. Nothing else is
//! installed or run: the computer and the phone resolve the same way.
//! When YouTube changes how stream links work, those two files are where
//! to follow it, and yt-dlp's own changes are the best guide to how.

use std::collections::{HashMap, HashSet};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Stream {
    pub url: String,
    /// Seconds. Zero when unknown.
    pub duration: f32,
    /// Some stream links only work with the exact headers of the client
    /// that asked for them, user agent above all.
    pub headers: Vec<(String, String)>,
}

/// How the apps word a quality: "Quality: High Opus 160 kbps".
pub(crate) fn quality_label(level: &str, format: &str) -> String {
    format!("Quality: {level} {format}")
}

/// What a stream link plays, worded. None for a link that doesn't say.
pub fn quality(url: &str) -> Option<String> {
    let (level, format) = format_of(url)?;
    Some(quality_label(level, format))
}

/// How good a stream link's format is and its name, from YouTube's format
/// number (`itag`) in it.
pub(crate) fn format_of(url: &str) -> Option<(&'static str, &'static str)> {
    let itag: u32 = url.split(['?', '&']).find_map(|p| p.strip_prefix("itag="))?.parse().ok()?;
    Some(match itag {
        774 => ("High", "Opus 256 kbps"),
        141 => ("High", "AAC 256 kbps"),
        251 => ("High", "Opus 160 kbps"),
        140 => ("Normal", "AAC 128 kbps"),
        250 => ("Normal", "Opus 70 kbps"),
        249 => ("Low", "Opus 50 kbps"),
        139 => ("Low", "AAC 48 kbps"),
        599 => ("Low", "AAC 30 kbps"),
        600 => ("Low", "Opus 35 kbps"),
        // A video's own sound (a music video's single-file stream).
        18 => ("Normal", "AAC 96 kbps"),
        _ => return None,
    })
}

/// A stream link's rate in kbps, from its format's name.
pub fn kbps(url: &str) -> Option<u64> {
    format_of(url)?.1.rsplit(' ').nth(1)?.parse().ok()
}

/// The tallest music video picture asked for: plenty for the cover's place,
/// and light on data.
pub const VIDEO_HEIGHT: u32 = 720;

/// The tallest picture over the whole screen: 1080 lines, the tallest
/// YouTube gives as H.264, which both builds play.
pub const FULLSCREEN_HEIGHT: u32 = 1080;

pub trait Resolver: Send + Sync {
    fn resolve(&self, video_id: &str) -> Result<Stream, String>;

    /// A music video's picture, to show in step with its audio: the
    /// picture alone up to [`VIDEO_HEIGHT`] as fragmented MP4 (for
    /// Android), or with `plain` the old single-file MP4 at 360 lines that
    /// Windows' own MP4 reader opens. Blocks.
    fn resolve_video(&self, _video_id: &str, _plain: bool) -> Result<Stream, String> {
        Err("No video here".into())
    }

    /// As `resolve_video`'s picture alone, up to `max_height` lines: taller
    /// for fullscreen. Blocks.
    fn resolve_video_up_to(&self, video_id: &str, _max_height: u32) -> Result<Stream, String> {
        self.resolve_video(video_id, false)
    }

    /// Another link to the very file `stale` is a link to, which YouTube
    /// stopped serving partway: the client that gave `stale` goes last.
    /// Blocks.
    fn resolve_same(&self, _video_id: &str, _stale: &str) -> Result<Stream, String> {
        Err("No other link here".into())
    }

    /// The best audio there is of a song, however long it takes to find.
    /// Blocks.
    fn resolve_better(&self, _video_id: &str) -> Result<Stream, String> {
        Err("Nothing better here".into())
    }

    /// Gets a track ready ahead of time. Blocks, so run it on a worker.
    fn prefetch(&self, _video_id: &str) {}

    /// Resolves as the signed-in user from now on, or signed out with
    /// `None`. The cookie is the raw `Cookie:` header the app signs in with.
    fn set_cookie(&self, _cookie: Option<String>) {}

    /// Drops what is remembered about a track, so the next resolve asks
    /// afresh. For a link that turned out not to play.
    fn forget(&self, _video_id: &str) {}
}

/// Plays one fixed URL for every track. Set `TONEARM_TEST_STREAM` to an
/// M4A or MP4 audio URL to exercise the audio path end to end.
struct Fixed(String);

impl Resolver for Fixed {
    fn resolve(&self, _video_id: &str) -> Result<Stream, String> {
        Ok(Stream {
            url: self.0.clone(),
            duration: 0.0,
            headers: Vec::new(),
        })
    }
}

pub fn default() -> Option<Box<dyn Resolver>> {
    if let Ok(url) = std::env::var("TONEARM_TEST_STREAM") {
        return Some(Box::new(Fixed(url)));
    }
    forget_yt_dlp();
    let cached = std::sync::Arc::new(Cached::new(Box::new(Native::new())));
    *LIVE.lock().unwrap() = std::sync::Arc::downgrade(&cached);
    Some(Box::new(cached))
}

impl<T: Resolver + ?Sized> Resolver for std::sync::Arc<T> {
    fn resolve(&self, video_id: &str) -> Result<Stream, String> {
        (**self).resolve(video_id)
    }
    fn resolve_video(&self, video_id: &str, plain: bool) -> Result<Stream, String> {
        (**self).resolve_video(video_id, plain)
    }
    fn resolve_video_up_to(&self, video_id: &str, max_height: u32) -> Result<Stream, String> {
        (**self).resolve_video_up_to(video_id, max_height)
    }
    fn resolve_same(&self, video_id: &str, stale: &str) -> Result<Stream, String> {
        (**self).resolve_same(video_id, stale)
    }
    fn resolve_better(&self, video_id: &str) -> Result<Stream, String> {
        (**self).resolve_better(video_id)
    }
    fn prefetch(&self, video_id: &str) {
        (**self).prefetch(video_id)
    }
    fn set_cookie(&self, cookie: Option<String>) {
        (**self).set_cookie(cookie)
    }
    fn forget(&self, video_id: &str) {
        (**self).forget(video_id)
    }
}

/// The app's resolver, for a download to get a fresh link from.
static LIVE: Mutex<std::sync::Weak<Cached>> = Mutex::new(std::sync::Weak::new());

/// The song each audio link handed out lately is for, newest last.
static LINKS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn handed_out(url: &str, video_id: &str) {
    let mut links = LINKS.lock().unwrap();
    if links.iter().any(|(u, _)| u == url) {
        return;
    }
    if links.len() >= 64 {
        links.remove(0);
    }
    links.push((url.to_string(), video_id.to_string()));
}

/// A link to a song's audio from the app's resolver, so asked for with the
/// user's sign-in: YouTube refuses some networks signed out. Blocks.
pub(crate) fn audio(video_id: &str) -> Option<Stream> {
    let resolver = LIVE.lock().unwrap().upgrade()?;
    resolver.resolve(video_id).ok()
}

/// A fresh link to the same file as `url`, after YouTube stopped serving
/// `url` partway (see [`Resolver::resolve_same`]). None when no client has
/// that file: the song then has to be opened afresh. Blocks.
pub fn relink(url: &str) -> Option<Stream> {
    let id = LINKS.lock().unwrap().iter().rev().find(|(u, _)| u == url).map(|(_, id)| id.clone())?;
    let resolver = LIVE.lock().unwrap().upgrade()?;
    match resolver.resolve_same(&id, url) {
        Ok(fresh) => Some(fresh).filter(|fresh| fresh.url != url),
        Err(e) => {
            crate::audio::note(&format!("stream for {id}: no other link to the same file: {e}"));
            None
        }
    }
}

/// A link for the song `url` was handed out for, whatever file it is to,
/// once no client has the one `url` was to. Blocks.
pub fn afresh(url: &str) -> Option<Stream> {
    let id = LINKS.lock().unwrap().iter().rev().find(|(u, _)| u == url).map(|(_, id)| id.clone())?;
    let resolver = LIVE.lock().unwrap().upgrade()?;
    resolver.resolve(&id).ok().filter(|fresh| fresh.url != url)
}

/// A link for the song `url` was handed out for to a file at a higher rate
/// than `url`'s, at High alone. Blocks.
pub fn better(url: &str) -> Option<Stream> {
    if crate::settings::quality_now() != crate::settings::QUALITY_HIGH || kbps(url) >= Some(256) {
        return None;
    }
    let id = LINKS.lock().unwrap().iter().rev().find(|(u, _)| u == url).map(|(_, id)| id.clone())?;
    let resolver = LIVE.lock().unwrap().upgrade()?;
    resolver.resolve_better(&id).ok().filter(|better| kbps(&better.url) > kbps(url))
}

/// Held by a test that makes a resolver the app's: there is one app's at a
/// time.
#[cfg(test)]
pub(crate) static ONE_LIVE: Mutex<()> = Mutex::new(());

/// Makes `resolver` the app's, for a test, for as long as what it gives back
/// is kept.
#[cfg(test)]
pub(crate) fn make_live(resolver: Box<dyn Resolver>) -> std::sync::Arc<impl Resolver> {
    let cached = std::sync::Arc::new(Cached::new(resolver));
    *LIVE.lock().unwrap() = std::sync::Arc::downgrade(&cached);
    cached
}

/// Deletes what the yt-dlp fallback of older versions kept in the local
/// data folder: yt-dlp, the Deno it ran with, and any cookie file a crash
/// left behind. Once per start, in the background. Finding nothing is
/// the usual case and costs a few file checks.
fn forget_yt_dlp() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(folder) = crate::store::data_dir() else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("forget-yt-dlp".into())
            .spawn(move || {
                for dir in ["yt-dlp", "deno"] {
                    let _ = std::fs::remove_dir_all(folder.join(dir));
                }
                for file in ["yt-dlp.exe", "yt-dlp", "yt-dlp.part"] {
                    let _ = std::fs::remove_file(folder.join(file));
                }
                let Ok(entries) = std::fs::read_dir(&folder) else {
                    return;
                };
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().starts_with("yt-dlp-cookies-") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            });
    });
}

// ------------------------------------------------------------------ native

/// Asks InnerTube directly.
struct Native {
    /// Replaced after a network failure: a change of network leaves its kept
    /// connections dead.
    http: std::sync::RwLock<ureq::Agent>,
    cookie: Mutex<Option<String>>,
}

impl Native {
    fn new() -> Self {
        Native {
            http: std::sync::RwLock::new(crate::innertube::agent(Duration::from_secs(15))),
            cookie: Mutex::new(None),
        }
    }

    fn attempt(&self, video_id: &str, want: Want) -> Result<Stream, crate::innertube::player::Miss> {
        let cookie = self.cookie.lock().unwrap().clone();
        let http = self.http.read().unwrap().clone();
        match crate::innertube::player::resolve_for(&http, cookie.as_deref(), video_id, want) {
            // Network trouble may be the network having changed under a kept
            // connection: once more on a fresh one. Only then: a client that
            // refused would refuse again, and asking twice doubles the wait.
            Err(crate::innertube::player::Miss::Network(_)) => {
                let fresh = crate::innertube::agent(Duration::from_secs(15));
                *self.http.write().unwrap() = fresh.clone();
                crate::innertube::player::resolve_for(&fresh, cookie.as_deref(), video_id, want)
            }
            result => result,
        }
    }
}

use crate::innertube::player::Want;

impl Resolver for Native {
    fn resolve(&self, video_id: &str) -> Result<Stream, String> {
        match self.attempt(video_id, Want::Audio) {
            Ok(stream) => Ok(stream),
            Err(miss) => Err(miss.in_words().to_string()),
        }
    }

    fn resolve_video(&self, video_id: &str, plain: bool) -> Result<Stream, String> {
        if !plain {
            return self.resolve_video_up_to(video_id, VIDEO_HEIGHT);
        }
        self.attempt(video_id, Want::Plain).map_err(|miss| format!("No video for this track: {miss}"))
    }

    fn resolve_video_up_to(&self, video_id: &str, max_height: u32) -> Result<Stream, String> {
        self.attempt(video_id, Want::Video { max_height }).map_err(|miss| format!("No video for this track: {miss}"))
    }

    fn resolve_same(&self, video_id: &str, stale: &str) -> Result<Stream, String> {
        crate::innertube::player::url_refused(video_id, stale);
        let want = Want::file_of(stale).ok_or("the link doesn't say which file it is")?;
        self.attempt(video_id, want).map_err(|miss| miss.to_string())
    }

    fn resolve_better(&self, video_id: &str) -> Result<Stream, String> {
        self.attempt(video_id, Want::Better).map_err(|miss| miss.to_string())
    }

    fn forget(&self, video_id: &str) {
        crate::innertube::player::link_refused(video_id);
    }

    fn set_cookie(&self, cookie: Option<String>) {
        let cookie = cookie.filter(|c| !c.trim().is_empty());
        let signing_in = cookie.is_some() && self.cookie.lock().unwrap().is_none();
        *self.cookie.lock().unwrap() = cookie;
        // Signed in, the first clients asked need the player's challenges
        // solved. Getting the player ready now saves the first song a few
        // seconds.
        if signing_in {
            let http = self.http.read().unwrap().clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::innertube::challenge::warm(&http) {
                    eprintln!("native resolver: warming the player failed: {e}");
                }
            });
        }
    }
}

// ------------------------------------------------------------------- cache

/// Stream links last for hours. Half an hour keeps us well clear of that.
const FRESH: Duration = Duration::from_secs(30 * 60);

/// Remembers resolved links, so a prefetched next track starts at once.
/// A play that asks for a track still being prefetched waits for that
/// result instead of asking YouTube a second time.
struct Cached {
    inner: Box<dyn Resolver>,
    state: Mutex<CacheState>,
    done: Condvar,
}

#[derive(Default)]
struct CacheState {
    ready: HashMap<String, (Stream, Instant)>,
    pending: HashSet<String>,
    /// A fingerprint of the cookie in use, so we can tell when it changes
    /// without keeping a second copy of it.
    signed_in_as: Option<u64>,
    /// Goes up whenever the cookie changes. A resolve that started under an
    /// older cookie does not go in the cache.
    generation: u64,
}

impl Cached {
    fn new(inner: Box<dyn Resolver>) -> Self {
        Cached {
            inner,
            state: Mutex::default(),
            done: Condvar::new(),
        }
    }

    /// A song's audio, kept apart for each playback quality, so a change of
    /// setting or network takes effect from the next song, and for downloads
    /// after the best there is.
    fn fetch(&self, video_id: &str) -> Result<Stream, String> {
        let best = if crate::settings::best_wanted() { "best" } else { "" };
        let key = format!("audio{}{best}:{video_id}", crate::settings::quality_now());
        self.fetch_as(&key, video_id, |id| self.inner.resolve(id))
    }

    /// As `fetch`, kept under `key` and found by `find`: a video's picture
    /// is kept apart from its audio.
    fn fetch_as(&self, key: &str, video_id: &str, find: impl Fn(&str) -> Result<Stream, String>) -> Result<Stream, String> {
        let mut state = self.state.lock().unwrap();
        loop {
            state.ready.retain(|_, (_, at)| at.elapsed() < FRESH);
            if let Some((stream, _)) = state.ready.get(key) {
                return Ok(stream.clone());
            }
            if !state.pending.contains(key) {
                break;
            }
            state = self.done.wait(state).unwrap();
        }
        state.pending.insert(key.to_string());
        let generation = state.generation;
        drop(state);
        let result = find(video_id);
        let mut state = self.state.lock().unwrap();
        state.pending.remove(key);
        if let Ok(stream) = &result {
            if state.generation == generation {
                state.ready.insert(key.to_string(), (stream.clone(), Instant::now()));
            }
        }
        self.done.notify_all();
        result
    }
}

/// Who a cookie signs in as. Its SAPISID stays the same while the session's
/// other cookies are refreshed, so a refresh keeps the resolved links.
fn fingerprint(cookie: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    crate::innertube::sapisid(cookie).unwrap_or(cookie).hash(&mut hasher);
    hasher.finish()
}

impl Resolver for Cached {
    fn resolve(&self, video_id: &str) -> Result<Stream, String> {
        let stream = self.fetch(video_id)?;
        handed_out(&stream.url, video_id);
        Ok(stream)
    }

    fn resolve_same(&self, video_id: &str, stale: &str) -> Result<Stream, String> {
        self.state.lock().unwrap().ready.retain(|_, (stream, _)| stream.url != stale);
        let stream = self.inner.resolve_same(video_id, stale)?;
        handed_out(&stream.url, video_id);
        Ok(stream)
    }

    fn resolve_better(&self, video_id: &str) -> Result<Stream, String> {
        let stream = self.fetch_as(&format!("audiobetter:{video_id}"), video_id, |id| self.inner.resolve_better(id))?;
        handed_out(&stream.url, video_id);
        Ok(stream)
    }

    fn prefetch(&self, video_id: &str) {
        let _ = self.fetch(video_id);
    }

    fn resolve_video(&self, video_id: &str, plain: bool) -> Result<Stream, String> {
        if !plain {
            return self.resolve_video_up_to(video_id, VIDEO_HEIGHT);
        }
        self.fetch_as(&format!("plain:{video_id}"), video_id, |id| self.inner.resolve_video(id, true))
    }

    fn resolve_video_up_to(&self, video_id: &str, max_height: u32) -> Result<Stream, String> {
        let key = format!("video{max_height}:{video_id}");
        self.fetch_as(&key, video_id, |id| self.inner.resolve_video_up_to(id, max_height))
    }

    fn set_cookie(&self, cookie: Option<String>) {
        let print = cookie.as_deref().map(fingerprint);
        let mut state = self.state.lock().unwrap();
        if state.signed_in_as != print {
            // Links resolved signed out wait for an ad, and links resolved
            // as someone else belong to them. Neither should play now.
            state.signed_in_as = print;
            state.generation += 1;
            state.ready.clear();
        }
        self.inner.set_cookie(cookie);
    }

    fn forget(&self, video_id: &str) {
        let mut state = self.state.lock().unwrap();
        state.ready.retain(|key, _| key.strip_prefix("audio").and_then(|k| k.split_once(':')).map_or(true, |(_, id)| id != video_id));
        state.ready.remove(&format!("video:{video_id}"));
        state.ready.remove(&format!("plain:{video_id}"));
        drop(state);
        self.inner.forget(video_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Slow(Arc<AtomicUsize>);

    impl Resolver for Slow {
        fn resolve(&self, video_id: &str) -> Result<Stream, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            Ok(Stream {
                url: format!("https://example.invalid/{video_id}"),
                duration: 1.0,
                headers: Vec::new(),
            })
        }
    }

    #[test]
    fn prefetch_and_play_share_one_resolve() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = Arc::new(Cached::new(Box::new(Slow(calls.clone()))));
        let early = cache.clone();
        let prefetch = std::thread::spawn(move || early.prefetch("a"));
        std::thread::sleep(Duration::from_millis(50));
        // Asked while the prefetch is still running.
        assert_eq!(cache.resolve("a").unwrap().url, "https://example.invalid/a");
        prefetch.join().unwrap();
        // Asked again later, straight from the cache.
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        cache.resolve("b").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn forgetting_resolves_again() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = Cached::new(Box::new(Slow(calls.clone())));
        cache.resolve("a").unwrap();
        cache.forget("a");
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn signing_in_forgets_links() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = Cached::new(Box::new(Slow(calls.clone())));
        cache.resolve("a").unwrap();
        // The same cookie again changes nothing.
        cache.set_cookie(None);
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        cache.set_cookie(Some("SAPISID=x".into()));
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        cache.set_cookie(Some("SAPISID=x".into()));
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // Refreshed cookies of the same sign in keep the links.
        cache.set_cookie(Some("SAPISID=x; SIDCC=2".into()));
        cache.resolve("a").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
