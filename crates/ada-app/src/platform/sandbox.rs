//! OS sandbox abstraction: Bubblewrap (`bwrap`) on Linux, seatbelt via
//! `/usr/bin/sandbox-exec` on macOS, real Windows confinement (AppContainer + job object +
//! per-run ACLs) and an honest unsupported result on other systems.
//!
//! Linux keeps the established bwrap mounts and flags built by its callers. macOS runs the
//! command under `sandbox-exec -f <profile> -- <program> <args...>` with a generated seatbelt
//! profile: `(deny default)`, runtime/system read-only, workspace/run-home writable, the real
//! home denied, and network only when the command was approved as a network category. Windows
//! runs the command under an ephemeral AppContainer SID, inside a non-breakaway job object with
//! per-run ACLs. Every planning step
//! is pure and fails closed; only [`super::winapi`] holds the Win32 FFI. When the parent process
//! is elevated, the confined child is created from a restricted copy of the parent token (never
//! the elevated token itself) and its token is verified as AppContainer, non-elevated and below
//! High integrity before it resumes; any missing capability or failed verification refuses.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tempfile::{Builder, NamedTempFile};

use super::dirs::TargetOs;

/// The sandbox implementation available for an operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxBackend {
    Bwrap,
    SandboxExec,
    Windows,
    Unsupported,
}

/// Windows confinement mechanism selected after probing the real OS capabilities. AppContainer
/// is required: a restricted token cannot deny network access nor satisfy the system read-only
/// access check without modifying system ACLs, so it is rejected fail-closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsMechanism {
    AppContainer,
}

impl WindowsMechanism {
    pub const fn name(self) -> &'static str {
        match self {
            Self::AppContainer => "appcontainer",
        }
    }
}

/// Real Windows capabilities reported by the probe (or injected as a test double).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowsProbe {
    pub app_container: bool,
    pub restricted_token: bool,
    pub job_object: bool,
    pub acls: bool,
}

impl WindowsProbe {
    pub const fn all_available() -> Self {
        Self {
            app_container: true,
            restricted_token: true,
            job_object: true,
            acls: true,
        }
    }

    pub const fn none() -> Self {
        Self {
            app_container: false,
            restricted_token: false,
            job_object: false,
            acls: false,
        }
    }
}

/// How a Windows confined child token is created from the parent process token. An elevated
/// parent must never let the OS derive the child from its full administrator token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsChildToken {
    /// Elevated parent: create the child from a restricted copy of the parent token (all
    /// privileges except `SeChangeNotifyPrivilege` removed) plus the AppContainer attribute.
    RestrictedFromParent,
    /// Standard parent: no elevation exists to inherit; `CreateProcessW` with the AppContainer
    /// security capabilities attribute already creates a non-elevated confined child.
    AppContainerFromStandardParent,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const fn windows_child_token_for(parent_elevated: bool) -> WindowsChildToken {
    if parent_elevated {
        WindowsChildToken::RestrictedFromParent
    } else {
        WindowsChildToken::AppContainerFromStandardParent
    }
}

/// A confined child token MUST stay below Windows High integrity (`SECURITY_MANDATORY_HIGH_RID`,
/// `0x3000`), so an elevated parent can never leak High/System integrity into the sandbox.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const fn windows_integrity_below_high(rid: u32) -> bool {
    rid < 0x0000_3000
}

/// Which caller requested the sandbox; kept explicit for profile diagnostics and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Command,
    Specialist,
    BuilderCheck,
    Sculta,
    Pipeline,
}

impl ProfileKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Specialist => "specialist",
            Self::BuilderCheck => "builder-check",
            Self::Sculta => "sculta",
            Self::Pipeline => "pipeline",
        }
    }
}

/// Everything one macOS seatbelt profile and argv need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    pub kind: ProfileKind,
    /// Workspace/source root.
    pub root: PathBuf,
    /// Whether the workspace root itself is writable (Builder checks and `run_command`) or only
    /// readable (Code Mode scripts).
    pub root_writable: bool,
    /// App-owned home/scratch directory, always writable.
    pub run_home: PathBuf,
    /// Optional read-only source tree (typically outside the workspace).
    pub readonly_source: Option<PathBuf>,
    /// Whether network access was approved for this run.
    pub network: bool,
    /// Extra paths only readable inside the sandbox (CLI/runtime/analysis sources/mounts).
    pub extra_read_only: Vec<PathBuf>,
    /// Extra paths writable inside the sandbox (`rw` harness mounts).
    pub extra_write: Vec<PathBuf>,
    /// Program to launch under the sandbox (the detected default shell, the CLI, or Node/Python).
    pub executable: PathBuf,
    /// Arguments for `executable`, after the `--` separator.
    pub args: Vec<String>,
    /// Real user home to deny explicitly when it does not contain an allowed path.
    pub host_home: Option<PathBuf>,
}

/// A prepared sandbox command plus the temporary profile file that must stay alive until the
/// child finishes. Dropping the plan removes the profile from disk.
pub struct SandboxPlan {
    pub command: SandboxCommand,
    pub profile: Option<NamedTempFile>,
}

/// A resolved sandbox program for this OS (or the chosen Windows confinement mechanism).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBackend {
    pub backend: SandboxBackend,
    pub program: PathBuf,
    pub mechanism: Option<WindowsMechanism>,
    pub capabilities: Option<WindowsProbe>,
}

/// Whether `path` is an executable regular file.
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The backend kind an OS maps to, before checking whether its binary is installed.
pub const fn backend_for_os(os: TargetOs) -> SandboxBackend {
    match os {
        TargetOs::Linux => SandboxBackend::Bwrap,
        TargetOs::MacOs => SandboxBackend::SandboxExec,
        TargetOs::Windows => SandboxBackend::Windows,
        TargetOs::Other => SandboxBackend::Unsupported,
    }
}

/// The backend kind for the OS running this binary.
pub fn current_backend() -> SandboxBackend {
    backend_for_os(TargetOs::current())
}

/// The honest refusal when the backend or its program is absent. It names the platform and never
/// suggests direct execution.
pub fn unavailable_message(os: TargetOs, what: &str) -> String {
    match os {
        TargetOs::Linux => format!("bwrap sandbox is unavailable; {what} refused"),
        TargetOs::MacOs => format!("sandbox-exec is unavailable on macOS; {what} refused"),
        TargetOs::Windows => format!(
            "Windows sandbox is unavailable (required confinement capability is missing); {what} refused"
        ),
        TargetOs::Other => format!(
            "sandbox is unavailable on this platform (unsupported OS); {what} refused"
        ),
    }
}

/// Pure Windows selection: AppContainer is required together with the job object and ACLs.
/// A restricted token is not accepted because it cannot deny network or prove read-only system
/// access without modifying system ACLs; any missing capability refuses the run.
pub fn select_windows_mechanism(
    probe: &WindowsProbe,
    _network: bool,
) -> Result<WindowsMechanism, String> {
    let mut missing = Vec::new();
    if !probe.app_container {
        missing.push("AppContainer");
    }
    if !probe.job_object {
        missing.push("job object");
    }
    if !probe.acls {
        missing.push("ACL");
    }
    if !missing.is_empty() {
        return Err(format!(
            "Windows sandbox is unavailable: {} confinement is unavailable; command refused",
            missing.join(", ")
        ));
    }
    Ok(WindowsMechanism::AppContainer)
}

/// Pure resolver used by production and tests: picks the backend only for the requested OS,
/// never falls back to bwrap on macOS/Windows or to direct execution. `windows` and `network`
/// are injected so the Windows policy is testable on any host.
pub fn resolve_backend_for(
    os: TargetOs,
    bwrap: Option<PathBuf>,
    sandbox_exec: Option<PathBuf>,
    windows: Option<WindowsProbe>,
    network: bool,
) -> Result<ResolvedBackend, String> {
    match backend_for_os(os) {
        SandboxBackend::Bwrap => bwrap
            .map(|program| ResolvedBackend {
                backend: SandboxBackend::Bwrap,
                program,
                mechanism: None,
                capabilities: None,
            })
            .ok_or_else(|| unavailable_message(os, "command")),
        SandboxBackend::SandboxExec => sandbox_exec
            .map(|program| ResolvedBackend {
                backend: SandboxBackend::SandboxExec,
                program,
                mechanism: None,
                capabilities: None,
            })
            .ok_or_else(|| unavailable_message(os, "command")),
        SandboxBackend::Windows => {
            let probe = windows.ok_or_else(|| unavailable_message(os, "command"))?;
            let mechanism = select_windows_mechanism(&probe, network)?;
            Ok(ResolvedBackend {
                backend: SandboxBackend::Windows,
                program: PathBuf::new(),
                mechanism: Some(mechanism),
                capabilities: Some(probe),
            })
        }
        SandboxBackend::Unsupported => Err(unavailable_message(os, "command")),
    }
}

