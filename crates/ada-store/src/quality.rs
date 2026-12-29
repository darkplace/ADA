//! Persisted prompt-quality metric rows (`quality_metrics`).
//!
//! The schema of the JSON `body` belongs to `ada-app::quality` (see that module's contract
//! comment). This repository only stores one row per `metric_key`, so repeated observations of
//! the same pipeline/Builder round replace the previous body instead of duplicating a round.
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::error::StoreError;

/// One stored metric row. `body` is the complete serialized metric object.
#[derive(Debug, Clone, PartialEq)]
pub struct QualityRecord {
    pub key: String,
    pub project_id: Option<String>,
    pub run_id: String,
    pub task_id: Option<String>,
    pub source: String,
    pub recorded_at: i64,
    pub body: Value,
}

fn decode(row: &rusqlite::Row<'_>) -> Result<QualityRecord, StoreError> {
    let body: String = row.get(6)?;
    Ok(QualityRecord {
        key: row.get(0)?,
        project_id: row.get(1)?,
        run_id: row.get(2)?,
        task_id: row.get(3)?,
        source: row.get(4)?,
        recorded_at: row.get(5)?,
        body: serde_json::from_str(&body)?,
    })
}

pub struct QualityRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl QualityRepository<'_> {
    /// Inserts or replaces the row for `record.key`.
    pub fn put(&self, record: &QualityRecord) -> Result<(), StoreError> {
        let body = serde_json::to_string(&record.body)?;
        self.conn.execute(
            "INSERT INTO quality_metrics
                (metric_key, project_id, run_id, task_id, source, recorded_at, body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(metric_key) DO UPDATE SET
                project_id = excluded.project_id,
                run_id = excluded.run_id,
                task_id = excluded.task_id,
                source = excluded.source,
                recorded_at = excluded.recorded_at,
                body = excluded.body",
            params![
                record.key,
                record.project_id,
                record.run_id,
                record.task_id,
                record.source,
                record.recorded_at,
                body,
            ],
        )?;
        Ok(())
    }

    /// Rows in recording order, optionally filtered by project, capped to the newest `limit`.
    /// The result is returned oldest-first inside the cap so aggregation order is chronological.
    pub fn list(
        &self,
        project_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<QualityRecord>, StoreError> {
        let limit = i64::try_from(limit.clamp(1, 20_000)).unwrap_or(20_000);
        let mut stmt = match project_id {
            Some(_) => self.conn.prepare(
                "SELECT metric_key, project_id, run_id, task_id, source, recorded_at, body
                 FROM quality_metrics
                 WHERE project_id = ?1
                 ORDER BY recorded_at DESC, id DESC
                 LIMIT ?2",
            )?,
            None => self.conn.prepare(
                "SELECT metric_key, project_id, run_id, task_id, source, recorded_at, body
                 FROM quality_metrics
                 ORDER BY recorded_at DESC, id DESC
                 LIMIT ?1",
            )?,
        };
        let mut records = Vec::new();
        match project_id {
            Some(project) => {
                let mut rows = stmt.query(params![project, limit])?;
                while let Some(row) = rows.next()? {
                    records.push(decode(row)?);
                }
            }
            None => {
                let mut rows = stmt.query(params![limit])?;
                while let Some(row) = rows.next()? {
                    records.push(decode(row)?);
                }
            }
        }
        records.reverse();
        Ok(records)
    }
}

