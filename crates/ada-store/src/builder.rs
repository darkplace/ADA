//! Builder runs, the tool calls made for them and the evidence those calls returned. The SQL
//! tables keep their historical `craft_runs`, `craft_calls` and `craft_evidence` names so existing
//! databases keep their rows without a destructive migration; the Builder domain owns the data.
//!
//! A run is one build the Builder engine was asked to make; a call is one `tools/call` made on its
//! behalf. Both start as `running` and leave that state once: [`BuilderRepository::end_run`] and
//! [`BuilderRepository::end_call`] only touch a row that is still running and say whether they did,
//! so two writers racing to end the same run (the worker that saw the call return and a cancel)
//! cannot overwrite each other: the first one wins.
#[cfg(unix)]
use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, unlinkat};
#[cfg(target_os = "linux")]
use rustix::fs::{ResolveFlags, openat2};
#[cfg(all(unix, not(target_os = "linux")))]
use rustix::fs::openat;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::error::StoreError;

const RUN_COLUMNS: &str = "id, project_id, mode, status, started_at, ended_at, error, rounds";
const CALL_COLUMNS: &str = "id, run_id, tool, args, status, started_at, ended_at, result, error";
const EVIDENCE_COLUMNS: &str = "id, run_id, call_id, tool, subject, confidence, authority, \
     coverage, limitations, payload, artifact_path, created_at";

/// A serialized payload over this many bytes is written to a file instead of the row.
pub const EVIDENCE_PAYLOAD_CAP: usize = 512 * 1024;

/// Validates a single path component for a confined Windows lookup: one non-empty name that is
/// not `.`/`..`, has no separators, drive/stream colon, wildcard or control characters, does not
/// end in a dot/space (which Windows would trim) and is not a reserved DOS device name.
#[cfg(windows)]
pub(crate) fn valid_component(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.encode_utf16().count() > 255 {
        return false;
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | ':' | '\0' | '<' | '>' | '"' | '|' | '?' | '*') || c.is_control()
    }) {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    !reserved
}

/// Opens a single child directory `name` beneath an already-open `parent` without following
/// symlinks.
#[cfg(unix)]
fn open_dir_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    #[cfg(target_os = "linux")]
    {
        openat2(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // `name` is a single component, so `O_NOFOLLOW | O_DIRECTORY` on the already-open parent
        // confines the lookup the same way as `openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`.
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    }
}

/// Opens a single child directory `name` beneath an already-open `parent` on Windows.
#[cfg(windows)]
fn open_dir_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    crate::winapi::open_dir_nofollow(parent, name)
}

#[cfg(not(any(unix, windows)))]
fn open_dir_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    let _ = (parent, name);
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "confined directories are not supported on this platform",
    ))
}

/// Creates a brand-new private file `name` beneath an already-open `parent` without following
/// symlinks.
#[cfg(unix)]
fn create_file_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    #[cfg(target_os = "linux")]
    {
        openat2(
            parent,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        openat(
            parent,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::RUSR | Mode::WUSR,
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    }
}

/// Creates a brand-new private file `name` beneath an already-open `parent` on Windows.
#[cfg(windows)]
fn create_file_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    crate::winapi::create_file_nofollow(parent, name)
}

#[cfg(not(any(unix, windows)))]
fn create_file_nofollow(parent: &File, name: &str) -> std::io::Result<File> {
    let _ = (parent, name);
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "confined files are not supported on this platform",
    ))
}

/// Removes `name` beneath an already-open `parent` without following symlinks.
#[cfg(unix)]
fn unlink_file_at(parent: &File, name: &str) -> std::io::Result<()> {
    unlinkat(parent, name, AtFlags::empty()).map_err(std::io::Error::from)
}

/// Removes `name` beneath an already-open `parent` on Windows by opening it relative to the
/// parent handle with delete access, rejecting reparse points and deleting the opened handle.
#[cfg(windows)]
fn unlink_file_at(parent: &File, name: &str) -> std::io::Result<()> {
    crate::winapi::unlink_file_at(parent, name)
}

/// Removes `name` beneath an already-open `parent` without following symlinks.
#[cfg(not(any(unix, windows)))]
fn unlink_file_at(parent: &File, name: &str) -> std::io::Result<()> {
    let _ = (parent, name);
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "confined files are not supported on this platform",
    ))
}