/// Resolve the sandbox program for this OS. Linux uses the existing bwrap lookup, macOS accepts
/// `/usr/bin/sandbox-exec` or a `sandbox-exec` found on a system path, and Windows probes the
/// real AppContainer/job/ACL primitives through [`super::winapi`]. Others fail honestly.
pub fn resolve_backend() -> Result<ResolvedBackend, String> {
    resolve_backend_with_network(false)
}

/// Like [`resolve_backend`] with the run's network approval (kept for the Backend API; Windows
/// AppContainer grants network capabilities only when `spec.network` is true).
pub fn resolve_backend_with_network(network: bool) -> Result<ResolvedBackend, String> {
    let os = TargetOs::current();
    let bwrap = if os == TargetOs::Linux {
        super::process::bwrap_program()
    } else {
        None
    };
    let sandbox_exec = if os == TargetOs::MacOs {
        resolve_sandbox_exec()
    } else {
        None
    };
    #[cfg(windows)]
    let probe = Some(super::winapi::probe_confinement());
    #[cfg(not(windows))]
    let probe: Option<WindowsProbe> = {
        let _ = network;
        None
    };
    resolve_backend_for(os, bwrap, sandbox_exec, probe, network)
}

/// Resolve `sandbox-exec`: prefer `/usr/bin/sandbox-exec`, otherwise accept only a `which` match
/// under a system directory. Never invents a path and never picks an executable from a user home.
pub fn resolve_sandbox_exec() -> Option<PathBuf> {
    resolve_sandbox_exec_with(
        is_executable_file,
        |name| crate::platform::which::which(name),
    )
}

pub fn resolve_sandbox_exec_with(
    is_exec: impl Fn(&Path) -> bool,
    which: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let fixed = Path::new("/usr/bin/sandbox-exec");
    if is_exec(fixed) {
        return Some(fixed.to_path_buf());
    }
    let found = which("sandbox-exec")?;
    let system = [
        Path::new("/usr/bin"),
        Path::new("/usr/local/bin"),
        Path::new("/bin"),
        Path::new("/usr/sbin"),
        Path::new("/sbin"),
        Path::new("/System"),
        Path::new("/opt/homebrew/bin"),
    ]
    .iter()
    .any(|prefix| found.starts_with(prefix));
    (found.is_absolute() && system && is_exec(&found)).then_some(found)
}

/// Resolve a real Windows shell: `cmd.exe` inside the system directory when it exists, else an
/// existing absolute `COMSPEC`. Never invents a path or returns a bare name.
pub fn resolve_windows_shell_with(
    system_dir: Option<&Path>,
    comspec: Option<&Path>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(dir) = system_dir {
        let candidate = dir.join("cmd.exe");
        if candidate.is_absolute() && is_file(&candidate) {
            return Some(candidate);
        }
    }
    comspec
        .filter(|path| path.is_absolute() && is_file(path))
        .map(Path::to_path_buf)
}

fn resolve_windows_shell_real() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let system_dir = super::winapi::system_directory();
        let comspec = std::env::var_os("COMSPEC").map(PathBuf::from);
        resolve_windows_shell_with(system_dir.as_deref(), comspec.as_deref(), is_executable_file)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Default shell program detected in the cached runtime snapshot, or `None` when no shell
/// exists. Never falls back to a fixed path.
pub fn shell_program() -> Option<PathBuf> {
    crate::runtime_env::current()
        .default_shell()
        .map(|entry| entry.path.clone())
}

pub fn shell_program_for(os: TargetOs) -> Option<PathBuf> {
    shell_program_for_catalog(os, &crate::runtime_env::current().shells)
}

/// Pure selector over a shell catalog for an OS family (tests and captured runs).
pub fn shell_program_for_catalog(
    os: TargetOs,
    shells: &crate::runtime_env::ShellCatalog,
) -> Option<PathBuf> {
    let family = crate::runtime_env::OsFamily::from_target_os(os);
    shells
        .preferred_for(family)
        .map(|entry| entry.path.clone())
}

/// Resolve the shell for a gate from the detected catalog and refuse honestly when it is
/// missing, instead of launching a fixed path.
pub fn resolve_shell_for(os: TargetOs) -> Result<PathBuf, String> {
    shell_program_for(os).ok_or_else(|| match os {
        TargetOs::Windows => "the Windows shell is unavailable; command refused".to_owned(),
        _ => "the shell is unavailable; command refused".to_owned(),
    })
}

/// Shell invocation label for tool descriptions, derived from the detected default shell.
pub fn shell_description(env: &crate::runtime_env::RuntimeEnv) -> String {
    match env.default_invocation() {
        Some(invocation) => format!("`{}`", invocation.label),
        None => "no detected shell (commands are refused)".to_owned(),
    }
}

/// Sandbox wording for the `run_command`/Code Mode description, honest per OS.
pub fn sandbox_description(os: TargetOs) -> &'static str {
    match os {
        TargetOs::Linux => "a Bubblewrap (`bwrap`) sandbox",
        TargetOs::MacOs => "a `sandbox-exec` (seatbelt) sandbox",
        TargetOs::Windows => {
            "a Windows AppContainer sandbox with a job object and per-run ACLs"
        }
        TargetOs::Other => "no OS sandbox is available on this platform (sandboxed execution is refused)",
    }
}

/// PATH inside the sandbox, adjusted per OS. Windows derives it from the real system directories
/// instead of POSIX defaults.
pub fn default_path(os: TargetOs) -> String {
    match os {
        TargetOs::MacOs => "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
        TargetOs::Windows => windows_runtime_path(),
        TargetOs::Linux | TargetOs::Other => "/usr/bin:/bin".to_owned(),
    }
}

fn windows_runtime_path() -> String {
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        if let Some(system) = super::winapi::system_directory() {
            dirs.push(system);
        }
        if let Some(windows) = super::winapi::windows_directory() {
            if !dirs.contains(&windows) {
                dirs.push(windows);
            }
        }
        std::env::join_paths(&dirs)
            .ok()
            .and_then(|value| value.into_string().ok())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// Minimal real Windows environment for a confined child: isolated profile/temp plus the real
/// system root and shell when present. Never inherits the host environment.
pub fn windows_runtime_env(run_home: &Path, temp: &Path) -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        let mut env = vec![
            ("PATH".to_owned(), default_path(TargetOs::Windows)),
            (
                "HOME".to_owned(),
                run_home.to_string_lossy().into_owned(),
            ),
            (
                "USERPROFILE".to_owned(),
                run_home.to_string_lossy().into_owned(),
            ),
            ("TEMP".to_owned(), temp.to_string_lossy().into_owned()),
            ("TMP".to_owned(), temp.to_string_lossy().into_owned()),
            ("LANG".to_owned(), "C.UTF-8".to_owned()),
        ];
        if let Some(root) = super::winapi::windows_directory() {
            env.push((
                "SystemRoot".to_owned(),
                root.to_string_lossy().into_owned(),
            ));
        }
        if let Some(shell) = resolve_windows_shell_real() {
            env.push((
                "COMSPEC".to_owned(),
                shell.to_string_lossy().into_owned(),
            ));
        }
        env
    }
    #[cfg(not(windows))]
    {
        let _ = (run_home, temp);
        Vec::new()
    }
}

/// Quote one normal Win32 argument using the documented C runtime rules (used for non-shell
/// CreateProcess arguments).
#[cfg_attr(not(windows), allow(dead_code))]
fn quote_windows_arg(arg: &OsStr) -> String {
    let text = arg.to_string_lossy();
    if text.is_empty() {
        return "\"\"".to_owned();
    }
    if !text.chars().any(|c| c == ' ' || c == '\t' || c == '"' || c == '\n') {
        return text.into_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in text.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat('\\').take(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                if backslashes > 0 {
                    out.extend(std::iter::repeat('\\').take(backslashes));
                    backslashes = 0;
                }
                out.push(ch);
            }
        }
    }
    out.extend(std::iter::repeat('\\').take(backslashes * 2));
    out.push('"');
    out
}

/// Build a Windows command line for `program`/`args`. For `cmd.exe /C <script>` the script is
/// passed as `cmd.exe /D /S /C "<script>"` under cmd's own quoting rules (never CRT backslash
/// escaping, which cmd does not interpret); other programs use CRT argument quoting.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_command_line(program: &OsStr, args: &[OsString]) -> String {
    let is_cmd = Path::new(program)
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"));
    if is_cmd
        && args.len() >= 2
        && args[0].to_string_lossy().eq_ignore_ascii_case("/C")
    {
        let script = args[1..]
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        return format!(
            "{} /D /S /C \"{}\"",
            quote_windows_arg(program),
            script
        );
    }
    let mut line = quote_windows_arg(program);
    for arg in args {
        line.push(' ');
        line.push_str(&quote_windows_arg(arg));
    }
    line
}

