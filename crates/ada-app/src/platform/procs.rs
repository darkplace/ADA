//! Portable process table shared by plugin services and the supervisor's usage tree.
//!
//! One [`ProcessRow`] per live process, read from the OS mechanism available on each platform:
//!
//! * Linux: `/proc/<pid>/stat` for `comm`, `ppid`, CPU ticks and RSS pages, and
//!   `/proc/<pid>/cmdline` for the reconstructed command line. The page-to-KiB conversion uses the
//!   OS-reported page size (`platform::sys::page_size_bytes`), not an assumed page size.
//! * macOS: the base-system `ps` utility (`pid`, `ppid`, cumulative CPU `time`, `rss`, `comm`,
//!   `args`), resolved through `platform::which` or the real base path when present. `command` is
//!   `basename(argv[0])` plus arguments, `rss` is already KiB and `time` is parsed to centiseconds.
//! * Windows: Toolhelp32 + `QueryFullProcessImageNameW` + `GetProcessTimes` +
//!   `GetProcessMemoryInfo` (isolated in `platform::winapi`). The command line is left empty when
//!   the native query does not expose it; no PowerShell or CIM script is required.
//!
//! CPU is normalized to hundredths of a second (100 Hz, the Unix `USER_HZ` convention) on every
//! platform so the delta calculations in services/runtime share one unit. `None` marks a field the
//! OS could not read (permissions, dead process, unsupported API), never an invented zero.

use std::fs;
use std::path::Path;

/// CPU ticks per second of the normalized [`ProcessRow::cpu_ticks`] unit.
pub const CPU_TICKS_PER_SECOND: f64 = 100.0;
/// `/proc/<pid>/cmdline` is not read beyond this; a real one is a few hundred bytes.
const MAX_CMDLINE: u64 = 64 * 1024;
/// The legacy capped the reconstructed command at 180 characters.
const MAX_COMMAND_CHARS: usize = 180;

/// One process row in the portable form services and the supervisor consume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    /// Short process name (`stat` comm, `ps` comm basename, Toolhelp32 executable name).
    pub comm: String,
    /// `basename(argv[0])` plus arguments; empty when the OS does not expose it.
    pub command: String,
    /// Accumulated CPU time in [`CPU_TICKS_PER_SECOND`] ticks; `None` when unreadable.
    pub cpu_ticks: Option<u64>,
    /// Resident set size in KiB; `None` when unreadable.
    pub rss_kb: Option<u64>,
}

