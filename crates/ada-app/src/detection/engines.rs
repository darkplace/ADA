//! Game engine inventory (Unity/Tuanjie, Unreal Engine, Godot, Rust) without launching apps.
//!
//! Ported/adapted from `storytold/craft-anything` `crates/engines/src/game.rs`, licensed
//! MIT OR Apache-2.0. Copyright Craft Anything contributors. Adapted for ADA: no `unsafe`,
//! `Places` stays injectable for tests simulating each OS, Windows registry reads are replaced
//! by environment/file sources, and Steam's Godot version is read from the PE resource directly.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::platform::dirs::TargetOs;

/// Runs one bounded probe command and returns its trimmed output. Injected by tests so no real
/// process is started; `None` means the command could not run or did not answer.
pub type CommandProbe = Arc<dyn Fn(&Path, &[&str]) -> Option<String> + Send + Sync>;

/// Timeout for a local `--version`/metadata probe while detection runs on its worker thread.
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);

/// A game engine ADA can build with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Builder {
    Unity,
    Unreal,
    Godot,
    Rust,
}

impl Builder {
    /// In the order they are offered: the default first, Rust (no editor needed) last.
    pub const ALL: [Builder; 4] = [Builder::Unity, Builder::Unreal, Builder::Godot, Builder::Rust];

    pub fn id(self) -> &'static str {
        match self {
            Builder::Unity => "unity",
            Builder::Unreal => "unreal",
            Builder::Godot => "godot",
            Builder::Rust => "rust",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Builder::Unity => "Unity",
            Builder::Unreal => "Unreal Engine",
            Builder::Godot => "Godot",
            Builder::Rust => "Rust",
        }
    }

    pub fn stack(self) -> &'static str {
        match self {
            Builder::Unity => "Unity",
            Builder::Unreal => "Unreal Engine",
            Builder::Godot => "Godot",
            Builder::Rust => "Rust + macroquad",
        }
    }

    pub fn from_stack(stack: &str) -> Option<Builder> {
        Builder::ALL.into_iter().find(|b| b.stack() == stack)
    }

    /// Roughly what getting it involves, in plain words, for the running OS.
    pub fn needs(self) -> &'static str {
        self.needs_for(std::env::consts::OS)
    }

    /// [`needs`](Builder::needs) for a named OS, so every platform's words are testable.
    pub fn needs_for(self, os: &str) -> &'static str {
        match self {
            Builder::Unity => "About 10 GB. Free for personal use with a Unity account.",
            Builder::Unreal if os == "linux" => {
                "An Unreal Engine Linux installation with its bundled Clang C++ toolchain."
            }
            Builder::Unreal if os == "macos" => "About 60 GB, an Epic Games account, and Xcode.",
            Builder::Unreal => "About 60 GB, an Epic Games account, and Visual Studio's C++ tools.",
            Builder::Godot => "A small download (under 200 MB). Free, no account needed.",
            Builder::Rust => "The Rust toolchain (rustup.rs).",
        }
    }

    /// The official page to get it by hand.
    pub fn download_page(self) -> &'static str {
        match self {
            Builder::Unity => "https://unity.com/download",
            Builder::Unreal => "https://www.unrealengine.com/download",
            Builder::Godot => "https://godotengine.org/download",
            Builder::Rust => "https://rustup.rs",
        }
    }
}

/// One installed editor or toolchain program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub builder: Builder,
    pub version: Option<String>,
    pub program: PathBuf,
}

/// What is installed on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub engines: Vec<Installed>,
    pub unity_hub: Option<PathBuf>,
    pub epic_launcher: Option<PathBuf>,
    /// A C++ compiler Unreal can use (Visual Studio, Xcode, or the selected Linux engine's
    /// bundled Clang).
    pub cpp_tools: bool,
}

impl Inventory {
    /// The newest install of `builder`.
    pub fn best(&self, builder: Builder) -> Option<&Installed> {
        self.engines.iter().find(|installed| installed.builder == builder)
    }

    /// Ready to build: Unreal also needs C++ tools.
    pub fn ready(&self, builder: Builder) -> bool {
        self.best(builder).is_some() && (builder != Builder::Unreal || self.cpp_tools)
    }
}

