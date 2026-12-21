//! Where the window was left: its place, so its screen too, and whether it
//! was maximised. Put back as the window first appears, unless the screen it
//! was on is gone.

use std::cell::Cell;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, SetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

const NAME: &str = "window-place";

thread_local! {
    static RESTORED: Cell<bool> = const { Cell::new(false) };
}

/// Keeps where the window is now. Full screen, the place it came from.
pub fn save(window: &slint::Window) {
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return };
    let placed = match crate::fullscreen::placement_before() {
        Some(placed) => placed,
        None => {
            let mut placed = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if unsafe { GetWindowPlacement(hwnd, &mut placed) }.is_err() {
                return;
            }
            placed
        }
    };
    // Minimised, it comes back as it was before.
    let maximised = placed.showCmd == SW_SHOWMAXIMIZED.0 as u32 || placed.flags.contains(WPF_RESTORETOMAXIMIZED);
    let r = placed.rcNormalPosition;
    let _ = tonearm_core::store::save(NAME, &format!("{} {} {} {} {}", r.left, r.top, r.right, r.bottom, u8::from(maximised)));
}

/// Puts the window back where it was left, once, as soon as it exists.
pub fn restore(window: &slint::Window) {
    if RESTORED.get() {
        return;
    }
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return };
    RESTORED.set(true);
    let Some(text) = tonearm_core::store::load(NAME) else { return };
    let numbers: Vec<i32> = text.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    let [left, top, right, bottom, maximised] = numbers[..] else { return };
    let rect = RECT { left, top, right, bottom };
    if right - left < 200 || bottom - top < 150 || unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid() {
        return;
    }
    let placed = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: if maximised == 1 { SW_SHOWMAXIMIZED.0 as u32 } else { SW_SHOWNORMAL.0 as u32 },
        rcNormalPosition: rect,
        ..Default::default()
    };
    let _ = unsafe { SetWindowPlacement(hwnd, &placed) };
}
