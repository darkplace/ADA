//! Runtime environment detection: operating system, real shell catalog and installed tools.
//!
//! ADA must never assume the host: every field is detected at runtime from the OS and injected
//! environment source, unknown values stay honest (`None`/empty) and only presence/paths are
//! resolved (no tool is executed to probe it). Detection goes through [`EnvHost`] so tests use a
//! pure fake host without touching the machine or spawning processes. The local game-asset
//! detection adds Sculta (native status source) and Blender (`BLENDER_BIN`/PATH with a bounded
//! `--version` probe run only on a worker thread, never on the render/snapshot path).
//!
//! The detected snapshot is cached per process (`current()`, `invalidate()`, `refresh()`), and
//! prompts receive the stable [`RuntimeEnv::prompt_block`] once per task/run.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use serde_json::{Value, json};

use crate::platform::dirs::TargetOs;
use crate::platform::sandbox::{self, SandboxBackend};

/// Operating-system family detected at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OsFamily {
    Linux,
    MacOs,
    Windows,
    #[default]
    Other,
}

impl OsFamily {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::Other => "other",
        }
    }

    pub const fn from_target_os(os: TargetOs) -> Self {
        match os {
            TargetOs::Linux => Self::Linux,
            TargetOs::MacOs => Self::MacOs,
            TargetOs::Windows => Self::Windows,
            TargetOs::Other => Self::Other,
        }
    }
}

/// Detected OS facts. Every field is honest: `None` when the OS did not expose it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OsInfo {
    pub family: OsFamily,
    pub name: Option<String>,
    pub version: Option<String>,
    pub kernel: Option<String>,
    /// Informative only; never decides tool availability.
    pub arch: Option<String>,
}

/// The shells ADA knows how to resolve. Presence is decided per host, never by assumption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    Sh,
    Bash,
    Zsh,
    Fish,
    Pwsh,
    PowerShell,
    Cmd,
}

pub const SHELL_KINDS: [ShellKind; 7] = [
    ShellKind::Sh,
    ShellKind::Bash,
    ShellKind::Zsh,
    ShellKind::Fish,
    ShellKind::Pwsh,
    ShellKind::PowerShell,
    ShellKind::Cmd,
];

impl ShellKind {
    /// Executable base name resolved for this shell (`which("cmd")`, `COMSPEC`, ...).
    pub const fn command(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Pwsh => "pwsh",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }

    /// Stable id used in snapshots and prompt blocks.
    pub const fn id(self) -> &'static str {
        self.command()
    }

    /// Arguments that precede the command string passed to this shell.
    pub const fn args_prefix(self) -> &'static [&'static str] {
        match self {
            Self::Cmd => &["/C"],
            Self::Pwsh | Self::PowerShell => &["-Command"],
            Self::Sh | Self::Bash | Self::Zsh | Self::Fish => &["-c"],
        }
    }

    /// Whether this shell understands POSIX shell scripts (`.sh`).
    pub const fn is_posix(self) -> bool {
        matches!(self, Self::Sh | Self::Bash | Self::Zsh | Self::Fish)
    }
}

/// A shell found on the host with its resolved path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellEntry {
    pub kind: ShellKind,
    pub path: PathBuf,
}

/// Default shell exposed as a direct prompt field (program, label and invocation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedShell {
    pub kind: ShellKind,
    pub program: PathBuf,
    /// Human label of the invocation such as `bash -c` or `cmd /C`.
    pub label: String,
    pub invocation: ShellInvocation,
}

/// How to invoke a detected shell for a command string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellInvocation {
    pub program: PathBuf,
    pub args_prefix: Vec<String>,
    /// Short description such as `bash -c`, `cmd /C` or `pwsh -Command`.
    pub label: String,
}

impl ShellInvocation {
    pub fn new(kind: ShellKind, program: PathBuf) -> Self {
        let args_prefix: Vec<String> = kind
            .args_prefix()
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        let label = format!("{} {}", kind.command(), args_prefix.join(" "));
        Self {
            program,
            args_prefix,
            label,
        }
    }
}

/// Shells detected on the host and the default ADA uses for `run_command`, sandbox and
/// `shell_command`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellCatalog {
    pub available: Vec<ShellEntry>,
    pub default: Option<ShellEntry>,
}

/// Default-shell preference for one OS family, restricted to detected shells.
pub fn default_shell_preference(family: OsFamily) -> &'static [ShellKind] {
    match family {
        OsFamily::Windows => &[
            ShellKind::Cmd,
            ShellKind::Pwsh,
            ShellKind::PowerShell,
            ShellKind::Bash,
            ShellKind::Sh,
            ShellKind::Zsh,
            ShellKind::Fish,
        ],
        OsFamily::Linux | OsFamily::MacOs => &[
            ShellKind::Bash,
            ShellKind::Sh,
            ShellKind::Zsh,
            ShellKind::Fish,
            ShellKind::Pwsh,
            ShellKind::PowerShell,
            ShellKind::Cmd,
        ],
        OsFamily::Other => &[
            ShellKind::Sh,
            ShellKind::Bash,
            ShellKind::Zsh,
            ShellKind::Fish,
            ShellKind::Pwsh,
            ShellKind::PowerShell,
            ShellKind::Cmd,
        ],
    }
}

