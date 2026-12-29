//! Specialist runtimes that are a command-line program of their own instead of a provider's chat
//! API. Each module ports one file of the legacy `src/main/specialist/`: the argv of its CLI, the
//! protocol it prints on stdout, and the events the harness records from it.
//!
//! `agy`, `claude`, `codex`, `cursor`, `opencode` and `commandcode` each have their runner here,
//! over the same contract of `codex.rs` (`program()`, `Run`, `run()` and `StreamEvent`).
pub(crate) mod agy;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod commandcode;
pub(crate) mod cursor;
pub(crate) mod opencode;

use std::{
    env,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

use tempfile::{NamedTempFile, TempDir};

use crate::patch::WorkspaceCopy;
use crate::platform::dirs::TargetOs;
use crate::platform::fs::ConfinedDir;
use crate::platform::sandbox::{self, ProfileKind, SandboxBackend, SandboxSpec};

pub(crate) const REA_MOUNT: &str = "/opt/rea";
pub(crate) const REA_ENTRYPOINT: &str = crate::detection::rea::REA_ENTRYPOINT;
pub(crate) const GHIDRA_MOUNT: &str = "/opt/ghidra";

/// Resolves a CLI executable with the portable `which` rules (`PATH`, OS separator and
/// `PATHEXT`/extensions on Windows, usual install folders). `None` stays honest.
pub(crate) fn cli_program_path(name: &str) -> Option<PathBuf> {
    crate::platform::which::which(name)
        .or_else(|| {
            crate::runtime_env::current()
                .tools
                .detect(name)
                .and_then(|tool| tool.path)
        })
}

/// Detected executable path when present, otherwise the bare command name so spawn/missing
/// reporting still names the absent CLI.
pub(crate) fn cli_program_or_name(name: &str) -> PathBuf {
    cli_program_path(name).unwrap_or_else(|| PathBuf::from(name))
}

/// Whether a CLI is installed, via catalog/which with OS extensions and separators.
pub(crate) fn cli_available(name: &str) -> bool {
    cli_program_path(name).is_some()
}

/// Detected user home folder of this OS (USERPROFILE/HOME), never invented.
pub(crate) fn user_home() -> Option<PathBuf> {
    crate::platform::dirs::home_dir()
}

/// Neutral label for a CLI configuration folder under the detected home.
pub(crate) fn config_folder(parts: &[&str]) -> String {
    match user_home() {
        Some(home) => {
            let mut path = home;
            for part in parts {
                path = path.join(part);
            }
            path.display().to_string()
        }
        None => "its configuration folder under the user home (not detected)".to_owned(),
    }
}

/// The REA 7.2.0 folder found for this OS (not a fixed Linux path). Specialists stay CLI-only:
/// ADA never configures or starts the REA MCP server in the sandbox.
pub(crate) fn rea_dir() -> Option<PathBuf> {
    crate::detection::rea::directory()
}

/// The Node executable found through the portable lookup, or `node` when none is present.
pub(crate) fn rea_node() -> String {
    crate::detection::rea::node_display()
}

const SANDBOX_HOME: &str = "/home/agent";
const SANDBOX_CODEX_HOME: &str = "/home/agent/.codex";
const SANDBOX_FAILED: &str = "Failed"; // Legacy builder.failed.
const SYSTEM_RUNTIME: &[&str] = &[
    "/usr/bin",
    "/usr/lib",
    "/usr/lib64",
    "/usr/local/bin",
    "/usr/local/lib",
    "/bin",
    "/lib",
    "/lib64",
    "/usr/share/nodejs",
    "/usr/share/ca-certificates",
    // Arch's `/etc/ssl` uses links into `/etc/ca-certificates` for its trust store.
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/pki/tls/certs",
    "/etc/ld.so.cache",
    "/etc/nsswitch.conf",
    "/etc/resolv.conf",
    "/etc/hosts",
];

#[derive(Clone, Copy)]
enum Cli {
    Agy,
    Claude,
    Codex,
    CommandCode,
    Cursor,
    OpenCode,
}

fn workdir<'a>(host: &'a Path, workspace: Option<&'a WorkspaceCopy>) -> &'a Path {
    match workspace {
        Some(_) if cfg!(target_os = "linux") => Path::new("/work"),
        Some(workspace) => workspace.path(),
        None => host,
    }
}

fn command(
    cli: Cli,
    program: &Path,
    host: &Path,
    workspace: Option<&WorkspaceCopy>,
    extra_env: &[(&str, &str)],
) -> Result<(sandbox::SandboxCommand, Option<SessionOverlay>), String> {
    let Some(workspace) = workspace else {
        let mut child = sandbox::SandboxCommand::new_unconfined(program);
        child.current_dir(host);
        for (key, value) in extra_env {
            child.env(key, value);
        }
        return Ok((child, None));
    };
    let denied = || SANDBOX_FAILED.to_owned();
    let program = resolve_program(program, host).ok_or_else(denied)?;
    let private = workspace.private_paths();
    let overlaps_private = |mount: &Path| {
        private
            .iter()
            .any(|path| mount.starts_with(path) || path.starts_with(mount))
    };
    let runtime = cursor_runtime(cli, &program);
    if overlaps_private(&program)
        || program.starts_with(workspace.path())
        || runtime.is_some_and(overlaps_private)
        || SYSTEM_RUNTIME.iter().any(|path| {
            let path = Path::new(path);
            overlaps_private(path)
                || path
                    .canonicalize()
                    .is_ok_and(|source| overlaps_private(&source))
        })
    {
        return Err(denied());
    }

    let rea = rea_dir().filter(|dir| {
        crate::detection::rea::version_at(dir).as_deref()
            == Some(crate::detection::rea::REA_VERSION)
    });
    let ghidra = env::var_os("GHIDRA_INSTALL_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .or_else(|| {
            let fixed = PathBuf::from(GHIDRA_MOUNT);
            fixed.is_dir().then_some(fixed)
        });
    let analysis_mounts = [(rea, REA_MOUNT), (ghidra, GHIDRA_MOUNT)]
    .into_iter()
    .filter_map(|(source, dest)| {
        let source = source?.canonicalize().ok()?;
        (source.is_dir() && !overlaps_private(&source) && !source.starts_with(workspace.path()))
            .then_some((source, dest))
    })
    .collect::<Vec<_>>();

    let session = SessionOverlay::new(cli, &private).map_err(|_| denied())?;
    let resolved = sandbox::resolve_backend().map_err(|message| {
        message.replace("command refused", "analysis sandbox refused")
    })?;
    let child = match resolved.backend {
        SandboxBackend::Bwrap => sandbox_command(
            &program,
            runtime,
            workspace.path(),
            session.home.path(),
            &analysis_mounts,
            extra_env,
            &resolved.program,
        )?,
        SandboxBackend::SandboxExec => sandbox_exec_command(
            &program,
            runtime,
            workspace.path(),
            session.home.path(),
            &analysis_mounts,
            extra_env,
            &resolved.program,
        )?,
        SandboxBackend::Windows => sandbox_windows_command(
            &program,
            runtime,
            workspace.path(),
            session.home.path(),
            &analysis_mounts,
            extra_env,
            &resolved,
        )?,
        SandboxBackend::Unsupported => {
            return Err(sandbox::unavailable_message(
                TargetOs::current(),
                "analysis sandbox",
            ));
        }
    };
    Ok((child, Some(session)))
}

