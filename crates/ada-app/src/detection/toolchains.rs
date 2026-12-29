//! Project toolchain catalogue and platform C++/Rust toolchain probes.
//!
//! Ported/adapted from `storytold/craft-anything` `crates/engine/src/toolchains.rs` and
//! `toolchains.toml`, licensed MIT OR Apache-2.0. Copyright Craft Anything contributors.
//! Adapted for ADA: the catalogue is embedded data, and the per-OS compiler probes expose
//! `{id,name,found,path,version,neededFor}` for `snapshot.detection.toolchains`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use super::engines::{
    clang_windows, command_version, msvc_compiler, plist_version, unreal_bundled_clang, xcode_path,
    Installed, Places,
};
use crate::platform::dirs::TargetOs;

/// How a project builds and tests itself, whatever it is written in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Toolchain {
    pub name: String,
    /// Files that name it: exact relative paths or a root filename suffix such as `*.csproj`.
    #[serde(default)]
    pub found_by: Vec<String>,
    #[serde(default)]
    pub build: Vec<String>,
    #[serde(default)]
    pub test: Vec<String>,
    #[serde(default)]
    pub no_tests: Vec<String>,
    #[serde(default)]
    pub test_script: Option<String>,
    #[serde(default)]
    pub local_programs: Vec<String>,
    #[serde(default)]
    pub windows_program: Option<String>,
    #[serde(default)]
    pub launch: Vec<LaunchRecipe>,
    #[serde(default)]
    pub standalone_entrypoints: bool,
    #[serde(default)]
    pub python_console_script: bool,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LaunchRecipe {
    pub file: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub runnable_jar: bool,
}

#[derive(Default, Deserialize)]
struct Table {
    #[serde(default)]
    toolchain: Vec<Toolchain>,
}

fn parse(text: &str) -> Result<Vec<Toolchain>, toml::de::Error> {
    toml::from_str::<Table>(text).map(|table| table.toolchain)
}

/// Built-in toolchains in detection order. A malformed catalogue is covered by a regression test.
pub fn catalogue() -> &'static [Toolchain] {
    static TABLE: OnceLock<Vec<Toolchain>> = OnceLock::new();
    TABLE.get_or_init(|| parse(include_str!("catalogs/toolchains.toml")).unwrap_or_default())
}

/// The first toolchain whose marker files exist in this folder.
pub fn found_in(dir: &Path) -> Option<&'static Toolchain> {
    catalogue()
        .iter()
        .find(|tool| tool.is_in(dir))
        .or_else(|| catalogue().iter().find(|tool| tool.has_entrypoint(dir)))
}

#[derive(Clone, Copy, PartialEq)]
enum Scan {
    First,
    All,
}

fn matching_files(dir: &Path, pattern: &str, scan: Scan) -> Option<Vec<PathBuf>> {
    if let Some((folder, filename)) = pattern.split_once("*/") {
        return scan_entries(&dir.join(folder), scan, |entry| {
            let file = entry.path().join(filename);
            Ok((entry.file_type()?.is_dir() && file.is_file()).then_some(file))
        });
    }
    let (folder, name) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    if let Some(suffix) = name.strip_prefix('*') {
        return scan_entries(&dir.join(folder), scan, |entry| {
            let file = entry.path();
            Ok((entry.file_name().to_string_lossy().ends_with(suffix) && file.is_file())
                .then_some(file))
        });
    }
    let file = dir.join(pattern);
    Some(file.is_file().then_some(file).into_iter().collect())
}

fn scan_entries(
    dir: &Path,
    scan: Scan,
    candidate: impl Fn(std::fs::DirEntry) -> std::io::Result<Option<PathBuf>>,
) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Some(files);
    };
    let cap = 10_000;
    for (index, entry) in entries.enumerate() {
        if index >= cap {
            return None;
        }
        files.extend(entry.and_then(&candidate).ok()?);
        if scan == Scan::First && !files.is_empty() {
            return Some(files);
        }
    }
    files.sort();
    Some(files)
}

impl Toolchain {
    /// Whether one of the files that name it is in `dir`.
    pub fn is_in(&self, dir: &Path) -> bool {
        self.found_by
            .iter()
            .any(|pattern| matching_files(dir, pattern, Scan::First).is_some_and(|files| !files.is_empty()))
    }

    /// Whether `dir` is a script-only project of it (a fixed launch file such as `main.py`).
    pub fn has_entrypoint(&self, dir: &Path) -> bool {
        self.standalone_entrypoints
            && self
                .launch
                .iter()
                .any(|recipe| !recipe.file.contains('*') && dir.join(&recipe.file).is_file())
    }

    /// The files in `dir` that say a project is written with it (markers plus source files).
    pub fn marker_files(&self, dir: &Path) -> Option<Vec<PathBuf>> {
        let mut files = Vec::new();
        for pattern in self.found_by.iter().chain(&self.sources) {
            files.extend(matching_files(dir, pattern, Scan::All)?);
        }
        files.extend(
            self.launch
                .iter()
                .filter(|recipe| !recipe.file.contains('*'))
                .map(|recipe| dir.join(&recipe.file))
                .filter(|path| path.is_file()),
        );
        files.sort();
        files.dedup();
        Some(files)
    }