impl ShellCatalog {
    /// Path of `kind` when that shell was detected.
    pub fn shell(&self, kind: ShellKind) -> Option<&Path> {
        self.available
            .iter()
            .find(|entry| entry.kind == kind)
            .map(|entry| entry.path.as_path())
    }

    /// Invocation form of `kind` when detected.
    pub fn invocation(&self, kind: ShellKind) -> Option<ShellInvocation> {
        self.shell(kind)
            .map(|path| ShellInvocation::new(kind, path.to_path_buf()))
    }

    /// Invocation form of the detected default shell, or `None` when no shell exists.
    pub fn default_invocation(&self) -> Option<ShellInvocation> {
        self.default
            .as_ref()
            .map(|entry| ShellInvocation::new(entry.kind, entry.path.clone()))
    }

    /// Invocation of the default shell when it is POSIX, otherwise the first detected POSIX
    /// shell; `None` when the host has no POSIX shell to run `.sh` helpers.
    pub fn posix_invocation(&self) -> Option<ShellInvocation> {
        if let Some(entry) = self.default.as_ref().filter(|entry| entry.kind.is_posix()) {
            return Some(ShellInvocation::new(entry.kind, entry.path.clone()));
        }
        for kind in [
            ShellKind::Sh,
            ShellKind::Bash,
            ShellKind::Zsh,
            ShellKind::Fish,
        ] {
            if let Some(invocation) = self.invocation(kind) {
                return Some(invocation);
            }
        }
        None
    }

    /// Preferred detected entry for an OS family.
    pub fn preferred_for(&self, family: OsFamily) -> Option<&ShellEntry> {
        for kind in default_shell_preference(family) {
            if let Some(entry) = self.available.iter().find(|entry| entry.kind == *kind) {
                return Some(entry);
            }
        }
        None
    }
}

/// How a tool was found: a real executable path or a builtin of a detected shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolPresence {
    Executable(PathBuf),
    ShellBuiltin(ShellKind),
}

/// Kind of a detected tool: executable file or builtin of a detected shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedToolKind {
    Executable,
    ShellBuiltin(ShellKind),
}

/// Tool resolved with an optional verified version. Unknown fields stay honest (`None` path for
/// a builtin, `None` version unless a verified manifest/detection declared it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedTool {
    pub name: String,
    pub path: Option<PathBuf>,
    pub kind: DetectedToolKind,
    pub version: Option<String>,
}

impl DetectedTool {
    fn from_entry(entry: &ToolEntry) -> Self {
        let (path, kind) = match &entry.presence {
            ToolPresence::Executable(path) => (Some(path.clone()), DetectedToolKind::Executable),
            ToolPresence::ShellBuiltin(shell) => {
                (None, DetectedToolKind::ShellBuiltin(*shell))
            }
        };
        Self {
            name: entry.name.clone(),
            path,
            kind,
            version: entry.version.clone(),
        }
    }
}

/// Verified executable facts injected by a host (for example from an installed private manifest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedToolInfo {
    pub name: String,
    pub path: PathBuf,
    pub version: String,
}

/// Sandbox backend and availability detected for the host OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxInfo {
    pub backend: SandboxBackend,
    pub available: bool,
    pub description: String,
    pub refusal: Option<String>,
}

/// One detected tool. Version is present only when a verified manifest/cache declared it; a
/// tool found only on PATH keeps `version: None` (honest unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolEntry {
    pub name: String,
    pub presence: ToolPresence,
    pub version: Option<String>,
}

/// Tools relevant to prompts and work that were actually detected. Absent tools are omitted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolCatalog {
    pub tools: Vec<ToolEntry>,
}

impl ToolCatalog {
    pub fn tool(&self, name: &str) -> Option<&ToolEntry> {
        self.tools
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    pub fn has(&self, name: &str) -> bool {
        self.tool(name).is_some()
    }

    /// Whether any of the given tool names/capabilities is detected.
    pub fn has_any(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.detect(name).is_some())
    }

