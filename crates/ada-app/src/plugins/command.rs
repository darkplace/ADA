//! Portable command resolution and shell invocation planning shared by the plugin supervisor's
//! transport, settings servers and lifecycle hooks.
//!
//! Resolution rules:
//! * A command with `/` or `\` is resolved inside the plugin folder: canonical containment under
//!   the folder root and a regular file (native executable or a script extension for the OS).
//! * A bare name is searched on the supplied PATH with the OS separator (`:` Unix, `;` Windows)
//!   and, on Windows, the `PATHEXT` extensions.
//! * Executability is checked per OS: the Unix execute bit (except `.sh`, which runs through
//!   `sh`), or an executable/script extension on Windows (no `0o111` there).
//!
//! Execution planning picks the interpreter for the script extension: `sh` on Unix for `.sh`,
//! native binaries directly, and on Windows `cmd.exe` for `.cmd`/`.bat`, PowerShell/`pwsh` for
//! `.ps1`, and direct execution for `.exe`/`.com`. Arguments are never concatenated unquoted:
//! Unix shells and native programs receive the argv vector, `cmd` arguments are quoted and
//! `cmd`-unsafe values are refused, PowerShell arguments are single-quoted and escaped.
//! Missing shell or an unsupported script yields `None`, which callers surface as `ok: false` /
//! a spawn error instead of guessing another interpreter.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::platform::dirs::TargetOs;

pub const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// Which interpreter (if any) a resolved command needs on the target OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Native,
    PosixSh,
    Cmd,
    PowerShell,
}

/// Resolved interpreters for one target OS. Absent fields mean the OS does not provide it or the
/// lookup did not find it; planning then returns `None` honestly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellPrograms {
    pub sh: Option<PathBuf>,
    pub cmd: Option<PathBuf>,
    pub powershell: Option<PathBuf>,
}

/// A ready-to-spawn invocation: program plus argv, and on Windows the raw `cmd.exe` command line
/// when the shell needs exact quoting outside Rust's argv escaping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub shell: ShellKind,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// On Windows, appended with `CommandExt::raw_arg`; ignored elsewhere.
    pub raw_command: Option<String>,
}

/// Resolves a command for the running OS using the plugin PATH and the OS `PATHEXT`.
pub fn resolve_command_current(
    command: &str,
    folder: &Path,
    path: Option<&str>,
) -> Option<PathBuf> {
    resolve_command_for(
        command,
        folder,
        path,
        TargetOs::current(),
        current_pathext().as_deref(),
    )
}

/// Pure resolution with explicit OS and `PATHEXT` so the rules are tested off their target.
pub fn resolve_command_for(
    command: &str,
    folder: &Path,
    path: Option<&str>,
    platform: TargetOs,
    pathext: Option<&str>,
) -> Option<PathBuf> {
    if command.trim().is_empty() {
        return None;
    }
    if command.contains('/') || command.contains('\\') {
        // Reject UNC/device prefixes and escaped absolute paths lexically before touching the
        // filesystem: a `\\server\share` path must not trigger an SMB lookup just to fail.
        if has_unc_or_device_prefix(command)
            || !lexically_contained_under(command, folder, platform)
        {
            return None;
        }
        let declared = Path::new(command);
        let candidate = if is_absolute_for(command, platform) {
            declared.to_path_buf()
        } else {
            folder.join(declared)
        };
        let root = folder.canonicalize().ok()?;
        let resolved = candidate.canonicalize().ok()?;
        if !resolved.starts_with(&root) || !is_command_file(&resolved, platform) {
            return None;
        }
        return Some(resolved);
    }
    let path = path?;
    let separator = if platform == TargetOs::Windows {
        ';'
    } else {
        ':'
    };
    for dir in path.split(separator) {
        if platform != TargetOs::Windows && dir.is_empty() {
            continue;
        }
        let base = Path::new(if dir.is_empty() { "." } else { dir }).join(command);
        for candidate in candidates(&base, platform, pathext) {
            if is_command_file(&candidate, platform) {
                return Some(candidate);
            }
        }
    }
    None
}

fn has_unc_or_device_prefix(command: &str) -> bool {
    let mut chars = command.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('/' | '\\'), Some('/' | '\\'))
    )
}

fn is_separator(ch: char) -> bool {
    ch == '/' || ch == '\\'
}

fn is_absolute_for(path: &str, platform: TargetOs) -> bool {
    match platform {
        TargetOs::Windows => {
            if path.starts_with('/') || path.starts_with('\\') {
                return true;
            }
            let bytes = path.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && is_separator(bytes[2] as char)
        }
        _ => path.starts_with('/'),
    }
}

