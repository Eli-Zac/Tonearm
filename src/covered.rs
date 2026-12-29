//! Whether other windows hide all of this one. Windows doesn't say so, and a
//! window under a full screen browser or game went on drawing for no one.

use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgnIndirect, DeleteObject, GetMonitorInfoW, MonitorFromWindow, HRGN, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, NULLREGION, RGN_DIFF,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE,
    GW_HWNDPREV, WS_CAPTION, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TRANSPARENT,
};

/// Whether a window may be see-through, such as a graphics card's overlay,
/// which lies over the whole screen. One of these never counts as covering.
/// Windows' own unseen layers draw straight to the screen, but so do browsers
/// and the many apps made like them, which have a title bar's style.
fn see_through(style: u32, extended: u32) -> bool {
    extended & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0
        || extended & WS_EX_NOREDIRECTIONBITMAP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0
}

/// Whether every part of the window is behind others.
pub fn is(window: &slint::Window) -> bool {
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return false };
    unsafe {
        if GetForegroundWindow() == hwnd {
            return false;
        }
        let Some(frame) = frame_of(hwnd) else { return false };
        let left = Region::of(&frame);
        // Full screen, it also lies under the taskbar, which covers it there.
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() {
            let taskbar = Region::of(&monitor.rcMonitor);
            taskbar.take(&monitor.rcWork);
            left.take_region(&taskbar);
        }
        let mut above = GetWindow(hwnd, GW_HWNDPREV);
        while let Ok(next) = above {
            if hides(next) {
                if let Some(frame) = frame_of(next) {
                    if left.take(&frame) {
                        return true;
                    }
                }
            }
            above = GetWindow(next, GW_HWNDPREV);
        }
    }
    false
}

/// Whether what is behind this window can't be seen through it.
unsafe fn hides(hwnd: HWND) -> bool {
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return false;
    }
    if see_through(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) {
        return false;
    }
    // Put away by Windows: on another desktop, or a suspended app's.
    attribute::<u32>(hwnd, DWMWA_CLOAKED) == Some(0)
}

/// The window as seen, without the invisible edge it is resized by.
unsafe fn frame_of(hwnd: HWND) -> Option<RECT> {
    attribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS)
}

unsafe fn attribute<T: Default>(hwnd: HWND, which: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    DwmGetWindowAttribute(hwnd, which, (&raw mut value).cast::<c_void>(), size_of::<T>() as u32).ok()?;
    Some(value)
}

/// A part of the screen.
struct Region(HRGN);

impl Region {
    fn of(rect: &RECT) -> Self {
        Region(unsafe { CreateRectRgnIndirect(rect) })
    }

    /// Takes `rect` out. Whether nothing is left.
    fn take(&self, rect: &RECT) -> bool {
        self.take_region(&Region::of(rect))
    }

    fn take_region(&self, other: &Region) -> bool {
        unsafe { CombineRgn(self.0, self.0, other.0, RGN_DIFF) == NULLREGION }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Styles as Windows gave them for each.
    #[test]
    fn an_app_covers_and_an_overlay_does_not() {
        assert!(!see_through(0x15c7_0000, 0x0020_0100), "a chat app's window");
        assert!(!see_through(0x36cf_0000, 0x0020_0100), "a browser's window");
        assert!(see_through(0x9400_0000, 0x0020_0000), "the emoji panel's layer over the screen");
        assert!(see_through(0x9400_0000, 0x0808_00a0), "an overlay clicks go through");
    }

    #[test]
    fn windows_side_by_side_cover_together() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let left = Region::of(&rect(0, 0, 100, 100));
        assert!(!left.take(&rect(0, 0, 60, 100)));
        assert!(!left.take(&rect(70, 0, 100, 100)));
        assert!(left.take(&rect(50, -10, 80, 200)));
    }
}