    /// Resolve a capability to a detected tool through the capability→candidates map.
    pub fn detect(&self, capability: &str) -> Option<DetectedTool> {
        let key = capability.trim();
        if key.is_empty() {
            return None;
        }
        if let Some((_, candidates)) = CAPABILITY_CANDIDATES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            for candidate in *candidates {
                if let Some(entry) = self.tool(candidate) {
                    return Some(DetectedTool::from_entry(entry));
                }
            }
        }
        self.tool(key).map(DetectedTool::from_entry)
    }

    /// Resolve a capability only when its verified version matches `required_version` exactly.
    /// A tool present without a verified manifest/cache version is unknown, never available.
    pub fn verified(&self, capability: &str, required_version: &str) -> Option<DetectedTool> {
        self.detect(capability)
            .filter(|tool| tool.version.as_deref() == Some(required_version))
    }

    /// True only when both `zword` and `zword-mcp` expose the verified 0.2.6 version.
    pub fn zword_ready(&self) -> bool {
        let version = crate::tooling::ZWORD_VERSION;
        self.verified("zword", version).is_some()
            && self.verified("zword-mcp", version).is_some()
    }

    /// Whether any capability has an exact verified version; a present unversioned tool stays
    /// unknown (false) instead of being assumed usable.
    pub fn has_verified_version(&self, capability: &str, required_version: &str) -> bool {
        self.verified(capability, required_version).is_some()
    }

    /// Detected tools for the requested capabilities, skipping absent ones and duplicates.
    pub fn available<S: AsRef<str>>(&self, capabilities: &[S]) -> Vec<DetectedTool> {
        let mut out: Vec<DetectedTool> = Vec::new();
        for capability in capabilities {
            if let Some(tool) = self.detect(capability.as_ref())
                && !out.iter().any(|existing| existing.name == tool.name)
            {
                out.push(tool);
            }
        }
        out
    }
}

/// Capability names resolved to candidate executable names. Absent candidates stay absent.
pub const CAPABILITY_CANDIDATES: &[(&str, &[&str])] = &[
    ("grep", &["grep"]),
    ("rg", &["rg"]),
    ("findstr", &["findstr"]),
    ("head", &["head"]),
    ("tail", &["tail"]),
    ("wc", &["wc"]),
    ("sed", &["sed"]),
    ("awk", &["awk"]),
    ("find", &["find", "where"]),
    ("cat", &["cat"]),
    ("ls", &["ls", "dir"]),
    ("python", &["python", "python3"]),
    ("node", &["node"]),
    ("timeout", &["timeout"]),
    ("curl", &["curl"]),
    ("wget", &["wget"]),
    ("docker", &["docker"]),
    ("git", &["git"]),
    ("jq", &["jq"]),
    ("sh", &["sh"]),
    ("bash", &["bash"]),
    ("zsh", &["zsh"]),
    ("fish", &["fish"]),
    ("pwsh", &["pwsh"]),
    ("powershell", &["powershell"]),
    ("cmd", &["cmd"]),
    ("claude", &["claude"]),
    ("codex", &["codex"]),
    ("agy", &["agy"]),
    ("grok", &["grok"]),
    ("cursor-agent", &["cursor-agent", "cursor"]),
    ("opencode", &["opencode"]),
    ("commandcode", &["commandcode"]),
    ("ghidra", &["ghidra", "analyzeHeadless"]),
    ("rea", &["rea"]),
    ("zword", &["zword"]),
    ("zword-mcp", &["zword-mcp"]),
    ("bwrap", &["bwrap"]),
    ("sandbox-exec", &["sandbox-exec"]),
];

/// Query list for the tool catalog. Presence is still resolved per host; absent entries are
/// omitted, never assumed by OS.
pub const TOOL_CANDIDATES: &[&str] = &[
    "grep", "rg", "find", "findstr", "where", "sed", "awk", "head", "tail", "wc", "ls", "dir",
    "cat", "type", "curl", "wget", "git", "tar", "unzip", "python", "python3", "node", "jq",
    "pwsh", "powershell", "cmd", "timeout", "docker", "claude", "codex", "agy", "grok",
    "cursor-agent", "cursor", "opencode", "commandcode", "ghidra", "analyzeHeadless", "rea",
    "zword", "zword-mcp", "bwrap", "sandbox-exec",
];

/// Per-field Sculta availability from the native `sculta.status` source. A missing path or
/// version stays `None`; nothing is invented.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScultaGameAsset {
    pub available: bool,
    pub binary_path: Option<String>,
    pub version: Option<String>,
}

/// Per-field Blender availability resolved from `BLENDER_BIN` or the PATH lookup. A version is
/// present only when the bounded `--version` probe succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlenderGameAsset {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

/// Local game-asset tooling detection: one honest field per tool plus the derived `localReady`
/// flag (true only when both are available).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GameAssetsDetection {
    pub sculta: ScultaGameAsset,
    pub blender: BlenderGameAsset,
}

impl GameAssetsDetection {
    /// Both Sculta and Blender were detected as available.
    pub fn local_ready(&self) -> bool {
        self.sculta.available && self.blender.available
    }

    /// Exact contract shape exposed to views and prompts:
    /// `{"sculta":{"available","binaryPath","version"},"blender":{"available","path","version"},"localReady"}`.
    pub fn json(&self) -> Value {
        json!({
            "sculta": {
                "available": self.sculta.available,
                "binaryPath": self.sculta.binary_path,
                "version": self.sculta.version,
            },
            "blender": {
                "available": self.blender.available,
                "path": self.blender.path,
                "version": self.blender.version,
            },
            "localReady": self.local_ready(),
        })
    }
}