/// Fail closed when Windows reports a reparse point (symlink/junction) on a path that will be
/// granted access; other systems keep their established canonicalisation checks.
pub fn ensure_not_reparse_point(path: &Path) -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        if super::winapi::is_reparse_point(path) {
            return Err("path is a reparse point; command refused");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    Ok(())
}

/// Pure interpreter lookup with an injected PATH lookup and executable predicate.
pub fn resolve_program_for(
    os: TargetOs,
    name: &str,
    path_lookup: impl Fn(&str) -> Option<PathBuf>,
    is_exec: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if os == TargetOs::Windows {
        let direct = Path::new(name);
        if direct.components().count() > 1 || direct.is_absolute() {
            return (direct.is_absolute() && is_exec(direct)).then(|| direct.to_path_buf());
        }
        let found = path_lookup(name)?;
        return (found.is_absolute() && is_exec(&found)).then_some(found);
    }
    let fixed = Path::new("/usr/bin").join(name);
    if is_exec(&fixed) {
        return Some(fixed);
    }
    let found = path_lookup(name)?;
    (found.is_absolute() && is_exec(&found)).then_some(found)
}

/// Find a script interpreter (`node`, `python3`) as an absolute executable (Windows uses PATH
/// with the OS `PATHEXT` extensions through the portable lookup).
pub fn resolve_program_in_path(name: &str) -> Option<PathBuf> {
    resolve_program_for(
        TargetOs::current(),
        name,
        |name| crate::platform::which::which(name),
        is_executable_file,
    )
}

/// Completion of a failed sandbox process by stderr signature. A failed sandbox-wrapper startup
/// must refuse the command instead of reporting a normal non-zero shell status.
pub fn stderr_indicates_sandbox_failure(stderr: &str, backend: SandboxBackend) -> bool {
    match backend {
        SandboxBackend::Bwrap => stderr.starts_with("bwrap:"),
        SandboxBackend::SandboxExec => stderr.lines().any(|line| {
            let line = line.trim_start();
            line.starts_with("sandbox-exec:") || line.contains("sandbox-exec: sandbox_apply")
        }),
        SandboxBackend::Windows => stderr.lines().any(|line| {
            line.trim_start().starts_with("ada-sandbox:")
        }),
        SandboxBackend::Unsupported => false,
    }
}

/// `&'static str` refusal for callers whose error type is static (tools).
pub fn unavailable_refusal(os: TargetOs, what: &str) -> &'static str {
    match (os, what) {
        (TargetOs::Linux, "command") => "bwrap sandbox is unavailable; command refused",
        (TargetOs::Linux, "code") => "bwrap sandbox is unavailable; code refused",
        (TargetOs::Linux, _) => "bwrap sandbox is unavailable; command refused",
        (TargetOs::MacOs, "command") => {
            "sandbox-exec is unavailable on macOS; command refused"
        }
        (TargetOs::MacOs, "code") => "sandbox-exec is unavailable on macOS; code refused",
        (TargetOs::MacOs, _) => "sandbox-exec is unavailable on macOS; command refused",
        (TargetOs::Windows, "command") => {
            "Windows sandbox is unavailable (required confinement capability is missing); command refused"
        }
        (TargetOs::Windows, "code") => {
            "Windows sandbox is unavailable (required confinement capability is missing); code refused"
        }
        (TargetOs::Windows, _) => {
            "Windows sandbox is unavailable (required confinement capability is missing); command refused"
        }
        (TargetOs::Other, "command") => {
            "sandbox is unavailable on this platform (unsupported OS); command refused"
        }
        (TargetOs::Other, _) => {
            "sandbox is unavailable on this platform (unsupported OS); code refused"
        }
    }
}

pub fn failure_refusal(backend: SandboxBackend, what: &str) -> &'static str {
    match (backend, what) {
        (SandboxBackend::Bwrap, "command") => "bwrap sandbox failed; command refused",
        (SandboxBackend::Bwrap, "code") => "bwrap sandbox failed; code refused",
        (SandboxBackend::SandboxExec, "command") => "sandbox-exec failed; command refused",
        (SandboxBackend::SandboxExec, "code") => "sandbox-exec failed; code refused",
        (SandboxBackend::Windows, "command") => {
            "Windows sandbox failed; command refused"
        }
        (SandboxBackend::Windows, "code") => "Windows sandbox failed; code refused",
        _ => "sandbox failed; command refused",
    }
}

pub fn spawn_failure_refusal(backend: SandboxBackend, what: &str) -> &'static str {
    match (backend, what) {
        (SandboxBackend::Bwrap, "command") => "Cannot start bwrap sandbox; command refused",
        (SandboxBackend::Bwrap, "code") => "Cannot start bwrap sandbox; code refused",
        (SandboxBackend::SandboxExec, "command") => {
            "Cannot start sandbox-exec sandbox; command refused"
        }
        (SandboxBackend::SandboxExec, "code") => {
            "Cannot start sandbox-exec sandbox; code refused"
        }
        (SandboxBackend::Windows, "command") => {
            "Cannot start Windows sandbox; command refused"
        }
        (SandboxBackend::Windows, "code") => "Cannot start Windows sandbox; code refused",
        _ => "Cannot start sandbox; command refused",
    }
}

pub fn failure_message(backend: SandboxBackend, what: &str) -> String {
    match backend {
        SandboxBackend::Bwrap => format!("bwrap sandbox failed; {what} refused"),
        SandboxBackend::SandboxExec => format!("sandbox-exec failed; {what} refused"),
        SandboxBackend::Windows => format!("Windows sandbox failed; {what} refused"),
        SandboxBackend::Unsupported => unavailable_message(TargetOs::current(), what),
    }
}

