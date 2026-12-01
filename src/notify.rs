//! Windows notifications (toasts), for Friends' requests, invites and asks
//! while the window isn't in front. Tonearm is unpackaged, so Windows takes
//! its name and icon from the Start menu shortcut that carries its app ID
//! (src/shell.rs). Each button opens a `tonearm://` link: Windows starts
//! Tonearm with it, and that copy hands it to the one running (src/single.rs).

use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

/// Text safe inside the toast's XML.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Shows a notification with a title, a line under it, and buttons, each a
/// label and the link it opens. Failures are ignored: the popup in the
/// window is still there.
pub(crate) fn show(title: &str, line: &str, buttons: &[(&str, &str)]) {
    let actions: String = buttons
        .iter()
        .map(|(label, link)| {
            format!(r#"<action content="{}" activationType="protocol" arguments="{}"/>"#, escape(label), escape(link))
        })
        .collect();
    let xml = format!(
        r#"<toast activationType="protocol" launch="tonearm://friends"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><actions>{actions}</actions></toast>"#,
        escape(title),
        escape(line)
    );
    // WinRT calls block briefly; keep them off the event loop.
    std::thread::spawn(move || {
        let shown = || -> windows::core::Result<()> {
            let document = XmlDocument::new()?;
            document.LoadXml(&HSTRING::from(xml))?;
            let toast = ToastNotification::CreateToastNotification(&document)?;
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::shell::APP_ID))?.Show(&toast)
        };
        if let Err(e) = shown() {
            eprintln!("notification failed: {e}");
        }
    });
}
