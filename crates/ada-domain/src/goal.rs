//! A task goal: the objective, its budget and the last audit.
//!
//! JSON matches the legacy `TaskGoal` / `TaskGoalAudit` camelCase shape.
//! `pausedForPermission` and `lastAudit` may be absent on older rows.

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::str_enum::str_enum;
use crate::text::{check_len, check_time, require_nonblank};

str_enum!(TaskGoalStatus, "task_goal_status", {
    Active => "active",
    Paused => "paused",
    Blocked => "blocked",
    BudgetLimited => "budgetLimited",
    Complete => "complete",
});

/// One audit at the end of a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskGoalAudit {
    pub at: i64,
    pub progress: bool,
    pub complete: bool,
    pub reason: String,
    pub model: String,
}

impl TaskGoalAudit {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.at < 0 {
            return Err(ValidationError::BelowMinimum {
                field: "goal.last_audit.at",
                min: 0,
                got: self.at,
            });
        }
        check_len(&self.reason, "goal.last_audit.reason", 5_000)?;
        check_len(&self.model, "goal.last_audit.model", 200)?;
        Ok(())
    }
}

/// The objective a task keeps working toward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskGoal {
    pub id: String,
    pub objective: String,
    pub status: TaskGoalStatus,
    pub token_budget: u64,
    pub baseline_tokens: u64,
    pub tokens_used: u64,
    pub turns_used: u64,
    pub max_turns: u64,
    pub fail_streak: u32,
    pub status_reason: String,
    pub auto_continue: bool,
    /// Absent on rows written before the flag existed.
    #[serde(default)]
    pub paused_for_permission: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_audit: Option<TaskGoalAudit>,
}

impl TaskGoal {
    pub fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.id, "goal.id", 128)?;
        require_nonblank(&self.objective, "goal.objective")?;
        check_len(&self.objective, "goal.objective", 5_000)?;
        check_len(&self.status_reason, "goal.status_reason", 5_000)?;
        check_time(self.created_at, self.updated_at)?;
        if let Some(audit) = &self.last_audit {
            audit.validate()?;
        }
        Ok(())
    }
}

