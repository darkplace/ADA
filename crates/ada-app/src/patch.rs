//! Proposed patches: build one from whole file contents, store it, apply it after the user says yes.
//!
//! Manual proposals use the current project as their base. Modify delegations compare their
//! workspace to a private snapshot taken before the specialist starts, as in the legacy
//! `src/main/sandbox/patch.ts`.
//!
//! Storage matches the legacy: the new contents and each original's SHA-256 go under
//! `<data dir>/patches/<id>/` (`files/<path>` and `changes.json`), so the patch outlives the
//! project file it was read from. Applying checks every original against that hash first and
//! changes nothing when one differs.
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

use ada_domain::{MAX_PATCH_FILES, Patch, PatchFile, PatchId, PatchState, PatchStatus, TaskId};
use ada_store::{Store, StoreError, redact::redact_text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod workspace;
pub(crate) use workspace::{WorkspaceCopy, WorkspacePatch};

/// Largest total size of the files a patch is built from (legacy `PATCH_CAP`).
pub const PATCH_CAP: usize = 200 * 1024 * 1024;

pub(crate) const PENDING_STATES: &[PatchState] = &[PatchState::Proposed];
pub(crate) const APPLICABLE_STATES: &[PatchState] = &[PatchState::Proposed, PatchState::Approved];

#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error("the patch {id} carries no stored contents")]
    Storage { id: String },
    #[error("{0}")]
    Rejected(String),
    #[error("these files are the same as the originals, so there is nothing to propose")]
    Unchanged,
    #[error("the originals changed since they were copied, so the patch was not applied: {0}")]
    Conflict(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Validation(#[from] ada_domain::ValidationError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl PatchError {
    fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected(message.into())
    }
}

/// One file of a proposal: its new contents, or `null` to delete it. A missing `content` is not
/// accepted as a deletion: the field must be there.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEdit {
    pub path: String,
    pub content: Value,
}

/// The arguments of `propose_patch`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposeArgs {
    pub files: Vec<FileEdit>,
}

/// What a stored patch remembers of each file so applying can tell whether the original moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchChange {
    path: String,
    status: PatchStatus,
    /// SHA-256 of the original when it was read; absent for a file the patch adds.
    base: Option<String>,
}

/// A patch as it is about to be written: the row, plus the contents to keep.
struct Prepared {
    file: PatchFile,
    diff: String,
    content: Option<Vec<u8>>,
    base: Option<String>,
}

/// Builds a patch from `edits`, stores its contents and writes the row in state `proposed`.
///
/// Every path is resolved inside `root` and every original is read now; the diff is the real one
/// between that text and the new contents. `step_id` names the turn that proposed it.
pub fn propose(
    store: &Store,
    root: &Path,
    task_id: &TaskId,
    step_id: &str,
    edits: Vec<FileEdit>,
) -> Result<Patch, PatchError> {
    if edits.is_empty() || edits.len() > MAX_PATCH_FILES {
        return Err(PatchError::rejected("The tool call is invalid."));
    }
    let root = root
        .canonicalize()
        .map_err(|_| PatchError::rejected("the project folder is unavailable"))?;
    let mut seen = HashSet::with_capacity(edits.len());
    let mut prepared = Vec::with_capacity(edits.len());
    let mut total = 0usize;
    for edit in edits {
        let relative = safe_relative(&edit.path)?;
        let shown = relative.to_string_lossy().replace('\\', "/");
        if !seen.insert(shown.clone()) {
            return Err(PatchError::rejected(format!(
                "{shown} is named twice in the same patch"
            )));
        }
        // A path that resolves through a link out of the project is refused before its text is read.
        target_path(&root, &shown)?;
        let before = read_optional(&root, &relative)?.map(String::into_bytes);
        let after = match &edit.content {
            Value::String(text) => Some(text.as_bytes().to_vec()),
            Value::Null => None,
            _ => {
                return Err(PatchError::rejected(format!(
                    "content of {shown} must be text or null"
                )));
            }
        };
        if let Some(change) = prepare_change(shown, before, after, &mut total)? {
            prepared.push(change);
        }
    }
    save(store, task_id, step_id, prepared)
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

fn is_build_output(path: &str, bytes: &[u8], mode: u32) -> bool {
    let extension = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase());
    if extension.as_deref().is_some_and(|extension| {
        matches!(
            extension,
            "o" | "obj" | "a" | "so" | "dylib" | "dll" | "exe" | "class" | "pyc" | "pyo" | "pdb"
        )
    }) {
        return true;
    }
    let has_extension = extension.is_some_and(|extension| {
        !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    });
    !has_extension && mode & 0o111 != 0 && is_binary(bytes)
}

