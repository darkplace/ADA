//! Project, task, message and event rows.
//!
//! Event payloads are bounded on write, the way the legacy `src/main/events/log.ts` (`capPayload`)
//! does it: the payload is redacted first, serialized, and kept whole while it fits
//! [`PAYLOAD_CAP`]. Otherwise it is shortened — every string over [`STRING_CAP`] cut with `…`,
//! arrays and objects walked — and, if that is still too big, replaced by one `{"excerpt": …}`
//! holding the head of the shortened JSON. The returned [`Event`] carries what was stored.
//!
//! Two deviations from the legacy, both because this build's contract is the cap itself:
//! - no `truncated` column and no flag on [`Event`]: the views do not read it, so a schema column
//!   and a migration for it would be dead weight.
//! - lengths are UTF-8 bytes rather than JavaScript UTF-16 code units, and the excerpt is shrunk
//!   until its escaped JSON fits, so a stored payload never exceeds [`PAYLOAD_CAP`] — the legacy
//!   cut once and could pass the cap once quotes and backslashes were escaped.

use ada_domain::{
    Event, EventDraft, EventId, Goal, MachineFamily, Message, MessageId, MessageRole,
    OrchestratorEffort, PermissionMode, Project, ProjectId, ProviderId, SpecialistEffort,
    SpecialistRuntime, TargetKind, Task, TaskId, TaskState, ValidationError,
};
use rusqlite::{Connection, Row, Transaction, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::StoreError;
use crate::redact::{redact_text, redact_value};

const PROJECT_COLUMNS: &str = "\
id, name, goal, target_path, target_kind, source_root, folder, owns_folder, \
provider_id, model, orchestrator_effort, orchestrator_chain, orchestrator_rotate, \
specialist_effort, specialist_model, specialist_runtime, specialist_chain, specialist_rotate, \
local_model, starter_request, analysis_json, private_use_ack, created_at, updated_at, kind, brief, machine_family, sort_order, icon, color";

const TASK_COLUMNS: &str = "\
id, project_id, title, request, state, source_root, model, provider_id, result, error, \
created_at, updated_at, tokens_in, tokens_out, cost_usd, specialist_cost_usd, owner, \
orchestrator_effort, pinned, archived, permission_mode, goal_json, in_work, permission_grants, \
target_kind, target_path";

const PROJECT_INSERT: &str = "INSERT INTO projects (\
id, name, goal, target_path, target_kind, source_root, folder, owns_folder, \
provider_id, model, orchestrator_effort, orchestrator_chain, orchestrator_rotate, \
specialist_effort, specialist_model, specialist_runtime, specialist_chain, specialist_rotate, \
local_model, starter_request, analysis_json, private_use_ack, created_at, updated_at, kind, brief, machine_family, sort_order, icon, color) VALUES (\
?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, \
?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)";

/// Same `?1..?30` numbering as [`PROJECT_INSERT`]: `?1` selects the row and `?23` (`created_at`)
/// is deliberately not bound by the statement, so an update cannot change either.
const PROJECT_UPDATE: &str = "UPDATE projects SET \
name = ?2, goal = ?3, target_path = ?4, target_kind = ?5, source_root = ?6, folder = ?7, \
owns_folder = ?8, provider_id = ?9, model = ?10, orchestrator_effort = ?11, \
orchestrator_chain = ?12, orchestrator_rotate = ?13, specialist_effort = ?14, \
specialist_model = ?15, specialist_runtime = ?16, specialist_chain = ?17, \
specialist_rotate = ?18, local_model = ?19, starter_request = ?20, analysis_json = ?21, \
private_use_ack = ?22, updated_at = ?24, kind = ?25, brief = ?26, machine_family = ?27, \
sort_order = ?28, icon = ?29, color = ?30 WHERE id = ?1";

const TASK_INSERT: &str = "INSERT INTO tasks (\
id, project_id, title, request, state, source_root, model, provider_id, result, error, \
created_at, updated_at, tokens_in, tokens_out, cost_usd, specialist_cost_usd, owner, \
orchestrator_effort, pinned, archived, permission_mode, goal_json, in_work, permission_grants, \
target_kind, target_path) VALUES (\
?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, \
?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)";

/// Same `?1..?26` numbering as [`TASK_INSERT`]; `?1` selects the row, `?11` (`created_at`) is not
/// bound by the statement.
const TASK_UPDATE: &str = "UPDATE tasks SET \
project_id = ?2, title = ?3, request = ?4, state = ?5, source_root = ?6, model = ?7, \
provider_id = ?8, result = ?9, error = ?10, updated_at = ?12, tokens_in = ?13, tokens_out = ?14, \
cost_usd = ?15, specialist_cost_usd = ?16, owner = ?17, orchestrator_effort = ?18, pinned = ?19, \
archived = ?20, permission_mode = ?21, goal_json = ?22, in_work = ?23, permission_grants = ?24, \
target_kind = ?25, target_path = ?26 WHERE id = ?1";

const MESSAGE_COLUMNS: &str = "id, task_id, role, body, evidence_json, created_at, ordinal, \
attachments_json, model_text, context_json, reasoning";

const EVENT_COLUMNS: &str = "id, task_id, at, kind, summary, payload";

/// Largest serialized event payload kept whole (legacy `PAYLOAD_CAP`).
pub(crate) const PAYLOAD_CAP: usize = 64 * 1024;

/// Longest string kept inside a payload that has to be shortened (legacy `STRING_CAP`).
const STRING_CAP: usize = 4000;

/// Room the `{"excerpt": …}` wrapper takes when even the shortened payload is too big
/// (legacy `short.slice(0, PAYLOAD_CAP - 100)`).
const EXCERPT_HEADROOM: usize = 100;

/// What a retention prune does to the tasks it selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PruneAction {
    Archive,
    Delete,
}

