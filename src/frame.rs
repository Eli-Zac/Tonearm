//! The window with no title bar: the app's own top bar goes up into its
//! place, with minimise, maximise and close at its end.
//!
//! The frame stays Windows' own, so snapping, the edges, the shadow and the
//! round corners are as in any window. Only the strip with the title is given
//! to the contents. The app says when an empty part of its bar is dragged,
//! and Windows moves the window from there.

use std::cell::{Cell, RefCell};
use slint::ComponentHandle;
use tonearm_ui::{AppWindow, Frame};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, VK_LBUTTON,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, SHAppBarMessage, SetWindowSubclass, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX,
    ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, GetWindowRect, IsIconic, IsZoomed, PostMessageW, SetWindowPos, HTCAPTION, HTCLIENT,
    HTMAXBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, MINMAXINFO, NCCALCSIZE_PARAMS, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE,
    SC_RESTORE, SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, WINDOWPOS, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SIZE,
    WM_SYSCOMMAND, WM_WINDOWPOSCHANGING,
};

const SUBCLASS_ID: usize = 0x7a12;
/// Opens the window's own menu at a point of the screen. Windows' taskbar
/// sends it; it is in no header.
const WM_POPUPSYSTEMMENU: u32 = 0x0313;

/// The maximise button's box: in from the window's right edge, down from its
/// top, and its size, in logical pixels.
#[derive(Clone, Copy, Default)]
struct Button {
    right: f32,
    top: f32,
    width: f32,
    height: f32,
}

thread_local! {
    static UI: RefCell<slint::Weak<AppWindow>> = RefCell::default();
    static MAXIMISE: Cell<Button> = const { Cell::new(Button { right: 0.0, top: 0.0, width: 0.0, height: 0.0 }) };
    static OVER: Cell<bool> = const { Cell::new(false) };
    static DOWN: Cell<bool> = const { Cell::new(false) };
    /// The bar is being dragged by us, and the app still waits for the
    /// button to come up.
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    /// Winit is sizing the window for another screen's scale.
    static RESCALING: Cell<bool> = const { Cell::new(false) };
}

/// Takes the title bar off, once the window exists.
pub fn attach(ui: &AppWindow) {
    let Some(hwnd) = crate::taskbar::hwnd_of(ui.window()) else { return };
    let frame = ui.global::<Frame>();
    if frame.get_own() {
        return;
    }
    if !unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, 0) }.as_bool() {
        return;
    }
    UI.set(ui.as_weak());
    MAXIMISE.set(Button { right: frame.get_maximise_right(), top: frame.get_top(), width: frame.get_button(), height: frame.get_tall() });
    frame.on_minimise(move || command(hwnd, SC_MINIMIZE));
    frame.on_maximise(move || toggle(hwnd));
    frame.on_close(move || command(hwnd, SC_CLOSE));
    frame.on_drag(move || {
        DRAGGING.set(true);
        unsafe {
            let _ = ReleaseCapture();
            let _ = PostMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), cursor().1);
        }
    });
    frame.on_menu(move || unsafe {
        let _ = PostMessageW(hwnd, WM_POPUPSYSTEMMENU, WPARAM(0), cursor().1);
    });
    frame.set_own(true);
    let same = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, same | SWP_FRAMECHANGED) };
}

fn command(hwnd: HWND, which: u32) {
    let _ = unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(which as usize), LPARAM(0)) };
}

fn toggle(hwnd: HWND) {
    command(hwnd, if unsafe { IsZoomed(hwnd) }.as_bool() { SC_RESTORE } else { SC_MAXIMIZE });
}

/// Where the mouse is on the screen, and that as a message carries it.
fn cursor() -> (POINT, LPARAM) {
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    (at, packed(at))
}

fn packed(at: POINT) -> LPARAM {
    LPARAM(((at.y as u16 as u32) << 16 | at.x as u16 as u32) as i32 as isize)
}

fn unpacked(at: LPARAM) -> POINT {
    POINT { x: i32::from(at.0 as u16 as i16), y: i32::from((at.0 >> 16) as u16 as i16) }
}

/// How thick the edge that resizes the window is, and how much taller than
/// that its title bar would be.
unsafe fn measures(hwnd: HWND) -> (i32, i32) {
    let dpi = GetDpiForWindow(hwnd);
    let edge = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
    (edge, GetSystemMetricsForDpi(SM_CYCAPTION, dpi))
}

/// Whether the maximise button is at `at`, on the screen.
unsafe fn on_maximise(hwnd: HWND, mut at: POINT) -> bool {
    let mut inside = RECT::default();
    if !ScreenToClient(hwnd, &mut at).as_bool() || GetClientRect(hwnd, &mut inside).is_err() {
        return false;
    }
    let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
    let button = MAXIMISE.get();
    let (x, y) = ((inside.right - at.x) as f32 / scale, at.y as f32 / scale);
    x > button.right && x <= button.right + button.width && y >= button.top && y < button.top + button.height
}

