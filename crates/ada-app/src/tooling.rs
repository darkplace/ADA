//! Installable tooling manifest and host commands (`first-run-tooling`).
//!
//! Every tool id and every install recipe lives in this module; posts can only name those ids or
//! specialist runtimes. Detection, installation and verification run on a worker thread through
//! [`crate::wave4::spawn`], with bounded timeouts and capped output. No shell is ever built from a
//! post: recipes are static argv vectors (an official installer script is a fixed, constant shell
//! string), and `sudo` is never used. Recipes that need administrator privileges do not execute
//! until the post carries `confirmAdmin: true`; even then they use the platform's system elevation
//! (`osascript` on macOS, `pkexec` on Linux, `Start-Process -Verb RunAs` on Windows when not
//! already elevated) or report the exact command and an error when no elevation is available.
//! On Windows, when this process already carries an elevated token, a confirmed admin recipe runs
//! directly with the current token (no second UAC and no PowerShell/Start-Process helper),
//! preserving the real exit code and the verification; without `confirmAdmin` it still executes
//! nothing.
//!
//! * `ada.tooling.status` -> `ada.tooling.status` `{ requestId?, tools: [...] }`
//! * `ada.tooling.install` -> `ada.tooling.install` `{ requestId, id, ok, installed, verified,
//!   requiresAdmin, command?, version?, path?, detail?, error? }`
//! * `ada.tooling.verify` -> `ada.tooling.verify` `{ requestId, id, ok, installed, verified,
//!   version?, path?, detail?, error? }`
//! * `ada.specialist.install` -> `ada.specialist.install` `{ requestId, runtime, ok, installed,
//!   verified, requiresAdmin, command?, version?, path?, detail?, error? }`
//! * `ada.tooling.progress` (outbound while installing) -> `ada.tooling.progress`
//!   `{ requestId?, id, runtime?, phase, detail }` with literal phase/message progress.
//!
//! Windows installs Node.js LTS + npm automatically: `winget` first when present, otherwise the
//! official nodejs.org Windows x64 ZIP whose SHA-256 is verified against `SHASUMS256.txt` before
//! extraction under `%LOCALAPPDATA%\ADA`. Admin recipes on Windows use real UAC
//! (`Start-Process -Verb RunAs -Wait -PassThru`) only after `confirmAdmin: true` when the process
//! is not elevated; an already elevated process runs them directly without a second UAC.
//!
//! Research/SearXNG stays owned by [`crate::integrations`] (`integrations.action` install/update
//! recipes) and is deliberately not duplicated here.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::health;
use crate::platform::dirs::{Dirs, TargetOs};
use crate::wave4::{Ctx, Emit, cap, first_line, spawn};

pub const TOOLING_STATUS: &str = "ada.tooling.status";
pub const TOOLING_INSTALL: &str = "ada.tooling.install";
pub const TOOLING_VERIFY: &str = "ada.tooling.verify";
pub const SPECIALIST_INSTALL: &str = "ada.specialist.install";
/// Outbound progress event emitted during tooling/specialist installs.
pub const TOOLING_PROGRESS: &str = "ada.tooling.progress";
pub const COMMANDS: [&str; 4] = [
    TOOLING_STATUS,
    TOOLING_INSTALL,
    TOOLING_VERIFY,
    SPECIALIST_INSTALL,
];

/// Whether a finished install/verify reply must invalidate and re-probe the capability caches
/// (`runtime_env`, agent detection, builder backend, runtime health and tooling status). Only a
/// verified success counts: `ok: false`, a pending `requiresAdmin` and a cancelled elevation keep
/// the real state and never declare LISTO.
pub fn completion_refreshes_capabilities(name: &str, reply: &Value) -> bool {
    matches!(name, SPECIALIST_INSTALL | TOOLING_INSTALL | TOOLING_VERIFY)
        && reply.get("ok").and_then(Value::as_bool) == Some(true)
        && reply.get("verified").and_then(Value::as_bool) != Some(false)
}

/// Search folders resolved from a finished tooling/specialist reply (`path`), registered for this
/// process and its children so later detection finds the installed binary without a restart.
pub fn resolved_search_dirs(reply: &Value) -> Vec<PathBuf> {
    let Some(raw) = reply
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Vec::new();
    };
    let path = Path::new(raw);
    let dir = if path.is_dir() {
        Some(path.to_path_buf())
    } else {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
    };
    dir.into_iter().collect()
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
const WINDOWS_NODE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const WINDOWS_NODE_SHASUMS_TIMEOUT: Duration = Duration::from_secs(30);
const WINDOWS_NODE_MAX_BYTES: u64 = 128 * 1024 * 1024;
const DETAIL_CAP: usize = 500;
const LATEST_TIMEOUT: Duration = Duration::from_secs(4);
const LATEST_CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// Concrete official Node.js LTS release pinned for Windows bootstrap (x64 and arm64). It
/// satisfies REA 7.2.0's engine range (`^22.23.4 || ^24.22.1 || >=26.12.1`).
pub const WINDOWS_NODE_LTS_VERSION: &str = "26.15.1";
/// Official Windows x64 ZIP asset name in `https://nodejs.org/dist/v26.15.1/SHASUMS256.txt`.
pub const WINDOWS_NODE_LTS_ARCHIVE: &str = "node-v26.15.1-win-x64.zip";
/// Official download URL for the pinned Node.js LTS Windows x64 ZIP.
pub const WINDOWS_NODE_LTS_URL: &str =
    "https://nodejs.org/dist/v26.15.1/node-v26.15.1-win-x64.zip";
/// Official Windows arm64 ZIP asset name in `https://nodejs.org/dist/v26.15.1/SHASUMS256.txt`.
pub const WINDOWS_NODE_LTS_ARCHIVE_ARM64: &str = "node-v26.15.1-win-arm64.zip";
/// Official download URL for the pinned Node.js LTS Windows arm64 ZIP.
pub const WINDOWS_NODE_LTS_URL_ARM64: &str =
    "https://nodejs.org/dist/v26.15.1/node-v26.15.1-win-arm64.zip";
/// Official SHA-256 list used to verify the ZIP before extraction or execution.
pub const WINDOWS_NODE_LTS_SHASUMS_URL: &str = "https://nodejs.org/dist/v26.15.1/SHASUMS256.txt";
/// SHA-256 of `node-v26.15.1-win-x64.zip` from the official `SHASUMS256.txt`, pinned as an
/// independent check so a changed/unknown checksum file cannot silently be trusted.
pub const WINDOWS_NODE_LTS_SHA256: &str =
    "d2547f11d5f9b9d227c73ae32ce7c47ea9acfdf1fe77421268909c5e0c37de1e";
/// SHA-256 of `node-v26.15.1-win-arm64.zip` from the official `SHASUMS256.txt`.
pub const WINDOWS_NODE_LTS_SHA256_ARM64: &str =
    "41319cc1ed09ff2ec785fcc23343867d03e9479c5ebed3546a7fa50fb220729a";

/// Optional zword release pinned by this build. Only this exact version is supported.
pub const ZWORD_VERSION: &str = "0.2.6";
/// Official GitHub release download base for `v0.2.6`.
pub const ZWORD_RELEASE_BASE_URL: &str =
    "https://github.com/sai2fast/zword/releases/download/v0.2.6/";
/// Official checksum list for the release.
pub const ZWORD_SHA256SUMS_URL: &str =
    "https://github.com/sai2fast/zword/releases/download/v0.2.6/SHA256SUMS";
/// SHA-256 of the official `SHA256SUMS` file (verified against the release: 2544 bytes,
/// `0338d6eaa4d4f71a40da80dfb56fa9c862a17a13ecc64cf13da1ced172affff4`).
pub const ZWORD_SHA256SUMS_SHA256: &str =
    "0338d6eaa4d4f71a40da80dfb56fa9c862a17a13ecc64cf13da1ced172affff4";
const ZWORD_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const ZWORD_SHASUMS_TIMEOUT: Duration = Duration::from_secs(30);
const ZWORD_VERSION_CACHE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZwordArchive {
    TarGz,
    Zip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ZwordTarget {
    os: TargetOs,
    arch: &'static str,
    triple: &'static str,
    archive: &'static str,
    archive_sha256: &'static str,
    zword_sha256: &'static str,
    zword_mcp_sha256: &'static str,
    format: ZwordArchive,
}

const ZWORD_TARGET_LINUX_X86_64: ZwordTarget = ZwordTarget {
    os: TargetOs::Linux,
    arch: "x86_64",
    triple: "x86_64-unknown-linux-gnu",
    archive: "zword-v0.2.6-x86_64-unknown-linux-gnu.tar.gz",
    archive_sha256: "4191ebc6cee2c2a2ac8c2f4d3767d8c11aab565e17c660b9229c763c77bc406f",
    zword_sha256: "f2b5d7a02ce6f708370f390175ecbb266f22a1bcca066af336fc8bd380915097",
    zword_mcp_sha256: "f7f0f116d1f61d343b71f89920485e84181774ec7c7bf06da1fbbf551a89a1ee",
    format: ZwordArchive::TarGz,
};

/// Linux aarch64 pins verified from the official v0.2.6 archive and its internal SHA256SUMS
/// (archive 8bc499c6…, zword 75d8271f…, zword-mcp f888fb9e…).
const ZWORD_TARGET_LINUX_AARCH64: ZwordTarget = ZwordTarget {
    os: TargetOs::Linux,
    arch: "aarch64",
    triple: "aarch64-unknown-linux-gnu",
    archive: "zword-v0.2.6-aarch64-unknown-linux-gnu.tar.gz",
    archive_sha256: "8bc499c6cf1a6da8361a99dee3de49e0da7cf2b88da2596dd669e4e510357ea6",
    zword_sha256: "75d8271f0a6f8e3e016db11a09f030b6e9e9e0d37e666dd33d5d46fca2c557b8",
    zword_mcp_sha256: "f888fb9e6473b27b6b6b9928b4e83d16ba71e0b177d698c0ca28f1255d8e959a",
    format: ZwordArchive::TarGz,
};

const ZWORD_TARGET_WINDOWS_X86_64: ZwordTarget = ZwordTarget {
    os: TargetOs::Windows,
    arch: "x86_64",
    triple: "x86_64-pc-windows-msvc",
    archive: "zword-v0.2.6-x86_64-pc-windows-msvc.zip",
    archive_sha256: "11d001626cc3f854c68bd082ad0c03f449cac486297d8983b14fd0026402f613",
    zword_sha256: "33c2b4ce0870a577d51b35b97de0cef576660f869177facf18d4b8a6d3d5b54e",
    zword_mcp_sha256: "166d3916d5693569a939f20fc71c8a1fffc49cc9d090ebb275a87f8dbf0da7f4",
    format: ZwordArchive::Zip,
};

/// Windows aarch64 pins verified from the official v0.2.6 archive and its internal SHA256SUMS
/// (archive ff1219cd…, zword.exe 018d9211…, zword-mcp.exe 15f75f85…).
const ZWORD_TARGET_WINDOWS_AARCH64: ZwordTarget = ZwordTarget {
    os: TargetOs::Windows,
    arch: "aarch64",
    triple: "aarch64-pc-windows-msvc",
    archive: "zword-v0.2.6-aarch64-pc-windows-msvc.zip",
    archive_sha256: "ff1219cd3d68f240b930812874e66a7fc955cd32d9cd5ec78a1165e48a5b1426",
    zword_sha256: "018d921176bc227a5eead08cef2390d17532e50adb05bbe9ebeea24d18aa7e6c",
    zword_mcp_sha256: "15f75f854abf59f280ebf2f3cf9d7b31137a6caa71c67f19228b858e1e9a7e1c",
    format: ZwordArchive::Zip,
};

const ZWORD_TARGET_MACOS_AARCH64: ZwordTarget = ZwordTarget {
    os: TargetOs::MacOs,
    arch: "aarch64",
    triple: "aarch64-apple-darwin",
    archive: "zword-v0.2.6-aarch64-apple-darwin.tar.gz",
    archive_sha256: "1560f3bd043bd454ad94f11d2931b19274e3e1c8842afd737b3aa59ddffee388",
    zword_sha256: "7ef45dcc5e978d07a73c1a8c39c30f05d4141f06bc1da9ef02fbe224f0f095b1",
    zword_mcp_sha256: "b34e9bab27f4a833c469291251223a98f2bebbbad6695c380c267d313496897a",
    format: ZwordArchive::TarGz,
};

type Progress<'a> = &'a dyn Fn(&str, &str);

fn ignore_progress(_phase: &str, _detail: &str) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privilege {
    User,
    Admin,
}

impl Privilege {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Admin => "admin",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolId {
    R2,
    R2ai,
    Decai,
    Godot,
    Rust,
    Unity,
    Unreal,
    Rea,
    Zword,
}

impl ToolId {
    pub const ALL: [ToolId; 9] = [
        Self::R2,
        Self::R2ai,
        Self::Decai,
        Self::Godot,
        Self::Rust,
        Self::Unity,
        Self::Unreal,
        Self::Rea,
        Self::Zword,
    ];

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.as_str() == id)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::R2 => "r2",
            Self::R2ai => "r2ai",
            Self::Decai => "decai",
            Self::Godot => "godot",
            Self::Rust => "rust",
            Self::Unity => "unity",
            Self::Unreal => "unreal",
            Self::Rea => "rea",
            Self::Zword => "zword",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::R2 => "radare2 + r2pm",
            Self::R2ai => "r2ai",
            Self::Decai => "decai",
            Self::Godot => "Godot Engine",
            Self::Rust => "Rust (rustup)",
            Self::Unity => "Unity Editor",
            Self::Unreal => "Unreal Engine",
            Self::Rea => "REA 7.2.0",
            Self::Zword => "zword 0.2.6",
        }
    }

    pub fn purpose(self) -> &'static str {
        match self {
            Self::R2 => "Reverse engineering toolkit and plugin manager for local analysis",
            Self::R2ai => "r2pm plugin that adds AI-assisted analysis inside radare2",
            Self::Decai => "r2pm plugin that decompiles functions with the local model",
            Self::Godot => "Open-source game engine installed under ADA's user data folder",
            Self::Rust => "Rust toolchain (cargo/rustc) installed user-level with rustup",
            Self::Unity => "Unity Editor managed by the official Unity Hub",
            Self::Unreal => "Unreal Engine managed by the official Epic Games Launcher",
            Self::Rea => "REA agents runtime pinned to the supported 7.2.0 release",
            Self::Zword => {
                "Optional low-resource reverse-engineering CLI and MCP server pinned to 0.2.6"
            }
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Self::R2 | Self::R2ai | Self::Decai | Self::Zword => "analysis",
            Self::Godot | Self::Rust | Self::Unity | Self::Unreal | Self::Rea => "builder",
        }
    }
}

/// A concrete install recipe: the argv actually executed and the exact text a person can copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub program: String,
    pub args: Vec<String>,
    pub display: String,
    pub privilege: Privilege,
}

fn recipe(program: &str, args: &[&str], display: &str, privilege: Privilege) -> Recipe {
    Recipe {
        program: program.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        display: display.to_owned(),
        privilege,
    }
}

