//! Every mouse press in the window, wherever it lands. A Slint TouchArea
//! only hears the presses that reach it, and a field keeps the focus
//! through a click on a row, so what closes when clicked off (the search
//! in a page) learns of each press from here instead.

use std::cell::RefCell;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN};

const SUBCLASS_ID: usize = 0x7072_6573;

thread_local! {
    static ON_PRESS: RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Calls `on_press` after each mouse press in the window, once Slint has
/// had the press itself. False if the window can't be watched.
pub fn watch(window: &slint::Window, on_press: impl Fn() + 'static) -> bool {
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return false };
    ON_PRESS.with(|slot| *slot.borrow_mut() = Some(std::rc::Rc::new(on_press)));
    unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, 0) }.as_bool()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        // Not from inside the window procedure: after this turn of the
        // event loop, by when the press has reached the UI.
        if let Some(on_press) = ON_PRESS.with(|slot| slot.borrow().clone()) {
            slint::Timer::single_shot(Duration::ZERO, move || on_press());
        }
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}
