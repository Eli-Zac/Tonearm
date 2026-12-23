//! Full screen that never takes the window's frame away.
//!
//! Winit's own removes the frame's style, resizes the window, and puts the
//! style back on the way out while the window is still as big as the screen:
//! for a frame, Windows drew its classic title bar right across it. Here the
//! style stays, and while full screen the window answers that its contents
//! cover all of it. Going in or out is then one move, frame and size at once.

use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DEFAULT, DWMWCP_DONOTROUND, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    FillRect, GdiFlush, GetMonitorInfoW, GetStockObject, GetWindowDC, MonitorFromRect,
    ReleaseDC, ScreenToClient, BLACK_BRUSH, HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{DefSubclassProc, ITaskbarList2, SetWindowSubclass, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic, SetWindowLongPtrW, SetWindowPlacement,
    SetWindowPos, GWL_STYLE, HTCLIENT, SC_MAXIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, SWP_FRAMECHANGED, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WINDOWPOS, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_SYSCOMMAND, WM_WINDOWPOSCHANGING, WS_MAXIMIZE,
};

const SUBCLASS_ID: usize = 0x7a11;
/// DWMWA_BORDER_COLOR's own values: no border, and the usual one.
const NO_BORDER: u32 = 0xFFFF_FFFE;
const USUAL_BORDER: u32 = 0xFFFF_FFFF;
/// Minimised windows are put out here.
const PARKED: i32 = -30000;

thread_local! {
    /// Where the window was, while it is full screen, and whether it was
    /// maximised there.
    static BEFORE: Cell<Option<(RECT, WINDOWPLACEMENT)>> = const { Cell::new(None) };
}

/// Where the pointer is over the window, in its logical pixels; None when
/// it is off the window.
pub fn pointer_in(window: &slint::Window) -> Option<slint::LogicalPosition> {
    let hwnd = crate::taskbar::hwnd_of(window)?;
    let mut at = POINT::default();
    unsafe {
        GetCursorPos(&mut at).ok()?;
        ScreenToClient(hwnd, &mut at).as_bool().then_some(())?;
    }
    let size = window.size();
    if at.x < 0 || at.y < 0 || at.x >= size.width as i32 || at.y >= size.height as i32 {
        return None;
    }
    Some(slint::PhysicalPosition::new(at.x, at.y).to_logical(window.scale_factor()))
}

/// Takes the window in or out of full screen, on the screen it is on.
/// While full screen, where the window was before it.
pub fn placement_before() -> Option<WINDOWPLACEMENT> {
    let before = BEFORE.take();
    BEFORE.set(before);
    before.map(|(_, placed)| placed)
}

pub fn set(window: &slint::Window, full: bool) {
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return };
    if full == BEFORE.get().is_some() {
        return;
    }
    unsafe {
        // One plain move, with no sliding from maximised or back.
        attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        if full {
            let mut rect = RECT::default();
            let mut placed = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            // Hooking it again with the same id changes nothing.
            if GetWindowRect(hwnd, &mut rect).is_err()
                || GetWindowPlacement(hwnd, &mut placed).is_err()
                || !SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, 0).as_bool()
            {
                return;
            }
            BEFORE.set(Some((rect, placed)));
            // Windows holds a maximised window to the room beside the taskbar.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            if style & WS_MAXIMIZE.0 as isize != 0 {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_MAXIMIZE.0 as isize));
            }
            look(hwnd, true);
            place(hwnd, &screen_of(&rect));
        } else if let Some((rect, placed)) = BEFORE.take() {
            look(hwnd, false);
            let maximised = placed.showCmd == SW_SHOWMAXIMIZED.0 as u32;
            if maximised {
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_MAXIMIZE.0 as isize);
            }
            place(hwnd, &rect);
            darken(hwnd, &rect);
            // Already maximised, this only tells Windows the size to go back
            // to. Before the move, it went through that size on the way.
            if maximised {
                let _ = SetWindowPlacement(hwnd, &placed);
            }
        }
        attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 0);
        // The taskbar goes behind it.
        if let Ok(taskbar) = CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            if taskbar.HrInit().is_ok() {
                let _ = taskbar.MarkFullscreenWindow(hwnd, full);
            }
        }
    }
}

/// Square corners and no border while full screen.
unsafe fn look(hwnd: HWND, full: bool) {
    let corners = if full { DWMWCP_DONOTROUND } else { DWMWCP_DEFAULT };
    attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, corners.0 as u32);
    attribute(hwnd, DWMWA_BORDER_COLOR, if full { NO_BORDER } else { USUAL_BORDER });
}

unsafe fn place(hwnd: HWND, to: &RECT) {
    let (width, height) = (to.right - to.left, to.bottom - to.top);
    let flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
    let _ = SetWindowPos(hwnd, None, to.left, to.top, width, height, flags);
}

/// The picture moves in under the frame a moment after the window shrinks,
/// and white showed past its edges until then. This is the layer below both.
unsafe fn darken(hwnd: HWND, window: &RECT) {
    let dc = GetWindowDC(hwnd);
    if dc.is_invalid() {
        return;
    }
    let all = RECT { left: 0, top: 0, right: window.right - window.left, bottom: window.bottom - window.top };
    FillRect(dc, &all, HBRUSH(GetStockObject(BLACK_BRUSH).0));
    let _ = GdiFlush();
    ReleaseDC(hwnd, dc);
}

/// Windows 10 doesn't know the corners or the border, and says so: nothing
/// to do there.
unsafe fn attribute(hwnd: HWND, which: DWMWINDOWATTRIBUTE, value: u32) {
    let _ = DwmSetWindowAttribute(hwnd, which, (&raw const value).cast(), size_of::<u32>() as u32);
}

/// The whole of the screen most of `rect` is on.
pub(crate) unsafe fn screen_of(rect: &RECT) -> RECT {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
        info.rcMonitor
    } else {
        *rect
    }
}

/// The window procedure, ahead of winit's.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if BEFORE.get().is_some() {
        match message {
            // The contents take the whole window: no title bar or borders.
            WM_NCCALCSIZE if !IsIconic(hwnd).as_bool() => return LRESULT(0),
            WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
            // Snapping, a screen unplugged, or coming back from minimised:
            // it keeps filling whichever screen it lands on.
            WM_WINDOWPOSCHANGING => {
                let to = &mut *(lparam.0 as *mut WINDOWPOS);
                let stays = to.flags.contains(SWP_NOMOVE) && to.flags.contains(SWP_NOSIZE);
                if !stays && to.x > PARKED && !IsIconic(hwnd).as_bool() {
                    let mut at = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut at);
                    if !to.flags.contains(SWP_NOMOVE) {
                        at = RECT { left: to.x, top: to.y, right: to.x + to.cx.max(1), bottom: to.y + to.cy.max(1) };
                    }
                    let screen = screen_of(&at);
                    (to.x, to.y) = (screen.left, screen.top);
                    (to.cx, to.cy) = (screen.right - screen.left, screen.bottom - screen.top);
                    to.flags &= !(SWP_NOMOVE | SWP_NOSIZE);
                }
            }
            WM_SYSCOMMAND => {
                let command = (wparam.0 & 0xfff0) as u32;
                let moves = [SC_MAXIMIZE, SC_MOVE, SC_SIZE].contains(&command);
                if moves || (command == SC_RESTORE && !IsIconic(hwnd).as_bool()) {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}
