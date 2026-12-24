//! Whether a game, or another app, has a whole screen, and whether anyone is
//! at the computer: work that takes the graphics card waits for both.

use std::time::Duration;

#[cfg(windows)]
pub(crate) use on_windows::{stay_awake, unused_for, Watch};
#[cfg(not(windows))]
pub(crate) use elsewhere::{stay_awake, unused_for, Watch};

#[cfg(windows)]
mod on_windows {
    use super::Duration;
    use std::cell::Cell;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow};

    /// Remembers the window seen full screen, so a game switched away from still
    /// counts.
    #[derive(Default)]
    pub(crate) struct Watch {
        seen: Cell<isize>,
    }

    impl Watch {
        pub(crate) fn taken(&self) -> bool {
            // SAFETY: plain queries, each fine with a window that has gone.
            unsafe {
                let front = GetForegroundWindow();
                let mut process = 0;
                GetWindowThreadProcessId(front, Some(&mut process));
                let state = SHQueryUserNotificationState().unwrap_or_default();
                if (state == QUNS_BUSY || state == QUNS_RUNNING_D3D_FULL_SCREEN) && process != std::process::id() {
                    self.seen.set(front.0 as isize);
                    return true;
                }
                let window = HWND(self.seen.get() as _);
                let still = IsWindow(window).as_bool() && (IsIconic(window).as_bool() || fills_screen(window));
                if !still {
                    self.seen.set(0);
                }
                still
            }
        }
    }

    /// How long since the mouse or the keyboard was last used.
    pub(crate) fn unused_for() -> Duration {
        let mut last = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: plain queries.
        let ticks = unsafe { GetLastInputInfo(&mut last).as_bool().then(|| GetTickCount().wrapping_sub(last.dwTime)) };
        Duration::from_millis(ticks.unwrap_or(0).into())
    }

    unsafe fn fills_screen(window: HWND) -> bool {
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect).is_err() {
            return false;
        }
        let screen = crate::fullscreen::screen_of(&rect);
        rect.left <= screen.left && rect.top <= screen.top && rect.right >= screen.right && rect.bottom >= screen.bottom
    }

    /// Keeps the computer awake until this thread ends.
    pub(crate) fn stay_awake() {
        // SAFETY: a plain call.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    }
}

/// Without a way to tell, nothing is full screen and someone is always there,
/// so no work starts by itself.
#[cfg(not(windows))]
mod elsewhere {
    use super::Duration;

    #[derive(Default)]
    pub(crate) struct Watch;

    impl Watch {
        pub(crate) fn taken(&self) -> bool {
            false
        }
    }

    pub(crate) fn unused_for() -> Duration {
        Duration::ZERO
    }

    pub(crate) fn stay_awake() {}
}