/// Abstraction over the OS so recipes, verification and the admin policy are testable with stubs.
pub trait Host {
    fn os(&self) -> TargetOs;
    /// Whether this process already has an elevated Windows token. Honest `false` outside
    /// Windows or when the query fails; pure/test hosts override it without spawning a shell or
    /// blocking the UI thread.
    fn process_elevated(&self) -> bool {
        false
    }
    fn which(&self, program: &str) -> Option<String>;
    fn agy_env(&self) -> Option<String> {
        None
    }
    fn run(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<(bool, String), String>;
    /// Latest official release for one tool, cached by the real host. Tests stub this without
    /// touching the network; `None` is an honest failure, never an invented version.
    fn latest(&self, id: ToolId) -> Option<String> {
        let _ = id;
        None
    }
    /// Installed engine from platform detection: `(program, version, verified)`.
    fn engine_status(&self, builder: &str, data_dir: &Path) -> Option<(String, Option<String>, bool)> {
        let _ = (builder, data_dir);
        None
    }
    /// Official Unity Hub executable when it can be located.
    fn unity_hub(&self) -> Option<String> {
        self.which("Unity Hub").or_else(|| self.which("unity-hub"))
    }
    /// Same as [`Host::run`], keeping the real exit code when the OS reports it. Windows UAC
    /// cancellation is detected from exit code 1223 / `ERROR_CANCELLED`.
    fn run_status(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<(Option<i32>, bool, String), String> {
        let (ok, output) = self.run(program, args, timeout)?;
        Ok((ok.then_some(0), ok, output))
    }
    /// User-level local data base: `%LOCALAPPDATA%` on Windows (or `AppData/Local` under the
    /// user profile), `~/.cache` on Linux, `~/Library/Caches` on macOS.
    fn local_data_dir(&self) -> Option<PathBuf> {
        Dirs::resolve(self.os(), |key| std::env::var_os(key)).cache
    }
    /// Fetches a bounded text resource (the official `SHASUMS256.txt`). `Err` is a literal
    /// transport/status failure; tests stub it without a socket.
    fn http_text(&self, url: &str, timeout: Duration) -> Result<String, String> {
        let _ = timeout;
        Err(format!("network access is not available for {url}"))
    }
    /// Downloads `url` to `dest` (official Node.js ZIP). `Err` is a literal failure; tests stub it.
    fn download(&self, url: &str, dest: &Path, timeout: Duration) -> Result<(), String> {
        let _ = (url, dest, timeout);
        Err(format!("download is not available for {url}"))
    }
    /// SHA-256 of a local file, lowercase hex, computed with the shared `sha2` crate.
    fn sha256_file(&self, path: &Path) -> Result<String, String> {
        file_sha256(path)
    }
    /// Extracts a ZIP archive into `dest` using the OS facility (PowerShell `Expand-Archive` on
    /// Windows), never requesting administrator elevation.
    fn extract_zip(&self, archive: &Path, dest: &Path) -> Result<(), String>;
    /// Makes `dirs` part of the effective search path for this process and its children.
    fn register_search_dirs(&self, dirs: &[PathBuf]) {
        let _ = dirs;
    }
    /// Real architecture detected for the running host (never assumed from the OS name).
    fn arch(&self) -> Option<String> {
        crate::runtime_env::detect_os_info().arch
    }
    /// Runs `zword --version` or `zword-mcp --version` with a bounded timeout. The system host
    /// caches the observed output per process; pure test hosts use their injected runner.
    fn zword_version(&self, program: &str) -> Result<(bool, String), String> {
        self.run(program, &["--version".to_owned()], PROBE_TIMEOUT)
    }
    /// SHA-256 of a text body (used to verify the pinned `SHA256SUMS` file before trusting it).
    fn sha256_text(&self, text: &str) -> Result<String, String> {
        Ok(bytes_sha256(text.as_bytes()))
    }
    /// Windows Microsoft Visual C++ v14 runtime diagnostic; `None` when it cannot be checked.
    fn vc_runtime_v14(&self) -> Option<bool> {
        None
    }
}

/// The real host: portable lookup plus the bounded process runner of the wave-4 helpers.
pub struct SystemHost;

impl Host for SystemHost {
    fn os(&self) -> TargetOs {
        TargetOs::current()
    }

    fn process_elevated(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            crate::platform::winapi::is_process_elevated()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    fn which(&self, program: &str) -> Option<String> {
        crate::platform::which::which(program).map(|path| path.display().to_string())
    }

    fn agy_env(&self) -> Option<String> {
        std::env::var("AGY_BIN").ok()
    }

    fn run(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<(bool, String), String> {
        let resolved = crate::wave4::resolve_program(program)?;
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        crate::wave4::run_capture(&resolved, &refs, timeout)
    }

    fn run_status(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<(Option<i32>, bool, String), String> {
        let resolved = crate::wave4::resolve_program(program)?;
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        crate::wave4::run_capture_status(&resolved, &refs, timeout)
    }

    fn http_text(&self, url: &str, timeout: Duration) -> Result<String, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(5)
            .max_redirects_will_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into();
        let response = agent
            .get(url)
            .header("User-Agent", "ADA")
            .header("Accept", "text/plain, application/octet-stream;q=0.9")
            .call()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => {
                    format!("{url} did not answer within {} s", timeout.as_secs())
                }
                other => format!("cannot reach {url}: {other}"),
            })?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("{url} returned HTTP {status}"));
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(1 << 20)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{url} failed while reading: {error}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn download(&self, url: &str, dest: &Path, timeout: Duration) -> Result<(), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(5)
            .max_redirects_will_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into();
        let response = agent
            .get(url)
            .header("User-Agent", "ADA")
            .call()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => {
                    format!("{url} did not answer within {} s", timeout.as_secs())
                }
                other => format!("cannot reach {url}: {other}"),
            })?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("{url} returned HTTP {status}"));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        let mut file = File::create(dest)
            .map_err(|error| format!("cannot create {}: {error}", dest.display()))?;
        let mut reader = response
            .into_body()
            .into_reader()
            .take(WINDOWS_NODE_MAX_BYTES + 1);
        let copied = std::io::copy(&mut reader, &mut file)
            .map_err(|error| format!("failed while saving {url} to {}: {error}", dest.display()))?;
        if copied > WINDOWS_NODE_MAX_BYTES {
            let _ = std::fs::remove_file(dest);
            return Err(format!(
                "{url} exceeded the maximum download size of {WINDOWS_NODE_MAX_BYTES} bytes"
            ));
        }
        Ok(())
    }

    fn register_search_dirs(&self, dirs: &[PathBuf]) {
        crate::platform::which::add_search_dirs(dirs);
    }

    fn arch(&self) -> Option<String> {
        crate::runtime_env::detect_os_info().arch
    }

    fn zword_version(&self, program: &str) -> Result<(bool, String), String> {
        cached_zword_version(program)
    }

    fn vc_runtime_v14(&self) -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            let root = std::env::var_os("SystemRoot")
                .or_else(|| std::env::var_os("WINDIR"))?;
            let path = PathBuf::from(root).join("System32").join("vcruntime140.dll");
            Some(path.is_file())
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    fn extract_zip(&self, archive: &Path, dest: &Path) -> Result<(), String> {
        powershell_extract_zip(self, archive, dest)
    }

    fn latest(&self, id: ToolId) -> Option<String> {
        cached_latest(id)
    }

    fn engine_status(&self, builder: &str, data_dir: &Path) -> Option<(String, Option<String>, bool)> {
        let places =
            crate::detection::engines::Places::here(data_dir.join("engines"));
        let inventory = crate::detection::engines::inventory_for(&places, self.os());
        let builder = match builder {
            "unity" => crate::detection::engines::Builder::Unity,
            "unreal" => crate::detection::engines::Builder::Unreal,
            "godot" => crate::detection::engines::Builder::Godot,
            "rust" => crate::detection::engines::Builder::Rust,
            _ => return None,
        };
        let installed = inventory.best(builder)?;
        let program = installed.program.display().to_string();
        let version = installed.version.clone();
        let verified = match builder {
            crate::detection::engines::Builder::Unreal => {
                let root = installed
                    .program
                    .ancestors()
                    .find(|root| root.join("Engine/Build/Build.version").is_file());
                root.is_some() && version.is_some()
            }
            crate::detection::engines::Builder::Unity => {
                installed.program.is_file() && version.is_some()
            }
            _ => installed.program.is_file(),
        };
        Some((program, version, verified))
    }

    fn unity_hub(&self) -> Option<String> {
        if let Some(path) = self
            .which("Unity Hub")
            .or_else(|| self.which("unity-hub"))
        {
            return Some(path);
        }
        let mut candidates = vec![
            PathBuf::from("/Applications/Unity Hub.app/Contents/MacOS/Unity Hub"),
            PathBuf::from("/usr/bin/unityhub"),
            PathBuf::from("/usr/bin/unity-hub"),
        ];
        for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(key) {
                candidates.push(
                    PathBuf::from(base)
                        .join("Unity Hub")
                        .join("Unity Hub.exe"),
                );
            }
        }
        candidates
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| path.display().to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Windows Node.js/npm bootstrap helpers
// ---------------------------------------------------------------------------------------------

/// PowerShell single-quoted string literal with `'` doubled.
fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Resolves Windows PowerShell, falling back to PowerShell 7 (`pwsh`) when Windows PowerShell is
/// unavailable. Used by ZIP extraction, UAC elevation, prerequisites and recipe execution.
fn resolve_powershell(host: &dyn Host) -> Option<String> {
    ["powershell", "powershell.exe", "pwsh", "pwsh.exe"]
        .iter()
        .find_map(|name| host.which(name))
}

/// Quotes one Windows command-line argument according to `CommandLineToArgvW` rules: whitespace
/// and quotes force quoting, quotes are escaped with backslashes, and backslashes before a quote
/// or the closing quote are doubled. Passing one pre-quoted command line string to
/// `Start-Process -ArgumentList` works in Windows PowerShell 5.1 without splitting spaces.
fn windows_arg_quote(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_owned();
    }
    if !arg.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return arg.to_owned();
    }
    let mut out = String::new();
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(other);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Extracts `archive` into `dest` with PowerShell `Expand-Archive`, user scope only.
fn powershell_extract_zip(host: &dyn Host, archive: &Path, dest: &Path) -> Result<(), String> {
    let powershell = resolve_powershell(host).ok_or_else(|| {
        format!(
            "cannot extract {}: PowerShell (powershell or pwsh) was not found on PATH or usual Windows folders",
            archive.display()
        )
    })?;
    std::fs::create_dir_all(dest)
        .map_err(|error| format!("cannot create {}: {error}", dest.display()))?;
    let script = format!(
        "$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
        ps_quote(&archive.display().to_string()),
        ps_quote(&dest.display().to_string())
    );
    let args = vec![
        "-NoProfile".to_owned(),
        "-ExecutionPolicy".to_owned(),
        "Bypass".to_owned(),
        "-Command".to_owned(),
        script,
    ];
    match host.run(&powershell, &args, INSTALL_TIMEOUT) {
        Ok((true, _)) => Ok(()),
        Ok((false, output)) => Err(format!(
            "Expand-Archive failed: {}",
            nonempty_or(&output, "powershell exited with an error")
        )),
        Err(error) => Err(format!("cannot run powershell Expand-Archive: {error}")),
    }
}

/// Lowercase SHA-256 of a local file, read in chunks (the Node.js ZIP is not loaded into memory).
fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Lowercase SHA-256 of a byte slice (used for the pinned `SHA256SUMS` body).
fn bytes_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Bounded per-process cache of `zword --version` / `zword-mcp --version` output, so repeated
/// tooling status/detection calls do not spawn the binaries every turn.
fn cached_zword_version(program: &str) -> Result<(bool, String), String> {
    static CACHE: OnceLock<
        Mutex<std::collections::HashMap<String, (Instant, Result<(bool, String), String>)>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some((at, value)) = guard.get(program)
            && at.elapsed() < ZWORD_VERSION_CACHE_TTL
        {
            return value.clone();
        }
    }
    let result = SystemHost.run(program, &["--version".to_owned()], PROBE_TIMEOUT);
    let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
    guard.insert(program.to_owned(), (Instant::now(), result.clone()));
    result
}

/// Finds the SHA-256 entry for `archive` in the official `SHASUMS256.txt` text.
fn parse_shasums256(body: &str, archive: &str) -> Option<String> {
    for line in body.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let name = name.trim_start_matches('*');
        if name != archive {
            continue;
        }
        if hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn normalize_windows_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"').replace('/', "\\");
    let mut normalized = trimmed.trim_end_matches('\\').to_owned();
    normalized.make_ascii_lowercase();
    normalized
}

fn same_windows_path(left: &str, right: &str) -> bool {
    normalize_windows_path(left) == normalize_windows_path(right)
}

/// Node.js LTS folder under `%LOCALAPPDATA%\ADA\tools\node\v<version>`.
fn windows_node_install_dir(local_data: &Path) -> PathBuf {
    local_data
        .join("ADA")
        .join("tools")
        .join("node")
        .join(format!("v{WINDOWS_NODE_LTS_VERSION}"))
}

/// User-level npm global prefix under `%LOCALAPPDATA%\ADA\npm` (Windows shims live in the prefix
/// itself, not in a `bin` subfolder).
fn windows_npm_prefix(local_data: &Path) -> PathBuf {
    local_data.join("ADA").join("npm")
}

fn resolve_node_program(host: &dyn Host) -> Option<String> {
    host.which("node").or_else(|| host.which("node.exe"))
}

fn resolve_npm_program(host: &dyn Host) -> Option<String> {
    host.which("npm").or_else(|| host.which("npm.cmd"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NodeNpm {
    node_path: String,
    node_version: String,
    npm_path: String,
    npm_version: String,
}

/// Probes Node.js and npm through the host's effective path and verifies the exact versions.
fn check_windows_node_npm(host: &dyn Host) -> Result<NodeNpm, String> {
    let node_path = resolve_node_program(host).ok_or_else(|| {
        format!(
            "Node.js executable not found (node); Node.js in the REA {} engine range {} is required",
            crate::detection::rea::REA_VERSION,
            crate::detection::rea::REA_NODE_RANGE
        )
    })?;
    let (ok, output) = host.run(&node_path, &["--version".to_owned()], PROBE_TIMEOUT)?;
    if !ok {
        return Err(format!(
            "node --version exited with an error: {}",
            nonempty_or(&output, "no output")
        ));
    }
    let node_version = first_line(&output);
    if !crate::detection::rea::node_version_satisfies(&node_version) {
        return Err(format!(
            "Node.js {node_version} does not satisfy REA {} engine range {}",
            crate::detection::rea::REA_VERSION,
            crate::detection::rea::REA_NODE_RANGE
        ));
    }
    let npm_path = resolve_npm_program(host)
        .ok_or_else(|| "npm executable not found (npm)".to_owned())?;
    let (ok, output) = host.run(&npm_path, &["--version".to_owned()], PROBE_TIMEOUT)?;
    if !ok {
        return Err(format!(
            "npm --version exited with an error: {}",
            nonempty_or(&output, "no output")
        ));
    }
    let npm_version = first_line(&output);
    if npm_version.is_empty() {
        return Err("npm --version printed no version".to_owned());
    }
    Ok(NodeNpm {
        node_path,
        node_version,
        npm_path,
        npm_version,
    })
}

fn ensure_npm_user_prefix(
    host: &dyn Host,
    npm_path: &str,
    prefix: &Path,
    progress: Progress<'_>,
) -> Result<(), String> {
    let prefix_text = prefix.display().to_string();
    let get_args = vec![
        "config".to_owned(),
        "get".to_owned(),
        "prefix".to_owned(),
    ];
    if let Ok((true, output)) = host.run(npm_path, &get_args, PROBE_TIMEOUT)
        && same_windows_path(&first_line(&output), &prefix_text)
    {
        return Ok(());
    }
    progress(
        "configuring-npm",
        &format!("setting npm user prefix to {prefix_text}"),
    );
    let set_args = vec![
        "config".to_owned(),
        "set".to_owned(),
        "prefix".to_owned(),
        prefix_text.clone(),
    ];
    match host.run(npm_path, &set_args, PROBE_TIMEOUT) {
        Ok((true, _)) => {}
        Ok((false, output)) => {
            return Err(format!(
                "npm config set prefix {prefix_text} failed: {}",
                nonempty_or(&output, "npm exited with an error")
            ));
        }
        Err(error) => return Err(format!("cannot run npm config set prefix: {error}")),
    }
    match host.run(npm_path, &get_args, PROBE_TIMEOUT) {
        Ok((true, output)) => {
            let observed = first_line(&output);
            if same_windows_path(&observed, &prefix_text) {
                Ok(())
            } else {
                Err(format!(
                    "npm config get prefix returned {observed}, expected {prefix_text}"
                ))
            }
        }
        Ok((false, output)) => Err(format!(
            "npm config get prefix failed after setting it: {}",
            nonempty_or(&output, "npm exited with an error")
        )),
        Err(error) => Err(format!("cannot run npm config get prefix: {error}")),
    }
}

fn find_extracted_node_root(staging: &Path, archive: &str) -> Option<PathBuf> {
    let root_name = archive.strip_suffix(".zip").unwrap_or(archive);
    let expected = staging.join(root_name);
    if expected.join("node.exe").is_file() && expected.join("npm.cmd").is_file() {
        return Some(expected);
    }
    if staging.join("node.exe").is_file() && staging.join("npm.cmd").is_file() {
        return Some(staging.to_path_buf());
    }
    let entries = std::fs::read_dir(staging).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir() && path.join("node.exe").is_file() && path.join("npm.cmd").is_file()
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

/// Pinned Windows Node.js asset for the real host architecture. Never silently falls back to
/// x64 on an arm64 host: every supported architecture carries its own archive and SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsNodeTarget {
    archive: &'static str,
    url: &'static str,
    sha256: &'static str,
}

fn windows_node_target(host: &dyn Host) -> Result<WindowsNodeTarget, String> {
    let arch = normalize_host_arch(host.arch().as_deref())
        .map_err(|error| format!("Node.js bootstrap has no verified Windows asset: {error}"))?;
    match arch {
        "x86_64" => Ok(WindowsNodeTarget {
            archive: WINDOWS_NODE_LTS_ARCHIVE,
            url: WINDOWS_NODE_LTS_URL,
            sha256: WINDOWS_NODE_LTS_SHA256,
        }),
        "aarch64" => Ok(WindowsNodeTarget {
            archive: WINDOWS_NODE_LTS_ARCHIVE_ARM64,
            url: WINDOWS_NODE_LTS_URL_ARM64,
            sha256: WINDOWS_NODE_LTS_SHA256_ARM64,
        }),
        other => Err(format!(
            "Node.js bootstrap has no verified Windows asset for host architecture `{other}`"
        )),
    }
}

/// Ensures a valid user-level Node.js (REA range) and npm exist on Windows. Idempotent: reusable
/// Node/npm are verified without downloading; otherwise winget is tried first, then the official
/// nodejs.org ZIP verified against `SHASUMS256.txt` and extracted under `%LOCALAPPDATA%\ADA`.
fn bootstrap_windows_node_npm(host: &dyn Host, progress: Progress<'_>) -> Result<NodeNpm, String> {
    if host.os() != TargetOs::Windows {
        return Err("Node.js/npm bootstrap is only implemented for Windows".into());
    }
    if !crate::detection::rea::node_version_satisfies(WINDOWS_NODE_LTS_VERSION) {
        return Err(format!(
            "pinned Node.js LTS {WINDOWS_NODE_LTS_VERSION} does not satisfy REA {} engine range {}",
            crate::detection::rea::REA_VERSION,
            crate::detection::rea::REA_NODE_RANGE
        ));
    }
    let local_data = host.local_data_dir().ok_or_else(|| {
        "cannot determine %LOCALAPPDATA% for the user-level Node.js and npm install".to_owned()
    })?;
    let node_dir = windows_node_install_dir(&local_data);
    let npm_prefix = windows_npm_prefix(&local_data);
    // Register known user-level folders first so a previous bootstrap install resolves without
    // requiring ADA to restart, and the idempotence probe sees it.
    host.register_search_dirs(&[node_dir.clone(), npm_prefix.clone()]);
    if let Ok(existing) = check_windows_node_npm(host) {
        progress(
            "verifying",
            &format!(
                "reusing existing Node.js {} ({}) and npm {} ({})",
                existing.node_version, existing.node_path, existing.npm_version, existing.npm_path
            ),
        );
        ensure_npm_user_prefix(host, &existing.npm_path, &npm_prefix, progress)?;
        return Ok(existing);
    }

    let target = windows_node_target(host)?;

    if let Some(winget) = host.which("winget") {
        progress(
            "winget-node",
            "installing Node.js LTS via winget (OpenJS.NodeJS.LTS)",
        );
        let args: Vec<String> = [
            "install",
            "--id",
            "OpenJS.NodeJS.LTS",
            "-e",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--silent",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        match host.run(&winget, &args, INSTALL_TIMEOUT) {
            Ok((true, _)) => match check_windows_node_npm(host) {
                Ok(existing) => {
                    progress(
                        "verifying",
                        &format!(
                            "Node.js {} and npm {} installed via winget",
                            existing.node_version, existing.npm_version
                        ),
                    );
                    ensure_npm_user_prefix(host, &existing.npm_path, &npm_prefix, progress)?;
                    return Ok(existing);
                }
                Err(error) => progress(
                    "winget-node",
                    &format!(
                        "winget finished but Node.js/npm verification failed ({error}); falling back to the official nodejs.org ZIP"
                    ),
                ),
            },
            Ok((false, output)) => progress(
                "winget-node",
                &format!(
                    "winget failed ({}); falling back to the official nodejs.org ZIP",
                    nonempty_or(&output, "winget exited with an error")
                ),
            ),
            Err(error) => progress(
                "winget-node",
                &format!(
                    "winget could not run ({error}); falling back to the official nodejs.org ZIP"
                ),
            ),
        }
    } else {
        progress(
            "winget-node",
            "winget not found on PATH; using the official nodejs.org portable ZIP",
        );
    }

    let tools_dir = local_data.join("ADA").join("tools").join("node");
    std::fs::create_dir_all(&tools_dir)
        .map_err(|error| format!("cannot create {}: {error}", tools_dir.display()))?;
    let archive = tools_dir.join(target.archive);
    progress(
        "downloading-node",
        &format!(
            "downloading Node.js v{WINDOWS_NODE_LTS_VERSION} from {}",
            target.url
        ),
    );
    if let Err(error) = host.download(target.url, &archive, WINDOWS_NODE_DOWNLOAD_TIMEOUT) {
        let _ = std::fs::remove_file(&archive);
        return Err(format!(
            "cannot download Node.js v{WINDOWS_NODE_LTS_VERSION}: {error}"
        ));
    }

    progress(
        "verifying-sha256",
        &format!(
            "fetching official SHASUMS256.txt and verifying SHA-256 of {}",
            target.archive
        ),
    );
    let verification = (|| -> Result<(), String> {
        let shasums = host
            .http_text(WINDOWS_NODE_LTS_SHASUMS_URL, WINDOWS_NODE_SHASUMS_TIMEOUT)
            .map_err(|error| format!("cannot read official SHASUMS256.txt: {error}"))?;
        let official = parse_shasums256(&shasums, target.archive).ok_or_else(|| {
            format!("official SHASUMS256.txt does not list {}", target.archive)
        })?;
        if !official.eq_ignore_ascii_case(target.sha256) {
            return Err(format!(
                "official SHA-256 for {} is {official}, expected pinned {}; aborting before extraction",
                target.archive, target.sha256
            ));
        }
        let actual = host
            .sha256_file(&archive)
            .map_err(|error| format!("cannot compute SHA-256 of {}: {error}", archive.display()))?;
        if !actual.eq_ignore_ascii_case(&official) {
            return Err(format!(
                "SHA-256 mismatch for {}: expected {official}, got {actual}; aborting before extracting or executing Node.js",
                target.archive
            ));
        }
        Ok(())
    })();
    if let Err(error) = verification {
        let _ = std::fs::remove_file(&archive);
        return Err(error);
    }

    progress(
        "extracting-node",
        &format!(
            "extracting Node.js v{WINDOWS_NODE_LTS_VERSION} into {}",
            node_dir.display()
        ),
    );
    let staging = tools_dir.join(format!("v{}.extracting", WINDOWS_NODE_LTS_VERSION));
    let _ = std::fs::remove_dir_all(&staging);
    let extraction = (|| -> Result<(), String> {
        std::fs::create_dir_all(&staging)
            .map_err(|error| format!("cannot create {}: {error}", staging.display()))?;
        host.extract_zip(&archive, &staging)
            .map_err(|error| format!("cannot extract {}: {error}", target.archive))?;
        let root = find_extracted_node_root(&staging, target.archive).ok_or_else(|| {
            format!("{} did not contain node.exe and npm.cmd", target.archive)
        })?;
        if node_dir.exists() {
            std::fs::remove_dir_all(&node_dir).map_err(|error| {
                format!(
                    "cannot replace existing Node.js folder {}: {error}",
                    node_dir.display()
                )
            })?;
        }
        if root == staging {
            std::fs::rename(&staging, &node_dir)
                .map_err(|error| format!("cannot move Node.js into {}: {error}", node_dir.display()))?;
        } else {
            std::fs::rename(&root, &node_dir)
                .map_err(|error| format!("cannot move Node.js into {}: {error}", node_dir.display()))?;
            let _ = std::fs::remove_dir_all(&staging);
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&archive);
    if let Err(error) = extraction {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    if !node_dir.join("node.exe").is_file() || !node_dir.join("npm.cmd").is_file() {
        let _ = std::fs::remove_dir_all(&node_dir);
        return Err(format!(
            "Node.js extraction is incomplete in {}",
            node_dir.display()
        ));
    }
    host.register_search_dirs(&[node_dir.clone(), npm_prefix.clone()]);
    progress(
        "verifying",
        &format!(
            "verifying Node.js v{WINDOWS_NODE_LTS_VERSION} and npm from {}",
            node_dir.display()
        ),
    );
    let installed = check_windows_node_npm(host)
        .map_err(|error| format!("Node.js/npm verification after extraction failed: {error}"))?;
    ensure_npm_user_prefix(host, &installed.npm_path, &npm_prefix, progress)?;
    let verified = check_windows_node_npm(host)
        .map_err(|error| format!("Node.js/npm verification after npm prefix setup failed: {error}"))?;
    progress(
        "verifying",
        &format!("verified Node.js {} and npm {}", verified.node_version, verified.npm_version),
    );
    Ok(verified)
}

fn windows_bootstrap_available(id: ToolId, os: TargetOs) -> bool {
    id == ToolId::Rea && os == TargetOs::Windows
}

fn nonempty_or(output: &str, fallback: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        cap(trimmed, DETAIL_CAP)
    }
}

// ---------------------------------------------------------------------------------------------
// Official latest version (bounded, cached; failure is an honest None)
// ---------------------------------------------------------------------------------------------

fn latest_url(id: ToolId) -> Option<&'static str> {
    match id {
        ToolId::Godot => Some("https://api.github.com/repos/godotengine/godot/releases/latest"),
        ToolId::Rust => Some("https://static.rust-lang.org/dist/channel-rust-stable.toml"),
        ToolId::Rea => Some("https://registry.npmjs.org/rea-agents/latest"),
        ToolId::Unity => Some(
            "https://services.api.unity.com/unity/editor/release/v1/releases?limit=1&order=RELEASE_DATE_DESC",
        ),
        ToolId::Unreal => Some("https://api.github.com/repos/EpicGames/UnrealEngine/releases/latest"),
        ToolId::R2 | ToolId::R2ai | ToolId::Decai | ToolId::Zword => None,
    }
}

/// Parses one official response. Pure so the network seam is testable without a socket.
pub(crate) fn parse_latest_response(id: ToolId, body: &str) -> Option<String> {
    match id {
        ToolId::Godot => {
            let value: Value = serde_json::from_str(body).ok()?;
            let tag = value
                .get("tag_name")
                .and_then(Value::as_str)
                .or_else(|| value.get(0)?.get("tag_name")?.as_str())?;
            let tag = tag.trim();
            let version = tag
                .strip_suffix("-stable")
                .or_else(|| tag.strip_prefix("stable-"))
                .unwrap_or(tag);
            crate::detection::engines::parse_version_output(version)
        }
        ToolId::Rust => {
            let mut in_pkg = false;
            for line in body.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') {
                    in_pkg = trimmed == "[pkg.rust]";
                    continue;
                }
                if in_pkg && trimmed.starts_with("version") {
                    let rhs = trimmed.split_once('=')?.1.trim().trim_matches('"');
                    return crate::detection::engines::parse_version_output(rhs);
                }
            }
            None
        }
        ToolId::Rea => {
            let value: Value = serde_json::from_str(body).ok()?;
            let version = value.get("version")?.as_str()?.trim();
            (!version.is_empty()).then(|| version.to_owned())
        }
        ToolId::Unity => {
            let value: Value = serde_json::from_str(body).ok()?;
            let version = value
                .get("results")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(|first| first.get("version"))
                .and_then(Value::as_str)
                .or_else(|| value.get("version").and_then(Value::as_str))?;
            let version = version.trim();
            (!version.is_empty()).then(|| version.to_owned())
        }
        ToolId::Unreal => {
            let value: Value = serde_json::from_str(body).ok()?;
            let tag = value
                .get("tag_name")
                .and_then(Value::as_str)
                .or_else(|| value.get("name").and_then(Value::as_str))?;
            crate::detection::engines::parse_version_output(tag)
        }
        ToolId::R2 | ToolId::R2ai | ToolId::Decai | ToolId::Zword => None,
    }
}

fn fetch_latest_official(id: ToolId) -> Option<String> {
    let url = latest_url(id)?;
    let headers = [
        ("User-Agent", "ADA".to_owned()),
        ("Accept", "application/json, text/plain;q=0.9".to_owned()),
    ];
    let (status, body) = crate::wave4::http(
        "GET",
        url,
        &headers,
        None,
        LATEST_TIMEOUT,
        1 << 20,
    )
    .ok()?;
    if !(200..300).contains(&status) {
        return None;
    }
    parse_latest_response(id, &body)
}

fn cached_latest(id: ToolId) -> Option<String> {
    let url = latest_url(id)?;
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, (Instant, Option<String>)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some((at, value)) = guard.get(url)
            && at.elapsed() < LATEST_CACHE_TTL
        {
            return value.clone();
        }
    }
    let fetched = fetch_latest_official(id);
    let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
    guard.insert(url.to_owned(), (Instant::now(), fetched.clone()));
    fetched
}

// ---------------------------------------------------------------------------------------------
// Tooling recipes (r2, r2ai, decai)
// ---------------------------------------------------------------------------------------------

fn tool_privilege(id: ToolId, os: TargetOs) -> Privilege {
    match (id, os) {
        (ToolId::R2, TargetOs::Linux) => Privilege::Admin,
        (ToolId::Unity | ToolId::Unreal, TargetOs::Windows) => Privilege::Admin,
        _ => Privilege::User,
    }
}

fn godot_install_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("engines").join("godot")
}

