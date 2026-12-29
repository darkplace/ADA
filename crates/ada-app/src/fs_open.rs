//! Opening and revealing paths with the system's file manager. The views post `ada.fs.openPath` or
//! `ada.fs.revealPath` with `{ path }`; the shell answers with the `ada.fs.opened` host event,
//! `{ action, ok, path, error? }`, where `action` is the name of the post that was answered.
//!
//! The path must be absolute, canonicalize inside a host-supplied project/downloads root, and
//! must not be executable when opening a file. The absolute opener is spawned without a shell and is not waited
//! for, so the event thread never blocks. Nothing is launched for a path that fails validation.
//! Like `ada.task.history` this is not a write: it never touches the snapshot revision.
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::Deserialize;
use serde_json::{Value, json};

/// The posts the views send, and the host event that answers both.
pub const OPEN: &str = "ada.fs.openPath";
pub const REVEAL: &str = "ada.fs.revealPath";
pub const REPLY: &str = "ada.fs.opened";

/// Both posts, for the registration in the NSH host.
pub const COMMANDS: [&str; 2] = [OPEN, REVEAL];

/// `ada.fs.openPath` and `ada.fs.revealPath` data. New callers name `{ projectId, path }` with a
/// project-relative `path` resolved in Rust; absolute `{ path }` remains accepted for the older
/// browser/downloads and project-folder callers (checked against the host roots).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    #[serde(default)]
    pub project_id: Option<String>,
    pub path: String,
}

/// Why a request did not launch anything.
#[derive(Debug, thiserror::Error)]
pub enum FsOpenError {
    #[error("Malformed request: {0}")]
    Malformed(String),
    #[error("The path is empty.")]
    Empty,
    #[error("Path is outside the project and app downloads, or is executable.")]
    Forbidden,
    #[error("The path is not absolute: {0}")]
    NotAbsolute(String),
    #[error("Unknown project: {0}")]
    UnknownProject(String),
    #[error("{0}")]
    Rejected(String),
    #[error("The path does not exist: {path} ({source})")]
    Missing { path: String, source: io::Error },
    #[error("Cannot launch {opener}: {source}")]
    Launch {
        opener: &'static str,
        source: io::Error,
    },
}

/// The systems with a file manager launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    /// The platform this binary was built for.
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    /// The portable program name that opens a path: `xdg-open`, `open` or `explorer.exe`.
    /// [`spawn`] resolves it through `PATH` with per-OS fallbacks instead of a fixed path.
    pub const fn opener(self) -> &'static str {
        match self {
            Self::Linux => "xdg-open",
            Self::MacOs => "open",
            Self::Windows => "explorer.exe",
        }
    }
}

/// What is run: the opener and the exact argv it receives. Pure so every platform's plan is
/// testable from any host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub opener: &'static str,
    pub args: Vec<std::ffi::OsString>,
}