pub fn spawn_failure_message(backend: SandboxBackend, what: &str) -> String {
    match backend {
        SandboxBackend::Bwrap => format!("Cannot start bwrap sandbox; {what} refused"),
        SandboxBackend::SandboxExec => format!("Cannot start sandbox-exec sandbox; {what} refused"),
        SandboxBackend::Windows => format!("Cannot start Windows sandbox; {what} refused"),
        SandboxBackend::Unsupported => unavailable_message(TargetOs::current(), what),
    }
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn sbpl_string(path: &Path) -> Result<String, String> {
    let text = path.to_string_lossy();
    if text.contains('\0') || text.contains('\n') || text.contains('\r') {
        return Err("Sandbox path contains unsupported control characters".to_owned());
    }
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !path.as_os_str().is_empty() && !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

/// Packaged/system ADA tools roots per OS. These are absolute system locations, never a user
/// home guess; only roots that actually exist are exposed to the sandbox.
pub fn packaged_ada_tools_roots(os: TargetOs) -> Vec<PathBuf> {
    match os {
        TargetOs::Windows => vec![
            PathBuf::from(r"C:\Data\ADA\tools"),
            PathBuf::from(r"C:\ProgramData\ADA\tools"),
        ],
        TargetOs::Linux | TargetOs::MacOs | TargetOs::Other => vec![
            PathBuf::from("/opt/ada/tools"),
            PathBuf::from("/data/tools"),
        ],
    }
}

/// Derive ADA tools roots from real runtime paths resolved by the caller: the current ADA data
/// directory's `tools` folder, the Windows user-local `%LOCALAPPDATA%\ADA\tools` and
/// `%LOCALAPPDATA%\ADA\npm` folders (Windows only), and the packaged system roots. Never derives
/// a hardcoded user home.
pub fn ada_tools_roots_for(
    os: TargetOs,
    data_dir: Option<&Path>,
    local_appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(data) = data_dir.filter(|path| !path.as_os_str().is_empty()) {
        push_unique(&mut roots, data.join("tools"));
    }
    if os == TargetOs::Windows
        && let Some(local) = local_appdata.filter(|path| !path.as_os_str().is_empty())
    {
        push_unique(&mut roots, local.join("ADA").join("tools"));
        push_unique(&mut roots, local.join("ADA").join("npm"));
    }
    for root in packaged_ada_tools_roots(os) {
        push_unique(&mut roots, root);
    }
    roots
}

/// The ADA data folder for a tool runtime's `run-home` (its parent), when the caller follows the
/// `<data>/run-home` layout.
pub(crate) fn data_dir_for_run_home(run_home: &Path) -> Option<&Path> {
    let name = run_home.file_name()?;
    (name == OsStr::new("run-home") || name == OsStr::new("run-scratch"))
        .then(|| run_home.parent())
        .flatten()
}

/// Current-OS tools roots for an already resolved data directory.
pub(crate) fn current_ada_tools_roots_for_data_dir(data_dir: Option<&Path>) -> Vec<PathBuf> {
    let os = TargetOs::current();
    let local = (os == TargetOs::Windows)
        .then(crate::platform::dirs::cache_dir)
        .flatten();
    ada_tools_roots_for(os, data_dir, local.as_deref())
}

/// Existing tools roots that are safe to bind or grant read-only: absolute directories, never the
/// data directory itself or an ancestor of it, never the host root.
pub(crate) fn existing_safe_tools_roots(
    roots: &[PathBuf],
    data_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let data_canonical = data_dir
        .map(|data| data.canonicalize().unwrap_or_else(|_| data.to_path_buf()));
    let mut existing = Vec::new();
    for root in roots {
        if !root.is_absolute() || !root.is_dir() {
            continue;
        }
        let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if canonical.parent().is_none() {
            continue;
        }
        if let Some(data) = &data_canonical
            && (canonical == *data || data.starts_with(&canonical))
        {
            continue;
        }
        push_unique(&mut existing, root.clone());
    }
    existing
}

/// Existing tools roots for the current runtime, deriving the data directory from the run-home
/// parent when present or from `ada_store::data_dir_from_env()` otherwise.
pub(crate) fn existing_ada_tools_roots_for_home(run_home: &Path) -> Vec<PathBuf> {
    let data_dir = data_dir_for_run_home(run_home)
        .map(Path::to_path_buf)
        .or_else(|| ada_store::data_dir_from_env().ok());
    let roots = current_ada_tools_roots_for_data_dir(data_dir.as_deref());
    existing_safe_tools_roots(&roots, data_dir.as_deref())
}

/// Runtime/system locations readable inside every macOS profile: no host root, no host home.
pub const MACOS_RUNTIME_READ_ONLY: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Frameworks",
    "/Library/Apple",
    "/private/etc",
    "/etc",
    "/dev",
    "/opt/homebrew",
];

/// Generate the seatbelt per-OS profile. `(deny default)` plus explicit process/file/network
/// allowances; the real home is never allowed broadly and is explicitly denied when it does not
/// contain an allowed workspace path.
pub fn macos_profile(spec: &SandboxSpec) -> Result<String, String> {
    let tools_roots = existing_ada_tools_roots_for_home(&spec.run_home);
    macos_profile_with_tools_roots(spec, &tools_roots)
}

/// [`macos_profile`] with an explicit tools-root list (pure tests inject their own roots). Tools
/// roots are read-only/executable: they are added to the file-read allowances and never to the
/// write allowances.
pub fn macos_profile_with_tools_roots(
    spec: &SandboxSpec,
    tools_roots: &[PathBuf],
) -> Result<String, String> {
    let root = canonical_or_raw(&spec.root);
    let run_home = canonical_or_raw(&spec.run_home);
    let mut read_paths: Vec<PathBuf> = Vec::new();
    for path in MACOS_RUNTIME_READ_ONLY {
        push_unique(&mut read_paths, PathBuf::from(path));
    }
    push_unique(&mut read_paths, root.clone());
    push_unique(&mut read_paths, run_home.clone());
    if let Some(source) = &spec.readonly_source {
        push_unique(&mut read_paths, canonical_or_raw(source));
    }
    for path in &spec.extra_read_only {
        push_unique(&mut read_paths, canonical_or_raw(path));
    }
    for path in tools_roots {
        push_unique(&mut read_paths, canonical_or_raw(path));
    }
    push_unique(&mut read_paths, canonical_or_raw(&spec.executable));
    if let Some(parent) = spec.executable.parent() {
        let parent = canonical_or_raw(parent);
        if !parent.as_os_str().is_empty() {
            push_unique(&mut read_paths, parent);
        }
    }

    let mut write_paths: Vec<PathBuf> = Vec::new();
    if spec.root_writable {
        push_unique(&mut write_paths, root.clone());
    }
    push_unique(&mut write_paths, run_home.clone());
    for path in &spec.extra_write {
        push_unique(&mut write_paths, canonical_or_raw(path));
    }

    let mut profile = String::new();
    profile.push_str("(version 1)\n");
    profile.push_str(&format!("; ada sandbox profile: {}\n", spec.kind.label()));
    profile.push_str("(deny default)\n");
    profile.push_str("(allow process-fork)\n");
    profile.push_str("(allow process-exec)\n");
    profile.push_str("(allow process-info* (target self))\n");
    profile.push_str("(allow signal (target self))\n");
    profile.push_str("(allow sysctl-read)\n");

    profile.push_str("(allow file-read* (literal \"/\")");
    for path in &read_paths {
        let path = sbpl_string(path)?;
        profile.push_str(&format!(" (subpath {path}) (literal {path})"));
    }
    profile.push_str(")\n");

    if !write_paths.is_empty() {
        profile.push_str("(allow file-write* (literal \"/dev/null\")");
        for path in &write_paths {
            let path = sbpl_string(path)?;
            profile.push_str(&format!(" (subpath {path}) (literal {path})"));
        }
        profile.push_str(")\n");
    }

    if spec.network {
        profile.push_str("(allow network*)\n");
    } else {
        profile.push_str("(deny network*)\n");
    }

    if let Some(home) = &spec.host_home {
        let home = canonical_or_raw(home);
        if home.is_absolute()
            && !read_paths
                .iter()
                .chain(write_paths.iter())
                .any(|allowed| allowed == &home || allowed.starts_with(&home))
        {
            let home = sbpl_string(&home)?;
            profile.push_str(&format!(
                "(deny file-read* file-write* (subpath {home}))\n"
            ));
        }
    }
    Ok(profile)
}

/// Build the `sandbox-exec -f <profile> -- <program> <args...>` command for a macOS spec. The
/// profile is an app-owned temporary file with 0600 permissions, removed when the returned plan
/// is dropped.
pub fn sandbox_exec_plan(
    spec: &SandboxSpec,
    backend_program: &Path,
) -> Result<SandboxPlan, String> {
    let profile = macos_profile(spec)?;
    let mut file = Builder::new()
        .prefix(".ada-sandbox-")
        .suffix(".sb")
        .tempfile()
        .map_err(|_| "Cannot create the sandbox profile".to_owned())?;
    file.write_all(profile.as_bytes())
        .map_err(|_| "Cannot write the sandbox profile".to_owned())?;
    file.flush()
        .map_err(|_| "Cannot flush the sandbox profile".to_owned())?;
    let _ = crate::platform::fs::set_private_file_mode(file.path());
    let mut command = SandboxCommand::new(backend_program);
    command
        .arg("-f")
        .arg(file.path())
        .arg("--")
        .arg(&spec.executable)
        .args(&spec.args);
    Ok(SandboxPlan {
        command,
        profile: Some(file),
    })
}

/// Like [`sandbox_exec_plan`] but stores the 0600 profile inside `dir` (an app-owned directory
/// whose owner removes it, such as a specialist session TempDir) instead of returning a guard.
pub fn sandbox_exec_plan_in(
    spec: &SandboxSpec,
    backend_program: &Path,
    dir: &Path,
) -> Result<SandboxCommand, String> {
    let profile = macos_profile(spec)?;
    let mut file = Builder::new()
        .prefix(".ada-sandbox-")
        .suffix(".sb")
        .tempfile_in(dir)
        .map_err(|_| "Cannot create the sandbox profile".to_owned())?;
    file.write_all(profile.as_bytes())
        .map_err(|_| "Cannot write the sandbox profile".to_owned())?;
    file.flush()
        .map_err(|_| "Cannot flush the sandbox profile".to_owned())?;
    let _ = crate::platform::fs::set_private_file_mode(file.path());
    let (kept, path) = file
        .keep()
        .map_err(|_| "Cannot keep the sandbox profile".to_owned())?;
    drop(kept);
    let mut command = SandboxCommand::new(backend_program);
    command
        .arg("-f")
        .arg(&path)
        .arg("--")
        .arg(&spec.executable)
        .args(&spec.args);
    Ok(command)
}

/// Real system locations resolved on Windows at runtime (injected in pure tests).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowsSystemPaths {
    pub windows_dir: Option<PathBuf>,
    pub system_dir: Option<PathBuf>,
    pub host_home: Option<PathBuf>,
}

/// Pure Windows confinement plan: ephemeral AppContainer SID label, who gets read-only and
/// read/write access, what the real home denies, and whether network is granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsConfinementPlan {
    pub mechanism: WindowsMechanism,
    pub ephemeral_sid: String,
    pub read_only: Vec<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub deny: Vec<PathBuf>,
    pub network: bool,
}

/// Unique ephemeral AppContainer profile/SID label for one execution. It is never reused; the
/// real SID is derived from this label by the Win32 AppContainer API at spawn time.
pub fn ephemeral_windows_sid_label() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("ada.sandbox.{}.{}", std::process::id(), seq)
}