fn resolve_program(program: &Path, host: &Path) -> Option<PathBuf> {
    fn executable(path: PathBuf) -> Option<PathBuf> {
        let path = path.canonicalize().ok()?;
        crate::platform::fs::is_executable(&path).then_some(path)
    }
    if program.components().count() > 1 {
        return executable(host.join(program));
    }
    env::split_paths(&env::var_os("PATH")?)
        .filter(|path| path.is_absolute())
        .find_map(|dir| executable(dir.join(program)))
}

/// Cursor's launcher loads its bundled Node and modules relative to the installed version.
fn cursor_runtime(cli: Cli, program: &Path) -> Option<&Path> {
    if !matches!(cli, Cli::Cursor) || program.file_name()? != "cursor-agent" {
        return None;
    }
    let version = program.parent()?;
    let versions = version.parent()?;
    (versions.ends_with("cursor-agent/versions")
        && version.join("node").is_file()
        && version.join("index.js").is_file())
    .then_some(version)
}

fn sandbox_command(
    program: &Path,
    runtime: Option<&Path>,
    work: &Path,
    home: &Path,
    analysis_mounts: &[(PathBuf, &str)],
    extra_env: &[(&str, &str)],
    bwrap: &Path,
) -> Result<sandbox::SandboxCommand, String> {
    let mut child = sandbox::SandboxCommand::new(bwrap);
    child
        .current_dir("/")
        .env_clear()
        .envs([
            ("HOME", SANDBOX_HOME),
            ("CODEX_HOME", SANDBOX_CODEX_HOME),
            ("PATH", "/usr/local/bin:/usr/bin:/bin"),
            ("LANG", "C.UTF-8"),
            ("TMPDIR", "/tmp"),
        ])
        .args([
            "--unshare-user",
            "--disable-userns",
            "--unshare-pid",
            "--unshare-ipc",
            "--die-with-parent",
            "--new-session",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
        ]);
    for (key, value) in extra_env {
        if *key == "OPENCODE_CONFIG" && Path::new(value).is_file() {
            // The temporary config lives in the app data folder, outside the sandbox mounts;
            // bind it read-only at a fixed path and point the CLI at that copy.
            let destination = Path::new("/opt/ada-opencode/opencode.json");
            child.arg("--dir").arg("/opt/ada-opencode");
            child.arg("--ro-bind").arg(value).arg(destination);
            child.env(key, destination);
        } else {
            child.env(key, value);
        }
    }
    for path in SYSTEM_RUNTIME {
        child.args(["--ro-bind-try", path, path]);
    }
    for (source, dest) in analysis_mounts {
        child.arg("--ro-bind").arg(source).arg(dest);
        if *dest == GHIDRA_MOUNT {
            child.args(["--setenv", "GHIDRA_INSTALL_DIR", GHIDRA_MOUNT]);
        }
    }
    let mut executable = program.to_owned();
    if let (Some(runtime), Some(file_name)) = (runtime, program.file_name()) {
        let destination = Path::new("/opt/ada-specialist");
        child.arg("--ro-bind").arg(runtime).arg(destination);
        executable = destination.join(file_name);
    } else if program.starts_with("/tmp") {
        if let Some(parent) = program.parent() {
            child
                .arg("--dir")
                .arg(parent)
                .arg("--ro-bind")
                .arg(program)
                .arg(program);
        }
    } else if !SYSTEM_RUNTIME.iter().any(|path| program.starts_with(path)) {
        if let Some(file_name) = program.file_name() {
            let destination = Path::new("/opt/ada-specialist");
            executable = destination.join(file_name);
            child
                .arg("--dir")
                .arg(destination)
                .arg("--ro-bind")
                .arg(program)
                .arg(&executable);
        }
    }
    // The overlay HOME is writable as a whole: copied configs stay writable inside the sandbox
    // instead of being re-mounted read-only, so a CLI can rewrite them with an atomic rename.
    child.arg("--bind").arg(home).arg(SANDBOX_HOME);
    child
        .arg("--bind")
        .arg(work)
        .args(["/work", "--chdir", "/work", "--"])
        .arg(executable);
    Ok(child)
}

