//! The Terminal panel's backend: one shell per task session on a real PTY (blank id -> `dock`).
//!
//! * `ada.terminal.start {taskId}` opens a PTY and starts the user's login shell (or `/bin/sh`) in
//!   the process directory as an interactive login shell (`-l -i`). On Linux it goes through the
//!   resolved `setsid --ctty`, so it leads its own session and process group (pid == pgid) and owns
//!   the PTY as controlling terminal (the crate forbids `unsafe`, which rules out `pre_exec`). On
//!   macOS there is no `setsid(1)` with `--ctty`: the shell runs under `/usr/bin/script -q /dev/null
//!   <shell> -l -i` connected to the PTY slave, so `script(1)` allocates an inner PTY and makes it
//!   the shell's real controlling terminal; zsh job control (`setopt monitor`), `.zshrc`,
//!   oh-my-zsh and p10k start cleanly. Input/output and resize still flow through the outer PTY
//!   master, and stopping kills the whole process tree (`ps`) as well. Limitation: if the BSD
//!   `script(1)` does not relay a later outer `TIOCSWINSZ` to its inner PTY, the shell keeps its
//!   initial size; stream output still works. On Windows the session runs inside a real ConPTY
//!   pseudo console (`CreatePseudoConsole`, a kill-on-close job object, `ResizePseudoConsole` and
//!   real exit code); a Windows without ConPTY (older than 10 version 1809) returns an honest
//!   unsupported error instead of a fixed-path failure. Other systems return a clear unsupported
//!   error too.
//! * `ada.terminal.input {taskId, data}` writes to the PTY, `ada.terminal.resize {taskId, cols, rows}`
//!   resizes the PTY (`TIOCSWINSZ`), `ada.terminal.stop {taskId}` kills the process group, and
//!   `ada.terminal.clear` / `ada.terminal.rect` are accepted as no-ops.
//! * Events: `ada.terminal.started`, `ada.terminal.data {taskId, session, data}` (coalesced chunks of
//!   at most [`MAX_CHUNK`] bytes), `ada.terminal.exit {taskId, session, code}` and
//!   `ada.terminal.error {taskId, error}`. `session` is the shell's pid, so a late event of a
//!   stopped shell is never taken for the new one.
//!
//! Three threads per session, none of them the UI thread: a reader (PTY to a bounded channel, so a
//! flood backs up into the kernel's PTY buffer instead of memory), an emitter (coalesces, watches
//! the child, emits the exit) and a writer (input never blocks the engine thread). The NSH `<Terminal>`
//! element in the views renders the stream.
//! QA: `ADA_TERMINAL_CMD` (debug only) writes its exact bytes once into the first PTY
//! started by this host. The caller includes Enter (`\r`); release ignores it.
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
#[cfg(not(target_os = "windows"))]
use std::fs::File;
#[cfg(not(target_os = "windows"))]
use std::process::Child;
#[cfg(any(unix, target_os = "windows"))]
use std::process::{Command, Stdio};

use serde::Deserialize;
use serde_json::{Value, json};

/// Optional trace with relative time; never logs input or output text.
pub(crate) fn trace(stage: &str) {
    if std::env::var_os("ADA_TERMINAL_TRACE").is_some() {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let elapsed = EPOCH.get_or_init(std::time::Instant::now).elapsed();
        eprintln!("ADA_TERMINAL +{}us {:?} {stage}", elapsed.as_micros(), std::thread::current().id());
    }
}

pub const START: &str = "ada.terminal.start";
pub const INPUT: &str = "ada.terminal.input";
pub const STOP: &str = "ada.terminal.stop";
pub const RESIZE: &str = "ada.terminal.resize";
pub const STARTED: &str = "ada.terminal.started";
pub const DATA: &str = "ada.terminal.data";
pub const EXIT: &str = "ada.terminal.exit";
pub const ERROR: &str = "ada.terminal.error";
pub const ACTIVE: &str = "ada.terminal.active";
pub const RECT: &str = "ada.terminal.rect";
pub const CLEAR: &str = "ada.terminal.clear";

/// Largest output chunk sent to the views in one event.
const MAX_CHUNK: usize = 32 * 1024;
/// Output arriving within this window of the first byte goes out as one event.
const COALESCE: Duration = Duration::from_millis(25);
/// Largest input accepted in one post.
const MAX_INPUT: usize = 16 * 1024;
/// The size a shell starts at when no panel has been measured yet: a real terminal's default, so
/// the file prompt is never a one-column paragraph that later resizing cannot unwrap.
const COLS: u16 = 80;
const ROWS: u16 = 24;