/// Where to look. [`Places::here`] for this computer; tests point it at temporary folders.
#[derive(Clone, Default)]
pub struct Places {
    pub program_files: Vec<PathBuf>,
    pub program_data: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// The Steam client location (from env/config files; registry is not read).
    pub steam_root: Option<PathBuf>,
    /// An explicit Unreal installation root, preferred over registered installations when valid.
    pub unreal_root: Option<PathBuf>,
    /// Explicit Visual Studio or VC toolset directories.
    pub vs_roots: Vec<PathBuf>,
    pub applications: Option<PathBuf>,
    /// ADA's own engine store (where portable Godot downloads live).
    pub store: PathBuf,
    /// Look on PATH too (off in tests).
    pub use_path: bool,
    /// Explicit cargo override for tests; otherwise resolved through PATH.
    pub cargo: Option<PathBuf>,
    /// Test seam for version/metadata subprocesses; `None` runs the real bounded command.
    pub command_probe: Option<CommandProbe>,
}

impl std::fmt::Debug for Places {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Places")
            .field("program_files", &self.program_files)
            .field("program_data", &self.program_data)
            .field("app_data", &self.app_data)
            .field("home", &self.home)
            .field("steam_root", &self.steam_root)
            .field("unreal_root", &self.unreal_root)
            .field("vs_roots", &self.vs_roots)
            .field("applications", &self.applications)
            .field("store", &self.store)
            .field("use_path", &self.use_path)
            .field("cargo", &self.cargo)
            .field("command_probe", &self.command_probe.as_ref().map(|_| "<injected>"))
            .finish()
    }
}

/// Runs `program args`, bounded, on the current (worker) thread. A non-executable fixture or a
/// missing program is honestly `None`; tests inject [`Places::command_probe`] instead.
pub fn command_output(places: &Places, program: &Path, args: &[&str]) -> Option<String> {
    if let Some(probe) = &places.command_probe {
        return probe(program, args);
    }
    if !crate::platform::fs::is_executable(program) {
        return None;
    }
    let program = program.to_string_lossy();
    match crate::wave4::run_capture(&program, args, VERSION_TIMEOUT) {
        Ok((true, output)) => {
            let trimmed = output.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        _ => None,
    }
}

/// Extracts the first dotted numeric release from a tool's `--version` output (e.g. `4.4.1` from
/// `4.4.1.stable.official`, `1.85.0` from `rustc 1.85.0 (...)`). Never invents a version.
pub fn parse_version_output(text: &str) -> Option<String> {
    for raw in text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | '(' | ')' | '[' | ']' | ':' | ';')
    }) {
        let token = raw
            .strip_prefix('v')
            .or_else(|| raw.strip_prefix('V'))
            .unwrap_or(raw);
        let mut out = String::new();
        for ch in token.chars() {
            if ch.is_ascii_digit() || ch == '.' {
                out.push(ch);
            } else {
                break;
            }
        }
        let out = out.trim_matches('.');
        if !out.is_empty() && out.contains('.') {
            return Some(out.to_owned());
        }
    }
    None
}

/// Unity/Unreal path labels such as `2022.3.10f1` or `5.4` that look like a release.
fn version_label(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let has_digit = trimmed.chars().any(|ch| ch.is_ascii_digit());
    let has_dot = trimmed.contains('.');
    (has_digit && has_dot).then(|| trimmed.to_owned())
}

/// The version a tool reports with a bounded `--version` call, or `None` when it does not answer.
pub fn command_version(places: &Places, program: &Path, args: &[&str]) -> Option<String> {
    let output = command_output(places, program, args)?;
    parse_version_output(&output)
}

impl Places {
    /// Capture environment-based search locations and the supplied engine store, with PATH
    /// lookup enabled.
    pub fn here(store: PathBuf) -> Places {
        let env = |key: &str| std::env::var_os(key).map(PathBuf::from);
        Places {
            program_files: [env("ProgramFiles"), env("ProgramFiles(x86)"), env("ProgramW6432")]
                .into_iter()
                .flatten()
                .collect(),
            program_data: env("ProgramData"),
            app_data: env("APPDATA"),
            home: env("HOME").or_else(|| env("USERPROFILE")),
            // No registry crate is available offline; the standard Steam folder is covered by
            // `program_files/Steam` and an explicit STEAM_PATH can point elsewhere.
            steam_root: env("STEAM_PATH"),
            unreal_root: env("UE_ROOT"),
            vs_roots: [env("VSINSTALLDIR"), env("VCINSTALLDIR"), env("VCToolsInstallDir")]
                .into_iter()
                .flatten()
                .collect(),
            applications: cfg!(target_os = "macos").then(|| PathBuf::from("/Applications")),
            store,
            use_path: true,
            cargo: None,
            command_probe: None,
        }
    }
}