/// Upper bound for the bounded local Blender `--version` probe.
pub const BLENDER_VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Complete runtime snapshot handed to prompts and consumers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEnv {
    pub os: OsInfo,
    /// Neutral OS label derived from the detected facts (`Linux`, `macOS`, `Windows`, `unknown`).
    pub os_label: String,
    pub path_separator: char,
    pub path_list_separator: char,
    pub shells: ShellCatalog,
    /// Direct default-shell field: `None` when no executable shell was detected.
    pub shell: Option<DetectedShell>,
    pub sandbox: SandboxInfo,
    pub tools: ToolCatalog,
    /// Detected local game-asset tools (Sculta from the native status source, Blender from
    /// `BLENDER_BIN`/PATH). Defaults to absent until the host refreshes the detection.
    pub game_assets: GameAssetsDetection,
}

/// Neutral OS label: detected name/version when present, family label otherwise, `unknown` if
/// the OS reported nothing honest.
pub fn os_label(os: &OsInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(name) = os.name.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        parts.push(name.to_owned());
    }
    if let Some(version) = os.version.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        let already = parts.first().is_some_and(|name| name.contains(version));
        if !already {
            parts.push(version.to_owned());
        }
    }
    if !parts.is_empty() {
        return parts.join(" ");
    }
    match os.family {
        OsFamily::Linux => "Linux".to_owned(),
        OsFamily::MacOs => "macOS".to_owned(),
        OsFamily::Windows => "Windows".to_owned(),
        OsFamily::Other => "unknown".to_owned(),
    }
}

/// Path and PATH-list separators of the detected OS family.
pub const fn path_separators(family: OsFamily) -> (char, char) {
    match family {
        OsFamily::Windows => ('\\', ';'),
        OsFamily::Linux | OsFamily::MacOs | OsFamily::Other => ('/', ':'),
    }
}

impl RuntimeEnv {
    /// Pure detection over an injected host. Never spawns tools.
    pub fn detect(host: &dyn EnvHost) -> Self {
        let family = host.os_family();
        let mut os = host.os_info();
        os.family = family;
        let os_label = os_label(&os);
        let (path_separator, path_list_separator) = path_separators(family);
        let shells = detect_shells(host, family);
        let shell = shells.default.as_ref().map(|entry| {
            let invocation = ShellInvocation::new(entry.kind, entry.path.clone());
            DetectedShell {
                kind: entry.kind,
                program: entry.path.clone(),
                label: invocation.label.clone(),
                invocation,
            }
        });
        let tools = detect_tools(host, &shells);
        let sandbox = detect_sandbox(host, family);
        Self {
            os,
            os_label,
            path_separator,
            path_list_separator,
            shells,
            shell,
            sandbox,
            tools,
            game_assets: GameAssetsDetection::default(),
        }
    }