/// Reads the process table using the native mechanism of the running OS. `None` means the table
/// itself could not be read (the caller must report an honest unavailable reason); an empty vector
/// is a readable table with no rows.
pub fn process_table() -> Option<Vec<ProcessRow>> {
    #[cfg(target_os = "linux")]
    {
        let root = crate::platform::sys::proc_root()?;
        read_proc_table(root)
    }
    #[cfg(target_os = "macos")]
    {
        read_macos_ps_table()
    }
    #[cfg(target_os = "windows")]
    {
        let entries = crate::platform::winapi::processes()?;
        Some(
            entries
                .into_iter()
                .map(|entry| ProcessRow {
                    pid: entry.pid,
                    ppid: entry.parent,
                    comm: basename(&entry.executable).to_owned(),
                    command: normalize_windows_command_line(&entry.command_line),
                    cpu_ticks: entry
                        .cpu_ticks_100ns
                        .map(|ticks| ticks / 100_000),
                    rss_kb: entry.rss_kb,
                })
                .collect(),
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Reads a Linux-style `/proc` directory laid out as `<pid>/stat` and `<pid>/cmdline`. Public so
/// callers (and tests) can feed a fixture root on any host.
pub fn read_proc_table(root: &Path) -> Option<Vec<ProcessRow>> {
    let dir = fs::read_dir(root).ok()?;
    let mut rows = Vec::new();
    for entry in dir.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let folder = entry.path();
        let Ok(stat) = fs::read_to_string(folder.join("stat")) else {
            continue;
        };
        let Some(parsed) = parse_stat(&stat) else {
            continue;
        };
        // Keep the Linux services observable (`stat` rss pages) and convert with the real page
        // size the OS reports instead of assuming 4/16/64 KiB.
        let page_kb = (crate::platform::sys::page_size_bytes() / 1024).max(1);
        let rss_kb = parsed.rss_pages.saturating_mul(page_kb);
        rows.push(ProcessRow {
            pid,
            ppid: parsed.ppid,
            comm: parsed.comm.to_owned(),
            command: command_of(&folder.join("cmdline")),
            cpu_ticks: Some(parsed.ticks),
            rss_kb: Some(rss_kb),
        });
    }
    Some(rows)
}

struct ParsedStat<'a> {
    comm: &'a str,
    ppid: u32,
    ticks: u64,
    rss_pages: u64,
}

/// `pid (comm) state ppid … utime stime … rss …`: `comm` may hold spaces and parentheses, so the
/// fields are counted after the last `)`. `thread::tid` is not part of `stat`.
fn parse_stat(text: &str) -> Option<ParsedStat<'_>> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let comm = &text[open + 1..close];
    let fields: Vec<&str> = text[close + 1..].split_whitespace().collect();
    // After `comm`: state(0), ppid(1) … utime(11), stime(12) … rss(21).
    let ppid = fields.get(1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let rss_pages = fields.get(21)?.parse::<u64>().unwrap_or(0);
    Some(ParsedStat {
        comm,
        ppid,
        ticks,
        rss_pages,
    })
}

/// The legacy `commandOf`: the basename of `argv[0]` plus the arguments, whitespace collapsed and
/// capped. Chromium rewrites its `cmdline` into one space-separated string, so a single entry is
/// split at the first ` --` as the legacy did.
fn command_of(path: &Path) -> String {
    let Ok(metadata) = fs::metadata(path) else {
        return String::new();
    };
    if metadata.len() > MAX_CMDLINE {
        return String::new();
    }
    let Ok(raw) = fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&raw);
    let parts: Vec<&str> = text.split('\0').filter(|part| !part.is_empty()).collect();
    let Some(program) = parts.first() else {
        return String::new();
    };
    if parts.len() == 1 {
        if let Some(at) = program.find(" --") {
            let (head, rest) = program.split_at(at);
            let args: Vec<&str> = rest.split_whitespace().collect();
            return rebuild(basename(head), &args);
        }
        return rebuild(basename(program), &[]);
    }
    rebuild(basename(program), &parts[1..])
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Turns a native Windows command line into the same `basename(argv[0]) + args` shape the other
/// platforms produce; an empty line stays empty (honest missing value).
pub fn normalize_windows_command_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (program, rest) = if let Some(after_quote) = trimmed.strip_prefix('"') {
        match after_quote.find('"') {
            Some(end) => (&after_quote[..end], after_quote[end + 1..].trim_start()),
            None => (trimmed, ""),
        }
    } else {
        match trimmed.find(char::is_whitespace) {
            Some(end) => (&trimmed[..end], trimmed[end..].trim_start()),
            None => (trimmed, ""),
        }
    };
    if program.is_empty() {
        return String::new();
    }
    let args: Vec<&str> = rest.split_whitespace().collect();
    rebuild(basename(program), &args)
}

