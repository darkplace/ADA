//! Find programs on `PATH` and each OS's usual install folders, with no subprocess.
//!
//! Ported/adapted from `storytold/craft-anything` `crates/platform/src/which.rs`, licensed
//! MIT OR Apache-2.0. Copyright Craft Anything contributors. Adapted for ADA: the search
//! rules are kept identical (PATH order first, then usual per-OS folders, `PATHEXT` on Windows,
//! nvm/npm global prefixes, no subprocess) and exposed for testable OS simulation.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use super::dirs::TargetOs;

/// User-level folders registered at runtime by ADA's own installers (for example the Node.js
/// folder and npm user prefix extracted under `%LOCALAPPDATA%\ADA`). They are appended to the
/// effective search path of child processes so they never shadow system utilities; lookups of
/// `node`/`npm` promote them ahead of inherited entries so a user-level Node/npm still wins.
fn extra_dirs() -> &'static Mutex<Vec<PathBuf>> {
    static EXTRA: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
    EXTRA.get_or_init(|| Mutex::new(Vec::new()))
}

/// Registers folders that must be part of this process's lookup path and its children. Order is
/// preserved and duplicates are dropped.
pub fn add_search_dirs(dirs: &[PathBuf]) {
    if dirs.is_empty() {
        return;
    }
    let mut guard = extra_dirs()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let mut next: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !dir.as_os_str().is_empty() && !next.contains(dir) {
            next.push(dir.clone());
        }
    }
    for existing in guard.iter() {
        if !next.contains(existing) {
            next.push(existing.clone());
        }
    }
    *guard = next;
}

/// Snapshot of the runtime-registered folders, newest first.
fn current_extra_dirs() -> Vec<PathBuf> {
    let guard = extra_dirs()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    guard.clone()
}

fn is_node_npm_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "node" | "node.exe" | "npm" | "npm.cmd"
    )
}

/// The first match for `name` on the portable search path, or `name` itself when it is already
/// a path to an executable file.
pub fn which(name: &str) -> Option<PathBuf> {
    which_all(name).into_iter().next()
}

/// Every match for `name` on the portable search path, in order.
pub fn which_all(name: &str) -> Vec<PathBuf> {
    which_in(name, search_path_for(name))
}

/// `PATH` plus the usual folders for command-line programs, after it so the person's own order
/// wins. On Windows `%NAME%` references in PATH are expanded and `PATHEXT` extensions are used.
/// User-level ADA folders are appended (never prepended) so they cannot shadow system utilities.
pub fn search_path() -> Option<OsString> {
    search_path_for("")
}

fn search_path_for(name: &str) -> Option<OsString> {
    let platform = TargetOs::current();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let local_data = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            (cfg!(windows) && home.is_some())
                .then(|| home.as_ref().map(|h| h.join("AppData").join("Local")))
                .flatten()
        });
    let path = std::env::var_os("PATH");
    #[cfg(windows)]
    let path = path.map(|p| expand_vars(&p, |name| std::env::var_os(name)));
    let env_prefix = ["NPM_CONFIG_PREFIX", "npm_config_prefix"]
        .iter()
        .find_map(|key| std::env::var_os(key))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let nvm = home.as_deref().map(nvm_bins).unwrap_or_default();
    let mut dirs = compose_search_dirs(
        platform,
        path.as_deref(),
        home.as_deref(),
        local_data.as_deref(),
        env_prefix.as_deref(),
        &nvm,
    );
    let mut user_dirs = if platform == TargetOs::Windows {
        windows_ada_user_dirs(local_data.as_deref(), home.as_deref())
    } else {
        Vec::new()
    };
    for dir in current_extra_dirs() {
        if !user_dirs.contains(&dir) {
            user_dirs.push(dir);
        }
    }
    // Child processes and non-Node lookups see user-level ADA folders only at the end, after
    // system folders, so a file named powershell.exe/winget/opener in the user prefix cannot
    // shadow the real system utility. Only the explicit node/npm lookup promotes them.
    for dir in &user_dirs {
        if !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    if is_node_npm_name(name) && !user_dirs.is_empty() {
        let mut merged = user_dirs;
        for dir in dirs {
            if !merged.contains(&dir) {
                merged.push(dir);
            }
        }
        dirs = merged;
    }
    std::env::join_paths(dirs.iter())
        .ok()
        .or(path)
        .or_else(|| (!dirs.is_empty()).then(|| join_paths_fallback(&dirs)))
}

#[cfg(windows)]
fn expand_vars(path: &OsStr, var: impl Fn(&str) -> Option<OsString>) -> OsString {
    expand_vars_with(path, var)
}

