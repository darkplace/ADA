//! Read-only view of a legacy ADA `rea-harness.db`.
//!
//! [`LegacyDatabase::open_read_only`] opens the file with
//! [`OpenFlags::SQLITE_OPEN_READ_ONLY`] and sets `PRAGMA query_only = ON`.
//! It never runs a write statement. Callers must not open that file any other way.
//!
//! This increment copies projects and tasks. Events and checkpoints stay in the
//! legacy file. Conversation messages are not task columns: they live inside
//! checkpoint blobs and need a decoder, so they belong to the next increment.

use std::path::Path;

use ada_domain::{
    Goal, OrchestratorEffort, PermissionMode, Project, ProjectId, ProviderId, SpecialistEffort,
    SpecialistRuntime, TargetKind, Task, TaskId, TaskState,
};
use rusqlite::{Connection, OpenFlags, Row};
use serde::de::DeserializeOwned;

use crate::error::StoreError;
use crate::store::Store;

/// A legacy database opened so SQLite itself will reject writes.
pub struct LegacyDatabase {
    conn: Connection,
}

impl std::fmt::Debug for LegacyDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LegacyDatabase").finish_non_exhaustive()
    }
}

/// Copy of legacy projects and tasks into an ada database.
///
/// A skipped row was already present (`INSERT OR IGNORE`). A malformed row is
/// an error, not a skip. Events, checkpoints and messages are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportReport {
    pub projects_inserted: u64,
    pub projects_skipped: u64,
    pub tasks_inserted: u64,
    pub tasks_skipped: u64,
}

/// Failure while reading or importing a legacy database.
#[derive(Debug, thiserror::Error)]
pub enum LegacyError {
    #[error("legacy database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("import into ada.db failed: {0}")]
    Store(#[from] StoreError),

    #[error("legacy database did not stay query-only")]
    NotQueryOnly,

    /// JSON for a chain, analysis, goal or grant list did not parse.
    #[error("legacy {table} row {id} has malformed {field}: {message}")]
    Malformed {
        table: &'static str,
        id: String,
        field: &'static str,
        message: String,
    },

    /// A column was present but not a value this domain can store.
    #[error("legacy {table} row {id} field {field} is invalid: {message}")]
    Invalid {
        table: &'static str,
        id: String,
        field: &'static str,
        message: String,
    },
}

impl LegacyDatabase {
    /// Opens `path` read-only. The legacy file is never written.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, LegacyError> {
        let conn = Connection::open_with_flags(path.as_ref(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        let query_only: i64 = conn.query_row("PRAGMA query_only", [], |row| row.get(0))?;
        if query_only == 0 {
            return Err(LegacyError::NotQueryOnly);
        }
        Ok(Self { conn })
    }

    /// Every project row. An empty `analysis` column is [`None`].
    pub fn projects(&self) -> Result<Vec<Project>, LegacyError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, goal, target_path, target_kind, source_root, folder, owns_folder,
                    provider, model, orchestrator_effort, specialist_effort, created_at, updated_at,
                    specialist_model, specialist_runtime, specialist_rotate, specialist_chain,
                    private_use_ack, local_model, starter_request, analysis,
                    orchestrator_chain, orchestrator_rotate
             FROM projects
             ORDER BY created_at ASC, id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next()? {
            projects.push(project_from_legacy(row)?);
        }
        Ok(projects)
    }

    /// Every task row. A task with no project is an error.
    ///
    /// Empty `provider`, `orchestrator_effort` and `target_kind` are [`None`].
    /// Empty `goal` is [`None`]. The stored title is not replaced with the request.
    pub fn tasks(&self) -> Result<Vec<Task>, LegacyError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, request, source_root, model, state, result, error, created_at, updated_at,
                    tokens_in, tokens_out, cost_usd, specialist_cost_usd, project_id, owner,
                    provider, orchestrator_effort, title, pinned, archived, permission_mode, goal,
                    in_work, permission_grants, target_kind, target_path
             FROM tasks
             ORDER BY created_at ASC, id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            tasks.push(task_from_legacy(row)?);
        }
        Ok(tasks)
    }

    /// Copies projects, then tasks, with [`crate::ProjectRepository::insert_if_absent`].
    ///
    /// Does not import events or checkpoints. Messages need checkpoint decoding
    /// and are left for the next increment.
    pub fn import_into(&self, store: &Store) -> Result<ImportReport, LegacyError> {
        let mut report = ImportReport::default();
        for project in self.projects()? {
            if store.projects().insert_if_absent(&project)? {
                report.projects_inserted += 1;
            } else {
                report.projects_skipped += 1;
            }
        }
        for task in self.tasks()? {
            if store.tasks().insert_if_absent(&task)? {
                report.tasks_inserted += 1;
            } else {
                report.tasks_skipped += 1;
            }
        }
        Ok(report)
    }
}