pub(crate) type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskPost {
    #[serde(default, rename = "taskId")]
    task_id: String,
    #[serde(default)]
    data: String,
    #[serde(default)]
    cols: Option<f64>,
    #[serde(default)]
    rows: Option<f64>,
}

/// Session key for a post: a blank taskId falls back to the dock; otherwise the taskId is used
/// as-is (truncated to 64 characters so a malformed payload cannot grow the key unbounded).
fn task_session_id(raw: &str) -> String {
    if raw.trim().is_empty() {
        "dock".to_owned()
    } else {
        raw.chars().take(64).collect()
    }
}

struct Session {
    pid: u32,
    input: SyncSender<Vec<u8>>,
    #[cfg(not(target_os = "windows"))]
    master: File,
    #[cfg(target_os = "windows")]
    control: Arc<crate::platform::pty::ConPtyControl>,
    #[cfg(target_os = "windows")]
    emit: Emit,
}

type Sessions = Arc<Mutex<HashMap<String, Session>>>;

pub(crate) struct TerminalHost {
    sessions: Sessions,
    sizes: Mutex<HashMap<String, (u16, u16)>>,
    qa_command: Mutex<Option<Vec<u8>>>,
}

impl TerminalHost {
    pub(crate) fn new(_database_path: PathBuf) -> Self {
        Self {
            sessions: Arc::default(),
            sizes: Mutex::default(),
            qa_command: Mutex::new(crate::overrides::debug_only_env("ADA_TERMINAL_CMD")
                .map(|value| crate::platform::fs::os_str_bytes(value.as_os_str()).into_owned())),
        }
    }

    pub(crate) fn post(&self, action: &str, data: Value, emit: Emit) {
        if matches!(action, RECT | CLEAR) {
            return;
        }
        let post = match serde_json::from_value::<TaskPost>(data) {
            Ok(post) => post,
            Err(_) => {
                return emit(
                    ERROR,
                    json!({"taskId": null, "error": "Invalid terminal post"}),
                );
            }
        };
        let id = task_session_id(&post.task_id);
        match action {
            START => match std::env::current_dir()
                .map_err(|error| format!("Cannot read process directory: {error}"))
            {
                Ok(cwd) => {
                    if let Err(error) = self.start(&id, &cwd, &shell(), emit.clone()) {
                        emit(ERROR, json!({"taskId": id, "error": error}));
                    }
                }
                Err(error) => emit(ERROR, json!({"taskId": id, "error": error})),
            },
            INPUT => {
                if post.data.len() > MAX_INPUT {
                    return emit(ERROR, json!({"taskId": id, "error": "Input is too long"}));
                }
                if let Some(session) = lock(&self.sessions).get(&id) {
                    // A full queue means the shell is not reading; dropping beats blocking.
                    let _ = session.input.try_send(post.data.into_bytes());
                }
            }
            RESIZE => {
                if let (Some(cols), Some(rows)) = (
                    post.cols.filter(|n| n.is_finite() && *n >= 1.0),
                    post.rows.filter(|n| n.is_finite() && *n >= 1.0),
                ) {
                    let cols = cols.round().clamp(1.0, f64::from(u16::MAX)) as u16;
                    let rows = rows.round().clamp(1.0, f64::from(u16::MAX)) as u16;
                    self.resize(&id, cols, rows);
                }
            }
            _ => self.stop(&id),
        }
    }