/// Expands `%NAME%` references in a Windows PATH saved as plain text. A name that isn't set, or
/// a lone `%`, stays as written. Compiled everywhere so the rule is testable off Windows.
fn expand_vars_with(path: &OsStr, var: impl Fn(&str) -> Option<OsString>) -> OsString {
    let Some(text) = path.to_str().filter(|t| t.contains('%')) else {
        return path.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 && !after[..end].contains(';') => {
                let name = &after[..end];
                match var(name).and_then(|v| v.into_string().ok()) {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    OsString::from(out)
}

fn split_paths_for(path: &OsStr, platform: TargetOs) -> Vec<PathBuf> {
    if platform != TargetOs::Windows {
        return std::env::split_paths(path).collect();
    }
    #[cfg(windows)]
    {
        return std::env::split_paths(path).collect();
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy()
            .split(';')
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect()
    }
}

fn join_paths_fallback(dirs: &[PathBuf]) -> OsString {
    let mut out = OsString::new();
    for (index, dir) in dirs.iter().enumerate() {
        if index > 0 {
            out.push(if cfg!(windows) { ";" } else { ":" });
        }
        out.push(dir.as_os_str());
    }
    out
}

fn usual_home_dirs(platform: TargetOs) -> &'static [&'static str] {
    match platform {
        TargetOs::Windows => &[
            ".local/bin",
            "AppData/Roaming/npm",
            "AppData/Local/Microsoft/WinGet/Links",
            ".bun/bin",
            ".cargo/bin",
            ".opencode/bin",
            "AppData/Local/hermes/bin",
            ".grok/bin",
            "AppData/Local/Programs/DeepSeek Harness/resources/runtime/cli/bin",
            "bin",
        ],
        TargetOs::Linux | TargetOs::MacOs | TargetOs::Other => &[
            ".local/bin",
            ".claude/local",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
            ".cargo/bin",
            ".opencode/bin",
            ".grok/bin",
            "bin",
        ],
    }
}

fn usual_system_dirs(platform: TargetOs) -> &'static [&'static str] {
    match platform {
        TargetOs::MacOs => &[
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/homebrew/opt/rustup/bin",
            "/usr/local/opt/rustup/bin",
        ],
        TargetOs::Linux | TargetOs::Other => &["/usr/local/bin"],
        TargetOs::Windows => &[],
    }
}

fn windows_system_dirs_with(system_root: Option<&Path>, program_roots: &[&Path]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let root = system_root
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("C:/Windows"));
    dirs.push(
        root.join("System32")
            .join("WindowsPowerShell")
            .join("v1.0"),
    );
    if program_roots.is_empty() {
        let base = PathBuf::from("C:/Program Files");
        dirs.push(base.join("PowerShell").join("7"));
        dirs.push(base.join("WinGet").join("Links"));
        dirs.push(base.join("nodejs"));
    } else {
        for base in program_roots {
            dirs.push(base.join("PowerShell").join("7"));
            dirs.push(base.join("WinGet").join("Links"));
            dirs.push(base.join("nodejs"));
        }
    }
    let mut unique = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

fn windows_system_dirs() -> Vec<PathBuf> {
    let system_root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let program_roots: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"]
        .iter()
        .filter_map(|key| {
            std::env::var_os(key)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .collect();
    let refs: Vec<&Path> = program_roots.iter().map(PathBuf::as_path).collect();
    windows_system_dirs_with(system_root.as_deref(), &refs)
}

/// User-level tooling folders installed by ADA under `%LOCALAPPDATA%\ADA`: portable Node.js
/// versions and the npm user prefix. Callers append these after system folders everywhere except
/// explicit `node`/`npm` lookups.
fn windows_ada_user_dirs(local_data: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let local = local_data.map(Path::to_path_buf).or_else(|| {
        home.map(|home| home.join("AppData").join("Local"))
    });
    let Some(local) = local else {
        return Vec::new();
    };
    let ada = local.join("ADA");
    let mut dirs = newest_versions(&ada.join("tools").join("node"));
    dirs.push(ada.join("npm"));
    dirs
}

/// The folder order used by [`search_path`], with its inputs explicit so tests can simulate any
/// OS from temporary folders.
pub fn compose_search_dirs(
    platform: TargetOs,
    path: Option<&OsStr>,
    home: Option<&Path>,
    local_data: Option<&Path>,
    npm_prefix: Option<&Path>,
    nvm_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .map(|p| split_paths_for(p, platform))
        .unwrap_or_default();
    let before = dirs.len();
    let mut push = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(home) = home {
        for rel in usual_home_dirs(platform) {
            push(home.join(rel));
        }
        for dir in nvm_roots {
            push(dir.clone());
        }
        if let Some(prefix) = npm_prefix {
            push(if platform == TargetOs::Windows {
                prefix.to_path_buf()
            } else {
                prefix.join("bin")
            });
        } else if let Some(bin) = npm_global_bin(platform, home) {
            push(bin);
        }
    }
    if platform == TargetOs::Windows {
        let local_data = local_data
            .map(Path::to_path_buf)
            .or_else(|| home.map(|h| h.join("AppData").join("Local")));
        if let Some(local) = local_data.as_deref() {
            push(local.join("agy").join("bin"));
            push(local.join("Antigravity"));
            // Published user-level folder of the official Codex CLI Windows installer. ADAs own
            // npm user prefix (`%LOCALAPPDATA%\ADA\npm`) is appended by `windows_ada_user_dirs`.
            push(
                local
                    .join("Programs")
                    .join("OpenAI")
                    .join("Codex")
                    .join("bin"),
            );
        }
        for dir in windows_system_dirs() {
            push(dir);
        }
        // User-level ADA tooling goes after system folders so it cannot shadow PowerShell,
        // WinGet or other system utilities in general lookups; node/npm lookups promote it.
        for dir in windows_ada_user_dirs(local_data.as_deref(), home) {
            push(dir);
        }
    }
    for dir in usual_system_dirs(platform) {
        push(PathBuf::from(dir));
    }
    if dirs.len() == before && path.is_some() {
        return split_paths_for(path.unwrap_or_default(), platform);
    }
    dirs
}

/// The `bin` folders of Node versions nvm installed, newest first.
fn nvm_bins(home: &Path) -> Vec<PathBuf> {
    let root = if cfg!(windows) {
        std::env::var_os("NVM_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming").join("nvm"))
    } else {
        home.join(".nvm").join("versions").join("node")
    };
    newest_versions(&root)
        .into_iter()
        .map(|version| {
            if cfg!(windows) {
                version
            } else {
                version.join("bin")
            }
        })
        .collect()
}

/// The `v<number>…` folders in `root`, newest version first, at most eight.
fn newest_versions(root: &Path) -> Vec<PathBuf> {
    let Ok(versions) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(Vec<u64>, PathBuf)> = versions
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name
                .strip_prefix('v')
                .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()))?;
            let path = entry.path();
            path.is_dir().then(|| {
                (
                    number
                        .split('.')
                        .map(|n| n.parse().unwrap_or(0))
                        .collect::<Vec<_>>(),
                    path,
                )
            })
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, dir)| dir).take(8).collect()
}

