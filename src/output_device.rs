//! What this computer plays through: the default audio output's name, and
//! whether it is headphones (a Bluetooth pair or a headset), for the
//! Devices panel's card, the player bar's Devices icon and Sound sync. Read every few
//! seconds on a thread of its own, as switching outputs sends no message
//! the app already listens for.

use std::time::Duration;

use slint::ComponentHandle;

use crate::AppWindow;

#[derive(Clone, PartialEq, Default)]
struct Output {
    name: String,
    headphones: bool,
}

pub(crate) fn watch(ui: &AppWindow) {
    let weak = ui.as_weak();
    let _ = std::thread::Builder::new().name("output-device".into()).spawn(move || {
        let mut shown: Option<Output> = None;
        loop {
            let now = read().unwrap_or_default();
            if shown.as_ref() != Some(&now) {
                shown = Some(now.clone());
                let name = if now.name.is_empty() { "This computer" } else { &now.name };
                tonearm_core::sound_sync::use_output(name, crate::canvas::unix_now());
                let sent = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_output_name(now.name.into());
                    ui.set_output_headphones(now.headphones);
                });
                if sent.is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(windows)]
fn read() -> Option<Output> {
    use windows::core::{GUID, PROPVARIANT};
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    // The audio endpoint's form factor (Headphones 3, Headset 5), and the
    // name of the device itself ("Galaxy Buds Pro", where the endpoint's
    // own name is "Headphones (Galaxy Buds Pro)").
    const FORM_FACTOR: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };
    const DEVICE_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822), pid: 2 };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let form: PROPVARIANT = store.GetValue(&FORM_FACTOR).ok()?;
        let headphones = matches!(u32::try_from(&form), Ok(3) | Ok(5));
        let name = store
            .GetValue(&DEVICE_NAME)
            .ok()
            .and_then(|value| PropVariantToStringAlloc(&value).ok())
            .map(|text| {
                let name = text.to_string().unwrap_or_default();
                CoTaskMemFree(Some(text.0 as _));
                name
            })
            .unwrap_or_default();
        Some(Output { name, headphones })
    }
}

#[cfg(not(windows))]
fn read() -> Option<Output> {
    None
}