/// Keep the diff syntax while showing control and bidi characters in the reviewed contents.
fn visible(diff: &str) -> String {
    use std::fmt::Write as _;

    let mut shown = String::with_capacity(diff.len());
    for character in diff.chars() {
        match character {
            '\0'..='\u{8}'
            | '\u{b}'
            | '\u{c}'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}' => {
                let _ = write!(shown, "\\u{{{:x}}}", character as u32);
            }
            _ => shown.push(character),
        }
    }
    shown
}


fn prepare_change(
    path: String,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    total: &mut usize,
) -> Result<Option<Prepared>, PatchError> {
    if before == after {
        return Ok(None);
    }
    let status = match (&before, &after) {
        (None, _) => PatchStatus::Added,
        (_, None) => PatchStatus::Deleted,
        _ => PatchStatus::Modified,
    };
    *total += before.as_ref().map_or(0, Vec::len) + after.as_ref().map_or(0, Vec::len);
    if *total > PATCH_CAP {
        // Legacy main.error.patchTooLargeFiles.
        return Err(PatchError::rejected(
            "The files pass {mb} MB, so no patch was proposed."
                .replace("{mb}", &(PATCH_CAP / 1024 / 1024).to_string()),
        ));
    }
    let old = before.as_deref().unwrap_or_default();
    let new = after.as_deref().unwrap_or_default();
    let diff = match (std::str::from_utf8(old), std::str::from_utf8(new)) {
        (Ok(old), Ok(new)) if !old.contains('\0') && !new.contains('\0') => {
            crate::diff::unified(old, new, &path, status)
        }
        _ => {
            let detail = after.as_deref().map_or_else(
                || "removed".to_owned(),
                |bytes| format!("{} bytes, sha256 {}", bytes.len(), hash(bytes)),
            );
            format!("--- a/{path}\n+++ b/{path}\nBinary file {status}: {detail}")
        }
    };
    let diff = if diff.is_empty() {
        // The line diff has no hunks for changes that affect only the file or its line endings.
        let (old, new) = match status {
            PatchStatus::Added => ("/dev/null".to_owned(), format!("b/{path}")),
            PatchStatus::Deleted => (format!("a/{path}"), "/dev/null".to_owned()),
            PatchStatus::Modified => (format!("a/{path}"), format!("b/{path}")),
        };
        format!("--- {old}\n+++ {new}")
    } else {
        diff
    };
    let (added, removed) = crate::diff::count_changes(&diff);
    Ok(Some(Prepared {
        file: PatchFile {
            path,
            status,
            added,
            removed,
        },
        diff: visible(&diff),
        base: before.as_deref().map(hash),
        content: after,
    }))
}