/// The one definition of a prunable task, used by the count and by the prune itself. `?1` is the
/// cutoff: only finished states (`done`, `failed`, `cancelled`, `stopped`, `interrupted`,
/// `refused`) last updated before it, never a pinned or in-work task. Archiving skips tasks that
/// are already archived.
fn prunable_filter(action: PruneAction) -> &'static str {
    match action {
        PruneAction::Delete => {
            "state IN ('done', 'failed', 'cancelled', 'stopped', 'interrupted', 'refused') \
             AND pinned = 0 AND in_work = 0 AND updated_at < ?1"
        }
        PruneAction::Archive => {
            "state IN ('done', 'failed', 'cancelled', 'stopped', 'interrupted', 'refused') \
             AND pinned = 0 AND in_work = 0 AND archived = 0 AND updated_at < ?1"
        }
    }
}

fn delete_task(conn: &Connection, id: &str) -> Result<bool, StoreError> {
    conn.execute("DELETE FROM messages WHERE task_id = ?1", params![id])?;
    conn.execute("DELETE FROM events WHERE task_id = ?1", params![id])?;
    Ok(conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])? > 0)
}

pub struct ProjectRepository<'a> {
    pub(crate) conn: &'a Connection,
}

pub struct TaskRepository<'a> {
    pub(crate) conn: &'a Connection,
}

pub struct MessageRepository<'a> {
    pub(crate) conn: &'a Connection,
}

