//! Cross-platform process management helpers: liveness probes, termination, process groups,
//! shell command creation, and PATH lookup.
//!
//! The program lookup delegates to [`crate::platform::which`], ported/adapted from
//! `storytold/craft-anything` `crates/platform/src/which.rs` and `process.rs` (MIT OR
//! Apache-2.0; Copyright Craft Anything contributors). Existing liveness/termination helpers
//! stay ADA's own and need no new FFI.

use std::path::PathBuf;
use std::process::Command;
#[cfg(windows)]
use std::process::Stdio;

/// Non-blocking wait outcome for a child PID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    /// Process is still running.
    Running,
    /// Process has exited (or no longer exists).
    Exited(Option<i32>),
}

/// Returns `true` if a process with `pid` currently exists.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "linux")]
        {
            // A zombie still answers kill(pid, 0); it is no longer a running process.
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                && let Some((_, rest)) = stat.rsplit_once(')')
                && matches!(rest.split_whitespace().next(), Some("Z" | "X"))
            {
                return false;
            }
        }
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        let Some(p) = rustix::process::Pid::from_raw(raw) else {
            return false;
        };
        match rustix::process::test_kill_process(p) {
            Ok(()) => true,
            Err(err) => err == rustix::io::Errno::PERM,
        }
    }
    #[cfg(windows)]
    {
        crate::platform::winapi::pid_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// Sends a graceful termination request (`SIGTERM` on Unix; `taskkill` on Windows).
pub fn terminate_process(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(pid)
            && let Some(p) = rustix::process::Pid::from_raw(raw)
        {
            let _ = rustix::process::kill_process(p, rustix::process::Signal::TERM);
        }
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console_window(&mut command);
        let _ = command.status();
    }
}

/// Force-kills a single process (`SIGKILL` on Unix; job termination or `taskkill /F` on Windows).
pub fn force_kill_process(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(pid)
            && let Some(p) = rustix::process::Pid::from_raw(raw)
        {
            let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
        }
    }
    #[cfg(windows)]
    {
        if super::sandbox::kill_confined_tree(pid) {
            return;
        }
        let mut command = Command::new("taskkill");
        command
            .args(["/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console_window(&mut command);
        let _ = command.status();
    }
}

/// Sends a graceful termination signal to a process group (`SIGTERM` on Unix; `taskkill /T` on Windows).
pub fn terminate_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(pid)
            && let Some(p) = rustix::process::Pid::from_raw(raw)
        {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::TERM);
        }
    }
    #[cfg(windows)]
    {
        if super::sandbox::kill_confined_tree(pid) {
            return;
        }
        let mut command = Command::new("taskkill");
        command
            .args(["/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console_window(&mut command);
        let _ = command.status();
    }
}

/// Force-kills an entire process group (`SIGKILL` on Unix; job termination or `taskkill /F /T` on Windows).
pub fn kill_process_group(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(pid)
            && let Some(p) = rustix::process::Pid::from_raw(raw)
        {
            let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        }
    }
    #[cfg(windows)]
    {
        if super::sandbox::kill_confined_tree(pid) {
            return;
        }
        let mut command = Command::new("taskkill");
        command
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console_window(&mut command);
        let _ = command.status();
    }
}

/// Gracefully terminates every process group belonging to the session led by `pid`.
pub fn terminate_session(pid: u32) {
    signal_session_impl(pid, false);
}

/// Force-kills every process group belonging to the session led by `pid`.
pub fn kill_session(pid: u32) {
    signal_session_impl(pid, true);
}

