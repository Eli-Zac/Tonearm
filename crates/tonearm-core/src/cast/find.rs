//! Finds Cast devices on the network. They announce themselves over mDNS
//! as `_googlecast._tcp`, with their name and model in the TXT record.
//!
//! On Windows the search goes through the system's own DNS-SD service
//! (`DnsServiceBrowse`), not a socket of ours. Windows Firewall lets that
//! service hear mDNS answers on every network, where a socket of Tonearm's
//! would be blocked, or ask first.

use super::Device;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the search starts over, to see devices that came on.
const REFRESH: Duration = Duration::from_secs(15);
/// A device not heard from for this long has gone.
const FORGET: Duration = Duration::from_secs(70);

pub struct Finder {
    devices: Arc<Mutex<Vec<(Device, Instant)>>>,
    /// Dropping it ends the search thread.
    _stop: mpsc::Sender<()>,
}

impl Finder {
    /// Starts searching. `changed` runs on the search thread whenever the
    /// list changes.
    pub fn start(changed: impl Fn() + Send + 'static) -> Finder {
        let devices = Arc::new(Mutex::new(Vec::new()));
        let (stop, stopped) = mpsc::channel::<()>();
        let list = devices.clone();
        std::thread::Builder::new()
            .name("cast-find".into())
            .spawn(move || run(list, stopped, changed))
            .expect("cannot start the cast search");
        Finder {
            devices,
            _stop: stop,
        }
    }

    /// The devices found, by name.
    pub fn devices(&self) -> Vec<Device> {
        let mut found: Vec<Device> = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .map(|(d, _)| d.clone())
            .collect();
        found.sort_by_key(|d| d.name.to_lowercase());
        found
    }
}

fn run(list: Arc<Mutex<Vec<(Device, Instant)>>>, stop: mpsc::Receiver<()>, changed: impl Fn()) {
    loop {
        let (tx, rx) = mpsc::channel::<Device>();
        let search = platform::Search::start(tx);
        if let Err(e) = &search {
            eprintln!("cast: cannot search the network: {e}");
        }
        let until = Instant::now() + REFRESH;
        loop {
            let wait = until.saturating_duration_since(Instant::now());
            let found = match rx.recv_timeout(wait.min(Duration::from_secs(1))) {
                Ok(device) => Some(device),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => None,
            };
            if matches!(stop.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
                return;
            }
            let mut devices = list.lock().unwrap();
            let before: Vec<Device> = devices.iter().map(|(d, _)| d.clone()).collect();
            if let Some(device) = found {
                devices.retain(|(d, _)| d.id != device.id);
                devices.push((device, Instant::now()));
            }
            devices.retain(|(_, seen)| seen.elapsed() < FORGET);
            let after: Vec<Device> = devices.iter().map(|(d, _)| d.clone()).collect();
            drop(devices);
            let same = before.len() == after.len() && before.iter().all(|d| after.contains(d));
            if !same {
                changed();
            }
            if Instant::now() >= until {
                break;
            }
        }
        drop(search);
    }
}

/// A device from its TXT record, address and port.
fn device(txt: &[(String, String)], ip: std::net::IpAddr, port: u16) -> Option<Device> {
    let get = |key: &str| {
        txt.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    };
    let model = get("md").unwrap_or_default();
    // Bit 5 of the capabilities marks a speaker group.
    let caps: u32 = get("ca").and_then(|c| c.parse().ok()).unwrap_or(0);
    Some(Device {
        id: get("id")?,
        name: get("fn").filter(|n| !n.is_empty()).unwrap_or_else(|| model.clone()),
        group: caps & 32 != 0 || model.eq_ignore_ascii_case("Google Cast Group"),
        // Bit 0 is video out: a TV or a Chromecast in one.
        screen: caps & 1 != 0,
        model,
        addr: std::net::SocketAddr::new(ip, port),
    })
}