/// macOS specialist command: the CLI runs directly under `sandbox-exec` with the workspace copy
/// and overlay HOME writable, runtime/CLI/analysis sources read-only, no network, and no access
/// to the real home. No `/home/agent` remapping or fixed `/work` bind is used.
fn sandbox_exec_command(
    program: &Path,
    runtime: Option<&Path>,
    work: &Path,
    home: &Path,
    analysis_mounts: &[(PathBuf, &str)],
    extra_env: &[(&str, &str)],
    sandbox_exec: &Path,
) -> Result<sandbox::SandboxCommand, String> {
    let mut extra_read_only = vec![program.to_path_buf()];
    if let Some(parent) = program.parent() {
        extra_read_only.push(parent.to_path_buf());
    }
    if let Some(runtime) = runtime {
        extra_read_only.push(runtime.to_path_buf());
    }
    let mut ghidra = None;
    for (source, destination) in analysis_mounts {
        extra_read_only.push(source.clone());
        if *destination == GHIDRA_MOUNT {
            ghidra = Some(source.display().to_string());
        }
    }
    for (key, value) in extra_env {
        if *key == "OPENCODE_CONFIG" && Path::new(value).is_file() {
            extra_read_only.push(PathBuf::from(value));
        }
    }
    let home_display = home.display().to_string();
    let codex_home = home.join(".codex").display().to_string();
    let spec = SandboxSpec {
        kind: ProfileKind::Specialist,
        root: work.to_path_buf(),
        root_writable: true,
        run_home: home.to_path_buf(),
        readonly_source: None,
        network: false,
        extra_read_only,
        extra_write: Vec::new(),
        executable: program.to_path_buf(),
        args: Vec::new(),
        host_home: env::var_os("HOME").map(PathBuf::from),
    };
    let mut child = sandbox::sandbox_exec_plan_in(&spec, sandbox_exec, home)?;
    let path = sandbox::default_path(TargetOs::current());
    child
        .current_dir(work)
        .env_clear()
        .envs([
            ("HOME", home_display.as_str()),
            ("CODEX_HOME", codex_home.as_str()),
            ("PATH", path.as_str()),
            ("LANG", "C.UTF-8"),
            ("TMPDIR", home_display.as_str()),
        ]);
    if let Some(ghidra) = ghidra {
        child.env("GHIDRA_INSTALL_DIR", ghidra);
    }
    for (key, value) in extra_env {
        child.env(key, value);
    }
    Ok(child)
}