fn signal_session_impl(pid: u32, force: bool) {
    if pid == 0 {
        return;
    }
    if force {
        kill_process_group(pid);
    } else {
        terminate_process_group(pid);
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(sid) = i32::try_from(pid) else {
            return;
        };
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return;
        };
        let signal = if force {
            rustix::process::Signal::KILL
        } else {
            rustix::process::Signal::TERM
        };
        for entry in dir.flatten() {
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some((_, rest)) = stat.rsplit_once(')') else {
                continue;
            };
            let mut fields = rest.split_whitespace().skip(2);
            let group = fields.next().and_then(|v| v.parse::<i32>().ok());
            let session = fields.next().and_then(|v| v.parse::<i32>().ok());
            if session == Some(sid)
                && let Some(group) = group.and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process_group(group, signal);
            }
        }
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Hides the console window of a child process on Windows by applying only `CREATE_NO_WINDOW`
/// through [`std::os::windows::process::CommandExt::creation_flags`]. On Unix, macOS and every
/// other platform this is a no-op that leaves the command untouched.
///
/// The helper does not change the program, arguments, environment, working directory or stdio.
///
/// # Creation flags and ordering with [`set_new_process_group`]
///
/// `CommandExt::creation_flags` **overwrites** any creation flags previously set on the command;
/// there is no getter to read them back. Call sites that also need their own process group MUST
/// call `hide_console_window` first and `set_new_process_group` after (the latter sets
/// `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`), or rely on `set_new_process_group` alone.
/// NEVER call `hide_console_window` after `set_new_process_group`: its flag set would drop the
/// process-group bit. `CREATE_NO_WINDOW` is mutually exclusive with `CREATE_NEW_CONSOLE` and
/// `DETACHED_PROCESS` for `CreateProcessW`, so it MUST NOT be combined with them.
pub fn hide_console_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Places a child command into its own process group (`process_group(0)` on Unix; a new process
/// group without a console window on Windows). Other systems have no portable switch (no-op).
pub fn set_new_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
    }
}

/// The command line of a live process, as shown by the OS:
/// * Linux: `/proc/<pid>/cmdline`, NUL-separated arguments joined by one space.
/// * Other Unix (macOS): `ps -p <pid> -o command=`.
/// * Windows: native `NtQueryInformationProcess(ProcessCommandLineInformation)` through
///   `platform::winapi`, without `wmic`, PowerShell or subprocesses.
///
/// `None` when the process does not exist or the OS cannot report it.
pub fn process_command_line(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        if bytes.is_empty() {
            return None;
        }
        let parts: Vec<String> = bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" "))
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::process::Stdio;
        let output = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    }
    #[cfg(windows)]
    {
        crate::platform::winapi::process_command_line(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        None
    }
}

/// An identifier for the start time of a live process, used to reject a recycled pid:
/// * Linux: field 22 (`starttime`) of `/proc/<pid>/stat`.
/// * Other Unix (macOS): `ps -p <pid> -o lstart=`.
/// * Windows: opaque 16-hex-digit creation FILETIME from `GetProcessTimes` via
///   `platform::winapi` (no `wmic`, PowerShell or subprocesses).
/// * Other systems: `None`.
pub fn process_start_token(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = stat.rsplit_once(')')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // After ')': field 3 (state) is index 0, so field 22 (starttime) is index 19.
        fields.get(19).map(|value| (*value).to_owned())
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::process::Stdio;
        let output = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "lstart="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    }
    #[cfg(windows)]
    {
        crate::platform::winapi::process_start_token(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        None
    }
}

/// Non-blocking check whether a child process has exited without reaping it (`WNOHANG | WNOWAIT` on
/// Unix, or liveness probe fallback on non-Unix).
pub fn peek_child_exit(pid: u32) -> WaitState {
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return WaitState::Exited(None);
        };
        let Some(p) = rustix::process::Pid::from_raw(raw) else {
            return WaitState::Exited(None);
        };
        match rustix::process::waitid(
            rustix::process::WaitId::Pid(p),
            rustix::process::WaitIdOptions::EXITED
                | rustix::process::WaitIdOptions::NOHANG
                | rustix::process::WaitIdOptions::NOWAIT,
        ) {
            Ok(Some(status)) => WaitState::Exited(status.exit_status()),
            Ok(None) => WaitState::Running,
            Err(_) => WaitState::Exited(None),
        }
    }
    #[cfg(not(unix))]
    {
        if is_pid_alive(pid) {
            WaitState::Running
        } else {
            WaitState::Exited(None)
        }
    }
}

