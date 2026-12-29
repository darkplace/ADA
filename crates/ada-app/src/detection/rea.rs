//! REA and Node detection with per-OS candidates and the portable `which` lookup.
//!
//! Replaces ADA's fixed Linux paths (`~/.local/share/rea`, `/usr/bin/node`) with native
//! candidate folders plus PATH/usual-folder discovery. State, directory, version, node and error
//! are reported honestly; nothing is installed, executed or invented here.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::platform::dirs::{Dirs, TargetOs};

/// Maps the platform OS model to `ada-store`'s data-directory OS model.
fn path_os(os: TargetOs) -> ada_store::PathOs {
    match os {
        TargetOs::Linux => ada_store::PathOs::Linux,
        TargetOs::MacOs => ada_store::PathOs::MacOs,
        TargetOs::Windows => ada_store::PathOs::Windows,
        TargetOs::Other => ada_store::PathOs::Other,
    }
}

/// Path of the REA CLI entrypoint relative to its installation folder.
pub const REA_ENTRYPOINT: &str = "node_modules/rea-agents/scripts/rea.mjs";

/// The only `rea-agents` version this build supports, verifies and mounts.
pub const REA_VERSION: &str = "7.2.0";

/// The Node.js `engines.node` range declared by REA 7.2.0 (`rea-agents@7.2.0` package.json).
pub const REA_NODE_RANGE: &str = "^22.23.4 || ^24.22.1 || >=26.12.1";

/// Semver limits of [`node_version_satisfies`]: it reads an exact `vMAJOR.MINOR.PATCH` (or
/// `MAJOR.MINOR.PATCH`) release version, with no pre-release or build suffix, and evaluates the
/// three declared ranges `^22.23.4`, `^24.22.1` and `>=26.12.1` numerically.
fn parse_release(version: &str) -> Option<(u64, u64, u64)> {
    let trimmed = version.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let token = trimmed.split_whitespace().next()?;
    if token.contains('-') || token.contains('+') {
        return None;
    }
    let mut parts = token.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// True when `node --version` satisfies `^22.23.4 || ^24.22.1 || >=26.12.1`.
pub fn node_version_satisfies(version: &str) -> bool {
    let Some((major, minor, patch)) = parse_release(version) else {
        return false;
    };
    match major {
        22 => minor > 23 || (minor == 23 && patch >= 4),
        24 => minor > 22 || (minor == 22 && patch >= 1),
        26 => minor > 12 || (minor == 12 && patch >= 1),
        major => major > 26,
    }
}

/// Runs `node --version` and returns its trimmed output, or why it could not run.
pub fn node_version(node: &Path) -> Result<String, String> {
    const TIMEOUT: Duration = Duration::from_secs(2);
    let mut command = Command::new(node);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::process::hide_console_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() >= TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "node --version timed out after {} ms",
                        TIMEOUT.as_millis()
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("node --version exited with {}", output.status)
        } else {
            stderr
        });
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        return Err("node --version returned no output".into());
    }
    Ok(text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaState {
    Ok,
    Unavailable,
}

impl ReaState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The honest REA detection result carried by `snapshot.detection.rea`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaStatus {
    pub state: ReaState,
    pub directory: Option<PathBuf>,
    pub version: Option<String>,
    pub node: Option<PathBuf>,
    pub error: Option<String>,
}

impl ReaStatus {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "state": self.state.as_str(),
            "directory": self.directory.as_ref().map(|path| path.display().to_string()),
            "version": self.version,
            "node": self.node.as_ref().map(|path| path.display().to_string()),
            "error": self.error,
        })
    }
}

/// Candidate installation folders for REA on `os`.
pub fn candidate_dirs(
    os: TargetOs,
    env: impl Fn(&str) -> Option<OsString>,
) -> Vec<PathBuf> {
    let dirs = Dirs::resolve(os, &env);
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut push = |path: Option<PathBuf>| {
        if let Some(path) = path
            && !path.as_os_str().is_empty()
            && !candidates.contains(&path)
        {
            candidates.push(path);
        }
    };
    // ADA's own data directory (where `ada.tooling.install` puts REA): the shared rule in
    // `ada-store::paths` for the simulated OS. `ADA_DATA_DIR` wins, then `XDG_CONFIG_HOME/ADA`;
    // Linux/macOS keep `~/.config/ADA` and Windows uses `%APPDATA%/ADA` (with USERPROFILE/HOME
    // fallbacks). No duplicated precedence lives here.
    let ada_data = ada_store::data_dir_from_lookup(path_os(os), &env).ok();
    push(ada_data.map(|data| data.join("rea")));
    match os {
        TargetOs::Linux | TargetOs::Other => {
            push(dirs.data.as_ref().map(|data| data.join("rea")));
            push(Some(PathBuf::from("/opt/rea")));
            push(Some(PathBuf::from("/usr/local/share/rea")));
        }
        TargetOs::MacOs => {
            push(dirs.data.as_ref().map(|data| data.join("rea")));
            push(Some(PathBuf::from("/Applications/rea")));
            push(Some(PathBuf::from("/Users/Shared/rea")));
        }
        TargetOs::Windows => {
            push(dirs.cache.as_ref().map(|cache| cache.join("rea")));
            push(
                dirs.cache
                    .as_ref()
                    .map(|cache| cache.join("Programs").join("rea")),
            );
        }
    }
    candidates
}

