//! The TaskView header actions: delete, cancel, retry and export (`taskview-parity`).
//!
//! They are commands like the ones in [`crate::commands`] (same parse, same [`Outcome`]), kept in
//! their own file because they own different rules: delete and cancel act on one stored task and
//! never touch another; retry copies the settings of a task into a new one; export writes a file,
//! so the destination is checked before anything is written.
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use ada_domain::{
    Event, EventDraft, Message, Project, Task, TaskGoal, TaskGoalStatus, TaskId, TaskState,
};
use ada_store::{Store, StoreError};
use serde::Deserialize;

use crate::commands::{
    CommandError, Env, Outcome, TASK_CANCEL, TASK_DELETE, TASK_EXPORT, TASK_RETRY,
    append_goal_event,
};

/// The one field every task action takes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskRef {
    pub id: TaskId,
}

/// A task that can still make progress. Only these can be cancelled.
pub fn is_live(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Pending | TaskState::Running | TaskState::Waiting | TaskState::AwaitingUser
    )
}

/// Event kinds that count as one call to the model.
pub fn is_call_event(kind: &str) -> bool {
    kind == "chat.turn" || kind == "chat.tool"
}

/// Event kinds that count as one delegation to a specialist.
pub fn is_delegation_event(kind: &str) -> bool {
    kind.starts_with("specialist.")
}

/// The header counters, counted from the events of one task and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    pub calls: u64,
    pub delegations: u64,
}

impl Counters {
    pub fn from_events(events: &[Event]) -> Self {
        let mut counters = Self::default();
        for event in events {
            if is_call_event(&event.kind) {
                counters.calls += 1;
            } else if is_delegation_event(&event.kind) {
                counters.delegations += 1;
            }
        }
        counters
    }
}

fn load_task(store: &Store, id: &TaskId) -> Result<Task, CommandError> {
    store.tasks().get(id)?.ok_or_else(|| {
        CommandError::Store(StoreError::NotFound {
            entity: "task",
            id: id.to_string(),
        })
    })
}

fn outcome(action: &'static str, task: &Task) -> Outcome {
    Outcome {
        action,
        id: task.id.to_string(),
        label: task.effective_title(),
        project_id: Some(task.project_id.to_string()),
        created_folder: None,
        path: None,
    }
}

/// Removes the task with its messages, events and patches in one transaction, and the files the
/// patches kept under the data folder (legacy `deleteTaskFiles`).
pub fn delete(store: &Store, input: TaskRef) -> Result<Outcome, CommandError> {
    let task = load_task(store, &input.id)?;
    // Before the rows go: the patch list comes from the table that the delete cascades.
    crate::patch::remove_task_files(store, &task.id);
    if !store.tasks().delete(&task.id)? {
        // Gone between the read and the delete: the same answer as an unknown id.
        return Err(CommandError::Store(StoreError::NotFound {
            entity: "task",
            id: task.id.to_string(),
        }));
    }
    Ok(outcome(TASK_DELETE, &task))
}

/// Moves a live task to `cancelled` and records why in its events. The state is checked again
/// under the store's write lock, so a turn that finished meanwhile is not overwritten.
pub fn cancel(store: &Store, env: &Env<'_>, input: TaskRef) -> Result<Outcome, CommandError> {
    let mut task = load_task(store, &input.id)?;
    if !is_live(task.state) {
        return Err(CommandError::InvalidState {
            entity: "task",
            state: task.state.as_str().to_owned(),
            action: "cancelled",
        });
    }
    let expected = task.state;
    let at = env.now_ms.max(task.created_at);
    task.state = TaskState::Cancelled;
    task.updated_at = at;
    let event = EventDraft {
        task_id: task.id.clone(),
        at,
        kind: "task.cancelled".into(),
        summary: format!("Task cancelled while {}", expected.as_str()),
        payload: serde_json::json!({ "from": expected.as_str() }),
    };
    store
        .tasks()
        .update_with_message_event(&task, expected, None, &event)
        .map_err(|error| match error {
            StoreError::Conflict { .. } => CommandError::InvalidState {
                entity: "task",
                state: "changed".to_owned(),
                action: "cancelled",
            },
            other => other.into(),
        })?;
    Ok(outcome(TASK_CANCEL, &task))
}