fn project_from_legacy(row: &Row<'_>) -> Result<Project, LegacyError> {
    let raw_id: String = row.get("id")?;
    let goal_text: String = row.get("goal")?;
    let target_kind_text: String = row.get("target_kind")?;
    let provider_text: String = row.get("provider")?;
    let effort_text: String = row.get("orchestrator_effort")?;
    let specialist_effort_text: String = row.get("specialist_effort")?;
    let runtime_text: String = row.get("specialist_runtime")?;
    let specialist_chain_text: String = row.get("specialist_chain")?;
    let orchestrator_chain_text: String = row.get("orchestrator_chain")?;
    let analysis_text: String = row.get("analysis")?;
    let target_path: String = row.get("target_path")?;
    let project = Project {
        kind: if target_path.trim().is_empty() {
            ada_domain::ProjectKind::Legacy
        } else {
            ada_domain::ProjectKind::Reverse
        },
        brief: String::new(),
        id: ProjectId::new(raw_id.clone())
            .map_err(|error| invalid("projects", &raw_id, "id", error))?,
        name: row.get("name")?,
        goal: Goal::parse(&goal_text)
            .map_err(|error| invalid("projects", &raw_id, "goal", error))?,
        target_path,
        target_kind: TargetKind::parse(&target_kind_text)
            .map_err(|error| invalid("projects", &raw_id, "target_kind", error))?,
        machine_family: None,
        source_root: row.get("source_root")?,
        folder: row.get("folder")?,
        owns_folder: legacy_flag(row.get("owns_folder")?),
        provider: ProviderId::new(provider_text)
            .map_err(|error| invalid("projects", &raw_id, "provider", error))?,
        model: row.get("model")?,
        orchestrator_effort: OrchestratorEffort::parse(&effort_text)
            .map_err(|error| invalid("projects", &raw_id, "orchestrator_effort", error))?,
        orchestrator_chain: parse_chain(
            "projects",
            &raw_id,
            "orchestrator_chain",
            &orchestrator_chain_text,
        )?,
        orchestrator_rotate: legacy_flag(row.get("orchestrator_rotate")?),
        specialist_effort: SpecialistEffort::parse(&specialist_effort_text)
            .map_err(|error| invalid("projects", &raw_id, "specialist_effort", error))?,
        specialist_model: row.get("specialist_model")?,
        specialist_runtime: SpecialistRuntime::parse(&runtime_text)
            .map_err(|error| invalid("projects", &raw_id, "specialist_runtime", error))?,
        specialist_chain: parse_chain(
            "projects",
            &raw_id,
            "specialist_chain",
            &specialist_chain_text,
        )?,
        specialist_rotate: legacy_flag(row.get("specialist_rotate")?),
        local_model: row.get("local_model")?,
        starter_request: row.get("starter_request")?,
        analysis: parse_optional("projects", &raw_id, "analysis", &analysis_text)?,
        private_use_acknowledged: legacy_flag(row.get("private_use_ack")?),
        sort_order: 0,
        icon: String::new(),
        color: String::new(),
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    };
    project
        .validate()
        .map_err(|error| invalid("projects", project.id.as_str(), "row", error))?;
    Ok(project)
}