/// Shows the maximise button under the mouse, and pressed: Windows keeps its
/// mouse from the app, as it opens its snap layouts there.
fn show(over: bool, down: bool) {
    if OVER.replace(over) == over && DOWN.replace(down) == down {
        return;
    }
    DOWN.set(down);
    if let Some(ui) = UI.with_borrow(|ui| ui.upgrade()) {
        let frame = ui.global::<Frame>();
        frame.set_maximise_over(over);
        frame.set_maximise_down(down);
    }
}

/// A taskbar that hides itself comes back when the mouse reaches the screen's
/// edge, which a maximised window would cover: it leaves two pixels there.
unsafe fn leave_taskbar(inside: &mut RECT) {
    let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    if SHAppBarMessage(ABM_GETSTATE, &mut bar) as u32 & ABS_AUTOHIDE == 0 {
        return;
    }
    let screen = crate::fullscreen::screen_of(inside);
    let hides_at = |edge: u32| {
        let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, uEdge: edge, rc: screen, ..Default::default() };
        SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut bar) != 0
    };
    if hides_at(ABE_BOTTOM) {
        inside.bottom = inside.bottom.min(screen.bottom - 2);
    } else if hides_at(ABE_TOP) {
        inside.top = inside.top.max(screen.top + 2);
    } else if hides_at(ABE_LEFT) {
        inside.left = inside.left.max(screen.left + 2);
    } else if hides_at(ABE_RIGHT) {
        inside.right = inside.right.min(screen.right - 2);
    }
}

/// The window procedure, ahead of winit's and behind full screen's.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let on_button = wparam.0 == HTMAXBUTTON as usize;
    match message {
        WM_NCCALCSIZE if !IsIconic(hwnd).as_bool() => {
            // With no `wparam` it is that first rectangle alone.
            let inside = &mut (*(lparam.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
            let top = inside.top;
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            inside.top = top;
            // Maximised, its edges hang off the screen.
            if IsZoomed(hwnd).as_bool() {
                inside.top += measures(hwnd).0;
                leave_taskbar(inside);
            }
            return result;
        }
        WM_NCHITTEST => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            if result.0 != HTCLIENT as isize {
                return result;
            }
            let at = unpacked(lparam);
            let mut whole = RECT::default();
            let edge = measures(hwnd).0;
            if !IsZoomed(hwnd).as_bool() && GetWindowRect(hwnd, &mut whole).is_ok() && at.y < whole.top + edge {
                // The corners reach further along it, as Windows' do.
                let corner = edge * 2;
                let part = if at.x < whole.left + corner {
                    HTTOPLEFT
                } else if at.x >= whole.right - corner {
                    HTTOPRIGHT
                } else {
                    HTTOP
                };
                return LRESULT(part as isize);
            }
            return LRESULT(if on_maximise(hwnd, at) { HTMAXBUTTON } else { HTCLIENT } as isize);
        }
        WM_NCMOUSEMOVE => {
            if on_button && !OVER.get() {
                let mut leave = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut leave);
            }
            show(on_button, on_button && DOWN.get());
        }
        WM_NCMOUSELEAVE | WM_MOUSEMOVE => show(false, false),
        // Windows would draw a button of its own.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_button => {
            show(true, true);
            return LRESULT(0);
        }
        WM_NCLBUTTONUP if on_button => {
            if DOWN.get() {
                toggle(hwnd);
            }
            show(true, false);
            return LRESULT(0);
        }
        WM_NCLBUTTONDOWN if DRAGGING.replace(false) => {
            // Back once it is let go, which only Windows heard of. Let go
            // already, it would follow the mouse until the next click.
            let held = GetKeyState(i32::from(VK_LBUTTON.0)) < 0;
            let result = if held { DefSubclassProc(hwnd, message, wparam, lparam) } else { LRESULT(0) };
            let mut at = cursor().0;
            let _ = ScreenToClient(hwnd, &mut at);
            let _ = PostMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), packed(at));
            return result;
        }
        WM_SIZE => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            if !IsIconic(hwnd).as_bool() {
                if let Some(ui) = UI.with_borrow(|ui| ui.upgrade()) {
                    ui.global::<Frame>().set_maximised(IsZoomed(hwnd).as_bool());
                }
            }
            return result;
        }
        // Winit sizes the window with room for the title bar: without this it
        // grew by one each time it crossed to a screen of another scale.
        WM_DPICHANGED => {
            RESCALING.set(true);
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            RESCALING.set(false);
            return result;
        }
        WM_WINDOWPOSCHANGING if RESCALING.get() => {
            let to = &mut *(lparam.0 as *mut WINDOWPOS);
            if !to.flags.contains(SWP_NOSIZE) {
                let (edge, title) = measures(hwnd);
                to.cy -= edge + title;
            }
        }
        WM_GETMINMAXINFO => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            let (edge, title) = measures(hwnd);
            let least = &mut (*(lparam.0 as *mut MINMAXINFO)).ptMinTrackSize.y;
            *least = (*least - edge - title).max(0);
            return result;
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}