fn is_volume_root(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return true;
    }
    if path.parent().is_none() && path.is_absolute() {
        return true;
    }
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    let bytes = trimmed.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Single Windows path normalisation shared by the planner and winapi: forward/back slashes
/// unified, `\\?\` and `UNC\` prefixes stripped, trailing separators trimmed and lowercased.
pub(crate) fn normalize_windows_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
    let text = if let Some(unc) = text.strip_prefix("UNC\\") {
        format!("\\\\{unc}")
    } else {
        text.to_owned()
    };
    text.trim_end_matches('\\').to_ascii_lowercase()
}

fn equivalent_final(a: &Path, b: &Path) -> bool {
    normalize_windows_path(a) == normalize_windows_path(b)
}

/// Whether `path` equals `root` or is below it, using the shared Windows normalisation.
pub(crate) fn windows_path_is_within(root: &Path, path: &Path) -> bool {
    let root = normalize_windows_path(root);
    let path = normalize_windows_path(path);
    path == root || path.starts_with(&format!("{root}\\"))
}

/// Compute the Windows confinement plan with an injected final-path resolver (reparse points and
/// junctions included). Fails closed on volume roots, system directories, a real home granted
/// broadly and reparse escapes.
pub fn windows_confinement_plan(
    spec: &SandboxSpec,
    mechanism: WindowsMechanism,
    system: &WindowsSystemPaths,
    resolve_final: impl Fn(&Path) -> Result<PathBuf, String>,
) -> Result<WindowsConfinementPlan, String> {
    let tools_roots = existing_ada_tools_roots_for_home(&spec.run_home);
    windows_confinement_plan_with_tools_roots(
        spec,
        mechanism,
        system,
        &tools_roots,
        resolve_final,
    )
}

/// [`windows_confinement_plan`] with an explicit tools-root list (pure tests inject their own
/// roots). Tools roots get read/execute ACEs for the ephemeral SID and are never writable; the
/// rest of the ADA data directory gets no ACE.
pub fn windows_confinement_plan_with_tools_roots(
    spec: &SandboxSpec,
    mechanism: WindowsMechanism,
    system: &WindowsSystemPaths,
    tools_roots: &[PathBuf],
    resolve_final: impl Fn(&Path) -> Result<PathBuf, String>,
) -> Result<WindowsConfinementPlan, String> {
    let windows_dir = system.windows_dir.as_deref();
    let system_dir = system.system_dir.as_deref();
    let host_home = spec.host_home.as_deref().or(system.host_home.as_deref());
    let in_system = |path: &Path| {
        [windows_dir, system_dir]
            .into_iter()
            .flatten()
            .any(|dir| windows_path_is_within(dir, path))
    };
    let home_broad = |path: &Path| {
        host_home.is_some_and(|home| windows_path_is_within(path, home))
    };
    let check_base = |path: &Path, label: &str| -> Result<PathBuf, String> {
        if !path.is_absolute() || is_volume_root(path) {
            return Err(format!(
                "Windows sandbox refused: {label} is not an absolute non-root path"
            ));
        }
        let final_path = resolve_final(path)?;
        if !final_path.is_absolute() || is_volume_root(&final_path) {
            return Err(format!(
                "Windows sandbox refused: {label} resolves to an invalid root"
            ));
        }
        if !equivalent_final(path, &final_path) {
            return Err(format!(
                "Windows sandbox refused: {label} resolves through a reparse point or symlink outside the allowed path"
            ));
        }
        Ok(path.to_path_buf())
    };
    let check_read_only = |path: &Path, label: &str| -> Result<PathBuf, String> {
        let checked = check_base(path, label)?;
        if home_broad(&checked) {
            return Err(format!(
                "Windows sandbox refused: {label} grants broad access to the real home"
            ));
        }
        Ok(checked)
    };
    let check_writable = |path: &Path, label: &str| -> Result<PathBuf, String> {
        let checked = check_base(path, label)?;
        if in_system(&checked) {
            return Err(format!(
                "Windows sandbox refused: {label} is inside a system directory"
            ));
        }
        if home_broad(&checked) {
            return Err(format!(
                "Windows sandbox refused: {label} grants broad access to the real home"
            ));
        }
        Ok(checked)
    };
    let check_tools_root = |path: &Path, label: &str| -> Result<PathBuf, String> {
        let checked = check_base(path, label)?;
        if let Some(home) = host_home
            && windows_path_is_within(&checked, home)
        {
            // Granting the home itself or an ancestor of it would expose the whole profile; a
            // narrow directory below the home (Windows `%LOCALAPPDATA%\ADA\tools`) is allowed.
            return Err(format!(
                "Windows sandbox refused: {label} grants broad access to the real home"
            ));
        }
        Ok(checked)
    };

    // The workspace is always validated against roots/system, whether writable or read-only.
    let root = check_base(&spec.root, "the workspace")?;
    if in_system(&root) {
        return Err("Windows sandbox refused: the workspace is inside a system directory".to_owned());
    }
    if spec.root_writable && home_broad(&root) {
        return Err(
            "Windows sandbox refused: the workspace grants broad access to the real home"
                .to_owned(),
        );
    }

    let mut read_only: Vec<PathBuf> = Vec::new();
    let mut writable: Vec<PathBuf> = Vec::new();
    for (dir, label) in [(windows_dir, "the Windows directory"), (system_dir, "the system directory")] {
        if let Some(dir) = dir {
            let checked = check_base(dir, label)?;
            push_unique(&mut read_only, checked);
        }
    }
    if spec.root_writable {
        push_unique(&mut writable, check_writable(&root, "the workspace")?);
    } else {
        push_unique(&mut read_only, check_read_only(&root, "the workspace")?);
    }
    push_unique(
        &mut writable,
        check_writable(&spec.run_home, "the run home")?,
    );
    for path in &spec.extra_write {
        push_unique(&mut writable, check_writable(path, "an extra writable mount")?);
    }
    if let Some(source) = &spec.readonly_source {
        push_unique(
            &mut read_only,
            check_read_only(source, "the read-only source")?,
        );
    }
    for path in &spec.extra_read_only {
        push_unique(
            &mut read_only,
            check_read_only(path, "an extra read-only mount")?,
        );
    }
    for path in tools_roots {
        push_unique(
            &mut read_only,
            check_tools_root(path, "an ADA tools root")?,
        );
    }
    push_unique(
        &mut read_only,
        check_read_only(&spec.executable, "the executable")?,
    );
    if let Some(parent) = spec.executable.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        push_unique(
            &mut read_only,
            check_read_only(parent, "the executable folder")?,
        );
    }
    // A path already writable also needs read access through its write ACE; drop redundant RO
    // entries below a writable root so no conflicting duplicate ACE is requested.
    read_only.retain(|path| {
        !writable
            .iter()
            .any(|w| path == w || path.starts_with(w))
    });

    let mut deny: Vec<PathBuf> = Vec::new();
    if let Some(home) = host_home {
        let allowed_at_or_below_home = read_only
            .iter()
            .chain(writable.iter())
            .any(|allowed| windows_path_is_within(home, allowed));
        if !allowed_at_or_below_home {
            push_unique(&mut deny, home.to_path_buf());
        }
    }

    Ok(WindowsConfinementPlan {
        mechanism,
        ephemeral_sid: ephemeral_windows_sid_label(),
        read_only,
        writable,
        deny,
        network: spec.network,
    })
}

#[cfg(windows)]
fn real_windows_system_paths() -> WindowsSystemPaths {
    WindowsSystemPaths {
        windows_dir: super::winapi::windows_directory(),
        system_dir: super::winapi::system_directory(),
        host_home: super::winapi::user_profile(),
    }
}

/// Standard I/O mode for a sandboxed child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxStdio {
    Inherit,
    Piped,
    Null,
}

impl SandboxStdio {
    fn into_stdio(self) -> Stdio {
        match self {
            Self::Inherit => Stdio::inherit(),
            Self::Piped => Stdio::piped(),
            Self::Null => Stdio::null(),
        }
    }
}

/// Builds a sandboxed command with a small, OS-neutral builder surface. Unix delegates to
/// `std::process::Command`; Windows creates the process suspended with the selected confinement
/// token/AppContainer, assigns it to a job object and resumes it only after verification.
pub struct SandboxCommand {
    program: OsString,
    args: Vec<OsString>,
    env_clear: bool,
    envs: BTreeMap<OsString, Option<OsString>>,
    current_dir: Option<PathBuf>,
    stdin: SandboxStdio,
    stdout: SandboxStdio,
    stderr: SandboxStdio,
    new_process_group: bool,
    allow_unconfined: bool,
    #[cfg(windows)]
    confinement: Option<WindowsConfinementRequest>,
}

#[cfg(windows)]
struct WindowsConfinementRequest {
    spec: SandboxSpec,
}