/// Windows specialist command: workspace and overlay HOME writable, CLI/runtime/analysis sources
/// read-only, no network, no broad access to the real home, confined with AppContainer, job
/// object and per-run ACLs.
fn sandbox_windows_command(
    program: &Path,
    runtime: Option<&Path>,
    work: &Path,
    home: &Path,
    analysis_mounts: &[(PathBuf, &str)],
    extra_env: &[(&str, &str)],
    resolved: &sandbox::ResolvedBackend,
) -> Result<sandbox::SandboxCommand, String> {
    let mut extra_read_only = vec![program.to_path_buf()];
    if let Some(parent) = program.parent() {
        extra_read_only.push(parent.to_path_buf());
    }
    if let Some(runtime) = runtime {
        extra_read_only.push(runtime.to_path_buf());
    }
    let mut ghidra = None;
    for (source, destination) in analysis_mounts {
        extra_read_only.push(source.clone());
        if *destination == GHIDRA_MOUNT {
            ghidra = Some(source.display().to_string());
        }
    }
    for (key, value) in extra_env {
        if *key == "OPENCODE_CONFIG" && Path::new(value).is_file() {
            extra_read_only.push(PathBuf::from(value));
        }
    }
    let spec = SandboxSpec {
        kind: ProfileKind::Specialist,
        root: work.to_path_buf(),
        root_writable: true,
        run_home: home.to_path_buf(),
        readonly_source: None,
        network: false,
        extra_read_only,
        extra_write: Vec::new(),
        executable: program.to_path_buf(),
        args: Vec::new(),
        host_home: crate::platform::dirs::home_dir(),
    };
    let home_display = home.display().to_string();
    let codex_home = home.join(".codex").display().to_string();
    let mut child = sandbox::SandboxCommand::new(program);
    child.current_dir(work).env_clear().envs([
        ("HOME", home_display.as_str()),
        ("USERPROFILE", home_display.as_str()),
        ("CODEX_HOME", codex_home.as_str()),
        ("LANG", "C.UTF-8"),
        ("TMPDIR", home_display.as_str()),
    ]);
    for (key, value) in sandbox::windows_runtime_env(home, home) {
        child.env(key, value);
    }
    if let Some(ghidra) = ghidra {
        child.env("GHIDRA_INSTALL_DIR", ghidra);
    }
    for (key, value) in extra_env {
        if *key == "OPENCODE_CONFIG" && Path::new(value).is_file() {
            child.env(key, value);
        } else {
            child.env(key, value);
        }
    }
    child.confine_windows(&spec, resolved)?;
    Ok(child)
}

