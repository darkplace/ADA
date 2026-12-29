use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::id::{ProjectId, UnknownId, validate_token};
use crate::str_enum::str_enum;
use crate::text::{check_time, is_blank, require_nonblank};

str_enum!(
    /// How much an open question blocks the analysis. Names match the legacy ledger.
    UnknownSeverity, "unknown_severity", {
    Low => "low",
    Medium => "medium",
    High => "high",
});

/// A question an analysis left open, kept in the project ledger until a later pass closes it.
///
/// `raised_by` names the event that raised it and `closed_by` the one that settled it. An open
/// unknown has no `closed_by`; a closed one must carry a non-empty `resolution`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Unknown {
    pub id: UnknownId,
    pub project_id: ProjectId,
    pub question: String,
    pub severity: UnknownSeverity,
    /// Commands or checks that would settle the question.
    pub probes: Vec<String>,
    /// What to do to settle it.
    pub settle: String,
    pub raised_by: String,
    pub closed_by: Option<String>,
    pub resolution: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Unknown {
    pub fn validate(&self) -> Result<(), ValidationError> {
        UnknownId::new(self.id.as_str())?;
        ProjectId::new(self.project_id.as_str())?;
        validate_token(&self.raised_by, "unknown.raised_by")?;
        require_nonblank(&self.question, "unknown.question")?;
        if self.probes.iter().any(|probe| is_blank(probe)) {
            return Err(ValidationError::EmptyField {
                field: "unknown.probes",
            });
        }
        if let Some(closed_by) = &self.closed_by {
            validate_token(closed_by, "unknown.closed_by")?;
            require_nonblank(&self.resolution, "unknown.resolution")?;
        }
        check_time(self.created_at, self.updated_at)
    }

    pub fn is_open(&self) -> bool {
        self.closed_by.is_none()
    }
}