#[cfg(unix)]
fn evidence_dir(folder: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(folder)?;
    let mut directory = File::open(folder)?;
    // Historical on-disk location kept for existing evidence folders; the Builder owns them now.
    for name in ["craft", "evidence"] {
        match mkdirat(&directory, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        directory = open_dir_nofollow(&directory, name)?;
    }
    Ok(directory)
}

#[cfg(windows)]
fn ensure_evidence_component(parent: &File, name: &str) -> std::io::Result<File> {
    match open_dir_nofollow(parent, name) {
        Ok(directory) => Ok(directory),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match crate::winapi::create_dir_nofollow(parent, name) {
                Ok(directory) => Ok(directory),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    open_dir_nofollow(parent, name)
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn evidence_dir(folder: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(folder)?;
    let mut directory = crate::winapi::open_root_dir(folder)?;
    // Historical on-disk location kept for existing evidence folders; the Builder owns them now.
    for name in ["craft", "evidence"] {
        directory = ensure_evidence_component(&directory, name)?;
    }
    Ok(directory)
}

#[cfg(not(any(unix, windows)))]
fn evidence_dir(folder: &Path) -> std::io::Result<File> {
    let _ = folder;
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "confined directories are not supported on this platform",
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    Done,
    Failed,
    Cancelled,
    /// The app closed (or crashed) while the run was in progress: its sidecar died with it.
    Interrupted,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Running,
    Done,
    Failed,
    /// The call was cut short on purpose (the build it belonged to was cancelled).
    Stopped,
}

impl CallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "stopped" => Self::Stopped,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BuilderRun {
    pub id: String,
    pub project_id: String,
    /// `clean-room` or `deep`.
    pub mode: String,
    pub status: RunStatus,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub error: Option<String>,
    /// Per-round check summaries persisted as JSON values; empty for historical runs.
    pub rounds: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderCall {
    pub id: String,
    pub run_id: String,
    pub tool: String,
    /// The arguments as the JSON text that was sent.
    pub args: String,
    pub status: CallStatus,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub result: Option<String>,
    pub error: Option<String>,
}

/// What a tool call returned that the engine can stand behind (historical `craft_evidence` table). Absent fields
/// are `None`, never a default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderEvidence {
    pub id: String,
    pub run_id: String,
    pub call_id: String,
    pub tool: String,
    pub subject: Option<String>,
    pub confidence: Option<String>,
    pub authority: Option<String>,
    pub coverage: Option<String>,
    pub limitations: Vec<String>,
    /// The serialized result; empty when it went to `artifact_path`.
    pub payload: String,
    pub artifact_path: Option<String>,
    pub created_at: i64,
}

/// A piece of evidence to record, before it has a row.
#[derive(Debug, Clone)]
pub struct NewEvidence<'a> {
    pub id: &'a str,
    pub run_id: &'a str,
    pub call_id: &'a str,
    pub tool: &'a str,
    pub subject: Option<&'a str>,
    pub confidence: Option<&'a str>,
    pub authority: Option<&'a str>,
    pub coverage: Option<&'a str>,
    pub limitations: &'a [String],
    pub payload: &'a Value,
    pub created_at: i64,
}

pub struct BuilderRepository<'a> {
    pub(crate) conn: &'a Connection,
}

fn bad_value(column: usize, what: &str, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        Type::Text,
        format!("unknown {what} `{value}`").into(),
    )
}

fn run_from_row(row: &Row<'_>) -> rusqlite::Result<BuilderRun> {
    let status: String = row.get(3)?;
    let rounds: String = row.get(7)?;
    Ok(BuilderRun {
        id: row.get(0)?,
        project_id: row.get(1)?,
        mode: row.get(2)?,
        status: RunStatus::parse(&status).ok_or_else(|| bad_value(3, "run status", &status))?,
        started_at: row.get(4)?,
        ended_at: row.get(5)?,
        error: row.get(6)?,
        // A damaged cell is read as no rounds rather than failing the whole list.
        rounds: serde_json::from_str(&rounds).unwrap_or_default(),
    })
}

fn call_from_row(row: &Row<'_>) -> rusqlite::Result<BuilderCall> {
    let status: String = row.get(4)?;
    Ok(BuilderCall {
        id: row.get(0)?,
        run_id: row.get(1)?,
        tool: row.get(2)?,
        args: row.get(3)?,
        status: CallStatus::parse(&status).ok_or_else(|| bad_value(4, "call status", &status))?,
        started_at: row.get(5)?,
        ended_at: row.get(6)?,
        result: row.get(7)?,
        error: row.get(8)?,
    })
}

fn evidence_from_row(row: &Row<'_>) -> rusqlite::Result<BuilderEvidence> {
    let limitations: String = row.get(8)?;
    Ok(BuilderEvidence {
        id: row.get(0)?,
        run_id: row.get(1)?,
        call_id: row.get(2)?,
        tool: row.get(3)?,
        subject: row.get(4)?,
        confidence: row.get(5)?,
        authority: row.get(6)?,
        coverage: row.get(7)?,
        // A damaged cell is read as no limitations rather than failing the whole list.
        limitations: serde_json::from_str(&limitations).unwrap_or_default(),
        payload: row.get(9)?,
        artifact_path: row.get(10)?,
        created_at: row.get(11)?,
    })
}

impl BuilderRepository<'_> {
    /// Records a new run as `running`.
    pub fn start_run(
        &self,
        id: &str,
        project_id: &str,
        mode: &str,
        started_at: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO craft_runs (id, project_id, mode, status, started_at) \
             VALUES (?1, ?2, ?3, 'running', ?4)",
            params![id, project_id, mode, started_at],
        )?;
        Ok(())
    }

    /// Ends a run that is still running. `false` means it had already ended (nothing was
    /// written) or does not exist.
    pub fn end_run(
        &self,
        id: &str,
        status: RunStatus,
        ended_at: i64,
        error: Option<&str>,
    ) -> Result<bool, StoreError> {
        debug_assert!(status != RunStatus::Running, "a run ends in a final state");
        let changed = self.conn.execute(
            "UPDATE craft_runs SET status = ?2, ended_at = ?3, error = ?4 \
             WHERE id = ?1 AND status = 'running'",
            params![id, status.as_str(), ended_at, error],
        )?;
        Ok(changed > 0)
    }

    /// Persists one round's summary (replacing a summary with the same `round` and keeping the
    /// list ordered by round). Returns `false` when the run does not exist.
    pub fn record_round(
        &self,
        run_id: &str,
        round: u8,
        summary: &Value,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT rounds FROM craft_runs WHERE id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(text) = existing else {
            return Ok(false);
        };
        let mut rounds: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        let wanted = i64::from(round);
        if let Some(slot) = rounds
            .iter_mut()
            .find(|item| item.get("round").and_then(Value::as_i64) == Some(wanted))
        {
            *slot = summary.clone();
        } else {
            rounds.push(summary.clone());
        }
        rounds.sort_by_key(|item| {
            item.get("round")
                .and_then(Value::as_i64)
                .unwrap_or(i64::MAX)
        });
        let body = serde_json::to_string(&rounds)?;
        let changed = tx.execute(
            "UPDATE craft_runs SET rounds = ?2 WHERE id = ?1",
            params![run_id, body],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Every run still `running` becomes `interrupted`. Called once at start-up, when no sidecar
    /// of a previous launch can still be alive. Returns how many rows changed.
    pub fn interrupt_running(&self, ended_at: i64, reason: &str) -> Result<usize, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let runs = tx.execute(
            "UPDATE craft_runs SET status = 'interrupted', ended_at = ?1, error = ?2 \
             WHERE status = 'running'",
            params![ended_at, reason],
        )?;
        tx.execute(
            "UPDATE craft_calls SET status = 'stopped', ended_at = ?1, error = ?2 \
             WHERE status = 'running'",
            params![ended_at, reason],
        )?;
        tx.commit()?;
        Ok(runs)
    }

    pub fn run(&self, id: &str) -> Result<Option<BuilderRun>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM craft_runs WHERE id = ?1"),
                [id],
                run_from_row,
            )
            .optional()?)
    }

    /// The newest runs of one project, newest first.
    pub fn runs_for_project(
        &self,
        project_id: &str,
        limit: usize,
    ) -> Result<Vec<BuilderRun>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM craft_runs WHERE project_id = ?1 \
             ORDER BY started_at DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![project_id, limit_param(limit)], run_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest runs of every project, newest first.
    pub fn recent_runs(&self, limit: usize) -> Result<Vec<BuilderRun>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM craft_runs ORDER BY started_at DESC, rowid DESC LIMIT ?1"
        ))?;
        let rows = statement.query_map([limit_param(limit)], run_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a new call as `running`.
    pub fn start_call(
        &self,
        id: &str,
        run_id: &str,
        tool: &str,
        args: &str,
        started_at: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO craft_calls (id, run_id, tool, args, status, started_at) \
             VALUES (?1, ?2, ?3, ?4, 'running', ?5)",
            params![id, run_id, tool, args, started_at],
        )?;
        Ok(())
    }

    /// Ends a call that is still running; `false` when it had already ended.
    pub fn end_call(
        &self,
        id: &str,
        status: CallStatus,
        ended_at: i64,
        result: Option<&str>,
        error: Option<&str>,
    ) -> Result<bool, StoreError> {
        debug_assert!(
            status != CallStatus::Running,
            "a call ends in a final state"
        );
        let changed = self.conn.execute(
            "UPDATE craft_calls SET status = ?2, ended_at = ?3, result = ?4, error = ?5 \
             WHERE id = ?1 AND status = 'running'",
            params![id, status.as_str(), ended_at, result, error],
        )?;
        Ok(changed > 0)
    }

    /// The calls of one run, in the order they were made.
    pub fn calls_for_run(&self, run_id: &str) -> Result<Vec<BuilderCall>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {CALL_COLUMNS} FROM craft_calls WHERE run_id = ?1 \
             ORDER BY started_at ASC, rowid ASC"
        ))?;
        let rows = statement.query_map([run_id], call_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records the evidence of a call. A payload that serializes to more than
    /// [`EVIDENCE_PAYLOAD_CAP`] bytes is written to the historical `<folder>/craft/evidence/<id>.json` path: the row
    /// keeps that path and an empty payload. The file is removed again if the row cannot be
    /// written.
    pub fn add_evidence(
        &self,
        input: &NewEvidence<'_>,
        folder: &Path,
    ) -> Result<BuilderEvidence, StoreError> {
        let serialized = serde_json::to_string(input.payload)?;
        if input.id.is_empty()
            || !input
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid evidence id",
            )
            .into());
        }
        let name = format!("{}.json", input.id);
        let mut artifact_dir = None;
        let (payload, artifact_path) = if serialized.len() > EVIDENCE_PAYLOAD_CAP {
            let directory = evidence_dir(folder)?;
            let mut handle = create_file_nofollow(&directory, name.as_str())?;
            if let Err(error) = handle.write_all(serialized.as_bytes()) {
                #[cfg(windows)]
                {
                    // Mark the handle we just created for deletion before it closes, so a failed
                    // write cannot leave a partial artifact next to the evidence folder.
                    let _ = crate::winapi::mark_delete_on_close(&handle);
                }
                #[cfg(not(windows))]
                {
                    let _ = unlink_file_at(&directory, name.as_str());
                }
                return Err(error.into());
            }
            let file = folder.join("craft/evidence").join(&name);
            artifact_dir = Some(directory);
            (String::new(), Some(file.to_string_lossy().into_owned()))
        } else {
            (serialized, None)
        };
        let limitations = serde_json::to_string(input.limitations)?;
        let inserted = self.conn.execute(
            &format!(
                "INSERT INTO craft_evidence ({EVIDENCE_COLUMNS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                input.id,
                input.run_id,
                input.call_id,
                input.tool,
                input.subject,
                input.confidence,
                input.authority,
                input.coverage,
                limitations,
                payload,
                artifact_path,
                input.created_at,
            ],
        );
        if let Err(error) = inserted {
            if let Some(directory) = &artifact_dir {
                let _ = unlink_file_at(directory, name.as_str());
            }
            return Err(error.into());
        }
        Ok(BuilderEvidence {
            id: input.id.to_owned(),
            run_id: input.run_id.to_owned(),
            call_id: input.call_id.to_owned(),
            tool: input.tool.to_owned(),
            subject: input.subject.map(str::to_owned),
            confidence: input.confidence.map(str::to_owned),
            authority: input.authority.map(str::to_owned),
            coverage: input.coverage.map(str::to_owned),
            limitations: input.limitations.to_vec(),
            payload,
            artifact_path,
            created_at: input.created_at,
        })
    }

    /// The evidence of one run, newest first.
    pub fn evidence_for_run(&self, run_id: &str) -> Result<Vec<BuilderEvidence>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {EVIDENCE_COLUMNS} FROM craft_evidence WHERE run_id = ?1 \
             ORDER BY created_at DESC, rowid DESC"
        ))?;
        let rows = statement.query_map([run_id], evidence_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn limit_param(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