    /// Deterministic technical prompt block in English; byte-identical for the same snapshot.
    pub fn prompt_block(&self) -> String {
        let mut out = String::from("Runtime environment (detected): ");
        out.push_str("OS: ");
        let mut os_parts: Vec<String> = Vec::new();
        if let Some(name) = self.os.name.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            os_parts.push(name.to_owned());
        }
        if let Some(version) = self.os.version.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            let already_in_name = os_parts
                .first()
                .is_some_and(|name| name.contains(version));
            if !already_in_name {
                os_parts.push(version.to_owned());
            }
        }
        if os_parts.is_empty() {
            out.push_str("family ");
            out.push_str(self.os.family.id());
        } else {
            out.push_str(&os_parts.join(" "));
            out.push_str(" (family ");
            out.push_str(self.os.family.id());
            out.push_str(")");
        }
        if let Some(kernel) = self.os.kernel.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            out.push_str("; kernel: ");
            out.push_str(kernel);
        }
        out.push_str("; default shell: ");
        match &self.shells.default {
            Some(entry) => {
                out.push_str(entry.kind.command());
                out.push_str(" (");
                out.push_str(&entry.path.display().to_string());
                out.push(')');
            }
            None => out.push_str("none detected"),
        }
        out.push_str("; shells: ");
        if self.shells.available.is_empty() {
            out.push_str("none detected");
        } else {
            let shells: Vec<String> = self
                .shells
                .available
                .iter()
                .map(|entry| {
                    format!("{} ({})", entry.kind.id(), entry.path.display())
                })
                .collect();
            out.push_str(&shells.join(", "));
        }
        out.push_str("; sandbox: ");
        out.push_str(&self.sandbox.description);
        if self.sandbox.available {
            out.push_str(" (available)");
        } else {
            out.push_str(" (unavailable)");
        }
        out.push_str("; path separator: ");
        out.push(self.path_separator);
        out.push_str("; PATH separator: ");
        out.push(self.path_list_separator);
        out.push_str("; tools: ");
        let visible_tools: Vec<&ToolEntry> = self
            .tools
            .tools
            .iter()
            .filter(|entry| {
                if entry.name.eq_ignore_ascii_case("zword")
                    || entry.name.eq_ignore_ascii_case("zword-mcp")
                {
                    entry.version.as_deref() == Some(crate::tooling::ZWORD_VERSION)
                } else {
                    true
                }
            })
            .collect();
        if visible_tools.is_empty() {
            out.push_str("none detected");
        } else {
            let tools: Vec<String> = visible_tools
                .iter()
                .map(|entry| match &entry.presence {
                    ToolPresence::Executable(path) => match &entry.version {
                        Some(version) => {
                            format!("{} ({}, {version})", entry.name, path.display())
                        }
                        None => format!("{} ({})", entry.name, path.display()),
                    },
                    ToolPresence::ShellBuiltin(kind) => {
                        format!("{} ({} builtin)", entry.name, kind.id())
                    }
                })
                .collect();
            out.push_str(&tools.join(", "));
        }
        out
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.tools.has(name)
    }

    pub fn has_any_tool(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.has_tool(name))
    }

    pub fn game_assets(&self) -> &GameAssetsDetection {
        &self.game_assets
    }

    pub fn default_shell(&self) -> Option<&ShellEntry> {
        self.shells.default.as_ref()
    }

    pub fn default_invocation(&self) -> Option<ShellInvocation> {
        self.shells.default_invocation()
    }

    /// Command line to run a project `.sh` script with the detected default POSIX shell, or
    /// `None` when no POSIX shell exists.
    pub fn posix_script_command(&self, script: &str) -> Option<String> {
        let invocation = self.shells.posix_invocation()?;
        let shell = invocation.label.split_whitespace().next()?;
        Some(format!("{shell} {script}"))
    }

    /// Additive snapshot shape without UI changes. Unknown fields are `null`; empty lists are
    /// honest.
    pub fn snapshot_json(&self) -> Value {
        json!({
            "os": {
                "family": self.os.family.id(),
                "name": self.os.name,
                "version": self.os.version,
                "kernel": self.os.kernel,
                "arch": self.os.arch,
            },
            "defaultShell": self.shells.default.as_ref().map(|entry| json!({
                "id": entry.kind.id(),
                "path": entry.path.display().to_string(),
            })).unwrap_or(Value::Null),
            "shells": self.shells.available.iter().map(|entry| json!({
                "id": entry.kind.id(),
                "path": entry.path.display().to_string(),
            })).collect::<Vec<_>>(),
            "tools": self.tools.tools.iter().map(|entry| {
                let mut object = match &entry.presence {
                    ToolPresence::Executable(path) => json!({
                        "name": entry.name,
                        "path": path.display().to_string(),
                    }),
                    ToolPresence::ShellBuiltin(kind) => json!({
                        "name": entry.name,
                        "builtin": kind.id(),
                    }),
                };
                if let Some(version) = &entry.version {
                    if let Some(map) = object.as_object_mut() {
                        map.insert("version".into(), json!(version));
                    }
                }
                object
            }).collect::<Vec<_>>(),
        })
    }
}

/// Compose a prompt `system` with the stable environment block so the same snapshot produces
/// byte-identical output.
pub fn compose_system(system: &str, env: &RuntimeEnv) -> String {
    let block = env.prompt_block();
    if system.trim().is_empty() {
        block
    } else {
        format!("{}\n\n{}", system.trim_end(), block)
    }
}

/// Injected source of host facts. Production uses [`SystemEnvHost`]; tests inject a pure fake.
pub trait EnvHost {
    fn os_family(&self) -> OsFamily;
    fn os_info(&self) -> OsInfo;
    fn env(&self, key: &str) -> Option<String>;
    fn which(&self, name: &str) -> Option<PathBuf>;
    fn is_executable(&self, path: &Path) -> bool;
    fn builtin(&self, shell: ShellKind, name: &str) -> bool;
    /// Verified installed tools read from a private manifest or detection cache, without running
    /// any binary in this probe. Empty when nothing is verified.
    fn verified_tools(&self) -> Vec<VerifiedToolInfo> {
        Vec::new()
    }
}

/// Real host: native OS reads, process environment and `platform::which`.
pub struct SystemEnvHost;

impl EnvHost for SystemEnvHost {
    fn os_family(&self) -> OsFamily {
        OsFamily::from_target_os(TargetOs::current())
    }

    fn os_info(&self) -> OsInfo {
        detect_os_info()
    }

    fn env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    fn which(&self, name: &str) -> Option<PathBuf> {
        crate::platform::which::which(name)
    }

    fn is_executable(&self, path: &Path) -> bool {
        crate::platform::fs::is_executable(path)
    }

    fn builtin(&self, shell: ShellKind, name: &str) -> bool {
        is_shell_builtin(shell, name)
    }

    fn verified_tools(&self) -> Vec<VerifiedToolInfo> {
        crate::tooling::runtime_verified_zword_tools()
            .into_iter()
            .map(|(name, path, version)| VerifiedToolInfo {
                name,
                path,
                version,
            })
            .collect()
    }
}

