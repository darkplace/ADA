//! The single-instance channel: one Unix socket per data directory, independent of the tray.
//!
//! The launcher's `--open` / `--quit` and a second launch all used to travel through the session
//! bus, on the control object the tray thread published. Without a panel there is no watcher, and
//! a tray that never connected left the running app with no way in: `--quit` printed "no running
//! instance answered" and the window stayed. This module is the replacement, and it needs nothing
//! but the filesystem: the first process of a data directory creates `<dataDir>/instance.sock` and
//! answers there; any later launch opens the socket, sends one request line, waits for the `ok`
//! the listener writes once the request is queued on the main thread, and exits.
//!
//! * `open` — show the window and give it the keyboard (a second launch sends this, so launching
//!   ADA again never builds a second shell).
//! * `quit` — end the app through the same path the tray's Quit takes.
//!
//! Protocol: the client writes `open\n` or `quit\n`, shuts its write side down and reads `ok`. An
//! unknown line is answered with `unknown` and sends nothing. Both sides time out after two
//! seconds, so a wedged peer can neither hold the listener's accept loop nor the launcher.
//!
//! Ownership: [`claim`] binds the socket, and binding is what makes a process the owner. A socket
//! file left behind by a crash is not an instance: when the bind fails with `AddrInUse` and the
//! connect that follows is refused, the stale file is removed and the bind retried. A process that
//! loses the race at start-up forwards `open` to the winner and exits, like Electron's
//! `requestSingleInstanceLock`.
//!
//! The socket lives in the data directory, which the store already keeps private to the user, so
//! the channel has the same permission as the database next to it and no bus daemon is involved.
//!
//! Elevation: on Windows the channel is a loopback TCP listener authenticated by the private
//! descriptor token, so a filtered (non-elevated) and an elevated process of the same user reach
//! each other: the private DACL grants the user SID present in both tokens, loopback is not
//! blocked by UIPI and the token authenticates the client. A launch that can connect forwards
//! `open`/`quit`; a descriptor that cannot be read (another user, permission denied) or a
//! connection that fails for a reason other than refused is treated as a live/substantially
//! incompatible primary: the launch exits with a literal error without deleting the descriptor
//! and without starting another shell. Only a refused connection (dead owner) cleans the orphan
//! descriptor and retries the bind, as before.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::str;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::platform::ipc::{IpcListener, IpcStream};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// The socket's file name inside the data directory.
pub const SOCKET: &str = "instance.sock";

/// The request that shows the window (`--open`, and the second launch of the app).
pub const OPEN: &str = "open";

/// The request that ends the app (`--quit`).
pub const QUIT: &str = "quit";

/// What the listener answers once the request is queued for the main thread.
const ACK: &str = "ok";

/// How long either side waits for the other. A launcher never hangs behind a wedged app.
const TIMEOUT: Duration = Duration::from_secs(2);

/// How often the accept loop looks at the stop flag.
const TICK: Duration = Duration::from_millis(50);

/// One request from another launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    Open,
    Quit,
}

impl Message {
    /// The request line (without the newline).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => OPEN,
            Self::Quit => QUIT,
        }
    }

    /// The request a line stands for; `None` for anything else.
    pub fn parse(line: &str) -> Option<Self> {
        match line.trim() {
            OPEN => Some(Self::Open),
            QUIT => Some(Self::Quit),
            _ => None,
        }
    }

    /// The window lifecycle actions a request asks for: a second launch (`Open`) brings the
    /// window back through the views (`ada.window.action`: show then focus); `Quit` ends the app
    /// and touches no window.
    pub fn window_actions(self) -> &'static [crate::window::Action] {
        match self {
            Self::Open => crate::window::Action::RESTORE,
            Self::Quit => &[],
        }
    }
}

/// The socket of the instance owning `data_dir`.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET)
}

/// What this process got when it asked for the socket.
pub enum Claim {
    /// This process owns the data directory: the listener keeps the socket answering and
    /// `messages` carries what other launches send.
    Primary(Channel),
    /// Another instance owns it and already answered; this launch has nothing left to do.
    Secondary,
    /// The path already exists and belongs to a primary this launch cannot reach or cannot use
    /// (unreadable/corrupt descriptor, connection timeout, permission or incompatible context).
    /// The desk is not ours to remove: the launch must exit with this literal error instead of
    /// starting another shell or deleting the primary's descriptor.
    Unreachable(String),
    /// No channel (the path could not be bound). The app runs, and only the bus can reach it.
    Unavailable(String),
}

/// The owner's two halves: the queue the shell drains and the listener that must outlive it.
pub struct Channel {
    messages: UnboundedReceiver<Message>,
    listener: Listener,
}

impl Channel {
    /// The queue the shell drains, and the listener the shell keeps so the socket stays bound.
    pub fn split(self) -> (UnboundedReceiver<Message>, Listener) {
        (self.messages, self.listener)
    }
}