/// Every engine install found, newest first within each engine.
pub fn inventory(places: &Places) -> Inventory {
    inventory_for(places, TargetOs::current())
}

/// [`inventory`] for an explicit OS so tests can simulate macOS, Windows or Linux anywhere.
pub fn inventory_for(places: &Places, os: TargetOs) -> Inventory {
    let mut engines = Vec::new();
    engines.extend(unity_editors(places));
    engines.extend(unreal_installs(places));
    engines.extend(godot_installs(places));
    let cargo = places.cargo.clone().or_else(|| {
        places
            .use_path
            .then(|| crate::platform::which::which("cargo"))
            .flatten()
    });
    if let Some(cargo) = cargo {
        let version = rust_version(places, &cargo);
        engines.push(Installed {
            builder: Builder::Rust,
            version,
            program: cargo,
        });
    }
    // Unity's own editor before a Tuanjie one of any version.
    let tuanjie = |installed: &Installed| {
        installed
            .program
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Tuanjie.exe"))
    };
    engines.sort_by(|a, b| {
        (a.builder as u8)
            .cmp(&(b.builder as u8))
            .then_with(|| tuanjie(a).cmp(&tuanjie(b)))
            .then_with(|| {
                version_key(b.version.as_deref().unwrap_or(""))
                    .cmp(&version_key(a.version.as_deref().unwrap_or("")))
            })
    });
    engines.dedup_by(|a, b| a.program == b.program);
    let unreal = engines.iter().find(|i| i.builder == Builder::Unreal);
    let cpp_tools = cpp_ready_for(places, unreal, os);
    let first = |paths: Vec<PathBuf>| paths.into_iter().find(|path| path.exists());
    Inventory {
        engines,
        unity_hub: first(
            places
                .program_files
                .iter()
                .map(|pf| pf.join("Unity Hub").join("Unity Hub.exe"))
                .chain(
                    places
                        .applications
                        .iter()
                        .map(|a| a.join("Unity Hub.app")),
                )
                .collect(),
        ),
        epic_launcher: first(
            places
                .program_files
                .iter()
                .flat_map(|pf| {
                    ["Win64", "Win32"].map(|arch| {
                        pf.join("Epic Games/Launcher/Portal/Binaries")
                            .join(arch)
                            .join("EpicGamesLauncher.exe")
                    })
                })
                .chain(
                    places
                        .applications
                        .iter()
                        .map(|a| a.join("Epic Games Launcher.app")),
                )
                .collect(),
        ),
        cpp_tools,
    }
}