fn detect_shells(host: &dyn EnvHost, family: OsFamily) -> ShellCatalog {
    let mut available = Vec::new();
    for kind in SHELL_KINDS {
        let path = if kind == ShellKind::Cmd {
            host.which("cmd")
                .or_else(|| {
                    host.env("COMSPEC")
                        .filter(|value| !value.trim().is_empty())
                        .map(PathBuf::from)
                        .filter(|path| host.is_executable(path))
                })
        } else {
            host.which(kind.command())
        };
        if let Some(path) = path {
            available.push(ShellEntry { kind, path });
        }
    }
    let default = default_shell_preference(family)
        .iter()
        .find_map(|kind| available.iter().find(|entry| entry.kind == *kind).cloned());
    ShellCatalog { available, default }
}

fn detect_tools(host: &dyn EnvHost, shells: &ShellCatalog) -> ToolCatalog {
    let mut tools: Vec<ToolEntry> = Vec::new();
    for name in TOOL_CANDIDATES {
        let presence = if let Some(path) = host.which(name) {
            Some(ToolPresence::Executable(path))
        } else {
            builtin_shell_for(host, shells, name).map(ToolPresence::ShellBuiltin)
        };
        if let Some(presence) = presence {
            tools.push(ToolEntry {
                name: (*name).to_owned(),
                presence,
                version: None,
            });
        }
    }
    for entry in &shells.available {
        let name = entry.kind.command().to_owned();
        if !tools.iter().any(|tool| tool.name.eq_ignore_ascii_case(&name)) {
            tools.push(ToolEntry {
                name,
                presence: ToolPresence::Executable(entry.path.clone()),
                version: None,
            });
        }
    }
    for verified in host.verified_tools() {
        if let Some(entry) = tools
            .iter_mut()
            .find(|entry| entry.name.eq_ignore_ascii_case(&verified.name))
        {
            entry.presence = ToolPresence::Executable(verified.path);
            entry.version = Some(verified.version);
        } else {
            tools.push(ToolEntry {
                name: verified.name,
                presence: ToolPresence::Executable(verified.path),
                version: Some(verified.version),
            });
        }
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    ToolCatalog { tools }
}

fn detect_sandbox(host: &dyn EnvHost, family: OsFamily) -> SandboxInfo {
    let target = match family {
        OsFamily::Linux => TargetOs::Linux,
        OsFamily::MacOs => TargetOs::MacOs,
        OsFamily::Windows => TargetOs::Windows,
        OsFamily::Other => TargetOs::Other,
    };
    let backend = sandbox::backend_for_os(target);
    let available = match family {
        OsFamily::Linux => host.which("bwrap").is_some(),
        OsFamily::MacOs => host.which("sandbox-exec").is_some(),
        OsFamily::Windows => {
            #[cfg(windows)]
            {
                crate::platform::dirs::TargetOs::current() == TargetOs::Windows
                    && sandbox::resolve_backend().is_ok()
            }
            #[cfg(not(windows))]
            {
                let _ = host;
                false
            }
        }
        OsFamily::Other => false,
    };
    let description = if available {
        match backend {
            SandboxBackend::Bwrap => "Bubblewrap (`bwrap`) sandbox".to_owned(),
            SandboxBackend::SandboxExec => "`sandbox-exec` (seatbelt) sandbox".to_owned(),
            SandboxBackend::Windows => {
                "Windows sandbox (AppContainer, job object and per-run ACLs)".to_owned()
            }
            SandboxBackend::Unsupported => "no OS sandbox is available on this platform".to_owned(),
        }
    } else {
        match backend {
            SandboxBackend::Bwrap => "Bubblewrap (`bwrap`) sandbox unavailable".to_owned(),
            SandboxBackend::SandboxExec => "`sandbox-exec` (seatbelt) sandbox unavailable".to_owned(),
            SandboxBackend::Windows => {
                "Windows sandbox unavailable (required confinement capability is missing)"
                    .to_owned()
            }
            SandboxBackend::Unsupported => {
                "no OS sandbox is available on this platform".to_owned()
            }
        }
    };
    let refusal = if available {
        None
    } else {
        Some(sandbox::unavailable_message(target, "command"))
    };
    SandboxInfo {
        backend,
        available,
        description,
        refusal,
    }
}

fn builtin_shell_for(host: &dyn EnvHost, shells: &ShellCatalog, name: &str) -> Option<ShellKind> {
    // Windows cmd builtins (`dir`, `type`) belong to cmd even when another shell is present.
    if let Some(cmd) = shells
        .available
        .iter()
        .find(|entry| entry.kind == ShellKind::Cmd)
        && host.builtin(ShellKind::Cmd, name)
    {
        return Some(cmd.kind);
    }
    shells
        .available
        .iter()
        .find(|entry| host.builtin(entry.kind, name))
        .map(|entry| entry.kind)
}

/// Shell builtins that the catalog cares about; no path is invented for them.
pub fn is_shell_builtin(shell: ShellKind, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    match shell {
        ShellKind::Cmd => matches!(
            name.as_str(),
            "dir"
                | "type"
                | "echo"
                | "cd"
                | "set"
                | "copy"
                | "del"
                | "move"
                | "mkdir"
                | "rmdir"
                | "ren"
                | "cls"
                | "exit"
                | "call"
                | "start"
                | "setlocal"
                | "endlocal"
                | "ver"
        ),
        ShellKind::Sh | ShellKind::Bash | ShellKind::Zsh | ShellKind::Fish => {
            matches!(name.as_str(), "type" | "echo" | "cd")
        }
        ShellKind::Pwsh | ShellKind::PowerShell => false,
    }
}

// ---------------------------------------------------------------------------------------------
// OS info detection (native sources, honest None when unavailable)
// ---------------------------------------------------------------------------------------------

/// Parses the `NAME`/`PRETTY_NAME` and `VERSION_ID` keys of an os-release document.
pub fn parse_os_release(text: &str) -> (Option<String>, Option<String>) {
    let mut name: Option<String> = None;
    let mut pretty: Option<String> = None;
    let mut version: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = os_release_value(value.trim());
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "NAME" => name = Some(value),
            "PRETTY_NAME" => pretty = Some(value),
            "VERSION_ID" => version = Some(value),
            _ => {}
        }
    }
    (pretty.or(name), version)
}