    /// Starts the shell of `id` in `cwd`. Errors are sentences for the panel.
    pub(crate) fn start(
        &self,
        id: &str,
        cwd: &Path,
        shell: &Path,
        emit: Emit,
    ) -> Result<(), String> {
        let size = self
            .sizes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied()
            .unwrap_or((COLS, ROWS));
        #[cfg(target_os = "windows")]
        {
            return self.start_windows(id, cwd, shell, size, emit);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let mut sessions = lock(&self.sessions);
            if sessions.contains_key(id) {
                return Err("A terminal is already running for the dock".into());
            }
            let (child, master) =
                spawn(cwd, shell, size).map_err(|e| format!("Cannot start the shell: {e}"))?;
            let pid = child.id();
            let (out_tx, out_rx) = mpsc::sync_channel::<Vec<u8>>(32);
            let (in_tx, in_rx) = mpsc::sync_channel::<Vec<u8>>(64);
            let mut reader = master.try_clone().map_err(|e| e.to_string())?;
            let mut writer = master.try_clone().map_err(|e| e.to_string())?;
            std::thread::Builder::new()
                .name("ada-pty-read".into())
                .spawn(move || {
                    let mut buf = [0u8; 8192];
                    // EIO is how a PTY master says every slave is closed.
                    while let Ok(n @ 1..) = reader.read(&mut buf) {
                        if out_tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            std::thread::Builder::new()
                .name("ada-pty-write".into())
                .spawn(move || {
                    while let Ok(bytes) = in_rx.recv() {
                        if writer.write_all(&bytes).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            if let Some(bytes) = self
                .qa_command
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = in_tx.send(bytes);
            }
            sessions.insert(
                id.to_owned(),
                Session {
                    pid,
                    input: in_tx,
                    master,
                },
            );
            drop(sessions);
            emit(
                STARTED,
                json!({"taskId": id, "session": pid as i32, "cwd": cwd, "shell": shell}),
            );
            emit(
                ACTIVE,
                json!({"taskId": id, "session": pid as i32, "active": true}),
            );
            let registry = self.sessions.clone();
            let id = id.to_owned();
            std::thread::Builder::new()
                .name("ada-pty-emit".into())
                .spawn(move || pump(PumpChild { child }, pid, &id, &out_rx, &registry, &emit))
                .map_err(|e| e.to_string())?;
            Ok(())
        }
    }

    #[cfg(target_os = "windows")]
    fn start_windows(
        &self,
        id: &str,
        cwd: &Path,
        shell: &Path,
        (cols, rows): (u16, u16),
        emit: Emit,
    ) -> Result<(), String> {
        if lock(&self.sessions).contains_key(id) {
            return Err("A terminal is already running for the dock".into());
        }
        // Build ConPTY and spawn the shell outside the sessions lock: CreateProcessW,
        // CreatePseudoConsole and job setup can take time and must not block input/resize/stop.
        let environment = windows_environment();
        let spawned = crate::platform::pty::spawn_conpty(shell, cwd, cols, rows, &environment)
            .map_err(|e| format!("Cannot start the shell: {e}"))?;
        let pid = spawned.pid;
        let control = spawned.control;
        let (out_tx, out_rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let (in_tx, in_rx) = mpsc::sync_channel::<Vec<u8>>(64);
        let mut reader = spawned.reader;
        let mut writer = spawned.writer;
        let read_thread = std::thread::Builder::new()
            .name("ada-pty-read".into())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = read_thread {
            drop(out_rx);
            discard_conpty(control, pid);
            return Err(error.to_string());
        }
        let write_thread = std::thread::Builder::new()
            .name("ada-pty-write".into())
            .spawn(move || {
                while let Ok(bytes) = in_rx.recv() {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = write_thread {
            // Release the output receiver so a blocked reader exits before the pseudo console is
            // closed by its cleanup thread.
            drop(out_rx);
            discard_conpty(control, pid);
            return Err(error.to_string());
        }
        // Spawn the emitter gated behind `gate_tx` so its first DATA can never overtake the
        // started/active events, and so a spawn failure emits neither event and leaves no session.
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let emit_thread = emit.clone();
        let registry = self.sessions.clone();
        let thread_id = id.to_owned();
        let thread_control = control.clone();
        let emitter = std::thread::Builder::new()
            .name("ada-pty-emit".into())
            .spawn(move || {
                if gate_rx.recv().is_ok() {
                    pump(
                        PumpChild {
                            control: thread_control,
                        },
                        pid,
                        &thread_id,
                        &out_rx,
                        &registry,
                        &emit_thread,
                    );
                }
            });
        if let Err(error) = emitter {
            drop(gate_tx);
            discard_conpty(control, pid);
            return Err(error.to_string());
        }
        let duplicate = {
            let mut sessions = lock(&self.sessions);
            if sessions.contains_key(id) {
                true
            } else {
                if let Some(bytes) = self
                    .qa_command
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = in_tx.send(bytes);
                }
                sessions.insert(
                    id.to_owned(),
                    Session {
                        pid,
                        input: in_tx,
                        control: control.clone(),
                        emit: emit.clone(),
                    },
                );
                false
            }
        };
        if duplicate {
            drop(gate_tx);
            discard_conpty(control, pid);
            return Err("A terminal is already running for the dock".into());
        }
        emit(
            STARTED,
            json!({"taskId": id, "session": pid as i32, "cwd": cwd, "shell": shell}),
        );
        emit(
            ACTIVE,
            json!({"taskId": id, "session": pid as i32, "active": true}),
        );
        let _ = gate_tx.send(());
        Ok(())
    }

    /// Kills the process group of `id`, if a shell runs. The exit event follows from the emitter.
    pub(crate) fn stop(&self, id: &str) {
        let removed = {
            let mut sessions = lock(&self.sessions);
            sessions.remove(id)
        };
        if let Some(session) = removed {
            stop_session(id, &session);
        }
    }

    pub(crate) fn stop_all(&self) {
        let removed: Vec<(String, Session)> = {
            let mut sessions = lock(&self.sessions);
            sessions.drain().collect()
        };
        for (id, session) in removed {
            stop_session(&id, &session);
        }
    }

    pub(crate) fn resize(&self, id: &str, cols: u16, rows: u16) {
        let size = (cols.max(1), rows.max(1));
        let mut sizes = self.sizes.lock().unwrap_or_else(|e| e.into_inner());
        if sizes.get(id) == Some(&size) {
            return;
        }
        if let Some(session) = lock(&self.sessions).get(id) {
            if set_session_winsize(session, size.0, size.1).is_err() {
                return;
            }
        }
        sizes.insert(id.to_owned(), size);
    }
}

#[cfg(not(target_os = "windows"))]
fn stop_session(_id: &str, session: &Session) {
    kill_session(session.pid);
}

#[cfg(not(target_os = "windows"))]
fn set_session_winsize(session: &Session, cols: u16, rows: u16) -> std::io::Result<()> {
    crate::platform::pty::set_winsize(&session.master, cols, rows)
}

#[cfg(target_os = "windows")]
fn stop_session(id: &str, session: &Session) {
    if session.control.kill().is_ok() {
        return;
    }
    if !windows_taskkill_tree(session.pid) {
        (session.emit)(
            ERROR,
            json!({
                "taskId": id,
                "error": format!(
                    "Cannot stop terminal session {}: job termination and taskkill /T /F both failed",
                    session.pid
                ),
            }),
        );
    }
}

#[cfg(target_os = "windows")]
fn windows_taskkill_tree(pid: u32) -> bool {
    let mut command = Command::new("taskkill");
    command
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::platform::process::hide_console_window(&mut command);
    command
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(target_os = "windows")]
fn set_session_winsize(session: &Session, cols: u16, rows: u16) -> std::io::Result<()> {
    session.control.resize(cols, rows)
}

#[cfg(target_os = "windows")]
fn windows_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let current: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    crate::platform::pty::select_windows_env(current, |name| {
        allowed_env(std::ffi::OsStr::new(name))
    })
}

#[cfg(target_os = "windows")]
fn discard_conpty(control: Arc<crate::platform::pty::ConPtyControl>, pid: u32) {
    if control.kill().is_err() && !windows_taskkill_tree(pid) {
        // Startup already failed; the caller reports its own error and no session was emitted.
    }
    // Consume the only Arc here so `ClosePseudoConsole` runs on the cleanup thread (never the UI
    // caller). If thread creation itself fails the closure and its Arc are dropped on this path.
    let _ = std::thread::Builder::new()
        .name("ada-pty-close".into())
        .spawn(move || drop(control));
}

impl Drop for TerminalHost {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Kills everything the shell started. Job control gives every job its own process group inside
/// the shell's session, so killing the shell's group alone would leave `sleep 300` running: signal
/// every group whose session id is the shell's pid. A session id stays reserved while any member
/// lives, so this never reaches an unrelated process.
pub(crate) fn kill_session(pid: u32) {
    #[cfg(target_os = "macos")]
    signal_macos_descendants(pid, true);
    crate::platform::process::kill_session(pid);
}

/// Gracefully terminates every process group of the session `pid` leads: the leader's group first,
/// then each group whose session id is `pid`. A plugin gets `SIGTERM` through here before the
/// `SIGKILL` of [`kill_session`], so it can close its own children.
pub(crate) fn terminate_session(pid: u32) {
    #[cfg(target_os = "macos")]
    signal_macos_descendants(pid, false);
    crate::platform::process::terminate_session(pid);
}

/// macOS has no `/proc` and, without `setsid`, a background job's process group is not `pid`'s
/// group. Walk the live process tree from `ps` before the shell dies and signal every descendant
/// so no job survives the panel.
#[cfg(target_os = "macos")]
fn signal_macos_descendants(pid: u32, force: bool) {
    use rustix::process::{Pid, Signal, kill_process, kill_process_group};
    let signal = if force { Signal::KILL } else { Signal::TERM };
    for (child, pgid) in ps_descendants(pid) {
        if let Some(child) = i32::try_from(child).ok().and_then(Pid::from_raw) {
            let _ = kill_process(child, signal);
        }
        if pgid != 0
            && pgid != pid
            && let Some(group) = i32::try_from(pgid).ok().and_then(Pid::from_raw)
        {
            let _ = kill_process_group(group, signal);
        }
    }
}

/// Live descendants of `pid` from `ps -axo pid=,ppid=,pgid=` as `(pid, pgid)` pairs.
#[cfg(target_os = "macos")]
fn ps_descendants(pid: u32) -> Vec<(u32, u32)> {
    let Ok(output) = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,pgid="])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    descendants_from_ps(&String::from_utf8_lossy(&output.stdout), pid)
}

/// Descendants of `root` in `ps -axo pid=,ppid=,pgid=` output as `(pid, pgid)`, excluding `root`
/// itself. Pure parsing so the tree walk can be tested on any platform.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn descendants_from_ps(text: &str, root: u32) -> Vec<(u32, u32)> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(pgid)) = (
            fields.next().and_then(|value| value.parse::<u32>().ok()),
            fields.next().and_then(|value| value.parse::<u32>().ok()),
            fields.next().and_then(|value| value.parse::<u32>().ok()),
        ) else {
            continue;
        };
        entries.push((pid, ppid, pgid));
    }
    let mut tree = vec![root];
    loop {
        let before = tree.len();
        for &(pid, ppid, _) in &entries {
            if !tree.contains(&pid) && tree.contains(&ppid) {
                tree.push(pid);
            }
        }
        if tree.len() == before {
            break;
        }
    }
    entries
        .into_iter()
        .filter(|(pid, _, _)| *pid != root && tree.contains(pid))
        .map(|(pid, _, pgid)| (pid, pgid))
        .collect()
}

fn lock(sessions: &Sessions) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
    sessions.lock().unwrap_or_else(|e| e.into_inner())
}

/// The shell this process opens: the one the session names, the account's login shell when it does
/// not (a GUI launch on macOS or Windows has no `SHELL`), and `/bin/sh` at worst. Never bash by
/// default: the app runs on macOS and Linux, where the person's shell is zsh, fish or anything else.
#[cfg(not(target_os = "windows"))]
fn shell() -> PathBuf {
    unix_shell(std::env::var_os("SHELL"), login_shell())
}

/// `SHELL` when it names an existing absolute file, else `login`, else `/bin/sh` (POSIX: macOS,
/// Linux and the BSDs all ship it; bash is not guaranteed).
#[cfg(not(target_os = "windows"))]
fn unix_shell(value: Option<std::ffi::OsString>, login: Option<PathBuf>) -> PathBuf {
    fn usable(path: PathBuf) -> Option<PathBuf> {
        (path.is_absolute() && path.is_file()).then_some(path)
    }
    value
        .map(PathBuf::from)
        .and_then(usable)
        .or_else(|| login.and_then(usable))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// The account's login shell. A terminal session names it in `SHELL`; a GUI launch (macOS Finder)
/// carries no `SHELL` and the account database answers instead. `None` when the system has none.
#[cfg(not(target_os = "windows"))]
fn login_shell() -> Option<PathBuf> {
    let uid = crate::platform::fs::current_uid();
    system_shell(uid).or_else(|| {
        std::fs::read_to_string("/etc/passwd")
            .ok()
            .and_then(|text| passwd_shell(&text, uid))
    })
}

/// The shell the account database gives `uid`, through the platform's own tool: `getent` honours
/// NSS (SSSD, LDAP, …) and on macOS the accounts live in OpenDirectory, not in `/etc/passwd`.
#[cfg(target_os = "linux")]
fn system_shell(uid: u32) -> Option<PathBuf> {
    let output = std::process::Command::new("/usr/bin/getent")
        .args(["passwd", &uid.to_string()])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| passwd_shell(&String::from_utf8_lossy(&output.stdout), uid))
        .flatten()
}

#[cfg(target_os = "macos")]
fn system_shell(uid: u32) -> Option<PathBuf> {
    let output = std::process::Command::new("/usr/bin/dscacheutil")
        .args(["-q", "user", "-a", "uid", &uid.to_string()])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| directory_shell(&String::from_utf8_lossy(&output.stdout)))
        .flatten()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn system_shell(_uid: u32) -> Option<PathBuf> {
    None
}

/// The seventh field of the entry for `uid` in `getent passwd` or `/etc/passwd` output.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn passwd_shell(text: &str, uid: u32) -> Option<PathBuf> {
    let uid = uid.to_string();
    text.lines()
        .map(|line| line.split(':').collect::<Vec<_>>())
        .find(|fields| fields.len() > 6 && fields[2] == uid)
        .map(|fields| fields[6])
        .filter(|shell| !shell.is_empty())
        .map(PathBuf::from)
}

/// The `shell:` line of `dscacheutil -q user`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn directory_shell(text: &str) -> Option<PathBuf> {
    let shell = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("shell:"))?
        .trim();
    (!shell.is_empty()).then(|| PathBuf::from(shell))
}

// Windows selection; the Windows transport lives in `platform/pty.rs` (ConPTY).
//
// Pure resolver so the Windows order is testable on any host:
//   COMSPEC (absolute existing file, quotes stripped) -> %SystemRoot%\System32\cmd.exe ->
//   Windows PowerShell (`%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` or found by
//   `which`) -> `pwsh.exe` discovered under `%ProgramFiles%\PowerShell` (direct or in a
//   subdirectory, no fixed version path) or found by `which` -> `cmd.exe` fallback.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn windows_shell(
    comspec: Option<&std::ffi::OsStr>,
    system_root: Option<&std::ffi::OsStr>,
    program_files: Option<&std::ffi::OsStr>,
    which: impl Fn(&str) -> Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
    subdirectories: impl Fn(&Path) -> Vec<PathBuf>,
) -> PathBuf {
    fn absolute_windows(raw: &std::ffi::OsStr) -> Option<PathBuf> {
        let text = raw.to_string_lossy();
        let text = text.trim().trim_matches('"');
        let bytes = text.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        let unc = text.starts_with(r"\\") || text.starts_with("//");
        (drive || unc).then(|| PathBuf::from(text))
    }
    if let Some(comspec) = comspec.and_then(absolute_windows) {
        if exists(&comspec) {
            return comspec;
        }
    }
    let root = system_root
        .map(|value| value.to_string_lossy().into_owned())
        .map(|value| value.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| r"C:\Windows".to_owned());
    let cmd = PathBuf::from(format!(r"{root}\System32\cmd.exe"));
    if exists(&cmd) {
        return cmd;
    }
    let powershell = PathBuf::from(format!(
        r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"
    ));
    if exists(&powershell) {
        return powershell;
    }
    for name in ["powershell", "powershell.exe"] {
        if let Some(found) = which(name) {
            if exists(&found) {
                return found;
            }
        }
    }
    let program_files = program_files
        .map(|value| value.to_string_lossy().into_owned())
        .map(|value| {
            value
                .trim()
                .trim_matches('"')
                .trim_end_matches(['\\', '/'])
                .to_owned()
        })
        .filter(|value| !value.is_empty());
    if let Some(program_files) = &program_files {
        let powershell_root = PathBuf::from(format!(r"{program_files}\PowerShell"));
        let direct = powershell_root.join("pwsh.exe");
        if exists(&direct) {
            return direct;
        }
        let mut directories = subdirectories(&powershell_root);
        directories.sort();
        for directory in directories {
            let candidate = directory.join("pwsh.exe");
            if exists(&candidate) {
                return candidate;
            }
        }
    }
    for name in ["pwsh", "pwsh.exe"] {
        if let Some(found) = which(name) {
            if exists(&found) {
                return found;
            }
        }
    }
    cmd
}