/// A new `pending` task with the request, provider, model, target and permission mode of the
/// stored one. Anything that belongs to the run (result, error, counters, grants) starts empty,
/// and the new task is not pinned, archived or in work. A stored goal keeps its objective, budget
/// and turn limit with a fresh active run state and a new id; a task without a goal stays without
/// one. The id of the new task is the outcome id.
pub fn retry(store: &Store, env: &Env<'_>, input: TaskRef) -> Result<Outcome, CommandError> {
    let old = load_task(store, &input.id)?;
    let goal = old.goal.as_ref().map(|old| TaskGoal {
        id: format!("goal-{}", env.id),
        objective: old.objective.clone(),
        status: TaskGoalStatus::Active,
        token_budget: old.token_budget,
        baseline_tokens: 0,
        tokens_used: 0,
        turns_used: 0,
        max_turns: old.max_turns,
        fail_streak: 0,
        status_reason: String::new(),
        auto_continue: old.auto_continue,
        paused_for_permission: false,
        created_at: env.now_ms,
        updated_at: env.now_ms,
        last_audit: None,
    });
    let mut task = Task {
        id: TaskId::new(env.id.clone())?,
        project_id: old.project_id.clone(),
        title: String::new(),
        request: old.request.clone(),
        state: TaskState::Pending,
        source_root: old.source_root.clone(),
        model: old.model.clone(),
        provider: old.provider.clone(),
        orchestrator_effort: old.orchestrator_effort,
        permission_mode: old.permission_mode,
        target_kind: old.target_kind,
        target_path: old.target_path.clone(),
        goal,
        in_work: false,
        pinned: false,
        archived: false,
        permission_grants: Vec::new(),
        result: String::new(),
        error: String::new(),
        created_at: env.now_ms,
        updated_at: env.now_ms,
        tokens_in: 0,
        tokens_out: 0,
        cost_usd: 0.0,
        specialist_cost_usd: 0.0,
        owner: None,
    };
    task.title = task.effective_title();
    task.validate()?;
    store.tasks().insert(&task)?;
    if let Some(goal) = &task.goal {
        append_goal_event(store, &task.id, env.now_ms, "goal.set", goal)?;
    }
    Ok(outcome(TASK_RETRY, &task))
}

/// Writes `task-<id>.md` into `<project folder>/exports/` and answers the path. A project with no
/// usable folder exports into `<data dir>/exports/`.
pub fn export(store: &Store, env: &Env<'_>, input: TaskRef) -> Result<Outcome, CommandError> {
    let task = load_task(store, &input.id)?;
    let project = store.projects().get(&task.project_id)?;
    let messages = store.messages().list_for_task(&task.id)?;
    let events = store.events().list_for_task(&task.id)?;
    let text = markdown(&task, project.as_ref(), &messages, &events);

    let folder = project
        .as_ref()
        .map(|p| PathBuf::from(p.folder.trim()))
        .filter(|p| p.is_absolute() && p.is_dir());
    let root = match folder {
        Some(folder) => folder,
        None => {
            fs::create_dir_all(env.data_dir).map_err(|source| CommandError::Export {
                path: env.data_dir.to_path_buf(),
                source,
            })?;
            env.data_dir.to_path_buf()
        }
    };
    let path = write_inside(&root, &export_name(&task.id), &text)?;
    let mut done = outcome(TASK_EXPORT, &task);
    done.path = Some(path);
    Ok(done)
}