pub struct EventRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl ProjectRepository<'_> {
    pub fn insert(&self, project: &Project) -> Result<(), StoreError> {
        insert_project(self.conn, project)?;
        Ok(())
    }

    /// Inserts `project` when its id is new.
    ///
    /// Returns `true` when a row was written. An id that is already present is
    /// left unchanged and returns `false`. Unlike `INSERT OR IGNORE`, any other
    /// constraint failure is still an error, so an import cannot silently turn a
    /// broken row into a skip.
    pub fn insert_if_absent(&self, project: &Project) -> Result<bool, StoreError> {
        if self.get(&project.id)?.is_some() {
            return Ok(false);
        }
        self.insert(project)?;
        Ok(true)
    }

    /// Rewrites every column of the project `project.id` except `id` and `created_at`.
    ///
    /// `created_at` is taken from the stored row, not from `project`; `updated_at` is the value
    /// the caller passes in, and must not be earlier than the stored `created_at`. The merged
    /// record is validated before anything is written, and the read and the write share one
    /// immediate transaction. Returns the record as stored, or [`StoreError::NotFound`] when the
    /// id is unknown.
    pub fn update(&self, project: &Project) -> Result<Project, StoreError> {
        let tx = immediate(self.conn)?;
        let created_at = stored_created_at(&tx, "projects", "project", project.id.as_str())?;
        let mut merged = project.clone();
        merged.created_at = created_at;
        merged.validate()?;
        write_project(&tx, PROJECT_UPDATE, &merged)?;
        tx.commit()?;
        Ok(merged)
    }

    pub fn get(&self, id: &ProjectId) -> Result<Option<Project>, StoreError> {
        let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(project_from_row(row)?)),
            None => Ok(None),
        }
    }

    pub fn list(&self) -> Result<Vec<Project>, StoreError> {
        let sql = format!(
            "SELECT {PROJECT_COLUMNS} FROM projects ORDER BY sort_order ASC, created_at ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next()? {
            projects.push(project_from_row(row)?);
        }
        Ok(projects)
    }

    /// The last persisted Spec/ADR generation failure for a project, when one was recorded.
    pub fn spec_error(&self, project_id: &str) -> Result<Option<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT error FROM project_spec_state WHERE project_id = ?1")?;
        let mut rows = stmt.query(params![project_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    /// Stores the last Spec/ADR generation failure for a project, replacing any previous one.
    pub fn set_spec_error(
        &self,
        project_id: &str,
        error: &str,
        updated_at: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO project_spec_state (project_id, error, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(project_id) DO UPDATE SET error = excluded.error, updated_at = excluded.updated_at",
            params![project_id, error, updated_at],
        )?;
        Ok(())
    }

    /// Removes the persisted Spec/ADR generation failure for a project; `true` when one existed.
    pub fn clear_spec_error(&self, project_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .execute(
                "DELETE FROM project_spec_state WHERE project_id = ?1",
                params![project_id],
            )?
            > 0)
    }

    /// Writes `sort_order = 0..n-1` for `ids` in one immediate transaction. The caller checks that
    /// `ids` is exactly the stored project set; an unknown id writes nothing and reports
    /// [`StoreError::NotFound`].
    pub fn reorder(&self, ids: &[ProjectId]) -> Result<(), StoreError> {
        let tx = immediate(self.conn)?;
        for (index, id) in ids.iter().enumerate() {
            let order = i64::try_from(index).map_err(|_| {
                StoreError::Validation(ValidationError::IntegerRange {
                    field: "project.sort_order",
                })
            })?;
            let changed = tx.execute(
                "UPDATE projects SET sort_order = ?2 WHERE id = ?1",
                params![id.as_str(), order],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound {
                    entity: "project",
                    id: id.as_str().into(),
                });
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete(&self, id: &ProjectId) -> Result<bool, StoreError> {
        let tx = immediate(self.conn)?;
        let removed = tx.execute("DELETE FROM projects WHERE id = ?1", params![id.as_str()])?;
        tx.commit()?;
        Ok(removed > 0)
    }
}

impl TaskRepository<'_> {
    pub fn insert(&self, task: &Task) -> Result<(), StoreError> {
        insert_task(self.conn, task)?;
        Ok(())
    }

    /// Inserts `task` when its id is new.
    ///
    /// Returns `true` when a row was written. An id that is already present is
    /// left unchanged and returns `false`. Unlike `INSERT OR IGNORE`, any other
    /// constraint failure is still an error, so an import cannot silently turn a
    /// broken row into a skip.
    pub fn insert_if_absent(&self, task: &Task) -> Result<bool, StoreError> {
        if self.get(&task.id)?.is_some() {
            return Ok(false);
        }
        self.insert(task)?;
        Ok(true)
    }

    /// Rewrites every column of the task `task.id` except `id` and `created_at`.
    ///
    /// Same contract as [`ProjectRepository::update`]: `created_at` comes from the stored row,
    /// `updated_at` from the caller, the merged record is validated first, and an unknown id is
    /// [`StoreError::NotFound`]. `project_id` is written like any other column, so the foreign key
    /// still decides whether the project exists.
    pub fn update(&self, task: &Task) -> Result<Task, StoreError> {
        let tx = immediate(self.conn)?;
        let created_at = stored_created_at(&tx, "tasks", "task", task.id.as_str())?;
        let mut merged = task.clone();
        merged.created_at = created_at;
        merged.validate()?;
        write_task(&tx, TASK_UPDATE, &merged)?;
        tx.commit()?;
        Ok(merged)
    }

    /// Atomically updates a task, optionally inserts its message, and appends its audit event.
    /// Checks the expected task state under the write lock, preventing overlapping chat turns.
    /// Identity mismatches, state changes and ordinal conflicts roll back the entire write.
    pub fn update_with_message_event(
        &self,
        task: &Task,
        expected_state: TaskState,
        message: Option<&Message>,
        event: &EventDraft,
    ) -> Result<(), StoreError> {
        if event.task_id != task.id || message.is_some_and(|m| m.task_id != task.id) {
            return Err(StoreError::Validation(ValidationError::InvalidIdChars {
                entity: "chat task identity mismatch",
            }));
        }
        let tx = immediate(self.conn)?;
        let current = self.get(&task.id)?.ok_or_else(|| StoreError::NotFound {
            entity: "task",
            id: task.id.as_str().into(),
        })?;
        if current.state != expected_state {
            return Err(StoreError::Conflict { entity: "task" });
        }
        let mut merged = task.clone();
        merged.created_at = stored_created_at(&tx, "tasks", "task", task.id.as_str())?;
        merged.validate()?;
        write_task(&tx, TASK_UPDATE, &merged)?;
        if let Some(message) = message {
            insert_message(&tx, message)?;
        }
        append_event(&tx, event)?;
        tx.commit()?;
        Ok(())
    }

    pub fn get(&self, id: &TaskId) -> Result<Option<Task>, StoreError> {
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(task_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Removes the task with its messages and events in one immediate transaction. Returns whether
    /// a task row existed; an unknown id is `Ok(false)`, so repeating the call is harmless. The
    /// child rows are deleted explicitly rather than left to `ON DELETE CASCADE`.
    pub fn delete(&self, id: &TaskId) -> Result<bool, StoreError> {
        let tx = immediate(self.conn)?;
        let removed = delete_task(&tx, id.as_str())?;
        tx.commit()?;
        Ok(removed)
    }

    /// How many tasks [`Self::prune`] would touch for this cutoff and action. Reads only.
    pub fn prunable_count(&self, cutoff_ms: i64, action: PruneAction) -> Result<u64, StoreError> {
        let sql = format!(
            "SELECT COUNT(*) FROM tasks WHERE {}",
            prunable_filter(action)
        );
        let count: i64 = self
            .conn
            .query_row(&sql, params![cutoff_ms], |row| row.get(0))?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Archives or deletes every prunable task (see [`PruneAction`]) in one immediate transaction.
    /// The set is selected again under the write lock, so a task that changed after a preview
    /// (pinned, resumed, already removed) is judged by its current row.
    pub fn prune(&self, cutoff_ms: i64, action: PruneAction) -> Result<u64, StoreError> {
        let tx = immediate(self.conn)?;
        let sql = format!("SELECT id FROM tasks WHERE {}", prunable_filter(action));
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(params![cutoff_ms], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut done = 0;
        for id in &ids {
            match action {
                PruneAction::Delete => {
                    if delete_task(&tx, id)? {
                        done += 1;
                    }
                }
                PruneAction::Archive => {
                    // `updated_at` is left alone: archiving is not activity on the task.
                    done +=
                        tx.execute("UPDATE tasks SET archived = 1 WHERE id = ?1", params![id])?;
                }
            }
        }
        tx.commit()?;
        Ok(done as u64)
    }

    /// Every stored task, oldest first. Read-only callers (diagnostics) use this instead of
    /// walking projects one by one.
    pub fn list(&self) -> Result<Vec<Task>, StoreError> {
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks ORDER BY created_at ASC, id ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            tasks.push(task_from_row(row)?);
        }
        Ok(tasks)
    }

    pub fn list_for_project(&self, project_id: &ProjectId) -> Result<Vec<Task>, StoreError> {
        let sql = format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE project_id = ?1 ORDER BY created_at ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![project_id.as_str()])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            tasks.push(task_from_row(row)?);
        }
        Ok(tasks)
    }
}

impl MessageRepository<'_> {
    pub fn insert(&self, message: &Message) -> Result<(), StoreError> {
        let tx = immediate(self.conn)?;
        insert_message(&tx, message)?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_for_task(&self, task_id: &TaskId) -> Result<Vec<Message>, StoreError> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE task_id = ?1 ORDER BY ordinal ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![task_id.as_str()])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            messages.push(message_from_row(row)?);
        }
        Ok(messages)
    }

    /// Replaces the state one stored message keeps (`context`) and nothing else: the body, the
    /// model's text and the evidence are left as they are. A message of another task, or one that
    /// is not stored yet, is not found and returns `false`; the context itself is validated first,
    /// so a row this build wrote always reads back.
    pub fn set_context(
        &self,
        task_id: &TaskId,
        message_id: &MessageId,
        context: &Value,
    ) -> Result<bool, StoreError> {
        ada_domain::validate_context(context)?;
        let written = self.conn.execute(
            "UPDATE messages SET context_json = ?3 WHERE id = ?1 AND task_id = ?2",
            params![
                message_id.as_str(),
                task_id.as_str(),
                serde_json::to_string(context)?,
            ],
        )?;
        Ok(written > 0)
    }
}

