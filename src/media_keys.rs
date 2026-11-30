//! Windows media keys and the system media overlay.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};
use std::time::Duration;

pub enum Key {
    Toggle,
    Next,
    Previous,
}

/// The cover URL for souvlaki. It strips `file://` and opens the rest as a
/// local path, so a file cover must be `file://C:/...` with no third slash.
fn cover_url(thumb: &str) -> Option<String> {
    if let Some(path) = thumb.strip_prefix("file:") {
        return Some(format!("file://{}", path.replace('\\', "/")));
    }
    thumb
        .starts_with("http")
        .then(|| crate::images::sized(thumb, 544))
}

pub struct Keys(MediaControls);

/// The media buttons of headsets, dongles and keyboards, read straight
/// from the device. Windows hands a media key to the window in front
/// first, and only passes it on to the playing app once that window lets
/// it go. A game in front (Valorant, seen) holds them for minutes, then
/// they all arrive at once when it loses focus. Raw input reaches this
/// app at once, whatever is in front.
///
/// A press read here is acted on only while Windows' media controls are
/// on this app, so a press meant for another player isn't taken twice;
/// and the late copy Windows delivers afterwards is skipped.
mod raw {
    use super::Key;
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::core::{w, HSTRING};
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;
    use windows::Win32::Devices::HumanInterfaceDevice::{HidP_GetUsages, HidP_Input, PHIDP_PREPARSED_DATA};
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_PREPARSEDDATA, RID_INPUT, RIM_TYPEHID,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, HWND_MESSAGE, MSG, WINDOW_EX_STYLE,
        WM_INPUT, WNDCLASSW, WS_OVERLAPPED,
    };

    /// How long a press read here waits for Windows' late copy of it.
    const COPY_WAIT: Duration = Duration::from_secs(15 * 60);

    /// Presses acted on here whose copy from Windows hasn't come yet.
    pub type Taken = Arc<Mutex<VecDeque<(u8, Instant)>>>;

    pub fn kind(key: &Key) -> u8 {
        match key {
            Key::Toggle => 0,
            Key::Next => 1,
            Key::Previous => 2,
        }
    }

    /// True when `key`, come from Windows, is the copy of a press already
    /// acted on here.
    pub fn is_copy(taken: &Taken, key: &Key) -> bool {
        let mut taken = taken.lock().unwrap();
        while taken.front().is_some_and(|(_, at)| at.elapsed() > COPY_WAIT) {
            taken.pop_front();
        }
        let want = kind(key);
        match taken.iter().position(|(k, _)| *k == want) {
            Some(i) => {
                taken.remove(i);
                true
            }
            None => false,
        }
    }

    /// A consumer control usage as a key: play/pause, play and pause each
    /// toggle, as Windows' own do here; next; previous.
    fn key_of(usage: u16) -> Option<Key> {
        match usage {
            0xCD | 0xB0 | 0xB1 => Some(Key::Toggle),
            0xB5 => Some(Key::Next),
            0xB6 => Some(Key::Previous),
            _ => None,
        }
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    /// Whether Windows' media controls are on this app now.
    fn ours(manager: &Option<GlobalSystemMediaTransportControlsSessionManager>) -> bool {
        let Some(manager) = manager else { return false };
        let Ok(session) = manager.GetCurrentSession() else { return false };
        let id = session.SourceAppUserModelId().unwrap_or_else(|_| HSTRING::new()).to_string();
        id.to_ascii_lowercase().contains("tonearm")
    }

    fn preparsed(device: HANDLE) -> Option<Vec<u8>> {
        unsafe {
            let mut size = 0u32;
            GetRawInputDeviceInfoW(device, RIDI_PREPARSEDDATA, None, &mut size);
            if size == 0 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            let got = GetRawInputDeviceInfoW(device, RIDI_PREPARSEDDATA, Some(data.as_mut_ptr().cast()), &mut size);
            (got as i32 > 0).then_some(data)
        }
    }

    /// The consumer control usages held down in `report`.
    fn usages(data: &[u8], report: &[u8]) -> Vec<u16> {
        let mut list = [0u16; 32];
        let mut len = list.len() as u32;
        let mut report = report.to_vec();
        let status = unsafe {
            HidP_GetUsages(
                HidP_Input,
                0x0C,
                0,
                list.as_mut_ptr(),
                &mut len,
                PHIDP_PREPARSED_DATA(data.as_ptr() as isize),
                &mut report,
            )
        };
        if status.is_err() {
            return Vec::new();
        }
        list[..len as usize].to_vec()
    }

    /// How soon after Windows' own press a press read here is the same one,
    /// come second.
    const SAME_PRESS: Duration = Duration::from_millis(500);

    /// True when a press of `key` from Windows was acted on just now, so
    /// this one read here is the same press. Takes it off `done`.
    fn done_already(done: &Taken, key: &Key) -> bool {
        let mut done = done.lock().unwrap();
        done.retain(|(_, at)| at.elapsed() <= SAME_PRESS);
        let want = kind(key);
        match done.iter().position(|(k, _)| *k == want) {
            Some(i) => {
                done.remove(i);
                true
            }
            None => false,
        }
    }

    /// `taken`: presses acted on here, for Windows' copies to be skipped.
    /// `done`: presses Windows delivered first, acted on there.
    pub fn start(on_key: Arc<dyn Fn(Key) + Send + Sync>, taken: Taken, done: Taken) {
        let _ = std::thread::Builder::new().name("media buttons".into()).spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get()).ok();
            let Ok(instance) = GetModuleHandleW(None) else { return };
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: w!("TonearmMediaButtons"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("TonearmMediaButtons"),
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                instance,
                None,
            ) else {
                return;
            };
            // Consumer control: the page and collection media keys are in.
            let device = RAWINPUTDEVICE { usUsagePage: 0x0C, usUsage: 0x01, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
            if RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_err() {
                return;
            }
            let mut parsed: HashMap<isize, Option<Vec<u8>>> = HashMap::new();
            let mut held: HashMap<isize, Vec<u16>> = HashMap::new();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_INPUT {
                    let header = std::mem::size_of::<RAWINPUTHEADER>() as u32;
                    let input = HRAWINPUT(msg.lParam.0 as _);
                    let mut size = 0u32;
                    GetRawInputData(input, RID_INPUT, None, &mut size, header);
                    // u64s, for RAWINPUT's alignment.
                    let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(1)];
                    if GetRawInputData(input, RID_INPUT, Some(buffer.as_mut_ptr().cast()), &mut size, header) as i32 > 0 {
                        let raw = &*(buffer.as_ptr() as *const RAWINPUT);
                        if raw.header.dwType == RIM_TYPEHID.0 {
                            let id = raw.header.hDevice.0 as isize;
                            let hid = &raw.data.hid;
                            let each = hid.dwSizeHid as usize;
                            let all = std::slice::from_raw_parts(hid.bRawData.as_ptr(), each * hid.dwCount as usize);
                            let data = parsed.entry(id).or_insert_with(|| preparsed(raw.header.hDevice));
                            if let Some(data) = data {
                                for report in all.chunks(each.max(1)) {
                                    let now = usages(data, report);
                                    let before = held.insert(id, now.clone()).unwrap_or_default();
                                    for usage in now.iter().filter(|u| !before.contains(u)) {
                                        let Some(key) = key_of(*usage) else { continue };
                                        let mine = ours(&manager);
                                        if mine && !done_already(&done, &key) {
                                            taken.lock().unwrap().push_back((kind(&key), Instant::now()));
                                            on_key(key);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                DispatchMessageW(&msg);
            }
        });
    }
}

impl Keys {
    pub fn new(window: &slint::Window, on_key: impl Fn(Key) + Send + Sync + 'static) -> Option<Self> {
        let handle = window.window_handle();
        let RawWindowHandle::Win32(win32) = handle.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = win32.hwnd.get() as *mut std::ffi::c_void;
        let config = PlatformConfig {
            dbus_name: "tonearm",
            display_name: "Tonearm",
            hwnd: Some(hwnd),
        };
        let mut controls = MediaControls::new(config).ok()?;
        let on_key: std::sync::Arc<dyn Fn(Key) + Send + Sync> = std::sync::Arc::new(on_key);
        let taken = raw::Taken::default();
        let done = raw::Taken::default();
        raw::start(on_key.clone(), taken.clone(), done.clone());
        controls
            .attach(move |event| {
                let key = match event {
                    MediaControlEvent::Play | MediaControlEvent::Pause | MediaControlEvent::Toggle => Key::Toggle,
                    MediaControlEvent::Next => Key::Next,
                    MediaControlEvent::Previous => Key::Previous,
                    _ => return,
                };
                if raw::is_copy(&taken, &key) {
                    return;
                }
                done.lock().unwrap().push_back((raw::kind(&key), std::time::Instant::now()));
                on_key(key);
            })
            .ok()?;
        Some(Keys(controls))
    }

    /// `thumb` is the cover: an https URL, or `file:<path>` for a download.
    pub fn track(&mut self, title: &str, artist: &str, seconds: f32, thumb: &str) {
        let duration = (seconds > 0.0).then(|| Duration::from_secs_f32(seconds));
        let cover = cover_url(thumb);
        let _ = self.0.set_metadata(MediaMetadata {
            title: Some(title),
            artist: Some(artist),
            duration,
            cover_url: cover.as_deref(),
            ..Default::default()
        });
    }

    pub fn playing(&mut self, playing: bool) {
        let state = if playing {
            MediaPlayback::Playing { progress: None }
        } else {
            MediaPlayback::Paused { progress: None }
        };
        let _ = self.0.set_playback(state);
    }
}