struct SessionOverlay {
    home: TempDir,
    path: &'static Path,
    real: Option<(PathBuf, PathBuf)>,
    initial: Option<Vec<u8>>,
}

impl SessionOverlay {
    fn new(cli: Cli, private: &[&Path]) -> io::Result<Self> {
        Self::from_environment(cli, private, |name| env::var_os(name).map(PathBuf::from))
    }

    fn from_environment(
        cli: Cli,
        private: &[&Path],
        directory: impl Fn(&str) -> Option<PathBuf>,
    ) -> io::Result<Self> {
        let home = tempfile::Builder::new()
            .prefix(".ada-delegation-session-")
            .tempdir()?;
        let (auth, config_paths): (ProfileFile, &[ProfileFile]) = match cli {
            Cli::Agy => (
                (".gemini/antigravity-cli/antigravity-oauth-token", None),
                &[(".gemini/antigravity-cli/settings.json", None)],
            ),
            Cli::Claude => (
                (
                    ".claude/.credentials.json",
                    Some(("CLAUDE_CONFIG_DIR", ".credentials.json")),
                ),
                &[
                    (".claude.json", None),
                    (
                        ".claude/settings.json",
                        Some(("CLAUDE_CONFIG_DIR", "settings.json")),
                    ),
                ],
            ),
            Cli::Codex => (
                (".codex/auth.json", Some(("CODEX_HOME", "auth.json"))),
                &[(".codex/config.toml", Some(("CODEX_HOME", "config.toml")))],
            ),
            Cli::CommandCode => (
                (".commandcode/auth.json", None),
                &[
                    (".commandcode/config.json", None),
                    (".commandcode/providers.json", None),
                ],
            ),
            Cli::Cursor => (
                (".config/cursor/auth.json", None),
                &[(".cursor/cli-config.json", None)],
            ),
            Cli::OpenCode => (
                (
                    ".local/share/opencode/auth.json",
                    Some(("XDG_DATA_HOME", "opencode/auth.json")),
                ),
                &[
                    (
                        ".config/opencode/opencode.json",
                        Some(("XDG_CONFIG_HOME", "opencode/opencode.json")),
                    ),
                    (
                        ".config/opencode/opencode.jsonc",
                        Some(("XDG_CONFIG_HOME", "opencode/opencode.jsonc")),
                    ),
                ],
            ),
        };
        let path = Path::new(auth.0);
        let mut overlay = Self {
            home,
            path,
            real: None,
            initial: None,
        };
        let home_dir = || {
            directory("HOME").or_else(|| directory("USERPROFILE"))
        };
        if let Some(base) = home_dir()
            .filter(|base| base.is_absolute())
            .and_then(|base| base.canonicalize().ok())
        {
            if let Some(relative) = profile_path(&base, auth, private, &directory)? {
                overlay.initial = read_session(&base, &relative)?;
                if let Some(bytes) = &overlay.initial {
                    write_session(overlay.home.path(), path, bytes)?;
                }
                overlay.real = Some((base.clone(), relative));
            }
            for &config in config_paths {
                let Some(relative) = profile_path(&base, config, private, &directory)? else {
                    continue;
                };
                if let Some(bytes) = read_session(&base, &relative)? {
                    write_session(overlay.home.path(), Path::new(config.0), &bytes)?;
                }
            }
        }
        Ok(overlay)
    }

    fn refresh(&self) -> io::Result<()> {
        let Some((base, relative)) = &self.real else {
            return Ok(());
        };
        let Some(updated) = read_session(self.home.path(), self.path)? else {
            return Ok(());
        };
        if self.initial.as_ref() == Some(&updated) {
            return Ok(());
        }

        // The legacy saves refreshed Codex auth after closing the session. When two turns
        // overlap, the one seeded with an older token must not overwrite a newer host token.
        static REFRESH: Mutex<()> = Mutex::new(());
        let _guard = REFRESH.lock().unwrap_or_else(|poison| poison.into_inner());
        if session_target(base, relative)? == *relative
            && read_session(base, relative)? == self.initial
        {
            write_session(base, relative, &updated)?;
        }
        Ok(())
    }
}