/// "2022.3.10f1" / "5.4" / "4.4.1" as comparable numbers.
/// "2022.3.10f1" / "5.4" / "4.4.1" as comparable numbers.
fn version_key(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// Rust's version: prefer `rustc --version` (sibling of cargo), fall back to `cargo --version`.
fn rust_version(places: &Places, cargo: &Path) -> Option<String> {
    let rustc_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    let rustc = cargo.with_file_name(rustc_name);
    let try_rustc = rustc.is_file() || places.command_probe.is_some();
    let from_rustc = try_rustc
        .then(|| command_version(places, &rustc, &["--version"]))
        .flatten();
    from_rustc.or_else(|| command_version(places, cargo, &["--version"]))
}

/// `CFBundleShortVersionString` in an Apple `Info.plist`, without a plist parser.
pub(crate) fn plist_version(path: &Path) -> Option<String> {
    let bytes = head(path, 1 << 20)?;
    let text = String::from_utf8_lossy(&bytes);
    let marker = "<key>CFBundleShortVersionString</key>";
    let after = text.split_once(marker)?.1;
    let value_start = after.find("<string>")? + "<string>".len();
    let rest = after.get(value_start..)?;
    let value_end = rest.find("</string>")?;
    let version = rest.get(..value_end)?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

/// Unity's version from bundle metadata (`Info.plist`, `Package.json`) or the version folder.
fn unity_version(dir: &Path, program: &Path) -> Option<String> {
    if let Some(name) = dir.file_name().and_then(|name| name.to_str())
        && let Some(version) = version_label(name)
    {
        return Some(version);
    }
    if let Some(app) = program.ancestors().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".app"))
    }) {
        if let Some(version) = plist_version(&app.join("Contents/Info.plist")) {
            return Some(version);
        }
    }
    if let Some(bytes) = head(&dir.join("Package.json"), 1 << 20)
        && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && let Some(version) = value.get("version").and_then(Value::as_str)
        && let Some(version) = version_label(version)
    {
        return Some(version);
    }
    program
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .find_map(version_label)
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn head(path: &Path, max: u64) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn unity_editors(places: &Places) -> Vec<Installed> {
    let mut roots: Vec<PathBuf> = places
        .program_files
        .iter()
        .map(|pf| pf.join("Unity/Hub/Editor"))
        .collect();
    // Tuanjie, an editor built on Unity 2022 LTS, installs the same way from its own Hub.
    roots.extend(
        places
            .program_files
            .iter()
            .map(|pf| pf.join("Tuanjie/Hub/Editor")),
    );
    roots.extend(
        places
            .applications
            .iter()
            .map(|a| a.join("Unity/Hub/Editor")),
    );
    roots.extend(
        places
            .home
            .iter()
            .map(|home| home.join("Unity/Hub/Editor")),
    );
    // Unity Hub's own folder: under %APPDATA% on Windows, under the home folder elsewhere.
    let hub = places
        .app_data
        .iter()
        .map(|app| app.join("UnityHub"))
        .chain(places.home.iter().flat_map(|home| {
            [
                home.join("Library/Application Support/UnityHub"),
                home.join(".config/UnityHub"),
            ]
        }));
    let mut found = Vec::new();
    for hub in hub {
        // Unity Hub's "install location" setting: a JSON string with the folder.
        if let Ok(text) = std::fs::read_to_string(hub.join("secondaryInstallPath.json"))
            && let Ok(path) = serde_json::from_str::<String>(&text).map(PathBuf::from)
            && !path.as_os_str().is_empty()
        {
            roots.push(path);
        }
        // Editors added with "Locate" can be anywhere; the Hub lists each one's version and program.
        for list in ["editors-v2.json", "editors.json"] {
            if let Some(bytes) = head(&hub.join(list), 1 << 20)
                && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            {
                unity_located(&value, 0, &mut found);
            }
        }
    }
    let executables = [
        "Editor/Unity.exe",
        "Unity.app/Contents/MacOS/Unity",
        "Editor/Unity",
        "Editor/Tuanjie.exe",
    ];
    found.extend(roots.iter().flat_map(|root| subdirs(root)).filter_map(|dir| {
        let program = executables
            .iter()
            .map(|exe| dir.join(exe))
            .find(|exe| exe.is_file())?;
        let version = unity_version(&dir, &program);
        Some(Installed {
            builder: Builder::Unity,
            version,
            program,
        })
    }));
    found
}

/// The editors in Unity Hub's list. Its layout differs between Hub versions, so take every entry
/// with a version and a location, wherever it sits.
fn unity_located(value: &Value, depth: u8, out: &mut Vec<Installed>) {
    if let (Some(version), Some(location)) = (
        value.get("version").and_then(Value::as_str),
        value.get("location"),
    ) {
        let paths = location
            .as_array()
            .map_or(std::slice::from_ref(location), Vec::as_slice);
        for path in paths
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
        {
            // macOS lists the app bundle, the others the program itself.
            let program = if path.is_dir() {
                path.join("Contents/MacOS/Unity")
            } else {
                path
            };
            if program.is_file() {
                out.push(Installed {
                    builder: Builder::Unity,
                    version: Some(version.to_owned()),
                    program,
                });
            }
        }
    } else if depth < 4 {
        match value {
            Value::Object(map) => {
                for inner in map.values() {
                    unity_located(inner, depth + 1, out);
                }
            }
            Value::Array(items) => {
                for inner in items {
                    unity_located(inner, depth + 1, out);
                }
            }
            _ => {}
        }
    }
}

