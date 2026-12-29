//! The state one message's own controls keep: `ada.chat.context.set`.
//!
//! The legacy kept `{ formState }` per task and message in `localStorage`
//! (`rea-harness.openui.<taskId>.<messageId>`) and handed it back to the component that drew the
//! message, so a form came back with the values the person had left in it. The state belongs to the
//! message, so here it is a column of `messages` (migration 0010), read back with the snapshot.
//!
//! It never reaches the model by itself: a view composes what to send when the person continues the
//! conversation (legacy `toModelMessage`: `User clicked: …` plus `Form values: {…}`), and the model
//! reads exactly that text. `display` (`chat.rs`) is what separates the visible line from it.
//!
//! The write is small and does not change what the views draw, so it answers [`EVENT`] and does not
//! resend the snapshot: a form may save on every change.
use ada_domain::{MessageId, TaskId, validate_context};
use ada_store::{Store, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

/// The post a view sends to keep the state of one message's controls.
pub const COMMAND: &str = "ada.chat.context.set";
/// The answer: `{ ok, taskId, messageId, error }`.
pub const EVENT: &str = "ada.chat.context";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetPost {
    pub task_id: TaskId,
    pub message_id: MessageId,
    /// The whole state of the message's controls, replaced as one object. `{}` clears it.
    pub context: Value,
}

/// Why a post was refused. The text is what the answer carries.
#[derive(Debug, thiserror::Error)]
pub enum ContextError {
    #[error("the message is not stored yet")]
    NotStored,
    #[error("invalid request: {0}")]
    Malformed(String),
    #[error("the database is unavailable, so nothing can be saved")]
    Unavailable,
    #[error(transparent)]
    Validation(#[from] ada_domain::ValidationError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Parses, validates and writes one post, and returns the answer for [`EVENT`]. It runs on the
/// shell's own thread (the post is queued like every other write), so a form change never waits on
/// the views' render.
pub fn save(store: Option<&Store>, data: Value) -> Value {
    let post: SetPost = match serde_json::from_value(data) {
        Ok(post) => post,
        Err(error) => {
            return json!({
                "ok": false,
                "taskId": null,
                "messageId": null,
                "error": ContextError::Malformed(error.to_string()).to_string(),
            });
        }
    };
    let (task_id, message_id) = (post.task_id.to_string(), post.message_id.to_string());
    match write(store, &post) {
        Ok(()) => json!({"ok": true, "taskId": task_id, "messageId": message_id, "error": null}),
        Err(error) => json!({
            "ok": false,
            "taskId": task_id,
            "messageId": message_id,
            "error": error.to_string(),
        }),
    }
}

fn write(store: Option<&Store>, post: &SetPost) -> Result<(), ContextError> {
    let store = store.ok_or(ContextError::Unavailable)?;
    // The shape and the size are the domain's rule, so a written row always reads back.
    validate_context(&post.context)?;
    let written = store
        .messages()
        .set_context(&post.task_id, &post.message_id, &post.context)?;
    if written {
        Ok(())
    } else {
        // A reply that is still streaming has no row yet: the views save once it lands, and the id
        // they save under is the one the row keeps (`ada.chat.started`).
        Err(ContextError::NotStored)
    }
}

