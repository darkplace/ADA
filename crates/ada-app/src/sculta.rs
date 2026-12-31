//! Sculta native backend: external `sculta-mcp` v0.4.7 installer, process integration and assets.
//!
//! Sculta (GPL-3.0-or-later) is an optional external program installed by the person. ADA never
//! ships or redistributes its code or binaries. The official installer downloads the pinned
//! `wrong-nebula/sculta` v0.4.7 release only on an explicit `sculta.install` post, verifies its
//! `.sha256` sidecar before extracting, installs `sculta` and `sculta-mcp` into
//! `<dataDir>/sculta/bin` and records `<dataDir>/sculta/install.json`. Binary resolution is
//! automatic: valid `settings.scultaMcpPath` override, then `<dataDir>/sculta/bin/sculta-mcp`
//! (`.exe` on Windows), then PATH candidates.
//!
//! Commands, view to app (a post: an action name and one camelCase JSON object):
//!
//! * `sculta.install` `{}` -> event `sculta.install { ok, code?, message?, asset?, sha256?,
//!   binaryPath?, version? }` followed by a refreshed `sculta.status`. One install runs at a time
//!   on its own thread; nothing downloads at startup or in the background.
//! * `sculta.verify` `{}` -> event `sculta.verify { ok, code?, message?, binaryPath?, version?,
//!   isolation? }` after a fresh probe, followed by `sculta.status`.
//! * `sculta.status` `{}` -> event `sculta.status`
//!   `{ configured, available, binaryPath, expectedVersion, version?, platform, isolation, code?,
//!   message? }`. It probes the MCP handshake on a worker thread (short timeout) without blocking
//!   the UI; concurrent probes of the same path are coalesced and the answer is cached briefly.
//!   `isolation` is `bwrap` on Linux, `sandbox-exec` on macOS, `appcontainer` on Windows and
//!   `unsupported` elsewhere; execution outside a sandbox is never offered.
//! * `sculta.start` `{ jobId, projectId, code, name?, size?, view?, formats? }` -> events
//!   `sculta.queued { jobId }`, `sculta.progress { jobId, stage }` and exactly one terminal
//!   `sculta.done { jobId, assets: [{ id, name, kind, mime, bytes, sha256 }] }` (followed by a
//!   refreshed `assets.library` event),
//!   `sculta.error { jobId, code, message }` or `sculta.cancelled { jobId }`. `formats` is a
//!   subset of `glb|png|svg` (default `glb,png`), `size` is `128..=2048` (default 512) and `view`
//!   is one of `quad|front|back|right|left|top|iso` (default `quad`). `code` is at most 64 KiB.
//!   One job runs at a time; a second start is refused with a terminal `busy` error.
//! * `sculta.cancel` `{ jobId }`: kills the job's process group and lets its worker clean the job
//!   folder and emit `sculta.cancelled` once. Cancelling an unknown or finished job emits nothing.
//!
//! Execution: a fresh private `<project>/.ada/sculta/jobs/<jobId>` directory, exact command
//! `sculta-mcp --root <jobDir> --log <jobDir>/sculta-mcp.jsonl` with no shell, cwd in the job and
//! a minimal cleared environment. Linux runs inside `bwrap` (runtime read-only, binary read-only,
//! job folder read-write, `--unshare-net`); macOS runs under `sandbox-exec` with a generated
//! seatbelt profile (runtime/binary read-only, job folder writable, network and real home denied);
//! Windows runs confined with AppContainer, job object and per-run ACLs (job folder writable,
//! binary/runtime read-only, no network, no access to the real home or ADA data). If the OS
//! sandbox is unavailable the operation is refused with `sandbox-unavailable`; there is no direct
//! execution. A 120 s watchdog kills the group/job at the deadline
//! even if the child stopped reading stdin, and cancellation kills the group and removes the job
//! folder on every outcome. The worker owns the single terminal event and the import commit:
//! cancellation/import races roll back copied files and sidecars or finish as done under one
//! serialized terminal decision.
//!
//! MCP: JSON-RPC 2.0 over stdio (protocol `2024-11-05`) through [`crate::mcp_client`]:
//! `initialize` requiring `protocolVersion`/`serverInfo.version == "0.4.7"`,
//! `notifications/initialized`, `tools/list` (bounded by the job deadline) requiring `eval`,
//! `inspect`, `tx` and `export`, `tools/call eval` (`strict: true`, `out` for GLB/PNG) and
//! `tools/call export` for SVG. Outputs are checked as regular non-symlink files inside the job
//! folder with valid extension/header and at most 64 MiB.
//!
//! Import: outputs are copied and deduplicated by SHA-256 into `<project>/media/generated/` with
//! safe per-job names and a sidecar `<project>/.ada/media/<assetId>.json` (atomic write) recording
//! `origin: "generated"`, `source: "external:sculta-mcp:0.4.7"`, `sha256`,
//! `licence: "GPL-3.0-or-later"`, `credit: "Sculta (wrong-nebula/sculta)"` and the recipe. A
//! deduplicated asset keeps its existing sidecar untouched.
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ada_domain::Project;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::mcp_client::{self, Client, ToolResult};

pub const EXPECTED_VERSION: &str = "0.4.7";
pub const STATUS: &str = "sculta.status";
pub const START: &str = "sculta.start";
pub const CANCEL: &str = "sculta.cancel";
pub const INSTALL: &str = "sculta.install";
pub const VERIFY: &str = "sculta.verify";
pub const COMMANDS: [&str; 5] = [STATUS, START, CANCEL, INSTALL, VERIFY];

pub const QUEUED: &str = "sculta.queued";
pub const PROGRESS: &str = "sculta.progress";
pub const DONE: &str = "sculta.done";
pub const ERROR: &str = "sculta.error";
pub const CANCELLED: &str = "sculta.cancelled";
pub const EVENTS: [&str; 8] = [
    STATUS, QUEUED, PROGRESS, DONE, ERROR, CANCELLED, INSTALL, VERIFY,
];

const RELEASE_TAG: &str = "v0.4.7";
const RELEASE_BASE: &str = "https://github.com/wrong-nebula/sculta/releases/download/v0.4.7";
const MAX_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SIDECAR_BYTES: u64 = 64 * 1024;
const MAX_EXTRACTED_BINARY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;
const INSTALL_HTTP_TIMEOUT: Duration = Duration::from_secs(120);
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(60);

/// How long one job may run, start to terminal event.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// How long `sculta.status` waits for the handshake and tool list.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(8);
pub const MAX_CODE_BYTES: usize = 64 * 1024;
pub const MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
/// Enough for a tool result that inlines a base64 PNG at the 64 MiB output cap (~86 MiB) plus the
/// JSON envelope and text blocks. The MCP client is told this bound explicitly for Sculta.
const MAX_MCP_LINE_BYTES: u64 = 128 * 1024 * 1024;
/// A successful or failed status probe is reused briefly; concurrent probes of the same path share
/// one process.
const STATUS_CACHE_TTL: Duration = Duration::from_secs(5);
const CHILD_REAP_FIRST_WAIT: Duration = Duration::from_secs(2);
const CHILD_REAP_FORCE_WAIT: Duration = Duration::from_secs(3);
const STDERR_JOIN_WAIT: Duration = Duration::from_millis(300);
const MAX_JOB_ID_CHARS: usize = 100;
const MIN_SIZE: u32 = 128;
const MAX_SIZE: u32 = 2048;
const DEFAULT_SIZE: u32 = 512;
const DEFAULT_VIEW: &str = "quad";
pub const FORMATS: [&str; 3] = ["glb", "png", "svg"];
pub const VIEWS: [&str; 7] = ["quad", "front", "back", "right", "left", "top", "iso"];
const MCP_PROTOCOL: &str = "2024-11-05";
const REQUIRED_TOOLS: [&str; 4] = ["eval", "inspect", "tx", "export"];
const GLB_FILE: &str = "model.glb";
const PNG_FILE: &str = "preview.png";
const SVG_FILE: &str = "blueprint.svg";
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const MAX_STDERR_BYTES: usize = 16 * 1024;
const KEY_LEN: usize = 16;

/// Delivers an event to the views. Called from job threads and, for a refused command, from the
/// caller's thread, so it must not block.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// The honest error codes of the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    NotConfigured,
    NotExecutable,
    VersionMismatch,
    SandboxUnavailable,
    McpError,
    Timeout,
    Cancelled,
    InvalidOutput,
    ImportFailed,
    Busy,
    InvalidRequest,
    NoProjectFolder,
    JobDir,
    UnsupportedPlatform,
    DownloadFailed,
    ChecksumMismatch,
    InstallFailed,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotConfigured => "not-configured",
            Self::NotExecutable => "not-executable",
            Self::VersionMismatch => "version-mismatch",
            Self::SandboxUnavailable => "sandbox-unavailable",
            Self::McpError => "mcp-error",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::InvalidOutput => "invalid-output",
            Self::ImportFailed => "import-failed",
            Self::Busy => "busy",
            Self::InvalidRequest => "invalid-request",
            Self::NoProjectFolder => "no-project-folder",
            Self::JobDir => "job-dir",
            Self::UnsupportedPlatform => "unsupported-platform",
            Self::DownloadFailed => "download-failed",
            Self::ChecksumMismatch => "checksum-mismatch",
            Self::InstallFailed => "install-failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: Code,
    pub message: String,
}

impl Failure {
    fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn timeout_failure() -> Failure {
    Failure::new(Code::Timeout, "sculta-mcp did not finish in time")
}

fn cancelled() -> Failure {
    Failure::new(Code::Cancelled, "the Sculta job was cancelled")
}

/// `sculta.status` data. The object is empty; unknown fields are refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatusData {}

/// `sculta.install` data. The object is empty; unknown fields are refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallData {}

/// `sculta.verify` data. The object is empty; unknown fields are refused.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyData {}

/// `sculta.start` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartData {
    pub job_id: String,
    pub project_id: String,
    pub code: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub size: Option<u32>,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub formats: Option<Vec<String>>,
}

/// `sculta.cancel` data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelData {
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StartPlan {
    job_id: String,
    project_id: String,
    code: String,
    name: Option<String>,
    size: u32,
    view: String,
    formats: Vec<String>,
}

fn validate_start(data: StartData) -> Result<StartPlan, String> {
    let project_id = data.project_id.trim().to_owned();
    if project_id.is_empty() {
        return Err("projectId is required".into());
    }
    let job_id = data.job_id.trim().to_owned();
    if !valid_job_id(&job_id) {
        return Err(format!(
            "jobId must be 1 to {MAX_JOB_ID_CHARS} safe characters (letters, digits, '-', '_' or '.'), must not start or end with '.' and must not be a reserved device name"
        ));
    }
    if data.code.trim().is_empty() {
        return Err("code is required".into());
    }
    if data.code.len() > MAX_CODE_BYTES {
        return Err(format!(
            "code is too large: {} bytes; the limit is {MAX_CODE_BYTES} (64 KiB)",
            data.code.len()
        ));
    }
    let formats = match data.formats {
        None => vec!["glb".to_owned(), "png".to_owned()],
        Some(list) => {
            if list.is_empty() {
                return Err("formats must name at least one of: glb, png, svg".into());
            }
            let mut out: Vec<String> = Vec::new();
            for raw in list {
                let format = raw.trim().to_ascii_lowercase();
                if !FORMATS.contains(&format.as_str()) {
                    return Err(format!(
                        "unknown format {raw:?}; expected one of: glb, png, svg"
                    ));
                }
                if !out.iter().any(|existing| existing == &format) {
                    out.push(format);
                }
            }
            out
        }
    };
    let size = data.size.unwrap_or(DEFAULT_SIZE);
    if !(MIN_SIZE..=MAX_SIZE).contains(&size) {
        return Err(format!("size must be from {MIN_SIZE} to {MAX_SIZE}"));
    }
    let view = match data.view {
        None => DEFAULT_VIEW.to_owned(),
        Some(raw) => {
            let view = raw.trim().to_owned();
            if !VIEWS.contains(&view.as_str()) {
                return Err(format!("view must be one of: {}", VIEWS.join(", ")));
            }
            view
        }
    };
    let name = data
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Ok(StartPlan {
        job_id,
        project_id,
        code: data.code,
        name,
        size,
        view,
        formats,
    })
}