impl EventRepository<'_> {
    pub fn append(&self, draft: &EventDraft) -> Result<Event, StoreError> {
        let tx = immediate(self.conn)?;
        let event = append_event(&tx, draft)?;
        tx.commit()?;
        Ok(event)
    }

    pub fn list_for_task(&self, task_id: &TaskId) -> Result<Vec<Event>, StoreError> {
        let sql = format!("SELECT {EVENT_COLUMNS} FROM events WHERE task_id = ?1 ORDER BY id ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![task_id.as_str()])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(event_from_row(row)?);
        }
        Ok(events)
    }

    /// The events of every task of `project_id` whose `kind` starts with `prefix`, oldest first.
    /// The prefix is matched literally, so `%` and `_` in it are ordinary characters.
    pub fn list_for_project_kind_prefix(
        &self,
        project_id: &ProjectId,
        prefix: &str,
    ) -> Result<Vec<Event>, StoreError> {
        let sql = format!(
            "SELECT {EVENT_COLUMNS} FROM events \
             WHERE task_id IN (SELECT id FROM tasks WHERE project_id = ?1) \
             AND substr(kind, 1, length(?2)) = ?2 ORDER BY id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![project_id.as_str(), prefix])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            events.push(event_from_row(row)?);
        }
        Ok(events)
    }
}