/// The path an action opens for the POSIX openers. Opening goes to `path` itself; revealing goes
/// to the folder itself when `path` is a directory, and to the containing folder when it is a
/// file. Windows selects the file itself in Explorer instead (see [`plan`]).
pub fn target(action: &str, path: &Path, is_dir: bool) -> PathBuf {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    match parent {
        Some(parent) if action == REVEAL && !is_dir => parent.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

/// Normalises the launch target for the platform that will run the opener. Windows `explorer.exe`
/// does not accept the verbatim `\\?\` prefix that `canonicalize` returns: `\\?\C:\...` becomes
/// `C:\...` and `\\?\UNC\server\share\...` becomes `\\server\share\...`. The canonical path is
/// still the one used for validation and root containment; only the argument changes. Pure, so
/// every platform's plan is testable from any host.
pub fn display_target(platform: Platform, path: &Path) -> PathBuf {
    if platform != Platform::Windows {
        return path.to_path_buf();
    }
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return path.to_path_buf();
    };
    if let Some(unc) = rest
        .strip_prefix("UNC\\")
        .or_else(|| rest.strip_prefix("unc\\"))
    {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    PathBuf::from(rest)
}

/// The launch for `action` on `path`; pure, so every platform is testable from any host.
///
/// Windows uses the resolved `explorer.exe` for both actions, with the verbatim `\\?\` prefix
/// stripped by [`display_target`]:
/// * open: `explorer.exe <path>` lets the default handler open the file/folder (executables are
///   blocked before the plan in [`run_in_projects`]);
/// * reveal file: `explorer.exe /select, <path>` (two argv entries, so `Command` quotes only the
///   path when it contains spaces and Explorer selects the item);
/// * reveal folder: `explorer.exe <folder>` opens the folder.
/// Linux/macOS keep `target()` and their opener (`xdg-open`/`open`), revealing a file through its
/// containing folder.
pub fn plan(platform: Platform, action: &str, path: &Path, is_dir: bool) -> Launch {
    let opener = platform.opener();
    let args = match platform {
        Platform::Windows if action == REVEAL && !is_dir => vec![
            std::ffi::OsString::from("/select,"),
            display_target(platform, path).into_os_string(),
        ],
        Platform::Windows => vec![display_target(platform, path).into_os_string()],
        Platform::Linux | Platform::MacOs => {
            vec![target(action, path, is_dir).into_os_string()]
        }
    };
    Launch { opener, args }
}

/// Parses and validates a request: either a project-relative path (resolved with `PathBuf` inside
/// the stored project folder) or an absolute path. Returns the canonical path and whether it is a
/// directory.
pub fn validate(
    data: Value,
    projects: &[(String, PathBuf)],
) -> Result<(PathBuf, bool), FsOpenError> {
    let request: Request =
        serde_json::from_value(data).map_err(|error| FsOpenError::Malformed(error.to_string()))?;
    if request.path.trim().is_empty() {
        return Err(FsOpenError::Empty);
    }
    let project_id = request
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let path = if let Some(project_id) = project_id {
        let folder = projects
            .iter()
            .find(|(id, _)| id == project_id)
            .map(|(_, folder)| folder)
            .ok_or_else(|| FsOpenError::UnknownProject(project_id.to_owned()))?;
        let root = crate::work::Root::open(folder)
            .map_err(|error| FsOpenError::Rejected(error.to_string()))?;
        root.resolve_path(&request.path)
            .map_err(|error| FsOpenError::Rejected(error.to_string()))?
    } else {
        let path = PathBuf::from(&request.path);
        if !path.is_absolute() {
            return Err(FsOpenError::NotAbsolute(request.path));
        }
        path.canonicalize().map_err(|source| FsOpenError::Missing {
            path: path.display().to_string(),
            source,
        })?
    };
    let metadata = std::fs::metadata(&path).map_err(|source| FsOpenError::Missing {
        path: request.path,
        source,
    })?;
    Ok((path, metadata.is_dir()))
}

fn executable(path: &Path) -> bool {
    use std::io::Read;
    if crate::platform::fs::has_unix_exec_bit(path) {
        return true;
    }
    let mut header = [0u8; 4];
    if let Ok(mut file) = std::fs::File::open(path) {
        let _ = file.read(&mut header);
        if header.starts_with(b"#!") || header.starts_with(b"MZ") || header == *b"\x7fELF" {
            return true;
        }
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "py" | "pl"
            | "rb"
            | "fish"
            | "zsh"
            | "ksh"
            | "command"
            | "lnk"
            | "reg"
            | "scpt"
            | "pkg"
            | "dmg"
            | "desktop"
            | "exe"
            | "com"
            | "bat"
            | "cmd"
            | "ps1"
            | "sh"
            | "bash"
            | "app"
            | "appimage"
            | "msi"
            | "scr"
            | "js"
            | "vbs"
            | "jar"
    )
}

/// Runs the opener without a shell and without waiting for it, with null stdio so it does not
/// inherit the app's descriptors.
pub fn spawn(launch: &Launch) -> io::Result<()> {
    let program = crate::platform::desktop::resolve_opener(launch.opener);
    Command::new(program)
        .args(&launch.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Validates `data`, launches through `launcher` and builds the reply. `launcher` is [`spawn`] in
/// the shell; tests give it one that records instead of running anything. Absolute requests are
/// checked against `roots`; project-relative requests are resolved and confined by the stored
/// project folder.
pub fn run(
    platform: Platform,
    action: &str,
    data: &Value,
    roots: &[PathBuf],
    launcher: impl FnOnce(&Launch) -> io::Result<()>,
) -> Value {
    run_in_projects(platform, action, data, &[], roots, launcher)
}

/// Like [`run`] with the stored projects available for `{ projectId, path }` requests.
pub fn run_in_projects(
    platform: Platform,
    action: &str,
    data: &Value,
    projects: &[(String, PathBuf)],
    roots: &[PathBuf],
    launcher: impl FnOnce(&Launch) -> io::Result<()>,
) -> Value {
    let relative = data
        .get("projectId")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|id| !id.is_empty());
    let result = validate(data.clone(), projects).and_then(|(path, is_dir)| {
        if !is_dir && !path.is_file() {
            return Err(FsOpenError::Forbidden);
        }
        let outside = if relative {
            false
        } else {
            !roots
                .iter()
                .filter_map(|r| r.canonicalize().ok())
                .any(|root| root != Path::new("/") && path.starts_with(root))
        };
        if outside || (action == OPEN && !is_dir && executable(&path)) {
            return Err(FsOpenError::Forbidden);
        }
        let launch = plan(platform, action, &path, is_dir);
        launcher(&launch).map_err(|source| FsOpenError::Launch {
            opener: launch.opener,
            source,
        })
    });
    reply(action, data, result)
}

/// `{ action, ok, path, error? }`. `path` is what the request named, when it named one.
pub fn reply(action: &str, data: &Value, result: Result<(), FsOpenError>) -> Value {
    let path = data.get("path").and_then(Value::as_str);
    match result {
        Ok(()) => json!({ "action": action, "ok": true, "path": path }),
        Err(error) => json!({
            "action": action,
            "ok": false,
            "path": path,
            "error": error.to_string(),
        }),
    }
}

/// The shell's entry point: the real platform, the real opener.
pub fn handle(action: &str, data: &Value, roots: &[PathBuf]) -> Value {
    run(Platform::current(), action, data, roots, spawn)
}

/// Shell entry point with the stored projects for `{ projectId, path }` requests.
pub fn handle_in_projects(
    action: &str,
    data: &Value,
    projects: &[(String, PathBuf)],
    roots: &[PathBuf],
) -> Value {
    run_in_projects(Platform::current(), action, data, projects, roots, spawn)
}