/// Builds a shell command with the detected default shell from [`crate::runtime_env::current`].
/// Without any detected shell the call fails honestly instead of assuming `sh` or `cmd`.
pub fn shell_command(cmd: &str) -> Result<Command, String> {
    shell_command_with(cmd, &crate::runtime_env::current())
}

/// Builds a shell command for an explicit runtime snapshot (pure tests and captured runs).
pub fn shell_command_with(
    cmd: &str,
    env: &crate::runtime_env::RuntimeEnv,
) -> Result<Command, String> {
    let invocation = env
        .default_invocation()
        .ok_or_else(|| "no shell was detected in the runtime environment; command refused".to_owned())?;
    let mut c = Command::new(&invocation.program);
    c.args(&invocation.args_prefix).arg(cmd);
    Ok(c)
}

/// Searches `PATH` and the usual per-OS folders for an executable named `bin`.
/// The portable lookup lives in [`crate::platform::which`]; this keeps the old entry point.
pub fn which(bin: &str) -> Option<PathBuf> {
    crate::platform::which::which(bin)
}

/// The `setsid` utility when this OS provides it (Linux): found on `PATH` or in the usual system
/// locations. Other systems have no base-system `setsid`; callers then use a portable alternative
/// (`process_group(0)` on Unix) or return a clear unsupported error.
pub fn setsid_program() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        which("setsid").or_else(|| {
            ["/usr/bin/setsid", "/bin/setsid"]
                .into_iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The `bwrap` sandbox utility when this OS provides it (Linux), resolved from `PATH` or the
/// usual system locations. Outside Linux the sandbox is unavailable and callers must refuse with
/// a clear error instead of trying a fixed path.
pub fn bwrap_program() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        which("bwrap").or_else(|| {
            ["/usr/bin/bwrap", "/bin/bwrap"]
                .into_iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// A program shipped next to the ADA executable (an optional `.exe` on Windows), or the first
/// match on the portable `PATH`. Used for optional helpers such as `ada-render`, `ada-game` and
/// `ffmpeg` so no fixed installation path is assumed.
pub fn sibling_or_path(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(&file);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    which(name).or_else(|| which(&file))
}

/// Like [`sibling_or_path`] with a clear, user-facing error when the helper is absent.
pub fn require_program(name: &str, what: &str) -> Result<PathBuf, String> {
    sibling_or_path(name).ok_or_else(|| {
        format!("{what} is unavailable: {name} was not found beside ADA or on PATH")
    })
}

/// Builds a command that starts `program` as the leader of its own process group (and session
/// where the OS offers `setsid`):
///
/// * Linux: through the resolved `setsid` utility, so the child leads its own session and
///   `kill_session` reaches every descendant.
/// * Other Unix systems: directly with the portable `process_group(0)`; stopping the group still
///   reaches its descendants.
/// * Windows: directly; the tree is stopped with `taskkill /T`.
///
/// `args` and `dir` are applied here; the caller adds the environment and stdio.
pub fn new_session_command(
    program: &std::path::Path,
    args: &[std::ffi::OsString],
    dir: &std::path::Path,
) -> Result<Command, String> {
    new_session_command_with_raw(program, args, dir, None)
}

/// Like [`new_session_command`] but, on Windows, appends `raw_arg` verbatim after the argv (used
/// for `cmd.exe /C` where Rust's argv quoting is not cmd's quoting). Ignored on other systems.
pub fn new_session_command_with_raw(
    program: &std::path::Path,
    args: &[std::ffi::OsString],
    dir: &std::path::Path,
    raw_arg: Option<&str>,
) -> Result<Command, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = raw_arg;
        let setsid = setsid_program().ok_or_else(|| {
            "setsid(1) is required to isolate the process and was not found on PATH or in /usr/bin"
                .to_owned()
        })?;
        let mut cmd = Command::new(setsid);
        cmd.arg(program).args(args).current_dir(dir);
        Ok(cmd)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = raw_arg;
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir);
        #[cfg(windows)]
        if let Some(raw) = raw_arg {
            use std::os::windows::process::CommandExt;
            cmd.raw_arg(raw);
        }
        set_new_process_group(&mut cmd);
        Ok(cmd)
    }
}