fn valid_job_id(job_id: &str) -> bool {
    if job_id.is_empty()
        || job_id.chars().count() > MAX_JOB_ID_CHARS
        || job_id == "."
        || job_id == ".."
        || job_id.starts_with('.')
        || job_id.ends_with('.')
        || !job_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
    {
        return false;
    }
    // Windows reserves these device names (with or without an extension) and rejects trailing
    // dots/spaces; refusing them everywhere keeps a job folder portable.
    let stem = job_id
        .split('.')
        .next()
        .unwrap_or(job_id)
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    if let Some(rest) = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
        && rest.len() == 1
        && matches!(rest.as_bytes()[0], b'1'..=b'9')
    {
        return false;
    }
    true
}

fn configured_path(settings: &Value) -> String {
    settings
        .get("scultaMcpPath")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Isolation {
    Bwrap,
    SandboxExec,
    Windows,
    Unsupported,
}

fn current_isolation() -> Isolation {
    if cfg!(target_os = "linux") {
        Isolation::Bwrap
    } else if cfg!(target_os = "macos") {
        Isolation::SandboxExec
    } else if cfg!(target_os = "windows") {
        Isolation::Windows
    } else {
        Isolation::Unsupported
    }
}

fn isolation_name(isolation: Isolation) -> &'static str {
    match isolation {
        Isolation::Bwrap => "bwrap",
        Isolation::SandboxExec => "sandbox-exec",
        Isolation::Windows => "appcontainer",
        Isolation::Unsupported => "unsupported",
    }
}

/// Real availability of the OS sandbox for Sculta. Every variant either confirms the mechanism
/// or returns an honest `sandbox-unavailable` message; there is no direct fallback.
fn isolation_unavailable(isolation: Isolation) -> Option<String> {
    match isolation {
        Isolation::Bwrap => crate::platform::process::bwrap_program().is_none().then(|| {
            "bwrap is required on Linux to isolate sculta-mcp and was not found".to_owned()
        }),
        Isolation::SandboxExec => crate::platform::sandbox::resolve_sandbox_exec()
            .is_none()
            .then(|| {
                "sandbox-exec is required on macOS to isolate sculta-mcp and was not found"
                    .to_owned()
            }),
        Isolation::Windows => crate::platform::sandbox::resolve_backend()
            .err()
            .map(|message| format!("Windows sandbox is unavailable for sculta-mcp: {message}")),
        Isolation::Unsupported => Some("Sculta is not supported on this platform".to_owned()),
    }
}

#[cfg(target_os = "windows")]
fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

fn binary_name(base: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{base}.exe")
    } else {
        base.to_owned()
    }
}

fn sculta_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("sculta")
}

fn bin_dir(data_dir: &Path) -> PathBuf {
    sculta_dir(data_dir).join("bin")
}

fn data_dir_binary(data_dir: &Path) -> PathBuf {
    bin_dir(data_dir).join(binary_name("sculta-mcp"))
}

/// Resolves an explicit `scultaMcpPath` (absolute, executable, `.exe` on Windows).
fn resolve_binary_candidate(path: &Path, text: &str) -> Result<PathBuf, Failure> {
    #[cfg(target_os = "windows")]
    if !is_exe(path) {
        return Err(Failure::new(
            Code::NotExecutable,
            "scultaMcpPath must name a .exe file on Windows",
        ));
    }
    let meta = fs::metadata(path).map_err(|error| {
        Failure::new(
            Code::NotExecutable,
            format!("sculta-mcp was not found at {text}: {error}"),
        )
    })?;
    if !meta.is_file() {
        return Err(Failure::new(
            Code::NotExecutable,
            format!("{text} is not a regular file"),
        ));
    }
    if !crate::platform::fs::is_executable(path) {
        return Err(Failure::new(
            Code::NotExecutable,
            format!("{text} is not executable"),
        ));
    }
    let resolved = fs::canonicalize(path).map_err(|error| {
        Failure::new(
            Code::NotExecutable,
            format!("cannot resolve {text}: {error}"),
        )
    })?;
    #[cfg(target_os = "windows")]
    if !is_exe(&resolved) {
        return Err(Failure::new(
            Code::NotExecutable,
            "scultaMcpPath must name a .exe file on Windows",
        ));
    }
    let meta = fs::metadata(&resolved).map_err(|error| {
        Failure::new(
            Code::NotExecutable,
            format!("cannot read {}: {error}", resolved.display()),
        )
    })?;
    if !meta.is_file() || !crate::platform::fs::is_executable(&resolved) {
        return Err(Failure::new(
            Code::NotExecutable,
            format!("{} is not an executable file", resolved.display()),
        ));
    }
    Ok(resolved)
}

fn resolve_binary(configured: &str) -> Result<PathBuf, Failure> {
    let text = configured.trim();
    if text.is_empty() {
        return Err(Failure::new(
            Code::NotConfigured,
            "scultaMcpPath is not configured in Settings",
        ));
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err(Failure::new(
            Code::NotExecutable,
            "scultaMcpPath must be an absolute path to sculta-mcp",
        ));
    }
    resolve_binary_candidate(path, text)
}

/// Resolution order: valid `scultaMcpPath` override, `<dataDir>/sculta/bin/sculta-mcp(.exe)` and
/// a PATH candidate. `path_candidate` is explicit so the order is pure and testable.
fn resolve_binary_with_sources(
    configured: &str,
    data_dir: &Path,
    path_candidate: Option<&Path>,
) -> Result<PathBuf, Failure> {
    let text = configured.trim();
    let mut first_failure: Option<Failure> = None;
    if !text.is_empty() {
        match resolve_binary(text) {
            Ok(binary) => return Ok(binary),
            Err(failure) => first_failure = Some(failure),
        }
    }
    let data_candidate = data_dir_binary(data_dir);
    if fs::symlink_metadata(&data_candidate).is_ok() {
        match resolve_binary_candidate(&data_candidate, &data_candidate.display().to_string()) {
            Ok(binary) => return Ok(binary),
            Err(failure) => {
                if first_failure.is_none() {
                    first_failure = Some(failure);
                }
            }
        }
    }
    if let Some(candidate) = path_candidate {
        match resolve_binary_candidate(candidate, &candidate.display().to_string()) {
            Ok(binary) => return Ok(binary),
            Err(failure) => {
                if first_failure.is_none() {
                    first_failure = Some(failure);
                }
            }
        }
    }
    match first_failure {
        Some(failure) => Err(failure),
        None => Err(Failure::new(
            Code::NotConfigured,
            format!(
                "Sculta was not found: set scultaMcpPath in Settings or install it (expected {})",
                data_candidate.display()
            ),
        )),
    }
}

fn resolve_binary_for(configured: &str, data_dir: &Path) -> Result<PathBuf, Failure> {
    let candidate = crate::platform::which::which(&binary_name("sculta-mcp"));
    resolve_binary_with_sources(configured, data_dir, candidate.as_deref())
}

fn status_json(
    configured: bool,
    binary_path: &str,
    available: bool,
    version: Option<&str>,
    code: Option<Code>,
    message: Option<String>,
) -> Value {
    let mut out = json!({
        "configured": configured,
        "available": available,
        "binaryPath": binary_path,
        "expectedVersion": EXPECTED_VERSION,
        "platform": std::env::consts::OS,
        "isolation": isolation_name(current_isolation()),
    });
    if let Some(version) = version {
        out["version"] = json!(version);
    }
    if let Some(code) = code {
        out["code"] = json!(code.as_str());
    }
    if let Some(message) = message {
        out["message"] = json!(message);
    }
    out
}

/// Per-field game-assets detection derived from the native `sculta.status` payload produced by
/// the OS-aware resolver and sandboxed handshake. No new resolver, download or unsandboxed run.
pub fn game_asset_detection(status: &Value) -> crate::runtime_env::ScultaGameAsset {
    let text = |key: &str| {
        status
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    crate::runtime_env::ScultaGameAsset {
        available: status
            .get("available")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        binary_path: text("binaryPath"),
        version: text("version"),
    }
}

fn status_cache_key(configured: &str, data_dir: &Path) -> String {
    format!("{configured}\0{}", data_dir.display())
}

fn probe_status(configured: &str, data_dir: &Path) -> Value {
    let binary = match resolve_binary_for(configured, data_dir) {
        Ok(binary) => binary,
        Err(failure) => {
            return status_json(
                false,
                "",
                false,
                None,
                Some(failure.code),
                Some(failure.message),
            );
        }
    };
    let binary_path = binary.display().to_string();
    let isolation = current_isolation();
    if let Some(message) = isolation_unavailable(isolation) {
        return status_json(
            true,
            &binary_path,
            false,
            None,
            Some(Code::SandboxUnavailable),
            Some(message),
        );
    }
    let (version, failure) = probe_mcp(&binary, isolation);
    match failure {
        Some(failure) => status_json(
            true,
            &binary_path,
            false,
            version.as_deref(),
            Some(failure.code),
            Some(failure.message),
        ),
        None => status_json(
            true,
            &binary_path,
            true,
            version.as_deref(),
            None,
            None,
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    TarGz,
    Zip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReleaseAsset {
    name: &'static str,
    kind: ArchiveKind,
}

fn select_asset(os: &str, arch: &str) -> Result<ReleaseAsset, Failure> {
    let (name, kind) = match (os, arch) {
        ("macos", "aarch64") => ("sculta-macos-aarch64.tar.gz", ArchiveKind::TarGz),
        ("macos", "x86_64") => ("sculta-macos-x86_64.tar.gz", ArchiveKind::TarGz),
        ("linux", "x86_64") => ("sculta-linux-x86_64-musl.tar.gz", ArchiveKind::TarGz),
        ("linux", "aarch64") => ("sculta-linux-aarch64-musl.tar.gz", ArchiveKind::TarGz),
        ("windows", "x86_64") => ("sculta-windows-x86_64.zip", ArchiveKind::Zip),
        _ => {
            return Err(Failure::new(
                Code::UnsupportedPlatform,
                format!("no official Sculta {RELEASE_TAG} binary is published for {os}/{arch}"),
            ));
        }
    };
    Ok(ReleaseAsset { name, kind })
}

fn release_asset_url(asset: &str) -> String {
    format!("{RELEASE_BASE}/{asset}")
}

fn release_sidecar_url(asset: &str) -> String {
    let stem = asset
        .strip_suffix(".tar.gz")
        .or_else(|| asset.strip_suffix(".zip"))
        .unwrap_or(asset);
    format!("{RELEASE_BASE}/{stem}.sha256")
}

fn normalized_sidecar_filename(raw: &str) -> &str {
    let raw = raw.strip_prefix('*').unwrap_or(raw);
    raw.rsplit(['/', '\\']).next().unwrap_or(raw)
}

/// Reads the `.sha256` sidecar and returns the hash of the listed file that matches
/// `asset_name`. Real sidecars list several archives (macOS app+server, Windows server first), so
/// the first hex token is not necessarily the application archive. Only when the sidecar has a
/// single valid line is that hash used as a fallback.
fn parse_sha256_sidecar_for(text: &str, asset_name: &str) -> Option<String> {
    let asset = normalized_sidecar_filename(asset_name.trim());
    let mut only_valid: Option<String> = None;
    let mut valid_lines = 0usize;
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(hash_token) = tokens.next() else {
            continue;
        };
        let hash_token = hash_token.strip_prefix('*').unwrap_or(hash_token);
        if hash_token.len() != 64 || !hash_token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let Some(name_token) = tokens.next() else {
            continue;
        };
        let hash = hash_token.to_ascii_lowercase();
        let listed = normalized_sidecar_filename(name_token);
        if listed == asset {
            return Some(hash);
        }
        valid_lines += 1;
        if valid_lines == 1 {
            only_valid = Some(hash);
        } else {
            only_valid = None;
        }
    }
    only_valid
}

fn verify_sha256_file(path: &Path, expected: &str) -> Result<String, Failure> {
    let actual = sha256_file(path).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot hash {}: {error}", path.display()),
        )
    })?;
    if !actual.eq_ignore_ascii_case(expected) {
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("the archive");
        return Err(Failure::new(
            Code::ChecksumMismatch,
            format!(
                "SHA-256 mismatch for {name}: expected {expected}, downloaded {actual}; nothing was installed"
            ),
        ));
    }
    Ok(actual)
}