#[cfg(target_os = "windows")]
fn shell() -> PathBuf {
    let comspec = std::env::var_os("COMSPEC");
    let root = std::env::var_os("SystemRoot");
    let program_files = std::env::var_os("ProgramFiles");
    windows_shell(
        comspec.as_deref(),
        root.as_deref(),
        program_files.as_deref(),
        |name| crate::platform::which::which(name),
        |path| path.is_file(),
        |root| {
            let Ok(entries) = std::fs::read_dir(root) else {
                return Vec::new();
            };
            let mut directories: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            directories.sort();
            directories
        },
    )
}

/// Arguments for macOS `script(1)`: quiet, no transcript file, then the login interactive shell.
/// `script` makes that shell's inner PTY its controlling terminal, so zsh job control and
/// `.zshrc`/oh-my-zsh/p10k run normally; the outer PTY master keeps our input/output/resize.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_login_args(shell: &Path) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("-q"),
        std::ffi::OsString::from("/dev/null"),
        shell.as_os_str().to_os_string(),
        std::ffi::OsString::from("-l"),
        std::ffi::OsString::from("-i"),
    ]
}

/// Opens a PTY and starts `shell` on it. Linux goes through the resolved `setsid --ctty` so the
/// shell owns the PTY as controlling terminal; macOS runs the shell under `script(1)` so it gets a
/// real controlling terminal and login startup files, while input/output/resize/exit stay on the
/// outer PTY; other Unix-like systems are handled by the same PTY primitives. Windows terminal
/// sessions use the ConPTY path in `platform/pty.rs`, and other systems return an honest
/// unsupported error.
#[cfg(not(target_os = "windows"))]
fn spawn(cwd: &Path, shell: &Path, (cols, rows): (u16, u16)) -> std::io::Result<(Child, File)> {
    #[cfg(target_os = "linux")]
    {
        let pair = crate::platform::pty::open_pty()?;
        let slave = crate::platform::pty::open_slave_noctty(&pair.slave_path)?;
        crate::platform::pty::set_winsize(&slave, cols, rows)?;
        let master = pair.master;
        let setsid = crate::platform::process::setsid_program().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "setsid(1) is required to start a terminal session but was not found on PATH or in /usr/bin",
            )
        })?;
        // Not a group leader yet, so setsid(1) calls setsid(2) in place and pid == pgid == sid.
        let child = Command::new(setsid)
            .arg("--ctty")
            .arg(shell)
            .arg("-l")
            .arg("-i")
            .current_dir(cwd)
            .env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| allowed_env(name)))
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("COLUMNS")
            .env_remove("LINES")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .spawn()?;
        Ok((child, master))
    }
    #[cfg(target_os = "macos")]
    {
        let pair = crate::platform::pty::open_pty()?;
        let slave = crate::platform::pty::open_slave_noctty(&pair.slave_path)?;
        crate::platform::pty::set_winsize(&slave, cols, rows)?;
        let master = pair.master;
        // macOS has no `setsid(1)` with `--ctty` and `pre_exec` is unsafe (forbidden here). Run the
        // login interactive shell under `/usr/bin/script -q /dev/null <shell> -l -i` connected to
        // our PTY slave: script(1) allocates an inner PTY and calls login_tty there, so the shell
        // has a real controlling terminal (zsh `setopt monitor`, oh-my-zsh, p10k) and reads
        // `.zshenv/.zprofile/.zshrc/.zlogin`. A separate process group keeps `stop` able to kill
        // `script` and its descendants; input/output still flow through the outer PTY master.
        let script = if Path::new("/usr/bin/script").is_file() {
            PathBuf::from("/usr/bin/script")
        } else {
            crate::platform::which::which("script").ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "script(1) is required to start a macOS terminal session but was not found at /usr/bin/script or on PATH",
                )
            })?
        };
        let mut command = Command::new(script);
        command
            .args(macos_login_args(shell))
            .current_dir(cwd)
            .env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| allowed_env(name)))
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("COLUMNS")
            .env_remove("LINES")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        crate::platform::process::set_new_process_group(&mut command);
        let child = command.spawn()?;
        Ok((child, master))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (cwd, shell, cols, rows);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "terminal sessions are not supported on this platform: no PTY session launcher is implemented",
        ))
    }
}