    /// When its newest project file (`found_by`) in `dir` was written.
    pub fn newest_marker(&self, dir: &Path) -> Option<std::time::SystemTime> {
        let files = self
            .found_by
            .iter()
            .filter_map(|pattern| matching_files(dir, pattern, Scan::All))
            .flatten();
        files
            .filter_map(|file| std::fs::metadata(file).and_then(|meta| meta.modified()).ok())
            .max()
    }

    /// Resolve a command, preferring the project's own interpreter/build wrapper on this OS.
    pub fn command(&self, app: &Path, command: &[String]) -> Option<(PathBuf, Vec<String>)> {
        self.command_for(app, command, cfg!(windows))
    }

    fn command_for(
        &self,
        app: &Path,
        command: &[String],
        windows: bool,
    ) -> Option<(PathBuf, Vec<String>)> {
        let (program, args) = command.split_first()?;
        let here = |path: &&String| {
            windows == [".bat", ".cmd", ".exe"]
                .iter()
                .any(|extension| path.ends_with(extension))
        };
        let own = [&self.build, &self.test]
            .iter()
            .any(|candidate| candidate.first() == Some(program));
        let local = self
            .local_programs
            .iter()
            .filter(|_| own)
            .filter(here)
            .map(|program| app.join(program))
            .find(|path| path.is_file())
            .map(std::path::absolute)
            .transpose()
            .ok()?;
        let system = self
            .windows_program
            .as_ref()
            .filter(|_| windows && own)
            .unwrap_or(program);
        Some((
            local.unwrap_or_else(|| PathBuf::from(system)),
            args.to_vec(),
        ))
    }
}

/// One platform compiler toolchain row exposed in the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainEntry {
    pub id: String,
    pub name: String,
    pub found: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub needed_for: String,
}

impl ToolchainEntry {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "found": self.found,
            "path": self.path.as_ref().map(|path| path.display().to_string()),
            "version": self.version,
            "neededFor": self.needed_for,
        })
    }
}

fn entry(
    id: &str,
    name: &str,
    found: Option<PathBuf>,
    version: Option<String>,
    needed_for: &str,
) -> ToolchainEntry {
    ToolchainEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        found: found.is_some(),
        path: found,
        version,
        needed_for: needed_for.to_owned(),
    }
}

/// The platform compiler toolchains for this OS plus Rust's cargo.
pub fn probe(
    places: &Places,
    unreal: Option<&Installed>,
) -> Vec<ToolchainEntry> {
    probe_for(places, unreal, TargetOs::current())
}

/// [`probe`] for an explicit OS so tests can simulate macOS/Windows/Linux anywhere.
pub fn probe_for(
    places: &Places,
    unreal: Option<&Installed>,
    os: TargetOs,
) -> Vec<ToolchainEntry> {
    let mut entries = Vec::new();
    match os {
        TargetOs::MacOs => {
            let xcode = xcode_path(places);
            let version = xcode.as_deref().and_then(|app| xcode_version(places, app));
            entries.push(entry(
                "xcode",
                "Xcode",
                xcode,
                version,
                "Unreal Engine C++ builds on macOS",
            ));
        }
        TargetOs::Windows => {
            let (msvc, version) = match msvc_compiler(places) {
                Some((path, version)) => (Some(path), version),
                None => (None, None),
            };
            entries.push(entry(
                "msvc",
                "Visual Studio / MSVC",
                msvc,
                version,
                "Unreal Engine C++ builds on Windows",
            ));
            let clang = clang_windows(places, places.use_path);
            let version = clang
                .as_deref()
                .and_then(|program| command_version(places, program, &["--version"]));
            entries.push(entry(
                "clang",
                "Clang (LLVM)",
                clang,
                version,
                "C++ builds with clang on Windows",
            ));
        }
        TargetOs::Linux | TargetOs::Other => {
            let clang = unreal_bundled_clang(unreal);
            let version = clang
                .as_deref()
                .and_then(|program| command_version(places, program, &["--version"]));
            entries.push(entry(
                "clang",
                "Clang (Unreal Engine)",
                clang,
                version,
                "Unreal Engine C++ builds on Linux (bundled Clang)",
            ));
        }
    }
    let cargo = places.cargo.clone().or_else(|| {
        places
            .use_path
            .then(|| crate::platform::which::which("cargo"))
            .flatten()
    });
    let cargo_version = cargo
        .as_deref()
        .and_then(|program| command_version(places, program, &["--version"]));
    entries.push(entry(
        "cargo",
        "Cargo",
        cargo,
        cargo_version,
        "Rust builds",
    ));
    entries
}

/// Xcode's version: the app bundle's `Info.plist`, then `xcodebuild -version` if it answers.
fn xcode_version(places: &Places, app: &Path) -> Option<String> {
    plist_version(&app.join("Contents/Info.plist")).or_else(|| {
        let bundled = app.join("Contents/Developer/usr/bin/xcodebuild");
        let program = if bundled.is_file() {
            bundled
        } else {
            PathBuf::from("xcodebuild")
        };
        command_version(places, &program, &["-version"])
    })
}

