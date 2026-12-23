//! Whether a game, or another app, has a whole screen: work that takes the
//! graphics card waits until it's gone.

use std::cell::Cell;
use windows::Win32::Foundation::{HWND, RECT};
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

unsafe fn fills_screen(window: HWND) -> bool {
    let mut rect = RECT::default();
    if GetWindowRect(window, &mut rect).is_err() {
        return false;
    }
    let screen = crate::fullscreen::screen_of(&rect);
    rect.left <= screen.left && rect.top <= screen.top && rect.right >= screen.right && rect.bottom >= screen.bottom
}
