use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::choice::OrchestratorEffort;
use crate::goal::TaskGoal;
use crate::id::{ProjectId, ProviderId, TaskId};
use crate::project::TargetKind;
use crate::str_enum::str_enum;
use crate::text::{check_cost, check_len, check_sql_u64, check_time, require_nonblank};

str_enum!(
    /// Legacy `TASK_STATES`, including `awaiting-user`.
    TaskState, "task_state", {
    Pending => "pending",
    Running => "running",
    Waiting => "waiting",
    AwaitingUser => "awaiting-user",
    Stopped => "stopped",
    Done => "done",
    Failed => "failed",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
    Refused => "refused",
});

str_enum!(
    #[derive(Default)]
    PermissionMode, "permission_mode", {
    Ask => "ask",
    #[default]
    Safety => "safety",
    Auto => "auto",
});

impl PermissionMode {
    /// Effective modes exposed to people: Preguntar (`safety`) and Auto (`auto`). The legacy strict
    /// `ask` variant is only kept so old stored rows can still be parsed.
    pub const EFFECTIVE: &'static [PermissionMode] = &[PermissionMode::Safety, PermissionMode::Auto];

    /// Legacy `ask` collapses to `safety`; every other value stays itself.
    pub const fn effective(self) -> PermissionMode {
        match self {
            PermissionMode::Ask => PermissionMode::Safety,
            other => other,
        }
    }

    /// Parses a stored or posted value, accepting `ask` as an alias for `safety`.
    pub fn parse_effective(value: &str) -> Result<Self, ValidationError> {
        Self::parse(value).map(Self::effective)
    }

    /// The value new writes and snapshots emit: never legacy `ask`.
    pub const fn effective_str(self) -> &'static str {
        self.effective().as_str()
    }
}

fn permission_mode_alias<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PermissionMode, D::Error> {
    let value = String::deserialize(deserializer)?;
    PermissionMode::parse_effective(&value).map_err(serde::de::Error::custom)
}

/// Legacy `TASK_TITLE_MAX`: the sidebar name, in characters.
pub const TASK_TITLE_MAX: usize = 80;

/// A task that belongs to one project. Conversation text lives in [`crate::Message`].
///
/// `title`, `model`, `source_root` and `target_path` may be empty. An empty
/// legacy provider or orchestrator effort is [`None`]. An empty title is kept
/// empty; [`Task::effective_title`] is what the UI shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    pub id: TaskId,
    pub project_id: ProjectId,
    /// Empty on older rows, which fall back to the request. At most 80 characters.
    #[serde(default)]
    pub title: String,
    pub request: String,
    pub state: TaskState,
    pub source_root: String,
    pub model: String,
    /// Legacy empty string means the task inherits its project's provider.
    #[serde(default)]
    pub provider: Option<ProviderId>,
    #[serde(default)]
    pub orchestrator_effort: Option<OrchestratorEffort>,
    #[serde(default, deserialize_with = "permission_mode_alias")]
    pub permission_mode: PermissionMode,
    /// Legacy empty string means the task has no target of its own.
    #[serde(default)]
    pub target_kind: Option<TargetKind>,
    #[serde(default)]
    pub target_path: String,
    #[serde(default)]
    pub goal: Option<TaskGoal>,
    #[serde(default)]
    pub in_work: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub permission_grants: Vec<String>,
    pub result: String,
    pub error: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub specialist_cost_usd: f64,
    #[serde(default)]
    pub owner: Option<String>,
}

impl Task {
    pub fn validate(&self) -> Result<(), ValidationError> {
        TaskId::new(self.id.as_str())?;
        ProjectId::new(self.project_id.as_str())?;
        if let Some(provider) = &self.provider {
            ProviderId::new(provider.as_str())?;
        }
        check_len(&self.title, "task.title", TASK_TITLE_MAX)?;
        require_nonblank(&self.request, "task.request")?;
        check_len(&self.model, "task.model", 200)?;
        check_len(&self.source_root, "task.source_root", 4_096)?;
        check_len(&self.target_path, "task.target_path", 4_096)?;
        for grant in &self.permission_grants {
            check_len(grant, "task.permission_grants", 4_096)?;
        }
        if let Some(goal) = &self.goal {
            goal.validate()?;
        }
        if let Some(owner) = &self.owner {
            check_len(owner, "task.owner", 200)?;
        }
        check_time(self.created_at, self.updated_at)?;
        check_sql_u64(self.tokens_in, "task.tokens_in")?;
        check_sql_u64(self.tokens_out, "task.tokens_out")?;
        check_cost(self.cost_usd, "task.cost_usd")?;
        check_cost(self.specialist_cost_usd, "task.specialist_cost_usd")?;
        Ok(())
    }

    /// The name the sidebar shows. An empty or blank title falls back to the
    /// request, collapsed to one line and cut at [`TASK_TITLE_MAX`] characters.
    pub fn effective_title(&self) -> String {
        let source = if self.title.trim().is_empty() {
            self.request.as_str()
        } else {
            self.title.as_str()
        };
        bounded_line(source)
    }
}

fn bounded_line(value: &str) -> String {
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TASK_TITLE_MAX {
        return line;
    }
    let prefix: String = line.chars().take(TASK_TITLE_MAX - 1).collect();
    let mut out = prefix.trim_end().to_owned();
    out.push('\u{2026}');
    out
}

