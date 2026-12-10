//! Precision touchpad scrolling through DirectManipulation, as Chrome, Edge
//! and Firefox do it.
//!
//! Left alone, Windows turns a precision touchpad into wheel messages: the
//! finger as a stream of part notches, and a flick's coasting, made up by
//! Windows, as more of them, sent unevenly: in a stream, all at once half
//! a second late, or not at all. `wheel` had to guess the finger from that.
//! Here Windows hands the touchpad's contact to a DirectManipulation
//! viewport instead, which follows the finger and coasts with the system's
//! own curve; each frame the content's offset is read and the change in it
//! scrolls the list. The viewport is a stand-in that draws nothing, as in
//! Chrome: 1000 pixels square, put back at its origin after each gesture.
//! A mouse wheel never reaches it and goes on through `wheel` as before.

use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::DirectManipulation::*;
use windows::Win32::Graphics::Gdi::{InvalidateRect, RedrawWindow, RDW_INTERNALPAINT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::Pointer::GetPointerType;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{DM_POINTERHITTEST, POINTER_INPUT_TYPE, PT_TOUCHPAD};

/// The stand-in viewport's size, in pixels.
const SIZE: f32 = 1000.0;
/// After a touchpad contact starts, how long the frames run waiting for
/// the gesture to begin.
const ARMED: Duration = Duration::from_millis(500);
const SUBCLASS_ID: usize = 0x746f_7563;

struct State {
    // Held so the viewport stays active.
    _manager: IDirectManipulationManager,
    update: IDirectManipulationUpdateManager,
    viewport: IDirectManipulationViewport,
    content: IDirectManipulationContent,
    /// The content's offset when last read, in pixels.
    last: [f32; 2],
    /// A contact started this recently: run frames until it moves.
    armed: Option<Instant>,
    /// Put back at the origin, and the frames go on until that shows.
    resetting: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// Fingers on the touchpad, as of the last frame: not yet let go.
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Let go, the system coasting on, as of the last frame.
    static COASTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the touchpad is coasting after the fingers left it.
pub fn coasting() -> bool {
    COASTING.with(|c| c.get())
}

/// Whether fingers are on the touchpad, scrolling.
pub fn held() -> bool {
    HELD.with(|h| h.get())
}

/// Sets the window up for touchpad scrolling. Call it once the window is
/// shown. False when Windows offers no DirectManipulation, and wheel
/// messages go on as before.
pub fn attach(window: &slint::Window) -> bool {
    let Some(hwnd) = crate::taskbar::hwnd_of(window) else { return false };
    match unsafe { setup(hwnd) } {
        Ok(state) => {
            STATE.with(|slot| *slot.borrow_mut() = Some(state));
            let hooked = unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, 0) };
            if !hooked.as_bool() {
                STATE.with(|slot| slot.borrow_mut().take());
                return false;
            }
            true
        }
        Err(e) => {
            eprintln!("touchpad: no DirectManipulation: {e}");
            false
        }
    }
}

unsafe fn setup(hwnd: HWND) -> windows::core::Result<State> {
    // Winit has normally set up COM on this thread already.
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let manager: IDirectManipulationManager = CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER)?;
    let update: IDirectManipulationUpdateManager = manager.GetUpdateManager()?;
    let viewport: IDirectManipulationViewport = manager.CreateViewport(None, hwnd)?;
    // Panning, rails and coasting; no zoom, which pages here have none of.
    viewport.ActivateConfiguration(
        DIRECTMANIPULATION_CONFIGURATION_INTERACTION
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA
            | DIRECTMANIPULATION_CONFIGURATION_RAILS_X
            | DIRECTMANIPULATION_CONFIGURATION_RAILS_Y,
    )?;
    // It moves only when `frame` asks, once for each frame drawn.
    viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
    let rect = windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 };
    viewport.SetViewportRect(&rect)?;
    manager.Activate(hwnd)?;
    viewport.Enable()?;
    let content: IDirectManipulationContent = viewport.GetPrimaryContent()?;
    update.Update(None)?;
    Ok(State { _manager: manager, update, viewport, content, last: [0.0; 2], armed: None, resetting: false })
}

/// The window procedure, ahead of winit's: a touchpad contact starting
/// goes to the viewport. Only this message can start a touchpad's input.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == DM_POINTERHITTEST {
        let pointer = (wparam.0 & 0xffff) as u32;
        let mut kind = POINTER_INPUT_TYPE::default();
        if GetPointerType(pointer, &mut kind).is_ok() && kind == PT_TOUCHPAD {
            let started = STATE.with(|slot| {
                let Ok(mut slot) = slot.try_borrow_mut() else { return false };
                let Some(state) = slot.as_mut() else { return false };
                if state.viewport.SetContact(pointer).is_err() {
                    return false;
                }
                state.armed = Some(Instant::now());
                true
            });
            if started {
                crate::wheel::log(format_args!("touchpad contact {pointer}"));
                // A frame, so `frame` starts running.
                let _ = InvalidateRect(hwnd, None, false);
                let _ = RedrawWindow(hwnd, None, None, RDW_INTERNALPAINT);
            }
        }
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

/// Moves the viewport on by one frame. Returns how far the list should
/// scroll, in physical pixels (positive x and y as a wheel turned left and
/// up), and whether the gesture goes on, so frames are wanted. None when
/// no touchpad gesture is under way.
pub fn frame() -> Option<([f32; 2], bool)> {
    STATE.with(|slot| {
        let Ok(mut slot) = slot.try_borrow_mut() else { return None };
        let state = slot.as_mut()?;
        let now = Instant::now();
        let armed = state.armed.is_some_and(|at| now.saturating_duration_since(at) < ARMED);
        if !armed {
            state.armed = None;
        }
        unsafe {
            state.update.Update(None).ok()?;
            let status = state.viewport.GetStatus().ok()?;
            let moving = status == DIRECTMANIPULATION_RUNNING || status == DIRECTMANIPULATION_INERTIA;
            HELD.with(|h| h.set(status == DIRECTMANIPULATION_RUNNING));
            COASTING.with(|c| c.set(status == DIRECTMANIPULATION_INERTIA));
            if moving {
                // It has begun: no more waiting.
                state.armed = None;
            }
            if !moving && !armed && !state.resetting && state.last == [0.0; 2] {
                return None;
            }
            let mut m = [0.0f32; 6];
            state.content.GetContentTransform(&mut m).ok()?;
            let offset = [m[4], m[5]];
            let mut delta = [offset[0] - state.last[0], offset[1] - state.last[1]];
            state.last = offset;
            if state.resetting {
                // The jump back to the origin is not the finger's.
                delta = [0.0; 2];
                if offset == [0.0; 2] || status != DIRECTMANIPULATION_READY {
                    state.resetting = false;
                }
            } else if status == DIRECTMANIPULATION_READY && offset != [0.0; 2] {
                // The gesture is over: back to the origin, out of the way
                // of the content's edges, for the next one.
                let _ = state.viewport.ZoomToRect(0.0, 0.0, SIZE, SIZE, false);
                state.resetting = true;
            }
            if delta != [0.0; 2] || moving {
                crate::wheel::log(format_args!(
                    "touchpad status {} offset {:.1} {:.1} move {:.2} {:.2}",
                    status.0, offset[0], offset[1], delta[0], delta[1]
                ));
            }
            let goes_on = moving || armed || state.resetting;
            Some((delta, goes_on))
        }
    })
}

