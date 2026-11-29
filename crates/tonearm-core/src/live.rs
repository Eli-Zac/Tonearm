//! A live connection to the account server, kept open on a thread of its
//! own: a Party's room (`party::Live`) and Tonearm Connect's hub
//! (`connect::Connect`) both use it.
//!
//! It connects with a token, reconnects with backoff (1 s, doubling up to
//! 60 s) when the connection drops, pings every 25 s so routers don't drop
//! a quiet connection, and measures this device's offset from the server's
//! clock (`time` requests, see `party_sync::ClockSync`). Messages are JSON
//! objects with a `type`; what they mean is the caller's business.

use crate::account;
use crate::party_sync::{mono_ms, ClockSync};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// What a connection is to, and how it behaves.
#[derive(Clone)]
pub struct Options {
    /// The server path to upgrade, `/v1/party/K7Q-M4P/live`.
    pub path: String,
    /// Sent as `Authorization: Bearer`.
    pub token: String,
    /// The thread's name, and how its log lines start.
    pub name: &'static str,
    /// Sent first on every connection, before anything else.
    pub hello: Option<Value>,
    /// Message types this device sends whose latest copy is sent again on
    /// reconnecting (a host's or active device's `state`), so nobody misses
    /// a change made while it was away.
    pub resend: &'static [&'static str],
    /// Message types from the server after which the connection is over for
    /// good (a Party's `ended`, a member's `removed`).
    pub ends: &'static [&'static str],
}

/// What came in.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// A message from the server (`time` answers are taken care of here).
    Message(Value),
    /// The connection dropped; it is being made again.
    Reconnecting,
    /// The server refused the connection with this HTTP status (401: the
    /// token is no good; 404: the thing it was for is gone). Over for good.
    Refused(u16),
    /// The server closed the connection with code 4001: this device was
    /// removed. Over for good.
    Removed,
}

/// The connection. Dropping it closes it.
pub struct Socket {
    out: Sender<Value>,
    incoming: Mutex<Receiver<Incoming>>,
    stop: Arc<AtomicBool>,
    clock: Arc<Timing>,
}

/// The shared clock, and how keenly it is kept.
#[derive(Default)]
struct Timing {
    sync: Mutex<ClockSync>,
    /// Nothing that needs the server's clock to the moment is going on:
    /// time requests slow to one every few minutes. Each one wakes the
    /// server's room, and they are most of a quiet connection's messages.
    idle: AtomicBool,
}

/// How often the clock is checked once known: while it matters, and while not.
const TIME_EVERY: Duration = Duration::from_secs(15);
const TIME_EVERY_IDLE: Duration = Duration::from_secs(300);

impl Socket {
    pub fn open(options: Options) -> Socket {
        let (out, outgoing) = mpsc::channel();
        let (sender, incoming) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(Timing::default());
        let (quit, measured) = (stop.clone(), clock.clone());
        thread::Builder::new()
            .name(options.name.into())
            .spawn(move || run(options, outgoing, sender, quit, measured))
            .ok();
        Socket { out, incoming: Mutex::new(incoming), stop, clock }
    }

    /// Whether anything needs the server's clock kept closely now (a song
    /// playing here or on a device shown here). A Party always does; a
    /// Tonearm Connect hub only while something plays.
    pub fn set_clock_needed(&self, needed: bool) {
        self.clock.idle.store(!needed, Ordering::Relaxed);
    }

    /// The server's time now in milliseconds, as best this device knows it.
    /// None until the server has answered a time request (and for good with
    /// a server that doesn't know them).
    pub fn server_now(&self) -> Option<u64> {
        self.clock.sync.lock().ok()?.server_now()
    }

    /// Sends one message. While reconnecting it is dropped, unless its type
    /// is one of `Options::resend`, whose latest copy goes once connected.
    pub fn send(&self, message: Value) {
        let _ = self.out.send(message);
    }

    /// What came in since the last call.
    pub fn incoming(&self) -> Vec<Incoming> {
        self.incoming.lock().map(|e| e.try_iter().collect()).unwrap_or_default()
    }