/// Binds the socket for `data_dir`, or forwards `open` to the instance that already owns it.
///
/// The order is what makes the second launch safe: binding comes first, so two processes starting
/// at once elect one owner, and the loser becomes a client of the winner instead of a second app.
pub fn claim(data_dir: &Path) -> Claim {
    match listen(data_dir) {
        Ok((listener, messages)) => Claim::Primary(Channel {
            messages,
            listener,
        }),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            match try_send(data_dir, Message::Open) {
                Attempt::Acked => return Claim::Secondary,
                // It accepted the connection, so an instance is there even if it did not answer:
                // its socket is not ours to remove, and a second shell is not the answer.
                Attempt::Silent => {
                    eprintln!("ADA: an instance owns this data directory and did not answer");
                    return Claim::Secondary;
                }
                // The descriptor may belong to a live primary we cannot read or reach; it is not
                // ours to delete, and a second shell must not start.
                Attempt::Unreachable(reason) => {
                    eprintln!(
                        "ADA: instance descriptor is unreachable or incompatible; refusing to start a second shell or remove it: {reason}"
                    );
                    return Claim::Unreachable(reason);
                }
                // Nothing listens on a file that still exists: the previous owner died without
                // cleaning up. The file is not an instance, so it goes and the bind is retried.
                Attempt::Refused => {}
            }
            let path = socket_path(data_dir);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Claim::Unavailable(format!("{}: {error}", path.display()));
                }
            }
            match listen(data_dir) {
                Ok((listener, messages)) => Claim::Primary(Channel {
                    messages,
                    listener,
                }),
                Err(error) => Claim::Unavailable(format!("{}: {error}", path.display())),
            }
        }
        Err(error) => Claim::Unavailable(format!(
            "{}: {error}",
            socket_path(data_dir).display()
        )),
    }
}

/// Sends one request to the instance owning `data_dir`. `true` only when it answered `ok`, which
/// it does after queueing the request for its main thread.
///
/// Quiet on purpose: the usual launch asks a data directory nobody owns yet, and an empty socket
/// is not news. The callers that do expect an answer — `--quit` and `--open` — say so.
pub fn send(data_dir: &Path, message: Message) -> bool {
    matches!(try_send(data_dir, message), Attempt::Acked)
}

/// What one attempt at the socket came to, which is what tells a stale file from a live instance.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Attempt {
    /// The instance queued the request and said so.
    Acked,
    /// Something accepted the connection and never answered: not a file to clean up.
    Silent,
    /// Nothing is listening on the path.
    Refused,
    /// The descriptor could not be read/parsed or the connection failed for a reason other than
    /// refused: a live or incompatible primary whose descriptor must stay untouched.
    Unreachable(String),
}

/// Only a refused/missing connection proves the previous owner is gone. Any other failure
/// (permission, corrupt descriptor, timeout, network policy) leaves the descriptor untouched.
fn connect_failure(error: &io::Error, path: &Path) -> Attempt {
    match error.kind() {
        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound => Attempt::Refused,
        _ => Attempt::Unreachable(format!("{}: {error}", path.display())),
    }
}

fn try_send(data_dir: &Path, message: Message) -> Attempt {
    let path = socket_path(data_dir);
    let mut stream = match IpcStream::connect(&path) {
        Ok(stream) => stream,
        Err(error) => return connect_failure(&error, &path),
    };
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    if stream
        .write_all(format!("{}\n", message.as_str()).as_bytes())
        .is_err()
    {
        return Attempt::Silent;
    }
    let _ = stream.shutdown(Shutdown::Write);
    let mut answer = [0u8; 16];
    match stream.read(&mut answer) {
        Ok(read) if &answer[..read] == ACK.as_bytes() => Attempt::Acked,
        _ => Attempt::Silent,
    }
}

/// Binds the socket and starts the thread that answers on it.
fn listen(data_dir: &Path) -> std::io::Result<(Listener, UnboundedReceiver<Message>)> {
    let path = socket_path(data_dir);
    let socket = IpcListener::bind(&path)?;
    let (sender, messages) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("ada-instance".into())
        .spawn({
            let stop = stop.clone();
            move || serve(socket, sender, stop)
        })
        .map_err(|error| {
            let _ = std::fs::remove_file(&path);
            std::io::Error::other(format!("the instance thread could not be created: {error}"))
        })?;
    #[cfg(target_os = "windows")]
    eprintln!(
        "ADA: instance context elevated={} integrity={:?}",
        crate::platform::winapi::is_process_elevated(),
        crate::platform::winapi::process_integrity_level()
    );
    eprintln!("ADA: instance socket {}", path.display());
    Ok((
        Listener {
            path,
            stop,
            thread: Some(thread),
        },
        messages,
    ))
}

/// The owner's socket: the thread answering on it, stopped before the process ends.
pub struct Listener {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    /// Signals the thread, waits for it and removes the file, so a restart is not a stale socket
    /// and another instance can claim the data directory at once. [`Drop`] calls it too, for a
    /// listener that is only dropped.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Only the owner removes it: a file another instance replaced meanwhile is not ours.
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("ADA: instance socket not removed: {error}");
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Accepts and answers until the listener is dropped. One request per connection, handled inline:
/// the client writes a 5-byte line and waits, so nothing here can block for long (both directions
/// time out).
fn serve(socket: IpcListener, sender: UnboundedSender<Message>, stop: Arc<AtomicBool>) {
    if let Err(error) = socket.set_nonblocking(true) {
        eprintln!("ADA: instance socket: {error}");
        return;
    }
    while !stop.load(Ordering::Relaxed) {
        match socket.accept() {
            Ok(stream) => answer(stream, &sender),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(TICK);
            }
            Err(error) => {
                eprintln!("ADA: instance socket: {error}");
                std::thread::sleep(TICK);
            }
        }
    }
}

fn answer(mut stream: IpcStream, sender: &UnboundedSender<Message>) {
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let line = match stream.read_request(64) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("ADA: instance request not read: {error}");
            return;
        }
    };
    let request = str::from_utf8(&line).unwrap_or("");
    let Some(message) = Message::parse(request) else {
        let _ = stream.write_all(b"unknown");
        return;
    };
    // The ack is the promise: queued for the main thread, which is where the window is.
    if sender.unbounded_send(message).is_ok() {
        let _ = stream.write_all(ACK.as_bytes());
    }
}

