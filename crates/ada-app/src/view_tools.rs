//! The OpenUI view tools: `task_snapshot` and `project_tasks`.
//!
//! Ported from the legacy `src/main/openui.ts` `TOOLS` and the `toolProvider` of
//! `src/renderer/src/components/chat/OpenUIMessage.tsx`, where the renderer answered a program's
//! `Query` from data it already had in the window. A view asks here instead, the shell answers from
//! the snapshot it already holds (the loaded tasks and their projects), and nothing new is read: no
//! query, no network, no worker. The answer is addressed to the message that asked, so a reply that
//! arrives after its message was replaced is dropped by its own `requestId`.
//!
//! Arguments are never trusted: the tool name is one of [`TOOLS`] and the task has to be a loaded
//! one. Everything else in the post is correlation.
use ada_domain::{MessageId, Project, Task, TaskId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::data::AppData;

/// The post a view sends for one tool call.
pub const QUERY: &str = "ada.chat.view.tool";
/// The answer, one per post: `{ ok, requestId, taskId, messageId, tool, output | error }`.
pub const RESULT: &str = "ada.chat.view.tool.result";

/// The tools a program may name, in the legacy order. `openui.rs` tells the model about exactly
/// these, so the prompt and this list cannot drift apart.
pub const TOOLS: [&str; 2] = ["task_snapshot", "project_tasks"];

/// The legacy `listTasks({ limit: 200 })` bound on the table.
pub const MAX_ROWS: usize = 200;

/// The most a view may name its own call.
const MAX_REQUEST_ID: usize = 64;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Query {
    /// The task the asking message belongs to.
    pub task_id: TaskId,
    /// The message that asked; carried back so the view binds the answer to that row.
    pub message_id: MessageId,
    /// The view's own id for this call.
    pub request_id: String,
    /// One of [`TOOLS`].
    pub tool: String,
}

impl Query {
    /// The post, or why it is not one.
    pub fn parse(data: Value) -> Result<Self, String> {
        let query: Self =
            serde_json::from_value(data).map_err(|error| format!("invalid request: {error}"))?;
        let request_id = query.request_id.trim();
        if request_id.is_empty() || request_id.chars().count() > MAX_REQUEST_ID {
            return Err(format!(
                "requestId must be 1 to {MAX_REQUEST_ID} non-blank characters"
            ));
        }
        if !TOOLS.contains(&query.tool.as_str()) {
            return Err(format!(
                "unknown view tool {}; the implemented ones are {}",
                query.tool,
                TOOLS.join(", ")
            ));
        }
        Ok(query)
    }
}

/// Parses one post and answers it from the loaded snapshot. A refusal is answered too, never
/// dropped: the view that asked is the only one who can show it.
pub fn answer(data: &AppData, post: Value) -> Value {
    respond(&data.tasks, &data.projects, post)
}

/// [`answer`] over the two lists the snapshot is built from.
pub fn respond(tasks: &[Task], projects: &[Project], post: Value) -> Value {
    let query = match Query::parse(post) {
        Ok(query) => query,
        Err(error) => {
            return json!({
                "ok": false,
                "requestId": null,
                "taskId": null,
                "messageId": null,
                "tool": null,
                "error": error,
            });
        }
    };
    let mut reply = json!({
        "ok": true,
        "requestId": query.request_id,
        "taskId": query.task_id,
        "messageId": query.message_id,
        "tool": query.tool,
    });
    match output(tasks, projects, &query) {
        Ok(output) => {
            reply["output"] = output;
            reply
        }
        Err(error) => {
            reply["ok"] = json!(false);
            reply["error"] = json!(error);
            reply
        }
    }
}

/// What the loaded snapshot holds for one of the two tools. The shapes are the legacy
/// `outputSchema`s, field for field.
fn output(tasks: &[Task], projects: &[Project], query: &Query) -> Result<Value, String> {
    let task = tasks
        .iter()
        .find(|task| task.id == query.task_id)
        .ok_or_else(|| format!("task {} is not loaded", query.task_id))?;
    let project = projects.iter().find(|p| p.id == task.project_id);
    match query.tool.as_str() {
        // `state, project, model, costUsd, tasks` for a status dashboard. The project falls back to
        // its id when it is not loaded (the legacy `name ?? projectId`); the model is the one the
        // task runs with, which is the project's when the task names none.
        "task_snapshot" => Ok(json!({
            "state": task.state.as_str(),
            "project": project.map_or_else(|| task.project_id.to_string(), |p| p.name.clone()),
            "model": if task.model.trim().is_empty() {
                project.map_or("", |p| p.model.as_str()).to_owned()
            } else {
                task.model.clone()
            },
            "costUsd": task.cost_usd + task.specialist_cost_usd,
            "tasks": tasks
                .iter()
                .filter(|t| t.project_id == task.project_id)
                .count(),
        })),
        // `rows` for a live table: the project's tasks, newest first (the legacy
        // `ORDER BY created_at DESC, rowid DESC`), capped as the legacy caps its list.
        "project_tasks" => {
            let mut rows: Vec<_> = tasks
                .iter()
                .filter(|t| t.project_id == task.project_id)
                .collect();
            rows.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| b.id.as_str().cmp(a.id.as_str()))
            });
            rows.truncate(MAX_ROWS);
            Ok(json!({
                "rows": rows
                    .iter()
                    .map(|t| json!({
                        "request": t.effective_title(),
                        "state": t.state.as_str(),
                        // ISO 8601 in UTC: the legacy formatted this with the renderer's locale,
                        // which is the view's business, and a date the model reads is unambiguous.
                        "createdAt": timestamp(t.created_at),
                        "costUsd": t.cost_usd + t.specialist_cost_usd,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        other => Err(format!("unknown view tool {other}")),
    }
}

/// Milliseconds since the epoch as `YYYY-MM-DDTHH:MM:SSZ`; a value no calendar can hold reads as an
/// empty string rather than as an invented date.
fn timestamp(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at)
        .map_or_else(String::new, |at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

