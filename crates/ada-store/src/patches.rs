//! Proposed patches: the row, its state machine and the files it carries.
//!
//! The row is the legacy `patches` table (`src/main/db.ts:64-74`); the new contents live next to
//! the data folder as in `src/main/sandbox/patch.ts:189-208`, written by [`crate::Store`]'s caller
//! (ada-app) and never read here. A patch row is validated before it is written, so a path that
//! escaped the project never reaches the table.
use ada_domain::{Patch, PatchFile, PatchId, PatchState, TaskId};
use rusqlite::{Connection, Row, params};

use crate::error::StoreError;

const PATCH_COLUMNS: &str = "id, task_id, step_id, state, files, diff, conflicts, created_at";

pub struct PatchRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl PatchRepository<'_> {
    /// Validates `patch` and writes it. An id that already exists, or a task that does not, is an
    /// error and nothing is written.
    pub fn insert(&self, patch: &Patch) -> Result<(), StoreError> {
        patch.validate()?;
        let files = serde_json::to_string(&patch.files)?;
        let conflicts = serde_json::to_string(&patch.conflicts)?;
        self.conn.execute(
            &format!(
                "INSERT INTO patches ({PATCH_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
            ),
            params![
                patch.id.as_str(),
                patch.task_id.as_str(),
                patch.step_id,
                patch.state.as_str(),
                files,
                patch.diff,
                conflicts,
                patch.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn get(&self, id: &PatchId) -> Result<Option<Patch>, StoreError> {
        let sql = format!("SELECT {PATCH_COLUMNS} FROM patches WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![id.as_str()])?;
        match rows.next()? {
            Some(row) => Ok(Some(patch_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// A task's patches, oldest first, like the legacy `ORDER BY created_at, rowid`.
    pub fn list_for_task(&self, task: &TaskId) -> Result<Vec<Patch>, StoreError> {
        let sql = format!(
            "SELECT {PATCH_COLUMNS} FROM patches WHERE task_id = ?1 ORDER BY created_at, rowid"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![task.as_str()])?;
        let mut patches = Vec::new();
        while let Some(row) = rows.next()? {
            patches.push(patch_from_row(row)?);
        }
        Ok(patches)
    }

    /// Moves `id` from any of `from` to `to`, replacing the conflicts. Returns whether a row moved:
    /// a patch already in another state is left alone, which is how a decision racing an apply does
    /// not overwrite the apply's result.
    pub fn transition(
        &self,
        id: &PatchId,
        from: &[PatchState],
        to: PatchState,
        conflicts: &[String],
    ) -> Result<bool, StoreError> {
        let conflicts = serde_json::to_string(conflicts)?;
        for state in from {
            let changed = self.conn.execute(
                "UPDATE patches SET state = ?2, conflicts = ?3 WHERE id = ?1 AND state = ?4",
                params![id.as_str(), to.as_str(), conflicts, state.as_str()],
            )?;
            if changed > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn patch_from_row(row: &Row<'_>) -> Result<Patch, StoreError> {
    let id: String = row.get("id")?;
    let task_id: String = row.get("task_id")?;
    let state: String = row.get("state")?;
    let files: String = row.get("files")?;
    let conflicts: String = row.get("conflicts")?;
    let patch = Patch {
        id: PatchId::new(id)?,
        task_id: TaskId::new(task_id)?,
        step_id: row.get("step_id")?,
        state: PatchState::parse(&state)?,
        files: serde_json::from_str::<Vec<PatchFile>>(&files)?,
        diff: row.get("diff")?,
        conflicts: serde_json::from_str(&conflicts)?,
        created_at: row.get("created_at")?,
    };
    patch.validate()?;
    Ok(patch)
}
