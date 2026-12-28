//! A live connection to the account server, kept open on a thread of its
//! own: a Party's room (`party::Live`) and Tonearm Connect's hub
//! (`connect::Connect`) both use it.
//!
//! It connects with a token, reconnects with backoff (1 s, doubling up to
//! 15 s, or 5 min while the server says it can't) when the connection drops, pings every 10 s so routers don't drop
//! a quiet connection, takes a connection that has heard nothing back for
//! 25 s as dead (a phone that lost its signal or changed networks sees no
//! error, its old connection just goes quiet), and measures this device's offset from the server's
//! clock (`time` requests, see `party_sync::ClockSync`). Messages are JSON
//! objects with a `type`; what they mean is the caller's business.

use crate::account;
use crate::party_sync::{mono_ms, ClockSync};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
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
    /// reconnecting (an active device's `state`), so nobody misses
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

type Wake = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

/// Where the connection's thread puts what came in.
struct Inbox {
    to: Sender<Incoming>,
    wake: Wake,
}

impl Inbox {
    fn put(&self, incoming: Incoming) {
        let _ = self.to.send(incoming);
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }
}

/// The connection. Dropping it closes it.
pub struct Socket {
    out: Sender<Value>,
    incoming: Mutex<Receiver<Incoming>>,
    wake: Wake,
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
/// How often a ping goes, which the server answers with a pong.
const PING_EVERY: Duration = Duration::from_secs(10);
/// How long a connection may hear nothing back (not even a pong) before
/// it is taken as dead and opened again: two pings missed, and a little.
const QUIET_LIMIT: Duration = Duration::from_secs(25);
const TIME_EVERY_IDLE: Duration = Duration::from_secs(300);
/// How long a read waits for a message, and so how long one to send can.
const READ_WAIT: Duration = Duration::from_millis(100);
/// The same while messages go back and forth, as a move's do, and for how
/// long after the last of them.
const READ_WAIT_BUSY: Duration = Duration::from_millis(10);
const BUSY_FOR: Duration = Duration::from_secs(2);

/// Whether a message is one of an exchange, rather than the news of what
/// plays that goes on all the time.
fn is_exchange(message: &Value) -> bool {
    message["type"] != "state"
}

impl Socket {
    pub fn open(options: Options) -> Socket {
        let (out, outgoing) = mpsc::channel();
        let (sender, incoming) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(Timing::default());
        let wake = Wake::default();
        let inbox = Inbox { to: sender, wake: wake.clone() };
        let (quit, measured) = (stop.clone(), clock.clone());
        thread::Builder::new()
            .name(options.name.into())
            .spawn(move || run(options, outgoing, inbox, quit, measured))
            .ok();
        Socket { out, incoming: Mutex::new(incoming), wake, stop, clock }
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

    /// Sends one message. While reconnecting it waits, and goes once
    /// connected if it still means something then (see [`after_reconnect`]).
    pub fn send(&self, message: Value) {
        let _ = self.out.send(message);
    }

    /// A way to send from another thread, as `send` does.
    pub fn sender(&self) -> Sender<Value> {
        self.out.clone()
    }

    /// Calls `wake` from the connection's thread whenever something comes
    /// in, so it needn't wait to be looked for. Only the first is kept.
    pub fn on_incoming(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.wake.set(Box::new(wake));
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
    /// The server is there but can't take it now (over its limit, or
    /// failing): longer waits, or everybody's tries keep it down.
    Busy(String),
    /// Don't: it's over.
    Done,
}

/// What still goes, of the messages sent while there was no connection: only
/// the newest `state`, and nothing that was about the moment it was pressed
/// in (a skip, a pause, a drag), in a Party or as a Tonearm Connect command.
fn after_reconnect(queued: Vec<Value>) -> Vec<Value> {
    let newest = queued.iter().rposition(|m| m["type"] == "state");
    let late = |m: &Value| {
        let kind = m["type"].as_str().unwrap_or_default();
        let asked = if kind == "command" { m["command"].as_str().unwrap_or_default() } else { kind };
        matches!(asked, "next" | "previous" | "seek" | "play" | "pause") || matches!(kind, "move" | "play_item")
    };
    queued
        .into_iter()
        .enumerate()
        .filter(|(at, m)| if m["type"] == "state" { Some(*at) == newest } else { !late(m) })
        .map(|(_, m)| m)
        .collect()
}

/// What lasts from one connection to the next.
struct Kept {
    /// The latest of each `Options::resend` type sent.
    resend: Vec<(String, Value)>,
    /// Sent while there was no connection, and still to go.
    waiting: VecDeque<Value>,
    /// Cleared for good when the server turns out not to know time requests.
    timing: bool,
}

fn run(options: Options, outgoing: Receiver<Value>, incoming: Inbox, stop: Arc<AtomicBool>, clock: Arc<Timing>) {
    let mut wait = Duration::from_secs(1);
    let mut kept = Kept { resend: Vec::new(), waiting: VecDeque::new(), timing: true };
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        if !first {
            incoming.put(Incoming::Reconnecting);
        }
        first = false;
        let started = Instant::now();
        let (why, most) = match connection(&options, &outgoing, &incoming, &stop, &mut kept, &clock) {
            Stop::Done => return,
            // Not long at most: a phone back on the network should be back
            // in the Party soon, and a try with no network fails at once.
            Stop::Retry(why) => (why, Duration::from_secs(15)),
            Stop::Busy(why) => (why, Duration::from_secs(300)),
        };
        eprintln!("{}: connection dropped ({why})", options.name);
        // A connection that lasted a while starts the waits over.
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        wait = wait.min(most);
        // Up to a quarter longer, so devices dropped together don't all come
        // back together.
        let until = Instant::now() + wait + wait.mul_f32(account::chance() * 0.25);
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
        wait *= 2;
    }
}

/// Reads wait only briefly for a while, so what is sent next goes at once.
fn keep_busy(socket: &tungstenite::WebSocket<Stream>, until: &mut Option<Instant>) {
    if until.is_none() {
        let _ = socket.get_ref().tcp().set_read_timeout(Some(READ_WAIT_BUSY));
    }
    *until = Some(Instant::now() + BUSY_FOR);
}

/// One connection, until it drops or is over.
fn connection(
    options: &Options,
    outgoing: &Receiver<Value>,
    incoming: &Inbox,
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
                incoming.put(Incoming::Refused(status));
                return Stop::Done;
            }
            return Stop::Busy(format!("the server answered {status}"));
        }
        Err(e) => return Stop::Retry(e.to_string()),
    };
    // Short reads from here, so sending isn't held up waiting for messages.
    let _ = socket.get_ref().tcp().set_read_timeout(Some(READ_WAIT));
    let mut busy_until: Option<Instant> = None;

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
    let queued: Vec<Value> = kept.waiting.drain(..).chain(outgoing.try_iter()).collect();
    kept.waiting = after_reconnect(queued).into();
    let mut pinged = Instant::now();
    // When anything last came in. The server answers every ping, so a
    // connection that stays quiet well past one is gone.
    let mut heard = Instant::now();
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
            match kept.waiting.pop_front().map_or_else(|| outgoing.try_recv(), Ok) {
                Ok(message) => {
                    let kind = message["type"].as_str().unwrap_or_default().to_string();
                    if options.resend.contains(&kind.as_str()) {
                        kept.resend.retain(|(k, _)| *k != kind);
                        kept.resend.push((kind, message.clone()));
                    }
                    if let Err(e) = send(&mut socket, &message) {
                        return Stop::Retry(e);
                    }
                    if is_exchange(&message) {
                        keep_busy(&socket, &mut busy_until);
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
        if pinged.elapsed() > PING_EVERY {
            pinged = Instant::now();
            if let Err(e) = socket.send(tungstenite::Message::text("ping")) {
                return Stop::Retry(e.to_string());
            }
        }
        if heard.elapsed() > QUIET_LIMIT {
            return Stop::Retry("nothing heard back".into());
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
        if busy_until.is_some_and(|until| Instant::now() > until) {
            busy_until = None;
            let _ = socket.get_ref().tcp().set_read_timeout(Some(READ_WAIT));
        }
        let read = socket.read();
        if read.is_ok() {
            heard = Instant::now();
        }
        match read {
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
                if is_exchange(&v) {
                    keep_busy(&socket, &mut busy_until);
                }
                let over = v["type"].as_str().is_some_and(|t| options.ends.contains(&t));
                incoming.put(Incoming::Message(v));
                if over {
                    return Stop::Done;
                }
            }
            Ok(tungstenite::Message::Close(frame)) => {
                if frame.as_ref().is_some_and(|f| u16::from(f.code) == 4001) {
                    incoming.put(Incoming::Removed);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn only_what_still_counts_goes_after_a_reconnect() {
        let queued = vec![
            json!({"type": "state", "state": 1}),
            json!({"type": "next"}),
            json!({"type": "add", "item": "a"}),
            json!({"type": "next"}),
            json!({"type": "previous"}),
            json!({"type": "seek", "ms": 1}),
            json!({"type": "play"}),
            json!({"type": "pause"}),
            json!({"type": "move", "from": 0, "to": 1}),
            json!({"type": "play_item", "item": "b"}),
            json!({"type": "vote", "video_id": "a"}),
            json!({"type": "state", "state": 2}),
            json!({"type": "add", "item": "b"}),
            json!({"type": "leave"}),
        ];
        let left = [
            json!({"type": "add", "item": "a"}),
            json!({"type": "vote", "video_id": "a"}),
            json!({"type": "state", "state": 2}),
            json!({"type": "add", "item": "b"}),
            json!({"type": "leave"}),
        ];
        assert_eq!(after_reconnect(queued), left);
        assert!(after_reconnect(Vec::new()).is_empty());
    }

    #[test]
    fn a_remotes_late_skips_go_and_the_rest_stays() {
        let command = |name: &str| json!({"type": "command", "to": "d1", "command": name, "args": {}});
        let queued = vec![command("next"), command("next"), command("add"), command("volume"), json!({"type": "party", "party": null})];
        let left = [command("add"), command("volume"), json!({"type": "party", "party": null})];
        assert_eq!(after_reconnect(queued), left);
    }

    /// A phone that lost its signal sees no error: its connection just goes
    /// quiet. A server that accepts and then never answers is that, and the
    /// socket must give up on it and connect again. Takes about 30 s, and
    /// points the account server at this test's own, so it runs on its own:
    /// `cargo test -p tonearm-core -- --ignored a_quiet_connection`.
    #[test]
    #[ignore]
    fn a_quiet_connection_is_opened_again() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::env::set_var("TONEARM_ACCOUNT_SERVER", format!("http://127.0.0.1:{port}"));
        let (accepted, connections) = mpsc::channel();
        thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // Accepted, then silent for good: no pong, nothing.
                if let Ok(socket) = tungstenite::accept(stream) {
                    held.push(socket);
                    let _ = accepted.send(Instant::now());
                }
            }
        });
        let socket = Socket::open(Options {
            path: "/v1/test/live".into(),
            token: "t".into(),
            name: "test",
            hello: None,
            resend: &[],
            ends: &[],
        });
        let first = connections.recv_timeout(Duration::from_secs(10)).expect("never connected");
        let mut reconnecting = false;
        let until = Instant::now() + QUIET_LIMIT + Duration::from_secs(10);
        while Instant::now() < until && !reconnecting {
            reconnecting = matches!(socket.next(Duration::from_millis(200)), Some(Incoming::Reconnecting));
        }
        assert!(reconnecting, "a silent connection was never given up on");
        let second = connections.recv_timeout(Duration::from_secs(10)).expect("never connected again");
        let gap = second - first;
        assert!(gap >= QUIET_LIMIT && gap < QUIET_LIMIT + Duration::from_secs(5), "reconnected after {gap:?}");
    }
}