fn os_release_value(raw: &str) -> String {
    let raw = raw.trim();
    let body = raw
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            raw.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        });
    let Some(body) = body else {
        return raw.to_owned();
    };
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(escaped @ ('"' | '\\' | '$' | '`')) => out.push(escaped),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Detects the running OS from native sources. Unknown fields stay `None`.
pub fn detect_os_info() -> OsInfo {
    #[cfg(target_os = "linux")]
    {
        detect_linux_os_info()
    }
    #[cfg(target_os = "macos")]
    {
        detect_macos_os_info()
    }
    #[cfg(target_os = "windows")]
    {
        detect_windows_os_info()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        OsInfo {
            family: OsFamily::Other,
            name: None,
            version: None,
            kernel: None,
            arch: Some(std::env::consts::ARCH.to_owned()),
        }
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_os_info() -> OsInfo {
    let text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok();
    let (name, version) = text
        .as_deref()
        .map(parse_os_release)
        .unwrap_or((None, None));
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    OsInfo {
        family: OsFamily::Linux,
        name,
        version,
        kernel,
        arch: Some(std::env::consts::ARCH.to_owned()),
    }
}

#[cfg(target_os = "macos")]
fn detect_macos_os_info() -> OsInfo {
    let name = os_tool_output(&["/usr/bin/sw_vers", "sw_vers"], &["-productName"]);
    let version = os_tool_output(&["/usr/bin/sw_vers", "sw_vers"], &["-productVersion"])
        .or_else(|| os_tool_output(&["/usr/sbin/sysctl", "sysctl"], &["-n", "kern.osproductversion"]));
    let kernel = os_tool_output(&["/usr/sbin/sysctl", "sysctl"], &["-n", "kern.osrelease"])
        .or_else(|| os_tool_output(&["/usr/bin/uname", "uname"], &["-r"]));
    OsInfo {
        family: OsFamily::MacOs,
        name,
        version,
        kernel,
        arch: Some(std::env::consts::ARCH.to_owned()),
    }
}

#[cfg(target_os = "macos")]
fn os_tool_output(candidates: &[&str], args: &[&str]) -> Option<String> {
    for program in candidates {
        let output = std::process::Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if output.status.success()
            && let Ok(text) = String::from_utf8(output.stdout)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn detect_windows_os_info() -> OsInfo {
    let version = crate::platform::winapi::os_version().map(|(major, minor, build)| {
        if build > 0 {
            format!("{major}.{minor}.{build}")
        } else {
            format!("{major}.{minor}")
        }
    });
    let name = crate::platform::winapi::product_name();
    OsInfo {
        family: OsFamily::Windows,
        name,
        version,
        kernel: None,
        arch: Some(std::env::consts::ARCH.to_owned()),
    }
}

// ---------------------------------------------------------------------------------------------
// Local game-asset tool detection (Sculta + Blender) and its cache
// ---------------------------------------------------------------------------------------------

fn blender_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "blender.exe"
    } else {
        "blender"
    }
}

/// Bounded local `--version` probe of the resolved Blender executable. Timeout, spawn error,
/// non-zero exit or unparseable output is an honest `None`.
fn probe_blender_version(path: &Path) -> Option<String> {
    if !crate::platform::fs::is_executable(path) {
        return None;
    }
    let program = path.to_string_lossy();
    match crate::wave4::run_capture(&program, &["--version"], BLENDER_VERSION_TIMEOUT) {
        Ok((true, output)) => crate::detection::engines::parse_version_output(&output),
        _ => None,
    }
}

/// Real Blender detection: `BLENDER_BIN` only when it names an existing executable file,
/// otherwise `blender` (`blender.exe` on Windows) through the existing PATH lookup. No install
/// path, vendor or hardware assumption.
pub fn detect_blender_on_host() -> BlenderGameAsset {
    let configured = std::env::var("BLENDER_BIN").ok();
    detect_blender_with(
        configured.as_deref(),
        |name| crate::platform::which::which(name),
        |path| crate::platform::fs::is_executable(path),
        probe_blender_version,
    )
}

/// Testable core of [`detect_blender_on_host`] with injected environment, PATH lookup,
/// executability check and bounded version probe.
pub fn detect_blender_with(
    blender_bin: Option<&str>,
    which: impl Fn(&str) -> Option<PathBuf>,
    is_executable: impl Fn(&Path) -> bool,
    probe_version: impl Fn(&Path) -> Option<String>,
) -> BlenderGameAsset {
    let explicit = blender_bin
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| is_executable(path));
    let resolved = explicit.or_else(|| which(blender_binary_name()));
    match resolved {
        Some(path) => BlenderGameAsset {
            available: true,
            path: Some(path.display().to_string()),
            version: probe_version(&path),
        },
        None => BlenderGameAsset::default(),
    }
}

fn game_assets_cache() -> &'static RwLock<GameAssetsDetection> {
    static CACHE: OnceLock<RwLock<GameAssetsDetection>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(GameAssetsDetection::default()))
}

