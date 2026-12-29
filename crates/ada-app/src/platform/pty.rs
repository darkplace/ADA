//! Cross-platform PTY primitives for `crate::terminal`.
//!
//! Encapsulates `rustix::{pty, termios, fs::OFlags}` on Unix and the Windows ConPTY session
//! (`CreatePseudoConsole`/`ClosePseudoConsole`/`ResizePseudoConsole` through the isolated wrappers
//! in [`crate::platform::winapi`]). Other non-Unix platforms keep an honest unsupported error.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// An opened PTY pair: the controller file handle and the path to the replica device.
pub struct PtyPair {
    pub master: File,
    pub slave_path: PathBuf,
}

/// Opens a new PTY pair (`openpt` + `grantpt` + `unlockpt` + `ptsname` on Unix).
pub fn open_pty() -> io::Result<PtyPair> {
    #[cfg(unix)]
    {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        // `OpenptFlags::CLOEXEC` only exists on Linux, FreeBSD and NetBSD; elsewhere set
        // close-on-exec right after opening the controller.
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "netbsd"
        ))]
        let master_fd = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)
            .map_err(io::Error::from)?;
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "netbsd"
        )))]
        let master_fd = {
            let master_fd =
                openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).map_err(io::Error::from)?;
            rustix::io::fcntl_setfd(&master_fd, rustix::io::FdFlags::CLOEXEC)
                .map_err(io::Error::from)?;
            master_fd
        };
        grantpt(&master_fd).map_err(io::Error::from)?;
        unlockpt(&master_fd).map_err(io::Error::from)?;
        let slave_name = ptsname(&master_fd, Vec::new()).map_err(io::Error::from)?;
        let slave_path = PathBuf::from(slave_name.to_string_lossy().into_owned());
        Ok(PtyPair {
            master: File::from(master_fd),
            slave_path,
        })
    }
    #[cfg(target_os = "windows")]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this Unix PTY primitive is not available on Windows; terminal sessions use ConPTY",
        ))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PTY is not supported on this platform",
        ))
    }
}

/// Opens the slave/replica end of a PTY without making it the current process's controlling
/// terminal (`O_NOCTTY` on Unix).
pub fn open_slave_noctty(path: &std::path::Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NOCTTY.bits() as i32)
            .open(path)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this Unix PTY primitive is not available on Windows; terminal sessions use ConPTY",
        ))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PTY is not supported on this platform",
        ))
    }
}

/// Resizes the PTY window dimensions (`tcsetwinsize` on Unix; explicit unsupported error on
/// systems whose PTY is not implemented).
pub fn set_winsize(master: &File, cols: u16, rows: u16) -> io::Result<()> {
    #[cfg(unix)]
    {
        let ws = rustix::termios::Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        rustix::termios::tcsetwinsize(master, ws).map_err(io::Error::from)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (master, cols, rows);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unix PTY resize is not available on Windows; terminal sessions resize ConPTY directly",
        ))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = (master, cols, rows);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PTY resize is not supported on this platform",
        ))
    }
}

/// Clamps a terminal dimension to the positive `i16` range accepted by Win32 `COORD`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn clamp_pty_coord(value: u16) -> i16 {
    value.clamp(1, i16::MAX as u16) as i16
}

/// Quotes one UTF-16 argument following the Windows `CommandLineToArgvW` rules; used for the
/// shell executable as `argv[0]` in the ConPTY child command line. Operates on UTF-16 code units
/// so non-Unicode `OsStr` paths survive without lossy conversion.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn quote_windows_units(units: &[u16]) -> Vec<u16> {
    let space = u16::from(b' ');
    let tab = u16::from(b'\t');
    let quote = u16::from(b'"');
    let newline = u16::from(b'\n');
    let vtab = u16::from(b'\x0b');
    let backslash = u16::from(b'\\');
    let needs_quotes = units.is_empty()
        || units
            .iter()
            .any(|unit| [space, tab, quote, newline, vtab].contains(unit));
    if !needs_quotes {
        return units.to_vec();
    }
    let mut out = Vec::with_capacity(units.len() + 2);
    out.push(quote);
    let mut backslashes = 0usize;
    for &unit in units {
        if unit == backslash {
            backslashes += 1;
        } else if unit == quote {
            for _ in 0..backslashes * 2 + 1 {
                out.push(backslash);
            }
            out.push(quote);
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push(backslash);
            }
            backslashes = 0;
            out.push(unit);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push(backslash);
    }
    out.push(quote);
    out
}

/// String convenience wrapper around [`quote_windows_units`] for pure tests.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn quote_windows_arg(arg: &str) -> String {
    let units: Vec<u16> = arg.encode_utf16().collect();
    String::from_utf16_lossy(&quote_windows_units(&units))
}

/// Command line (UTF-16, without the trailing NUL) for an interactive Windows shell: the resolved
/// shell quoted, with no `/C` or `-Command` so cmd.exe, Windows PowerShell and pwsh.exe wait for
/// commands instead of exiting immediately. On Windows the path is encoded with
/// `OsStrExt::encode_wide` so non-Unicode shell paths are preserved.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn windows_command_line(shell: &Path) -> Vec<u16> {
    #[cfg(target_os = "windows")]
    let units: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        shell.as_os_str().encode_wide().collect()
    };
    #[cfg(not(target_os = "windows"))]
    let units: Vec<u16> = shell.to_string_lossy().encode_utf16().collect();
    quote_windows_units(&units)
}

