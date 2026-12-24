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
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV,
    WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TRANSPARENT,
};

/// Windows that may be see-through, such as a graphics card's overlay, which
/// lies over the whole screen. One of these never counts as covering.
const SEE_THROUGH: u32 = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOREDIRECTIONBITMAP.0;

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
    if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & SEE_THROUGH != 0 {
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

    #[test]
    fn windows_side_by_side_cover_together() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let left = Region::of(&rect(0, 0, 100, 100));
        assert!(!left.take(&rect(0, 0, 60, 100)));
        assert!(!left.take(&rect(70, 0, 100, 100)));
        assert!(left.take(&rect(50, -10, 80, 200)));
    }
}