/// Prefer a valid absolute `UE_ROOT`; otherwise discover installs in registries and standard
/// folders.
fn unreal_installs(places: &Places) -> Vec<Installed> {
    if let Some(install) = places
        .unreal_root
        .as_deref()
        .filter(|root| root.is_absolute())
        .and_then(unreal_install)
    {
        return vec![install];
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    // UnrealVersionSelector's per-user Linux registry file.
    if let Some(home) = &places.home {
        roots.extend(unreal_registry_roots(&home.join(".config")));
    }
    // The Epic Games Launcher lists its engine installs here.
    if let Some(dat) = places
        .program_data
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("Epic/UnrealEngineLauncher/LauncherInstalled.dat")).ok())
        && let Ok(value) = serde_json::from_str::<Value>(&dat)
    {
        for item in value["InstallationList"].as_array().into_iter().flatten() {
            if item["AppName"]
                .as_str()
                .is_some_and(|name| name.starts_with("UE_"))
            {
                roots.extend(item["InstallLocation"].as_str().map(PathBuf::from));
            }
        }
    }
    let shared = [
        places
            .program_files
            .iter()
            .map(|pf| pf.join("Epic Games"))
            .collect::<Vec<_>>(),
        vec![PathBuf::from("/Users/Shared/Epic Games")],
    ]
    .concat();
    roots.extend(
        shared
            .iter()
            .flat_map(|dir| subdirs(dir))
            .filter(|dir| {
                dir.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("UE_"))
            }),
    );
    roots.sort();
    roots.dedup();
    roots.iter().filter_map(|dir| unreal_install(dir)).collect()
}

/// UnrealVersionSelector's per-user Linux registry. Only the Installations section contains roots.
fn unreal_registry_roots(config: &Path) -> Vec<PathBuf> {
    let Some(bytes) = head(&config.join("Epic/UnrealEngine/Install.ini"), 1 << 20) else {
        return Vec::new();
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let mut installations = false;
    let mut roots = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            installations = line == "[Installations]";
        } else if installations
            && !line.starts_with([';', '#'])
            && let Some((_, root)) = line.split_once('=')
        {
            let root = PathBuf::from(root.trim().trim_matches('"'));
            if root.is_absolute() {
                roots.push(root);
            }
        }
    }
    roots
}

/// Find an editor in an install root, using Linux's `Build.version` when valid or the directory
/// name otherwise.
fn unreal_install(dir: &Path) -> Option<Installed> {
    let executables = [
        "Engine/Binaries/Win64/UnrealEditor.exe",
        "Engine/Binaries/Win64/UE4Editor.exe",
        "Engine/Binaries/Mac/UnrealEditor.app/Contents/MacOS/UnrealEditor",
        "Engine/Binaries/Linux/UnrealEditor",
    ];
    let program = executables
        .iter()
        .map(|exe| dir.join(exe))
        .find(|exe| exe.is_file())?;
    let version = head(&dir.join("Engine/Build/Build.version"), 64 << 10)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| {
            Some(format!(
                "{}.{}.{}",
                value.get("MajorVersion")?.as_u64()?,
                value.get("MinorVersion")?.as_u64()?,
                value.get("PatchVersion")?.as_u64()?
            ))
        })
        .or_else(|| {
            dir.file_name()
                .map(|name| name.to_string_lossy().trim_start_matches("UE_").to_string())
        });
    Some(Installed {
        builder: Builder::Unreal,
        version,
        program,
    })
}

fn godot_installs(places: &Places) -> Vec<Installed> {
    let dir = places.store.join("godot");
    let mut found: Vec<Installed> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            // The console build is a helper; the app build (or a direct .app bundle) is the editor.
            let editor = name.starts_with("Godot")
                && !name.contains("console")
                && (name.ends_with(".exe")
                    || name.ends_with(".x86_64")
                    || name.ends_with(".app"));
            if !editor {
                return None;
            }
            let program = if name.ends_with(".app") {
                path.join("Contents/MacOS/Godot")
            } else {
                path
            };
            if !program.is_file() {
                return None;
            }
            let version = command_version(places, &program, &["--version"]).or_else(|| {
                name.trim_start_matches("Godot_v")
                    .split('-')
                    .next()
                    .filter(|version| version.contains('.'))
                    .map(str::to_owned)
            });
            Some(Installed {
                builder: Builder::Godot,
                version,
                program,
            })
        })
        .collect();
    if places.use_path {
        for name in ["godot4", "godot"] {
            if let Some(program) = crate::platform::which::which(name)
                && !found.iter().any(|installed| installed.program == program)
            {
                let version = command_version(places, &program, &["--version"]);
                found.push(Installed {
                    builder: Builder::Godot,
                    version,
                    program,
                });
            }
        }
    }
    found.extend(steam_godot_installs(places));
    found
}