#[cfg(windows)]
mod platform {
    use super::Device;
    use std::net::{IpAddr, Ipv4Addr};
    use std::cell::UnsafeCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, LazyLock, Mutex};
    use std::time::{Duration, Instant};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::NetworkManagement::Dns::*;

    const SERVICE: &str = "_googlecast._tcp.local";
    /// What DnsServiceBrowse and DnsServiceResolve answer when they have
    /// started. ERROR_SUCCESS would mean they finished at once.
    const DNS_REQUEST_PENDING: i32 = 9506;

    /// Where the callbacks, which run on a system thread, send what they
    /// find. Only one search runs at a time.
    static SINK: Mutex<Option<Sender<Device>>> = Mutex::new(None);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub struct Search {
        cancel: Box<DNS_SERVICE_CANCEL>,
        _name: Vec<u16>,
    }

    impl Search {
        pub fn start(sink: Sender<Device>) -> Result<Search, String> {
            give_up_on_slow();
            *SINK.lock().unwrap() = Some(sink);
            let name = wide(SERVICE);
            let mut cancel = Box::<DNS_SERVICE_CANCEL>::default();
            let request = DNS_SERVICE_BROWSE_REQUEST {
                Version: DNS_QUERY_REQUEST_VERSION1.0,
                InterfaceIndex: 0,
                QueryName: PCWSTR(name.as_ptr()),
                Anonymous: DNS_SERVICE_BROWSE_REQUEST_0 {
                    pBrowseCallback: Some(browsed),
                },
                pQueryContext: std::ptr::null_mut(),
            };
            let status = unsafe { DnsServiceBrowse(&request, &mut *cancel) };
            if status != DNS_REQUEST_PENDING {
                return Err(format!("DnsServiceBrowse answered {status}"));
            }
            Ok(Search {
                cancel,
                _name: name,
            })
        }
    }

    impl Drop for Search {
        fn drop(&mut self) {
            unsafe {
                DnsServiceBrowseCancel(&*self.cancel);
            }
        }
    }

    /// One answer to the search: the names of devices, to resolve.
    unsafe extern "system" fn browsed(
        status: u32,
        _context: *const core::ffi::c_void,
        records: *const DNS_RECORDW,
    ) {
        if records.is_null() {
            return;
        }
        if status == 0 {
            let mut record = records;
            while !record.is_null() {
                let r = &*record;
                if r.wType == DNS_TYPE_PTR.0 {
                    if let Ok(name) = r.Data.PTR.pNameHost.to_string() {
                        // A time to live of zero is a device saying goodbye.
                        // The list forgets it when it stops answering.
                        if r.dwTtl == 0 {
                            KNOWN.lock().unwrap().remove(&name);
                        } else if let Some(device) = known(&name) {
                            tell(device);
                        } else {
                            resolve(&name);
                        }
                    }
                }
                record = r.pNext;
            }
        }
        DnsFree(Some(records as *const _), DnsFreeRecordList);
    }

    /// How long a device's address and name are good for. Asking again at
    /// every answer, several a search, piled up threads here and in the DNS
    /// service: hundreds an hour on one computer.
    const KEPT: Duration = Duration::from_secs(5 * 60);

    /// The devices resolved lately, by their service's instance name.
    static KNOWN: LazyLock<Mutex<HashMap<String, (Device, Instant)>>> = LazyLock::new(Mutex::default);

    fn known(name: &str) -> Option<Device> {
        KNOWN.lock().unwrap().get(name).filter(|(_, when)| when.elapsed() < KEPT).map(|(device, _)| device.clone())
    }

    fn tell(device: Device) {
        if let Some(sink) = SINK.lock().unwrap().as_ref() {
            let _ = sink.send(device);
        }
    }

    /// How long a resolve may wait for its device before it is cancelled.
    /// One never answered otherwise stays open for good, holding a thread
    /// here and work in the DNS service: one an answer, every 15 s, until
    /// hundreds kept a core of that service busy.
    const RESOLVE_GIVE_UP: Duration = Duration::from_secs(10);

    /// A resolve in flight. The callback, which always runs once (cancelled
    /// too), holds one share; `IN_FLIGHT` the other until it has.
    struct Resolving {
        name: String,
        wide: UnsafeCell<Vec<u16>>,
        cancel: UnsafeCell<DNS_SERVICE_CANCEL>,
        started: Instant,
        done: AtomicBool,
    }
    // Only the system touches the cells, after it has been handed them.
    unsafe impl Send for Resolving {}
    unsafe impl Sync for Resolving {}

    /// The resolves in flight: one at a time for each device's name.
    static IN_FLIGHT: Mutex<Vec<Arc<Resolving>>> = Mutex::new(Vec::new());

    fn resolve(name: &str) {
        give_up_on_slow();
        let pending = Arc::new(Resolving {
            name: name.to_string(),
            wide: UnsafeCell::new(wide(name)),
            cancel: UnsafeCell::new(DNS_SERVICE_CANCEL::default()),
            started: Instant::now(),
            done: AtomicBool::new(false),
        });
        {
            let mut flying = IN_FLIGHT.lock().unwrap();
            if flying.iter().any(|r| r.name == name) {
                return;
            }
            flying.push(pending.clone());
        }
        let context = Arc::into_raw(pending.clone());
        unsafe {
            let request = DNS_SERVICE_RESOLVE_REQUEST {
                Version: DNS_QUERY_REQUEST_VERSION1.0,
                InterfaceIndex: 0,
                QueryName: PWSTR((*pending.wide.get()).as_mut_ptr()),
                pResolveCompletionCallback: Some(resolved),
                pQueryContext: context as *mut _,
            };
            if DnsServiceResolve(&request, pending.cancel.get()) != DNS_REQUEST_PENDING {
                // No callback will come: take back its share.
                drop(Arc::from_raw(context));
                IN_FLIGHT.lock().unwrap().retain(|r| !Arc::ptr_eq(r, &pending));
            }
        }
    }

    /// Cancels the resolves that have waited too long. Their callbacks
    /// then run, cancelled, and let them go.
    fn give_up_on_slow() {
        let slow: Vec<Arc<Resolving>> = IN_FLIGHT
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.started.elapsed() >= RESOLVE_GIVE_UP)
            .cloned()
            .collect();
        for r in slow {
            if !r.done.swap(true, Ordering::SeqCst) {
                unsafe {
                    let _ = DnsServiceResolveCancel(r.cancel.get());
                }
            }
        }
    }

    unsafe extern "system" fn resolved(
        status: u32,
        context: *const core::ffi::c_void,
        instance: *const DNS_SERVICE_INSTANCE,
    ) {
        let done = Arc::from_raw(context as *const Resolving);
        done.done.store(true, Ordering::SeqCst);
        IN_FLIGHT.lock().unwrap().retain(|r| !Arc::ptr_eq(r, &done));
        if instance.is_null() {
            return;
        }
        let i = &*instance;
        if status == 0 && !i.ip4Address.is_null() {
            let mut txt = Vec::new();
            // A key with no value has a null one.
            let text = |p: PWSTR| {
                if p.is_null() {
                    String::new()
                } else {
                    p.to_string().unwrap_or_default()
                }
            };
            for n in 0..i.dwPropertyCount as usize {
                txt.push((text(*i.keys.add(n)), text(*i.values.add(n))));
            }
            // Stored as the address's four bytes in order.
            let ip = IpAddr::V4(Ipv4Addr::from((*i.ip4Address).to_ne_bytes()));
            if let Some(device) = super::device(&txt, ip, i.wPort) {
                KNOWN.lock().unwrap().insert(done.name.clone(), (device.clone(), Instant::now()));
                tell(device);
            }
        }
        DnsServiceFreeInstance(instance);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// What searching over and over leaves behind: `PROBE_TIMES` searches of
    /// `PROBE_FOR` ms each, then half a minute without any.
    #[test]
    #[ignore]
    fn probe_search() {
        let var = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let threads = || {
            let me = std::process::id();
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-Process -Id {me}).Threads.Count")]).output();
            out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
        };
        println!("threads before {}", threads());
        let mut heard = 0;
        for _ in 0..var("PROBE_TIMES", 25) {
            let (tx, rx) = mpsc::channel();
            let search = platform::Search::start(tx);
            std::thread::sleep(Duration::from_millis(var("PROBE_FOR", 1000)));
            drop(search);
            heard += rx.try_iter().count();
        }
        println!("heard {heard}, threads after {}", threads());
        std::thread::sleep(Duration::from_secs(30));
        println!("threads half a minute later {}", threads());
    }
}

