//! Orchestrator and specialist targets stored on a project.
//!
//! These are the legacy `OrchestratorChoice`, `SpecialistChoice` and
//! `ProjectAnalysis` records. Optional JSON keys are absent, not null, when
//! the legacy row did not set them.

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::id::ProviderId;
use crate::str_enum::str_enum;
use crate::text::{check_finite, check_len};

str_enum!(
    #[derive(Default)]
    OrchestratorEffort, "orchestrator_effort", {
    #[default]
    Default => "default",
    None => "none",
    Minimal => "minimal",
    Low => "low",
    Medium => "medium",
    High => "high",
    Xhigh => "xhigh",
    Max => "max",
});

str_enum!(
    #[derive(Default)]
    SpecialistEffort, "specialist_effort", {
    #[default]
    Default => "default",
    Low => "low",
    Medium => "medium",
    High => "high",
    Xhigh => "xhigh",
    Max => "max",
});

str_enum!(
    #[derive(Default)]
    SpecialistRuntime, "specialist_runtime", {
    #[default]
    Claude => "claude",
    Agy => "agy",
    Codex => "codex",
    Cursor => "cursor",
    Opencode => "opencode",
    Commandcode => "commandcode",
    Default => "default",
});

str_enum!(CodexSource, "codex_source", {
    Chatgpt => "chatgpt",
    Hopper => "hopper",
    Openrouter => "openrouter",
    Custom => "custom",
});

str_enum!(Engine, "engine", {
    Cli => "cli",
    Api => "api",
});

/// One specialist target. `base_url` is `baseUrl` in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpecialistChoice {
    pub runtime: SpecialistRuntime,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<Engine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<SpecialistEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CodexSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl SpecialistChoice {
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.model, "specialist.model", 200)?;
        if let Some(account) = &self.account {
            check_len(account, "specialist.account", 200)?;
        }
        if let Some(provider) = &self.provider {
            ProviderId::new(provider.as_str())?;
        }
        if let Some(base_url) = &self.base_url {
            check_len(base_url, "specialist.base_url", 4_096)?;
        }
        Ok(())
    }
}

/// One orchestrator target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrchestratorChoice {
    pub provider: ProviderId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<OrchestratorEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<SpecialistRuntime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CodexSource>,
}

impl OrchestratorChoice {
    pub fn validate(&self) -> Result<(), ValidationError> {
        ProviderId::new(self.provider.as_str())?;
        check_len(&self.model, "orchestrator.model", 200)?;
        if let Some(account) = &self.account {
            check_len(account, "orchestrator.account", 200)?;
        }
        Ok(())
    }
}

/// A pre-flight booster report stored with the project. JSON keys are camelCase.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAnalysis {
    pub plugin_id: String,
    pub id: String,
    pub name: String,
    pub verdict: String,
    pub score: f64,
}

impl ProjectAnalysis {
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.plugin_id, "analysis.plugin_id", 200)?;
        check_len(&self.id, "analysis.id", 200)?;
        check_len(&self.name, "analysis.name", 4_096)?;
        check_len(&self.verdict, "analysis.verdict", 200)?;
        check_finite(self.score, "analysis.score")?;
        Ok(())
    }
}

