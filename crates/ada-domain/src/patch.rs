//! A proposed change to the user's files, reviewed before it is applied.
//!
//! The shape is the legacy `PatchView` (`src/shared/types.ts:514-532`): the views draw the diff,
//! the file list and the conflicts, and the patch changes state as the user decides. The new
//! contents are not part of this record: they live next to it in the data folder, exactly as the
//! legacy kept them under `patches/<id>/` (`src/main/sandbox/patch.ts:189-208`), because applying a
//! patch replays whole files and never the diff text.
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::id::{PatchId, TaskId, validate_token};
use crate::str_enum::str_enum;
use crate::text::{require_nonblank, require_text};

str_enum!(
    /// Where a proposed patch stands (legacy `PatchState`).
    PatchState, "patch_state", {
    Proposed => "proposed",
    Approved => "approved",
    Rejected => "rejected",
    Applied => "applied",
    Conflict => "conflict",
});

str_enum!(
    /// What one file of the patch does (legacy `PatchFile["status"]`).
    PatchStatus, "patch_status", {
    Added => "added",
    Modified => "modified",
    Deleted => "deleted",
});

/// Longest path a patch may name, in characters. The legacy capped a scratch path at 1024 and the
/// library keeps a token at 128; a source path may be deeper than either.
pub const MAX_PATCH_PATH: usize = 1024;

/// Most files one patch may carry (legacy `propose_patch` schema: `max(100)`).
pub const MAX_PATCH_FILES: usize = 100;

/// One file of a patch, as the card lists it: where, what happened, and how many lines moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PatchFile {
    pub path: String,
    pub status: PatchStatus,
    pub added: u32,
    pub removed: u32,
}

/// A proposed patch and its state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Patch {
    pub id: PatchId,
    pub task_id: TaskId,
    /// The turn's step that proposed it.
    pub step_id: String,
    pub state: PatchState,
    pub files: Vec<PatchFile>,
    /// The unified diff the card shows. It is presentation only: applying replays the stored files.
    pub diff: String,
    /// The files whose originals no longer match, when applying found them changed.
    pub conflicts: Vec<String>,
    pub created_at: i64,
}

impl Patch {
    pub fn validate(&self) -> Result<(), ValidationError> {
        validate_token(self.id.as_str(), "patch")?;
        validate_token(self.task_id.as_str(), "patch.task_id")?;
        validate_token(&self.step_id, "patch.step_id")?;
        if self.files.is_empty() || self.files.len() > MAX_PATCH_FILES {
            return Err(ValidationError::EmptyField {
                field: "patch.files",
            });
        }
        let mut seen = std::collections::HashSet::with_capacity(self.files.len());
        for file in &self.files {
            check_path(&file.path)?;
            if !seen.insert(file.path.as_str()) {
                return Err(ValidationError::EmptyField {
                    field: "patch.files",
                });
            }
        }
        if !self.files.is_empty() {
            require_nonblank(&self.diff, "patch.diff")?;
        }
        if self.state == PatchState::Conflict && self.conflicts.is_empty() {
            return Err(ValidationError::EmptyField {
                field: "patch.conflicts",
            });
        }
        for conflict in &self.conflicts {
            check_path(conflict)?;
        }
        if self.created_at < 0 {
            return Err(ValidationError::BelowMinimum {
                field: "patch.created_at",
                min: 0,
                got: self.created_at,
            });
        }
        Ok(())
    }

    /// The patch is waiting for the user's decision.
    pub fn is_proposed(&self) -> bool {
        self.state == PatchState::Proposed
    }
}

/// A path stays inside the project: relative, non-empty, with no `..`, root or prefix component.
///
/// The same rule the store keeps in `PathRejected` terms lives here so a row that escaped it is
/// never written, whatever calls `validate`.
pub fn check_path(value: &str) -> Result<(), ValidationError> {
    if value.trim().is_empty() {
        return Err(ValidationError::EmptyField { field: "patch.path" });
    }
    require_text(value, "patch.path", MAX_PATCH_PATH)?;
    if value.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(ValidationError::UnsafePath {
            field: "patch.path",
            value: value.to_owned(),
        });
    }
    let path = Path::new(value);
    if path.is_absolute()
        || !path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        || path.components().count() == 0
    {
        return Err(ValidationError::UnsafePath {
            field: "patch.path",
            value: value.to_owned(),
        });
    }
    Ok(())
}

