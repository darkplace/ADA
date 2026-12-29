//! The project ledger of open questions (`unknowns`).
//!
//! Rows are written through [`UnknownRepository::insert`] and [`UnknownRepository::record`] only
//! after [`ada_domain::Unknown::validate`] passes.
use std::collections::HashSet;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use ada_domain::{ProjectId, Unknown, UnknownId, UnknownSeverity};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use crate::error::StoreError;
use crate::redact::redact_text;

const UNKNOWN_COLUMNS: &str = "\
id, project_id, question, severity, probes, settle, raised_by, closed_by, resolution, \
created_at, updated_at";

/// One close instruction from a validated analysis contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseUnknown {
    pub id: String,
    pub resolution: String,
    pub source: Option<String>,
}

/// One new unknown raised by a validated analysis contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUnknown {
    pub question: String,
    pub severity: UnknownSeverity,
    pub probes: Vec<String>,
    pub settle: String,
}

/// A close instruction that could not be applied to the project's ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredClose {
    pub id: String,
    pub why: String,
}

/// What a contract did to the ledger: the ids it opened and closed, and the closes it ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerChange {
    pub opened: Vec<String>,
    pub closed: Vec<String>,
    pub ignored: Vec<IgnoredClose>,
}

impl LedgerChange {
    pub fn is_empty(&self) -> bool {
        self.opened.is_empty() && self.closed.is_empty() && self.ignored.is_empty()
    }
}

fn normalize_question(question: &str) -> String {
    question
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn generate_unknown_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    let bits = hasher.finish();
    format!("unk-{bits:012x}")
        .chars()
        .take(16)
        .collect()
}