/// Elsewhere the app asks its system's own DNS-SD service (Android's
/// NsdManager, which also holds the multicast lock a socket of ours would
/// need) and tells the core what it hears through `seen` and `lost`.
#[cfg(not(windows))]
pub use platform::{lost, seen};

#[cfg(not(windows))]
mod platform {
    use super::Device;
    use std::collections::HashMap;
    use std::sync::mpsc::Sender;
    use std::sync::Mutex;

    /// Devices announced and not yet gone, by their service's instance
    /// name, and where the search running now wants them.
    static ANNOUNCED: Mutex<Option<HashMap<String, Device>>> = Mutex::new(None);
    static SINK: Mutex<Option<Sender<Device>>> = Mutex::new(None);

    /// A device the system found: its instance name, TXT record, address
    /// and port.
    pub fn seen(instance: &str, txt: &[(String, String)], ip: std::net::IpAddr, port: u16) {
        let Some(device) = super::device(txt, ip, port) else { return };
        ANNOUNCED.lock().unwrap().get_or_insert_with(HashMap::new).insert(instance.into(), device.clone());
        if let Some(sink) = SINK.lock().unwrap().as_ref() {
            let _ = sink.send(device);
        }
    }

    /// A device the system says has gone. The finder forgets it once it
    /// has not been seen for a while, as on Windows.
    pub fn lost(instance: &str) {
        if let Some(announced) = ANNOUNCED.lock().unwrap().as_mut() {
            announced.remove(instance);
        }
    }

    pub struct Search;

    impl Search {
        /// Each search, every refresh, hears again of every device still
        /// announced, so none is forgotten while it is there.
        pub fn start(sink: Sender<Device>) -> Result<Search, String> {
            for device in ANNOUNCED.lock().unwrap().iter().flat_map(|a| a.values()) {
                let _ = sink.send(device.clone());
            }
            *SINK.lock().unwrap() = Some(sink);
            Ok(Search)
        }
    }
}