fn insert_message(conn: &Connection, message: &Message) -> Result<(), StoreError> {
    message.validate()?;
    let evidence = serde_json::to_string(&message.evidence)?;
    let attachments = serde_json::to_string(&message.attachments)?;
    let context = serde_json::to_string(&message.context)?;
    conn.execute(
        "INSERT INTO messages (id, task_id, role, body, evidence_json, created_at, ordinal, attachments_json, model_text, context_json, reasoning)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            message.id.as_str(),
            message.task_id.as_str(),
            message.role.as_str(),
            message.body,
            evidence,
            message.created_at,
            message.ordinal,
            attachments,
            message.model_text.as_deref().unwrap_or(""),
            context,
            message.reasoning.as_deref().unwrap_or(""),
        ],
    )?;
    Ok(())
}

fn append_event(conn: &Connection, draft: &EventDraft) -> Result<Event, StoreError> {
    draft.validate()?;
    // The only write path of events: nothing recognisable as a credential reaches the row, the
    // redacted payload is bounded before it is serialized, and the returned event carries exactly
    // what was stored.
    let summary = redact_text(&draft.summary);
    let (payload, stored) = cap_payload(&redact_value(&draft.payload))?;
    conn.execute(
        "INSERT INTO events (task_id, at, kind, summary, payload) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            draft.task_id.as_str(),
            draft.at,
            draft.kind,
            summary,
            payload,
        ],
    )?;
    let id = EventId::new(conn.last_insert_rowid())?;
    let event = Event {
        id,
        task_id: draft.task_id.clone(),
        at: draft.at,
        kind: draft.kind.clone(),
        summary,
        payload: stored,
    };
    event.validate()?;
    Ok(event)
}

/// A redacted payload as it is stored: the JSON text of the row and the value the caller gets back.
///
/// Whole while it fits [`PAYLOAD_CAP`]; otherwise shortened; otherwise one `{"excerpt": …}`.
fn cap_payload(payload: &Value) -> Result<(String, Value), StoreError> {
    let json = serde_json::to_string(payload)?;
    if json.len() <= PAYLOAD_CAP {
        return Ok((json, payload.clone()));
    }
    let short = shorten(payload);
    let json = serde_json::to_string(&short)?;
    if json.len() <= PAYLOAD_CAP {
        return Ok((json, short));
    }
    excerpt(&json)
}

