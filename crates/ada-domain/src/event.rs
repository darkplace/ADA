use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ValidationError;
use crate::id::{EventId, TaskId};
use crate::text::require_text;

/// An event before SQLite assigns its row id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventDraft {
    pub task_id: TaskId,
    pub at: i64,
    pub kind: String,
    pub summary: String,
    pub payload: Value,
}

/// A stored task event. `id` comes from SQLite `AUTOINCREMENT`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Event {
    pub id: EventId,
    pub task_id: TaskId,
    pub at: i64,
    pub kind: String,
    pub summary: String,
    pub payload: Value,
}

impl EventDraft {
    pub fn validate(&self) -> Result<(), ValidationError> {
        TaskId::new(self.task_id.as_str())?;
        validate_event_fields(self.at, &self.kind, &self.summary)
    }
}

impl Event {
    pub fn validate(&self) -> Result<(), ValidationError> {
        EventId::new(self.id.get())?;
        TaskId::new(self.task_id.as_str())?;
        validate_event_fields(self.at, &self.kind, &self.summary)
    }
}

fn validate_event_fields(at: i64, kind: &str, summary: &str) -> Result<(), ValidationError> {
    if at < 0 {
        return Err(ValidationError::BelowMinimum {
            field: "event.at",
            min: 0,
            got: at,
        });
    }
    require_text(kind, "event.kind", 120)?;
    require_text(summary, "event.summary", 4_000)?;
    Ok(())
}