pub struct UnknownRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl UnknownRepository<'_> {
    /// The unknowns of one project: open ones first, and inside each group the oldest first.
    pub fn list(&self, project: &ProjectId) -> Result<Vec<Unknown>, StoreError> {
        let sql = format!(
            "SELECT {UNKNOWN_COLUMNS} FROM unknowns WHERE project_id = ?1 \
             ORDER BY closed_by IS NOT NULL, created_at, rowid"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![project.as_str()])?;
        let mut unknowns = Vec::new();
        while let Some(row) = rows.next()? {
            unknowns.push(unknown_from_row(row)?);
        }
        Ok(unknowns)
    }

    /// The project's open unknowns, oldest first, for the next delegation.
    pub fn open(&self, project: &ProjectId) -> Result<Vec<Unknown>, StoreError> {
        let sql = format!(
            "SELECT {UNKNOWN_COLUMNS} FROM unknowns WHERE project_id = ?1 AND closed_by IS NULL \
             ORDER BY created_at, rowid"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![project.as_str()])?;
        let mut unknowns = Vec::new();
        while let Some(row) = rows.next()? {
            unknowns.push(unknown_from_row(row)?);
        }
        Ok(unknowns)
    }

    /// Applies a validated contract from delegation `step_id`: closes settled unknowns first, then
    /// inserts deduplicated, redacted new unknowns (`legacy-local/beta:src/main/unknowns.ts:55-82`).
    pub fn record(
        &self,
        project: &ProjectId,
        step_id: &str,
        closes: &[CloseUnknown],
        opens: &[NewUnknown],
        at: i64,
    ) -> Result<LedgerChange, StoreError> {
        self.record_with_ids(project, step_id, closes, opens, at, generate_unknown_id)
    }

    /// Same as [`Self::record`], using a caller-provided id generator for new unknowns.
    pub fn record_with_ids(
        &self,
        project: &ProjectId,
        step_id: &str,
        closes: &[CloseUnknown],
        opens: &[NewUnknown],
        at: i64,
        mut next_id: impl FnMut() -> String,
    ) -> Result<LedgerChange, StoreError> {
        let mut change = LedgerChange::default();
        for close in closes {
            let row: Option<(Option<String>, i64)> = self
                .conn
                .query_row(
                    "SELECT closed_by, created_at FROM unknowns WHERE id = ?1 AND project_id = ?2",
                    params![close.id.as_str(), project.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match row {
                None => change.ignored.push(IgnoredClose {
                    id: close.id.clone(),
                    why: "no such unknown in this project".into(),
                }),
                Some((Some(_), _)) => change.ignored.push(IgnoredClose {
                    id: close.id.clone(),
                    why: "already closed".into(),
                }),
                Some((None, created_at)) => {
                    let raw = match close
                        .source
                        .as_deref()
                        .map(str::trim)
                        .filter(|src| !src.is_empty())
                    {
                        Some(source) => format!("{} ({source})", close.resolution.trim()),
                        None => close.resolution.trim().to_owned(),
                    };
                    let resolution = redact_text(&raw);
                    if resolution.trim().is_empty() {
                        change.ignored.push(IgnoredClose {
                            id: close.id.clone(),
                            why: "empty resolution".into(),
                        });
                        continue;
                    }
                    let updated_at = at.max(created_at);
                    self.conn.execute(
                        "UPDATE unknowns SET closed_by = ?1, resolution = ?2, updated_at = ?3 \
                         WHERE id = ?4 AND project_id = ?5",
                        params![
                            step_id,
                            resolution,
                            updated_at,
                            close.id.as_str(),
                            project.as_str(),
                        ],
                    )?;
                    change.closed.push(close.id.clone());
                }
            }
        }
        // The same question already open is not added again, so a repeated contract cannot grow
        // the ledger.
        let mut open_questions: HashSet<String> = self
            .open(project)?
            .into_iter()
            .map(|unknown| normalize_question(&unknown.question))
            .collect();
        for entry in opens {
            let question = redact_text(entry.question.trim());
            if question.trim().is_empty() {
                continue;
            }
            let normalized = normalize_question(&question);
            if !open_questions.insert(normalized) {
                continue;
            }
            let id = next_id();
            let probes: Vec<String> = entry
                .probes
                .iter()
                .map(|probe| redact_text(probe.trim()))
                .filter(|probe| !probe.trim().is_empty())
                .collect();
            let settle = redact_text(entry.settle.trim());
            let unknown = Unknown {
                id: UnknownId::new(id.clone())?,
                project_id: project.clone(),
                question,
                severity: entry.severity,
                probes,
                settle,
                raised_by: step_id.to_owned(),
                closed_by: None,
                resolution: String::new(),
                created_at: at,
                updated_at: at,
            };
            self.insert(&unknown)?;
            change.opened.push(id);
        }
        Ok(change)
    }

    /// Validates `unknown` and writes it. An id that already exists, or a project that does not,
    /// is an error and nothing is written.
    pub fn insert(&self, unknown: &Unknown) -> Result<(), StoreError> {
        unknown.validate()?;
        let probes = serde_json::to_string(&unknown.probes)?;
        self.conn.execute(
            &format!(
                "INSERT INTO unknowns ({UNKNOWN_COLUMNS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            params![
                unknown.id.as_str(),
                unknown.project_id.as_str(),
                unknown.question,
                unknown.severity.as_str(),
                probes,
                unknown.settle,
                unknown.raised_by,
                unknown.closed_by,
                unknown.resolution,
                unknown.created_at,
                unknown.updated_at,
            ],
        )?;
        Ok(())
    }
}

fn unknown_from_row(row: &Row<'_>) -> Result<Unknown, StoreError> {
    let id: String = row.get("id")?;
    let project_id: String = row.get("project_id")?;
    let severity: String = row.get("severity")?;
    let probes: String = row.get("probes")?;
    let unknown = Unknown {
        id: UnknownId::new(id)?,
        project_id: ProjectId::new(project_id)?,
        question: row.get("question")?,
        severity: UnknownSeverity::parse(&severity)?,
        probes: serde_json::from_str(&probes)?,
        settle: row.get("settle")?,
        raised_by: row.get("raised_by")?,
        closed_by: row.get("closed_by")?,
        resolution: row.get("resolution")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    };
    unknown.validate()?;
    Ok(unknown)
}