/// The payload with every string over [`STRING_CAP`] cut and `…` appended. Arrays and object values
/// are walked; object keys, numbers, booleans and null are kept as they are.
fn shorten(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(shorten_text(text)),
        Value::Array(items) => Value::Array(items.iter().map(shorten).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, field)| (key.clone(), shorten(field)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn shorten_text(text: &str) -> String {
    if text.len() <= STRING_CAP {
        return text.to_owned();
    }
    let mut short = text[..char_floor(text, STRING_CAP)].to_owned();
    short.push('…');
    short
}

/// The last index at or before `index` that starts a character, so a cut never splits one.
fn char_floor(text: &str, index: usize) -> usize {
    let mut end = index.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// `{"excerpt": …}` over the head of `json`, cut so the document itself fits [`PAYLOAD_CAP`] once
/// its quotes and backslashes are escaped.
fn excerpt(json: &str) -> Result<(String, Value), StoreError> {
    let mut end = char_floor(json, PAYLOAD_CAP - EXCERPT_HEADROOM);
    loop {
        let mut wrapper = serde_json::Map::new();
        wrapper.insert("excerpt".to_owned(), Value::String(json[..end].to_owned()));
        let stored = Value::Object(wrapper);
        let text = serde_json::to_string(&stored)?;
        // Every byte of the excerpt writes at least one byte of JSON, so backing off by the
        // overshoot always ends the loop.
        if text.len() <= PAYLOAD_CAP || end == 0 {
            return Ok((text, stored));
        }
        end = char_floor(json, end.saturating_sub(text.len() - PAYLOAD_CAP));
    }
}

fn insert_project(conn: &Connection, project: &Project) -> Result<(), StoreError> {
    project.validate()?;
    let tx = immediate(conn)?;
    write_project(&tx, PROJECT_INSERT, project)?;
    tx.commit()?;
    Ok(())
}

/// Runs `sql` (the insert or the update, which share one parameter list) with the project's values.
fn write_project(conn: &Connection, sql: &str, project: &Project) -> Result<(), StoreError> {
    let orchestrator_chain = serde_json::to_string(&project.orchestrator_chain)?;
    let specialist_chain = serde_json::to_string(&project.specialist_chain)?;
    let analysis = json_or_empty(&project.analysis)?;
    conn.execute(
        sql,
        params![
            project.id.as_str(),
            project.name,
            project.goal.as_str(),
            project.target_path,
            project.target_kind.as_str(),
            project.source_root,
            project.folder,
            flag(project.owns_folder),
            project.provider.as_str(),
            project.model,
            project.orchestrator_effort.as_str(),
            orchestrator_chain,
            flag(project.orchestrator_rotate),
            project.specialist_effort.as_str(),
            project.specialist_model,
            project.specialist_runtime.as_str(),
            specialist_chain,
            flag(project.specialist_rotate),
            project.local_model,
            project.starter_request,
            analysis,
            flag(project.private_use_acknowledged),
            project.created_at,
            project.updated_at,
            project.kind.as_str(),
            project.brief,
            project.machine_family.map(MachineFamily::as_str),
            project.sort_order,
            project.icon,
            project.color,
        ],
    )?;
    Ok(())
}

fn insert_task(conn: &Connection, task: &Task) -> Result<(), StoreError> {
    let tx = immediate(conn)?;
    insert_task_row(&tx, task)?;
    tx.commit()?;
    Ok(())
}

/// Inserts and validates a task within the caller's transaction.
pub(crate) fn insert_task_row(conn: &Connection, task: &Task) -> Result<(), StoreError> {
    task.validate()?;
    write_task(conn, TASK_INSERT, task)
}

/// Runs the insert or update with their shared parameter list.
fn write_task(conn: &Connection, sql: &str, task: &Task) -> Result<(), StoreError> {
    let provider = task.provider.as_ref().map(ProviderId::as_str).unwrap_or("");
    let orchestrator_effort = task
        .orchestrator_effort
        .map(OrchestratorEffort::as_str)
        .unwrap_or("");
    let target_kind = task.target_kind.map(TargetKind::as_str).unwrap_or("");
    let goal = json_or_empty(&task.goal)?;
    let grants = serde_json::to_string(&task.permission_grants)?;
    let tokens_in = sql_i64(task.tokens_in, "task.tokens_in")?;
    let tokens_out = sql_i64(task.tokens_out, "task.tokens_out")?;
    let owner = task.owner.as_deref();
    conn.execute(
        sql,
        params![
            task.id.as_str(),
            task.project_id.as_str(),
            task.title,
            task.request,
            task.state.as_str(),
            task.source_root,
            task.model,
            provider,
            task.result,
            task.error,
            task.created_at,
            task.updated_at,
            tokens_in,
            tokens_out,
            task.cost_usd,
            task.specialist_cost_usd,
            owner,
            orchestrator_effort,
            flag(task.pinned),
            flag(task.archived),
            task.permission_mode.effective_str(),
            goal,
            flag(task.in_work),
            grants,
            target_kind,
            task.target_path,
        ],
    )?;
    Ok(())
}

/// The stored `created_at` of row `id`, or [`StoreError::NotFound`].
fn stored_created_at(
    conn: &Connection,
    table: &'static str,
    entity: &'static str,
    id: &str,
) -> Result<i64, StoreError> {
    let sql = format!("SELECT created_at FROM {table} WHERE id = ?1");
    match conn.query_row(&sql, params![id], |row| row.get(0)) {
        Ok(created_at) => Ok(created_at),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NotFound {
            entity,
            id: id.to_owned(),
        }),
        Err(error) => Err(error.into()),
    }
}

fn project_from_row(row: &Row<'_>) -> Result<Project, StoreError> {
    let id: String = row.get("id")?;
    let goal: String = row.get("goal")?;
    let target_kind: String = row.get("target_kind")?;
    let provider: String = row.get("provider_id")?;
    let orchestrator_effort: String = row.get("orchestrator_effort")?;
    let orchestrator_chain: String = row.get("orchestrator_chain")?;
    let specialist_effort: String = row.get("specialist_effort")?;
    let specialist_runtime: String = row.get("specialist_runtime")?;
    let specialist_chain: String = row.get("specialist_chain")?;
    let analysis: String = row.get("analysis_json")?;
    let project = Project {
        id: ProjectId::new(id)?,
        kind: ada_domain::ProjectKind::parse(&row.get::<_, String>("kind")?)?,
        brief: row.get("brief")?,
        name: row.get("name")?,
        goal: Goal::parse(&goal)?,
        target_path: row.get("target_path")?,
        target_kind: TargetKind::parse(&target_kind)?,
        machine_family: row
            .get::<_, Option<String>>("machine_family")?
            .as_deref()
            .map(MachineFamily::parse)
            .transpose()?,
        source_root: row.get("source_root")?,
        folder: row.get("folder")?,
        owns_folder: read_flag(row, "owns_folder")?,
        provider: ProviderId::new(provider)?,
        model: row.get("model")?,
        orchestrator_effort: OrchestratorEffort::parse(&orchestrator_effort)?,
        orchestrator_chain: json_vec(&orchestrator_chain)?,
        orchestrator_rotate: read_flag(row, "orchestrator_rotate")?,
        specialist_effort: SpecialistEffort::parse(&specialist_effort)?,
        specialist_model: row.get("specialist_model")?,
        specialist_runtime: SpecialistRuntime::parse(&specialist_runtime)?,
        specialist_chain: json_vec(&specialist_chain)?,
        specialist_rotate: read_flag(row, "specialist_rotate")?,
        local_model: row.get("local_model")?,
        starter_request: row.get("starter_request")?,
        analysis: json_option(&analysis)?,
        private_use_acknowledged: read_flag(row, "private_use_ack")?,
        sort_order: row.get("sort_order")?,
        icon: row.get("icon")?,
        color: row.get("color")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    };
    project.validate()?;
    Ok(project)
}

fn task_from_row(row: &Row<'_>) -> Result<Task, StoreError> {
    let id: String = row.get("id")?;
    let project_id: String = row.get("project_id")?;
    let state: String = row.get("state")?;
    let provider: String = row.get("provider_id")?;
    let orchestrator_effort: String = row.get("orchestrator_effort")?;
    let permission_mode: String = row.get("permission_mode")?;
    let target_kind: String = row.get("target_kind")?;
    let goal: String = row.get("goal_json")?;
    let grants: String = row.get("permission_grants")?;
    let tokens_in: i64 = row.get("tokens_in")?;
    let tokens_out: i64 = row.get("tokens_out")?;
    let task = Task {
        id: TaskId::new(id)?,
        project_id: ProjectId::new(project_id)?,
        title: row.get("title")?,
        request: row.get("request")?,
        state: TaskState::parse(&state)?,
        source_root: row.get("source_root")?,
        model: row.get("model")?,
        provider: optional_provider(provider)?,
        orchestrator_effort: optional_effort(orchestrator_effort)?,
        permission_mode: PermissionMode::parse(&permission_mode)?.effective(),
        target_kind: optional_target_kind(target_kind)?,
        target_path: row.get("target_path")?,
        goal: json_option(&goal)?,
        in_work: read_flag(row, "in_work")?,
        pinned: read_flag(row, "pinned")?,
        archived: read_flag(row, "archived")?,
        permission_grants: json_vec(&grants)?,
        result: row.get("result")?,
        error: row.get("error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        tokens_in: take_u64(tokens_in, "task.tokens_in")?,
        tokens_out: take_u64(tokens_out, "task.tokens_out")?,
        cost_usd: row.get("cost_usd")?,
        specialist_cost_usd: row.get("specialist_cost_usd")?,
        owner: row.get("owner")?,
    };
    task.validate()?;
    Ok(task)
}

fn message_from_row(row: &Row<'_>) -> Result<Message, StoreError> {
    let id: String = row.get(0)?;
    let task_id: String = row.get(1)?;
    let role: String = row.get(2)?;
    let evidence_json: String = row.get(4)?;
    let attachments_json: String = row.get(7)?;
    let model_text: String = row.get(8)?;
    let context_json: String = row.get(9)?;
    // Older rows upgraded from schema 21 may carry NULL (or an empty default).
    let reasoning: Option<String> = row.get(10).ok().flatten();
    let attachments = serde_json::from_str(&attachments_json).unwrap_or_else(|error| {
        eprintln!("Invalid messages.attachments_json for message {id}: {error}");
        Vec::new()
    });
    let context = stored_context(&id, &context_json);
    let message = Message {
        id: MessageId::new(id)?,
        task_id: TaskId::new(task_id)?,
        role: MessageRole::parse(&role)?,
        body: row.get(3)?,
        model_text: Some(model_text).filter(|text| !text.trim().is_empty()),
        reasoning: reasoning.filter(|text| !text.trim().is_empty()),
        context,
        evidence: serde_json::from_str(&evidence_json)?,
        attachments,
        created_at: row.get(5)?,
        ordinal: row.get(6)?,
    };
    message.validate()?;
    Ok(message)
}

/// The stored `context_json` as the message reads it. A row that cannot be read back as state this
/// build writes (invalid JSON, not an object, over the cap) reads as no state and is logged: a
/// hand-edited row never takes the transcript down with it, the same way a broken
/// `attachments_json` does not.
fn stored_context(message_id: &str, context_json: &str) -> Value {
    match serde_json::from_str::<Value>(context_json) {
        Ok(context) if ada_domain::validate_context(&context).is_ok() => context,
        Ok(_) => {
            eprintln!(
                "Invalid messages.context_json for message {message_id}: not a bounded object"
            );
            Value::Object(serde_json::Map::new())
        }
        Err(error) => {
            eprintln!("Invalid messages.context_json for message {message_id}: {error}");
            Value::Object(serde_json::Map::new())
        }
    }
}

fn event_from_row(row: &Row<'_>) -> Result<Event, StoreError> {
    let id: i64 = row.get(0)?;
    let task_id: String = row.get(1)?;
    let payload: String = row.get(5)?;
    let event = Event {
        id: EventId::new(id)?,
        task_id: TaskId::new(task_id)?,
        at: row.get(2)?,
        kind: row.get(3)?,
        summary: row.get(4)?,
        payload: serde_json::from_str(&payload)?,
    };
    event.validate()?;
    Ok(event)
}

fn json_or_empty<T: serde::Serialize>(value: &Option<T>) -> Result<String, StoreError> {
    match value {
        Some(value) => Ok(serde_json::to_string(value)?),
        None => Ok(String::new()),
    }
}

fn json_vec<T: DeserializeOwned>(text: &str) -> Result<Vec<T>, StoreError> {
    if text.trim().is_empty() {
        Ok(Vec::new())
    } else {
        Ok(serde_json::from_str(text)?)
    }
}

fn json_option<T: DeserializeOwned>(text: &str) -> Result<Option<T>, StoreError> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(serde_json::from_str(text)?))
    }
}