    /// Waits up to `wait` for the next thing to come in.
    pub fn next(&self, wait: Duration) -> Option<Incoming> {
        self.incoming.lock().ok()?.recv_timeout(wait).ok()
    }

    /// Closes the connection, as dropping it does.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

/// A connection to the server, with or without TLS.
enum Stream {
    Plain(TcpStream),
    #[cfg(not(target_os = "android"))]
    Tls(native_tls::TlsStream<TcpStream>),
    #[cfg(target_os = "android")]
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) => s,
            #[cfg(not(target_os = "android"))]
            Stream::Tls(s) => s.get_ref(),
            #[cfg(target_os = "android")]
            Stream::Tls(s) => &s.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

#[cfg(not(target_os = "android"))]
fn secure(host: &str, tcp: TcpStream) -> Result<Stream, String> {
    let connector = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    connector.connect(host, tcp).map(Stream::Tls).map_err(|e| format!("secure connection failed: {e}"))
}

#[cfg(target_os = "android")]
fn secure(host: &str, mut tcp: TcpStream) -> Result<Stream, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let mut connection = rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    while connection.is_handshaking() {
        connection.complete_io(&mut tcp).map_err(|e| format!("secure connection failed: {e}"))?;
    }
    Ok(Stream::Tls(rustls::StreamOwned::new(connection, tcp)))
}

/// Why a connection attempt ended.
enum Stop {
    /// Try again after a wait.
    Retry(String),
    /// Don't: it's over.
    Done,
}

/// What lasts from one connection to the next.
struct Kept {
    /// The latest of each `Options::resend` type sent.
    resend: Vec<(String, Value)>,
    /// Cleared for good when the server turns out not to know time requests.
    timing: bool,
}

