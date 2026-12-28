//! The setup screen both apps show until a device is ready: signed in to a
//! Tonearm account and to YouTube Music (or going without either), with Spotify
//! offered and the main choices made. `steps` is the one place deciding which pages show; the
//! apps draw them. See docs/onboarding.md.

use crate::store;

/// A page of the setup screen, in the order they show.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Step {
    Welcome,
    Account,
    YouTube,
    /// Optional: Connect or Skip.
    Spotify,
    /// Mix style, crossfade and the like, with defaults kept on Continue.
    Setup,
    Finished,
}

impl Step {
    /// Its name in the store's list of steps done.
    fn key(self) -> &'static str {
        match self {
            Step::Welcome => "welcome",
            Step::Account => "account",
            Step::YouTube => "youtube",
            Step::Spotify => "spotify",
            Step::Setup => "setup",
            Step::Finished => "finished",
        }
    }
}

/// Where a device stands, as the app knows it.
#[derive(Clone, Copy, Default, Debug)]
pub struct State {
    pub account: bool,
    /// Signed in to YouTube Music, and not refused when last asked.
    pub youtube: bool,
    pub spotify: bool,
}

/// The store key, synced with the account so all its devices agree.
pub const KEY: &str = "onboarding";

/// Kept while this device goes without a Tonearm account. Its own, never
/// synced: signing in ends it, so signing out asks again.
const WITHOUT_ACCOUNT: &str = "without-account";
/// The same for YouTube Music.
const WITHOUT_YOUTUBE: &str = "without-youtube";

/// Whether the user chose to go without a Tonearm account here.
pub fn without_account() -> bool {
    store::load(WITHOUT_ACCOUNT).is_some()
}

pub fn set_without_account(on: bool) {
    keep(WITHOUT_ACCOUNT, on);
}

fn keep(key: &str, on: bool) {
    if on {
        store::save_soon(key, "on");
    } else {
        store::clear(key);
    }
}

/// Continue without signing in, on the page `now`: Welcome's and the
/// account's go without an account, YouTube Music's without that.
pub fn go_without(now: Step) {
    match now {
        Step::Welcome | Step::Account => keep(WITHOUT_ACCOUNT, true),
        Step::YouTube => keep(WITHOUT_YOUTUBE, true),
        _ => {}
    }
}

/// Back to the page `step`, which asks for its sign in again.
pub fn ask_again(step: Step) {
    match step {
        Step::Account => keep(WITHOUT_ACCOUNT, false),
        Step::YouTube => keep(WITHOUT_YOUTUBE, false),
        Step::Spotify => {
            let mut done = done();
            done.retain(|d| d != step.key());
            store::save_soon(KEY, &done.join(","));
        }
        _ => {}
    }
}

/// The pages gone past without signing in.
fn passed(state: State) -> Vec<Step> {
    let spotify = !state.spotify && done().iter().any(|d| d == Step::Spotify.key());
    passed_sign_ins().into_iter().chain(spotify.then_some(Step::Spotify)).collect()
}

fn passed_sign_ins() -> Vec<Step> {
    [(Step::Account, WITHOUT_ACCOUNT), (Step::YouTube, WITHOUT_YOUTUBE)]
        .into_iter()
        .filter(|(_, key)| store::load(key).is_some())
        .map(|(step, _)| step)
        .collect()
}

/// The pages to show, in order, or none when the device is ready. Signed
/// out, the whole screen from Welcome; signed in or going without, only
/// what is missing.
pub fn steps(state: State) -> Vec<Step> {
    let passed = passed_sign_ins();
    let state = State {
        account: state.account || passed.contains(&Step::Account),
        youtube: state.youtube || passed.contains(&Step::YouTube),
        ..state
    };
    steps_from(state, &done())
}

/// The page Back goes to from `now`: none on the first and the last.
pub fn before(now: Step, state: State) -> Option<Step> {
    before_in(now, &steps(state), &passed(state))
}

/// Going without a sign in takes its page out of the steps, and Back still
/// leads to it.
fn before_in(now: Step, steps: &[Step], passed: &[Step]) -> Option<Step> {
    if now == Step::Finished || !steps.contains(&now) {
        return None;
    }
    steps.iter().chain(passed).copied().filter(|s| *s < now).max()
}