fn rea_install_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("rea")
}

fn sh_quote(text: &str) -> String {
    shell_join(std::iter::once(text))
}

fn command_display(program: &str, args: &[&str]) -> String {
    shell_join(std::iter::once(program).chain(args.iter().copied()))
}

fn godot_recipe(os: TargetOs, host: &dyn Host, data_dir: &Path) -> Result<Recipe, String> {
    let version = host.latest(ToolId::Godot).ok_or_else(|| {
        "latest official Godot version is unavailable; cannot choose a download URL (check network or https://godotengine.org/download)"
            .to_owned()
    })?;
    let dir = godot_install_dir(data_dir);
    let dir_text = dir.display().to_string();
    let archive_text = dir.join("godot.zip").display().to_string();
    match os {
        TargetOs::MacOs | TargetOs::Linux => {
            let asset = match os {
                TargetOs::MacOs => "macos.universal.zip",
                _ => match normalize_host_arch(host.arch().as_deref())? {
                    "aarch64" => "linux.arm64.zip",
                    _ => "linux.x86_64.zip",
                },
            };
            let url = format!(
                "https://github.com/godotengine/godot/releases/download/{version}-stable/Godot_v{version}-stable_{asset}"
            );
            let script = format!(
                "mkdir -p {} && curl -fsSL {} -o {} && unzip -o {} -d {} && (chmod +x {}/Godot_v* {}/Godot*.app/Contents/MacOS/Godot 2>/dev/null || true)",
                sh_quote(&dir_text),
                sh_quote(&url),
                sh_quote(&archive_text),
                sh_quote(&archive_text),
                sh_quote(&dir_text),
                sh_quote(&dir_text),
                sh_quote(&dir_text)
            );
            let args = ["-c", script.as_str()];
            Ok(Recipe {
                program: "sh".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("sh", &args),
                privilege: Privilege::User,
            })
        }
        TargetOs::Windows => {
            let asset = "win64.exe.zip";
            let url = format!(
                "https://github.com/godotengine/godot/releases/download/{version}-stable/Godot_v{version}-stable_{asset}"
            );
            let archive_win = dir.join("godot.zip").display().to_string().replace('/', "\\");
            let dir_win = dir_text.replace('/', "\\");
            let script = format!(
                "New-Item -ItemType Directory -Force -Path '{}' | Out-Null; Invoke-WebRequest -Uri '{}' -OutFile '{}'; Expand-Archive -Force '{}' '{}'",
                dir_win.replace('\'', "''"),
                url.replace('\'', "''"),
                archive_win.replace('\'', "''"),
                archive_win.replace('\'', "''"),
                dir_win.replace('\'', "''")
            );
            let args = [
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script.as_str(),
            ];
            Ok(Recipe {
                program: "powershell".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("powershell", &args),
                privilege: Privilege::User,
            })
        }
        TargetOs::Other => Err("No Godot install recipe for this platform".into()),
    }
}

fn rust_recipe(os: TargetOs, host: &dyn Host) -> Result<Recipe, String> {
    match os {
        TargetOs::MacOs | TargetOs::Linux => {
            let script = "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable";
            let args = ["-c", script];
            Ok(Recipe {
                program: "sh".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("sh", &args),
                privilege: Privilege::User,
            })
        }
        TargetOs::Windows => {
            let arch = normalize_host_arch(host.arch().as_deref())?;
            let rustup_arch = match arch {
                "x86_64" => "x86_64",
                "aarch64" => "aarch64",
                other => {
                    return Err(format!(
                        "rustup bootstrap has no verified Windows variant for host architecture `{other}`"
                    ));
                }
            };
            let script = format!(
                "Invoke-WebRequest -Uri 'https://win.rustup.rs/{rustup_arch}' -OutFile \"$env:TEMP\\rustup-init.exe\"; & \"$env:TEMP\\rustup-init.exe\" -y --profile minimal --default-toolchain stable"
            );
            let args = [
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script.as_str(),
            ];
            Ok(Recipe {
                program: "powershell".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("powershell", &args),
                privilege: Privilege::User,
            })
        }
        TargetOs::Other => Err("No Rust rustup install recipe for this platform".into()),
    }
}

fn rea_recipe(host: &dyn Host, data_dir: &Path) -> Result<Recipe, String> {
    let dir = rea_install_dir(data_dir).display().to_string();
    let args = ["install", "--prefix", dir.as_str(), "rea-agents@7.2.0"];
    // Resolve npm through the portable lookup (macOS Homebrew lives in /opt/homebrew/bin), so a
    // LaunchServices PATH never hides the installer; a missing npm is still caught by the
    // prerequisite check before anything runs.
    let npm = host
        .which("npm")
        .or_else(|| host.which("npm.cmd"))
        .unwrap_or_else(|| "npm".to_owned());
    let display = command_display(&npm, &args);
    Ok(Recipe {
        program: npm,
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        display,
        privilege: Privilege::User,
    })
}

// ---------------------------------------------------------------------------------------------
// Optional zword 0.2.6 installation, verification and detection
// ---------------------------------------------------------------------------------------------

/// Normalizes a real reported host architecture (`host.arch()`) to the release naming; `None`
/// for unknown values.
fn normalize_host_arch(arch: Option<&str>) -> Result<&'static str, String> {
    let raw = arch.map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| {
        "cannot resolve the real host architecture (unsupported platform/architecture)".to_owned()
    })?;
    match raw.to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" | "x86-64" => Ok("x86_64"),
        "aarch64" | "arm64" => Ok("aarch64"),
        _ => Err(format!("unsupported host architecture `{raw}`")),
    }
}

/// Normalizes a real reported architecture to the zword release naming; `None` for unknown values.
fn normalize_zword_arch(arch: Option<&str>) -> Result<&'static str, String> {
    normalize_host_arch(arch).map_err(|error| format!("zword 0.2.6 {error}"))
}

fn os_display_name(os: TargetOs) -> &'static str {
    match os {
        TargetOs::Linux => "linux",
        TargetOs::MacOs => "macos",
        TargetOs::Windows => "windows",
        TargetOs::Other => "other",
    }
}

/// Resolves the pinned official v0.2.6 archive and binary hashes for the real OS/architecture.
fn zword_target_for(os: TargetOs, arch: Option<&str>) -> Result<ZwordTarget, String> {
    let arch = normalize_zword_arch(arch)?;
    match (os, arch) {
        (TargetOs::Linux, "x86_64") => Ok(ZWORD_TARGET_LINUX_X86_64),
        (TargetOs::Linux, "aarch64") => Ok(ZWORD_TARGET_LINUX_AARCH64),
        (TargetOs::Windows, "x86_64") => Ok(ZWORD_TARGET_WINDOWS_X86_64),
        (TargetOs::Windows, "aarch64") => Ok(ZWORD_TARGET_WINDOWS_AARCH64),
        (TargetOs::MacOs, "aarch64") => Ok(ZWORD_TARGET_MACOS_AARCH64),
        (TargetOs::MacOs, "x86_64") => Err(
            "zword 0.2.6 has no official macOS x86_64 binary; only source build is available outside ADA"
                .to_owned(),
        ),
        (os, _) => Err(format!(
            "zword 0.2.6 unsupported platform/architecture: {}",
            os_display_name(os)
        )),
    }
}

fn zword_binary_name(os: TargetOs) -> &'static str {
    if os == TargetOs::Windows {
        "zword.exe"
    } else {
        "zword"
    }
}

fn zword_mcp_binary_name(os: TargetOs) -> &'static str {
    if os == TargetOs::Windows {
        "zword-mcp.exe"
    } else {
        "zword-mcp"
    }
}

/// Private user-level install folder: `<data>/tools/zword/v0.2.6/<arch>`.
fn zword_install_dir(data_dir: &Path, target: &ZwordTarget) -> PathBuf {
    data_dir
        .join("tools")
        .join("zword")
        .join(format!("v{ZWORD_VERSION}"))
        .join(target.arch)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ZwordManifest {
    version: String,
    target: String,
    arch: String,
    archive: String,
    archive_sha256: String,
    zword_sha256: String,
    zword_mcp_sha256: String,
    zword: String,
    zword_mcp: String,
}

fn safe_manifest_file_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn read_zword_manifest_file(path: &Path) -> Option<ZwordManifest> {
    let bytes = std::fs::read(path).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let manifest = ZwordManifest {
        version: text("version")?,
        target: text("target")?,
        arch: text("arch")?,
        archive: text("archive")?,
        archive_sha256: text("archive_sha256")?,
        zword_sha256: text("zword_sha256")?,
        zword_mcp_sha256: text("zword_mcp_sha256")?,
        zword: text("zword")?,
        zword_mcp: text("zword_mcp")?,
    };
    (safe_manifest_file_name(&manifest.zword)
        && safe_manifest_file_name(&manifest.zword_mcp))
    .then_some(manifest)
}

fn validate_zword_manifest(
    manifest: &ZwordManifest,
    target: &ZwordTarget,
    os: TargetOs,
) -> Result<(), String> {
    if manifest.version != ZWORD_VERSION {
        return Err(format!(
            "zword version {} does not match {ZWORD_VERSION}",
            manifest.version
        ));
    }
    if manifest.target != target.triple {
        return Err(format!(
            "zword target {} does not match expected {}",
            manifest.target, target.triple
        ));
    }
    if manifest.arch != target.arch {
        return Err(format!(
            "zword manifest architecture {} does not match expected {}",
            manifest.arch, target.arch
        ));
    }
    if manifest.archive != target.archive
        || !manifest.archive_sha256.eq_ignore_ascii_case(target.archive_sha256)
    {
        return Err(format!(
            "zword manifest archive pin mismatch (archive {}, expected {})",
            manifest.archive, target.archive
        ));
    }
    if manifest.zword != zword_binary_name(os)
        || manifest.zword_mcp != zword_mcp_binary_name(os)
    {
        return Err(format!(
            "zword manifest binary names do not match this platform ({}, {})",
            zword_binary_name(os),
            zword_mcp_binary_name(os)
        ));
    }
    if !manifest.zword_sha256.eq_ignore_ascii_case(target.zword_sha256) {
        return Err(format!(
            "zword manifest zword SHA-256 does not match pinned {}",
            target.zword_sha256
        ));
    }
    if !manifest
        .zword_mcp_sha256
        .eq_ignore_ascii_case(target.zword_mcp_sha256)
    {
        return Err(format!(
            "zword manifest zword-mcp SHA-256 does not match pinned {}",
            target.zword_mcp_sha256
        ));
    }
    Ok(())
}

fn zword_binary_paths(dir: &Path, os: TargetOs) -> (PathBuf, PathBuf) {
    (
        dir.join(zword_binary_name(os)),
        dir.join(zword_mcp_binary_name(os)),
    )
}

/// The zword recipe is descriptive (the action performs the verified download/extraction in Rust)
/// and only exists for targets whose official archive and extracted binary pins are verified.
fn zword_recipe(host: &dyn Host, data_dir: &Path) -> Result<Recipe, String> {
    let target = zword_target_for(host.os(), host.arch().as_deref())?;
    let dir = if data_dir.as_os_str().is_empty() {
        PathBuf::from(format!("<data>/tools/zword/v{ZWORD_VERSION}/{}", target.arch))
    } else {
        zword_install_dir(data_dir, &target)
    };
    let url = format!("{ZWORD_RELEASE_BASE_URL}{}", target.archive);
    Ok(Recipe {
        program: "ada-zword-install".into(),
        args: vec![
            ZWORD_VERSION.to_owned(),
            target.triple.to_owned(),
            url.clone(),
        ],
        display: format!(
            "install zword {ZWORD_VERSION} ({}) from {url} into {}",
            target.triple,
            dir.display()
        ),
        privilege: Privilege::User,
    })
}

fn check_vc_runtime_prerequisite(host: &dyn Host) -> Prerequisite {
    let value = host.vc_runtime_v14();
    let found = value == Some(true);
    Prerequisite {
        id: "vcpp-runtime",
        name: "Microsoft Visual C++ v14 runtime",
        found,
        path: None,
        detail: (!found).then(|| match value {
            Some(false) => "Microsoft Visual C++ v14 runtime (vcruntime140.dll) not found; install Microsoft's redistributable for this architecture before running zword. ADA does not install or elevate it.".to_owned(),
            _ => "cannot verify Microsoft Visual C++ v14 runtime (vcruntime140.dll) on this host; do not claim zword is verified without running it".to_owned(),
        }),
    }
}

fn zword_prerequisites(os: TargetOs, host: &dyn Host) -> Vec<Prerequisite> {
    match os {
        TargetOs::Linux | TargetOs::MacOs => {
            let mut tar = check_prerequisite(host, "tar", "tar", "tar");
            if !tar.found {
                tar.detail = Some(
                    "tar is required to extract the official zword .tar.gz archive".to_owned(),
                );
            }
            vec![tar]
        }
        TargetOs::Windows => vec![
            check_powershell_prerequisite(host),
            check_vc_runtime_prerequisite(host),
        ],
        TargetOs::Other => Vec::new(),
    }
}

/// Parses `zword 0.2.6 (commit 9c99967111a8, x86_64-unknown-linux-gnu)` or the equivalent
/// `zword-mcp` line into `(version, target triple)`.
fn parse_zword_version_output(output: &str) -> (Option<String>, Option<String>) {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut version = None;
    let mut triple = None;
    for token in line.split_whitespace() {
        let trimmed = token.trim_matches(|ch| matches!(ch, '(' | ')' | ','));
        if version.is_none()
            && trimmed.contains('.')
            && trimmed.split('.').count() == 3
            && trimmed
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            version = Some(trimmed.to_owned());
        }
    }
    if let Some(open) = line.find('(') {
        let rest = &line[open + 1..];
        let inside = rest.split(')').next().unwrap_or(rest);
        if let Some((_, after)) = inside.rsplit_once(',') {
            let candidate = after.trim();
            if !candidate.is_empty() {
                triple = Some(candidate.to_owned());
            }
        }
    }
    (version, triple)
}