impl SandboxCommand {
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            program: program.as_ref().to_os_string(),
            args: Vec::new(),
            env_clear: false,
            envs: BTreeMap::new(),
            current_dir: None,
            stdin: SandboxStdio::Inherit,
            stdout: SandboxStdio::Inherit,
            stderr: SandboxStdio::Inherit,
            new_process_group: false,
            allow_unconfined: false,
            #[cfg(windows)]
            confinement: None,
        }
    }

    /// Explicitly direct launcher for the one legacy path that runs a specialist without a
    /// workspace; never used for confined gates.
    pub fn new_unconfined(program: impl AsRef<OsStr>) -> Self {
        let mut command = Self::new(program);
        command.allow_unconfined = true;
        command
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.args.push(arg.as_ref().to_os_string());
        }
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.envs.insert(
            key.as_ref().to_os_string(),
            Some(value.as_ref().to_os_string()),
        );
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (key, value) in vars {
            self.env(key, value);
        }
        self
    }

    pub fn env_clear(&mut self) -> &mut Self {
        self.env_clear = true;
        self
    }

    pub fn env_remove(&mut self, key: impl AsRef<OsStr>) -> &mut Self {
        self.envs.insert(key.as_ref().to_os_string(), None);
        self
    }

    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.current_dir = Some(dir.as_ref().to_path_buf());
        self
    }

    pub fn stdin(&mut self, mode: SandboxStdio) -> &mut Self {
        self.stdin = mode;
        self
    }

    pub fn stdout(&mut self, mode: SandboxStdio) -> &mut Self {
        self.stdout = mode;
        self
    }

    pub fn stderr(&mut self, mode: SandboxStdio) -> &mut Self {
        self.stderr = mode;
        self
    }

    /// Request a new process group on Unix; Windows uses the job object instead.
    pub fn new_process_group(&mut self) -> &mut Self {
        self.new_process_group = true;
        self
    }

    pub fn get_program(&self) -> &OsStr {
        &self.program
    }

    pub fn get_args(&self) -> impl Iterator<Item = &OsStr> {
        self.args.iter().map(OsString::as_os_str)
    }

    pub fn get_envs(&self) -> impl Iterator<Item = (&OsStr, Option<&OsStr>)> {
        self.envs
            .iter()
            .map(|(key, value)| (key.as_os_str(), value.as_deref()))
    }

    /// Whether this command requests its own process group on Unix (or the job on Windows).
    pub fn requests_process_group(&self) -> bool {
        self.new_process_group
    }

    /// Attach real Windows confinement. Selection is revalidated with the spec's network policy
    /// so a caller can never downgrade to an unconfined launch; on non-Windows builds this is a
    /// honest refusal because the branch is never meant to execute there.
    pub fn confine_windows(
        &mut self,
        spec: &SandboxSpec,
        resolved: &ResolvedBackend,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            if resolved.backend != SandboxBackend::Windows {
                return Err("Windows sandbox is unavailable: wrong backend; command refused".into());
            }
            let probe = resolved
                .capabilities
                .ok_or_else(|| "Windows sandbox is unavailable: capability probe missing; command refused".to_owned())?;
            let _mechanism = select_windows_mechanism(&probe, spec.network)?;
            self.confinement = Some(WindowsConfinementRequest { spec: spec.clone() });
            self.allow_unconfined = false;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (spec, resolved);
            Err("Windows sandbox is unavailable on this build; command refused".to_owned())
        }
    }

    #[cfg(windows)]
    fn resolved_env(&self) -> Vec<(OsString, OsString)> {
        self.envs
            .iter()
            .filter_map(|(key, value)| value.clone().map(|value| (key.clone(), value)))
            .collect()
    }

    fn build_std_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args);
        if self.env_clear {
            command.env_clear();
        }
        for (key, value) in &self.envs {
            match value {
                Some(value) => {
                    command.env(key, value);
                }
                None => {
                    command.env_remove(key);
                }
            }
        }
        if let Some(dir) = &self.current_dir {
            command.current_dir(dir);
        }
        command
            .stdin(self.stdin.into_stdio())
            .stdout(self.stdout.into_stdio())
            .stderr(self.stderr.into_stdio());
        // Must precede `set_new_process_group`: `creation_flags` overwrites previous flags.
        super::process::hide_console_window(&mut command);
        if self.new_process_group {
            super::process::set_new_process_group(&mut command);
        }
        command
    }

    pub fn spawn(&mut self) -> io::Result<SandboxChild> {
        #[cfg(not(windows))]
        {
            let mut command = self.build_std_command();
            let child = command.spawn()?;
            Ok(SandboxChild::from_std(child))
        }
        #[cfg(windows)]
        {
            if self.confinement.is_none() {
                if !self.allow_unconfined {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "ada-sandbox: Windows confinement was not configured; command refused",
                    ));
                }
                let mut command = self.build_std_command();
                let child = command.spawn()?;
                return Ok(SandboxChild::from_std(child));
            }
            SandboxChild::spawn_confined_windows(self)
        }
    }

    pub fn output(&mut self) -> io::Result<SandboxOutput> {
        let previous_stdout = self.stdout;
        let previous_stderr = self.stderr;
        self.stdout = SandboxStdio::Piped;
        self.stderr = SandboxStdio::Piped;
        let result = (|| {
            let mut child = self.spawn()?;
            let mut stdout = Vec::new();
            if let Some(mut reader) = child.stdout.take() {
                reader.read_to_end(&mut stdout)?;
            }
            let mut stderr = Vec::new();
            if let Some(mut reader) = child.stderr.take() {
                reader.read_to_end(&mut stderr)?;
            }
            let status = child.wait()?;
            Ok(SandboxOutput {
                status,
                stdout,
                stderr,
            })
        })();
        self.stdout = previous_stdout;
        self.stderr = previous_stderr;
        result
    }
}

impl std::fmt::Debug for SandboxCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SandboxCommand {{ program: {:?}, args: {:?}, env_clear: {}, envs: {:?} }}",
            self.program, self.args, self.env_clear, self.envs
        )?;
        if self.env_clear {
            write!(f, " env -i")?;
        }
        Ok(())
    }
}

/// Exit status abstraction shared by the std child on Unix and the confined Windows handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxExitStatus {
    code: Option<i32>,
}

impl SandboxExitStatus {
    pub fn code(&self) -> Option<i32> {
        self.code
    }

    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub fn from_std(status: std::process::ExitStatus) -> Self {
        Self { code: status.code() }
    }
}

impl std::fmt::Display for SandboxExitStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.code {
            Some(code) => write!(f, "exit status: {code}"),
            None => write!(f, "exit status: terminated by signal"),
        }
    }
}

pub struct SandboxOutput {
    pub status: SandboxExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub struct SandboxStdin(Box<dyn Write + Send>);

impl SandboxStdin {
    pub fn new(inner: Box<dyn Write + Send>) -> Self {
        Self(inner)
    }
}

impl Write for SandboxStdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub struct SandboxStdout(Box<dyn Read + Send>);

impl SandboxStdout {
    pub fn new(inner: Box<dyn Read + Send>) -> Self {
        Self(inner)
    }
}

impl Read for SandboxStdout {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

pub struct SandboxStderr(Box<dyn Read + Send>);

impl SandboxStderr {
    pub fn new(inner: Box<dyn Read + Send>) -> Self {
        Self(inner)
    }
}

impl Read for SandboxStderr {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// A running sandboxed child. Dropping it on Windows terminates the job, restores ACLs and
/// removes the ephemeral SID/AppContainer profile.
pub struct SandboxChild {
    #[cfg(not(windows))]
    inner: std::process::Child,
    #[cfg(windows)]
    inner: Option<std::process::Child>,
    #[cfg(windows)]
    confined: Option<super::winapi::ConfinedProcess>,
    pub stdin: Option<SandboxStdin>,
    pub stdout: Option<SandboxStdout>,
    pub stderr: Option<SandboxStderr>,
    pid: u32,
}

impl SandboxChild {
    #[cfg(not(windows))]
    fn from_std(mut child: std::process::Child) -> Self {
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .map(|inner| SandboxStdin::new(Box::new(inner)));
        let stdout = child
            .stdout
            .take()
            .map(|inner| SandboxStdout::new(Box::new(inner)));
        let stderr = child
            .stderr
            .take()
            .map(|inner| SandboxStderr::new(Box::new(inner)));
        Self {
            inner: child,
            stdin,
            stdout,
            stderr,
            pid,
        }
    }

    #[cfg(windows)]
    fn from_std(mut child: std::process::Child) -> Self {
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .map(|inner| SandboxStdin::new(Box::new(inner)));
        let stdout = child
            .stdout
            .take()
            .map(|inner| SandboxStdout::new(Box::new(inner)));
        let stderr = child
            .stderr
            .take()
            .map(|inner| SandboxStderr::new(Box::new(inner)));
        Self {
            inner: Some(child),
            confined: None,
            stdin,
            stdout,
            stderr,
            pid,
        }
    }