fn task_from_legacy(row: &Row<'_>) -> Result<Task, LegacyError> {
    let raw_id: String = row.get("id")?;
    let project_raw: Option<String> = row.get("project_id")?;
    let Some(project_raw) = project_raw.filter(|value| !value.is_empty()) else {
        return Err(invalid(
            "tasks",
            &raw_id,
            "project_id",
            "a task without a project is invalid",
        ));
    };
    let state_text: String = row.get("state")?;
    let provider_text: String = row.get("provider")?;
    let effort_text: String = row.get("orchestrator_effort")?;
    let permission_text: String = row.get("permission_mode")?;
    let target_kind_text: String = row.get("target_kind")?;
    let goal_text: String = row.get("goal")?;
    let grants_text: String = row.get("permission_grants")?;
    let task = Task {
        id: TaskId::new(raw_id.clone()).map_err(|error| invalid("tasks", &raw_id, "id", error))?,
        project_id: ProjectId::new(project_raw)
            .map_err(|error| invalid("tasks", &raw_id, "project_id", error))?,
        title: row.get("title")?,
        request: row.get("request")?,
        state: TaskState::parse(&state_text)
            .map_err(|error| invalid("tasks", &raw_id, "state", error))?,
        source_root: row.get("source_root")?,
        model: row.get("model")?,
        provider: optional_provider(&raw_id, provider_text)?,
        orchestrator_effort: optional_effort(&raw_id, effort_text)?,
        permission_mode: PermissionMode::parse(&permission_text)
            .map(PermissionMode::effective)
            .map_err(|error| invalid("tasks", &raw_id, "permission_mode", error))?,
        target_kind: optional_target_kind(&raw_id, target_kind_text)?,
        target_path: row.get("target_path")?,
        goal: parse_optional("tasks", &raw_id, "goal", &goal_text)?,
        in_work: legacy_flag(row.get("in_work")?),
        pinned: legacy_flag(row.get("pinned")?),
        archived: legacy_flag(row.get("archived")?),
        permission_grants: parse_chain("tasks", &raw_id, "permission_grants", &grants_text)?,
        result: row.get("result")?,
        error: row.get("error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        tokens_in: read_u64(row, "tokens_in", &raw_id)?,
        tokens_out: read_u64(row, "tokens_out", &raw_id)?,
        cost_usd: read_cost(row, "cost_usd", &raw_id)?,
        specialist_cost_usd: read_cost(row, "specialist_cost_usd", &raw_id)?,
        owner: row.get("owner")?,
    };
    task.validate()
        .map_err(|error| invalid("tasks", task.id.as_str(), "row", error))?;
    Ok(task)
}

fn optional_provider(id: &str, value: String) -> Result<Option<ProviderId>, LegacyError> {
    if value.is_empty() {
        Ok(None)
    } else {
        ProviderId::new(value)
            .map(Some)
            .map_err(|error| invalid("tasks", id, "provider", error))
    }
}

fn optional_effort(id: &str, value: String) -> Result<Option<OrchestratorEffort>, LegacyError> {
    if value.is_empty() {
        Ok(None)
    } else {
        OrchestratorEffort::parse(&value)
            .map(Some)
            .map_err(|error| invalid("tasks", id, "orchestrator_effort", error))
    }
}

fn optional_target_kind(id: &str, value: String) -> Result<Option<TargetKind>, LegacyError> {
    if value.is_empty() {
        Ok(None)
    } else {
        TargetKind::parse(&value)
            .map(Some)
            .map_err(|error| invalid("tasks", id, "target_kind", error))
    }
}

fn read_u64(row: &Row<'_>, column: &'static str, id: &str) -> Result<u64, LegacyError> {
    let value: i64 = row.get(column)?;
    u64::try_from(value).map_err(|_| invalid("tasks", id, column, "value is negative"))
}

fn read_cost(row: &Row<'_>, column: &'static str, id: &str) -> Result<f64, LegacyError> {
    let value: f64 = row.get(column)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(invalid("tasks", id, column, "cost must be finite and >= 0"))
    }
}

fn parse_chain<T: DeserializeOwned>(
    table: &'static str,
    id: &str,
    field: &'static str,
    text: &str,
) -> Result<Vec<T>, LegacyError> {
    if text.trim().is_empty() {
        Ok(Vec::new())
    } else {
        parse_json(table, id, field, text)
    }
}

fn parse_optional<T: DeserializeOwned>(
    table: &'static str,
    id: &str,
    field: &'static str,
    text: &str,
) -> Result<Option<T>, LegacyError> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        parse_json(table, id, field, text).map(Some)
    }
}

fn parse_json<T: DeserializeOwned>(
    table: &'static str,
    id: &str,
    field: &'static str,
    text: &str,
) -> Result<T, LegacyError> {
    serde_json::from_str(text).map_err(|error| malformed(table, id, field, error))
}

fn malformed(
    table: &'static str,
    id: &str,
    field: &'static str,
    error: impl ToString,
) -> LegacyError {
    LegacyError::Malformed {
        table,
        id: id.to_owned(),
        field,
        message: error.to_string(),
    }
}

fn invalid(
    table: &'static str,
    id: &str,
    field: &'static str,
    error: impl ToString,
) -> LegacyError {
    LegacyError::Invalid {
        table,
        id: id.to_owned(),
        field,
        message: error.to_string(),
    }
}

/// Legacy booleans are true only for `1`, matching `Number(column) === 1`.
fn legacy_flag(value: i64) -> bool {
    value == 1
}


/// What one conversation import did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConversationReport {
    pub tasks_visited: u64,
    pub tasks_with_conversation: u64,
    pub messages_inserted: u64,
    pub events_inserted: u64,
}

