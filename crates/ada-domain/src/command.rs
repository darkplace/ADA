use serde::{Deserialize, Serialize};

use crate::id::{MessageId, TaskId};

/// Work the S0 command bus accepts.
///
/// Project create, update and delete stay on the store. This enum is only the
/// agent turn, so a later command can be added without a project API on the bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Command {
    /// Run one provider completion for an existing task.
    ///
    /// `message_id` is allocated by the facade that owns the store, not by the
    /// bus: a retry or replay must be able to reuse an idempotency key and must
    /// never collide with an earlier assistant message. `prompt` is the user
    /// text. The model and system prompt belong to the bus that dispatches it.
    #[serde(rename = "startTask", rename_all = "camelCase")]
    StartTask {
        task_id: TaskId,
        message_id: MessageId,
        prompt: String,
    },
}