/// Find the Windows editor in Steam's main folder or one of its configured libraries.
fn steam_godot_installs(places: &Places) -> Vec<Installed> {
    let roots: std::collections::BTreeSet<_> = places
        .steam_root
        .iter()
        .cloned()
        .chain(places.program_files.iter().map(|dir| dir.join("Steam")))
        .filter(|path| path.is_absolute())
        .collect();
    let mut editors = std::collections::BTreeSet::new();
    roots
        .into_iter()
        .flat_map(|root| {
            let other_libraries = steam_library_paths(&root);
            std::iter::once(root).chain(other_libraries)
        })
        .filter_map(|library| {
            let editor = steam_godot_editor(&library.join("steamapps/common/Godot Engine"))?;
            let identity = editor
                .program
                .canonicalize()
                .unwrap_or_else(|_| editor.program.clone());
            editors.insert(identity).then_some(editor)
        })
        .collect()
}

/// Steam uses the same launch filenames for Godot 3 and 4. The projects we generate require 4.
fn steam_godot_editor(folder: &Path) -> Option<Installed> {
    for exe in [
        "godot.windows.opt.tools.64.exe",
        "godot.windows.opt.tools.32.exe",
    ] {
        let program = folder.join(exe);
        if program.is_file()
            && let Some(version) = pe_product_version(&program)
            && version.0 == 4
        {
            let version = if version.3 == 0 {
                format!("{}.{}.{}", version.0, version.1, version.2)
            } else {
                format!("{}.{}.{}.{}", version.0, version.1, version.2, version.3)
            };
            return Some(Installed {
                builder: Builder::Godot,
                version: Some(version),
                program,
            });
        }
    }
    // A manually installed release can keep its download name in the Steam folder.
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let release = name.to_str()?.strip_prefix("Godot_v")?;
            let release = release
                .strip_suffix("_win64.exe")
                .or_else(|| release.strip_suffix("_win32.exe"))?;
            let version = release.split('-').next()?;
            if !version.starts_with("4.")
                || !version.split('.').all(|n| n.parse::<u16>().is_ok())
                || !entry.path().is_file()
            {
                return None;
            }
            Some(Installed {
                builder: Builder::Godot,
                version: Some(version.to_string()),
                program: entry.path(),
            })
        })
        .max_by_key(|installed| {
            (
                version_key(installed.version.as_deref().unwrap_or("")),
                installed.program.clone(),
            )
        })
}

/// Steam writes one quoted `path` entry per library, with backslashes doubled.
fn steam_library_paths(root: &Path) -> Vec<PathBuf> {
    let Ok(file) = std::fs::File::open(root.join("steamapps/libraryfolders.vdf")) else {
        return Vec::new();
    };
    let mut config = String::new();
    if file.take(1 << 20).read_to_string(&mut config).is_err() {
        return Vec::new();
    }
    config
        .lines()
        .filter_map(|line| {
            let value = line.trim().strip_prefix("\"path\"")?.trim();
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            let path = PathBuf::from(value.replace("\\\\", "\\"));
            path.is_absolute().then_some(path)
        })
        .collect()
}