fn release_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(MAX_REDIRECTS)
        .timeout_global(Some(INSTALL_HTTP_TIMEOUT))
        .build()
        .into()
}

fn download_error(url: &str, error: ureq::Error) -> Failure {
    let message = match error {
        ureq::Error::Timeout(_) => {
            format!("{url} did not answer within {} s", INSTALL_HTTP_TIMEOUT.as_secs())
        }
        other => format!("cannot download {url}: {other}"),
    };
    Failure::new(Code::DownloadFailed, message)
}

fn read_url_bytes(url: &str, limit: u64) -> Result<Vec<u8>, Failure> {
    let agent = release_agent();
    let response = agent
        .get(url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|error| download_error(url, error))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(Failure::new(
            Code::DownloadFailed,
            format!("{url} answered HTTP {status}"),
        ));
    }
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            Failure::new(Code::DownloadFailed, format!("cannot read {url}: {error}"))
        })?;
    if bytes.len() as u64 > limit {
        return Err(Failure::new(
            Code::DownloadFailed,
            format!("{url} exceeds the {limit} byte download limit"),
        ));
    }
    if bytes.is_empty() {
        return Err(Failure::new(
            Code::DownloadFailed,
            format!("{url} returned an empty body"),
        ));
    }
    Ok(bytes)
}

fn download_archive(url: &str, dest: &Path) -> Result<(), Failure> {
    let bytes = read_url_bytes(url, MAX_ARCHIVE_BYTES)?;
    let mut file = crate::platform::fs::create_new_private_file(dest).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot create {}: {error}", dest.display()),
        )
    })?;
    if let Err(error) = file.write_all(&bytes) {
        let _ = fs::remove_file(dest);
        return Err(Failure::new(
            Code::DownloadFailed,
            format!("cannot write {url} to {}: {error}", dest.display()),
        ));
    }
    if let Err(error) = file.sync_all() {
        let _ = fs::remove_file(dest);
        return Err(Failure::new(
            Code::InstallFailed,
            format!("cannot flush {}: {error}", dest.display()),
        ));
    }
    Ok(())
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), Failure> {
    let archive_text = archive.to_string_lossy().into_owned();
    let dest_text = dest.to_string_lossy().into_owned();
    let (ok, text) = crate::wave4::run_capture(
        "tar",
        &["-xzf", archive_text.as_str(), "-C", dest_text.as_str()],
        EXTRACT_TIMEOUT,
    )
    .map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot run tar to extract the Sculta archive: {error}"),
        )
    })?;
    if !ok {
        let detail = crate::wave4::cap(text.trim(), 400);
        return Err(Failure::new(
            Code::InstallFailed,
            if detail.is_empty() {
                "tar could not extract the Sculta archive".into()
            } else {
                format!("tar could not extract the Sculta archive: {detail}")
            },
        ));
    }
    Ok(())
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), Failure> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
            ps_quote(&archive.to_string_lossy()),
            ps_quote(&dest.to_string_lossy())
        );
        let (ok, text) = crate::wave4::run_capture(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", script.as_str()],
            EXTRACT_TIMEOUT,
        )
        .map_err(|error| {
            Failure::new(
                Code::InstallFailed,
                format!("cannot run PowerShell Expand-Archive: {error}"),
            )
        })?;
        if !ok {
            let detail = crate::wave4::cap(text.trim(), 400);
            return Err(Failure::new(
                Code::InstallFailed,
                if detail.is_empty() {
                    "PowerShell could not extract the Sculta archive".into()
                } else {
                    format!("PowerShell could not extract the Sculta archive: {detail}")
                },
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (archive, dest);
        Err(Failure::new(
            Code::UnsupportedPlatform,
            "zip extraction requires PowerShell on Windows",
        ))
    }
}

fn find_binary_in(dir: &Path, file_name: &str, depth: usize) -> Option<PathBuf> {
    if depth > 7 {
        return None;
    }
    let mut entries: Vec<_> = fs::read_dir(dir).ok()?.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if meta.is_file() && name.as_os_str() == OsStr::new(file_name) {
            return Some(path);
        }
        if meta.is_dir()
            && let Some(found) = find_binary_in(&path, file_name, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn validate_extracted_binary(path: &Path, root: &Path, label: &str) -> Result<PathBuf, Failure> {
    let meta = fs::symlink_metadata(path).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot read the extracted {label}: {error}"),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Failure::new(
            Code::InstallFailed,
            format!("the extracted {label} is not a regular file"),
        ));
    }
    if meta.len() == 0 || meta.len() > MAX_EXTRACTED_BINARY_BYTES {
        return Err(Failure::new(
            Code::InstallFailed,
            format!(
                "the extracted {label} has an invalid size ({} bytes)",
                meta.len()
            ),
        ));
    }
    let resolved = fs::canonicalize(path).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot resolve the extracted {label}: {error}"),
        )
    })?;
    if !resolved.starts_with(root) {
        return Err(Failure::new(
            Code::InstallFailed,
            format!("the extracted {label} resolves outside the install folder"),
        ));
    }
    Ok(resolved)
}

fn ensure_plain_dir(path: &Path, code: Code, label: &str) -> Result<(), Failure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(Failure::new(
            code,
            format!("{label} {} is not a plain folder", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            crate::platform::fs::create_dir_all_private(path).map_err(|error| {
                Failure::new(
                    code,
                    format!("cannot create {label} {}: {error}", path.display()),
                )
            })?;
            let _ = crate::platform::fs::set_private_dir_mode(path);
            Ok(())
        }
        Err(error) => Err(Failure::new(
            code,
            format!("cannot read {label} {}: {error}", path.display()),
        )),
    }
}

fn install_file(src: &Path, dest: &Path) -> Result<(), Failure> {
    let name = dest
        .file_name()
        .unwrap_or_else(|| OsStr::new("sculta"))
        .to_string_lossy();
    let staged = dest.with_file_name(format!(
        ".{name}.{}.part",
        uuid::Uuid::new_v4().simple()
    ));
    if let Err(error) = fs::copy(src, &staged) {
        let _ = fs::remove_file(&staged);
        return Err(Failure::new(
            Code::InstallFailed,
            format!(
                "cannot copy {} into {}: {error}",
                src.display(),
                dest.display()
            ),
        ));
    }
    if let Err(error) = crate::platform::fs::set_file_mode(&staged, 0o755) {
        let _ = fs::remove_file(&staged);
        return Err(Failure::new(
            Code::InstallFailed,
            format!("cannot make {} executable: {error}", dest.display()),
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(dest)
        && meta.is_dir()
    {
        let _ = fs::remove_file(&staged);
        return Err(Failure::new(
            Code::InstallFailed,
            format!("{} is a folder", dest.display()),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&staged, dest).map_err(|error| {
        let _ = fs::remove_file(&staged);
        Failure::new(
            Code::InstallFailed,
            format!("cannot install {}: {error}", dest.display()),
        )
    })?;
    Ok(())
}

struct InstallOutcome {
    asset: &'static str,
    sha256: String,
    binary_path: PathBuf,
    version: &'static str,
}

struct InstallFailure {
    failure: Failure,
    asset: Option<&'static str>,
}

impl InstallFailure {
    fn plain(failure: Failure) -> Self {
        Self {
            failure,
            asset: None,
        }
    }
}

fn write_install_manifest(
    data_dir: &Path,
    outcome: &InstallOutcome,
    sculta_path: &Path,
) -> Result<(), Failure> {
    let manifest_path = sculta_dir(data_dir).join("install.json");
    let value = json!({
        "version": outcome.version,
        "asset": outcome.asset,
        "sha256": outcome.sha256,
        "releaseTag": RELEASE_TAG,
        "sourceUrl": release_asset_url(outcome.asset),
        "binaryPath": outcome.binary_path.display().to_string(),
        "scultaPath": sculta_path.display().to_string(),
        "binDir": bin_dir(data_dir).display().to_string(),
        "installedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot encode the Sculta manifest: {error}"),
        )
    })?;
    crate::platform::fs::write_atomic(&manifest_path, &bytes).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot write {}: {error}", manifest_path.display()),
        )
    })
}

fn perform_install_for(
    data_dir: &Path,
    asset: ReleaseAsset,
) -> Result<InstallOutcome, Failure> {
    let sculta_folder = sculta_dir(data_dir);
    ensure_plain_dir(&sculta_folder, Code::InstallFailed, "Sculta folder")?;
    let temp = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(&sculta_folder)
        .map_err(|error| {
            Failure::new(
                Code::InstallFailed,
                format!(
                    "cannot create the Sculta install folder in {}: {error}",
                    sculta_folder.display()
                ),
            )
        })?;
    let archive_path = temp.path().join(asset.name);
    let sidecar_url = release_sidecar_url(asset.name);
    let sidecar_bytes = read_url_bytes(&sidecar_url, MAX_SIDECAR_BYTES)?;
    let sidecar_text = String::from_utf8_lossy(&sidecar_bytes).into_owned();
    let sidecar_path = temp.path().join(format!("{}.sha256", asset.name));
    let _ = fs::write(&sidecar_path, sidecar_text.as_bytes());
    let expected = parse_sha256_sidecar_for(&sidecar_text, asset.name).ok_or_else(|| {
        Failure::new(
            Code::ChecksumMismatch,
            format!(
                "the official .sha256 sidecar for {} is malformed or does not list it; nothing was installed",
                asset.name
            ),
        )
    })?;
    let asset_url = release_asset_url(asset.name);
    download_archive(&asset_url, &archive_path)?;
    let sha256 = verify_sha256_file(&archive_path, &expected)?;
    let extract_dir = temp.path().join("extract");
    fs::create_dir(&extract_dir).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot create the extraction folder: {error}"),
        )
    })?;
    match asset.kind {
        ArchiveKind::TarGz => extract_tar_gz(&archive_path, &extract_dir)?,
        ArchiveKind::Zip => extract_zip(&archive_path, &extract_dir)?,
    }
    let extract_root = fs::canonicalize(&extract_dir).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot resolve the extraction folder: {error}"),
        )
    })?;
    let mcp_name = binary_name("sculta-mcp");
    let sculta_name = binary_name("sculta");
    let mcp_found = find_binary_in(&extract_root, &mcp_name, 0).ok_or_else(|| {
        Failure::new(
            Code::InstallFailed,
            format!("the Sculta archive does not contain {mcp_name}"),
        )
    })?;
    let sculta_found = find_binary_in(&extract_root, &sculta_name, 0).ok_or_else(|| {
        Failure::new(
            Code::InstallFailed,
            format!("the Sculta archive does not contain {sculta_name}"),
        )
    })?;
    let mcp_src = validate_extracted_binary(&mcp_found, &extract_root, &mcp_name)?;
    let sculta_src = validate_extracted_binary(&sculta_found, &extract_root, &sculta_name)?;
    crate::platform::fs::set_file_mode(&mcp_src, 0o755).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot make {mcp_name} executable: {error}"),
        )
    })?;
    crate::platform::fs::set_file_mode(&sculta_src, 0o755).map_err(|error| {
        Failure::new(
            Code::InstallFailed,
            format!("cannot make {sculta_name} executable: {error}"),
        )
    })?;
    let bin_folder = bin_dir(data_dir);
    ensure_plain_dir(&bin_folder, Code::InstallFailed, "Sculta bin folder")?;
    let mcp_dest = bin_folder.join(&mcp_name);
    let sculta_dest = bin_folder.join(&sculta_name);
    install_file(&mcp_src, &mcp_dest)?;
    install_file(&sculta_src, &sculta_dest)?;
    let mcp_installed = fs::canonicalize(&mcp_dest).unwrap_or(mcp_dest);
    let sculta_installed = fs::canonicalize(&sculta_dest).unwrap_or(sculta_dest);
    let outcome = InstallOutcome {
        asset: asset.name,
        sha256,
        binary_path: mcp_installed,
        version: EXPECTED_VERSION,
    };
    write_install_manifest(data_dir, &outcome, &sculta_installed)?;
    Ok(outcome)
}