fn windows_vcpp_unverified_detail(host: &dyn Host, os: TargetOs) -> Option<String> {
    if os != TargetOs::Windows {
        return None;
    }
    match host.vc_runtime_v14() {
        Some(true) => None,
        Some(false) => Some(
            "Microsoft Visual C++ v14 runtime (vcruntime140.dll) not found; zword cannot be verified without it. Install Microsoft's redistributable for this architecture; ADA does not install or elevate it."
                .to_owned(),
        ),
        None => Some(
            "cannot verify Microsoft Visual C++ v14 runtime (vcruntime140.dll) on this host; zword stays unverified"
                .to_owned(),
        ),
    }
}

fn detect_zword(host: &dyn Host, data_dir: &Path) -> Detection {
    let os = host.os();
    let arch = host.arch();
    let target = zword_target_for(os, arch.as_deref());

    if let Ok(ref target) = target
        && !data_dir.as_os_str().is_empty()
    {
        let dir = zword_install_dir(data_dir, target);
        if let Some(manifest) = read_zword_manifest_file(&dir.join("manifest.json")) {
            let zword_path = dir.join(&manifest.zword);
            let mcp_path = dir.join(&manifest.zword_mcp);
            let path = Some(zword_path.display().to_string());
            let observed = Some(manifest.version.clone());
            if !zword_path.is_file() || !mcp_path.is_file() {
                let missing = if !zword_path.is_file() {
                    manifest.zword.clone()
                } else {
                    manifest.zword_mcp.clone()
                };
                return Detection {
                    installed: false,
                    verified: false,
                    version: observed,
                    path,
                    detail: Some(format!(
                        "zword installation at {} is incomplete: {missing} is missing",
                        dir.display()
                    )),
                };
            }
            if let Err(detail) = validate_zword_manifest(&manifest, target, os) {
                return Detection {
                    installed: false,
                    verified: false,
                    version: observed,
                    path,
                    detail: Some(detail),
                };
            }
            if let Some(detail) = windows_vcpp_unverified_detail(host, os) {
                return Detection {
                    installed: false,
                    verified: false,
                    version: observed,
                    path,
                    detail: Some(detail),
                };
            }
            return Detection {
                installed: true,
                verified: true,
                version: Some(ZWORD_VERSION.to_owned()),
                path,
                detail: Some(format!(
                    "verified zword {ZWORD_VERSION} target {}",
                    target.triple
                )),
            };
        }
    }

    let zword_path = host
        .which("zword")
        .or_else(|| (os == TargetOs::Windows).then(|| host.which("zword.exe")).flatten())
        .map(PathBuf::from);
    let mcp_path = host
        .which("zword-mcp")
        .or_else(|| {
            (os == TargetOs::Windows)
                .then(|| host.which("zword-mcp.exe"))
                .flatten()
        })
        .map(PathBuf::from);
    if zword_path.is_none() && mcp_path.is_none() {
        let detail = match &target {
            Ok(target) => format!(
                "zword {ZWORD_VERSION} is not installed in {} or on PATH",
                zword_install_dir(data_dir, target).display()
            ),
            Err(error) => error.clone(),
        };
        return Detection {
            detail: Some(detail),
            ..Default::default()
        };
    }
    let path = zword_path
        .as_ref()
        .map(|path| path.display().to_string())
        .or_else(|| mcp_path.as_ref().map(|path| path.display().to_string()));
    let Some(zword_binary) = zword_path.as_ref() else {
        return Detection {
            installed: false,
            verified: false,
            version: None,
            path,
            detail: Some("zword executable not found (zword)".into()),
        };
    };
    let (raw_output, observed_version, observed_triple) =
        match host.zword_version(&zword_binary.display().to_string()) {
        Ok((true, output)) => {
            let (version, triple) = parse_zword_version_output(&output);
            (output, version, triple)
        }
        Ok((false, output)) => {
            return Detection {
                installed: false,
                verified: false,
                version: None,
                path,
                detail: Some(nonempty_or(&output, "zword --version exited with an error")),
            };
        }
        Err(error) => {
            return Detection {
                installed: false,
                verified: false,
                version: None,
                path,
                detail: Some(cap(&error, DETAIL_CAP)),
            };
        }
    };
    let Some(observed_version) = observed_version else {
        return Detection {
            installed: false,
            verified: false,
            version: None,
            path,
            detail: Some(format!(
                "zword --version printed no recognizable version: {}",
                nonempty_or(&raw_output, "no output")
            )),
        };
    };
    let Some(mcp_binary) = mcp_path.as_ref() else {
        return Detection {
            installed: false,
            verified: false,
            version: Some(observed_version),
            path,
            detail: Some("zword-mcp executable not found (zword-mcp)".into()),
        };
    };
    let target = match target {
        Ok(target) => target,
        Err(error) => {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some(error),
            };
        }
    };
    if observed_version != ZWORD_VERSION {
        return Detection {
            installed: false,
            verified: false,
            version: Some(observed_version.clone()),
            path,
            detail: Some(format!(
                "zword version {observed_version} does not match {ZWORD_VERSION}"
            )),
        };
    }
    match observed_triple.as_deref() {
        Some(triple) if triple == target.triple => {}
        Some(triple) => {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some(format!(
                    "zword target {triple} does not match expected {}",
                    target.triple
                )),
            };
        }
        None => {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some("zword --version did not declare a target triple".into()),
            };
        }
    }
    match host.zword_version(&mcp_binary.display().to_string()) {
        Ok((true, output)) => {
            let (version, mcp_triple) = parse_zword_version_output(&output);
            if version.as_deref() != Some(ZWORD_VERSION) {
                return Detection {
                    installed: false,
                    verified: false,
                    version: Some(observed_version),
                    path,
                    detail: Some(format!(
                        "zword-mcp version {} does not match {ZWORD_VERSION}",
                        version.unwrap_or_else(|| "unknown".to_owned())
                    )),
                };
            }
            match mcp_triple.as_deref() {
                Some(triple) if triple == target.triple => {}
                Some(triple) => {
                    return Detection {
                        installed: false,
                        verified: false,
                        version: Some(observed_version),
                        path,
                        detail: Some(format!(
                            "zword-mcp target {triple} does not match expected {}",
                            target.triple
                        )),
                    };
                }
                None => {
                    return Detection {
                        installed: false,
                        verified: false,
                        version: Some(observed_version),
                        path,
                        detail: Some("zword-mcp --version did not declare a target triple".into()),
                    };
                }
            }
        }
        Ok((false, output)) => {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some(nonempty_or(
                    &output,
                    "zword-mcp --version exited with an error",
                )),
            };
        }
        Err(error) => {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some(cap(&error, DETAIL_CAP)),
            };
        }
    }
    for (binary, expected, label) in [
        (zword_binary, target.zword_sha256, zword_binary_name(os)),
        (mcp_binary, target.zword_mcp_sha256, zword_mcp_binary_name(os)),
    ] {
        let actual = match host.sha256_file(binary) {
            Ok(actual) => actual,
            Err(error) => {
                return Detection {
                    installed: false,
                    verified: false,
                    version: Some(observed_version),
                    path,
                    detail: Some(format!(
                        "cannot compute SHA-256 of {label}: {}",
                        cap(&error, DETAIL_CAP)
                    )),
                };
            }
        };
        if !actual.eq_ignore_ascii_case(expected) {
            return Detection {
                installed: false,
                verified: false,
                version: Some(observed_version),
                path,
                detail: Some(format!(
                    "{label} SHA-256 mismatch: expected pinned {expected}, got {actual}"
                )),
            };
        }
    }
    if let Some(detail) = windows_vcpp_unverified_detail(host, os) {
        return Detection {
            installed: false,
            verified: false,
            version: Some(observed_version),
            path,
            detail: Some(detail),
        };
    }
    Detection {
        installed: true,
        verified: true,
        version: Some(ZWORD_VERSION.to_owned()),
        path,
        detail: Some(format!(
            "verified zword {ZWORD_VERSION} target {}",
            target.triple
        )),
    }
}

/// Verified zword tools exposed to [`crate::runtime_env::EnvHost`] from the installed private
/// manifest without running any binary.
pub(crate) fn runtime_verified_zword_tools() -> Vec<(String, PathBuf, String)> {
    let Ok(data_dir) = ada_store::data_dir_from_env() else {
        return Vec::new();
    };
    let os = TargetOs::current();
    if os == TargetOs::Windows
        && <SystemHost as Host>::vc_runtime_v14(&SystemHost) != Some(true)
    {
        return Vec::new();
    }
    let arch = crate::runtime_env::detect_os_info().arch;
    let Ok(target) = zword_target_for(os, arch.as_deref()) else {
        return Vec::new();
    };
    let dir = zword_install_dir(&data_dir, &target);
    let Some(manifest) = read_zword_manifest_file(&dir.join("manifest.json")) else {
        return Vec::new();
    };
    if validate_zword_manifest(&manifest, &target, os).is_err() {
        return Vec::new();
    }
    let (zword_path, mcp_path) = zword_binary_paths(&dir, os);
    if !zword_path.is_file() || !mcp_path.is_file() {
        return Vec::new();
    }
    vec![
        (
            "zword".to_owned(),
            zword_path,
            ZWORD_VERSION.to_owned(),
        ),
        (
            "zword-mcp".to_owned(),
            mcp_path,
            ZWORD_VERSION.to_owned(),
        ),
    ]
}

/// Integration-facing availability snapshot derived from [`detect_zword`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZwordAvailability {
    pub state: &'static str,
    pub installed: bool,
    pub verified: bool,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub zword_mcp_path: Option<PathBuf>,
    pub detail: String,
}

pub fn zword_availability() -> ZwordAvailability {
    let data_dir = ada_store::data_dir_from_env().unwrap_or_default();
    let host = SystemHost;
    let os = host.os();
    let target = zword_target_for(os, host.arch().as_deref());
    let detection = detect_zword(&host, &data_dir);
    let mcp_path = match &target {
        Ok(target) if !data_dir.as_os_str().is_empty() => {
            let dir = zword_install_dir(&data_dir, target);
            let manifest_mcp = read_zword_manifest_file(&dir.join("manifest.json"))
                .and_then(|manifest| {
                    validate_zword_manifest(&manifest, target, os)
                        .ok()
                        .map(|()| dir.join(manifest.zword_mcp))
                })
                .filter(|path| path.is_file());
            manifest_mcp.or_else(|| {
                host.which("zword-mcp")
                    .or_else(|| {
                        (os == TargetOs::Windows)
                            .then(|| host.which("zword-mcp.exe"))
                            .flatten()
                    })
                    .map(PathBuf::from)
            })
        }
        _ => host
            .which("zword-mcp")
            .or_else(|| {
                (os == TargetOs::Windows)
                    .then(|| host.which("zword-mcp.exe"))
                    .flatten()
            })
            .map(PathBuf::from),
    };
    let state = if detection.verified && detection.installed {
        "ok"
    } else if detection
        .version
        .as_deref()
        .is_some_and(|version| version != ZWORD_VERSION)
    {
        "version-mismatch"
    } else if target.is_err() {
        "unsupported"
    } else {
        "missing"
    };
    ZwordAvailability {
        state,
        installed: detection.installed,
        verified: detection.verified,
        version: detection.version,
        path: detection.path.map(PathBuf::from),
        zword_mcp_path: mcp_path,
        detail: detection
            .detail
            .unwrap_or_else(|| format!("zword {ZWORD_VERSION} is not available")),
    }
}

fn zword_archive_entry_name_safe(name: &Path) -> Result<(), String> {
    let bytes = crate::platform::fs::os_str_bytes(name.as_os_str());
    let unsafe_path = bytes.is_empty()
        || bytes[0] == b'/'
        || bytes[0] == b'\\'
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || bytes
            .split(|byte| *byte == b'/' || *byte == b'\\')
            .any(|component| component == b"..")
        || bytes.contains(&0);
    if unsafe_path {
        Err(format!("unsafe zword archive path: {}", name.display()))
    } else {
        Ok(())
    }
}