fn run(options: Options, outgoing: Receiver<Value>, incoming: Sender<Incoming>, stop: Arc<AtomicBool>, clock: Arc<Timing>) {
    let mut wait = Duration::from_secs(1);
    let mut kept = Kept { resend: Vec::new(), timing: true };
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        if !first {
            let _ = incoming.send(Incoming::Reconnecting);
        }
        first = false;
        let started = Instant::now();
        match connection(&options, &outgoing, &incoming, &stop, &mut kept, &clock) {
            Stop::Done => return,
            Stop::Retry(why) => eprintln!("{}: connection dropped ({why})", options.name),
        }
        // A connection that lasted a while starts the waits over.
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// One connection, until it drops or is over.
fn connection(
    options: &Options,
    outgoing: &Receiver<Value>,
    incoming: &Sender<Incoming>,
    stop: &AtomicBool,
    kept: &mut Kept,
    clock: &Timing,
) -> Stop {
    let server = account::server();
    let (tls, rest) = match server.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        _ => return Stop::Retry(format!("bad server address {server}")),
    };
    let host_port = rest.split('/').next().unwrap_or(rest);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(if tls { 443 } else { 80 })),
        None => (host_port.to_string(), if tls { 443 } else { 80 }),
    };
    let Some(addr) = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return Stop::Retry(format!("couldn't find {host}"));
    };
    let tcp = match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
        Ok(tcp) => tcp,
        Err(e) => return Stop::Retry(e.to_string()),
    };
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_nodelay(true);
    let stream = if tls {
        match secure(&host, tcp) {
            Ok(s) => s,
            Err(e) => return Stop::Retry(e),
        }
    } else {
        Stream::Plain(tcp)
    };

    let scheme = if tls { "wss" } else { "ws" };
    let url = format!("{scheme}://{host_port}{}", options.path);
    let request = match tungstenite::http::Request::builder()
        .uri(&url)
        .header("host", host_port)
        .header("authorization", format!("Bearer {}", options.token))
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", tungstenite::handshake::client::generate_key())
        .body(())
    {
        Ok(r) => r,
        Err(e) => return Stop::Retry(e.to_string()),
    };
    let mut socket = match tungstenite::client(request, stream) {
        Ok((socket, _)) => socket,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
            let status = response.status().as_u16();
            // Not ours any more, or gone: no point trying again.
            if matches!(status, 401 | 404) {
                let _ = incoming.send(Incoming::Refused(status));
                return Stop::Done;
            }
            return Stop::Retry(format!("the server answered {status}"));
        }
        Err(e) => return Stop::Retry(e.to_string()),
    };
    // Short reads from here, so sending isn't held up waiting for messages.
    let _ = socket.get_ref().tcp().set_read_timeout(Some(Duration::from_millis(100)));

    let send = |socket: &mut tungstenite::WebSocket<Stream>, message: &Value| {
        socket.send(tungstenite::Message::text(message.to_string())).map_err(|e| e.to_string())
    };
    if let Some(hello) = &options.hello {
        if let Err(e) = send(&mut socket, hello) {
            return Stop::Retry(e);
        }
    }
    for (_, message) in kept.resend.clone() {
        if let Err(e) = send(&mut socket, &message) {
            return Stop::Retry(e);
        }
    }
    let mut pinged = Instant::now();
    // Time requests: quick ones at first, to learn the offset soon, then
    // now and then to keep it. A server that doesn't answer is given up on.
    let mut timed: Option<Instant> = None;
    let mut asked = 0u32;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Stop::Done;
        }
        loop {
            match outgoing.try_recv() {
                Ok(message) => {
                    let kind = message["type"].as_str().unwrap_or_default().to_string();
                    if options.resend.contains(&kind.as_str()) {
                        kept.resend.retain(|(k, _)| *k != kind);
                        kept.resend.push((kind, message.clone()));
                    }
                    if let Err(e) = send(&mut socket, &message) {
                        return Stop::Retry(e);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = socket.close(None);
                    return Stop::Done;
                }
            }
        }
        // The server answers "ping" with "pong" without waking up; it keeps
        // the connection open through routers that drop quiet ones.
        if pinged.elapsed() > Duration::from_secs(25) {
            pinged = Instant::now();
            if let Err(e) = socket.send(tungstenite::Message::text("ping")) {
                return Stop::Retry(e.to_string());
            }
        }
        if kept.timing {
            let have = clock.sync.lock().map(|c| c.samples()).unwrap_or(0);
            let every = match (have < 6, clock.idle.load(Ordering::Relaxed)) {
                (true, _) => Duration::from_millis(800),
                (false, false) => TIME_EVERY,
                (false, true) => TIME_EVERY_IDLE,
            };
            if timed.is_none_or(|at| at.elapsed() >= every) {
                timed = Some(Instant::now());
                asked += 1;
                if have == 0 && asked > 5 {
                    kept.timing = false;
                } else if let Err(e) = send(&mut socket, &json!({ "type": "time", "t0": mono_ms() })) {
                    return Stop::Retry(e);
                }
            }
        }
        match socket.read() {
            Ok(tungstenite::Message::Text(raw)) => {
                // Stamped before anything else, for the trip's length.
                let received = mono_ms();
                if raw.as_str() == "pong" {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(raw.as_str()) else { continue };
                if v["type"] == "time" {
                    if let (Some(sent), Some(server)) = (v["t0"].as_u64(), v["now"].as_u64()) {
                        if let Ok(mut c) = clock.sync.lock() {
                            c.add(sent, received, server);
                        }
                    }
                    continue;
                }
                // An older server doesn't know time requests: stop asking,
                // and don't bother anyone with its answer.
                if v["type"] == "error" && v["error"].as_str().is_some_and(|e| e.starts_with("unknown message time")) {
                    kept.timing = false;
                    continue;
                }
                let over = v["type"].as_str().is_some_and(|t| options.ends.contains(&t));
                let _ = incoming.send(Incoming::Message(v));
                if over {
                    return Stop::Done;
                }
            }
            Ok(tungstenite::Message::Close(frame)) => {
                if frame.as_ref().is_some_and(|f| u16::from(f.code) == 4001) {
                    let _ = incoming.send(Incoming::Removed);
                    return Stop::Done;
                }
                return Stop::Retry("closed".into());
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Stop::Retry(e.to_string()),
        }
    }
}