    #[cfg(windows)]
    fn spawn_confined_windows(command: &SandboxCommand) -> io::Result<Self> {
        let request = command
            .confinement
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "ada-sandbox: missing confinement"))?;
        let probe = super::winapi::probe_confinement();
        let mechanism = select_windows_mechanism(&probe, request.spec.network)
            .map_err(|message| io::Error::new(io::ErrorKind::PermissionDenied, message))?;
        let system = real_windows_system_paths();
        let plan = windows_confinement_plan(&request.spec, mechanism, &system, |path| {
            super::winapi::resolved_final_path(path)
        })
        .map_err(|message| io::Error::new(io::ErrorKind::PermissionDenied, message))?;
        let env = command.resolved_env();
        let mut spawned = super::winapi::spawn_confined(
            &plan,
            &command.program,
            &command.args,
            command.current_dir.as_deref(),
            &env,
            command.stdin,
            command.stdout,
            command.stderr,
        )
        .map_err(|message| io::Error::new(io::ErrorKind::PermissionDenied, message))?;
        let pid = spawned.pid;
        let job_kill = spawned.kill_handle();
        register_confined_killer(pid, job_kill);
        let stdin = spawned.stdin.take().map(|handle| {
            let file = handle.into_file();
            SandboxStdin::new(Box::new(file))
        });
        let stdout = spawned.stdout.take().map(|handle| {
            let file = handle.into_file();
            SandboxStdout::new(Box::new(file))
        });
        let stderr = spawned.stderr.take().map(|handle| {
            let file = handle.into_file();
            SandboxStderr::new(Box::new(file))
        });
        Ok(Self {
            inner: None,
            confined: Some(spawned),
            stdin,
            stdout,
            stderr,
            pid,
        })
    }

    pub fn id(&self) -> u32 {
        self.pid
    }

    pub fn try_wait(&mut self) -> io::Result<Option<SandboxExitStatus>> {
        #[cfg(not(windows))]
        {
            self.inner
                .try_wait()
                .map(|status| status.map(SandboxExitStatus::from_std))
        }
        #[cfg(windows)]
        {
            if let Some(confined) = &mut self.confined {
                return confined.try_wait().map(|status| {
                    status.map(|code| SandboxExitStatus { code: Some(code) })
                });
            }
            match self.inner.as_mut() {
                Some(child) => child
                    .try_wait()
                    .map(|status| status.map(SandboxExitStatus::from_std)),
                None => Ok(Some(SandboxExitStatus { code: Some(0) })),
            }
        }
    }

    pub fn wait(&mut self) -> io::Result<SandboxExitStatus> {
        #[cfg(not(windows))]
        {
            self.inner.wait().map(SandboxExitStatus::from_std)
        }
        #[cfg(windows)]
        {
            if let Some(confined) = &mut self.confined {
                return confined
                    .wait()
                    .map(|code| SandboxExitStatus { code: Some(code) });
            }
            match self.inner.as_mut() {
                Some(child) => child.wait().map(SandboxExitStatus::from_std),
                None => Ok(SandboxExitStatus { code: Some(0) }),
            }
        }
    }
}

impl Drop for SandboxChild {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            unregister_confined_killer(self.pid);
        }
    }
}

fn confined_killers() -> &'static Mutex<HashMap<u32, Arc<dyn Fn() + Send + Sync>>> {
    static KILLERS: OnceLock<Mutex<HashMap<u32, Arc<dyn Fn() + Send + Sync>>>> = OnceLock::new();
    KILLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(windows)]
fn register_confined_killer(pid: u32, kill: Arc<dyn Fn() + Send + Sync>) {
    confined_killers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(pid, kill);
}

#[cfg(windows)]
fn unregister_confined_killer(pid: u32) {
    confined_killers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&pid);
}

/// Terminate the confined job registered for `pid`, if any. Returns true when a job handled the
/// kill so callers can skip the `taskkill /T` fallback.
pub fn kill_confined_tree(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let killer = confined_killers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&pid)
        .cloned();
    if let Some(kill) = killer {
        kill();
        return true;
    }
    false
}

/// One cleanup step of the Windows confinement guard, in the exact order the RAII guard must
/// execute it: suspended process first, then the job, restored ACLs in reverse application order,
/// deleted AppContainer profile and finally the freed ephemeral SID.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowsCleanupAction {
    TerminateSuspended,
    TerminateJob,
    RestoreAcl(PathBuf),
    DeleteProfile(String),
    FreeSid,
}

/// Pure state machine of the Windows guard: which resources were acquired and how cleanup must
/// unwind them. `platform::winapi` records the real acquisitions here and consumes
/// [`Self::cleanup_actions`] on drop; tests drive the same transitions with injected operations.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WindowsGuardState {
    applied_acls: Vec<PathBuf>,
    profile: Option<String>,
    sid: bool,
    job: bool,
    suspended: bool,
    assigned: bool,
    resumed: bool,
    cleaned: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl WindowsGuardState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_profile(&mut self, name: String) {
        self.profile = Some(name);
        self.cleaned = false;
    }

    pub fn record_sid(&mut self) {
        self.sid = true;
    }

    pub fn record_job(&mut self) {
        self.job = true;
    }

    pub fn record_acl(&mut self, path: PathBuf) {
        self.applied_acls.push(path);
    }

    pub fn record_spawn_suspended(&mut self) {
        self.suspended = true;
        self.assigned = false;
        self.resumed = false;
    }

    pub fn mark_job_assigned(&mut self) {
        self.assigned = true;
    }

    pub fn mark_resumed(&mut self) {
        self.suspended = false;
        self.assigned = true;
        self.resumed = true;
    }

    pub fn mark_suspended_terminated(&mut self) {
        self.suspended = false;
    }

    pub fn is_resumed(&self) -> bool {
        self.resumed
    }

    pub fn cleanup_actions(&mut self) -> Vec<WindowsCleanupAction> {
        if self.cleaned {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if self.suspended {
            actions.push(WindowsCleanupAction::TerminateSuspended);
            self.suspended = false;
        }
        if self.job {
            actions.push(WindowsCleanupAction::TerminateJob);
            self.job = false;
        }
        for path in self.applied_acls.drain(..).rev() {
            actions.push(WindowsCleanupAction::RestoreAcl(path));
        }
        if let Some(name) = self.profile.take() {
            actions.push(WindowsCleanupAction::DeleteProfile(name));
        }
        if self.sid {
            actions.push(WindowsCleanupAction::FreeSid);
            self.sid = false;
        }
        self.assigned = false;
        self.resumed = false;
        self.cleaned = true;
        actions
    }
}

/// Injected cleanup operations used by the pure guard state machine and tests.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) trait WindowsCleanupOps {
    fn terminate_suspended(&mut self);
    fn terminate_job(&mut self);
    fn restore_acl(&mut self, path: &Path) -> Result<(), String>;
    fn delete_profile(&mut self, name: &str);
    fn free_sid(&mut self);
}

/// Injected preparation/spawn operations for the pure guard lifecycle machine.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) trait WindowsConfinementOps: WindowsCleanupOps {
    fn create_profile(&mut self, name: &str) -> Result<(), String>;
    fn create_job(&mut self) -> Result<(), String>;
    fn apply_acl(&mut self, path: &Path) -> Result<(), String>;
    fn spawn_suspended(&mut self) -> Result<(), String>;
    fn assign_job(&mut self) -> Result<(), String>;
    fn resume(&mut self) -> Result<(), String>;
}

/// Replay the guard cleanup actions through injected operations, retrying a failed ACL restore
/// once and reporting paths that still failed.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn run_windows_cleanup(
    state: &mut WindowsGuardState,
    ops: &mut impl WindowsCleanupOps,
) -> Vec<(PathBuf, String)> {
    let mut failures = Vec::new();
    for action in state.cleanup_actions() {
        match action {
            WindowsCleanupAction::TerminateSuspended => ops.terminate_suspended(),
            WindowsCleanupAction::TerminateJob => ops.terminate_job(),
            WindowsCleanupAction::RestoreAcl(path) => {
                let mut last_error = String::new();
                let mut restored = false;
                for _ in 0..2 {
                    match ops.restore_acl(&path) {
                        Ok(()) => {
                            restored = true;
                            break;
                        }
                        Err(error) => last_error = error,
                    }
                }
                if !restored {
                    failures.push((path, last_error));
                }
            }
            WindowsCleanupAction::DeleteProfile(name) => ops.delete_profile(&name),
            WindowsCleanupAction::FreeSid => ops.free_sid(),
        }
    }
    failures
}

