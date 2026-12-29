//! The VNC bridge for plugin panels (phase P7c), ported from `src/main/panel/vnc.ts:19-59` and the
//! `panel:vnc:start|stop` handlers of `src/main/panel/ipc.ts:127-133`.
//!
//! A plugin panel lives in a WebView and cannot open a raw TCP socket, while the VNC server of the
//! victim lives inside a VM behind an SSH tunnel: the local end of that tunnel is
//! `127.0.0.1:<port>`. The bridge exposes a loopback WebSocket and pipes its binary messages to that
//! TCP port:
//!
//! ```text
//! panel  --ws://127.0.0.1:<listener>/?token=<hex>-->  bridge  --tcp-->  127.0.0.1:<port>
//! ```
//!
//! * The listener binds `127.0.0.1:0` (an ephemeral port, as the legacy `WebSocketServer`), so
//!   nothing is reachable from another host and no fixed port is ever taken.
//! * The token is [`TOKEN_BYTES`] random bytes from the kernel, lowercase hex. It travels only in
//!   the `?token=` query of the URL returned to the caller, and the handshake rejects every request
//!   whose query does not carry it. The value is never printed, never logged and never returned on
//!   its own.
//! * The target port is validated (`1024..=65535`, as the legacy clamp); `0` is refused instead of
//!   silently becoming 5900, because a typo in a panel must be an error and not a connection to
//!   whatever happens to listen there.
//! * One thread per accepted connection pumps both directions. The handshake is blocking with a
//!   [`HANDSHAKE_TIMEOUT`]; after it both sockets get a [`POLL`] read timeout so one thread can
//!   serve both directions and notice a stop, and a [`WRITE_TIMEOUT`] so a stalled peer cannot hold
//!   the thread for ever. Text frames are forwarded as their UTF-8 bytes (the legacy wrote whatever
//!   `ws` handed it); control frames are handled by `tungstenite`.
//! * [`Vnc::stop`] sets the shutdown flag, shuts every tracked socket down (which unblocks a read or
//!   a handshake in flight), joins the listener and then the connection threads: when it returns,
//!   the port is closed and no bridge thread is left.
//!
//! ## Posts
//!
//! ```text
//! plugin.panel.vnc.start { pluginId, port }  -> { url, port }
//! plugin.panel.vnc.stop  { pluginId }        -> { stopped }
//! ```
//!
//! Both live in [`super::panel`] (dispatched there, answered with `plugin.panel.reply` and
//! `op: vnc.start|vnc.stop`) because they belong to the panel protocol; this module only owns the
//! sockets. The plugin must be installed and enabled for a start, so an unknown id cannot make the
//! host open a listener.
//!
//! A second start for the same plugin with the same port reuses the live bridge; with another port
//! it closes the old one and starts a new one (the legacy retargeted the live bridge, which would
//! silently move every open session to another port; this module never retargets).
//!
//! Blocking: a start binds and spawns; a stop waits for the threads (tens of milliseconds). The
//! panel post runs both on its own worker thread.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ada_domain::PluginId;
use serde::Serialize;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;
use tungstenite::{Message, WebSocket, accept_hdr};