/// Splits a path lexically on both separators, dropping empty and `.` parts; `..` pops and fails
/// when it would climb above the starting point (for relative paths).
fn normalize_relative_lexical(path: &str) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for part in path.split(is_separator).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            out.pop()?;
        } else {
            out.push(part.to_owned());
        }
    }
    Some(out)
}

fn normalize_absolute_lexical(path: &str, platform: TargetOs) -> Option<(String, Vec<String>)> {
    if !is_absolute_for(path, platform) {
        return None;
    }
    let (prefix, rest) = match platform {
        TargetOs::Windows => {
            let bytes = path.as_bytes();
            if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
                (
                    path[..2].to_ascii_lowercase(),
                    &path[2..],
                )
            } else {
                // Root-relative `\foo` and Unix absolute paths carry no drive prefix.
                (String::new(), path)
            }
        }
        _ => (String::new(), path),
    };
    let mut parts: Vec<String> = Vec::new();
    for part in rest.split(is_separator).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part.to_owned());
        }
    }
    Some((prefix, parts))
}

fn same_component(left: &str, right: &str, platform: TargetOs) -> bool {
    if platform == TargetOs::Windows {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn starts_with_components(path: &[String], root: &[String], platform: TargetOs) -> bool {
    path.len() >= root.len()
        && root
            .iter()
            .zip(path.iter())
            .all(|(left, right)| same_component(left, right, platform))
}

/// Lexical containment before any filesystem access: relative separator paths may not climb out
/// with `..`; absolute paths must lexically sit under the plugin folder (which itself must be an
/// absolute path of the target OS).
fn lexically_contained_under(command: &str, folder: &Path, platform: TargetOs) -> bool {
    if is_absolute_for(command, platform) {
        let folder_str = folder.to_string_lossy();
        let Some((command_prefix, command_parts)) =
            normalize_absolute_lexical(command, platform)
        else {
            return false;
        };
        let Some((folder_prefix, folder_parts)) =
            normalize_absolute_lexical(&folder_str, platform)
        else {
            return false;
        };
        return same_component(&command_prefix, &folder_prefix, platform)
            && starts_with_components(&command_parts, &folder_parts, platform);
    }
    normalize_relative_lexical(command).is_some()
}

fn candidates(base: &Path, platform: TargetOs, pathext: Option<&str>) -> Vec<PathBuf> {
    if platform != TargetOs::Windows {
        return vec![base.to_path_buf()];
    }
    let mut out = Vec::new();
    if base.extension().is_none() {
        let extensions = pathext
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(DEFAULT_PATHEXT);
        for extension in extensions.split(';').filter(|extension| !extension.is_empty()) {
            let mut name = base.as_os_str().to_os_string();
            name.push(extension.to_ascii_lowercase());
            out.push(PathBuf::from(name));
        }
    }
    out.push(base.to_path_buf());
    out
}

fn is_command_file(path: &Path, platform: TargetOs) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match platform {
        TargetOs::Windows => matches!(
            extension.as_str(),
            "exe" | "com" | "cmd" | "bat" | "ps1"
        ),
        _ => extension == "sh" || has_exec_bit(&metadata),
    }
}

fn has_exec_bit(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn current_pathext() -> Option<String> {
    #[cfg(windows)]
    {
        Some(
            std::env::var("PATHEXT")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_PATHEXT.to_owned()),
        )
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The interpreters the running OS actually provides, resolved through `platform::which` and the
/// OS's own base locations when they exist (`COMSPEC`, `SystemRoot`, `/bin/sh` as a real-file
/// fallback, never a hard-coded assumption outside the OS's base directory).
pub fn current_shells() -> ShellPrograms {
    ShellPrograms {
        sh: resolve_sh(),
        cmd: resolve_cmd(),
        powershell: resolve_powershell(),
    }
}

#[cfg(unix)]
fn resolve_sh() -> Option<PathBuf> {
    use crate::platform::which::which;
    which("sh").or_else(|| {
        ["/bin/sh", "/usr/bin/sh"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    })
}

#[cfg(not(unix))]
fn resolve_sh() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn resolve_cmd() -> Option<PathBuf> {
    use crate::platform::which::which;
    if let Some(comspec) = std::env::var_os("COMSPEC").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(comspec);
        if path.is_file() {
            return Some(path);
        }
    }
    for root_key in ["SystemRoot", "windir"] {
        if let Some(root) = std::env::var_os(root_key).filter(|value| !value.is_empty()) {
            let candidate = PathBuf::from(root).join("System32").join("cmd.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    which("cmd")
}

#[cfg(not(windows))]
fn resolve_cmd() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn resolve_powershell() -> Option<PathBuf> {
    use crate::platform::which::which;
    which("powershell").or_else(|| which("pwsh"))
}

#[cfg(not(windows))]
fn resolve_powershell() -> Option<PathBuf> {
    None
}

/// The interpreter a resolved file needs on `platform`; `None` means the script extension has no
/// known runner on that OS.
pub fn shell_kind_for(script: &Path, platform: TargetOs) -> Option<ShellKind> {
    let extension = script
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match platform {
        TargetOs::Windows => match extension.as_str() {
            "exe" | "com" => Some(ShellKind::Native),
            "cmd" | "bat" => Some(ShellKind::Cmd),
            "ps1" => Some(ShellKind::PowerShell),
            _ => None,
        },
        _ => {
            if extension == "sh" {
                Some(ShellKind::PosixSh)
            } else {
                Some(ShellKind::Native)
            }
        }
    }
}

/// Plans how to invoke `script` with `args` on `platform` given the resolved shell programs.
/// Pure so every OS path (quoting and shell selection) is testable on Linux.
pub fn plan_invocation(
    script: &Path,
    args: &[String],
    platform: TargetOs,
    shells: &ShellPrograms,
) -> Option<Invocation> {
    let kind = shell_kind_for(script, platform)?;
    match kind {
        ShellKind::Native => Some(Invocation {
            shell: ShellKind::Native,
            program: script.to_path_buf(),
            args: args.iter().map(OsString::from).collect(),
            raw_command: None,
        }),
        ShellKind::PosixSh => {
            let program = shells.sh.clone()?;
            let mut argv = Vec::with_capacity(args.len() + 1);
            argv.push(script.as_os_str().to_os_string());
            argv.extend(args.iter().map(OsString::from));
            Some(Invocation {
                shell: ShellKind::PosixSh,
                program,
                args: argv,
                raw_command: None,
            })
        }
        ShellKind::Cmd => {
            let program = shells.cmd.clone()?;
            let inner = cmd_command_line(script, args)?;
            Some(Invocation {
                shell: ShellKind::Cmd,
                program,
                args: vec![
                    OsString::from("/D"),
                    OsString::from("/V:OFF"),
                    OsString::from("/C"),
                ],
                // cmd.exe strips the first and last quote of the `/C` remainder; wrapping the
                // whole quoted script+args pair keeps the inner quoting intact.
                raw_command: Some(format!("\"{inner}\"")),
            })
        }
        ShellKind::PowerShell => {
            let program = shells.powershell.clone()?;
            let line = powershell_command_line(script, args)?;
            Some(Invocation {
                shell: ShellKind::PowerShell,
                program,
                args: vec![
                    OsString::from("-NoLogo"),
                    OsString::from("-NoProfile"),
                    OsString::from("-NonInteractive"),
                    OsString::from("-ExecutionPolicy"),
                    OsString::from("Bypass"),
                    OsString::from("-Command"),
                    OsString::from(line),
                ],
                raw_command: None,
            })
        }
    }
}

/// Plans for the running OS using the interpreters really available here.
pub fn plan_for_current(script: &Path, args: &[String]) -> Option<Invocation> {
    plan_invocation(
        script,
        args,
        TargetOs::current(),
        &current_shells(),
    )
}

/// Builds a `Command` for a planned invocation, attaching the raw `cmd` command line on Windows.
pub fn to_command(invocation: &Invocation) -> Command {
    let mut command = Command::new(&invocation.program);
    command.args(&invocation.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Some(raw) = &invocation.raw_command {
            command.raw_arg(raw);
        }
    }
    command
}

/// Quotes one argument for `cmd.exe`: wrapped in double quotes; values cmd cannot carry
/// unambiguously (embedded quotes, `%` expansion, newlines) are refused with `None`.
pub fn quote_cmd_arg(arg: &str) -> Option<String> {
    if arg.chars().any(|ch| {
        matches!(
            ch,
            '"' | '%'
                | '!'
                | '&'
                | '|'
                | '<'
                | '>'
                | '^'
                | '('
                | ')'
                | '@'
                | '\0'
                | '\r'
                | '\n'
        )
    }) {
        return None;
    }
    Some(format!("\"{arg}\""))
}

fn cmd_command_line(script: &Path, args: &[String]) -> Option<String> {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_cmd_arg(&script.to_string_lossy())?);
    for arg in args {
        parts.push(quote_cmd_arg(arg)?);
    }
    Some(parts.join(" "))
}

/// Quotes one argument as a PowerShell single-quoted string (`'` doubled); newlines and NUL are
/// refused so no multi-line command can slip through.
pub fn quote_powershell_arg(arg: &str) -> Option<String> {
    if arg.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')) {
        return None;
    }
    Some(format!("'{}'", arg.replace('\'', "''")))
}

fn powershell_command_line(script: &Path, args: &[String]) -> Option<String> {
    let mut line = format!("& {}", quote_powershell_arg(&script.to_string_lossy())?);
    for arg in args {
        line.push(' ');
        line.push_str(&quote_powershell_arg(arg)?);
    }
    Some(line)
}