fn validate_zword_tar_gz_entries(archive: &Path) -> Result<(), String> {
    let file = File::open(archive)
        .map_err(|error| format!("cannot open {}: {error}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::MultiGzDecoder::new(file));
    let entries = tar
        .entries()
        .map_err(|error| format!("cannot scan {} entries: {error}", archive.display()))?;
    let mut count = 0usize;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read archive entry: {error}"))?;
        count += 1;
        if count > 10_000 {
            return Err(format!(
                "zword archive {} has too many entries",
                archive.display()
            ));
        }
        let path = entry
            .path()
            .map_err(|error| format!("invalid archive entry path: {error}"))?
            .into_owned();
        zword_archive_entry_name_safe(&path)?;
        let kind = entry.header().entry_type();
        if kind.is_symlink() {
            return Err(format!(
                "zword archive entry {} is a symlink; refused",
                path.display()
            ));
        }
        if kind.is_hard_link() {
            return Err(format!(
                "zword archive entry {} is a hard link; refused",
                path.display()
            ));
        }
        if !(kind.is_file() || kind.is_dir()) {
            return Err(format!(
                "zword archive entry {} is not a regular file or directory; refused",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Minimal central-directory check for official ZIP archives: rejects `../`, absolute/drive
/// paths, symlinks and special files before extraction, without adding a crate.
fn validate_zword_zip_entries(archive: &Path) -> Result<(), String> {
    let mut file = File::open(archive)
        .map_err(|error| format!("cannot open {}: {error}", archive.display()))?;
    let len = file
        .metadata()
        .map_err(|error| format!("cannot stat {}: {error}", archive.display()))?
        .len();
    if len < 22 {
        return Err(format!(
            "zword ZIP archive {} is truncated",
            archive.display()
        ));
    }
    let tail_len = len.min(65557);
    file.seek(SeekFrom::Start(len - tail_len))
        .map_err(|error| format!("cannot seek {}: {error}", archive.display()))?;
    let mut tail = vec![0u8; tail_len as usize];
    file.read_exact(&mut tail)
        .map_err(|error| format!("cannot read {}: {error}", archive.display()))?;
    let eocd = (0..=tail.len().saturating_sub(4))
        .rev()
        .find(|&index| tail.get(index..index + 4) == Some(&[0x50, 0x4b, 0x05, 0x06][..]))
        .ok_or_else(|| {
            format!(
                "zword ZIP archive {} has no end of central directory",
                archive.display()
            )
        })?;
    if tail.len() < eocd + 22 {
        return Err(format!(
            "zword ZIP archive {} has a truncated central directory",
            archive.display()
        ));
    }
    let u16_at = |offset: usize| {
        u16::from_le_bytes([tail[offset], tail[offset + 1]])
    };
    let u32_at = |offset: usize| {
        u32::from_le_bytes([
            tail[offset],
            tail[offset + 1],
            tail[offset + 2],
            tail[offset + 3],
        ])
    };
    let entries = u16_at(eocd + 10) as usize;
    let cd_size = u32_at(eocd + 12) as u64;
    let cd_offset = u32_at(eocd + 16) as u64;
    if entries == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
        return Err(format!(
            "zword ZIP archive {} uses ZIP64, refused by the bounded verifier",
            archive.display()
        ));
    }
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > len) {
        return Err(format!(
            "zword ZIP archive {} central directory is out of bounds",
            archive.display()
        ));
    }
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|error| format!("cannot seek {}: {error}", archive.display()))?;
    let mut consumed = 0u64;
    for index in 0..entries {
        let mut fixed = [0u8; 46];
        file.read_exact(&mut fixed).map_err(|error| {
            format!("cannot read central directory entry {index} of {}: {error}", archive.display())
        })?;
        if fixed[0..4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(format!(
                "zword ZIP archive {} has a bad central directory entry {index}",
                archive.display()
            ));
        }
        let version_made = u16::from_le_bytes([fixed[4], fixed[5]]);
        let name_len = u16::from_le_bytes([fixed[28], fixed[29]]) as usize;
        let extra_len = u16::from_le_bytes([fixed[30], fixed[31]]) as usize;
        let comment_len = u16::from_le_bytes([fixed[32], fixed[33]]) as usize;
        let external_attr =
            u32::from_le_bytes([fixed[38], fixed[39], fixed[40], fixed[41]]);
        consumed = consumed
            .checked_add(46 + name_len as u64 + extra_len as u64 + comment_len as u64)
            .ok_or_else(|| {
                format!(
                    "zword ZIP archive {} central directory overflows",
                    archive.display()
                )
            })?;
        if consumed > cd_size {
            return Err(format!(
                "zword ZIP archive {} central directory exceeds its declared size",
                archive.display()
            ));
        }
        let mut name_bytes = vec![0u8; name_len];
        file.read_exact(&mut name_bytes).map_err(|error| {
            format!("cannot read central directory name {index} of {}: {error}", archive.display())
        })?;
        let name = String::from_utf8_lossy(&name_bytes).into_owned();
        let path = PathBuf::from(&name);
        zword_archive_entry_name_safe(&path)?;
        if (version_made >> 8) == 3 {
            let kind = (external_attr >> 16) & 0o170000;
            if kind == 0o120000 {
                return Err(format!(
                    "zword archive entry {name} is a symlink; refused"
                ));
            }
            if kind != 0 && kind != 0o100000 && kind != 0o040000 {
                return Err(format!(
                    "zword archive entry {name} is not a regular file or directory; refused"
                ));
            }
        }
        let skip = extra_len + comment_len;
        if skip > 0 {
            file.seek(SeekFrom::Current(skip as i64)).map_err(|error| {
                format!("cannot skip ZIP central directory fields of {}: {error}", archive.display())
            })?;
        }
    }
    Ok(())
}

fn validate_zword_extracted_tree(root: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(root)
        .map_err(|error| format!("cannot stat extracted folder {}: {error}", root.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "extracted zword folder {} is not a real directory",
            root.display()
        ));
    }
    fn walk(dir: &Path, root: &Path) -> Result<(), String> {
        let entries = std::fs::read_dir(dir)
            .map_err(|error| format!("cannot read extracted folder {}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                format!("cannot read extracted entry in {}: {error}", dir.display())
            })?;
            let path = entry.path();
            if !path.starts_with(root) {
                return Err(format!(
                    "extracted zword path escapes the extraction folder: {}",
                    path.display()
                ));
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|error| {
                format!("cannot stat extracted path {}: {error}", path.display())
            })?;
            let kind = meta.file_type();
            if kind.is_symlink() {
                return Err(format!(
                    "extracted zword path is a symlink; refused: {}",
                    path.display()
                ));
            }
            if kind.is_dir() {
                walk(&path, root)?;
            } else if !kind.is_file() {
                return Err(format!(
                    "extracted zword path is not a regular file or directory: {}",
                    path.display()
                ));
            }
        }
        Ok(())
    }
    walk(root, root)
}

fn ensure_zword_regular_file_beneath(root: &Path, path: &Path) -> Result<(), String> {
    if !path.starts_with(root) {
        return Err(format!(
            "extracted zword path is outside the extraction folder: {}",
            path.display()
        ));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|error| {
        format!("cannot stat extracted file {}: {error}", path.display())
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!(
            "extracted zword path is not a regular file (symlink or special file refused): {}",
            path.display()
        ));
    }
    Ok(())
}

fn find_extracted_zword_root(
    dir: &Path,
    os: TargetOs,
    depth: usize,
) -> Option<PathBuf> {
    let (zword, mcp) = zword_binary_paths(dir, os);
    if zword.is_file() && mcp.is_file() {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        if let Some(found) = find_extracted_zword_root(&child, os, depth - 1) {
            return Some(found);
        }
    }
    None
}

fn set_zword_executable_private(path: &Path) -> Result<(), String> {
    crate::platform::fs::set_file_mode(path, 0o700)
        .map_err(|error| format!("cannot set private permissions on {}: {error}", path.display()))
}

fn zword_manifest_bytes(manifest: &ZwordManifest) -> Vec<u8> {
    json!({
        "version": manifest.version,
        "target": manifest.target,
        "arch": manifest.arch,
        "archive": manifest.archive,
        "archive_sha256": manifest.archive_sha256,
        "zword_sha256": manifest.zword_sha256,
        "zword_mcp_sha256": manifest.zword_mcp_sha256,
        "zword": manifest.zword,
        "zword_mcp": manifest.zword_mcp,
    })
    .to_string()
    .into_bytes()
}

/// Performs the on-demand verified install (or validated reuse) of zword 0.2.6 in the private
/// user data folder. Never runs the downloaded binary, never elevates, and always cleans its
/// temporary archive/staging folder on success and error.
fn install_zword(
    host: &dyn Host,
    data_dir: &Path,
    progress: Progress<'_>,
) -> Result<Detection, String> {
    if data_dir.as_os_str().is_empty() {
        return Err("cannot determine ADA data directory for the zword installation".into());
    }
    let os = host.os();
    let target = zword_target_for(os, host.arch().as_deref())?;
    let dir = zword_install_dir(data_dir, &target);
    let (final_zword, final_mcp) = zword_binary_paths(&dir, os);
    let manifest_path = dir.join("manifest.json");

    if let Some(manifest) = read_zword_manifest_file(&manifest_path) {
        validate_zword_manifest(&manifest, &target, os)?;
        if !final_zword.is_file() || !final_mcp.is_file() {
            return Err(format!(
                "existing zword installation at {} is incomplete; remove it to reinstall",
                dir.display()
            ));
        }
        let zword_hash = host
            .sha256_file(&final_zword)
            .map_err(|error| format!("cannot compute SHA-256 of {}: {error}", final_zword.display()))?;
        if !zword_hash.eq_ignore_ascii_case(target.zword_sha256) {
            return Err(format!(
                "existing zword installation at {} failed SHA-256 verification for {}: expected {}, got {zword_hash}; remove it to reinstall",
                dir.display(),
                zword_binary_name(os),
                target.zword_sha256
            ));
        }
        let mcp_hash = host
            .sha256_file(&final_mcp)
            .map_err(|error| format!("cannot compute SHA-256 of {}: {error}", final_mcp.display()))?;
        if !mcp_hash.eq_ignore_ascii_case(target.zword_mcp_sha256) {
            return Err(format!(
                "existing zword installation at {} failed SHA-256 verification for {}: expected {}, got {mcp_hash}; remove it to reinstall",
                dir.display(),
                zword_mcp_binary_name(os),
                target.zword_mcp_sha256
            ));
        }
        progress(
            "verifying",
            &format!(
                "reusing verified zword {ZWORD_VERSION} ({}) at {}",
                target.triple,
                dir.display()
            ),
        );
        host.register_search_dirs(&[dir.clone()]);
        return Ok(Detection {
            installed: true,
            verified: true,
            version: Some(ZWORD_VERSION.to_owned()),
            path: Some(final_zword.display().to_string()),
            detail: Some(format!(
                "verified zword {ZWORD_VERSION} target {}",
                target.triple
            )),
        });
    }

    // A folder without a manifest is a partial leftover from an interrupted run: clean it before
    // staging a fresh install.
    if dir.exists() {
        std::fs::remove_dir_all(&dir)
            .map_err(|error| format!("cannot clean partial folder {}: {error}", dir.display()))?;
    }
    let version_root = dir.parent().ok_or_else(|| {
        format!("cannot resolve zword version folder for {}", dir.display())
    })?;
    crate::platform::fs::create_dir_all_private(version_root).map_err(|error| {
        format!(
            "cannot create private folder {}: {error}",
            version_root.display()
        )
    })?;
    let temp_dir = version_root.join(format!(".{}.installing", target.arch));
    let _ = std::fs::remove_dir_all(&temp_dir);
    crate::platform::fs::create_dir_private(&temp_dir).map_err(|error| {
        format!(
            "cannot create private staging folder {}: {error}",
            temp_dir.display()
        )
    })?;

    let outcome = (|| -> Result<Detection, String> {
        let archive_path = temp_dir.join(target.archive);
        let extract_dir = temp_dir.join("extracted");
        crate::platform::fs::create_dir_private(&extract_dir).map_err(|error| {
            format!(
                "cannot create private extraction folder {}: {error}",
                extract_dir.display()
            )
        })?;
        let url = format!("{ZWORD_RELEASE_BASE_URL}{}", target.archive);
        progress(
            "installing",
            &format!("downloading zword {ZWORD_VERSION} ({}) from {url}", target.triple),
        );
        host.download(&url, &archive_path, ZWORD_DOWNLOAD_TIMEOUT)
            .map_err(|error| {
                format!("cannot download zword {ZWORD_VERSION} archive {url}: {error}")
            })?;

        progress(
            "verifying-sha256",
            &format!(
                "fetching official SHA256SUMS and verifying SHA-256 of {}",
                target.archive
            ),
        );
        let sums = host
            .http_text(ZWORD_SHA256SUMS_URL, ZWORD_SHASUMS_TIMEOUT)
            .map_err(|error| format!("cannot read official zword SHA256SUMS: {error}"))?;
        let sums_hash = host
            .sha256_text(&sums)
            .map_err(|error| format!("cannot compute SHA-256 of SHA256SUMS: {error}"))?;
        if !sums_hash.eq_ignore_ascii_case(ZWORD_SHA256SUMS_SHA256) {
            return Err(format!(
                "official zword SHA256SUMS SHA-256 mismatch: expected pinned {ZWORD_SHA256SUMS_SHA256}, got {sums_hash}; aborting before extraction"
            ));
        }
        let official = parse_shasums256(&sums, target.archive).ok_or_else(|| {
            format!(
                "official zword SHA256SUMS does not list {}",
                target.archive
            )
        })?;
        if !official.eq_ignore_ascii_case(target.archive_sha256) {
            return Err(format!(
                "official SHA-256 for {} is {official}, expected pinned {}; aborting before extraction",
                target.archive, target.archive_sha256
            ));
        }
        let actual = host
            .sha256_file(&archive_path)
            .map_err(|error| format!("cannot compute SHA-256 of archive: {error}"))?;
        if !actual.eq_ignore_ascii_case(&target.archive_sha256) {
            return Err(format!(
                "SHA-256 mismatch for {}: expected pinned {}, got {actual}; aborting before extraction or execution",
                target.archive, target.archive_sha256
            ));
        }

        progress(
            "installing",
            &format!(
                "extracting zword {ZWORD_VERSION} ({}) into a private staging folder",
                target.triple
            ),
        );
        match target.format {
            ZwordArchive::TarGz => {
                validate_zword_tar_gz_entries(&archive_path)?;
                let tar = host.which("tar").ok_or_else(|| {
                    "missing prerequisite: tar is required to extract the official zword .tar.gz archive".to_owned()
                })?;
                let args = vec![
                    "--no-same-owner".to_owned(),
                    "--no-same-permissions".to_owned(),
                    "-xzf".to_owned(),
                    archive_path.display().to_string(),
                    "-C".to_owned(),
                    extract_dir.display().to_string(),
                ];
                match host.run(&tar, &args, INSTALL_TIMEOUT) {
                    Ok((true, _)) => {}
                    Ok((false, output)) => {
                        return Err(format!(
                            "tar failed to extract {}: {}",
                            target.archive,
                            nonempty_or(&output, "tar exited with an error")
                        ));
                    }
                    Err(error) => {
                        return Err(format!(
                            "cannot run tar to extract {}: {error}",
                            target.archive
                        ));
                    }
                }
            }
            ZwordArchive::Zip => {
                validate_zword_zip_entries(&archive_path)?;
                host.extract_zip(&archive_path, &extract_dir).map_err(|error| {
                    format!("cannot extract {}: {error}", target.archive)
                })?;
            }
        }
        validate_zword_extracted_tree(&extract_dir)?;
        let root = find_extracted_zword_root(&extract_dir, os, 3).ok_or_else(|| {
            format!(
                "{} extraction is incomplete: {} and {} were not found",
                target.archive,
                zword_binary_name(os),
                zword_mcp_binary_name(os)
            )
        })?;
        progress(
            "verifying-sha256",
            &format!(
                "verifying SHA-256 of extracted {} and {}",
                zword_binary_name(os),
                zword_mcp_binary_name(os)
            ),
        );
        let (zword_path, mcp_path) = zword_binary_paths(&root, os);
        ensure_zword_regular_file_beneath(&extract_dir, &zword_path)?;
        ensure_zword_regular_file_beneath(&extract_dir, &mcp_path)?;
        let zword_hash = host
            .sha256_file(&zword_path)
            .map_err(|error| format!("cannot compute SHA-256 of extracted {}: {error}", zword_binary_name(os)))?;
        if !zword_hash.eq_ignore_ascii_case(target.zword_sha256) {
            return Err(format!(
                "SHA-256 mismatch for extracted {}: expected pinned {}, got {zword_hash}",
                zword_binary_name(os),
                target.zword_sha256
            ));
        }
        let mcp_hash = host
            .sha256_file(&mcp_path)
            .map_err(|error| format!("cannot compute SHA-256 of extracted {}: {error}", zword_mcp_binary_name(os)))?;
        if !mcp_hash.eq_ignore_ascii_case(target.zword_mcp_sha256) {
            return Err(format!(
                "SHA-256 mismatch for extracted {}: expected pinned {}, got {mcp_hash}",
                zword_mcp_binary_name(os),
                target.zword_mcp_sha256
            ));
        }
        crate::platform::fs::set_private_dir_mode(&root).map_err(|error| {
            format!("cannot set private permissions on {}: {error}", root.display())
        })?;
        set_zword_executable_private(&zword_path)?;
        set_zword_executable_private(&mcp_path)?;

        let manifest = ZwordManifest {
            version: ZWORD_VERSION.to_owned(),
            target: target.triple.to_owned(),
            arch: target.arch.to_owned(),
            archive: target.archive.to_owned(),
            archive_sha256: target.archive_sha256.to_owned(),
            zword_sha256: target.zword_sha256.to_owned(),
            zword_mcp_sha256: target.zword_mcp_sha256.to_owned(),
            zword: zword_binary_name(os).to_owned(),
            zword_mcp: zword_mcp_binary_name(os).to_owned(),
        };
        crate::platform::fs::write_atomic_private(
            &root.join("manifest.json"),
            &zword_manifest_bytes(&manifest),
        )
        .map_err(|error| {
            format!("cannot write zword manifest in {}: {error}", root.display())
        })?;
        ensure_zword_regular_file_beneath(&extract_dir, &root.join("manifest.json"))?;
        ensure_zword_regular_file_beneath(&extract_dir, &zword_path)?;
        ensure_zword_regular_file_beneath(&extract_dir, &mcp_path)?;
        progress(
            "installing",
            &format!(
                "installing zword {ZWORD_VERSION} ({}) into {}",
                target.triple,
                dir.display()
            ),
        );
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|error| {
                format!("cannot replace existing folder {}: {error}", dir.display())
            })?;
        }
        std::fs::rename(&root, &dir).map_err(|error| {
            format!(
                "cannot move zword installation into {}: {error}",
                dir.display()
            )
        })?;
        crate::platform::fs::set_private_dir_mode(&dir).map_err(|error| {
            format!("cannot set private permissions on {}: {error}", dir.display())
        })?;
        let installed_zword = dir.join(zword_binary_name(os));
        host.register_search_dirs(&[dir.clone()]);
        progress(
            "verifying",
            &format!(
                "verified zword {ZWORD_VERSION} ({}) from {}",
                target.triple,
                dir.display()
            ),
        );
        Ok(Detection {
            installed: true,
            verified: true,
            version: Some(ZWORD_VERSION.to_owned()),
            path: Some(installed_zword.display().to_string()),
            detail: Some(format!(
                "verified zword {ZWORD_VERSION} target {}",
                target.triple
            )),
        })
    })();

    let _ = std::fs::remove_dir_all(&temp_dir);
    if outcome.is_err() && dir.exists() && !dir.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    outcome
}

fn install_zword_json(
    host: &dyn Host,
    data_dir: &Path,
    progress: Progress<'_>,
) -> Value {
    let target = zword_target_for(host.os(), host.arch().as_deref());
    let recipe = zword_recipe(host, data_dir);
    let prerequisites = zword_prerequisites(host.os(), host);
    let missing = missing_prerequisites(&prerequisites);
    if !missing.is_empty() {
        let display = recipe
            .as_ref()
            .map(|recipe| recipe.display.clone())
            .unwrap_or_else(|_| format!("install zword {ZWORD_VERSION}"));
        let mut map = Map::new();
        map.insert("id".into(), json!(ToolId::Zword.as_str()));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(false));
        map.insert("command".into(), json!(cap(&display, DETAIL_CAP)));
        map.insert(
            "error".into(),
            json!(cap(&prerequisite_error(&missing), DETAIL_CAP)),
        );
        map.insert(
            "detail".into(),
            json!(cap(
                &prerequisite_detail(&missing, Some(&display)),
                DETAIL_CAP
            )),
        );
        map.insert(
            "prerequisites".into(),
            Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
        );
        return Value::Object(map);
    }
    match install_zword(host, data_dir, progress) {
        Ok(detection) => {
            let mut map = detected_reply("id", ToolId::Zword.as_str(), true, &detection, false);
            if let Some(detail) = detection.detail.as_deref() {
                map.insert("detail".into(), json!(detail));
            }
            Value::Object(map)
        }
        Err(error) => {
            let detection = detect_tool(ToolId::Zword, host, &json!({}), data_dir);
            let mut map = detected_reply("id", ToolId::Zword.as_str(), false, &detection, false);
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            if map.get("detail").is_none_or(Value::is_null) {
                map.insert("detail".into(), json!(cap(&error, DETAIL_CAP)));
            }
            if target.is_err() && let Ok(recipe) = recipe {
                map.insert("command".into(), json!(cap(&recipe.display, DETAIL_CAP)));
            }
            Value::Object(map)
        }
    }
}

fn unity_recipe(os: TargetOs, data_dir: &Path) -> Result<Recipe, String> {
    match os {
        TargetOs::MacOs => Ok(recipe(
            "brew",
            &["install", "--cask", "unity-hub"],
            "brew install --cask unity-hub",
            Privilege::User,
        )),
        TargetOs::Windows => {
            let args = [
                "install",
                "--id",
                "Unity.UnityHub",
                "-e",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ];
            Ok(Recipe {
                program: "winget".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("winget", &args),
                privilege: tool_privilege(ToolId::Unity, os),
            })
        }
        TargetOs::Linux => {
            let tools_dir = data_dir.join("tools");
            let target = tools_dir.join("UnityHub.AppImage");
            let script = format!(
                "mkdir -p {} && curl -fsSL {} -o {} && chmod +x {}",
                sh_quote(&tools_dir.display().to_string()),
                sh_quote("https://public-cdn.cloud.unity3d.com/hub/prod/UnityHub.AppImage"),
                sh_quote(&target.display().to_string()),
                sh_quote(&target.display().to_string())
            );
            let args = ["-c", script.as_str()];
            Ok(Recipe {
                program: "sh".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("sh", &args),
                privilege: Privilege::User,
            })
        }
        TargetOs::Other => Err("No Unity Hub install recipe for this platform".into()),
    }
}

fn unreal_recipe(os: TargetOs) -> Result<Recipe, String> {
    match os {
        TargetOs::MacOs => Ok(recipe(
            "brew",
            &["install", "--cask", "epic-games"],
            "brew install --cask epic-games",
            Privilege::User,
        )),
        TargetOs::Windows => {
            let args = [
                "install",
                "--id",
                "EpicGames.EpicGamesLauncher",
                "-e",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ];
            Ok(Recipe {
                program: "winget".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                display: command_display("winget", &args),
                privilege: tool_privilege(ToolId::Unreal, os),
            })
        }
        TargetOs::Linux => Err(
            "Epic Games Launcher has no official Linux installer. Download Unreal Engine source from https://www.unrealengine.com/en-US/linux with an Epic Games account and build it (about 60 GB, requires Epic login)."
                .into(),
        ),
        TargetOs::Other => Err("No Unreal Engine install recipe for this platform".into()),
    }
}