fn save(
    store: &Store,
    task_id: &TaskId,
    step_id: &str,
    prepared: Vec<Prepared>,
) -> Result<Patch, PatchError> {
    if prepared.is_empty() {
        return Err(PatchError::Unchanged);
    }
    // The stored diff is what the card shows, and the legacy redacted it before saving
    // (`log.savePatch`); applying replays the stored files, never this text.
    let diff = redact_text(
        &prepared
            .iter()
            .map(|p| p.diff.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let patch = Patch {
        id: PatchId::new(uuid::Uuid::new_v4().to_string())
            .map_err(|_| PatchError::rejected("the patch id could not be made"))?,
        task_id: task_id.clone(),
        step_id: step_id.to_owned(),
        state: PatchState::Proposed,
        files: prepared.iter().map(|p| p.file.clone()).collect(),
        diff,
        conflicts: Vec::new(),
        created_at: now(),
    };
    patch.validate()?;
    let dir = patch_dir(store, &patch.id)?;
    if let Err(error) = write_contents(&dir, &prepared)
        .and_then(|()| store.patches().insert(&patch).map_err(PatchError::from))
    {
        let _ = fs::remove_dir_all(&dir);
        return Err(error);
    }
    Ok(patch)
}

/// Parses and runs one `propose_patch` call.
pub fn propose_tool(
    store: &Store,
    root: &Path,
    task_id: &TaskId,
    step_id: &str,
    arguments: &str,
) -> Result<Patch, PatchError> {
    let args: ProposeArgs = serde_json::from_str(arguments)
        .map_err(|_| PatchError::rejected("invalid propose_patch arguments: expected {files}"))?;
    propose(store, root, task_id, step_id, args.files)
}

/// Applies `patch` to `root`: checks every original against its stored hash, writes the files and
/// moves the row to `applied`. A mismatch changes nothing and leaves the row in `conflict` with the
/// files that moved.
pub fn apply(store: &Store, root: &Path, patch: &Patch) -> Result<Patch, PatchError> {
    static APPLY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = APPLY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let patch = store
        .patches()
        .get(&patch.id)?
        .ok_or_else(|| PatchError::Storage {
            id: patch.id.to_string(),
        })?;
    if !APPLICABLE_STATES.contains(&patch.state) {
        return Err(PatchError::rejected(format!(
            "the patch {} is {}, so it cannot be applied",
            patch.id, patch.state
        )));
    }
    let root = root
        .canonicalize()
        .map_err(|_| PatchError::rejected("the project folder is unavailable"))?;
    let dir = patch_dir(store, &patch.id)?;
    let changes: Vec<PatchChange> =
        serde_json::from_slice(&fs::read(dir.join("changes.json")).map_err(|_| {
            PatchError::Storage {
                id: patch.id.to_string(),
            }
        })?)?;
    let mut conflicts = Vec::new();
    for change in &changes {
        let target = match target_path(&root, &change.path) {
            Ok(target) => target,
            Err(PatchError::Rejected(_)) => {
                conflicts.push(change.path.clone());
                continue;
            }
            Err(error) => return Err(error),
        };
        match fs::symlink_metadata(&target) {
            Ok(metadata) if !metadata.is_file() => {
                conflicts.push(change.path.clone());
                continue;
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let current = match fs::read(&target) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let matches = match (&change.status, current) {
            // An added file that now exists is a conflict, as in the legacy.
            (PatchStatus::Added, None) => true,
            (PatchStatus::Added, Some(_)) => false,
            (_, None) => false,
            (_, Some(bytes)) => change.base.as_deref() == Some(hash(&bytes).as_str()),
        };
        if !matches {
            conflicts.push(change.path.clone());
        }
    }
    if !conflicts.is_empty() {
        store.patches().transition(
            &patch.id,
            APPLICABLE_STATES,
            PatchState::Conflict,
            &conflicts,
        )?;
        // The card joins this row to the delegation that proposed the patch by its id, and the log
        // names the files that moved; nothing of the patch was written.
        let message = format!(
            "The originals changed since they were copied, so the patch was not applied: {}",
            conflicts.join(", ")
        );
        record(
            store,
            &patch.task_id,
            "patch.conflict",
            &message,
            json!({"patchId": patch.id, "error": message, "conflicts": conflicts}),
        );
        return Err(PatchError::Conflict(conflicts.join(", ")));
    }
    let files = dir.join("files");
    let contents = changes
        .iter()
        .map(|change| {
            if change.status == PatchStatus::Deleted {
                return Ok(None);
            }
            fs::read(files.join(&change.path))
                .map(Some)
                .map_err(|_| PatchError::Storage {
                    id: patch.id.to_string(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if patch.state != PatchState::Approved
        && !store
            .patches()
            .transition(&patch.id, PENDING_STATES, PatchState::Approved, &[])?
        && !store
            .patches()
            .get(&patch.id)?
            .is_some_and(|p| p.state == PatchState::Approved)
    {
        return Err(PatchError::rejected(format!(
            "the patch {} is no longer pending",
            patch.id
        )));
    }
    for (change, content) in changes.iter().zip(contents) {
        let target = target_path(&root, &change.path)?;
        match content {
            None => match fs::remove_file(&target) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            },
            Some(content) => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut file = fs::OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&target)?;
                file.write_all(&content)?;
            }
        }
    }
    store
        .patches()
        .transition(&patch.id, &[PatchState::Approved], PatchState::Applied, &[])?;
    // What an approval wrote into the project, as the legacy logged it (`delegation.ts:1015`): the
    // delegation card lists these files as applied.
    record(
        store,
        &patch.task_id,
        "patch.applied",
        &format!("Patch applied to {} file(s)", changes.len()),
        json!({
            "patchId": patch.id,
            "files": changes.iter().map(|change| json!({"path": change.path, "op": "apply"})).collect::<Vec<_>>(),
            "output": root.display().to_string(),
        }),
    );
    store
        .patches()
        .get(&patch.id)?
        .ok_or_else(|| PatchError::Storage {
            id: patch.id.to_string(),
        })
}

/// One audit row of a patch. Best effort: a patch that was already written is not undone, nor is a
/// conflict lost, because the event table refused the row.
fn record(store: &Store, task: &TaskId, kind: &str, summary: &str, payload: Value) {
    let draft = ada_domain::EventDraft {
        task_id: task.clone(),
        at: now(),
        kind: kind.to_owned(),
        summary: summary.to_owned(),
        payload,
    };
    if let Err(error) = store.events().append(&draft) {
        eprintln!("ADA: could not record the {kind} event: {error}");
    }
}

/// Removes the stored files of every patch of `task`, best effort. The rows go with the task row.
pub fn remove_task_files(store: &Store, task: &TaskId) {
    let Ok(patches) = store.patches().list_for_task(task) else {
        return;
    };
    for patch in &patches {
        if let Ok(dir) = patch_dir(store, &patch.id)
            && let Err(error) = fs::remove_dir_all(&dir)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "ADA: could not remove the patch files {}: {error}",
                dir.display()
            );
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn hash(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    format!("{:x}", digest.finalize())
}

fn patch_dir(store: &Store, id: &PatchId) -> Result<PathBuf, PatchError> {
    let data = store
        .data_dir()
        .ok_or_else(|| PatchError::rejected("the data folder is unavailable"))?;
    Ok(data.join("patches").join(id.as_str()))
}

/// Keeps the new contents and `changes.json` under `dir`, as the legacy did.
fn write_contents(dir: &Path, prepared: &[Prepared]) -> Result<(), PatchError> {
    let files = dir.join("files");
    crate::platform::fs::create_dir_all_private(&files)?;
    let mut changes = Vec::with_capacity(prepared.len());
    for entry in prepared {
        if let Some(content) = &entry.content {
            let target = files.join(&entry.file.path);
            if let Some(parent) = target.parent() {
                crate::platform::fs::create_dir_all_private(parent)?;
            }
            fs::write(&target, content)?;
        }
        changes.push(PatchChange {
            path: entry.file.path.clone(),
            status: entry.file.status,
            base: entry.base.clone(),
        });
    }
    fs::write(
        dir.join("changes.json"),
        serde_json::to_vec_pretty(&changes)?,
    )?;
    Ok(())
}

/// A relative path that stays inside the project; `..`, a root and a prefix are refused, and so is
/// anything under the app's own `.ada`: that folder holds the board and the delegation copies, not
/// project sources.
fn safe_relative(value: &str) -> Result<PathBuf, PatchError> {
    let path = Path::new(value);
    if value.trim().is_empty() || path.is_absolute() {
        return Err(PatchError::rejected(format!(
            "{value} must be a relative path inside the project"
        )));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => (),
            _ => {
                return Err(PatchError::rejected(format!(
                    "{value} must be a relative path inside the project"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() || clean.iter().any(|part| part == ".ada") {
        return Err(PatchError::rejected(format!(
            "{value} must be a relative path inside the project"
        )));
    }
    Ok(clean)
}


/// The project file a patch names, refusing symbolic links in the target or its ancestors.
fn target_path(root: &Path, relative: &str) -> Result<PathBuf, PatchError> {
    let relative = safe_relative(relative)?;
    let target = root.join(&relative);
    let mut probe = root.to_owned();
    for part in relative.components() {
        probe.push(part.as_os_str());
        match fs::symlink_metadata(&probe) {
            Ok(meta) => {
                if meta.is_symlink() || (probe != target && !meta.is_dir()) {
                    return Err(PatchError::rejected(format!(
                        "{} is a symbolic link or blocks a patch path",
                        probe.display()
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(target)
}

/// The text of a project file, or `None` when it does not exist. A directory, a link and a binary
/// are refused, so a patch never claims a change it could not have read.
fn read_optional(root: &Path, relative: &Path) -> Result<Option<String>, PatchError> {
    let target = root.join(relative);
    let meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(PatchError::rejected(format!(
            "{} is not a regular file",
            relative.display()
        )));
    }
    let bytes = fs::read(&target)?;
    if bytes.contains(&0) {
        return Err(PatchError::rejected(format!(
            "{} is a binary file",
            relative.display()
        )));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| PatchError::rejected(format!("{} is not UTF-8 text", relative.display())))
}

/// The tool's answer: the patch id to hand to `apply_patch`, and its file list.
pub fn tool_result(patch: &Patch) -> Value {
    json!({
        "ok": true,
        "patchId": patch.id,
        "files": patch.files,
        "note": "Call apply_patch with this patchId; the user approves or rejects it first.",
    })
}