fn perform_install(data_dir: &Path) -> Result<InstallOutcome, InstallFailure> {
    let asset = select_asset(std::env::consts::OS, std::env::consts::ARCH)
        .map_err(InstallFailure::plain)?;
    perform_install_for(data_dir, asset).map_err(|failure| InstallFailure {
        failure,
        asset: Some(asset.name),
    })
}

fn install_success_event(outcome: &InstallOutcome) -> Value {
    json!({
        "ok": true,
        "asset": outcome.asset,
        "sha256": outcome.sha256,
        "binaryPath": outcome.binary_path.display().to_string(),
        "version": outcome.version,
    })
}

fn install_failure_event(code: Code, message: String, asset: Option<&str>) -> Value {
    let mut out = json!({
        "ok": false,
        "code": code.as_str(),
        "message": message,
    });
    if let Some(asset) = asset {
        out["asset"] = json!(asset);
    }
    out
}

fn verify_event(status: &Value) -> Value {
    let ok = status
        .get("available")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut out = json!({
        "ok": ok,
        "isolation": status.get("isolation").cloned().unwrap_or(Value::Null),
    });
    if let Some(path) = status
        .get("binaryPath")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
    {
        out["binaryPath"] = json!(path);
    }
    if let Some(version) = status.get("version")
        && !version.is_null()
    {
        out["version"] = version.clone();
    }
    if let Some(code) = status
        .get("code")
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
    {
        out["code"] = json!(code);
    }
    if let Some(message) = status
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
    {
        out["message"] = json!(message);
    }
    out
}

fn verify_failure_event(code: Code, message: String) -> Value {
    json!({
        "ok": false,
        "code": code.as_str(),
        "message": message,
        "isolation": isolation_name(current_isolation()),
    })
}

fn probe_mcp(binary: &Path, isolation: Isolation) -> (Option<String>, Option<Failure>) {
    let temp = match tempfile::Builder::new()
        .prefix("ada-sculta-status-")
        .tempdir()
    {
        Ok(temp) => temp,
        Err(error) => {
            return (
                None,
                Some(Failure::new(
                    Code::McpError,
                    format!("cannot create a temporary folder: {error}"),
                )),
            );
        }
    };
    let job_dir = match fs::canonicalize(temp.path()) {
        Ok(path) => path,
        Err(error) => {
            return (
                None,
                Some(Failure::new(
                    Code::McpError,
                    format!("cannot resolve the temporary folder: {error}"),
                )),
            );
        }
    };
    let log = job_dir.join("sculta-mcp.jsonl");
    let args = mcp_args(&job_dir, &log);
    let control = Arc::new(JobControl::default());
    let deadline = Instant::now() + STATUS_TIMEOUT;
    control.set_deadline(deadline);
    let _watchdog = Watchdog::start(deadline, control.clone());
    let (mut process, stdin, stdout) =
        match spawn_process(binary, &job_dir, &args, isolation, control.clone()) {
            Ok(spawned) => spawned,
            Err(failure) => return (None, Some(failure)),
        };
    let client = Client::with_max_line_bytes(
        stdout,
        stdin,
        Arc::new(|_, _| {}),
        MAX_MCP_LINE_BYTES,
    );
    let mut version: Option<String> = None;
    let result = (|| -> Result<(), Failure> {
        let timeout = remaining(deadline)?;
        let info = match client.initialize_protocol(MCP_PROTOCOL, timeout) {
            Ok(info) => info,
            Err(error) => return Err(map_mcp_error(error, &control, &mut process)),
        };
        if !info.version.is_empty() {
            version = Some(info.version.clone());
        }
        if control.is_cancelled() {
            return Err(cancelled());
        }
        if control.timed_out() {
            return Err(timeout_failure());
        }
        if info.protocol_version != MCP_PROTOCOL {
            return Err(protocol_mismatch(&info.protocol_version));
        }
        if info.version != EXPECTED_VERSION {
            return Err(version_mismatch(&info.version));
        }
        let tools = match client.list_tools_until(deadline) {
            Ok(tools) => tools,
            Err(error) => return Err(map_mcp_error(error, &control, &mut process)),
        };
        check_tools(&tools)?;
        Ok(())
    })();
    drop(client);
    process.stop();
    match result {
        Ok(()) => (version, None),
        Err(failure) => (version, Some(failure)),
    }
}

fn protocol_mismatch(found: &str) -> Failure {
    Failure::new(
        Code::McpError,
        format!(
            "sculta-mcp speaks protocol {}, but ADA requires {MCP_PROTOCOL}",
            if found.is_empty() { "with no revision" } else { found }
        ),
    )
}

fn version_mismatch(found: &str) -> Failure {
    let found = if found.is_empty() {
        "with no version".to_owned()
    } else {
        format!("version {found}")
    };
    Failure::new(
        Code::VersionMismatch,
        format!("sculta-mcp replied {found}, but version {EXPECTED_VERSION} is required"),
    )
}

fn check_tools(tools: &[mcp_client::Tool]) -> Result<(), Failure> {
    let names: HashSet<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    let missing: Vec<&str> = REQUIRED_TOOLS
        .iter()
        .copied()
        .filter(|name| !names.contains(name))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Failure::new(
            Code::McpError,
            format!("sculta-mcp is missing tools: {}", missing.join(", ")),
        ))
    }
}

fn mcp_args(job_dir: &Path, log: &Path) -> Vec<OsString> {
    vec![
        OsString::from("--root"),
        job_dir.as_os_str().to_os_string(),
        OsString::from("--log"),
        log.as_os_str().to_os_string(),
    ]
}

fn build_command(
    binary: &Path,
    job_dir: &Path,
    args: &[OsString],
    isolation: Isolation,
) -> Result<crate::platform::sandbox::SandboxPlan, Failure> {
    match isolation {
        Isolation::Bwrap => {
            let command = build_bwrap_command(binary, job_dir, args)?;
            Ok(crate::platform::sandbox::SandboxPlan {
                command,
                profile: None,
            })
        }
        Isolation::SandboxExec => {
            let sandbox_exec = crate::platform::sandbox::resolve_sandbox_exec().ok_or_else(|| {
                Failure::new(
                    Code::SandboxUnavailable,
                    "sandbox-exec is required on macOS to isolate sculta-mcp and was not found",
                )
            })?;
            let mut extra_read_only = vec![binary.to_path_buf()];
            if let Some(parent) = binary.parent() {
                extra_read_only.push(parent.to_path_buf());
            }
            let spec_args: Vec<String> = args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let spec = crate::platform::sandbox::SandboxSpec {
                kind: crate::platform::sandbox::ProfileKind::Sculta,
                root: job_dir.to_path_buf(),
                root_writable: true,
                run_home: job_dir.to_path_buf(),
                readonly_source: None,
                network: false,
                extra_read_only,
                extra_write: Vec::new(),
                executable: binary.to_path_buf(),
                args: spec_args,
                host_home: crate::platform::dirs::home_dir(),
            };
            let plan =
                crate::platform::sandbox::sandbox_exec_plan(&spec, &sandbox_exec).map_err(|_| {
                    Failure::new(
                        Code::SandboxUnavailable,
                        "cannot create the sandbox profile for sculta-mcp",
                    )
                })?;
            Ok(finish_sandbox_exec_plan(plan, job_dir))
        }
        Isolation::Windows => {
            let resolved = crate::platform::sandbox::resolve_backend().map_err(|message| {
                Failure::new(Code::SandboxUnavailable, message)
            })?;
            let mut extra_read_only = vec![binary.to_path_buf()];
            if let Some(parent) = binary.parent() {
                extra_read_only.push(parent.to_path_buf());
            }
            let spec_args: Vec<String> = args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let spec = crate::platform::sandbox::SandboxSpec {
                kind: crate::platform::sandbox::ProfileKind::Sculta,
                root: job_dir.to_path_buf(),
                root_writable: true,
                run_home: job_dir.to_path_buf(),
                readonly_source: None,
                network: false,
                extra_read_only,
                extra_write: Vec::new(),
                executable: binary.to_path_buf(),
                args: spec_args,
                host_home: crate::platform::dirs::home_dir(),
            };
            let mut command = crate::platform::sandbox::SandboxCommand::new(binary);
            command
                .args(args)
                .current_dir(job_dir)
                .env_clear()
                .env("PATH", crate::platform::sandbox::default_path(crate::platform::dirs::TargetOs::current()))
                .env("HOME", job_dir)
                .env("LANG", "C.UTF-8");
            for (key, value) in
                crate::platform::sandbox::windows_runtime_env(job_dir, job_dir)
            {
                command.env(key, value);
            }
            command.confine_windows(&spec, &resolved).map_err(|message| {
                Failure::new(Code::SandboxUnavailable, message)
            })?;
            Ok(crate::platform::sandbox::SandboxPlan {
                command,
                profile: None,
            })
        }
        Isolation::Unsupported => Err(Failure::new(
            Code::SandboxUnavailable,
            "Sculta is not supported on this platform",
        )),
    }
}

fn finish_sandbox_exec_plan(
    mut plan: crate::platform::sandbox::SandboxPlan,
    job_dir: &Path,
) -> crate::platform::sandbox::SandboxPlan {
    plan.command.new_process_group();
    plan.command
        .current_dir(job_dir)
        .env_clear()
        .env(
            "PATH",
            crate::platform::sandbox::default_path(crate::platform::dirs::TargetOs::current()),
        )
        .env("HOME", job_dir)
        .env("TMPDIR", job_dir)
        .env("LANG", "C.UTF-8");
    plan
}

