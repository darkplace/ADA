use ada_domain::{ProjectId, Task};
use rusqlite::{Connection, Row, params};
use serde_json::Value;

use crate::StoreError;
use crate::repo::{immediate, insert_task_row};

pub struct PipelineRepository<'a> {
    pub(crate) conn: &'a Connection,
}

pub struct PipelineRecord {
    pub id: String,
    pub project_id: ProjectId,
    pub active: bool,
    pub revision: i64,
    pub body: Value,
}

fn decode(row: &Row<'_>) -> Result<PipelineRecord, StoreError> {
    let project_id: String = row.get(1)?;
    let body: String = row.get(4)?;
    Ok(PipelineRecord {
        id: row.get(0)?,
        project_id: ProjectId::new(project_id)?,
        active: row.get(2)?,
        revision: row.get(3)?,
        body: serde_json::from_str(&body)?,
    })
}

fn read(row: &Row<'_>) -> Option<PipelineRecord> {
    match decode(row) {
        Ok(record) => Some(record),
        Err(error) => {
            let id = row
                .get::<_, String>(0)
                .unwrap_or_else(|_| format!("at row {}", row.get::<_, i64>(5).unwrap_or_default()));
            eprintln!("ADA: skipping unreadable pipeline run {id}: {error}");
            None
        }
    }
}

impl PipelineRepository<'_> {
    pub fn get(&self, id: &str) -> Result<Option<PipelineRecord>, StoreError> {
        let mut query = self.conn.prepare(
            "SELECT id, project_id, active, revision, body, rowid FROM pipeline_runs WHERE id = ?1",
        )?;
        Ok(query.query([id])?.next()?.and_then(read))
    }

    pub fn latest_for_project(
        &self,
        project_id: &ProjectId,
    ) -> Result<Option<PipelineRecord>, StoreError> {
        let mut query = self.conn.prepare(
            "SELECT id, project_id, active, revision, body, rowid FROM pipeline_runs
             WHERE project_id = ?1 ORDER BY rowid DESC LIMIT 1",
        )?;
        Ok(query.query([project_id.as_str()])?.next()?.and_then(read))
    }

    pub fn latest(&self) -> Result<Vec<PipelineRecord>, StoreError> {
        let mut query = self.conn.prepare(
            "SELECT id, project_id, active, revision, body, rowid FROM pipeline_runs
             WHERE rowid IN (SELECT max(rowid) FROM pipeline_runs GROUP BY project_id)",
        )?;
        let mut rows = query.query([])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            records.extend(read(row));
        }
        Ok(records)
    }

    /// A phase and its ordinary task become visible together. Comparing revisions keeps a late
    /// gate, a double click or a second writer from enqueuing another phase for the same attempt.
    pub fn write(
        &self,
        record: &PipelineRecord,
        new: bool,
        task: Option<&Task>,
    ) -> Result<(), StoreError> {
        let tx = immediate(self.conn)?;
        let body = serde_json::to_string(&record.body)?;
        let written = if new {
            tx.execute(
                "INSERT INTO pipeline_runs (id, project_id, active, body) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT DO NOTHING",
                params![record.id, record.project_id.as_str(), record.active, body],
            )?
        } else {
            // Only the latest run may reclaim the active slot for a correction.
            tx.execute(
                "UPDATE OR IGNORE pipeline_runs SET active = ?1, body = ?2, revision = revision + 1
                 WHERE id = ?3 AND revision = ?4
                 AND (active = 1 OR ?1 = 0 OR rowid = (
                     SELECT max(rowid) FROM pipeline_runs WHERE project_id = ?5
                 ))",
                params![
                    record.active,
                    body,
                    record.id,
                    record.revision,
                    record.project_id.as_str()
                ],
            )?
        };
        if written != 1 {
            return Err(StoreError::Conflict { entity: "pipeline" });
        }
        if let Some(task) = task {
            insert_task_row(&tx, task)?;
        }
        tx.commit()?;
        Ok(())
    }
}