/// The install recipe for one manifest id on `os`. `Err` is the literal reason it cannot be
/// installed automatically on that platform.
fn tool_recipe(id: ToolId, os: TargetOs, host: &dyn Host, data_dir: &Path) -> Result<Recipe, String> {
    match id {
        ToolId::Godot => godot_recipe(os, host, data_dir),
        ToolId::Rust => rust_recipe(os, host),
        ToolId::Unity => unity_recipe(os, data_dir),
        ToolId::Unreal => unreal_recipe(os),
        ToolId::Rea => rea_recipe(host, data_dir),
        ToolId::Zword => zword_recipe(host, data_dir),
        ToolId::R2 => match os {
            TargetOs::MacOs => Ok(recipe(
                "brew",
                &["install", "radare2"],
                "brew install radare2",
                Privilege::User,
            )),
            TargetOs::Linux => {
                if host.which("apt-get").is_some() {
                    Ok(recipe(
                        "apt-get",
                        &["install", "-y", "radare2"],
                        "apt-get install -y radare2",
                        Privilege::Admin,
                    ))
                } else if host.which("dnf").is_some() {
                    Ok(recipe(
                        "dnf",
                        &["install", "-y", "radare2"],
                        "dnf install -y radare2",
                        Privilege::Admin,
                    ))
                } else if host.which("pacman").is_some() {
                    Ok(recipe(
                        "pacman",
                        &["-S", "--noconfirm", "radare2"],
                        "pacman -S --noconfirm radare2",
                        Privilege::Admin,
                    ))
                } else {
                    Err(
                        "No supported Linux package manager found (apt-get, dnf, pacman); build radare2 from source with sys/install.sh: https://github.com/radareorg/radare2"
                            .into(),
                    )
                }
            }
            TargetOs::Windows => Err(
                "Installing radare2 on Windows is not automated: use the official prebuilt binaries from https://github.com/radareorg/radare2/releases or build from source with make.bat"
                    .into(),
            ),
            TargetOs::Other => Err("No radare2 install recipe for this platform".into()),
        },
        ToolId::R2ai => match os {
            TargetOs::MacOs | TargetOs::Linux => Ok(recipe(
                "r2pm",
                &["-ci", "r2ai"],
                "r2pm -ci r2ai",
                Privilege::User,
            )),
            TargetOs::Windows => Err(
                "r2ai is installed with r2pm, which the official Windows radare2 build does not provide"
                    .into(),
            ),
            TargetOs::Other => Err("No r2ai install recipe for this platform".into()),
        },
        ToolId::Decai => match os {
            TargetOs::MacOs | TargetOs::Linux => Ok(recipe(
                "r2pm",
                &["-ci", "decai"],
                "r2pm -ci decai",
                Privilege::User,
            )),
            TargetOs::Windows => Err(
                "decai is installed with r2pm, which the official Windows radare2 build does not provide"
                    .into(),
            ),
            TargetOs::Other => Err("No decai install recipe for this platform".into()),
        },
    }
}

// ---------------------------------------------------------------------------------------------
// Detection / verification of tooling
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Detection {
    installed: bool,
    verified: bool,
    version: Option<String>,
    path: Option<String>,
    detail: Option<String>,
}

fn r2_request(settings: &Value) -> String {
    settings["localR2Path"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("r2")
        .to_owned()
}

fn resolve_requested(requested: &str, host: &dyn Host) -> String {
    if Path::new(requested).is_absolute() {
        requested.to_owned()
    } else {
        host.which(requested)
            .unwrap_or_else(|| requested.to_owned())
    }
}

fn find_r2pm(resolved_r2: &str, host: &dyn Host) -> Option<String> {
    if let Some(path) = host.which("r2pm") {
        return Some(path);
    }
    let sibling = Path::new(resolved_r2)
        .parent()
        .map(|parent| parent.join("r2pm"))
        .map(|path| path.to_string_lossy().into_owned())?;
    host.which(&sibling)
}

/// One prerequisite a recipe or detection needs before it can run on an OS.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Prerequisite {
    id: &'static str,
    name: &'static str,
    found: bool,
    path: Option<String>,
    detail: Option<String>,
}

impl Prerequisite {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "found": self.found,
            "path": self.path,
        })
    }
}

fn check_prerequisite(
    host: &dyn Host,
    id: &'static str,
    name: &'static str,
    program: &str,
) -> Prerequisite {
    let path = host.which(program);
    Prerequisite {
        id,
        name,
        found: path.is_some(),
        path,
        detail: None,
    }
}

fn check_powershell_prerequisite(host: &dyn Host) -> Prerequisite {
    let path = resolve_powershell(host);
    let found = path.is_some();
    Prerequisite {
        id: "powershell",
        name: "PowerShell",
        found,
        path,
        detail: (!found)
            .then(|| "PowerShell executable not found (powershell or pwsh)".to_owned()),
    }
}

/// npm must actually run (`npm --version`), not merely exist on PATH; a broken npm is exposed as
/// missing so Windows bootstrap can reinstall/correct it and installs never proceed blindly.
fn check_npm_prerequisite(host: &dyn Host) -> Prerequisite {
    let path = resolve_npm_program(host);
    let Some(resolved) = path.clone() else {
        return Prerequisite {
            id: "npm",
            name: "npm",
            found: false,
            path: None,
            detail: None,
        };
    };
    match host.run(&resolved, &["--version".to_owned()], PROBE_TIMEOUT) {
        Ok((true, output)) => {
            let version = first_line(&output);
            let ok = !version.is_empty();
            Prerequisite {
                id: "npm",
                name: "npm",
                found: ok,
                path: Some(resolved),
                detail: (!ok).then(|| "npm --version printed no version".to_owned()),
            }
        }
        Ok((false, output)) => Prerequisite {
            id: "npm",
            name: "npm",
            found: false,
            path: Some(resolved),
            detail: Some(nonempty_or(
                &output,
                "npm --version exited with an error",
            )),
        },
        Err(error) => Prerequisite {
            id: "npm",
            name: "npm",
            found: false,
            path: Some(resolved),
            detail: Some(cap(&error, DETAIL_CAP)),
        },
    }
}

fn check_node_prerequisite(host: &dyn Host) -> Prerequisite {
    let path = host
        .which("node")
        .or_else(|| host.which("node.exe"));
    let Some(resolved) = path.clone() else {
        return Prerequisite {
            id: "node",
            name: "Node.js",
            found: false,
            path: None,
            detail: Some(format!(
                "Node.js in the REA {} engine range {} is required",
                crate::detection::rea::REA_VERSION,
                crate::detection::rea::REA_NODE_RANGE
            )),
        };
    };
    match host.run(&resolved, &["--version".to_owned()], PROBE_TIMEOUT) {
        Ok((true, output)) => {
            let version = first_line(&output);
            let ok = crate::detection::rea::node_version_satisfies(&version);
            Prerequisite {
                id: "node",
                name: "Node.js",
                found: ok,
                path: Some(resolved),
                detail: (!ok).then(|| {
                    format!(
                        "Node.js {version} does not satisfy REA {} engine range {}",
                        crate::detection::rea::REA_VERSION,
                        crate::detection::rea::REA_NODE_RANGE
                    )
                }),
            }
        }
        Ok((false, output)) => Prerequisite {
            id: "node",
            name: "Node.js",
            found: false,
            path: Some(resolved),
            detail: Some(nonempty_or(
                &output,
                "node --version exited with an error",
            )),
        },
        Err(error) => Prerequisite {
            id: "node",
            name: "Node.js",
            found: false,
            path: Some(resolved),
            detail: Some(cap(&error, DETAIL_CAP)),
        },
    }
}

fn tool_prerequisites(
    id: ToolId,
    os: TargetOs,
    host: &dyn Host,
    settings: &Value,
) -> Vec<Prerequisite> {
    let unix = matches!(os, TargetOs::MacOs | TargetOs::Linux);
    let check = |id, name, program| check_prerequisite(host, id, name, program);
    match id {
        ToolId::Godot if unix => vec![
            check("curl", "curl", "curl"),
            check("unzip", "unzip", "unzip"),
        ],
        ToolId::Godot if os == TargetOs::Windows => {
            vec![check_powershell_prerequisite(host)]
        }
        ToolId::Godot => Vec::new(),
        ToolId::Rust if unix => vec![
            check("curl", "curl", "curl"),
            check("sh", "sh", "sh"),
        ],
        ToolId::Rust if os == TargetOs::Windows => {
            vec![check_powershell_prerequisite(host)]
        }
        ToolId::Rust => Vec::new(),
        ToolId::Rea => vec![check_npm_prerequisite(host), check_node_prerequisite(host)],
        ToolId::Zword => zword_prerequisites(os, host),
        ToolId::Unity if os == TargetOs::MacOs => {
            vec![check("brew", "Homebrew", "brew")]
        }
        ToolId::Unity if os == TargetOs::Windows => {
            vec![check("winget", "winget", "winget")]
        }
        ToolId::Unity if os == TargetOs::Linux => vec![check("curl", "curl", "curl")],
        ToolId::Unity => Vec::new(),
        ToolId::Unreal if os == TargetOs::MacOs => {
            vec![check("brew", "Homebrew", "brew")]
        }
        ToolId::Unreal if os == TargetOs::Windows => {
            vec![check("winget", "winget", "winget")]
        }
        ToolId::Unreal => Vec::new(),
        ToolId::R2 => match os {
            TargetOs::MacOs => vec![check("brew", "Homebrew", "brew")],
            _ => Vec::new(),
        },
        ToolId::R2ai | ToolId::Decai => {
            let requested = r2_request(settings);
            let r2 = host.which(&requested);
            let r2pm = match r2.as_deref() {
                Some(resolved) => find_r2pm(resolved, host),
                None => host.which("r2pm"),
            };
            vec![
                Prerequisite {
                    id: "r2",
                    name: "radare2",
                    found: r2.is_some(),
                    path: r2,
                    detail: None,
                },
                Prerequisite {
                    id: "r2pm",
                    name: "r2pm",
                    found: r2pm.is_some(),
                    path: r2pm,
                    detail: None,
                },
            ]
        }
    }
}

fn specialist_prerequisites(runtime: &str, os: TargetOs, host: &dyn Host) -> Vec<Prerequisite> {
    match os {
        TargetOs::Windows => match runtime {
            "claude" | "cursor" | "agy" => {
                vec![check_powershell_prerequisite(host)]
            }
            "opencode" | "commandcode" | "codex" => vec![
                check_npm_prerequisite(host),
                check_node_prerequisite(host),
            ],
            _ => Vec::new(),
        },
        TargetOs::MacOs | TargetOs::Linux => match runtime {
            "commandcode" => vec![check_npm_prerequisite(host)],
            "claude" | "opencode" | "cursor" | "agy" => vec![
                check_prerequisite(host, "bash", "bash", "bash"),
                check_prerequisite(host, "curl", "curl", "curl"),
            ],
            "codex" => vec![
                check_prerequisite(host, "sh", "sh", "sh"),
                check_prerequisite(host, "curl", "curl", "curl"),
            ],
            _ => Vec::new(),
        },
        TargetOs::Other => Vec::new(),
    }
}

fn missing_prerequisites(prerequisites: &[Prerequisite]) -> Vec<Prerequisite> {
    prerequisites
        .iter()
        .filter(|prerequisite| !prerequisite.found)
        .cloned()
        .collect()
}

fn prerequisite_error(missing: &[Prerequisite]) -> String {
    let named = missing
        .iter()
        .map(|prerequisite| match &prerequisite.detail {
            Some(detail) => format!("{} ({}: {})", prerequisite.name, prerequisite.id, detail),
            None => format!("{} ({})", prerequisite.name, prerequisite.id),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("missing prerequisite: {named}")
}

fn prerequisite_detail(missing: &[Prerequisite], command: Option<&str>) -> String {
    let error = prerequisite_error(missing);
    match command {
        Some(command) => format!("{error}; install it first. Manual command: {command}"),
        None => format!("{error}; install it first"),
    }
}

fn detect_r2(host: &dyn Host, settings: &Value) -> Detection {
    let requested = r2_request(settings);
    let resolved = resolve_requested(&requested, host);
    let version_args = vec!["-v".to_owned()];
    match host.run(&resolved, &version_args, PROBE_TIMEOUT) {
        Err(error) => Detection {
            detail: Some(cap(&error, DETAIL_CAP)),
            ..Default::default()
        },
        Ok((false, output)) => Detection {
            detail: Some(nonempty_or(
                &output,
                &format!("{requested} -v exited with an error"),
            )),
            ..Default::default()
        },
        Ok((true, output)) => {
            let version = first_line(&output);
            let version = (!version.is_empty()).then_some(version);
            let r2pm = match find_r2pm(&resolved, host) {
                None => (false, Some("r2pm not found on PATH".to_owned())),
                Some(path) => match host.run(&path, &["-v".to_owned()], PROBE_TIMEOUT) {
                    Ok((true, _)) => (true, None),
                    Ok((false, out)) => (
                        false,
                        Some(nonempty_or(&out, "r2pm -v exited with an error")),
                    ),
                    Err(error) => (false, Some(cap(&error, DETAIL_CAP))),
                },
            };
            Detection {
                installed: true,
                verified: r2pm.0,
                version,
                path: Some(resolved),
                detail: r2pm.1,
            }
        }
    }
}

fn detect_r2pm_package(id: ToolId, host: &dyn Host, settings: &Value) -> Detection {
    let requested = r2_request(settings);
    let resolved = resolve_requested(&requested, host);
    let Some(r2pm) = find_r2pm(&resolved, host) else {
        return Detection {
            detail: Some("r2pm not found on PATH".into()),
            ..Default::default()
        };
    };
    match host.run(&r2pm, &["-l".to_owned()], PROBE_TIMEOUT) {
        Err(error) => Detection {
            detail: Some(cap(&error, DETAIL_CAP)),
            ..Default::default()
        },
        Ok((false, output)) => Detection {
            detail: Some(nonempty_or(&output, "r2pm -l exited with an error")),
            ..Default::default()
        },
        Ok((true, output)) => {
            let packages = crate::local::r2::installed_r2pm_packages(&output);
            let name = id.as_str();
            let installed = packages
                .iter()
                .any(|package| package.eq_ignore_ascii_case(name));
            Detection {
                installed,
                verified: installed,
                version: None,
                path: None,
                detail: (!installed).then(|| format!("Install with: r2pm -ci {name}")),
            }
        }
    }
}

fn detect_godot(host: &dyn Host, data_dir: &Path) -> Detection {
    let dir = godot_install_dir(data_dir);
    let mut candidate: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("Godot")
                            && !name.contains("console")
                            && (name.ends_with(".exe")
                                || name.ends_with(".x86_64")
                                || name.ends_with(".app"))
                    })
            })
            .collect();
        paths.sort();
        for path in paths {
            let program = if path
                .extension()
                .and_then(|extension| extension.to_str())
                == Some("app")
            {
                path.join("Contents/MacOS/Godot")
            } else {
                path
            };
            if program.is_file() {
                candidate = Some(program);
                break;
            }
        }
    }
    if candidate.is_none() {
        candidate = host
            .which("godot4")
            .or_else(|| host.which("godot"))
            .map(PathBuf::from);
    }
    let Some(program) = candidate else {
        return Detection {
            detail: Some(
                "Godot is not installed in ADA's engine folder or on PATH".into(),
            ),
            ..Default::default()
        };
    };
    let fallback_version = program
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("Godot_v"))
        .and_then(|rest| rest.split('-').next())
        .filter(|version| version.contains('.'))
        .map(str::to_owned);
    // A macOS `Godot.app` bundle has no version in its file name; `--version` is the only source.
    let path = program.display().to_string();
    match host.run(&path, &["--version".to_owned()], PROBE_TIMEOUT) {
        Ok((true, output)) => {
            let version = crate::detection::engines::parse_version_output(&output)
                .or(fallback_version);
            let verified = version.is_some();
            Detection {
                installed: true,
                verified,
                version,
                path: Some(path),
                detail: (!verified).then(|| {
                    nonempty_or(&output, "Godot --version printed no version")
                }),
            }
        }
        Ok((false, output)) => Detection {
            installed: true,
            verified: false,
            version: fallback_version,
            path: Some(path),
            detail: Some(nonempty_or(&output, "Godot --version exited with an error")),
        },
        Err(error) => Detection {
            installed: true,
            verified: false,
            version: fallback_version,
            path: Some(path),
            detail: Some(cap(&error, DETAIL_CAP)),
        },
    }
}

fn detect_rust(host: &dyn Host) -> Detection {
    let Some(cargo) = host.which("cargo") else {
        return Detection {
            detail: Some("Rust toolchain not found (cargo). Install it with rustup".into()),
            ..Default::default()
        };
    };
    let rustc = host
        .which("rustc")
        .or_else(|| {
            Path::new(&cargo)
                .parent()
                .map(|parent| parent.join(if cfg!(windows) { "rustc.exe" } else { "rustc" }))
                .map(|path| path.display().to_string())
                .filter(|path| Path::new(path).is_file())
        });
    let cargo_output = host.run(&cargo, &["--version".to_owned()], PROBE_TIMEOUT);
    let cargo_ok = match &cargo_output {
        Ok((true, _)) => true,
        Ok((false, output)) => {
            return Detection {
                installed: true,
                verified: false,
                version: None,
                path: Some(cargo),
                detail: Some(nonempty_or(output, "cargo --version exited with an error")),
            };
        }
        Err(error) => {
            return Detection {
                installed: true,
                verified: false,
                version: None,
                path: Some(cargo),
                detail: Some(cap(error, DETAIL_CAP)),
            };
        }
    };
    let Some(rustc) = rustc else {
        return Detection {
            installed: true,
            verified: false,
            version: None,
            path: Some(cargo),
            detail: Some("rustc was not found alongside cargo".into()),
        };
    };
    match host.run(&rustc, &["--version".to_owned()], PROBE_TIMEOUT) {
        Ok((true, output)) => Detection {
            installed: true,
            verified: cargo_ok,
            version: crate::detection::engines::parse_version_output(&output)
                .or_else(|| {
                    let line = first_line(&output);
                    (!line.is_empty()).then_some(line)
                }),
            path: Some(cargo),
            detail: None,
        },
        Ok((false, output)) => Detection {
            installed: true,
            verified: false,
            version: None,
            path: Some(cargo),
            detail: Some(nonempty_or(&output, "rustc --version exited with an error")),
        },
        Err(error) => Detection {
            installed: true,
            verified: false,
            version: None,
            path: Some(cargo),
            detail: Some(cap(&error, DETAIL_CAP)),
        },
    }
}

