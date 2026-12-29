//! The TaskView history by pages. `openTask` carries only the newest [`EVENT_PAGE`] events; the
//! views ask for the page before the oldest one they hold with `ada.task.history`.
//!
//! This is a read, not a write: it never touches the snapshot revision. The answer is the
//! `ada.task.history` host event, `{ taskId, events, hasOlder, firstEventId }`, with the same event
//! shape as `openTask.events`.
use ada_domain::{Event, EventId, TaskId};
use ada_store::{Store, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::commands::CommandError;

/// The post the views send, and the host event that answers it.
pub const COMMAND: &str = "ada.task.history";
pub const EVENT: &str = "ada.task.history";

/// Events carried by `openTask`, and the default size of a history page.
pub const EVENT_PAGE: usize = 200;

/// Largest page one request may ask for.
pub const MAX_LIMIT: usize = 500;

/// `ada.task.history` data. Both ids are validated while parsing, so an empty task id or an event
/// id that is not positive is a malformed request.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryRequest {
    pub task_id: TaskId,
    /// The id of the oldest event the views already hold; the page ends right before it.
    pub before_event: EventId,
    /// Absent means [`EVENT_PAGE`]; anything else is held to `1..=`[`MAX_LIMIT`].
    #[serde(default)]
    pub limit: Option<i64>,
}

impl HistoryRequest {
    /// The page size: the default when absent, otherwise the value held to `1..=MAX_LIMIT`.
    pub fn page_size(&self) -> usize {
        self.limit.map_or(EVENT_PAGE, |limit| {
            usize::try_from(limit.clamp(1, MAX_LIMIT as i64)).unwrap_or(EVENT_PAGE)
        })
    }
}

/// One page of a task's events, oldest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page<'a> {
    pub events: &'a [Event],
    /// Whether the task has events older than the first one of the page.
    pub has_older: bool,
    /// The id of the first event of the page; `None` for an empty page.
    pub first_event_id: Option<i64>,
}

/// The newest `limit` events of `events` (sorted by id, oldest first) whose id is below `before`;
/// every event counts when `before` is `None`.
pub fn page(events: &[Event], before: Option<i64>, limit: usize) -> Page<'_> {
    let end = before.map_or(events.len(), |before| {
        events.partition_point(|event| event.id.get() < before)
    });
    let start = end.saturating_sub(limit);
    let events = &events[start..end];
    Page {
        events,
        has_older: start > 0,
        first_event_id: events.first().map(|event| event.id.get()),
    }
}

/// Parses and answers one `ada.task.history` post. An id that does not parse, a request with an
/// unknown field and a task that does not exist are errors; a page past the start is simply empty.
pub fn run(store: &Store, data: Value) -> Result<Value, CommandError> {
    let request: HistoryRequest =
        serde_json::from_value(data).map_err(|error| CommandError::Malformed(error.to_string()))?;
    if store.tasks().get(&request.task_id)?.is_none() {
        return Err(CommandError::Store(StoreError::NotFound {
            entity: "task",
            id: request.task_id.to_string(),
        }));
    }
    let events = store.events().list_for_task(&request.task_id)?;
    let page = page(
        &events,
        Some(request.before_event.get()),
        request.page_size(),
    );
    Ok(json!({
        "taskId": request.task_id,
        "events": page.events.iter().map(crate::snapshot::event_json).collect::<Vec<_>>(),
        "hasOlder": page.has_older,
        "firstEventId": page.first_event_id,
    }))
}

/// What the views get when the request fails: the task it named, when it parsed, and the text.
pub fn failure(data: &Value, error: &CommandError) -> Value {
    json!({
        "taskId": data.get("taskId").and_then(Value::as_str),
        "ok": false,
        "error": error.to_string(),
    })
}
