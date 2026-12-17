# Onboarding

Tonearm needs a Tonearm account. A device that isn't signed in to one shows
the setup screen and nothing else, so it can't be closed and forgotten: being
signed out *is* the setup screen. The same steps run on the Windows build and
the Android build, from one list in the core.

## The steps

| # | Page | Needed | Uses |
|---|------|--------|------|
| 1 | Welcome | shown first, once per sign-in | — |
| 2 | Tonearm account: emailed code, or scan the QR from a signed-in device | **required** | `account::request_code`, `sign_in`, `pair_start`, `pair_claim` |
| 3 | YouTube Music sign-in | **required** | the existing sign-in window (WebView2 on Windows, the web view on Android) |
| 4 | Spotify | optional: Connect or Skip | the existing Spotify sign-in |
| 5 | Your setup: mix style (Basic or Automix), crossfade length, music videos, sound quality | defaults picked; Continue keeps them | `settings` |
| 6 | Done | — | — |

Back is always there; nothing is lost going back and forth.

## When it shows

- **No Tonearm account** (first start, or signed out): the whole screen, from
  Welcome. The app behind it isn't built until it's done.
- **Signed in, YouTube Music not**: the screen again, on step 3. YouTube
  refusing a saved sign-in (the 401s seen on 2026-12-17) counts as not signed
  in, so a sign-in lost by accident brings this page back rather than errors.
- **Signed in to both**: never, apart from steps added later (below).
- A second device signed in to the same account skips step 5: its choices
  come from the account (`settings_sync`).

## What is remembered

`onboarding::done()` keeps which steps were finished, synced as one key
(`onboarding`) so every device of the account agrees. A step added in a later
version isn't in it, so existing users see only that page, once.

Spotify skipped stays skipped; Settings > Spotify still connects it later.

## Where things go

- `crates/tonearm-core/src/onboarding.rs`: the step list, what each needs, and
  `next(state) -> Option<Step>`, the one place deciding what shows. Tested.
- Windows: an `Onboarding` page in `ui/app.slint` that stands in for the whole
  window while a step is due, built from the shared parts (buttons, fields,
  choice rows); `src/onboarding.rs` drives it.
- Android: `OnboardingScreen.kt`, shown by `App.kt` in place of everything
  else while a step is due, from `Theme.kt` shapes and the shared rows.

## Not in it

- Party guests in a browser: they never run the app.
- Offline use after signing in: unchanged. Only the first sign-in needs the
  internet.