fn detect_rea(host: &dyn Host, data_dir: &Path) -> Detection {
    let dir = rea_install_dir(data_dir);
    let package = dir.join("node_modules/rea-agents/package.json");
    let entrypoint = dir.join(crate::detection::rea::REA_ENTRYPOINT);
    let version = std::fs::read(&package)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| {
            value
                .get("version")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|version| !version.is_empty())
                .map(str::to_owned)
        });
    let entrypoint_ok = entrypoint.is_file();
    let installed = entrypoint_ok && version.is_some();
    let node = host.which("node").or_else(|| host.which("node.exe"));
    let node_check = match &node {
        None => (false, Some("Node.js executable not found (node)".to_owned())),
        Some(node_path) => match host.run(node_path, &["--version".to_owned()], PROBE_TIMEOUT) {
            Ok((true, output)) => {
                let raw = first_line(&output);
                let ok = crate::detection::rea::node_version_satisfies(&raw);
                (
                    ok,
                    (!ok).then(|| {
                        format!(
                            "Node.js {raw} does not satisfy REA {} engine range {}",
                            crate::detection::rea::REA_VERSION,
                            crate::detection::rea::REA_NODE_RANGE
                        )
                    }),
                )
            }
            Ok((false, output)) => (
                false,
                Some(nonempty_or(&output, "node --version exited with an error")),
            ),
            Err(error) => (false, Some(cap(&error, DETAIL_CAP))),
        },
    };
    let version_ok = version.as_deref() == Some(crate::detection::rea::REA_VERSION);
    let path = dir.is_dir().then(|| dir.display().to_string());
    let detail = if !dir.is_dir() {
        Some(format!(
            "REA {} is not installed (expected at {})",
            crate::detection::rea::REA_VERSION,
            dir.display()
        ))
    } else if !entrypoint_ok {
        Some(format!(
            "REA entrypoint missing ({}) at {}",
            crate::detection::rea::REA_ENTRYPOINT,
            dir.display()
        ))
    } else if !version_ok {
        Some(match &version {
            Some(observed) => format!(
                "REA version {observed} does not match {}",
                crate::detection::rea::REA_VERSION
            ),
            None => format!(
                "REA {} package.json was not found at {}",
                crate::detection::rea::REA_VERSION,
                package.display()
            ),
        })
    } else {
        node_check.1
    };
    Detection {
        installed,
        verified: installed && version_ok && node_check.0,
        version,
        path,
        detail,
    }
}

fn detect_unity(host: &dyn Host, data_dir: &Path) -> Detection {
    match host.engine_status("unity", data_dir) {
        Some((program, version, verified)) => Detection {
            installed: true,
            verified,
            version,
            path: Some(program),
            detail: (!verified).then(|| {
                "Unity Editor binary exists but its version could not be verified".into()
            }),
        },
        None => Detection {
            detail: Some(
                "Unity Editor not found. Unity Hub can be installed, but the Editor requires a Unity account/license and cannot be marked installed without its binary."
                    .into(),
            ),
            ..Default::default()
        },
    }
}

fn detect_unreal(host: &dyn Host, data_dir: &Path) -> Detection {
    match host.engine_status("unreal", data_dir) {
        Some((program, version, verified)) => Detection {
            installed: true,
            verified,
            version,
            path: Some(program),
            detail: (!verified).then(|| {
                "Unreal Engine found but Engine/Build/Build.version could not be verified".into()
            }),
        },
        None => Detection {
            detail: Some(
                "Unreal Engine not found. Downloading the engine (~60 GB) requires an Epic Games account/login in the Epic Games Launcher."
                    .into(),
            ),
            ..Default::default()
        },
    }
}

fn detect_tool(id: ToolId, host: &dyn Host, settings: &Value, data_dir: &Path) -> Detection {
    match id {
        ToolId::R2 => detect_r2(host, settings),
        ToolId::R2ai | ToolId::Decai => detect_r2pm_package(id, host, settings),
        ToolId::Godot => detect_godot(host, data_dir),
        ToolId::Rust => detect_rust(host),
        ToolId::Unity => detect_unity(host, data_dir),
        ToolId::Unreal => detect_unreal(host, data_dir),
        ToolId::Rea => detect_rea(host, data_dir),
        ToolId::Zword => detect_zword(host, data_dir),
    }
}

// ---------------------------------------------------------------------------------------------
// Install execution and admin policy
// ---------------------------------------------------------------------------------------------

fn shell_join<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    parts
        .map(|part| {
            if !part.is_empty()
                && part.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '@' | '%' | '+')
                })
            {
                part.to_owned()
            } else {
                format!("'{}'", part.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_applescript(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Builds the elevated argv for an admin recipe on `host`'s OS. Never returns `sudo`.
fn elevated_command(recipe: &Recipe, host: &dyn Host) -> Result<(String, Vec<String>), String> {
    match host.os() {
        TargetOs::Linux => {
            let Some(pkexec) = host.which("pkexec") else {
                return Err(format!(
                    "administrator elevation is unavailable: pkexec was not found on PATH; run manually: {}",
                    recipe.display
                ));
            };
            let mut args = vec![recipe.program.clone()];
            args.extend(recipe.args.iter().cloned());
            Ok((pkexec, args))
        }
        TargetOs::MacOs => {
            let Some(osascript) = host.which("osascript") else {
                return Err(format!(
                    "administrator elevation is unavailable: osascript was not found; run manually: {}",
                    recipe.display
                ));
            };
            let shell = shell_join(
                std::iter::once(recipe.program.as_str())
                    .chain(recipe.args.iter().map(String::as_str)),
            );
            let script = format!(
                "do shell script \"{}\" with administrator privileges",
                escape_applescript(&shell)
            );
            Ok((osascript, vec!["-e".to_owned(), script]))
        }
        TargetOs::Windows => {
            let Some(powershell) = resolve_powershell(host) else {
                return Err(format!(
                    "administrator elevation is unavailable: PowerShell (powershell or pwsh) was not found on PATH or usual Windows folders; run manually: {}",
                    recipe.display
                ));
            };
            // A single pre-quoted command line string avoids Windows PowerShell 5.1 splitting
            // arguments on spaces when `-ArgumentList` receives an array.
            let command_line = recipe
                .args
                .iter()
                .map(|arg| windows_arg_quote(arg))
                .collect::<Vec<_>>()
                .join(" ");
            let argument_list = if command_line.is_empty() {
                String::new()
            } else {
                format!(" -ArgumentList {}", ps_quote(&command_line))
            };
            // Real Windows UAC through Start-Process. The PowerShell process exits with the
            // elevated child's real exit code; UAC cancellation maps to 1223 (ERROR_CANCELLED).
            let script = format!(
                "$ErrorActionPreference = 'Stop'; try {{ $p = Start-Process -FilePath {}{} -Verb RunAs -Wait -PassThru -ErrorAction Stop; if ($null -eq $p) {{ exit 1 }}; exit $p.ExitCode }} catch {{ $code = $_.Exception.NativeErrorCode; if ($code -eq 1223 -or $_.Exception.HResult -eq -2147023673 -or $_.Exception.Message -match 'canceled|cancelled') {{ exit 1223 }}; [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}",
                ps_quote(&recipe.program),
                argument_list
            );
            let args = vec![
                "-NoProfile".to_owned(),
                "-ExecutionPolicy".to_owned(),
                "Bypass".to_owned(),
                "-Command".to_owned(),
                script,
            ];
            Ok((powershell, args))
        }
        TargetOs::Other => Err(format!(
            "administrator elevation is not available on this platform; run manually: {}",
            recipe.display
        )),
    }
}

enum ExecOutcome {
    /// Admin recipe without explicit confirmation: nothing was executed.
    RequiresAdmin { command: String },
    /// Confirmed admin recipe, but no system elevation exists: nothing was installed.
    ElevationUnavailable { command: String, error: String },
    /// Confirmed admin recipe whose Windows UAC dialog was cancelled or denied: nothing changed.
    ElevationCancelled { command: String, error: String },
    Executed {
        ok: bool,
        output: String,
    },
}

/// A program a recipe runs: resolved through the portable lookup when it is a bare name, so a
/// minimal LaunchServices `PATH` never makes `brew`, `r2pm` or the elevation tool invisible.
fn resolve_for_host(program: &str, host: &dyn Host) -> String {
    if program.contains('/') || program.contains('\\') {
        program.to_owned()
    } else if matches!(
        program.to_ascii_lowercase().as_str(),
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    ) {
        resolve_powershell(host).unwrap_or_else(|| program.to_owned())
    } else {
        host.which(program).unwrap_or_else(|| program.to_owned())
    }
}

fn execute_recipe(recipe: &Recipe, confirm_admin: bool, host: &dyn Host) -> ExecOutcome {
    if recipe.privilege == Privilege::Admin && !confirm_admin {
        return ExecOutcome::RequiresAdmin {
            command: recipe.display.clone(),
        };
    }
    let mut resolved_recipe = recipe.clone();
    resolved_recipe.program = resolve_for_host(&recipe.program, host);
    // On Windows, ADA itself runs elevated: a confirmed admin recipe uses the current elevated
    // token directly instead of spawning PowerShell/Start-Process and a second UAC. The
    // confirmation check above is unchanged; non-Windows and non-elevated keep their existing
    // elevation path. The elevation query never runs a shell and happens on this worker thread.
    let direct_elevated = resolved_recipe.privilege == Privilege::Admin
        && host.os() == TargetOs::Windows
        && host.process_elevated();
    let used_uac = resolved_recipe.privilege == Privilege::Admin && !direct_elevated;
    let (program, args) = if used_uac {
        match elevated_command(&resolved_recipe, host) {
            Ok(command) => command,
            Err(error) => {
                return ExecOutcome::ElevationUnavailable {
                    command: recipe.display.clone(),
                    error,
                }
            }
        }
    } else {
        (resolved_recipe.program.clone(), resolved_recipe.args.clone())
    };
    let result = host.run_status(&program, &args, INSTALL_TIMEOUT);
    match result {
        Ok((code, ok, output)) => {
            if used_uac
                && host.os() == TargetOs::Windows
                && code == Some(1223)
            {
                return ExecOutcome::ElevationCancelled {
                    command: recipe.display.clone(),
                    error: "administrator elevation was cancelled or denied in Windows UAC (ERROR_CANCELLED 1223)".to_owned(),
                };
            }
            let output = if !ok && output.trim().is_empty() {
                match code {
                    Some(status) => format!("install command exited with status {status}"),
                    None => "install command failed".to_owned(),
                }
            } else {
                output
            };
            ExecOutcome::Executed { ok, output }
        }
        Err(error) => ExecOutcome::Executed {
            ok: false,
            output: error,
        },
    }
}

fn push_opt(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(text) = value {
        map.insert(key.to_owned(), json!(text));
    }
}

fn detected_reply(
    id_key: &str,
    id_value: &str,
    ok: bool,
    detection: &Detection,
    requires_admin: bool,
) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(id_key.to_owned(), json!(id_value));
    map.insert("ok".into(), json!(ok));
    map.insert("installed".into(), json!(detection.installed));
    map.insert("verified".into(), json!(detection.verified));
    map.insert("requiresAdmin".into(), json!(requires_admin));
    push_opt(&mut map, "version", detection.version.as_deref());
    push_opt(&mut map, "path", detection.path.as_deref());
    push_opt(&mut map, "detail", detection.detail.as_deref());
    map
}

// ---------------------------------------------------------------------------------------------
// Status event
// ---------------------------------------------------------------------------------------------

#[allow(dead_code)]
fn status_json_with(host: &dyn Host, settings: &Value) -> Value {
    status_json_in(host, settings, Path::new(""))
}

fn status_json_in(host: &dyn Host, settings: &Value, data_dir: &Path) -> Value {
    let tools: Vec<Value> = ToolId::ALL
        .iter()
        .map(|&id| {
            let detection = detect_tool(id, host, settings, data_dir);
            let recipe = tool_recipe(id, host.os(), host, data_dir);
            let prerequisites = tool_prerequisites(id, host.os(), host, settings);
            let missing = missing_prerequisites(&prerequisites);
            let missing_detail = (!missing.is_empty()).then(|| prerequisite_detail(&missing, None));
            let (recipe_ok, recipe_error) = match &recipe {
                Ok(_) => (true, None),
                Err(error) => (false, Some(error.clone())),
            };
            let bootstrap = windows_bootstrap_available(id, host.os());
            let installable = recipe_ok && (missing.is_empty() || bootstrap);
            let bootstrap_note = (bootstrap && !missing.is_empty()).then(|| {
                format!(
                    "{}; Windows will install or correct Node.js/npm prerequisites automatically on install",
                    missing_detail.clone().unwrap_or_else(|| prerequisite_error(&missing))
                )
            });
            let detail = if !detection.installed {
                recipe_error
                    .clone()
                    .or(bootstrap_note.clone())
                    .or_else(|| missing_detail.clone())
                    .or_else(|| detection.detail.clone())
            } else {
                bootstrap_note
                    .clone()
                    .or_else(|| missing_detail.clone())
                    .or_else(|| detection.detail.clone())
            };
            let prerequisites_json: Vec<Value> =
                prerequisites.iter().map(Prerequisite::to_json).collect();
            let latest = if id.group() == "builder" {
                host.latest(id)
            } else {
                None
            };
            json!({
                "id": id.as_str(),
                "title": id.title(),
                "purpose": id.purpose(),
                "group": id.group(),
                "installed": detection.installed,
                "verified": detection.verified,
                "version": detection.version,
                "path": detection.path,
                "latest": latest,
                "privilege": tool_privilege(id, host.os()).as_str(),
                "installable": installable,
                "prerequisites": prerequisites_json,
                "detail": detail,
            })
        })
        .collect();
    json!({ "tools": tools })
}

// ---------------------------------------------------------------------------------------------
// Install event: `ada.tooling.install`
// ---------------------------------------------------------------------------------------------

fn engine_manual_command(id: ToolId, host: &dyn Host) -> Option<String> {
    match id {
        ToolId::Unity => {
            let latest = host.latest(ToolId::Unity);
            let hub = host.unity_hub();
            Some(match (hub, latest) {
                (Some(hub), Some(version)) => format!(
                    "{} -- --headless install --version {} (requires a Unity account/license)",
                    sh_quote(&hub),
                    sh_quote(&version)
                ),
                (Some(hub), None) => format!(
                    "{} (open Unity Hub and install a Unity Editor; requires a Unity account/license)",
                    sh_quote(&hub)
                ),
                (None, Some(version)) => format!(
                    "Unity Hub -- --headless install --version {} (requires a Unity account/license; https://unity.com/download)",
                    sh_quote(&version)
                ),
                (None, None) => {
                    "Open Unity Hub and install a Unity Editor (requires a Unity account/license): https://unity.com/download"
                        .to_owned()
                }
            })
        }
        ToolId::Unreal => Some(
            "Epic Games Launcher: sign in with an Epic Games account and install Unreal Engine (~60 GB): https://www.unrealengine.com/download"
                .to_owned(),
        ),
        _ => None,
    }
}

#[allow(dead_code)]
fn install_json_with(
    host: &dyn Host,
    settings: &Value,
    id_raw: &str,
    confirm_admin: bool,
) -> Value {
    install_json_in(host, settings, id_raw, confirm_admin, Path::new(""))
}

#[allow(dead_code)]
fn install_json_in(
    host: &dyn Host,
    settings: &Value,
    id_raw: &str,
    confirm_admin: bool,
    data_dir: &Path,
) -> Value {
    install_json_in_progress(
        host,
        settings,
        id_raw,
        confirm_admin,
        data_dir,
        &ignore_progress,
    )
}

fn install_json_in_progress(
    host: &dyn Host,
    settings: &Value,
    id_raw: &str,
    confirm_admin: bool,
    data_dir: &Path,
    progress: Progress<'_>,
) -> Value {
    let id_raw = id_raw.trim();
    let Some(id) = ToolId::parse(id_raw) else {
        let mut map = Map::new();
        map.insert("id".into(), json!(id_raw));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(false));
        map.insert("error".into(), json!(format!("Unknown tooling id '{id_raw}'")));
        return Value::Object(map);
    };
    if id == ToolId::Zword {
        return install_zword_json(host, data_dir, progress);
    }
    let mut recipe = match tool_recipe(id, host.os(), host, data_dir) {
        Ok(recipe) => recipe,
        Err(error) => {
            let detection = detect_tool(id, host, settings, data_dir);
            let requires_admin = tool_privilege(id, host.os()) == Privilege::Admin;
            let mut map = detected_reply("id", id.as_str(), false, &detection, requires_admin);
            if let Some(command) = engine_manual_command(id, host) {
                map.insert("command".into(), json!(command));
            }
            map.insert("error".into(), json!(error));
            return Value::Object(map);
        }
    };
    let mut prerequisites = tool_prerequisites(id, host.os(), host, settings);
    let mut missing = missing_prerequisites(&prerequisites);
    if windows_bootstrap_available(id, host.os()) && !missing.is_empty() {
        progress(
            "bootstrap-node",
            &format!(
                "installing or correcting Node.js/npm prerequisites for {} on Windows",
                id.as_str()
            ),
        );
        match bootstrap_windows_node_npm(host, progress) {
            Ok(node) => progress(
                "verifying",
                &format!(
                    "Node.js {} and npm {} ready for {}",
                    node.node_version,
                    node.npm_version,
                    id.as_str()
                ),
            ),
            Err(error) => {
                let requires_admin = recipe.privilege == Privilege::Admin;
                let mut map = Map::new();
                map.insert("id".into(), json!(id.as_str()));
                map.insert("ok".into(), json!(false));
                map.insert("installed".into(), json!(false));
                map.insert("verified".into(), json!(false));
                map.insert("requiresAdmin".into(), json!(requires_admin));
                map.insert("command".into(), json!(recipe.display));
                map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
                map.insert("detail".into(), json!(cap(&error, DETAIL_CAP)));
                map.insert(
                    "prerequisites".into(),
                    Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
                );
                return Value::Object(map);
            }
        }
        recipe = match tool_recipe(id, host.os(), host, data_dir) {
            Ok(recipe) => recipe,
            Err(error) => {
                let detection = detect_tool(id, host, settings, data_dir);
                let requires_admin = tool_privilege(id, host.os()) == Privilege::Admin;
                let mut map =
                    detected_reply("id", id.as_str(), false, &detection, requires_admin);
                map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
                return Value::Object(map);
            }
        };
        prerequisites = tool_prerequisites(id, host.os(), host, settings);
        missing = missing_prerequisites(&prerequisites);
    }
    if !missing.is_empty() {
        let requires_admin = recipe.privilege == Privilege::Admin;
        let mut map = Map::new();
        map.insert("id".into(), json!(id.as_str()));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(requires_admin));
        map.insert("command".into(), json!(recipe.display));
        map.insert(
            "error".into(),
            json!(cap(&prerequisite_error(&missing), DETAIL_CAP)),
        );
        map.insert(
            "detail".into(),
            json!(cap(
                &prerequisite_detail(&missing, Some(&recipe.display)),
                DETAIL_CAP
            )),
        );
        map.insert(
            "prerequisites".into(),
            Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
        );
        return Value::Object(map);
    }
    let requires_admin = recipe.privilege == Privilege::Admin;
    if requires_admin && !confirm_admin {
        // Nothing is executed without explicit confirmation, not even a probe command.
        let mut map = Map::new();
        map.insert("id".into(), json!(id.as_str()));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(true));
        map.insert("command".into(), json!(recipe.display));
        map.insert(
            "error".into(),
            json!("administrator confirmation is required before running the command"),
        );
        return Value::Object(map);
    }
    progress("installing", &format!("running {}", recipe.display));
    let outcome = execute_recipe(&recipe, confirm_admin, host);
    let command = requires_admin.then(|| recipe.display.clone());
    match outcome {
        ExecOutcome::RequiresAdmin { command } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id.as_str()));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert(
                "error".into(),
                json!("administrator confirmation is required before running the command"),
            );
            Value::Object(map)
        }
        ExecOutcome::ElevationUnavailable { command, error } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id.as_str()));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            Value::Object(map)
        }
        ExecOutcome::ElevationCancelled { command, error } => {
            let mut map = Map::new();
            map.insert("id".into(), json!(id.as_str()));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            Value::Object(map)
        }
        ExecOutcome::Executed { ok, output } => {
            let mut headless_attempt: Option<String> = None;
            if ok && id == ToolId::Unity {
                // Best effort: Unity Hub can install an Editor headlessly only when it is
                // reachable and the latest version is known; account/license failures are
                // reported, never treated as success.
                if let (Some(hub), Some(latest)) =
                    (host.unity_hub(), host.latest(ToolId::Unity))
                {
                    let args = vec![
                        "--".to_owned(),
                        "--headless".to_owned(),
                        "install".to_owned(),
                        "--version".to_owned(),
                        latest,
                    ];
                    match host.run(&hub, &args, INSTALL_TIMEOUT) {
                        Ok((true, _)) => {}
                        Ok((false, out)) => {
                            headless_attempt = Some(nonempty_or(
                                &out,
                                "Unity Hub headless editor install failed",
                            ));
                        }
                        Err(error) => headless_attempt = Some(cap(&error, DETAIL_CAP)),
                    }
                }
            }
            progress("verifying", &format!("verifying {}", id.as_str()));
            let detection = detect_tool(id, host, settings, data_dir);
            let verified = detection.installed && detection.verified;
            let success = ok && verified;
            let mut map = detected_reply("id", id.as_str(), success, &detection, requires_admin);
            push_opt(&mut map, "command", command.as_deref());
            if !success {
                let error = if !ok {
                    nonempty_or(&output, "install command failed")
                } else if matches!(id, ToolId::Unity | ToolId::Unreal) && !verified {
                    let manual = engine_manual_command(id, host)
                        .unwrap_or_else(|| "Open the official launcher".to_owned());
                    match id {
                        ToolId::Unity => {
                            let mut message = format!(
                                "Unity Hub step finished, but no Unity Editor binary was verified. Installing the Editor requires a Unity account/license (sign in to Unity Hub). Command: {manual}"
                            );
                            if let Some(attempt) = &headless_attempt {
                                message.push_str(&format!("; Hub CLI: {attempt}"));
                            }
                            message
                        }
                        ToolId::Unreal => {
                            "Epic Games Launcher step finished, but no Unreal Engine installation was verified (UnrealEditor/Build.version missing). Installing the engine (~60 GB) requires an Epic Games account/login in the Launcher. Command: https://www.unrealengine.com/download"
                                .to_owned()
                        }
                        _ => unreachable!(),
                    }
                } else {
                    detection.detail.clone().unwrap_or_else(|| {
                        "installation finished but verification failed".to_owned()
                    })
                };
                map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
                if matches!(id, ToolId::Unity | ToolId::Unreal)
                    && let Some(manual) = engine_manual_command(id, host)
                {
                    map.insert("command".into(), json!(cap(&manual, DETAIL_CAP)));
                }
            }
            Value::Object(map)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Verify event: `ada.tooling.verify`
// ---------------------------------------------------------------------------------------------

#[allow(dead_code)]
fn verify_json_with(host: &dyn Host, settings: &Value, id_raw: &str) -> Value {
    verify_json_in(host, settings, id_raw, Path::new(""))
}

fn verify_json_in(host: &dyn Host, settings: &Value, id_raw: &str, data_dir: &Path) -> Value {
    let id_raw = id_raw.trim();
    let Some(id) = ToolId::parse(id_raw) else {
        let mut map = Map::new();
        map.insert("id".into(), json!(id_raw));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("error".into(), json!(format!("Unknown tooling id '{id_raw}'")));
        return Value::Object(map);
    };
    let detection = detect_tool(id, host, settings, data_dir);
    let ok = detection.installed && detection.verified;
    let mut map = Map::new();
    map.insert("id".into(), json!(id.as_str()));
    map.insert("ok".into(), json!(ok));
    map.insert("installed".into(), json!(detection.installed));
    map.insert("verified".into(), json!(detection.verified));
    push_opt(&mut map, "version", detection.version.as_deref());
    push_opt(&mut map, "path", detection.path.as_deref());
    push_opt(&mut map, "detail", detection.detail.as_deref());
    if !ok {
        let error = if !detection.installed {
            detection
                .detail
                .clone()
                .unwrap_or_else(|| format!("{} is not installed", id.as_str()))
        } else {
            detection.detail.clone().unwrap_or_else(|| {
                format!("{} is installed but verification failed", id.as_str())
            })
        };
        map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
    }
    Value::Object(map)
}

// ---------------------------------------------------------------------------------------------
// Specialist CLI install recipes and verification (`ada.specialist.install`)
// ---------------------------------------------------------------------------------------------

/// Official install recipe for each Specialist runtime per OS (verified against the vendors'
/// documentation): native installers on macOS/Linux, PowerShell/npm on Windows. All are
/// user-level; no `sudo`.
fn specialist_recipe(runtime: &str, os: TargetOs) -> Result<Recipe, String> {
    match os {
        TargetOs::MacOs | TargetOs::Linux => match runtime {
            "claude" => Ok(recipe(
                "bash",
                &["-c", "curl -fsSL https://claude.ai/install.sh | bash"],
                "curl -fsSL https://claude.ai/install.sh | bash",
                Privilege::User,
            )),
            "codex" => Ok(recipe(
                "sh",
                &["-c", "curl -fsSL https://chatgpt.com/codex/install.sh | sh"],
                "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
                Privilege::User,
            )),
            "opencode" => Ok(recipe(
                "bash",
                &["-c", "curl -fsSL https://opencode.ai/v2/install | bash"],
                "curl -fsSL https://opencode.ai/v2/install | bash",
                Privilege::User,
            )),
            "commandcode" => Ok(recipe(
                "npm",
                &["i", "-g", "command-code@latest"],
                "npm i -g command-code@latest",
                Privilege::User,
            )),
            "cursor" => Ok(recipe(
                "bash",
                &["-c", "curl -fsSL https://x.ai/cli/unified/install.sh | bash"],
                "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
                Privilege::User,
            )),
            "agy" => Ok(recipe(
                "bash",
                &["-c", "curl -fsSL https://antigravity.google/cli/install.sh | bash"],
                "curl -fsSL https://antigravity.google/cli/install.sh | bash",
                Privilege::User,
            )),
            other => Err(format!("Unknown specialist runtime '{other}'")),
        },
        TargetOs::Windows => match runtime {
            "claude" => Ok(recipe(
                "powershell",
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "irm https://claude.ai/install.ps1 | iex",
                ],
                "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://claude.ai/install.ps1 | iex\"",
                Privilege::User,
            )),
            "codex" => Ok(recipe(
                "npm",
                &["install", "-g", "@openai/codex"],
                "npm install -g @openai/codex",
                Privilege::User,
            )),
            "opencode" => Ok(recipe(
                "npm",
                &["install", "-g", "@opencode/cli"],
                "npm install -g @opencode/cli",
                Privilege::User,
            )),
            "commandcode" => Ok(recipe(
                "npm",
                &["i", "-g", "command-code@latest"],
                "npm i -g command-code@latest",
                Privilege::User,
            )),
            "cursor" => Ok(recipe(
                "powershell",
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "irm https://x.ai/cli/unified/install.ps1 | iex",
                ],
                "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://x.ai/cli/unified/install.ps1 | iex\"",
                Privilege::User,
            )),
            "agy" => Ok(recipe(
                "powershell",
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "irm https://antigravity.google/cli/install.ps1 | iex",
                ],
                "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://antigravity.google/cli/install.ps1 | iex\"",
                Privilege::User,
            )),
            other => Err(format!("Unknown specialist runtime '{other}'")),
        },
        TargetOs::Other => Err("No specialist install recipe for this platform".into()),
    }
}