/// Reads REA's installed version from `node_modules/rea-agents/package.json` or `package.json`.
pub fn version_at(directory: &Path) -> Option<String> {
    for candidate in [
        directory.join("node_modules/rea-agents/package.json"),
        directory.join("package.json"),
    ] {
        let Ok(bytes) = crate::platform::fs::read_file_capped(&candidate, 1 << 20) else {
            continue;
        };
        if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(version) = parsed
                .get("version")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        {
            return Some(version.to_owned());
        }
    }
    None
}

fn find_node(find: &impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    find("node").or_else(|| find("node.exe"))
}

/// Detects REA on this computer, using the OS candidates and the portable `which` lookup.
pub fn probe() -> ReaStatus {
    let os = TargetOs::current();
    probe_with_node_version(
        os,
        |key| std::env::var_os(key),
        |program| crate::platform::which::which(program),
        node_version,
    )
}

/// [`probe`] with injected environment/lookup for tests and OS simulation.
#[allow(dead_code)]
pub fn probe_with(
    os: TargetOs,
    env: impl Fn(&str) -> Option<OsString>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> ReaStatus {
    probe_with_node_version(os, env, find, node_version)
}

/// [`probe_with`] with an injected Node version probe (tests never execute a real Node).
pub fn probe_with_node_version(
    os: TargetOs,
    env: impl Fn(&str) -> Option<OsString>,
    find: impl Fn(&str) -> Option<PathBuf>,
    version_of: impl Fn(&Path) -> Result<String, String>,
) -> ReaStatus {
    let mut candidates = candidate_dirs(os, &env);
    if let Some(bin) = find("rea")
        && let Some(parent) = bin.parent()
        && !parent.as_os_str().is_empty()
        && !candidates.iter().any(|candidate| candidate == parent)
        && parent
            .join(REA_ENTRYPOINT)
            .is_file()
    {
        candidates.insert(0, parent.to_path_buf());
    }
    let node = find_node(&find);
    let directory = candidates
        .iter()
        .find(|dir| dir.join(REA_ENTRYPOINT).is_file())
        .cloned()
        .or_else(|| candidates.iter().find(|dir| dir.is_dir()).cloned());
    let Some(directory) = directory else {
        let searched = candidates
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return ReaStatus {
            state: ReaState::Unavailable,
            directory: None,
            version: None,
            node,
            error: Some(format!(
                "REA {REA_VERSION} is not installed: not found in the usual locations (searched: {searched})"
            )),
        };
    };
    let version = version_at(&directory);
    if !directory.join(REA_ENTRYPOINT).is_file() {
        return ReaStatus {
            state: ReaState::Unavailable,
            directory: Some(directory.clone()),
            version,
            node,
            error: Some(format!(
                "REA entrypoint missing ({REA_ENTRYPOINT}) at {}",
                directory.display()
            )),
        };
    }
    if version.as_deref() != Some(REA_VERSION) {
        let error = match &version {
            Some(observed) => format!("REA version {observed} does not match {REA_VERSION}"),
            None => format!("REA {REA_VERSION} installation required (version not declared)"),
        };
        return ReaStatus {
            state: ReaState::Unavailable,
            directory: Some(directory),
            version,
            node,
            error: Some(error),
        };
    }
    let Some(node_path) = node else {
        return ReaStatus {
            state: ReaState::Unavailable,
            directory: Some(directory),
            version,
            node: None,
            error: Some("Node.js executable not found (node)".into()),
        };
    };
    match version_of(&node_path) {
        Ok(raw) => {
            if !node_version_satisfies(&raw) {
                return ReaStatus {
                    state: ReaState::Unavailable,
                    directory: Some(directory),
                    version,
                    node: Some(node_path),
                    error: Some(format!(
                        "Node.js {raw} does not satisfy REA 7.2.0 engine range {REA_NODE_RANGE}"
                    )),
                };
            }
        }
        Err(error) => {
            return ReaStatus {
                state: ReaState::Unavailable,
                directory: Some(directory),
                version,
                node: Some(node_path.clone()),
                error: Some(format!(
                    "cannot run Node.js at {}: {error}",
                    node_path.display()
                )),
            };
        }
    }
    ReaStatus {
        state: ReaState::Ok,
        directory: Some(directory),
        version,
        node: Some(node_path),
        error: None,
    }
}

/// The preferred existing REA folder, used for the analysis mount: only an installation whose
/// declared version is exactly 7.2.0 and that has its entrypoint is accepted.
pub fn directory() -> Option<PathBuf> {
    directory_with(
        TargetOs::current(),
        |key| std::env::var_os(key),
        |program| crate::platform::which::which(program),
    )
}

#[allow(dead_code)]
fn directory_with(
    os: TargetOs,
    env: impl Fn(&str) -> Option<OsString>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let mut candidates = candidate_dirs(os, &env);
    if let Some(bin) = find("rea")
        && let Some(parent) = bin.parent()
        && !parent.as_os_str().is_empty()
        && !candidates.iter().any(|candidate| candidate == parent)
        && parent.join(REA_ENTRYPOINT).is_file()
    {
        candidates.insert(0, parent.to_path_buf());
    }
    candidates.into_iter().find(|dir| {
        dir.join(REA_ENTRYPOINT).is_file() && version_at(dir).as_deref() == Some(REA_VERSION)
    })
}

/// The discovered Node executable, if any.
pub fn node() -> Option<PathBuf> {
    crate::platform::which::which("node")
        .or_else(|| crate::platform::which::which("node.exe"))
}

/// Text to show in prompts/check messages for the Node executable.
pub fn node_display() -> String {
    node()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "node".to_owned())
}

