//! Detection of the CLI coding agents installed on this computer.
//!
//! Ported/adapted from `storytold/craft-anything` `crates/ai/src/detect.rs` and
//! `crates/ai/src/cli_agents/mod.rs` (known list), licensed MIT OR Apache-2.0. Copyright Craft
//! Anything contributors. Adapted for ADA: detection uses the portable `platform::which`
//! lookup without subprocesses and maps the known catalog to the ADA runtime ids used by the
//! Specialist settings and the future own harness.

use std::path::{Path, PathBuf};

use crate::platform::dirs::TargetOs;

/// One known CLI agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub detected: bool,
    pub path: Option<PathBuf>,
    pub needs_key: bool,
    pub reason: String,
}

impl AgentRow {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "kind": self.kind,
            "detected": self.detected,
            "path": self.path.as_ref().map(|path| path.display().to_string()),
            "needsKey": self.needs_key,
            "reason": self.reason,
        })
    }
}

struct KnownAgent {
    id: &'static str,
    name: &'static str,
    kind: &'static str,
    programs: &'static [&'static str],
    /// Builder platform identifier (from the legacy detector's `ai detect` model/name) when it is one the Builder
    /// can configure; `None` keeps it out of the known-platform alias list.
    platform: Option<&'static str>,
    aliases: &'static [&'static str],
}

const KNOWN: &[KnownAgent] = &[
    KnownAgent {
        id: "claude",
        name: "Claude Code",
        kind: "agent_cli",
        programs: &["claude"],
        platform: Some("claude-code"),
        aliases: &["claude-code"],
    },
    KnownAgent {
        id: "codex",
        name: "Codex",
        kind: "agent_cli",
        programs: &["codex"],
        platform: Some("codex"),
        aliases: &[],
    },
    KnownAgent {
        id: "opencode",
        name: "OpenCode",
        kind: "agent_cli",
        programs: &["opencode"],
        platform: Some("opencode"),
        aliases: &[],
    },
    KnownAgent {
        id: "commandcode",
        name: "CommandCode",
        kind: "agent_cli",
        programs: &["commandcode", "cmd"],
        platform: Some("commandcode"),
        aliases: &[],
    },
    KnownAgent {
        id: "agy",
        name: "Antigravity",
        kind: "agent_cli",
        programs: &["agy", "antigravity"],
        platform: Some("antigravity"),
        aliases: &["agy", "antigravity"],
    },
    KnownAgent {
        id: "cursor",
        name: "Grok Build",
        kind: "agent_cli",
        programs: &["grok", "cursor-agent", "agent"],
        platform: Some("cursor"),
        aliases: &["grok"],
    },
    KnownAgent {
        id: "copilot",
        name: "GitHub Copilot",
        kind: "agent_cli",
        programs: &["copilot"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "gemini",
        name: "Gemini CLI",
        kind: "agent_cli",
        programs: &["gemini"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "hermes",
        name: "Hermes Agent",
        kind: "agent_cli",
        programs: &["hermes"],
        platform: Some("hermes"),
        aliases: &["hermes"],
    },
    KnownAgent {
        id: "qwen",
        name: "Qwen Code",
        kind: "agent_cli",
        programs: &["qwen"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "goose",
        name: "Goose",
        kind: "agent_cli",
        programs: &["goose"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "maki",
        name: "Maki",
        kind: "agent_cli",
        programs: &["maki"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "aider",
        name: "Aider",
        kind: "agent_cli",
        programs: &["aider"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "dsh",
        name: "DeepSeek Harness",
        kind: "agent_cli",
        programs: &["dsh"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "devin",
        name: "Devin",
        kind: "agent_cli",
        programs: &["devin"],
        platform: None,
        aliases: &[],
    },
    KnownAgent {
        id: "kimi",
        name: "Kimi Code CLI",
        kind: "agent_cli",
        programs: &["kimi"],
        platform: Some("kimi-code"),
        aliases: &["kimi", "kimi-code"],
    },
    KnownAgent {
        id: "zcode",
        name: "ZCode",
        kind: "agent_cli",
        programs: &["zcode"],
        platform: Some("zcode"),
        aliases: &[],
    },
];

fn program_allowed(program: &str, platform: TargetOs) -> bool {
    // `cmd` is the Windows command interpreter, not CommandCode's CLI.
    !(platform == TargetOs::Windows && program == "cmd")
}

/// Detect every known CLI agent with the portable `which` lookup.
pub fn detect() -> Vec<AgentRow> {
    detect_with(
        |name| crate::platform::which::which(name),
        TargetOs::current(),
    )
}

/// [`detect`] with an injected lookup and OS so tests never depend on the machine.
pub fn detect_with(
    mut find: impl FnMut(&str) -> Option<PathBuf>,
    platform: TargetOs,
) -> Vec<AgentRow> {
    KNOWN
        .iter()
        .map(|agent| {
            let found = agent
                .programs
                .iter()
                .filter(|program| program_allowed(program, platform))
                .find_map(|program| find(program));
            let detected = found.is_some();
            let reason = match &found {
                Some(path) => format!("found {} at {}", agent.name, path.display()),
                None => format!(
                    "{} was not found on PATH or in the usual install folders",
                    agent.name
                ),
            };
            AgentRow {
                id: agent.id.to_owned(),
                name: agent.name.to_owned(),
                kind: agent.kind.to_owned(),
                detected,
                path: found,
                needs_key: false,
                reason,
            }
        })
        .collect()
}

/// Platform aliases known to the Builder backend, derived from the agent catalog instead of a
/// hardcoded `PLATFORMS` gate. Detected backends are accepted independently of this list.
pub fn builder_platform_aliases() -> Vec<&'static str> {
    let mut aliases = Vec::new();
    for agent in KNOWN {
        if let Some(platform) = agent.platform {
            for name in [platform].into_iter().chain(agent.aliases.iter().copied()) {
                if !aliases.contains(&name) {
                    aliases.push(name);
                }
            }
        }
    }
    aliases.extend(["kimicode", "custom"]);
    aliases
}

/// Whether `token` (already normalized by the caller) is a known Builder platform alias.
pub fn is_builder_platform(token: &str) -> bool {
    builder_platform_aliases()
        .iter()
        .any(|alias| normalize(alias) == token)
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether the path names an executable file on this OS.
pub fn is_existing_file(path: &Path) -> bool {
    crate::platform::fs::is_executable(path)
}