/// `task-<id>.md`. A task id is any token without whitespace, so it may hold `/` or `..`; every
/// character outside `[A-Za-z0-9._-]` becomes `_`, which leaves uuids as they are and keeps the
/// name a single path component.
pub fn export_name(id: &TaskId) -> String {
    let safe: String = id
        .as_str()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("task-{safe}.md")
}

/// Writes `name` into `<root>/exports/`, creating that folder when missing. The real location of
/// the folder must stay inside the real `root` (an `exports` link that points elsewhere is
/// refused), and an existing link in place of the file is refused rather than written through.
fn write_inside(root: &Path, name: &str, text: &str) -> Result<PathBuf, CommandError> {
    let fail = |path: &Path| {
        let path = path.to_path_buf();
        move |source| CommandError::Export { path, source }
    };
    let real_root = fs::canonicalize(root).map_err(fail(root))?;
    let exports = real_root.join("exports");
    if fs::symlink_metadata(&exports).is_err() {
        fs::create_dir(&exports).map_err(fail(&exports))?;
    }
    let real = fs::canonicalize(&exports).map_err(fail(&exports))?;
    if !real.starts_with(&real_root) || !real.is_dir() {
        return Err(CommandError::Rejected(format!(
            "the export folder {} is not inside {}",
            exports.display(),
            real_root.display()
        )));
    }
    let file = real.join(name);
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(CommandError::Rejected(format!(
            "{} is a link, so it is not overwritten",
            file.display()
        )));
    }
    fs::write(&file, text).map_err(fail(&file))?;
    Ok(file)
}

fn when(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| ms.to_string())
}

/// The export document: a header with the task's own fields, then the request, the result and the
/// error when there are any, the message history and the event log.
pub fn markdown(
    task: &Task,
    project: Option<&Project>,
    messages: &[Message],
    events: &[Event],
) -> String {
    let counters = Counters::from_events(events);
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", task.effective_title());
    let _ = writeln!(out, "- Task: {}", task.id);
    match project {
        Some(project) => {
            let _ = writeln!(out, "- Project: {} ({})", project.name, project.id);
        }
        None => {
            let _ = writeln!(out, "- Project: {}", task.project_id);
        }
    }
    let _ = writeln!(out, "- State: {}", task.state.as_str());
    let provider = task.provider.as_ref().map(|p| p.as_str()).unwrap_or("");
    let _ = writeln!(out, "- Provider: {provider}");
    let _ = writeln!(out, "- Model: {}", task.model);
    let _ = writeln!(out, "- Permission mode: {}", task.permission_mode.effective_str());
    let _ = writeln!(out, "- Created: {}", when(task.created_at));
    let _ = writeln!(out, "- Updated: {}", when(task.updated_at));
    let _ = writeln!(
        out,
        "- Tokens: {} in, {} out",
        task.tokens_in, task.tokens_out
    );
    let _ = writeln!(
        out,
        "- Cost: ${:.4}",
        task.cost_usd + task.specialist_cost_usd
    );
    let _ = writeln!(out, "- Model calls: {}", counters.calls);
    let _ = writeln!(out, "- Delegations: {}", counters.delegations);
    let _ = writeln!(out, "\n## Request\n\n{}", task.request);
    if !task.result.trim().is_empty() {
        let _ = writeln!(out, "\n## Result\n\n{}", task.result);
    }
    if !task.error.trim().is_empty() {
        let _ = writeln!(out, "\n## Error\n\n{}", task.error);
    }
    let _ = writeln!(out, "\n## History\n");
    if messages.is_empty() {
        let _ = writeln!(out, "No messages.");
    }
    for message in messages {
        let _ = writeln!(
            out,
            "### {} ({})\n\n{}\n",
            message.role.as_str(),
            when(message.created_at),
            message.body
        );
    }
    let _ = writeln!(out, "## Events\n");
    if events.is_empty() {
        let _ = writeln!(out, "No events.");
    }
    for event in events {
        let _ = writeln!(
            out,
            "- {} `{}` {}",
            when(event.at),
            event.kind,
            event.summary
        );
    }
    out
}