type ProfileFile = (&'static str, Option<(&'static str, &'static str)>);

fn profile_path(
    base: &Path,
    (default, override_path): ProfileFile,
    private: &[&Path],
    directory: &impl Fn(&str) -> Option<PathBuf>,
) -> io::Result<Option<PathBuf>> {
    let path =
        match override_path.and_then(|(name, file)| directory(name).map(|dir| dir.join(file))) {
            Some(path) => {
                // Canonicalize the parent through session_target so a home alias is supported.
                let home = directory("HOME");
                let relative = path
                    .strip_prefix(base)
                    .ok()
                    .or_else(|| home.as_ref().and_then(|home| path.strip_prefix(home).ok()));
                let Some(relative) = relative else {
                    return Ok(None);
                };
                relative.to_owned()
            }
            None => PathBuf::from(default),
        };
    if private
        .iter()
        .any(|root| base.join(&path).starts_with(root))
    {
        return Ok(None);
    }
    match session_target(base, &path) {
        Ok(path)
            if private
                .iter()
                .any(|root| base.join(&path).starts_with(root)) =>
        {
            Ok(None)
        }
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(None),
        Err(error) => Err(error),
    }
}

fn refresh_session(session: Option<SessionOverlay>) {
    if let Some(session) = session
        && session.refresh().is_err()
    {
        log::warn!("Could not save the specialist session");
    }
}

/// Replaces every non-empty secret with `[REDACTED]` wherever it appears in text.
pub(crate) const REDACTED: &str = "[REDACTED]";

pub(crate) fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_owned();
    for secret in secrets {
        if !secret.trim().is_empty() && out.contains(*secret) {
            out = out.replace(*secret, REDACTED);
        }
    }
    out
}

pub(crate) fn redact_value_secrets(value: &mut serde_json::Value, secrets: &[&str]) {
    match value {
        serde_json::Value::String(text) => {
            let redacted = redact_secrets(text, secrets);
            if redacted != *text {
                *text = redacted;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_value_secrets(item, secrets);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                redact_value_secrets(item, secrets);
            }
        }
        _ => {}
    }
}

/// Resolve existing links and keep a missing file relative to its nearest existing directory.
fn session_target(base: &Path, relative: &Path) -> io::Result<PathBuf> {
    fn resolve(base: &Path, relative: &Path) -> io::Result<PathBuf> {
        let path = base.join(relative);
        match path.canonicalize() {
            Ok(path) => path
                .strip_prefix(base)
                .map(Path::to_owned)
                .map_err(|_| io::ErrorKind::PermissionDenied.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Do not replace a dangling link as if the file simply did not exist.
                match path.symlink_metadata() {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                    Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                }
                let parent = relative.parent().ok_or(error)?;
                let name = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
                Ok(resolve(base, parent)?.join(name))
            }
            Err(error) => Err(error),
        }
    }

    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    resolve(base, relative)
}

fn read_session(base: &Path, relative: &Path) -> io::Result<Option<Vec<u8>>> {
    const SESSION_FILE_CAP: u64 = 1024 * 1024;
    let base = base.canonicalize()?;
    let relative = session_target(&base, relative)?;
    let root = ConfinedDir::open(&base)?;
    let file = match root.open_read(&relative, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(SESSION_FILE_CAP + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SESSION_FILE_CAP {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

fn write_session(base: &Path, relative: &Path, bytes: &[u8]) -> io::Result<()> {
    let base = base.canonicalize()?;
    let relative = session_target(&base, relative)?;
    let name = relative.file_name().ok_or(io::ErrorKind::InvalidData)?;
    let mut parent = ConfinedDir::open(&base)?;
    for part in relative.parent().into_iter().flat_map(Path::iter) {
        let part_str = part.to_str().ok_or(io::ErrorKind::InvalidData)?;
        parent = parent.ensure_subdir(part_str)?;
    }
    // Keep the parent anchored from creation through the atomic replacement.
    let parent_path = parent.fd_path();
    let mut staged = NamedTempFile::new_in(&parent_path)?;
    staged.write_all(bytes)?;
    staged.persist(parent_path.join(name))?;
    Ok(())
}