fn optional_provider(value: String) -> Result<Option<ProviderId>, ValidationError> {
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ProviderId::new(value)?))
    }
}

fn optional_effort(value: String) -> Result<Option<OrchestratorEffort>, ValidationError> {
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(OrchestratorEffort::parse(&value)?))
    }
}

fn optional_target_kind(value: String) -> Result<Option<TargetKind>, ValidationError> {
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(TargetKind::parse(&value)?))
    }
}

fn sql_i64(value: u64, field: &'static str) -> Result<i64, ValidationError> {
    i64::try_from(value).map_err(|_| ValidationError::IntegerRange { field })
}

fn take_u64(value: i64, field: &'static str) -> Result<u64, ValidationError> {
    u64::try_from(value).map_err(|_| ValidationError::BelowMinimum {
        field,
        min: 0,
        got: value,
    })
}

/// `&Store` cannot hand out `&mut Connection`. A nested transaction fails at runtime.
pub(crate) fn immediate(conn: &Connection) -> Result<Transaction<'_>, rusqlite::Error> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

fn flag(value: bool) -> i64 {
    i64::from(value)
}

fn read_flag(row: &Row<'_>, name: &str) -> Result<bool, StoreError> {
    let value: i64 = row.get(name)?;
    Ok(value != 0)
}

