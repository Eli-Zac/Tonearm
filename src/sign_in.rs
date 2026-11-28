//! Google's sign in for YouTube Music, in a window of its own with
//! WebView2, as the phone does it in its web view: once the page holds a
//! signed-in cookie for music.youtube.com, the app signs in with every
//! cookie it has, HttpOnly ones too, and the window closes.
//!
//! The web view keeps its files in a folder of Tonearm's own, apart from
//! the computer's browsers, and clears them after, so the session is held
//! by Tonearm alone. That is what lets the core rotate it as a browser
//! would without signing anything else out.

use super::*;
use wry::{WebContext, WebView, WebViewBuilder};

/// Google's sign in, going on to YouTube Music once signed in.
const YOUTUBE_SIGN_IN: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F";
const YOUTUBE_MUSIC: &str = "https://music.youtube.com";

/// How often the page is looked at.
const TICK: Duration = Duration::from_millis(500);

struct Open {
    window: SignInWindow,
    /// Made once the window has a handle, which it gets a moment after it
    /// is shown.
    web: RefCell<Option<Rc<WebView>>>,
    /// Held for as long as the web view lives.
    context: RefCell<WebContext>,
    timer: Timer,
    /// Ticks so far, to give up on a window that never gets a handle.
    ticks: Cell<u32>,
    /// Ticks the page has sat somewhere it should move on from.
    stuck: Cell<u32>,
    /// A tick is running. WebView2 waits for its answers by handling
    /// window messages, which may start another tick inside it.
    busy: Cell<bool>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Open>>> = const { RefCell::new(None) };
}

/// Goes up each time the window opens, so clearing the folder of an
/// earlier one leaves a new one alone.
static OPENED: AtomicUsize = AtomicUsize::new(0);

/// The web view's own folder, under the data folder, so a test copy with
/// a `TONEARM_PROFILE` of its own has its own.
fn data_folder() -> Option<std::path::PathBuf> {
    Some(store::data_dir()?.join("sign-in-webview"))
}

/// Opens the sign in window, or brings it forward when it is open.
pub fn open(app: &Rc<App>) {
    if let Some(open) = OPEN.with(|slot| slot.borrow().clone()) {
        let _ = open.window.show();
        return;
    }
    match start(app) {
        Ok(open) => OPEN.with(|slot| *slot.borrow_mut() = Some(open)),
        Err(message) => fail(app, message),
    }
}

/// Gives up on the window, and offers the cookie box instead.
fn fail(app: &Rc<App>, message: String) {
    eprintln!("sign in window: {message}");
    close(false);
    app.ui.set_settings_note(
        format!("Could not open the sign in window: {message}. Paste a cookie instead.").into(),
    );
    app.ui.set_cookie_paste_open(true);
}

fn start(app: &Rc<App>) -> Result<Rc<Open>, String> {
    let folder = data_folder().ok_or("no data folder")?;
    OPENED.fetch_add(1, Ordering::SeqCst);
    // A fresh sign in each time, not the last one's.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let window = SignInWindow::new().map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    let open = Rc::new(Open {
        window,
        web: RefCell::new(None),
        context: RefCell::new(WebContext::new(Some(folder))),
        timer: Timer::default(),
        ticks: Cell::new(0),
        stuck: Cell::new(0),
        busy: Cell::new(false),
    });
    open.window.window().on_close_requested(|| {
        // Closed before signing in: nothing to keep.
        close(false);
        slint::CloseRequestResponse::HideWindow
    });
    // Watched as it goes, since sign ins finish through scripts as much as
    // through page loads.
    let weak = Rc::downgrade(app);
    open.timer.start(TimerMode::Repeated, TICK, move || {
        if let Some(app) = weak.upgrade() {
            tick(&app);
        }
    });
    Ok(open)
}