/// Last published game-asset detection (never spawns a process).
pub fn current_game_assets() -> GameAssetsDetection {
    game_assets_cache()
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

fn publish_game_assets(update: impl FnOnce(&mut GameAssetsDetection)) -> GameAssetsDetection {
    let detection = {
        let mut guard = game_assets_cache()
            .write()
            .unwrap_or_else(|error| error.into_inner());
        update(&mut guard);
        guard.clone()
    };
    apply_game_assets_to_runtime(&detection);
    detection
}

/// Publishes the Sculta field from the native `sculta.status` payload, keeping the last Blender
/// field and refreshing the cached runtime snapshot for later prompts/turns.
pub fn set_game_assets_sculta(sculta: ScultaGameAsset) -> GameAssetsDetection {
    publish_game_assets(|detection| detection.sculta = sculta)
}

/// Publishes the Blender field from a worker probe, keeping the last Sculta field.
pub fn set_game_assets_blender(blender: BlenderGameAsset) -> GameAssetsDetection {
    publish_game_assets(|detection| detection.blender = blender)
}

fn apply_game_assets_to_runtime(detection: &GameAssetsDetection) {
    let cache = global_cache();
    let mut guard = cache
        .slot
        .write()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(env) = guard.as_ref()
        && env.game_assets != *detection
    {
        let mut next = (**env).clone();
        next.game_assets = detection.clone();
        *guard = Some(Arc::new(next));
    }
}

fn with_detected_game_assets(mut env: RuntimeEnv) -> RuntimeEnv {
    env.game_assets = current_game_assets();
    env
}

// ---------------------------------------------------------------------------------------------
// Process/session cache and manual refresh
// ---------------------------------------------------------------------------------------------

/// Per-process cache of the detected snapshot. The lock is held while detecting so concurrent
/// callers share one probe instead of re-scanning.
#[derive(Default)]
pub(crate) struct EnvCache {
    slot: RwLock<Option<Arc<RuntimeEnv>>>,
}

impl EnvCache {
    pub(crate) fn get(&self, detect: impl FnOnce() -> RuntimeEnv) -> Arc<RuntimeEnv> {
        let mut guard = self.slot.write().unwrap_or_else(|error| error.into_inner());
        if let Some(env) = guard.as_ref() {
            return Arc::clone(env);
        }
        let env = Arc::new(detect());
        *guard = Some(Arc::clone(&env));
        env
    }

    pub(crate) fn invalidate(&self) {
        let mut guard = self.slot.write().unwrap_or_else(|error| error.into_inner());
        *guard = None;
    }

    pub(crate) fn refresh(&self, detect: impl FnOnce() -> RuntimeEnv) -> Arc<RuntimeEnv> {
        let mut guard = self.slot.write().unwrap_or_else(|error| error.into_inner());
        let env = Arc::new(detect());
        *guard = Some(Arc::clone(&env));
        env
    }
}

fn global_cache() -> &'static EnvCache {
    static CACHE: OnceLock<EnvCache> = OnceLock::new();
    CACHE.get_or_init(EnvCache::default)
}

/// The cached snapshot of this process; repeated calls do not probe again until `refresh` or
/// `invalidate`.
pub fn current() -> Arc<RuntimeEnv> {
    global_cache().get(|| with_detected_game_assets(RuntimeEnv::detect(&SystemEnvHost)))
}

/// Drops the cached snapshot; the next `current()` detects again.
pub fn invalidate() {
    global_cache().invalidate();
}

/// Re-detects and replaces the cached snapshot (`invalidate()` plus immediate `current()`).
pub fn refresh() -> Arc<RuntimeEnv> {
    global_cache().refresh(|| with_detected_game_assets(RuntimeEnv::detect(&SystemEnvHost)))
}

// ---------------------------------------------------------------------------------------------
// Pure test doubles (never compiled into production builds)
// ---------------------------------------------------------------------------------------------