/// Pure guard lifecycle: profile, job, ACLs, suspended spawn, job assignment and resume, with
/// fail-closed rollback through the same cleanup state machine on every failure path.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn run_windows_confinement_lifecycle(
    profile_name: &str,
    acl_paths: &[PathBuf],
    ops: &mut impl WindowsConfinementOps,
) -> Result<WindowsGuardState, String> {
    let mut state = WindowsGuardState::new();
    ops.create_profile(profile_name)?;
    state.record_profile(profile_name.to_owned());
    state.record_sid();
    if let Err(error) = ops.create_job() {
        let _ = run_windows_cleanup(&mut state, ops);
        return Err(error);
    }
    state.record_job();
    for path in acl_paths {
        if let Err(error) = ops.apply_acl(path) {
            let _ = run_windows_cleanup(&mut state, ops);
            return Err(error);
        }
        state.record_acl(path.clone());
    }
    if let Err(error) = ops.spawn_suspended() {
        let _ = run_windows_cleanup(&mut state, ops);
        return Err(error);
    }
    state.record_spawn_suspended();
    if let Err(error) = ops.assign_job() {
        ops.terminate_suspended();
        state.mark_suspended_terminated();
        let _ = run_windows_cleanup(&mut state, ops);
        return Err(error);
    }
    state.mark_job_assigned();
    if let Err(error) = ops.resume() {
        ops.terminate_suspended();
        state.mark_suspended_terminated();
        let _ = run_windows_cleanup(&mut state, ops);
        return Err(error);
    }
    state.mark_resumed();
    Ok(state)
}

/// The hard-denied privilege programs by OS.
pub fn privilege_programs(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::Windows => &[
            "sudo", "su", "doas", "pkexec", "runas", "runuser", "setpriv", "capsh", "nsenter",
            "unshare",
        ],
        TargetOs::Linux | TargetOs::MacOs | TargetOs::Other => &[
            "sudo", "su", "doas", "pkexec", "runuser", "setpriv", "capsh", "nsenter", "unshare",
        ],
    }
}

/// Sensitive path tokens that hard-denial scans reject per OS (fail-closed).
pub fn sensitive_shell_tokens(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::Linux => &[
            "/proc",
            "/sys",
            ".config/ada",
            "ada.db",
        ],
        TargetOs::MacOs => &[
            "/proc",
            ".config/ada",
            "library/application support/ada",
            "ada.db",
        ],
        TargetOs::Windows => &[
            "system32",
            "program files",
            "userprofile",
            "appdata",
            ".config/ada",
            "ada.db",
        ],
        TargetOs::Other => &[
            "/proc",
            ".config/ada",
            "userprofile",
            "appdata",
            "program files",
            "system32",
            "ada.db",
        ],
    }
}

/// Root/system prefixes that recursive destructive commands must not target.
pub fn dangerous_root_prefixes(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::Windows => &[
            "c:\\", "c:/", "/windows", "/program files", "/program files (x86)", "/system32",
            "/users", "/userprofile", "/appdata", "/proc", "/sys",
        ],
        TargetOs::Linux | TargetOs::MacOs | TargetOs::Other => &[
            "/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/var", "/boot", "/dev", "/home",
            "/root", "/proc", "/sys",
        ],
    }
}

/// Normalizes a shell path token for dangerous-target comparison: backslashes become forward
/// slashes and duplicate separators collapse. `..` stays untouched; traversal remains the
/// sandbox's responsibility.
fn normalize_shell_target(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let mut last_separator = false;
    for ch in token.chars() {
        let lower = ch.to_ascii_lowercase();
        let normalized = if lower == '\\' { '/' } else { lower };
        if normalized == '/' {
            if last_separator {
                continue;
            }
            last_separator = true;
        } else {
            last_separator = false;
        }
        out.push(normalized);
    }
    out
}

fn strip_windows_drive_root(normalized: &str) -> Option<&str> {
    let bytes = normalized.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_lowercase() && bytes[1] == b':')
        .then(|| &normalized[2..])
}

fn target_components(rest: &str) -> Vec<&str> {
    rest.split('/').filter(|part| !part.is_empty()).collect()
}

fn home_family_dangerous(components: &[&str]) -> bool {
    // `/home`, `/home/*`, `/home/<user>` and `/home/<user>/*` (and `/Users`/`/users`
    // equivalents) are protected; deeper descendants are ordinary sandboxed project work.
    if components.len() < 2 {
        return true;
    }
    let user = components[1];
    if user == "*"
        || user == ".."
        || user.chars().any(|c| matches!(c, '*' | '?' | '['))
    {
        return true;
    }
    if components.len() == 2 {
        return true;
    }
    if components.iter().any(|component| *component == "..") {
        return true;
    }
    components[2] == "*"
}

fn protected_system_trees(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::Windows => &[
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "system32",
            "proc",
            "sys",
            "userprofile",
            "appdata",
        ],
        TargetOs::MacOs => &[
            "etc", "usr", "bin", "sbin", "lib", "var", "boot", "dev", "proc", "sys", "root",
            "system", "library", "applications", "private", "volumes",
        ],
        TargetOs::Linux => &[
            "etc", "usr", "bin", "sbin", "lib", "var", "boot", "dev", "proc", "sys", "root",
        ],
        TargetOs::Other => &[
            "etc", "usr", "bin", "sbin", "lib", "var", "boot", "dev", "proc", "sys", "root",
            "system", "library", "applications", "private", "volumes", "windows",
            "program files", "program files (x86)", "programdata", "system32", "userprofile",
            "appdata",
        ],
    }
}

/// True when a shell token targets a protected root, a user's home directory itself, or a glob
/// covering one. Deeper descendants inside home directories (projects, worktrees, builds) are
/// allowed; system trees keep their whole subtrees protected. The token is compared
/// case-insensitively with normalized separators.
pub fn is_dangerous_destructive_target(token: &str, os: TargetOs) -> bool {
    let normalized = normalize_shell_target(token);
    if normalized.is_empty() {
        return false;
    }
    let components: Vec<&str> = if let Some(rest) = strip_windows_drive_root(&normalized) {
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        if rest.is_empty() {
            return true;
        }
        target_components(rest)
    } else if let Some(rest) = normalized.strip_prefix('/') {
        if rest.is_empty() {
            return true;
        }
        target_components(rest)
    } else {
        return false;
    };
    let Some(first) = components.first().copied() else {
        return true;
    };
    if first == "*" {
        return true;
    }
    if first == "home" || first == "users" {
        return home_family_dangerous(&components);
    }
    protected_system_trees(os).contains(&first)
}

/// Host system/session paths that a harness mount may never expose. Includes the Linux session
/// sockets, macOS system trees and Windows system tokens.
pub fn harness_forbidden_paths(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::MacOs => &[
            "/proc",
            "/sys",
            "/dev",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc",
            "/var",
            "/run",
            "/boot",
            "/tmp/.X11-unix",
            "/tmp/.XIM-unix",
            "/tmp/.ICE-unix",
            "/tmp/.font-unix",
            "/private",
            "/System",
            "/Library",
            "/Applications",
            "/Volumes",
        ],
        TargetOs::Windows => &[
            "/proc",
            "/sys",
            "/dev",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc",
            "/var",
            "/run",
            "/boot",
            "/tmp/.X11-unix",
            "/tmp/.XIM-unix",
            "/tmp/.ICE-unix",
            "/tmp/.font-unix",
            "/windows",
            "/program files",
            "/program files (x86)",
            "/programdata",
            "/system32",
            "/users",
            "/appdata",
        ],
        TargetOs::Linux | TargetOs::Other => &[
            "/proc",
            "/sys",
            "/dev",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc",
            "/var",
            "/run",
            "/boot",
            "/tmp/.X11-unix",
            "/tmp/.XIM-unix",
            "/tmp/.ICE-unix",
            "/tmp/.font-unix",
        ],
    }
}

/// Sensitive entries under the real home denied to harness mounts, per OS.
pub fn harness_sensitive_home_paths(os: TargetOs) -> &'static [&'static str] {
    match os {
        TargetOs::MacOs => &[
            ".ssh",
            ".gnupg",
            ".local/share/keyrings",
            ".password-store",
            ".aws",
            ".kube",
            ".docker",
            ".Xauthority",
            ".ICEauthority",
            ".config/ada",
            "Library/Keychains",
            "Library/Application Support/ADA",
        ],
        TargetOs::Windows => &[
            ".ssh",
            ".gnupg",
            ".password-store",
            ".aws",
            ".kube",
            ".docker",
            "AppData",
            "NTUSER.DAT",
        ],
        TargetOs::Linux | TargetOs::Other => &[
            ".ssh",
            ".gnupg",
            ".local/share/keyrings",
            ".password-store",
            ".aws",
            ".kube",
            ".docker",
            ".Xauthority",
            ".ICEauthority",
            ".config/ada",
        ],
    }
}