/// Filters and normalizes the Windows child environment: drops names rejected by `allowed`,
/// removes `COLUMNS`/`LINES` and inherited `TERM`/`COLORTERM`, deduplicates names
/// case-insensitively (keeping the first real value) and adds `TERM=xterm-256color` and
/// `COLORTERM=truecolor`. Names and values stay as `OsString` so non-Unicode values survive.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn select_windows_env(
    current: impl IntoIterator<Item = (OsString, OsString)>,
    allowed: impl Fn(&str) -> bool,
) -> Vec<(OsString, OsString)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (name, value) in current {
        let key = {
            let lossy = name.to_string_lossy();
            if lossy.is_empty() || !allowed(lossy.as_ref()) {
                continue;
            }
            let key = lossy.to_uppercase();
            if matches!(key.as_str(), "COLUMNS" | "LINES" | "TERM" | "COLORTERM") {
                continue;
            }
            key
        };
        if seen.insert(key) {
            out.push((name, value));
        }
    }
    out.push((OsString::from("TERM"), OsString::from("xterm-256color")));
    out.push((OsString::from("COLORTERM"), OsString::from("truecolor")));
    out
}

/// Builds the double-NUL-terminated, case-insensitively sorted UTF-16 environment block that
/// `CreateProcessW` requires with `CREATE_UNICODE_ENVIRONMENT`. On Windows names and values are
/// encoded with `OsStrExt::encode_wide()` so non-Unicode environment values are preserved.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn windows_env_block(entries: &[(OsString, OsString)]) -> Vec<u16> {
    let mut sorted: Vec<&(OsString, OsString)> = entries.iter().collect();
    sorted.sort_by(|left, right| {
        left.0
            .to_string_lossy()
            .to_uppercase()
            .cmp(&right.0.to_string_lossy().to_uppercase())
            .then_with(|| left.0.cmp(&right.0))
    });
    let mut block = Vec::new();
    for (name, value) in sorted {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::ffi::OsStrExt;
            block.extend(name.encode_wide());
            block.push(u16::from(b'='));
            block.extend(value.encode_wide());
        }
        #[cfg(not(target_os = "windows"))]
        {
            block.extend(name.to_string_lossy().encode_utf16());
            block.push(u16::from(b'='));
            block.extend(value.to_string_lossy().encode_utf16());
        }
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(target_os = "windows")]
pub(crate) struct ConPtySession {
    pub(crate) pid: u32,
    pub(crate) reader: File,
    pub(crate) writer: File,
    pub(crate) control: std::sync::Arc<ConPtyControl>,
}

/// Live Win32 handles of one ConPTY session. Held behind `Arc` so the UI thread can terminate the
/// job or resize the pseudo console while the emitter thread owns the wait/exit handle and does
/// the final `ClosePseudoConsole`/handle cleanup when the last reference drops.
#[cfg(target_os = "windows")]
pub(crate) struct ConPtyControl {
    process: crate::platform::winapi::OwnedHandle,
    job: crate::platform::winapi::OwnedHandle,
    pseudo: crate::platform::winapi::OwnedPseudoConsole,
}

#[cfg(target_os = "windows")]
impl ConPtyControl {
    pub(crate) fn poll_exit(&self) -> crate::platform::process::WaitState {
        crate::platform::winapi::process_status(&self.process)
    }

    pub(crate) fn exit_code(&self) -> Option<i32> {
        crate::platform::winapi::process_exit_code(&self.process)
    }

    /// Terminates every process in the session job (`TerminateJobObject`). Called from the UI
    /// thread without waiting for the pseudo console or output drain.
    pub(crate) fn kill(&self) -> io::Result<()> {
        crate::platform::winapi::terminate_job(&self.job)
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        crate::platform::winapi::resize_pseudo_console(&self.pseudo, cols, rows)
    }
}

/// Starts an interactive shell inside a real Windows pseudo console with a kill-on-close job
/// object. `environment` is the already filtered/normalized list from [`select_windows_env`].
#[cfg(target_os = "windows")]
pub(crate) fn spawn_conpty(
    shell: &Path,
    cwd: &Path,
    cols: u16,
    rows: u16,
    environment: &[(OsString, OsString)],
) -> io::Result<ConPtySession> {
    use crate::platform::winapi;
    if !winapi::conpty_available() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            winapi::CONPTY_REQUIREMENT,
        ));
    }
    let input_pipe = winapi::anonymous_pipe()?;
    let output_pipe = winapi::anonymous_pipe()?;
    let pseudo = winapi::create_pseudo_console(cols, rows, &input_pipe.read, &output_pipe.write)?;
    // CreatePseudoConsole keeps its own ends; close the ConPTY-side handles in this process.
    drop(input_pipe.read);
    drop(output_pipe.write);
    let reader = output_pipe.read.into_file();
    let writer = input_pipe.write.into_file();
    let mut command_line = windows_command_line(shell);
    command_line.push(0);
    let block = windows_env_block(environment);
    let spawned = match winapi::spawn_shell_with_pseudoconsole(
        shell.as_os_str(),
        &mut command_line,
        cwd.as_os_str(),
        &block,
        &pseudo,
    ) {
        Ok(spawned) => spawned,
        Err(error) => {
            // Never run ClosePseudoConsole on the caller (UI) thread, even on a failed start.
            drop_pseudo_off_thread(pseudo);
            return Err(error);
        }
    };
    let control = std::sync::Arc::new(ConPtyControl {
        process: spawned.process,
        job: spawned.job,
        pseudo,
    });
    Ok(ConPtySession {
        pid: spawned.pid,
        reader,
        writer,
        control,
    })
}

#[cfg(target_os = "windows")]
fn drop_pseudo_off_thread(pseudo: crate::platform::winapi::OwnedPseudoConsole) {
    let _ = std::thread::Builder::new()
        .name("ada-pty-close".into())
        .spawn(move || drop(pseudo));
}