fn build_bwrap_command(
    binary: &Path,
    job_dir: &Path,
    args: &[OsString],
) -> Result<crate::platform::sandbox::SandboxCommand, Failure> {
    let bwrap = crate::platform::process::bwrap_program().ok_or_else(|| {
        Failure::new(
            Code::SandboxUnavailable,
            "bwrap is required on Linux to isolate sculta-mcp and was not found",
        )
    })?;
    let mut command = crate::platform::sandbox::SandboxCommand::new(bwrap);
    command.new_process_group();
    command
        .current_dir(job_dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", job_dir)
        .env("TMPDIR", job_dir)
        .env("LANG", "C.UTF-8");
    let mut sandbox: Vec<OsString> = [
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-net",
        "--die-with-parent",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    for path in [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/etc/ld.so.cache",
        "/etc/alternatives",
    ] {
        if Path::new(path).exists() {
            sandbox.push(OsString::from("--ro-bind"));
            sandbox.push(OsString::from(path));
            sandbox.push(OsString::from(path));
        }
    }
    let mount_dir = Path::new("/opt/ada-sculta");
    let mount_binary = mount_dir.join("sculta-mcp");
    sandbox.push(OsString::from("--dir"));
    sandbox.push(mount_dir.as_os_str().to_os_string());
    sandbox.push(OsString::from("--ro-bind"));
    sandbox.push(binary.as_os_str().to_os_string());
    sandbox.push(mount_binary.as_os_str().to_os_string());
    sandbox.push(OsString::from("--bind"));
    sandbox.push(job_dir.as_os_str().to_os_string());
    sandbox.push(job_dir.as_os_str().to_os_string());
    sandbox.push(OsString::from("--chdir"));
    sandbox.push(job_dir.as_os_str().to_os_string());
    sandbox.push(OsString::from("--"));
    sandbox.push(mount_binary.as_os_str().to_os_string());
    sandbox.extend(args.iter().cloned());
    command.args(sandbox);
    Ok(command)
}

#[derive(Default)]
struct InnerState {
    cancelled: bool,
    timed_out: bool,
    terminal: bool,
    deadline: Option<Instant>,
    pid: Option<u32>,
}

struct JobControl {
    inner: Mutex<InnerState>,
    /// Serializes kill against reaping without ever making the UI thread wait for the kill
    /// syscall (`taskkill` on Windows): the UI only takes `inner`, while `kill_pid` and `try_reap`
    /// take `kill_guard` first and `inner` second.
    kill_guard: Mutex<()>,
}

impl Default for JobControl {
    fn default() -> Self {
        Self {
            inner: Mutex::new(InnerState::default()),
            kill_guard: Mutex::new(()),
        }
    }
}

enum TerminalKind {
    Done,
    Cancelled,
    Failed(Failure),
}

impl JobControl {
    fn lock(&self) -> MutexGuard<'_, InnerState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    fn timed_out(&self) -> bool {
        self.lock().timed_out
    }

    fn set_deadline(&self, deadline: Instant) {
        self.lock().deadline = Some(deadline);
    }

    fn attach(&self, pid: u32) {
        let kill = {
            let mut inner = self.lock();
            inner.pid = Some(pid);
            inner.cancelled || inner.timed_out
        };
        if kill {
            self.kill_pid();
        }
    }

    fn detach(&self, pid: u32) {
        let mut inner = self.lock();
        if inner.pid == Some(pid) {
            inner.pid = None;
        }
    }

    /// Kills the current process group: reads the PID under `inner` (and releases it), then runs
    /// the kill while holding only `kill_guard`. The UI thread never takes `kill_guard`, so a slow
    /// Windows `taskkill` cannot block cancellation or cleanup.
    fn kill_pid(&self) {
        let _kill = self
            .kill_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pid = self.lock().pid;
        if let Some(pid) = pid {
            crate::platform::process::kill_process_group(pid);
        }
    }

    /// Non-blocking reaping serialized with kills through `kill_guard`: the PID is cleared under
    /// `inner` before the guard is released, so cancel can never kill a PID already reaped.
    fn try_reap(
        &self,
        child: &mut crate::platform::sandbox::SandboxChild,
        pid: u32,
    ) -> io::Result<Option<crate::platform::sandbox::SandboxExitStatus>> {
        let _kill = self
            .kill_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut inner = self.lock();
        let result = child.try_wait();
        if matches!(result, Ok(Some(_))) && inner.pid == Some(pid) {
            inner.pid = None;
        }
        result
    }

    /// The independent deadline watchdog: marks timeout and kills the group; it does not depend on
    /// the child reading its stdin.
    fn timeout(&self) {
        let kill = {
            let mut inner = self.lock();
            if inner.terminal {
                return;
            }
            inner.timed_out = true;
            inner.pid.is_some()
        };
        if kill {
            self.kill_pid();
        }
    }

    /// The single owner of the terminal decision. It serializes cancellation/timeout against the
    /// worker's done/error result and returns `None` if a terminal was already committed.
    fn commit_terminal(&self, failure: Option<&Failure>) -> Option<TerminalKind> {
        let mut inner = self.lock();
        if inner.terminal {
            return None;
        }
        let expired = inner.timed_out
            || inner
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline);
        let kind = if inner.cancelled {
            TerminalKind::Cancelled
        } else if expired {
            TerminalKind::Failed(timeout_failure())
        } else {
            match failure {
                None => TerminalKind::Done,
                Some(failure) if failure.code == Code::Cancelled => TerminalKind::Cancelled,
                Some(failure) => TerminalKind::Failed(failure.clone()),
            }
        };
        inner.terminal = true;
        inner.pid = None;
        Some(kind)
    }
}

/// Marks cancellation without blocking the caller (Windows `taskkill` runs on a helper thread).
fn request_cancel(control: &Arc<JobControl>) {
    let has_pid = {
        let mut inner = control.lock();
        if inner.terminal {
            return;
        }
        inner.cancelled = true;
        inner.pid.is_some()
    };
    if has_pid {
        let control = control.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("ada-sculta-cancel".into())
            .spawn(move || control.kill_pid())
        {
            eprintln!("ADA: cannot start the Sculta cancel thread: {error}");
        }
    }
}

