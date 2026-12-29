use serde::{Deserialize, Serialize};

use crate::id::{MessageId, TaskId};
use crate::message::MessageRole;

/// A live fact emitted while a [`crate::Command`] runs.
///
/// This is not [`crate::Event`]. The store keeps an open `kind` plus `payload`
/// row. `DomainEvent` is the closed stream an NSH or GPUI client can match on.
///
/// JSON is one object per event. The discriminator is the string field `type`
/// (`taskQueued`, `taskStarted`, `messageAppended`, `taskCompleted`,
/// `taskFailed`). Other fields use camelCase, matching the rest of the domain.
/// Every variant has `taskId` and `at` (Unix time in milliseconds).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum DomainEvent {
    #[serde(rename = "taskQueued", rename_all = "camelCase")]
    TaskQueued { task_id: TaskId, at: i64 },

    #[serde(rename = "taskStarted", rename_all = "camelCase")]
    TaskStarted { task_id: TaskId, at: i64 },

    #[serde(rename = "messageAppended", rename_all = "camelCase")]
    MessageAppended {
        task_id: TaskId,
        at: i64,
        message_id: MessageId,
        role: MessageRole,
        body: String,
    },

    #[serde(rename = "taskCompleted", rename_all = "camelCase")]
    TaskCompleted { task_id: TaskId, at: i64 },

    /// The provider failed. `error` is the provider message, safe for the UI
    /// stream: a client that only listens to events must not need the returned
    /// `BusError` to render the failure.
    #[serde(rename = "taskFailed", rename_all = "camelCase")]
    TaskFailed {
        task_id: TaskId,
        at: i64,
        error: String,
    },
}