/// Where npm puts what it installs globally when `~/.npmrc` sets `prefix=`.
fn npm_global_bin(platform: TargetOs, home: &Path) -> Option<PathBuf> {
    let prefix = npmrc_prefix(home)?;
    Some(if platform == TargetOs::Windows {
        prefix
    } else {
        prefix.join("bin")
    })
}

/// The `prefix` set in `~/.npmrc`, if any (the last one wins, as in npm).
fn npmrc_prefix(home: &Path) -> Option<PathBuf> {
    let file = home.join(".npmrc");
    let text = std::fs::metadata(&file)
        .ok()
        .filter(|meta| meta.len() <= 64 * 1024)
        .and_then(|_| std::fs::read_to_string(&file).ok())?;
    let value = text
        .lines()
        .rev()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "prefix")?
        .1
        .trim()
        .trim_matches('"');
    if value.is_empty() {
        return None;
    }
    Some(
        match value
            .strip_prefix("~/")
            .or_else(|| value.strip_prefix("~\\"))
        {
            Some(rest) => home.join(rest),
            None => PathBuf::from(value),
        },
    )
}

/// Like [`which_all`] with an explicit search path.
pub fn which_in(name: &str, path: Option<OsString>) -> Vec<PathBuf> {
    find_in(
        name,
        path,
        TargetOs::current(),
        pathext_from_env().as_deref(),
        None,
    )
}

/// Like [`which_in`] with an explicit OS and `PATHEXT`, for tests and simulation.
pub fn which_in_for(
    name: &str,
    path: Option<OsString>,
    platform: TargetOs,
    pathext: Option<&str>,
) -> Vec<PathBuf> {
    find_in(name, path, platform, pathext, None)
}

/// [`which_in`] for a scan of many names over one search path.
pub fn which_in_scan(name: &str, lookup: &mut Lookup) -> Vec<PathBuf> {
    let path = lookup.path.clone();
    find_in(
        name,
        path,
        lookup.platform,
        lookup.pathext.as_deref(),
        Some(&mut lookup.index),
    )
}