fn allowed_env(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"]
        .iter()
        .any(|part| name.contains(part))
}


#[cfg(not(target_os = "windows"))]
struct PumpChild {
    child: Child,
}

#[cfg(not(target_os = "windows"))]
impl PumpChild {
    fn poll(&self, pid: u32) -> crate::platform::process::WaitState {
        crate::platform::process::peek_child_exit(pid)
    }

    fn on_exit(&self, pid: u32) {
        kill_session(pid);
    }

    fn wait_exit_code(&mut self) -> Option<i32> {
        self.child.wait().ok().and_then(|status| status.code())
    }
}

#[cfg(target_os = "windows")]
struct PumpChild {
    control: Arc<crate::platform::pty::ConPtyControl>,
}

#[cfg(target_os = "windows")]
impl PumpChild {
    fn poll(&self, _pid: u32) -> crate::platform::process::WaitState {
        self.control.poll_exit()
    }

    fn on_exit(&self, _pid: u32) {}

    fn exit_code(&self) -> Option<i32> {
        self.control.exit_code()
    }

    fn shutdown(self, output: &mpsc::Receiver<Vec<u8>>) {
        // Terminate the job tree, then close the pseudo console on a dedicated thread while this
        // emitter keeps consuming `output`: `ClosePseudoConsole` waits for the console host and
        // must never run against a full bounded channel with no consumer, nor on the UI thread.
        let control = self.control;
        let _ = control.kill();
        let cleanup = std::thread::Builder::new()
            .name("ada-pty-close".into())
            .spawn(move || drop(control));
        let Ok(handle) = cleanup else {
            return;
        };
        let deadline = Instant::now() + Duration::from_millis(1000);
        while !handle.is_finished() && Instant::now() < deadline {
            match output.recv_timeout(Duration::from_millis(20)) {
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

/// Coalesces the output into events and reports the exit. Runs until the shell is gone.
fn pump(
    mut shell: PumpChild,
    pid: u32,
    id: &str,
    output: &mpsc::Receiver<Vec<u8>>,
    registry: &Sessions,
    emit: &Emit,
) {
    let session = pid as i32;
    #[cfg(target_os = "macos")]
    let mut tracked_groups: Vec<u32> = Vec::new();
    #[cfg(target_os = "macos")]
    let mut last_ps: Option<Instant> = None;
    let mut tail = Vec::new();
    let flush = |bytes: &mut Vec<u8>| {
        // Hold back an incomplete UTF-8 sequence for the next chunk.
        let keep = match std::str::from_utf8(bytes) {
            Err(e) if e.error_len().is_none() => bytes.len() - e.valid_up_to(),
            _ => 0,
        };
        let rest = bytes.split_off(bytes.len() - keep);
        if !bytes.is_empty() {
            let text = String::from_utf8_lossy(bytes);
            if !text.is_empty() {
                emit(
                    DATA,
                    json!({"taskId": id, "session": session, "data": text}),
                );
            }
        }
        *bytes = rest;
    };
    loop {
        match output.recv_timeout(Duration::from_millis(100)) {
            Ok(first) => {
                tail.extend(first);
                let deadline = Instant::now() + COALESCE;
                let mut closed = false;
                while tail.len() < MAX_CHUNK {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match output.recv_timeout(left) {
                        Ok(more) => tail.extend(more),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                flush(&mut tail);
                if !closed {
                    continue;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // The PTY closed but the shell is still alive: poll for its exit without spinning.
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(100)),
        }
        // Looked at (not reaped) under the registry lock, and the group is killed before the leader
        // is reaped: the zombie keeps the pgid reserved, so no unrelated group is ever signalled.
        let mut sessions = lock(registry);
        // NOWAIT only avoids reaping the child: NOHANG avoids waiting for its output
        // while holding sessions and blocking input/resize on the GPUI thread.
        trace("PTY waitid begin (nonblocking)");
        let status = shell.poll(pid);
        trace("PTY waitid end (nonblocking)");
        match status {
            crate::platform::process::WaitState::Exited(_) => {
                if sessions.get(id).is_some_and(|s| s.pid == pid) {
                    sessions.remove(id);
                }
                shell.on_exit(pid);
                #[cfg(target_os = "macos")]
                {
                    use rustix::process::{Pid, Signal, kill_process_group};
                    for pgid in tracked_groups.drain(..) {
                        if let Some(group) = i32::try_from(pgid).ok().and_then(Pid::from_raw) {
                            let _ = kill_process_group(group, Signal::KILL);
                        }
                    }
                }
                break;
            }
            crate::platform::process::WaitState::Running => {
                // macOS: remember the job process groups while the shell is alive, so a shell
                // that exits on its own still takes background jobs with it.
                #[cfg(target_os = "macos")]
                {
                    let due = last_ps.map_or(true, |then: Instant| {
                        then.elapsed() >= Duration::from_millis(500)
                    });
                    if due {
                        last_ps = Some(Instant::now());
                        for (_, pgid) in ps_descendants(pid) {
                            if pgid != 0
                                && pgid != pid
                                && !tracked_groups.contains(&pgid)
                            {
                                tracked_groups.push(pgid);
                            }
                        }
                    }
                }
            }
        }
    }
    // The shell is gone: take what it printed last, then its leftovers with it.
    #[cfg(target_os = "windows")]
    {
        // ConPTY keeps the output pipe open until the pseudo console closes, so bound the drain
        // with a total deadline instead of waiting on an open pipe forever; a 50 ms timeout just
        // means no byte arrived yet, only a disconnected pipe ends the drain early.
        let deadline = Instant::now() + Duration::from_millis(1000);
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let wait = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(50));
            match output.recv_timeout(wait) {
                Ok(more) => {
                    tail.extend(more);
                    if tail.len() >= MAX_CHUNK {
                        flush(&mut tail);
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    while let Ok(more) = output.recv_timeout(Duration::from_millis(50)) {
        tail.extend(more);
        if tail.len() >= MAX_CHUNK {
            flush(&mut tail);
        }
    }
    flush(&mut tail);
    #[cfg(target_os = "windows")]
    let code = shell.exit_code();
    #[cfg(not(target_os = "windows"))]
    let code = shell.wait_exit_code();
    emit(
        ACTIVE,
        json!({"taskId": id, "session": session, "active": false}),
    );
    emit(
        EXIT,
        json!({"taskId": id, "session": session, "code": code}),
    );
    #[cfg(target_os = "windows")]
    shell.shutdown(output);
}