/// Puts the web view in the window, once the window has a handle.
fn make_web(open: &Open) -> Result<Option<Rc<WebView>>, String> {
    let handle = open.window.window().window_handle();
    if raw_window_handle::HasWindowHandle::window_handle(&handle).is_err() {
        return Ok(None);
    }
    let mut context = open.context.borrow_mut();
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(YOUTUBE_SIGN_IN)
        .with_background_color((8, 8, 10, 255))
        .build(&handle)
        .map_err(|e| e.to_string())?;
    Ok(Some(Rc::new(web)))
}

/// The page's cookies for `url` as one `Cookie:` header, each name once.
fn cookie_header(web: &WebView, url: &str) -> String {
    let mut seen = HashSet::new();
    web.cookies_for_url(url)
        .unwrap_or_default()
        .iter()
        .filter(|c| seen.insert(c.name().to_string()))
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>()
        .join("; ")
}

fn tick(app: &Rc<App>) {
    let Some(open) = OPEN.with(|slot| slot.borrow().clone()) else {
        return;
    };
    if open.busy.replace(true) {
        return;
    }
    look(app, &open);
    open.busy.set(false);
}

fn look(app: &Rc<App>, open: &Open) {
    open.ticks.set(open.ticks.get() + 1);
    let web = open.web.borrow().clone();
    let web = match web {
        Some(web) => web,
        None => {
            let made = make_web(open);
            match made {
                Ok(Some(web)) => {
                    *open.web.borrow_mut() = Some(web);
                }
                // No handle yet. Ten seconds is long enough to wait for one.
                Ok(None) if open.ticks.get() < 20 => {}
                Ok(None) => fail(app, "the window has no handle".into()),
                Err(message) => fail(app, message),
            }
            return;
        }
    };
    let url = web.url().unwrap_or_default();
    if url.starts_with(YOUTUBE_MUSIC) {
        open.stuck.set(0);
        // Signed in only once on music.youtube.com itself: Google's pages
        // set SAPISID a step before YouTube Music has its own.
        let cookie = cookie_header(&web, YOUTUBE_MUSIC);
        if let Some(cookie) = innertube::normalize_cookie(&cookie) {
            close(true);
            app.sign_in_with(&cookie, true);
        }
        return;
    }
    // Google can stop on one of its own pages after signing in, such as
    // the account's security tips: once it has, go on to YouTube Music.
    let host = url.split("://").nth(1).and_then(|rest| rest.split(['/', '?']).next()).unwrap_or("");
    if host.is_empty() || host == "accounts.google.com" {
        open.stuck.set(0);
        return;
    }
    let google = cookie_header(&web, "https://www.google.com");
    if !google.split(';').any(|c| c.trim().starts_with("SAPISID=")) {
        open.stuck.set(0);
        return;
    }
    // Two seconds, so a redirect already on its way isn't cut short.
    open.stuck.set(open.stuck.get() + 1);
    if open.stuck.get() >= 4 {
        open.stuck.set(0);
        let _ = web.load_url(YOUTUBE_MUSIC);
    }
}

/// Closes the window. The web view's copy of the session is cleared, so
/// the app holds the only one.
fn close(signed_in: bool) {
    let Some(open) = OPEN.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    open.timer.stop();
    if let Some(web) = open.web.borrow().as_ref() {
        let _ = web.clear_all_browsing_data();
    }
    let _ = open.window.hide();
    if !signed_in {
        eprintln!("sign in window: closed before signing in");
    }
    // The web view goes once this event is over, not inside it, and its
    // folder once WebView2 has let go of it.
    slint::Timer::single_shot(Duration::from_millis(500), move || {
        drop(open);
        if let Some(folder) = data_folder() {
            let opened = OPENED.load(Ordering::SeqCst);
            std::thread::spawn(move || {
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_secs(2));
                    // Opened again meanwhile: the folder is in use.
                    if OPENED.load(Ordering::SeqCst) != opened {
                        return;
                    }
                    if std::fs::remove_dir_all(&folder).is_ok() || !folder.exists() {
                        return;
                    }
                }
            });
        }
    });
}