fn pathext_from_env() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    Some(std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()))
}

fn find_in(
    name: &str,
    path: Option<OsString>,
    platform: TargetOs,
    pathext: Option<&str>,
    mut index: Option<&mut DirIndex>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if name.is_empty() {
        return out;
    }
    let as_path = Path::new(name);
    if as_path.components().count() > 1 || as_path.is_absolute() {
        for candidate in candidates(as_path, platform, pathext) {
            if super::fs::is_executable(&candidate) {
                out.push(candidate);
                break;
            }
        }
        return out;
    }
    let Some(path) = path else {
        return out;
    };
    for dir in split_paths_for(&path, platform) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for candidate in candidates(&dir.join(name), platform, pathext) {
            if let Some(index) = index.as_deref_mut()
                && index.rules_out(&dir, &candidate)
            {
                continue;
            }
            if super::fs::is_executable(&candidate) && !out.contains(&candidate) {
                out.push(candidate);
                break;
            }
        }
    }
    out
}

/// Candidates for a bare program name on Windows: the PATHEXT extensions first, then the bare
/// name (npm puts an extensionless POSIX script beside each `.cmd` shim).
fn candidates(base: &Path, platform: TargetOs, pathext: Option<&str>) -> Vec<PathBuf> {
    if platform != TargetOs::Windows {
        return vec![base.to_path_buf()];
    }
    let mut out = Vec::new();
    if base.extension().is_none() {
        let extensions = pathext
            .map(str::to_owned)
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        for extension in extensions.split(';').filter(|ext| !ext.is_empty()) {
            let mut name = base.as_os_str().to_os_string();
            name.push(extension.to_ascii_lowercase());
            out.push(PathBuf::from(name));
        }
    }
    out.push(base.to_path_buf());
    out
}

const DIR_INDEX_MAX_ENTRIES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Listing {
    Names(HashSet<String>),
    Missing,
    Unknown,
}

impl Listing {
    fn from_entries(entries: impl IntoIterator<Item = std::io::Result<OsString>>, cap: usize) -> Self {
        let mut names = HashSet::new();
        let mut read = 0usize;
        for entry in entries {
            if read >= cap {
                return Self::Unknown;
            }
            read = read.saturating_add(1);
            let Ok(name) = entry else {
                return Self::Unknown;
            };
            let Some(name) = name.to_str().filter(|n| n.is_ascii()) else {
                return Self::Unknown;
            };
            names.insert(name.to_ascii_lowercase());
        }
        Self::Names(names)
    }

    fn of_folder(dir: &Path, cap: usize) -> Self {
        match std::fs::read_dir(dir) {
            Ok(entries) => Self::from_entries(entries.map(|e| e.map(|e| e.file_name())), cap),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::Missing,
            Err(_) => Self::Unknown,
        }
    }
}

#[derive(Debug)]
struct DirIndex {
    cap: usize,
    listed: HashMap<PathBuf, Listing>,
}

impl DirIndex {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            listed: HashMap::new(),
        }
    }

    fn listing(&mut self, dir: &Path) -> &Listing {
        let cap = self.cap;
        self.listed
            .entry(dir.to_path_buf())
            .or_insert_with(|| Listing::of_folder(dir, cap))
    }

    fn rules_out(&mut self, dir: &Path, candidate: &Path) -> bool {
        let Some(name) = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| listable_name(n))
        else {
            return false;
        };
        match self.listing(dir) {
            Listing::Missing => true,
            Listing::Names(names) => !names.contains(&name.to_ascii_lowercase()),
            Listing::Unknown => false,
        }
    }
}

fn listable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A search path and what its folders hold, for [`which_in_scan`].
#[derive(Debug)]
pub struct Lookup {
    path: Option<OsString>,
    platform: TargetOs,
    pathext: Option<String>,
    index: DirIndex,
}

impl Lookup {
    /// A lookup over `path` (as [`which_in`] takes it), with no folder listed yet.
    pub fn new(path: Option<OsString>) -> Self {
        let platform = TargetOs::current();
        Self {
            path,
            platform,
            pathext: pathext_from_env(),
            index: DirIndex::new(DIR_INDEX_MAX_ENTRIES),
        }
    }

    /// A lookup over an explicit search path with an explicit OS/PATHEXT (test simulation).
    pub fn for_platform(
        path: Option<OsString>,
        platform: TargetOs,
        pathext: Option<&str>,
    ) -> Self {
        Self {
            path,
            platform,
            pathext: pathext.map(str::to_owned),
            index: DirIndex::new(DIR_INDEX_MAX_ENTRIES),
        }
    }
}