/// Minimal Windows PE resource reader for `VS_FIXEDFILEINFO`: returns
/// `(product_major, product_minor, product_patch, product_build)`. Honest `None` when the file
/// is not a PE image or carries no readable version resource.
fn pe_product_version(path: &Path) -> Option<(u16, u16, u16, u16)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut dos = [0u8; 0x40];
    file.read_exact(&mut dos).ok()?;
    let pe_offset = read_u32(&dos, 0x3c)? as u64;
    let mut coff = [0u8; 24];
    file.seek(SeekFrom::Start(pe_offset)).ok()?;
    file.read_exact(&mut coff).ok()?;
    if &coff[..4] != b"PE\0\0" {
        return None;
    }
    let sections_count = u16::from_le_bytes(coff.get(6..8)?.try_into().ok()?) as usize;
    let optional_size = u16::from_le_bytes(coff.get(20..22)?.try_into().ok()?) as usize;
    let optional_offset = pe_offset + 24;
    let mut optional = vec![0u8; optional_size];
    file.seek(SeekFrom::Start(optional_offset)).ok()?;
    file.read_exact(&mut optional).ok()?;
    let magic = u16::from_le_bytes(optional.get(0..2)?.try_into().ok()?);
    let data_dir_offset = match magic {
        0x10b => 96usize,
        0x20b => 112usize,
        _ => return None,
    };
    let resource_entry = data_dir_offset + 2 * 8;
    let resource_rva = read_u32(&optional, resource_entry)?;
    let resource_size = read_u32(&optional, resource_entry + 4)?;
    if resource_rva == 0 || resource_size == 0 {
        return None;
    }
    let mut sections = Vec::new();
    let mut section_headers = vec![0u8; sections_count.checked_mul(40)?];
    file.seek(SeekFrom::Start(optional_offset + optional_size as u64))
        .ok()?;
    file.read_exact(&mut section_headers).ok()?;
    for chunk in section_headers.chunks_exact(40) {
        sections.push(Section {
            virtual_address: read_u32(chunk, 12)?,
            virtual_size: read_u32(chunk, 8)?,
            raw_size: read_u32(chunk, 16)?,
            raw_offset: read_u32(chunk, 20)?,
        });
    }
    let resource_base = rva_to_file_offset(resource_rva, &sections)?;
    let mut read_at = |offset: u64, len: usize| -> Option<Vec<u8>> {
        let mut buffer = vec![0u8; len];
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut buffer).ok()?;
        Some(buffer)
    };
    // Root: look for resource type 16 (RT_VERSION).
    let root = read_at(resource_base, 16)?;
    let root_entries = u16::from_le_bytes(root.get(12..14)?.try_into().ok()?) as usize
        + u16::from_le_bytes(root.get(14..16)?.try_into().ok()?) as usize;
    let root_list = read_at(resource_base + 16, root_entries.checked_mul(8)?.min(1 << 20))?;
    let mut version_subdir = None;
    for entry in root_list.chunks_exact(8) {
        let name_or_id = read_u32(entry, 0)?;
        let offset = read_u32(entry, 4)?;
        if name_or_id & 0x8000_0000 == 0 && name_or_id == 16 && offset & 0x8000_0000 != 0 {
            version_subdir = Some(u64::from(offset & 0x7fff_ffff));
            break;
        }
    }
    let version_subdir = version_subdir?;
    // Descend directory levels until a data entry is reached; follow the first entry each time.
    let mut cursor = version_subdir;
    let mut guard = 0;
    let data_entry_offset = loop {
        guard += 1;
        if guard > 8 {
            return None;
        }
        let header = read_at(resource_base + cursor, 16)?;
        let named = u16::from_le_bytes(header.get(12..14)?.try_into().ok()?) as usize;
        let ids = u16::from_le_bytes(header.get(14..16)?.try_into().ok()?) as usize;
        if named + ids == 0 {
            return None;
        }
        let entries = read_at(
            resource_base + cursor + 16,
            (named + ids).checked_mul(8)?.min(1 << 20),
        )?;
        let first = entries.get(..8)?;
        let offset = read_u32(first, 4)?;
        if offset & 0x8000_0000 != 0 {
            cursor = u64::from(offset & 0x7fff_ffff);
        } else {
            break u64::from(offset);
        }
    };
    let data_entry = read_at(resource_base + data_entry_offset, 16)?;
    let data_rva = read_u32(&data_entry, 0)?;
    let data_size = read_u32(&data_entry, 4)? as usize;
    if data_size == 0 || data_size > (16 << 20) {
        return None;
    }
    let version_offset = rva_to_file_offset(data_rva, &sections)?;
    let version_bytes = read_at(version_offset, data_size)?;
    let signature = 0xFEEF04BDu32.to_le_bytes();
    let position = version_bytes
        .windows(4)
        .position(|window| window == signature)?;
    let product_ms = read_u32(&version_bytes, position + 16)?;
    let product_ls = read_u32(&version_bytes, position + 20)?;
    Some((
        ((product_ms >> 16) & 0xffff) as u16,
        (product_ms & 0xffff) as u16,
        ((product_ls >> 16) & 0xffff) as u16,
        (product_ls & 0xffff) as u16,
    ))
}

struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_size: u32,
    raw_offset: u32,
}

