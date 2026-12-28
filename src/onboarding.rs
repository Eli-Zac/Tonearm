//! The setup screen on Windows (docs/onboarding.md). Which steps are due
//! comes from `tonearm_core::onboarding`; this keeps which one is shown and
//! moves between them. Checked once a second, so signing in, here or in the
//! sign-in window, moves it on by itself, and signing out brings it back.

use crate::App;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tonearm_core::account;
use tonearm_core::onboarding::{self, State, Step};

/// Every step, in the order they show.
const ORDER: [Step; 6] = [Step::Welcome, Step::Account, Step::YouTube, Step::Spotify, Step::Setup, Step::Finished];

thread_local! {
    /// The step on screen, None when the app is ready.
    static SHOWN: Cell<Option<Step>> = const { Cell::new(None) };
    /// When a page was last left by its button.
    static LEFT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The page showing, for a button that leaves it. None for the second click
/// of a double click: it would answer the next page, which has its button in
/// the same place.
fn leaving() -> Option<Step> {
    if LEFT.get().is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
        return None;
    }
    LEFT.set(Some(Instant::now()));
    SHOWN.get()
}

fn number(step: Step) -> usize {
    ORDER.iter().position(|s| *s == step).unwrap_or(0)
}

impl App {
    /// Checks the steps now and once a second after.
    pub(crate) fn start_onboarding(self: &Rc<Self>) {
        self.onboarding_refresh();
        let timer = Timer::default();
        let app = Rc::downgrade(self);
        timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
            if let Some(app) = app.upgrade() {
                app.onboarding_refresh();
            }
        });
        // Runs as long as the app does.
        std::mem::forget(timer);
    }

    fn onboarding_state(&self) -> State {
        State {
            account: account::current().is_some(),
            youtube: self.client.signed_in(),
            spotify: !self.settings.borrow().spotify_cookie.is_empty(),
        }
    }

    fn onboarding_steps(&self) -> Vec<Step> {
        let mut steps = onboarding::steps(self.onboarding_state());
        // The last page stays until Start listening, after the rest are done.
        if steps.is_empty() && SHOWN.get() == Some(Step::Finished) {
            steps.push(Step::Finished);
        }
        steps
    }

    /// Shows the step due: the one on screen while it still is, else the
    /// next one after it (a sign in done moves on), else the first.
    pub(crate) fn onboarding_refresh(&self) {
        let steps = self.onboarding_steps();
        let shown = match SHOWN.get() {
            _ if steps.is_empty() => None,
            Some(now) if steps.contains(&now) => Some(now),
            Some(now) => steps.iter().copied().find(|s| number(*s) >= number(now)).or(steps.first().copied()),
            None => steps.first().copied(),
        };
        SHOWN.set(shown);
        let step = shown.map_or(-1, |s| number(s) as i32);
        let was = self.ui.get_onboarding_step();
        if was != step {
            if was < 0 || step < 0 {
                self.ui.set_onboarding_step(step);
            } else {
                // The old page's words fade out before the new ones come in.
                self.ui.set_onboarding_shown(false);
                let ui = self.ui.as_weak();
                Timer::single_shot(Duration::from_millis(140), move || {
                    if let Some(ui) = ui.upgrade() {
                        ui.set_onboarding_step(step);
                        ui.set_onboarding_shown(true);
                    }
                });
            }
        }
        // Ticked in the list down the side: done, or passed on the way here.
        let done: Vec<bool> = ORDER
            .iter()
            .map(|s| !steps.contains(s) || shown.is_some_and(|now| number(*s) < number(now)))
            .collect();
        let old = self.ui.get_onboarding_done();
        if old.row_count() != done.len() || (0..done.len()).any(|i| old.row_data(i) != Some(done[i])) {
            self.ui.set_onboarding_done(ModelRc::new(VecModel::from(done)));
        }
        let can_back = shown.and_then(|now| onboarding::before(now, self.onboarding_state())).is_some();
        if self.ui.get_onboarding_can_back() != can_back {
            self.ui.set_onboarding_can_back(can_back);
        }
        if self.ui.get_onboarding_count() != steps.len() as i32 {
            self.ui.set_onboarding_count(steps.len() as i32);
        }
        let spotify = !self.settings.borrow().spotify_cookie.is_empty();
        if self.ui.get_onboarding_spotify() != spotify {
            self.ui.set_onboarding_spotify(spotify);
        }
    }

    /// Continue, Skip, Get started or Start listening.
    pub(crate) fn onboarding_next(&self) {
        let steps = self.onboarding_steps();
        let Some(now) = leaving() else { return };
        if matches!(now, Step::Spotify | Step::Setup) {
            onboarding::finish(now);
            self.sync_settings_soon();
        }
        let after = steps.iter().position(|s| *s == now).and_then(|i| steps.get(i + 1)).copied();
        SHOWN.set(if now == Step::Finished { None } else { after });
        self.onboarding_refresh();
    }

    /// Continue without the sign in this page asks for: the steps after it
    /// are next.
    pub(crate) fn onboarding_without(&self) {
        let Some(now) = leaving() else { return };
        onboarding::go_without(now);
        self.onboarding_refresh();
    }

    pub(crate) fn onboarding_back(&self) {
        let Some(before) = SHOWN.get().and_then(|now| onboarding::before(now, self.onboarding_state())) else { return };
        onboarding::ask_again(before);
        SHOWN.set(Some(before));
        self.onboarding_refresh();
    }
}