struct Watchdog {
    stop: Option<mpsc::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Watchdog {
    fn start(deadline: Instant, control: Arc<JobControl>) -> Self {
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("ada-sculta-watchdog".into())
            .spawn(move || {
                let now = Instant::now();
                if deadline <= now {
                    control.timeout();
                    return;
                }
                if let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(deadline - now) {
                    control.timeout();
                }
            })
            .ok();
        Self {
            stop: Some(tx),
            handle,
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.handle.take() {
            let started = Instant::now();
            while !handle.is_finished() && started.elapsed() < Duration::from_millis(200) {
                std::thread::sleep(Duration::from_millis(2));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

struct Process {
    child: crate::platform::sandbox::SandboxChild,
    pid: u32,
    stderr_buffer: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    stopped: bool,
    isolation: Isolation,
    control: Arc<JobControl>,
    _profile: Option<tempfile::NamedTempFile>,
}

impl Process {
    fn wait_reap(&mut self, pid: u32, limit: Duration) -> bool {
        let started = Instant::now();
        loop {
            match self.control.try_reap(&mut self.child, pid) {
                Ok(Some(_)) => return true,
                Ok(None) => {
                    if started.elapsed() >= limit {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    self.control.detach(pid);
                    return true;
                }
            }
        }
    }

    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        let pid = self.pid;
        self.control.kill_pid();
        let mut reaped = self.wait_reap(pid, CHILD_REAP_FIRST_WAIT);
        if !reaped {
            self.control.kill_pid();
            reaped = self.wait_reap(pid, CHILD_REAP_FORCE_WAIT);
        }
        if !reaped {
            self.control.detach(pid);
            eprintln!("ADA: sculta-mcp process {pid} did not exit after kill");
        }
        if let Some(handle) = self.stderr_thread.take() {
            let started = Instant::now();
            while !handle.is_finished() && started.elapsed() < STDERR_JOIN_WAIT {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }

    fn stderr_tail(&self) -> String {
        let text = match self.stderr_buffer.lock() {
            Ok(guard) => String::from_utf8_lossy(&guard).into_owned(),
            Err(poisoned) => String::from_utf8_lossy(&poisoned.into_inner()).into_owned(),
        };
        tail(text.trim(), 600)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

fn drain_stderr(mut stderr: impl Read, buffer: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0u8; 4096];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let mut guard = buffer.lock().unwrap_or_else(PoisonError::into_inner);
                let room = MAX_STDERR_BYTES.saturating_sub(guard.len());
                if room > 0 {
                    let take = room.min(read);
                    guard.extend_from_slice(&chunk[..take]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn spawn_process(
    binary: &Path,
    job_dir: &Path,
    args: &[OsString],
    isolation: Isolation,
    control: Arc<JobControl>,
) -> Result<(Process, crate::platform::sandbox::SandboxStdin, crate::platform::sandbox::SandboxStdout), Failure> {
    let plan = build_command(binary, job_dir, args, isolation)?;
    let profile = plan.profile;
    let mut command = plan.command;
    // Safety net for every OS branch (including sandbox-exec on macOS): the job/group must be
    // killable by watchdog, cancel, timeout and Drop.
    command.new_process_group();
    command
        .stdin(crate::platform::sandbox::SandboxStdio::Piped)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped);
    let child = command.spawn().map_err(|error| {
        let message = match isolation {
            Isolation::Bwrap => format!("bwrap sandbox failed to start: {error}"),
            Isolation::SandboxExec => format!("sandbox-exec sandbox failed to start: {error}"),
            Isolation::Windows => format!("Windows sandbox failed to start: {error}"),
            Isolation::Unsupported => format!("sculta-mcp sandbox is unavailable: {error}"),
        };
        Failure::new(Code::SandboxUnavailable, message)
    })?;
    let pid = child.id();
    control.attach(pid);
    let stderr_buffer = Arc::new(Mutex::new(Vec::new()));
    let mut process = Process {
        child,
        pid,
        stderr_buffer: stderr_buffer.clone(),
        stderr_thread: None,
        stopped: false,
        isolation,
        control: control.clone(),
        _profile: profile,
    };
    let stdin = process
        .child
        .stdin
        .take()
        .ok_or_else(|| Failure::new(Code::McpError, "sculta-mcp has no stdin pipe"))?;
    let stdout = process
        .child
        .stdout
        .take()
        .ok_or_else(|| Failure::new(Code::McpError, "sculta-mcp has no stdout pipe"))?;
    let stderr = process
        .child
        .stderr
        .take()
        .ok_or_else(|| Failure::new(Code::McpError, "sculta-mcp has no stderr pipe"))?;
    let thread_buffer = stderr_buffer.clone();
    process.stderr_thread = Some(
        std::thread::Builder::new()
            .name("ada-sculta-stderr".into())
            .spawn(move || drain_stderr(stderr, thread_buffer))
            .map_err(|error| {
                Failure::new(
                    Code::McpError,
                    format!("cannot start the sculta-mcp stderr reader: {error}"),
                )
            })?,
    );
    Ok((process, stdin, stdout))
}

fn remaining(deadline: Instant) -> Result<Duration, Failure> {
    let now = Instant::now();
    if now >= deadline {
        Err(timeout_failure())
    } else {
        Ok(deadline - now)
    }
}

fn sandbox_stderr_failure(isolation: Isolation, stderr: &str) -> Option<Failure> {
    match isolation {
        Isolation::Bwrap if stderr.starts_with("bwrap:") => Some(Failure::new(
            Code::SandboxUnavailable,
            format!("bwrap sandbox failed: {}", truncate(stderr, 600)),
        )),
        Isolation::SandboxExec
            if crate::platform::sandbox::stderr_indicates_sandbox_failure(
                stderr,
                crate::platform::sandbox::SandboxBackend::SandboxExec,
            ) =>
        {
            Some(Failure::new(
                Code::SandboxUnavailable,
                format!("sandbox-exec sandbox failed: {}", truncate(stderr, 600)),
            ))
        }
        Isolation::Windows
            if crate::platform::sandbox::stderr_indicates_sandbox_failure(
                stderr,
                crate::platform::sandbox::SandboxBackend::Windows,
            ) =>
        {
            Some(Failure::new(
                Code::SandboxUnavailable,
                format!("Windows sandbox failed: {}", truncate(stderr, 600)),
            ))
        }
        _ => None,
    }
}

fn map_mcp_error(
    error: mcp_client::Error,
    control: &Arc<JobControl>,
    process: &mut Process,
) -> Failure {
    if control.is_cancelled() {
        return cancelled();
    }
    if control.timed_out() {
        return timeout_failure();
    }
    match error {
        mcp_client::Error::Timeout { millis, .. } => Failure::new(
            Code::Timeout,
            format!("sculta-mcp did not answer within {millis} ms"),
        ),
        mcp_client::Error::Closed => {
            process.stop();
            let stderr = process.stderr_tail();
            if let Some(failure) = sandbox_stderr_failure(process.isolation, &stderr) {
                return failure;
            }
            let message = if stderr.is_empty() {
                "the sculta-mcp server closed the connection".to_owned()
            } else {
                format!("the sculta-mcp server closed the connection: {stderr}")
            };
            Failure::new(Code::McpError, message)
        }
        mcp_client::Error::Rpc { code, message } => Failure::new(
            Code::McpError,
            format!("sculta-mcp error {code}: {}", truncate(&message, 600)),
        ),
        mcp_client::Error::Protocol(message) => Failure::new(
            Code::McpError,
            format!("invalid sculta-mcp response: {}", truncate(&message, 600)),
        ),
        mcp_client::Error::Write(message) => Failure::new(
            Code::McpError,
            format!("cannot write to sculta-mcp: {}", truncate(&message, 600)),
        ),
    }
}

fn call_tool_checked(
    client: &Client,
    tool: &str,
    args: Value,
    deadline: Instant,
    control: &Arc<JobControl>,
    process: &mut Process,
) -> Result<ToolResult, Failure> {
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() {
        return Err(timeout_failure());
    }
    let timeout = remaining(deadline)?;
    let result = match client.call_tool(tool, args, timeout) {
        Ok(result) => result,
        Err(error) => return Err(map_mcp_error(error, control, process)),
    };
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() || Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    let text = result.text();
    if result.is_error || text.trim_start().starts_with("ERR:") {
        return Err(Failure::new(
            Code::McpError,
            format!("Sculta {tool} failed: {}", truncate(text.trim(), 1000)),
        ));
    }
    Ok(result)
}

fn prepare_job_dir(root: &Path, job_id: &str) -> Result<PathBuf, Failure> {
    if !valid_job_id(job_id) {
        return Err(Failure::new(
            Code::InvalidRequest,
            "jobId is not a safe folder name",
        ));
    }
    let mut path = root.to_path_buf();
    for part in [".ada", "sculta", "jobs"] {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(Failure::new(
                    Code::JobDir,
                    format!("{} is not a plain folder", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                crate::platform::fs::create_dir_private(&path).map_err(|error| {
                    Failure::new(
                        Code::JobDir,
                        format!("cannot create {}: {error}", path.display()),
                    )
                })?;
                let _ = crate::platform::fs::set_private_dir_mode(&path);
            }
            Err(error) => {
                return Err(Failure::new(
                    Code::JobDir,
                    format!("cannot read {}: {error}", path.display()),
                ));
            }
        }
    }
    let jobs = fs::canonicalize(&path).map_err(|error| {
        Failure::new(
            Code::JobDir,
            format!("cannot resolve {}: {error}", path.display()),
        )
    })?;
    if !jobs.starts_with(root) {
        return Err(Failure::new(
            Code::JobDir,
            format!("{} resolves outside the project folder", path.display()),
        ));
    }
    let job_dir = jobs.join(job_id);
    match fs::symlink_metadata(&job_dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            fs::remove_dir_all(&job_dir).map_err(|error| {
                Failure::new(
                    Code::JobDir,
                    format!("cannot clear {}: {error}", job_dir.display()),
                )
            })?;
        }
        Ok(_) => {
            return Err(Failure::new(
                Code::JobDir,
                format!("{} is not a plain folder", job_dir.display()),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Failure::new(
                Code::JobDir,
                format!("cannot read {}: {error}", job_dir.display()),
            ));
        }
    }
    crate::platform::fs::create_dir_private(&job_dir).map_err(|error| {
        Failure::new(
            Code::JobDir,
            format!("cannot create {}: {error}", job_dir.display()),
        )
    })?;
    let resolved = fs::canonicalize(&job_dir).map_err(|error| {
        Failure::new(
            Code::JobDir,
            format!("cannot resolve {}: {error}", job_dir.display()),
        )
    })?;
    if !resolved.starts_with(&jobs) {
        return Err(Failure::new(
            Code::JobDir,
            format!("{} resolves outside the jobs folder", job_dir.display()),
        ));
    }
    Ok(resolved)
}

struct JobDirGuard {
    path: PathBuf,
}

impl Drop for JobDirGuard {
    fn drop(&mut self) {
        let safe = fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
        if safe {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[derive(Debug, Clone)]
struct Output {
    format: String,
    file_name: &'static str,
}

struct ImportedBatch {
    assets: Vec<Value>,
    created: Vec<Created>,
}

struct Created {
    file: Option<PathBuf>,
    sidecar: Option<PathBuf>,
}

fn rollback(created: &[Created]) {
    for item in created {
        if let Some(file) = &item.file {
            let _ = fs::remove_file(file);
        }
        if let Some(sidecar) = &item.sidecar {
            let _ = fs::remove_file(sidecar);
        }
    }
}

fn output_file(format: &str) -> &'static str {
    match format {
        "glb" => GLB_FILE,
        "png" => PNG_FILE,
        "svg" => SVG_FILE,
        _ => "",
    }
}

fn output_header_ok(format: &str, head: &[u8]) -> bool {
    match format {
        "glb" => head.len() >= 4 && &head[..4] == b"glTF",
        "png" => head.len() >= 8 && head[..8] == PNG_SIGNATURE,
        "svg" => valid_svg_prefix(head),
        _ => false,
    }
}

fn valid_svg_prefix(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes);
    let mut rest = text.trim_start();
    loop {
        if rest.starts_with("<?xml") {
            match rest.find("?>") {
                Some(end) => rest = rest[end + 2..].trim_start(),
                None => return false,
            }
        } else if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => rest = rest[end + 3..].trim_start(),
                None => return false,
            }
        } else {
            break;
        }
    }
    rest.starts_with("<svg")
}

fn validate_output(job_dir: &Path, file_name: &str, format: &str) -> Result<(), Failure> {
    let path = job_dir.join(file_name);
    let meta = fs::symlink_metadata(&path).map_err(|_| {
        Failure::new(
            Code::InvalidOutput,
            format!("Sculta did not create the expected {format} output ({file_name})"),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Failure::new(
            Code::InvalidOutput,
            format!("the Sculta {format} output is not a regular file"),
        ));
    }
    if meta.len() == 0 || meta.len() > MAX_OUTPUT_BYTES {
        return Err(Failure::new(
            Code::InvalidOutput,
            format!(
                "the Sculta {format} output is {} bytes; the limit is {MAX_OUTPUT_BYTES}",
                meta.len()
            ),
        ));
    }
    let parts = [OsStr::new(file_name)];
    let mut file = crate::platform::fs::open_confined_components_read(job_dir, &parts)
        .map_err(|error| {
            Failure::new(
                Code::InvalidOutput,
                format!("cannot read the Sculta {format} output: {error}"),
            )
        })?;
    let meta = file.metadata().map_err(|error| {
        Failure::new(
            Code::InvalidOutput,
            format!("cannot read the Sculta {format} output: {error}"),
        )
    })?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_OUTPUT_BYTES {
        return Err(Failure::new(
            Code::InvalidOutput,
            format!("the Sculta {format} output has an invalid size"),
        ));
    }
    let want = usize::try_from(meta.len().min(8192)).unwrap_or(8192);
    let mut head = vec![0u8; want];
    file.read_exact(&mut head).map_err(|error| {
        Failure::new(
            Code::InvalidOutput,
            format!("cannot read the Sculta {format} output: {error}"),
        )
    })?;
    if !output_header_ok(format, &head) {
        return Err(Failure::new(
            Code::InvalidOutput,
            format!("the Sculta {format} output has an invalid header"),
        ));
    }
    Ok(())
}

fn run_mcp(
    client: &Client,
    process: &mut Process,
    plan: &StartPlan,
    job_dir: &Path,
    deadline: Instant,
    control: &Arc<JobControl>,
    emit: &Emit,
) -> Result<Vec<Output>, Failure> {
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() {
        return Err(timeout_failure());
    }
    let timeout = remaining(deadline)?;
    let info = match client.initialize_protocol(MCP_PROTOCOL, timeout) {
        Ok(info) => info,
        Err(error) => return Err(map_mcp_error(error, control, process)),
    };
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() || Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    if info.protocol_version != MCP_PROTOCOL {
        return Err(protocol_mismatch(&info.protocol_version));
    }
    if info.version != EXPECTED_VERSION {
        return Err(version_mismatch(&info.version));
    }
    let tools = match client.list_tools_until(deadline) {
        Ok(tools) => tools,
        Err(error) => return Err(map_mcp_error(error, control, process)),
    };
    check_tools(&tools)?;
    let mut out: Vec<String> = Vec::new();
    for format in &plan.formats {
        if format == "glb" {
            out.push(GLB_FILE.to_owned());
        } else if format == "png" {
            out.push(PNG_FILE.to_owned());
        }
    }
    let mut eval_args = json!({
        "code": plan.code.as_str(),
        "strict": true,
        "size": plan.size,
        "view": plan.view.as_str(),
    });
    if !out.is_empty() {
        eval_args["out"] = json!(out);
    }
    call_tool_checked(client, "eval", eval_args, deadline, control, process)?;
    if plan.formats.iter().any(|format| format == "svg") {
        emit(
            PROGRESS,
            json!({ "jobId": plan.job_id.as_str(), "stage": "exporting" }),
        );
        call_tool_checked(
            client,
            "export",
            json!({ "path": SVG_FILE }),
            deadline,
            control,
            process,
        )?;
    }
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() || Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    let mut outputs = Vec::with_capacity(plan.formats.len());
    for format in &plan.formats {
        let file_name = output_file(format);
        validate_output(job_dir, file_name, format)?;
        outputs.push(Output {
            format: format.clone(),
            file_name,
        });
    }
    Ok(outputs)
}

fn execute_job(
    plan: &StartPlan,
    folder: Option<&str>,
    configured: &str,
    data_dir: &Path,
    control: &Arc<JobControl>,
    emit: &Emit,
) -> Result<ImportedBatch, Failure> {
    if control.is_cancelled() {
        return Err(cancelled());
    }
    let root =
        crate::library::usable_root(folder.map(Path::new)).map_err(|reason| {
            Failure::new(Code::NoProjectFolder, reason)
        })?;
    let binary = resolve_binary_for(configured, data_dir)?;
    let isolation = current_isolation();
    if let Some(message) = isolation_unavailable(isolation) {
        return Err(Failure::new(Code::SandboxUnavailable, message));
    }
    if control.is_cancelled() {
        return Err(cancelled());
    }
    let job_dir = prepare_job_dir(&root, &plan.job_id)?;
    let _dir_guard = JobDirGuard {
        path: job_dir.clone(),
    };
    if control.is_cancelled() {
        return Err(cancelled());
    }
    emit(QUEUED, json!({ "jobId": plan.job_id.as_str() }));
    emit(
        PROGRESS,
        json!({ "jobId": plan.job_id.as_str(), "stage": "evaluating" }),
    );
    let deadline = Instant::now() + TIMEOUT;
    control.set_deadline(deadline);
    let _watchdog = Watchdog::start(deadline, control.clone());
    let log = job_dir.join("sculta-mcp.jsonl");
    let args = mcp_args(&job_dir, &log);
    let (mut process, stdin, stdout) =
        spawn_process(&binary, &job_dir, &args, isolation, control.clone())?;
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() {
        return Err(timeout_failure());
    }
    let client = Client::with_max_line_bytes(
        stdout,
        stdin,
        Arc::new(|_, _| {}),
        MAX_MCP_LINE_BYTES,
    );
    let outputs = run_mcp(
        &client,
        &mut process,
        plan,
        &job_dir,
        deadline,
        control,
        emit,
    );
    drop(client);
    process.stop();
    let outputs = outputs?;
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() || Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    emit(
        PROGRESS,
        json!({ "jobId": plan.job_id.as_str(), "stage": "importing" }),
    );
    import_outputs(&root, &job_dir, plan, &outputs, control, deadline)
}

fn prepare_generated_dir(root: &Path) -> Result<PathBuf, Failure> {
    let mut path = root.to_path_buf();
    for part in ["media", "generated"] {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(Failure::new(
                    Code::ImportFailed,
                    format!("{} is not a plain folder", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&path).map_err(|error| {
                    Failure::new(
                        Code::ImportFailed,
                        format!("cannot create {}: {error}", path.display()),
                    )
                })?;
            }
            Err(error) => {
                return Err(Failure::new(
                    Code::ImportFailed,
                    format!("cannot read {}: {error}", path.display()),
                ));
            }
        }
    }
    let resolved = fs::canonicalize(&path).map_err(|error| {
        Failure::new(
            Code::ImportFailed,
            format!("cannot resolve {}: {error}", path.display()),
        )
    })?;
    if !resolved.starts_with(root) {
        return Err(Failure::new(
            Code::ImportFailed,
            format!("{} resolves outside the project folder", path.display()),
        ));
    }
    Ok(resolved)
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = crate::platform::fs::open_nofollow_nonblock_read(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_OUTPUT_BYTES {
            return Err(io::Error::other("file exceeds the output size limit"));
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn existing_in_generated(dir: &Path, key: &str, sha256: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(key) || name.as_bytes().get(key.len()) != Some(&b'-') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() || crate::library::kind(&path) == "other"
        {
            continue;
        }
        if sha256_file(&path).ok().as_deref() == Some(sha256) {
            return Some(path);
        }
    }
    None
}

fn output_base(plan: &StartPlan, format: &str) -> String {
    let label = match plan.name.as_deref() {
        Some(name) => {
            let stem = Path::new(name)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or(name);
            crate::library::ops::safe_media_name(stem)
        }
        None => crate::library::ops::safe_media_name(&plan.job_id),
    };
    let label: String = label.chars().take(60).collect();
    crate::library::ops::safe_media_name(&format!("sculta-{label}-{format}"))
}

fn unique_destination(dir: &Path, key: &str, base: &str, extension: &str) -> PathBuf {
    let first = dir.join(format!("{key}-{base}.{extension}"));
    match fs::symlink_metadata(&first) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return first,
        _ => {}
    }
    for count in 2..1_000 {
        let candidate = dir.join(format!("{key}-{count}-{base}.{extension}"));
        if let Err(error) = fs::symlink_metadata(&candidate)
            && error.kind() == io::ErrorKind::NotFound
        {
            return candidate;
        }
    }
    dir.join(format!(
        "{key}-{}-{base}.{extension}",
        uuid::Uuid::new_v4().simple()
    ))
}

fn asset_json(asset: &crate::library::Asset, sha256: &str) -> Value {
    json!({
        "id": asset.id.as_str(),
        "name": asset.name.as_str(),
        "kind": asset.kind,
        "mime": asset.mime,
        "bytes": asset.bytes,
        "sha256": sha256,
    })
}

struct Scratch(Option<PathBuf>);

impl Scratch {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn sidecar_path(root: &Path, asset_id: &str) -> PathBuf {
    root.join(".ada")
        .join("media")
        .join(format!("{asset_id}.json"))
}

fn import_one(
    root: &Path,
    generated: &Path,
    job_dir: &Path,
    plan: &StartPlan,
    output: &Output,
    script_hash: &str,
    control: &Arc<JobControl>,
    deadline: Instant,
) -> Result<(Value, Option<Created>), Failure> {
    if control.is_cancelled() {
        return Err(cancelled());
    }
    if control.timed_out() || Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    let parts = [OsStr::new(output.file_name)];
    let mut input = crate::platform::fs::open_confined_components_read(job_dir, &parts)
        .map_err(|error| {
            Failure::new(
                Code::InvalidOutput,
                format!("cannot open the Sculta {} output: {error}", output.format),
            )
        })?;
    let meta = input.metadata().map_err(|error| {
        Failure::new(
            Code::InvalidOutput,
            format!("cannot read the Sculta {} output: {error}", output.format),
        )
    })?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_OUTPUT_BYTES {
        return Err(Failure::new(
            Code::InvalidOutput,
            format!("the Sculta {} output has an invalid size", output.format),
        ));
    }
    let temp = generated.join(format!(".sculta-{}.part", uuid::Uuid::new_v4().simple()));
    let mut scratch = Scratch(Some(temp.clone()));
    let mut dest_file = crate::platform::fs::open_options_with_mode(0o600)
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| {
            Failure::new(
                Code::ImportFailed,
                format!("cannot create a temporary file in media/generated: {error}"),
            )
        })?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if control.is_cancelled() {
            return Err(cancelled());
        }
        if control.timed_out() || Instant::now() >= deadline {
            return Err(timeout_failure());
        }
        let read = input.read(&mut buffer).map_err(|error| {
            Failure::new(
                Code::ImportFailed,
                format!("cannot read the Sculta {} output: {error}", output.format),
            )
        })?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_OUTPUT_BYTES {
            return Err(Failure::new(
                Code::InvalidOutput,
                format!("the Sculta {} output exceeds the 64 MiB limit", output.format),
            ));
        }
        hasher.update(&buffer[..read]);
        dest_file.write_all(&buffer[..read]).map_err(|error| {
            Failure::new(
                Code::ImportFailed,
                format!("cannot write into media/generated: {error}"),
            )
        })?;
    }
    dest_file.sync_all().map_err(|error| {
        Failure::new(
            Code::ImportFailed,
            format!("cannot write into media/generated: {error}"),
        )
    })?;
    drop(dest_file);
    let sha256 = hex(&hasher.finalize());
    let key: String = sha256.chars().take(KEY_LEN).collect();
    if let Some(existing) = existing_in_generated(generated, &key, &sha256) {
        drop(scratch);
        let asset = crate::library::asset_at(root, &existing).ok_or_else(|| {
            Failure::new(
                Code::ImportFailed,
                format!("{} is not a media asset", existing.display()),
            )
        })?;
        let sidecar = sidecar_path(root, &asset.id);
        let mut created = None;
        match fs::symlink_metadata(&sidecar) {
            Ok(_) => {
                // Deduplicated content keeps the provenance sidecar it already had; never
                // overwrite another tool's or an earlier job's recipe.
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                crate::recipe::write_sculta(
                    root,
                    &asset.id,
                    &crate::recipe::Sculta {
                        sha256: &sha256,
                        script: &plan.code,
                        script_hash,
                        formats: &plan.formats,
                        size: plan.size,
                        view: &plan.view,
                    },
                )
                .map_err(|reason| Failure::new(Code::ImportFailed, reason))?;
                created = Some(Created {
                    file: None,
                    sidecar: Some(sidecar),
                });
            }
            Err(error) => {
                return Err(Failure::new(
                    Code::ImportFailed,
                    format!("cannot read {}: {error}", sidecar.display()),
                ));
            }
        }
        return Ok((asset_json(&asset, &sha256), created));
    }
    let base = output_base(plan, &output.format);
    let destination = unique_destination(generated, &key, &base, &output.format);
    fs::rename(&temp, &destination).map_err(|error| {
        Failure::new(
            Code::ImportFailed,
            format!("cannot store {}: {error}", destination.display()),
        )
    })?;
    scratch.disarm();
    let asset = crate::library::asset_at(root, &destination).ok_or_else(|| {
        let _ = fs::remove_file(&destination);
        Failure::new(
            Code::ImportFailed,
            format!("{} is not a media asset", destination.display()),
        )
    })?;
    if let Err(reason) = crate::recipe::write_sculta(
        root,
        &asset.id,
        &crate::recipe::Sculta {
            sha256: &sha256,
            script: &plan.code,
            script_hash,
            formats: &plan.formats,
            size: plan.size,
            view: &plan.view,
        },
    ) {
        let _ = fs::remove_file(&destination);
        return Err(Failure::new(Code::ImportFailed, reason));
    }
    let sidecar = sidecar_path(root, &asset.id);
    let value = asset_json(&asset, &sha256);
    Ok((
        value,
        Some(Created {
            file: Some(destination),
            sidecar: Some(sidecar),
        }),
    ))
}

fn import_outputs(
    root: &Path,
    job_dir: &Path,
    plan: &StartPlan,
    outputs: &[Output],
    control: &Arc<JobControl>,
    deadline: Instant,
) -> Result<ImportedBatch, Failure> {
    let generated = prepare_generated_dir(root)?;
    let script_hash = sha256_hex(plan.code.as_bytes());
    let mut imported = Vec::with_capacity(outputs.len());
    let mut created: Vec<Created> = Vec::new();
    for output in outputs {
        if control.is_cancelled() {
            rollback(&created);
            return Err(cancelled());
        }
        if control.timed_out() || Instant::now() >= deadline {
            rollback(&created);
            return Err(timeout_failure());
        }
        match import_one(
            root,
            &generated,
            job_dir,
            plan,
            output,
            &script_hash,
            control,
            deadline,
        ) {
            Ok((value, created_item)) => {
                if let Some(item) = created_item {
                    created.push(item);
                }
                imported.push(value);
            }
            Err(failure) => {
                rollback(&created);
                return Err(failure);
            }
        }
    }
    Ok(ImportedBatch {
        assets: imported,
        created,
    })
}

fn emit_error(emit: &Emit, job_id: &str, code: Code, message: impl Into<String>) {
    emit(
        ERROR,
        json!({
            "jobId": job_id,
            "code": code.as_str(),
            "message": message.into(),
        }),
    );
}

#[derive(Default)]
struct Shared {
    active: Mutex<Option<ActiveJob>>,
    token: AtomicU64,
    closed: AtomicBool,
    install_active: AtomicBool,
    status: Mutex<StatusState>,
}

struct InstallGuard {
    shared: Arc<Shared>,
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        self.shared.install_active.store(false, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct StatusState {
    cached: Option<(String, Instant, Value)>,
    inflight: HashMap<String, Vec<Emit>>,
}

fn store_status(
    shared: &Shared,
    configured: &str,
    data_dir: &Path,
    reply: &Value,
) -> Vec<Emit> {
    let key = status_cache_key(configured, data_dir);
    let mut state = shared
        .status
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    state.cached = Some((key.clone(), Instant::now(), reply.clone()));
    state.inflight.remove(&key).unwrap_or_default()
}

struct ActiveJob {
    token: u64,
    job_id: String,
    control: Arc<JobControl>,
}

struct Registered {
    shared: Arc<Shared>,
    token: u64,
}

impl Drop for Registered {
    fn drop(&mut self) {
        let mut active = self
            .shared
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active.as_ref().is_some_and(|job| job.token == self.token) {
            *active = None;
        }
    }
}

fn finish_job(
    shared: &Shared,
    token: u64,
    control: &Arc<JobControl>,
    emit: &Emit,
    job_id: &str,
    project_id: &str,
    folder: Option<&str>,
    outcome: Result<ImportedBatch, Failure>,
) {
    let (assets, created, failure) = match outcome {
        Ok(batch) => (batch.assets, Some(batch.created), None),
        Err(failure) => (Vec::new(), None, Some(failure)),
    };
    let Some(kind) = control.commit_terminal(failure.as_ref()) else {
        return;
    };
    if let Some(created) = &created
        && !matches!(kind, TerminalKind::Done)
    {
        rollback(created);
    }
    // Remove the job from the active slot before emitting its terminal, while holding the slot
    // lock so a start that reacts to the terminal never sees a spurious busy and its events stay
    // ordered after this terminal.
    let mut active = shared
        .active
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if active.as_ref().is_some_and(|job| job.token == token) {
        *active = None;
    }
    let done = match kind {
        TerminalKind::Done => {
            emit(
                DONE,
                json!({ "jobId": job_id, "assets": assets }),
            );
            true
        }
        TerminalKind::Cancelled => {
            emit(CANCELLED, json!({ "jobId": job_id }));
            false
        }
        TerminalKind::Failed(failure) => {
            emit_error(emit, job_id, failure.code, failure.message);
            false
        }
    };
    drop(active);
    if done {
        // Same follow-up as the other library writes: publish the refreshed listing after the
        // terminal event so the views can show the imported assets.
        emit(
            crate::library::COMMAND,
            crate::library::list(&json!(project_id), folder.map(Path::new)),
        );
    }
}

/// The Sculta job host: one active job at a time, each on its own thread.
#[derive(Clone, Default)]
pub struct Host {
    shared: Arc<Shared>,
}

impl Host {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_active(&self) -> MutexGuard<'_, Option<ActiveJob>> {
        self.shared
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Cancels the active job and refuses new jobs; called when the app closes. It only marks the
    /// cancellation and returns: the kill runs on the cancel helper thread and the job thread owns
    /// cleanup, so the UI thread never waits on `taskkill` or the worker.
    pub fn close(&self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        let control = self
            .lock_active()
            .as_ref()
            .map(|active| active.control.clone());
        if let Some(control) = control {
            request_cancel(&control);
        }
    }

    /// Runs one post; never blocks the UI thread on a process or a disk.
    pub fn handle(
        &self,
        projects: &[Project],
        settings: &Value,
        data_dir: &Path,
        action: &str,
        data: Value,
        emit: &Emit,
    ) {
        match action {
            STATUS => self.handle_status(settings, data_dir, data, emit),
            START => self.handle_start(projects, settings, data_dir, data, emit),
            CANCEL => self.handle_cancel(data, emit),
            INSTALL => self.handle_install(settings, data_dir, data, emit),
            VERIFY => self.handle_verify(settings, data_dir, data, emit),
            other => emit_error(
                emit,
                data.get("jobId")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                Code::InvalidRequest,
                format!("unknown Sculta command {other}"),
            ),
        }
    }

    fn handle_status(&self, settings: &Value, data_dir: &Path, data: Value, emit: &Emit) {
        let path = configured_path(settings);
        if !data.is_null()
            && let Err(error) = serde_json::from_value::<StatusData>(data)
        {
            emit(
                STATUS,
                status_json(
                    false,
                    "",
                    false,
                    None,
                    Some(Code::InvalidRequest),
                    Some(format!("malformed {STATUS}: {error}")),
                ),
            );
            return;
        }
        let key = status_cache_key(&path, data_dir);
        enum StatusAction {
            Cached(Value),
            Joined,
            Start,
        }
        let action = {
            let mut state = self
                .shared
                .status
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some((cached_key, at, value)) = state.cached.as_ref()
                && cached_key == &key
                && at.elapsed() < STATUS_CACHE_TTL
            {
                StatusAction::Cached(value.clone())
            } else if let Some(waiters) = state.inflight.get_mut(&key) {
                waiters.push(emit.clone());
                StatusAction::Joined
            } else {
                state.inflight.insert(key.clone(), vec![emit.clone()]);
                StatusAction::Start
            }
        };
        match action {
            StatusAction::Cached(value) => {
                emit(STATUS, value);
                return;
            }
            StatusAction::Joined => return,
            StatusAction::Start => {}
        }
        let shared = self.shared.clone();
        let thread_path = path.clone();
        let thread_data_dir = data_dir.to_path_buf();
        let thread_key = key.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-sculta-status".into())
            .spawn(move || {
                let reply = probe_status(&thread_path, &thread_data_dir);
                let waiters = {
                    let mut state = shared
                        .status
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    state.cached = Some((thread_key.clone(), Instant::now(), reply.clone()));
                    state.inflight.remove(&thread_key).unwrap_or_default()
                };
                for waiter in waiters {
                    waiter(STATUS, reply.clone());
                }
            });
        if let Err(error) = spawned {
            let waiters = {
                let mut state = self
                    .shared
                    .status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.inflight.remove(&key).unwrap_or_default()
            };
            let reply = status_json(
                false,
                "",
                false,
                None,
                Some(Code::McpError),
                Some(format!("cannot start the Sculta status thread: {error}")),
            );
            for waiter in waiters {
                waiter(STATUS, reply.clone());
            }
        }
    }

    fn handle_verify(&self, settings: &Value, data_dir: &Path, data: Value, emit: &Emit) {
        let path = configured_path(settings);
        if !data.is_null()
            && let Err(error) = serde_json::from_value::<VerifyData>(data)
        {
            emit(
                VERIFY,
                verify_failure_event(Code::InvalidRequest, format!("malformed {VERIFY}: {error}")),
            );
            return;
        }
        let shared = self.shared.clone();
        let thread_path = path;
        let thread_data_dir = data_dir.to_path_buf();
        let thread_emit = emit.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-sculta-verify".into())
            .spawn(move || {
                let status = probe_status(&thread_path, &thread_data_dir);
                thread_emit(VERIFY, verify_event(&status));
                let waiters = store_status(&shared, &thread_path, &thread_data_dir, &status);
                thread_emit(STATUS, status.clone());
                for waiter in waiters {
                    waiter(STATUS, status.clone());
                }
            });
        if let Err(error) = spawned {
            emit(
                VERIFY,
                verify_failure_event(
                    Code::McpError,
                    format!("cannot start the Sculta verify thread: {error}"),
                ),
            );
        }
    }

    fn handle_install(&self, settings: &Value, data_dir: &Path, data: Value, emit: &Emit) {
        let configured = configured_path(settings);
        if !data.is_null()
            && let Err(error) = serde_json::from_value::<InstallData>(data)
        {
            emit(
                INSTALL,
                install_failure_event(
                    Code::InvalidRequest,
                    format!("malformed {INSTALL}: {error}"),
                    None,
                ),
            );
            return;
        }
        if self.shared.closed.load(Ordering::SeqCst) {
            emit(
                INSTALL,
                install_failure_event(Code::InvalidRequest, "ADA is closing".into(), None),
            );
            return;
        }
        if self.shared.install_active.swap(true, Ordering::SeqCst) {
            emit(
                INSTALL,
                install_failure_event(
                    Code::Busy,
                    "another Sculta installation is already running".into(),
                    None,
                ),
            );
            return;
        }
        let shared = self.shared.clone();
        let guard_shared = self.shared.clone();
        let thread_data_dir = data_dir.to_path_buf();
        let thread_emit = emit.clone();
        let spawned = std::thread::Builder::new()
            .name("ada-sculta-install".into())
            .spawn(move || {
                let guard = InstallGuard {
                    shared: guard_shared,
                };
                let outcome = perform_install(&thread_data_dir);
                drop(guard);
                {
                    let mut state = shared
                        .status
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    state.cached = None;
                }
                match outcome {
                    Ok(outcome) => thread_emit(INSTALL, install_success_event(&outcome)),
                    Err(error) => thread_emit(
                        INSTALL,
                        install_failure_event(
                            error.failure.code,
                            error.failure.message,
                            error.asset,
                        ),
                    ),
                }
                let status = probe_status(&configured, &thread_data_dir);
                let waiters = store_status(&shared, &configured, &thread_data_dir, &status);
                thread_emit(STATUS, status.clone());
                for waiter in waiters {
                    waiter(STATUS, status.clone());
                }
            });
        if let Err(error) = spawned {
            self.shared.install_active.store(false, Ordering::SeqCst);
            emit(
                INSTALL,
                install_failure_event(
                    Code::InstallFailed,
                    format!("cannot start the Sculta install thread: {error}"),
                    None,
                ),
            );
        }
    }

    fn new_request_error_id(&self, requested: &str) -> String {
        let active = self.lock_active();
        if active
            .as_ref()
            .is_some_and(|job| job.job_id == requested)
        {
            String::new()
        } else {
            requested.to_owned()
        }
    }

    fn handle_start(
        &self,
        projects: &[Project],
        settings: &Value,
        data_dir: &Path,
        data: Value,
        emit: &Emit,
    ) {
        let raw_job_id = data
            .get("jobId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let request = match serde_json::from_value::<StartData>(data) {
            Ok(request) => request,
            Err(error) => {
                let error_id = self.new_request_error_id(&raw_job_id);
                return emit_error(
                    emit,
                    &error_id,
                    Code::InvalidRequest,
                    format!("malformed {START}: {error}"),
                );
            }
        };
        let plan = match validate_start(request) {
            Ok(plan) => plan,
            Err(message) => {
                let error_id = self.new_request_error_id(&raw_job_id);
                return emit_error(emit, &error_id, Code::InvalidRequest, message);
            }
        };
        if self.shared.closed.load(Ordering::SeqCst) {
            let error_id = self.new_request_error_id(&plan.job_id);
            return emit_error(emit, &error_id, Code::InvalidRequest, "ADA is closing");
        }
        let folder = projects
            .iter()
            .find(|project| project.id.as_str() == plan.project_id)
            .map(|project| project.folder.clone())
            .filter(|folder| !folder.trim().is_empty());
        let configured = configured_path(settings);
        let token = self.shared.token.fetch_add(1, Ordering::SeqCst) + 1;
        let control = Arc::new(JobControl::default());
        let busy = {
            let mut active = self.lock_active();
            if let Some(current) = active.as_ref() {
                let same = current.job_id == plan.job_id;
                let message = if same {
                    format!("jobId {:?} is already running", plan.job_id)
                } else {
                    format!(
                        "another Sculta job is already running ({:?})",
                        current.job_id
                    )
                };
                // Never collide with the active job's correlation id: a duplicate of the active
                // jobId is reported with an empty jobId; a different requested id keeps its own.
                let error_id = if same {
                    String::new()
                } else {
                    plan.job_id.clone()
                };
                Some((error_id, message))
            } else {
                *active = Some(ActiveJob {
                    token,
                    job_id: plan.job_id.clone(),
                    control: control.clone(),
                });
                None
            }
        };
        if let Some((error_id, message)) = busy {
            return emit_error(emit, &error_id, Code::Busy, message);
        }
        let job_id = plan.job_id.clone();
        let thread_job_id = job_id.clone();
        let project_id = plan.project_id.clone();
        let shared = self.shared.clone();
        let thread_control = control;
        let thread_emit = emit.clone();
        let thread_data_dir = data_dir.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name(format!("ada-sculta-{job_id}"))
            .spawn(move || {
                let _registered = Registered {
                    shared: shared.clone(),
                    token,
                };
                let outcome = execute_job(
                    &plan,
                    folder.as_deref(),
                    &configured,
                    &thread_data_dir,
                    &thread_control,
                    &thread_emit,
                );
                finish_job(
                    &shared,
                    token,
                    &thread_control,
                    &thread_emit,
                    &thread_job_id,
                    &project_id,
                    folder.as_deref(),
                    outcome,
                );
            });
        if let Err(error) = spawned {
            {
                let mut active = self.lock_active();
                if active.as_ref().is_some_and(|job| job.token == token) {
                    *active = None;
                }
            }
            let error_id = self.new_request_error_id(&job_id);
            emit_error(
                emit,
                &error_id,
                Code::InvalidRequest,
                format!("cannot start the Sculta job thread: {error}"),
            );
        }
    }

    fn handle_cancel(&self, data: Value, _emit: &Emit) {
        let cancel = match serde_json::from_value::<CancelData>(data) {
            Ok(cancel) => cancel,
            Err(error) => {
                eprintln!("ADA: malformed {CANCEL}: {error}");
                return;
            }
        };
        let job_id = cancel.job_id.trim();
        let control = {
            let active = self.lock_active();
            active
                .as_ref()
                .filter(|job| job.job_id == job_id)
                .map(|job| job.control.clone())
        };
        if let Some(control) = control {
            request_cancel(&control);
        }
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn tail(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    text.chars().skip(count - max_chars).collect()
}