fn rebuild(program: &str, args: &[&str]) -> String {
    let args = args
        .iter()
        .map(|argument| argument.trim())
        .filter(|argument| !argument.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let text = if args.is_empty() {
        program.to_owned()
    } else {
        format!("{program} {args}")
    };
    text.chars().take(MAX_COMMAND_CHARS).collect()
}

/// Parses a `ps` cumulative CPU `time` field into hundredths of a second. Accepts
/// `[[dd-]hh:]mm:ss[.ff]` (and `mm:ss[.ff]` / `ss[.ff]`), the shapes BSD/macOS `ps` emits.
pub fn parse_ps_time(field: &str) -> Option<u64> {
    let text = field.trim();
    if text.is_empty() {
        return None;
    }
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) if !days.is_empty() && days.bytes().all(|b| b.is_ascii_digit()) => {
            (days.parse::<u64>().ok()?, rest)
        }
        Some(_) => return None,
        None => (0u64, text),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let seconds: f64 = match parts.as_slice() {
        [s] => parse_seconds_part(s)?,
        [m, s] => parse_whole(m)? as f64 * 60.0 + parse_seconds_part(s)?,
        [h, m, s] => {
            parse_whole(h)? as f64 * 3600.0
                + parse_whole(m)? as f64 * 60.0
                + parse_seconds_part(s)?
        }
        _ => return None,
    };
    let total = days as f64 * 86_400.0 + seconds;
    if !total.is_finite() || total < 0.0 {
        return None;
    }
    Some((total * CPU_TICKS_PER_SECOND).round() as u64)
}

fn parse_whole(token: &str) -> Option<u64> {
    let token = token.trim();
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()))
        .then(|| token.parse::<u64>().ok())
        .flatten()
}

fn parse_seconds_part(token: &str) -> Option<f64> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let mut dot = false;
    for byte in token.bytes() {
        if byte == b'.' && !dot {
            dot = true;
        } else if !byte.is_ascii_digit() {
            return None;
        }
    }
    token
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// Parses `ps -axo pid=,ppid=,time=,rss=,comm=,args=` output into portable rows. Pure so the
/// macOS/BSD format is tested on any host.
pub fn parse_ps_table(text: &str) -> Vec<ProcessRow> {
    text.lines().filter_map(parse_ps_row).collect()
}

fn parse_ps_row(line: &str) -> Option<ProcessRow> {
    let mut rest = line.trim();
    if rest.is_empty() {
        return None;
    }
    let mut tokens = [""; 4];
    for slot in &mut tokens {
        let end = rest.find(char::is_whitespace)?;
        let token = &rest[..end];
        if token.is_empty() {
            return None;
        }
        *slot = token;
        rest = rest[end..].trim_start();
    }
    let pid = tokens[0].parse::<u32>().ok()?;
    let ppid = tokens[1].parse::<u32>().ok()?;
    let cpu_ticks = parse_ps_time(tokens[2]);
    let rss_kb = tokens[3].parse::<u64>().ok();
    if rest.is_empty() {
        return None;
    }
    let (executable, command_line) = crate::platform::sys::split_comm_args(rest);
    if executable.is_empty() {
        return None;
    }
    let program = basename(&executable);
    let tail = if let Some(tail) = command_line.strip_prefix(executable.as_str()) {
        Some(tail.trim_start())
    } else {
        let mut parts = command_line.split_whitespace();
        let first = parts.next().unwrap_or("");
        (basename(first) == program)
            .then(|| command_line[first.len()..].trim_start())
    };
    let args: Vec<&str> = tail.unwrap_or("").split_whitespace().collect();
    let command = if command_line.trim().is_empty() || tail.is_none() {
        rebuild(program, &[])
    } else {
        rebuild(program, &args)
    };
    Some(ProcessRow {
        pid,
        ppid,
        comm: program.to_owned(),
        command,
        cpu_ticks,
        rss_kb,
    })
}

#[cfg(target_os = "macos")]
fn read_macos_ps_table() -> Option<Vec<ProcessRow>> {
    use std::process::{Command, Stdio};
    let program = resolve_ps()?;
    let output = Command::new(program)
        .args(["-axo", "pid=,ppid=,time=,rss=,comm=,args="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse_ps_table(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(target_os = "macos")]
fn resolve_ps() -> Option<std::path::PathBuf> {
    crate::platform::which::which("ps").or_else(|| {
        ["/bin/ps", "/usr/bin/ps"]
            .into_iter()
            .map(std::path::PathBuf::from)
            .find(|path| path.is_file())
    })
}