fn rva_to_file_offset(rva: u32, sections: &[Section]) -> Option<u64> {
    sections.iter().find_map(|section| {
        let span = section.virtual_size.max(section.raw_size);
        (rva >= section.virtual_address && rva < section.virtual_address.saturating_add(span))
            .then(|| {
                u64::from(section.raw_offset)
                    + u64::from(rva.saturating_sub(section.virtual_address))
            })
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

// ---- C++ toolchain checks ------------------------------------------------------------------

/// Whether the OS's required C++ toolchain is present for Unreal Engine.
pub(crate) fn cpp_ready_for(places: &Places, unreal: Option<&Installed>, os: TargetOs) -> bool {
    match os {
        TargetOs::MacOs => xcode_path(places).is_some(),
        TargetOs::Windows => msvc_compiler(places).is_some(),
        TargetOs::Linux | TargetOs::Other => {
            unreal_bundled_clang(unreal).is_some()
        }
    }
}

/// `/Applications/Xcode.app` (or the configured applications folder).
pub(crate) fn xcode_path(places: &Places) -> Option<PathBuf> {
    let app = places.applications.as_ref()?.join("Xcode.app");
    app.exists().then_some(app)
}

/// The first MSVC `cl.exe` found in Program Files, Visual Studio instances, or explicit roots.
pub(crate) fn msvc_compiler(places: &Places) -> Option<(PathBuf, Option<String>)> {
    for root in msvc_roots(places) {
        if let Some(found) = find_msvc_in(&root) {
            return Some(found);
        }
    }
    None
}

fn msvc_roots(places: &Places) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = places
        .program_files
        .iter()
        .flat_map(|pf| subdirs(&pf.join("Microsoft Visual Studio")))
        .flat_map(|year| subdirs(&year))
        .chain(vs_instance_roots(places))
        .chain(
            places
                .vs_roots
                .iter()
                .filter(|root| root.is_absolute())
                .cloned(),
        )
        .collect();
    roots.sort();
    roots.dedup();
    roots
}

fn find_msvc_in(dir: &Path) -> Option<(PathBuf, Option<String>)> {
    if let Some(compiler) = msvc_compiler_under(dir) {
        return Some((compiler, None));
    }
    for relative in ["VC/Tools/MSVC", "Tools/MSVC"] {
        for version_dir in subdirs(&dir.join(relative)) {
            if let Some(compiler) = msvc_compiler_under(&version_dir) {
                let version = version_dir
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                return Some((compiler, version));
            }
        }
    }
    None
}

fn msvc_compiler_under(toolset: &Path) -> Option<PathBuf> {
    for host in subdirs(&toolset.join("bin")) {
        for arch in subdirs(&host) {
            let cl = arch.join("cl.exe");
            if cl.is_file() {
                return Some(cl);
            }
        }
    }
    None
}

/// Visual Studio installation roots registered by the Visual Studio Installer under `ProgramData`.
fn vs_instance_roots(places: &Places) -> Vec<PathBuf> {
    let Some(program_data) = &places.program_data else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for instance in subdirs(&program_data.join("Microsoft/VisualStudio/Packages/_Instances")) {
        let Some(bytes) = head(&instance.join("state.json"), 4 << 20) else {
            continue;
        };
        let slice = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let Ok(value) = serde_json::from_slice::<Value>(slice) else {
            continue;
        };
        for key in ["installationPath", "resolvedInstallationPath"] {
            if let Some(root) = value[key]
                .as_str()
                .map(|text| PathBuf::from(text.trim()))
                .filter(|root| root.is_absolute())
            {
                roots.push(root);
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// LLVM clang on Windows (or PATH), reported as an additional C++ toolchain.
pub(crate) fn clang_windows(places: &Places, use_path: bool) -> Option<PathBuf> {
    let candidates = places.program_files.iter().flat_map(|pf| {
        [
            pf.join("LLVM/bin/clang-cl.exe"),
            pf.join("LLVM/bin/clang.exe"),
        ]
    });
    if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    if use_path {
        return crate::platform::which::which("clang-cl")
            .or_else(|| crate::platform::which::which("clang"));
    }
    None
}

/// The Clang C++ compiler bundled with the selected Linux Unreal Engine install.
pub(crate) fn unreal_bundled_clang(unreal: Option<&Installed>) -> Option<PathBuf> {
    let unreal = unreal.filter(|installed| {
        installed
            .program
            .ends_with("Engine/Binaries/Linux/UnrealEditor")
    })?;
    let root = unreal.program.ancestors().nth(4)?;
    let sdk_root = root.join("Engine/Extras/ThirdPartyNotUE/SDKs/HostLinux/Linux_x64");
    subdirs(&sdk_root)
        .into_iter()
        .map(|sdk| sdk.join("x86_64-unknown-linux-gnu/bin/clang++"))
        .find(|clang| clang.is_file())
}