fn detect_specialist(runtime: &str, host: &dyn Host) -> Detection {
    let agy_env = host.agy_env();
    let binary = health::runtime_binary_lookup(
        runtime,
        host.os(),
        |program| host.which(program),
        agy_env.as_deref(),
    );
    let Some(binary) = binary else {
        return Detection {
            detail: Some(format!(
                "{} CLI not found on PATH",
                if runtime == "cursor" { "Grok Build" } else { runtime }
            )),
            ..Default::default()
        };
    };
    match host.run(&binary, &["--version".to_owned()], VERIFY_TIMEOUT) {
        Ok((true, output)) => {
            let version = first_line(&output);
            Detection {
                installed: true,
                verified: true,
                version: (!version.is_empty()).then_some(version),
                path: Some(binary),
                detail: None,
            }
        }
        Ok((false, output)) => Detection {
            installed: true,
            verified: false,
            version: None,
            path: Some(binary),
            detail: Some(nonempty_or(&output, "--version exited with an error")),
        },
        Err(error) => Detection {
            installed: true,
            verified: false,
            version: None,
            path: Some(binary),
            detail: Some(cap(&error, DETAIL_CAP)),
        },
    }
}

#[allow(dead_code)]
fn specialist_install_json_with(
    host: &dyn Host,
    runtime_raw: &str,
    confirm_admin: bool,
) -> Value {
    specialist_install_json_with_progress(host, runtime_raw, confirm_admin, &ignore_progress)
}

fn specialist_install_json_with_progress(
    host: &dyn Host,
    runtime_raw: &str,
    confirm_admin: bool,
    progress: Progress<'_>,
) -> Value {
    let runtime = runtime_raw.trim().to_ascii_lowercase();
    if !health::RUNTIMES.contains(&runtime.as_str()) {
        let mut map = Map::new();
        map.insert("runtime".into(), json!(runtime));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(false));
        map.insert(
            "error".into(),
            json!(format!("Unknown specialist runtime '{runtime}'")),
        );
        return Value::Object(map);
    }
    let recipe = match specialist_recipe(&runtime, host.os()) {
        Ok(recipe) => recipe,
        Err(error) => {
            let detection = detect_specialist(&runtime, host);
            let mut map = detected_reply("runtime", &runtime, false, &detection, false);
            map.insert("error".into(), json!(error));
            return Value::Object(map);
        }
    };
    let mut prerequisites = specialist_prerequisites(&runtime, host.os(), host);
    let mut missing = missing_prerequisites(&prerequisites);
    let windows_npm_runtime = host.os() == TargetOs::Windows
        && matches!(runtime.as_str(), "opencode" | "commandcode" | "codex");
    if windows_npm_runtime && !missing.is_empty() {
        progress(
            "bootstrap-node",
            &format!(
                "installing or correcting Node.js/npm prerequisites for specialist runtime {runtime}"
            ),
        );
        match bootstrap_windows_node_npm(host, progress) {
            Ok(node) => progress(
                "verifying",
                &format!(
                    "Node.js {} and npm {} ready for {runtime}",
                    node.node_version, node.npm_version
                ),
            ),
            Err(error) => {
                let mut map = Map::new();
                map.insert("runtime".into(), json!(runtime));
                map.insert("ok".into(), json!(false));
                map.insert("installed".into(), json!(false));
                map.insert("verified".into(), json!(false));
                map.insert("requiresAdmin".into(), json!(false));
                map.insert("command".into(), json!(recipe.display));
                map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
                map.insert("detail".into(), json!(cap(&error, DETAIL_CAP)));
                map.insert(
                    "prerequisites".into(),
                    Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
                );
                return Value::Object(map);
            }
        }
        prerequisites = specialist_prerequisites(&runtime, host.os(), host);
        missing = missing_prerequisites(&prerequisites);
    }
    if !missing.is_empty() {
        let mut map = Map::new();
        map.insert("runtime".into(), json!(runtime));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(false));
        map.insert("command".into(), json!(recipe.display));
        map.insert(
            "error".into(),
            json!(cap(&prerequisite_error(&missing), DETAIL_CAP)),
        );
        map.insert(
            "detail".into(),
            json!(cap(
                &prerequisite_detail(&missing, Some(&recipe.display)),
                DETAIL_CAP
            )),
        );
        map.insert(
            "prerequisites".into(),
            Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
        );
        return Value::Object(map);
    }
    if windows_npm_runtime {
        // Even when Node/npm already exist, a Windows npm CLI (`npm install -g`) must install
        // into the user-level prefix; configure and verify it before running the recipe.
        let prefix_result = (|| -> Result<(), String> {
            let local_data = host.local_data_dir().ok_or_else(|| {
                "cannot determine %LOCALAPPDATA% for the npm user prefix".to_owned()
            })?;
            let npm = resolve_npm_program(host)
                .ok_or_else(|| "npm executable not found after prerequisite check".to_owned())?;
            let prefix = windows_npm_prefix(&local_data);
            ensure_npm_user_prefix(host, &npm, &prefix, progress)?;
            host.register_search_dirs(&[prefix]);
            Ok(())
        })();
        if let Err(error) = prefix_result {
            let mut map = Map::new();
            map.insert("runtime".into(), json!(runtime));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(false));
            map.insert("command".into(), json!(recipe.display));
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            map.insert("detail".into(), json!(cap(&error, DETAIL_CAP)));
            map.insert(
                "prerequisites".into(),
                Value::Array(prerequisites.iter().map(Prerequisite::to_json).collect()),
            );
            return Value::Object(map);
        }
    }
    let requires_admin = recipe.privilege == Privilege::Admin;
    if requires_admin && !confirm_admin {
        let mut map = Map::new();
        map.insert("runtime".into(), json!(runtime));
        map.insert("ok".into(), json!(false));
        map.insert("installed".into(), json!(false));
        map.insert("verified".into(), json!(false));
        map.insert("requiresAdmin".into(), json!(true));
        map.insert("command".into(), json!(recipe.display));
        map.insert(
            "error".into(),
            json!("administrator confirmation is required before running the command"),
        );
        return Value::Object(map);
    }
    progress("installing", &format!("running {}", recipe.display));
    let outcome = execute_recipe(&recipe, confirm_admin, host);
    let command = requires_admin.then(|| recipe.display.clone());
    match outcome {
        ExecOutcome::RequiresAdmin { command } => {
            let mut map = Map::new();
            map.insert("runtime".into(), json!(runtime));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert(
                "error".into(),
                json!("administrator confirmation is required before running the command"),
            );
            Value::Object(map)
        }
        ExecOutcome::ElevationUnavailable { command, error } => {
            let mut map = Map::new();
            map.insert("runtime".into(), json!(runtime));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            Value::Object(map)
        }
        ExecOutcome::ElevationCancelled { command, error } => {
            let mut map = Map::new();
            map.insert("runtime".into(), json!(runtime));
            map.insert("ok".into(), json!(false));
            map.insert("installed".into(), json!(false));
            map.insert("verified".into(), json!(false));
            map.insert("requiresAdmin".into(), json!(true));
            map.insert("command".into(), json!(command));
            map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            Value::Object(map)
        }
        ExecOutcome::Executed { ok, output } => {
            progress("verifying", &format!("verifying {runtime} CLI with --version"));
            let detection = detect_specialist(&runtime, host);
            if let Some(path) = detection.path.as_deref()
                && let Some(parent) = Path::new(path)
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
            {
                host.register_search_dirs(&[parent.to_path_buf()]);
            }
            let verified = detection.installed && detection.verified;
            let success = ok && verified;
            let mut map = detected_reply("runtime", &runtime, success, &detection, requires_admin);
            push_opt(&mut map, "command", command.as_deref());
            if !success {
                let error = if !ok {
                    nonempty_or(&output, "install command failed")
                } else {
                    detection.detail.clone().unwrap_or_else(|| {
                        "installation finished but verification failed".to_owned()
                    })
                };
                map.insert("error".into(), json!(cap(&error, DETAIL_CAP)));
            }
            Value::Object(map)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Host dispatch
// ---------------------------------------------------------------------------------------------

fn progress_callback(
    emit: Emit,
    request_id: Option<Value>,
    id: String,
    runtime: Option<String>,
) -> impl Fn(&str, &str) {
    move |phase: &str, detail: &str| {
        let mut map = Map::new();
        if let Some(request_id) = &request_id {
            map.insert("requestId".into(), request_id.clone());
        }
        map.insert("id".into(), json!(id));
        if let Some(runtime) = &runtime {
            map.insert("runtime".into(), json!(runtime));
        }
        map.insert("phase".into(), json!(phase));
        map.insert("detail".into(), json!(cap(detail, DETAIL_CAP)));
        emit(TOOLING_PROGRESS, Value::Object(map));
    }
}

/// Entry point for the four tooling posts; every job runs on its own worker thread.
pub fn handle(action: &'static str, data: Value, ctx: Ctx, emit: Emit) {
    let settings = ctx.settings;
    let data_dir = ctx.data_dir;
    let input = data.clone();
    let progress_emit = emit.clone();
    let request_id = crate::wave4::request_id(&input);
    spawn(action, data, emit, move || match action {
        TOOLING_STATUS => status_json_in(&SystemHost, &settings, &data_dir),
        TOOLING_INSTALL => {
            let raw = input.get("id").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if raw.is_empty() {
                let mut map = Map::new();
                map.insert("id".into(), json!(""));
                map.insert("ok".into(), json!(false));
                map.insert("installed".into(), json!(false));
                map.insert("verified".into(), json!(false));
                map.insert("requiresAdmin".into(), json!(false));
                map.insert("error".into(), json!("ada.tooling.install requires `id`"));
                return Value::Object(map);
            }
            let confirm = input.get("confirmAdmin").and_then(Value::as_bool) == Some(true);
            let progress =
                progress_callback(progress_emit.clone(), request_id.clone(), raw.to_owned(), None);
            install_json_in_progress(
                &SystemHost,
                &settings,
                raw,
                confirm,
                &data_dir,
                &progress,
            )
        }
        TOOLING_VERIFY => {
            let raw = input.get("id").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if raw.is_empty() {
                let mut map = Map::new();
                map.insert("id".into(), json!(""));
                map.insert("ok".into(), json!(false));
                map.insert("installed".into(), json!(false));
                map.insert("verified".into(), json!(false));
                map.insert("error".into(), json!("ada.tooling.verify requires `id`"));
                return Value::Object(map);
            }
            verify_json_in(&SystemHost, &settings, raw, &data_dir)
        }
        SPECIALIST_INSTALL => {
            let raw = input
                .get("runtime")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if raw.is_empty() {
                let mut map = Map::new();
                map.insert("runtime".into(), json!(""));
                map.insert("ok".into(), json!(false));
                map.insert("installed".into(), json!(false));
                map.insert("verified".into(), json!(false));
                map.insert("requiresAdmin".into(), json!(false));
                map.insert("error".into(), json!("ada.specialist.install requires `runtime`"));
                return Value::Object(map);
            }
            let confirm = input.get("confirmAdmin").and_then(Value::as_bool) == Some(true);
            let runtime = raw.to_ascii_lowercase();
            let progress = progress_callback(
                progress_emit.clone(),
                request_id.clone(),
                runtime.clone(),
                Some(runtime),
            );
            specialist_install_json_with_progress(&SystemHost, raw, confirm, &progress)
        }
        _ => json!({ "error": format!("unknown tooling command {action}") }),
    });
}