/// The lowest port the legacy accepted (`src/main/panel/vnc.ts:52`); below it is a privileged port.
pub const MIN_PORT: u16 = 1024;
/// The highest port a `u16` can name; the legacy clamped to it.
pub const MAX_PORT: u16 = 65535;
/// How long a client gets to finish the WebSocket handshake before the thread gives up.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The read timeout of the two sockets once the pipe runs: how often a stop is noticed.
pub const POLL: Duration = Duration::from_millis(5);
/// How long one write may block on a peer that stopped reading.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the listener waits before checking the shutdown flag again.
pub const ACCEPT_POLL: Duration = Duration::from_millis(10);
/// How long `start` waits for the loopback TCP connect to the VNC port.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Read buffer of one direction; a VNC frame larger than this arrives in several reads.
pub const BUFFER: usize = 32 * 1024;
/// Random bytes of the token (legacy `randomBytes(16)`).
pub const TOKEN_BYTES: usize = 16;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Failures of the VNC bridge. None carries the token, and none panics on a bad post.
#[derive(Debug, thiserror::Error)]
pub enum VncError {
    #[error("the VNC port {value} is not between {MIN_PORT} and {MAX_PORT}")]
    InvalidPort { value: u32 },
    #[error("the VNC bridge cannot listen on 127.0.0.1: {0}")]
    Bind(#[source] io::Error),
    #[error("the VNC bridge cannot read its token: {0}")]
    Token(String),
    #[error("the VNC bridge thread could not start: {0}")]
    Thread(#[source] io::Error),
}

/// What a start reports: the URL the panel dials and the listener port it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// `ws://127.0.0.1:<port>/?token=<hex>`; the token travels only here.
    pub url: String,
    /// The ephemeral port the bridge listens on.
    pub port: u16,
}

/// `{ url, port }` for a listener port and its token.
fn status_of(port: u16, token: &str) -> Status {
    Status {
        url: format!("ws://127.0.0.1:{port}/?token={token}"),
        port,
    }
}

/// The target port, or the typed refusal. `0` is not "pick one": it is a port nobody can name.
pub fn validate_port(value: u32) -> Result<u16, VncError> {
    if !(u32::from(MIN_PORT)..=u32::from(MAX_PORT)).contains(&value) {
        return Err(VncError::InvalidPort { value });
    }
    Ok(value as u16)
}

/// The token of one accepted connection, out of the request query. The comparison walks every byte
/// of both values, so the time taken says nothing about how much of a guessed token was right.
fn token_matches(expected: &str, query: Option<&str>) -> bool {
    let Some(found) = query.and_then(|query| {
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "token").then_some(value)
        })
    }) else {
        return false;
    };
    constant_time_eq(expected.as_bytes(), found.as_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// The handshake answer for a request without the right token. `tungstenite` writes it and closes.
fn forbidden() -> ErrorResponse {
    let mut response: ErrorResponse = ErrorResponse::new(Some("Forbidden".to_owned()));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response
}

/// Everything one live bridge shares with its threads.
struct Shared {
    /// The loopback VNC port every connection dials.
    target: u16,
    token: String,
    shutdown: AtomicBool,
    /// Ids of the tracked sockets, so a connection thread can remove its own on exit.
    next_id: AtomicU64,
    /// Clones of every accepted socket: shutting one down unblocks its read or its handshake.
    sockets: Mutex<HashMap<u64, TcpStream>>,
    /// Listener and connection threads, joined by a stop.
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Shared {
    fn new(target: u16, token: String) -> Self {
        Self {
            target,
            token,
            shutdown: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            sockets: Mutex::default(),
            threads: Mutex::default(),
        }
    }

    /// Registers a socket for shutdown and returns its id. `0` is never handed out.
    fn track(&self, socket: TcpStream) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        locked(&self.sockets).insert(id, socket);
        id
    }

    fn release(&self, id: u64) {
        locked(&self.sockets).remove(&id);
    }

    fn stopped(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    fn add_thread(&self, handle: JoinHandle<()>) {
        locked(&self.threads).push(handle);
    }

    /// Closes every tracked socket and joins every thread. Called once, by a stop.
    fn join(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Shutting a socket down makes a blocking read or handshake return at once, whatever the
        // timeout would have been.
        let sockets: Vec<TcpStream> = locked(&self.sockets).drain().map(|(_, s)| s).collect();
        for socket in &sockets {
            let _ = socket.shutdown(Shutdown::Both);
        }
        drop(sockets);
        let threads: Vec<JoinHandle<()>> = locked(&self.threads).drain(..).collect();
        for handle in threads {
            let _ = handle.join();
        }
    }
}

/// One live bridge: the listener port and what its threads share.
struct Bridge {
    port: u16,
    shared: Arc<Shared>,
}

impl Bridge {
    fn status(&self) -> Status {
        status_of(self.port, &self.shared.token)
    }

    fn stop(self) {
        self.shared.join();
    }
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("port", &self.port)
            .field("target", &self.shared.target)
            .finish_non_exhaustive()
    }
}

/// Every VNC bridge of the app, one per plugin id. Cheap to clone behind an `Arc`; the last
/// reference dropped closes every listener.
#[derive(Debug, Default)]
pub struct Vnc {
    slots: Mutex<HashMap<PluginId, Bridge>>,
}

impl Vnc {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts (or reuses) the plugin's bridge and returns the URL its panel dials. Blocks on the
    /// bind and, when another port replaces a live bridge, on that bridge's threads.
    pub fn start(&self, id: &PluginId, port: u16) -> Result<Status, VncError> {
        let target = validate_port(u32::from(port))?;
        let mut slots = locked(&self.slots);
        if let Some(bridge) = slots.get(id) {
            if bridge.shared.target == target {
                return Ok(bridge.status());
            }
        }
        if let Some(previous) = slots.remove(id) {
            previous.stop();
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(VncError::Bind)?;
        listener.set_nonblocking(true).map_err(VncError::Bind)?;
        let port = listener
            .local_addr()
            .map_err(VncError::Bind)?
            .port();
        // The same kernel source the settings server uses; its error names the read, never a token.
        let token = super::server::token_hex().map_err(|error| VncError::Token(error.to_string()))?;
        let shared = Arc::new(Shared::new(target, token));
        let serving = shared.clone();
        let spawned = thread::Builder::new()
            .name("ada-plugin-vnc".into())
            .spawn(move || serve(listener, serving))
            .map_err(VncError::Thread)?;
        shared.add_thread(spawned);
        let bridge = Bridge {
            port,
            shared: shared.clone(),
        };
        let status = bridge.status();
        slots.insert(id.clone(), bridge);
        Ok(status)
    }

    /// Closes one plugin's bridge and waits for its threads. `true` when one was running.
    pub fn stop(&self, id: &PluginId) -> bool {
        let bridge = locked(&self.slots).remove(id);
        let running = bridge.is_some();
        if let Some(bridge) = bridge {
            bridge.stop();
        }
        running
    }

    /// The live bridge of one plugin; never starts one.
    pub fn status(&self, id: &PluginId) -> Option<Status> {
        locked(&self.slots).get(id).map(Bridge::status)
    }

    pub fn is_running(&self, id: &PluginId) -> bool {
        locked(&self.slots).contains_key(id)
    }

    /// Closes every bridge. The app keeps working: the next start listens again.
    pub fn stop_all(&self) {
        let bridges: Vec<Bridge> = locked(&self.slots).drain().map(|(_, bridge)| bridge).collect();
        for bridge in bridges {
            bridge.stop();
        }
    }
}

impl Drop for Vnc {
    /// The shell closing is the last owner letting go: no listener outlives it.
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Accepts connections until the shutdown flag is set. Non-blocking so the flag is checked every
/// [`ACCEPT_POLL`] even with no client.
fn serve(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stopped() {
        match listener.accept() {
            Ok((stream, _)) => {
                let Ok(tracked) = stream.try_clone() else {
                    continue;
                };
                let socket_id = shared.track(tracked);
                let connection = shared.clone();
                let spawned = thread::Builder::new()
                    .name("ada-plugin-vnc-conn".into())
                    .spawn(move || {
                        let _ = pipe(stream, &connection);
                        connection.release(socket_id);
                    });
                match spawned {
                    Ok(handle) => shared.add_thread(handle),
                    Err(_) => shared.release(socket_id),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            // The listener is gone (a stop shut it down): nothing left to serve.
            Err(_) => break,
        }
    }
}

/// One accepted connection: the handshake, then both directions until either side closes.
fn pipe(stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let token = shared.token.clone();
    // A wrong token is refused during the handshake, before the TCP connection to the VNC port is
    // ever opened: an unauthenticated client cannot make the host dial anything.
    let accepted = accept_hdr(stream, move |request: &Request, response: Response| {
        if token_matches(&token, request.uri().query()) {
            Ok(response)
        } else {
            Err(forbidden())
        }
    });
    let Ok(mut socket) = accepted else {
        return Ok(());
    };
    socket.get_mut().set_read_timeout(Some(POLL))?;
    socket.get_mut().set_write_timeout(Some(WRITE_TIMEOUT))?;
    let _ = socket.get_mut().set_nodelay(true);
    let target = SocketAddr::from((Ipv4Addr::LOCALHOST, shared.target));
    let Ok(mut tcp) = TcpStream::connect_timeout(&target, CONNECT_TIMEOUT) else {
        // The VNC port is not listening: the panel sees its socket close, nothing is invented.
        let _ = socket.close(None);
        return Ok(());
    };
    tcp.set_read_timeout(Some(POLL))?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let _ = tcp.set_nodelay(true);
    pump(&mut socket, &mut tcp, shared);
    let _ = socket.close(None);
    let _ = tcp.shutdown(Shutdown::Both);
    let _ = socket.get_ref().shutdown(Shutdown::Both);
    Ok(())
}

/// True for the errors a timeout-driven loop retries: neither socket had anything yet.
fn idle(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// Moves bytes both ways until a side closes or a stop arrives. The two reads carry a [`POLL`]
/// timeout, so an idle connection sleeps in the kernel instead of spinning and a stop is noticed on
/// the next turn of the loop.
fn pump(socket: &mut WebSocket<TcpStream>, tcp: &mut TcpStream, shared: &Shared) {
    let mut buffer = [0u8; BUFFER];
    loop {
        if shared.stopped() {
            return;
        }
        if !read_websocket(socket, tcp) {
            return;
        }
        if !forward_tcp(tcp, socket, &mut buffer) {
            return;
        }
    }
}

/// Reads one WebSocket message and writes it to the VNC socket. `false` closes the pipe; a read
/// timeout is not a close and lets the other direction run.
fn read_websocket(socket: &mut WebSocket<TcpStream>, tcp: &mut TcpStream) -> bool {
    match socket.read() {
        Ok(Message::Binary(bytes)) => tcp.write_all(&bytes).is_ok(),
        Ok(Message::Text(text)) => tcp.write_all(text.as_bytes()).is_ok(),
        Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => true,
        Ok(Message::Close(_)) => false,
        Err(tungstenite::Error::Io(error)) if idle(&error) => true,
        Err(_) => false,
    }
}

/// Reads whatever the VNC socket has and sends it as binary. `false` closes the pipe.
fn forward_tcp(tcp: &mut TcpStream, socket: &mut WebSocket<TcpStream>, buffer: &mut [u8]) -> bool {
    match tcp.read(buffer) {
        Ok(0) => false,
        Ok(read) => socket.send(Message::binary(buffer[..read].to_vec())).is_ok(),
        Err(error) if idle(&error) => true,
        Err(_) => false,
    }
}