fn steps_from(state: State, done: &[String]) -> Vec<Step> {
    let finished = |step: Step| done.iter().any(|d| d == step.key());
    let mut steps = Vec::new();
    if !state.account {
        steps.extend([Step::Welcome, Step::Account]);
    }
    if !state.youtube {
        steps.push(Step::YouTube);
    }
    if !state.spotify && !finished(Step::Spotify) {
        steps.push(Step::Spotify);
    }
    if !finished(Step::Setup) {
        steps.push(Step::Setup);
    }
    if !steps.is_empty() {
        steps.push(Step::Finished);
    }
    steps
}

/// Notes a page as done: Spotify skipped or connected, the setup kept.
pub fn finish(step: Step) {
    let mut done = done();
    if !done.iter().any(|d| d == step.key()) {
        done.push(step.key().to_string());
        done.sort();
        store::save_soon(KEY, &done.join(","));
    }
}

fn done() -> Vec<String> {
    store::load(KEY).map(|text| listed(&text)).unwrap_or_default()
}

fn listed(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Takes in the steps another device of the account finished. One finished
/// here stays so, whatever that device got to.
pub(crate) fn take_synced(theirs: &str) {
    store::save_soon(KEY, &merged(done(), theirs));
}

fn merged(mut ours: Vec<String>, theirs: &str) -> String {
    ours.extend(listed(theirs));
    ours.sort();
    ours.dedup();
    ours.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_device_never_takes_a_finished_step_away() {
        assert_eq!(merged(done(&["setup", "spotify"]), "spotify"), "setup,spotify");
        assert_eq!(merged(done(&[]), "spotify,setup"), "setup,spotify");
    }

    fn done(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_new_device_sees_every_page() {
        let steps = steps_from(State::default(), &[]);
        assert_eq!(steps, [Step::Welcome, Step::Account, Step::YouTube, Step::Spotify, Step::Setup, Step::Finished]);
    }

    #[test]
    fn a_lost_youtube_sign_in_brings_back_only_its_page() {
        let state = State { account: true, youtube: false, spotify: true };
        assert_eq!(steps_from(state, &done(&["setup"])), [Step::YouTube, Step::Finished]);
    }

    #[test]
    fn back_leads_to_the_account_page_passed_without_one() {
        let steps = steps_from(State { account: true, ..State::default() }, &[]);
        assert_eq!(steps[0], Step::YouTube);
        assert_eq!(before_in(Step::YouTube, &steps, &[Step::Account]), Some(Step::Account));
        assert_eq!(before_in(Step::YouTube, &steps, &[]), None);
        assert_eq!(before_in(Step::Spotify, &steps, &[Step::Account]), Some(Step::YouTube));
        assert_eq!(before_in(Step::Finished, &steps, &[Step::Account]), None);
    }

    #[test]
    fn without_youtube_music_the_rest_still_shows_and_back_leads_to_it() {
        let steps = steps_from(State { account: true, youtube: true, spotify: false }, &[]);
        assert_eq!(steps, [Step::Spotify, Step::Setup, Step::Finished]);
        assert_eq!(before_in(Step::Spotify, &steps, &[Step::Account, Step::YouTube]), Some(Step::YouTube));
        assert_eq!(before_in(Step::Setup, &steps, &[Step::Account, Step::YouTube]), Some(Step::Spotify));
    }

    #[test]
    fn back_leads_to_spotify_passed_with_not_now() {
        let state = State { account: true, youtube: true, spotify: false };
        store::save(KEY, "").unwrap();
        finish(Step::Spotify);
        assert_eq!(steps(state)[0], Step::Setup);
        assert_eq!(before(Step::Setup, state), Some(Step::Spotify));
        assert_eq!(before(Step::Setup, State { spotify: true, ..state }), None);
        ask_again(Step::Spotify);
        assert_eq!(steps(state)[0], Step::Spotify);
    }

    #[test]
    fn a_ready_device_sees_nothing() {
        let state = State { account: true, youtube: true, spotify: false };
        assert!(steps_from(state, &done(&["setup", "spotify"])).is_empty());
    }

    #[test]
    fn signing_out_shows_the_sign_in_again_but_not_the_choices() {
        let state = State { account: false, youtube: true, spotify: false };
        assert_eq!(steps_from(state, &done(&["setup", "spotify"])), [Step::Welcome, Step::Account, Step::Finished]);
    }
}