impl LegacyDatabase {
    /// Import every task's conversation and events, once per task.
    ///
    /// Messages live in the newest LangGraph checkpoint of the task's thread: the
    /// `channel_values.messages` channel holds the serialised LangChain messages. Events are rows
    /// of `events`. A task that already has messages (or events) in the new store is left alone, so
    /// running this twice inserts nothing the second time.
    pub fn import_conversations(&self, store: &Store) -> Result<ConversationReport, LegacyError> {
        use ada_domain::{EventDraft, Message, MessageId};
        let mut report = ConversationReport::default();
        for project in store.projects().list()? {
            for task in store.tasks().list_for_project(&project.id)? {
                report.tasks_visited += 1;
                let thread = task.id.to_string();
                let has_messages = !store.messages().list_for_task(&task.id)?.is_empty();
                if !has_messages
                    && let Some((messages, base_at)) = self.thread_messages(&thread)?
                {
                    let mut ordinal: i64 = 0;
                    for value in messages {
                        let Some((role, body)) = serialised_message(&value) else {
                            continue;
                        };
                        let id = value
                            .pointer("/kwargs/id")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("legacy-{thread}-{ordinal}"));
                        let Ok(id) = MessageId::new(id) else {
                            ordinal += 1;
                            continue;
                        };
                        let message = Message {
                            id,
                            task_id: task.id.clone(),
                            role,
                            body,
                            model_text: None,
                            reasoning: None,
                            // The legacy renderer kept the form state in `localStorage`, not in
                            // this database: an imported turn carries no state.
                            context: serde_json::json!({}),
                            evidence: Vec::new(),
                            attachments: Vec::new(),
                            created_at: (base_at + ordinal).max(0),
                            ordinal,
                        };
                        store.messages().insert(&message)?;
                        report.messages_inserted += 1;
                        ordinal += 1;
                    }
                    report.tasks_with_conversation += 1;
                }
                if store.events().list_for_task(&task.id)?.is_empty() {
                    for (at, kind, summary, payload) in self.thread_events(&thread)? {
                        store.events().append(&EventDraft {
                            task_id: task.id.clone(),
                            at: at.max(0),
                            kind,
                            summary,
                            payload,
                        })?;
                        report.events_inserted += 1;
                    }
                }
            }
        }
        Ok(report)
    }

    /// The newest checkpoint's `messages` channel, with its timestamp.
    fn thread_messages(
        &self,
        thread: &str,
    ) -> Result<Option<(Vec<serde_json::Value>, i64)>, LegacyError> {
        let mut statement = self.conn.prepare(
            "SELECT checkpoint FROM checkpoints WHERE thread_id = ?1 \
             ORDER BY json_extract(checkpoint, '$.ts') DESC LIMIT 1",
        )?;
        let mut rows = statement.query([thread])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let raw: String = row.get(0)?;
        let checkpoint: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|error| invalid("checkpoints", thread, "checkpoint", error))?;
        let base_at = checkpoint.get("ts").and_then(|v| v.as_i64()).unwrap_or(0);
        let messages = checkpoint
            .pointer("/channel_values/messages")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(Some((messages, base_at)))
    }

    /// The task's legacy event rows, in insertion order.
    fn thread_events(
        &self,
        thread: &str,
    ) -> Result<Vec<(i64, String, String, serde_json::Value)>, LegacyError> {
        let mut statement = self
            .conn
            .prepare("SELECT at, kind, summary, payload FROM events WHERE task_id = ?1 ORDER BY id")?;
        let mut rows = statement.query([thread])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            let at: i64 = row.get(0)?;
            let kind: String = row.get(1)?;
            let summary: String = row.get(2)?;
            let payload: String = row.get(3)?;
            let payload = serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null);
            events.push((at, kind, summary, payload));
        }
        Ok(events)
    }
}

/// Role and body of one LangChain-serialised message, when it has text.
fn serialised_message(value: &serde_json::Value) -> Option<(ada_domain::MessageRole, String)> {
    use ada_domain::MessageRole;
    let class = value.get("id")?.as_array()?.last()?.as_str()?;
    let role = match class {
        "HumanMessage" => MessageRole::User,
        "AIMessage" => MessageRole::Assistant,
        "SystemMessage" => MessageRole::System,
        "ToolMessage" => MessageRole::Tool,
        _ => return None,
    };
    let content = value.pointer("/kwargs/content")?;
    let mut body = String::new();
    match content {
        serde_json::Value::String(text) => body.push_str(text),
        serde_json::Value::Array(blocks) => {
            for block in blocks {
                if let Some(text) = block.get("text").and_then(|v| v.as_str()) {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(text);
                }
            }
        }
        _ => return None,
    }
    if body.trim().is_empty() {
        return None;
    }
    Some((role, body))
}
