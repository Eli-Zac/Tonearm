//! Whether this computer has the internet, as Windows sees it: what couldn't
//! load for want of it says so, and loads by itself once it is back.

use std::sync::atomic::{AtomicBool, Ordering};

static ONLINE: AtomicBool = AtomicBool::new(true);

pub fn now() -> bool {
    ONLINE.load(Ordering::Relaxed)
}

/// Looks now, and calls `changed` with each change from here on.
pub fn watch(changed: impl Fn(bool) + Send + Sync + 'static) {
    #[cfg(windows)]
    {
        use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
        ONLINE.store(look(), Ordering::Relaxed);
        if !now() {
            changed(false);
        }
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            let online = look();
            if ONLINE.swap(online, Ordering::Relaxed) != online {
                changed(online);
            }
            Ok(())
        });
        let _ = NetworkInformation::NetworkStatusChanged(&handler);
    }
    #[cfg(not(windows))]
    let _ = changed;
}

/// Online too when Windows can't say, so nothing is held back by mistake.
#[cfg(windows)]
fn look() -> bool {
    use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
    match NetworkInformation::GetInternetConnectionProfile() {
        Ok(profile) => profile
            .GetNetworkConnectivityLevel()
            .map_or(true, |level| level != NetworkConnectivityLevel::None && level != NetworkConnectivityLevel::LocalAccess),
        // No connection at all comes back as an empty answer, not a failure.
        Err(why) => why.code().is_err(),
    }
}
