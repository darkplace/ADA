//! The project board shared by the agents: `.ada/board.json` inside the project folder,
//! with atomic claims between processes.
//!
//! The file is a single JSON document:
//!
//! ```json
//! {
//!   "version": 1,
//!   "tasks": [
//!     {
//!       "id": "t-1a2b3c4d",
//!       "title": "Review the settings port",
//!       "status": "todo" | "doing" | "review" | "done",
//!       "priority": 0,
//!       "dependencies": ["t-00000000"],
//!       "blocked": false,
//!       "owner": null,
//!       "comments": [{ "author": "orchestrator", "body": "...", "at": 1700000000000 }],
//!       "createdAt": 1700000000000,
//!       "updatedAt": 1700000000000
//!     }
//!   ]
//! }
//! ```
//!
//! Every write goes through the `<project>/.ada/board.lock` lock (`flock` exclusive) and a
//! temporary file that is synced, renamed and synced in the directory: two
//! processes cannot claim the same task and an interruption leaves no truncated board or lost
//! rename. Directories are private (`0700`), files are born `0600` and replacement keeps
//! the mode. `board_next_task` only looks at `todo` tasks, with no owner, not blocked and with all
//! dependencies in `done`; a `doing` task always has an owner.
//!
//! The `.ada` directory is resolved and checked against the project folder: an `.ada`
//! changed by a link that escapes the project is rejected, as in [`crate::recipe`].
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The per-project folder that stores ADA data.
pub const DIR: &str = ".ada";
/// The board file inside [`DIR`].
pub const FILE: &str = "board.json";
pub(crate) const NEEDS_BOARD: &str = "ada.needs.board";
/// The lock that serializes writes.
const LOCK: &str = "board.lock";
/// The schema version this module writes.
pub const VERSION: u32 = 1;

const MAX_TITLE: usize = 200;
const MAX_OWNER: usize = 200;
pub(crate) const MAX_AUTHOR: usize = 100;
const MAX_COMMENT: usize = 4_000;
const MAX_ID: usize = 64;
const MAX_DEPENDENCIES: usize = 100;

fn default_version() -> u32 {
    VERSION
}

/// The state of a task. Only a `todo` task can be claimed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Todo,
    Doing,
    Review,
    Done,
}

impl Status {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "todo" => Some(Self::Todo),
            "doing" => Some(Self::Doing),
            "review" => Some(Self::Review),
            "done" => Some(Self::Done),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Review => "review",
            Self::Done => "done",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A task comment. `at` is epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub author: String,
    pub body: String,
    #[serde(default)]
    pub at: i64,
}

/// A board task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: Status,
    /// Higher is more important. Tasks with the same priority come out in creation order.
    #[serde(default)]
    pub priority: i32,
    /// Task ids that must be in `done` before claiming this one.
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// A blocked task is not offered or claimable even without dependencies.
    #[serde(default)]
    pub blocked: bool,
    #[serde(
        default,
        rename = "human_only",
        alias = "humanOnly",
        skip_serializing_if = "Option::is_none"
    )]
    pub human_only: Option<bool>,
    #[serde(
        default,
        alias = "blockedReason",
        alias = "blocked_reason",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    /// The agent that claimed it; `None` while nobody holds it.
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// The full `.ada/board.json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub tasks: Vec<Task>,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            version: VERSION,
            tasks: Vec::new(),
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NeedsBoard {
    tasks: Vec<NeedsTask>,
    unreadable_projects: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NeedsTask {
    project_id: String,
    task_id: String,
    title: String,
    reason: Option<String>,
    status: Status,
    blocked: bool,
}

/// Reads the boards of the snapshot folders, without creating files or taking the write lock.
pub(crate) fn needs_board(projects: impl IntoIterator<Item = (String, PathBuf)>) -> NeedsBoard {
    let mut reply = NeedsBoard::default();
    for (project_id, folder) in projects {
        if folder.as_os_str().is_empty() || !folder.exists() {
            continue;
        }
        match Store::new(folder).tasks() {
            Ok(tasks) => reply.tasks.extend(
                tasks
                    .into_iter()
                    .filter(|task| task.blocked || task.human_only == Some(true))
                    .map(|task| NeedsTask {
                        project_id: project_id.clone(),
                        task_id: task.id,
                        title: task.title,
                        reason: task.reason.filter(|reason| !reason.trim().is_empty()),
                        status: task.status,
                        blocked: task.blocked,
                    }),
            ),
            Err(_) => reply.unreadable_projects.push(project_id),
        }
    }
    reply
}

/// What is needed to create a task. The id is optional: without it a unique one is generated.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub id: Option<String>,
    pub title: String,
    pub status: Option<Status>,
    pub priority: Option<i32>,
    pub dependencies: Vec<String>,
    pub blocked: bool,
    /// Required if the task is born in `doing`; forbidden if born in `todo`.
    pub owner: Option<String>,
}

/// Fields `board_update_task` can change; `None` leaves the value as it was.
#[derive(Debug, Clone, Default)]
pub struct Patch {
    pub title: Option<String>,
    pub status: Option<Status>,
    pub priority: Option<i32>,
    pub dependencies: Option<Vec<String>>,
    pub blocked: Option<bool>,
    /// Assigns an owner. Passing to `doing` without an owner (neither this one nor the existing one) is rejected.
    pub owner: Option<String>,
}

/// Why a board operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("task {id} does not exist")]
    NotFound { id: String },
    #[error("task {id} is already held by {owner}")]
    Claimed { id: String, owner: String },
    #[error("task {id} has no owner")]
    Unowned { id: String },
    #[error("task {id} is {status}, not todo")]
    Unavailable { id: String, status: Status },
    #[error("task {id} is blocked")]
    Blocked { id: String },
    #[error("task {id} is waiting on its dependencies: {open}")]
    Waiting { id: String, open: String },
    /// An invalid argument or field combination (protocol error in MCP).
    #[error("{0}")]
    Invalid(String),
    /// The store cannot be used: corrupt file, future version, outside the project or I/O.
    /// In MCP this is a tool failure (`isError`), not an argument error.
    #[error("{0}")]
    Io(String),
}

impl Error {
    fn io(path: &Path, error: std::io::Error) -> Self {
        Self::Io(format!("{}: {error}", path.display()))
    }
}

/// An exclusive file lock. `flock` releases it when the descriptor closes or the value drops.
/// It is opened with `O_NOFOLLOW` and born `0600`; its mode never changes after opening.
pub(crate) struct FileLock {
    file: File,
}

impl FileLock {
    pub(crate) fn exclusive(path: &Path) -> std::io::Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "the lock is a symlink; rejected",
                    ));
                }
                if !meta.is_file() {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "the lock is not a file",
                    ));
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let file = {
            #[cfg(windows)]
            {
                crate::platform::fs::open_private_nofollow(path, true, true)?
            }
            #[cfg(not(windows))]
            {
                let mut options = crate::platform::fs::open_options_nofollow_private();
                options.read(true).write(true).create(true);
                options.open(path)?
            }
        };
        crate::platform::fs::lock_exclusive(&file)?;
        Ok(Self { file })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = crate::platform::fs::unlock(&self.file);
    }
}

/// A store directory is private to this user: `0700`. Only called after checking
/// that the directory is real and stays inside the store.
pub(crate) fn private_dir(path: &Path) -> std::io::Result<()> {
    crate::platform::fs::set_private_dir_mode(path)
}

/// Syncs a directory to disk. Best effort: if it fails, it warns and continues, because the
/// entry already exists or the rename already happened.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(error) = File::open(dir).and_then(|file| file.sync_all()) {
        eprintln!("ADA: could not sync {}: {error}", dir.display());
    }
}

/// Removes the `.name.*.tmp` temporaries left by an interrupted write. Only called with
/// the store lock held: another live writer cannot have a temporary in flight. A temporary
/// that is a link is rejected: a link's target is never touched.
pub(crate) fn remove_stale_temps(dir: &Path, name: &str) -> std::io::Result<()> {
    let prefix = format!(".{name}.");
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if !file_name.starts_with(&prefix) || !file_name.ends_with(".tmp") {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "{} is a symlink; rejected",
                    entry.path().display()
                ),
            ));
        }
        if file_type.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Writes `bytes` to a temporary in the same directory, syncs it to disk and renames it
/// over `path`: a reader sees the old document or the new one, never half, and an interruption
/// does not lose the rename. The temporary is born `0600`; replacing keeps the file mode.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the store path has no parent folder"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("store");
    let existing_mode = fs::symlink_metadata(path).ok().and_then(|metadata| {
        if !metadata.is_file() {
            return None;
        }
        Some(crate::platform::fs::file_mode(&metadata) & 0o777)
    });
    let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    #[cfg(windows)]
    let written: std::io::Result<()> = (|| {
        let confined = crate::platform::fs::ConfinedDir::open(dir)?;
        let temp_name = temp
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| std::io::Error::other("the temporary has no name"))?;
        let mut file =
            confined.open_write(Path::new(temp_name), true, true, 0o600)?;
        file.write_all(bytes)?;
        let mode = existing_mode.unwrap_or(0o600);
        crate::platform::fs::set_file_mode(&temp, mode)?;
        file.sync_all()?;
        drop(file);
        confined.rename_replace(temp_name, name)
    })();
    #[cfg(not(windows))]
    let written: std::io::Result<()> = (|| {
        let mut options = crate::platform::fs::open_options_nofollow_private();
        options.write(true).create_new(true);
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        let mode = existing_mode.unwrap_or(0o600);
        crate::platform::fs::set_file_mode(&temp, mode)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if written.is_err() {
        #[cfg(windows)]
        let _ = crate::platform::fs::remove_nofollow(&temp);
        #[cfg(not(windows))]
        let _ = fs::remove_file(&temp);
    }
    written?;
    // The rename is done: a directory fsync failure is warned and not propagated.
    sync_dir(dir);
    Ok(())
}

/// The board of a project folder.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(project: impl Into<PathBuf>) -> Self {
        Self {
            root: project.into(),
        }
    }

    /// The project folder.
    pub fn project(&self) -> &Path {
        &self.root
    }

    /// The path of the board document.
    pub fn path(&self) -> PathBuf {
        self.root.join(DIR).join(FILE)
    }

    /// Reads the board. A board that does not exist yet is empty; an unreadable one is an error and never
    /// overwritten by accident. A `.ada` or `board.json` that is a symlink is rejected without
    /// following the target.
    pub fn load(&self) -> Result<Board, Error> {
        let Some(dir) = existing_dir(&self.root)? else {
            return Ok(Board::default());
        };
        let path = dir.join(FILE);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(Error::Io(format!(
                        "{} is a symlink; rejected",
                        path.display()
                    )));
                }
                if !meta.is_file() {
                    return Err(Error::Io(format!("{} is not a file", path.display())));
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Board::default()),
            Err(error) => return Err(Error::io(&path, error)),
        }
        let resolved = fs::canonicalize(&path).map_err(|error| Error::io(&path, error))?;
        if !resolved.starts_with(&dir) {
            return Err(Error::Io(format!(
                "{} resolves outside {}",
                path.display(),
                dir.display()
            )));
        }
        let bytes = fs::read(&path).map_err(|error| Error::io(&path, error))?;
        let board: Board = serde_json::from_slice(&bytes)
            .map_err(|error| Error::Io(format!("{}: {error}", path.display())))?;
        if board.version > VERSION {
            return Err(Error::Io(format!(
                "{} is version {}; this binary understands up to {VERSION}",
                path.display(),
                board.version
            )));
        }
        Ok(board)
    }

    /// All tasks, as stored by the board.
    pub fn tasks(&self) -> Result<Vec<Task>, Error> {
        Ok(self.load()?.tasks)
    }

    /// The next claimable task: `todo`, no owner, not blocked and with dependencies in
    /// `done`. Highest priority wins; same priority, the earliest created. Does not claim it.
    pub fn next(&self) -> Result<Option<Task>, Error> {
        let board = self.load()?;
        let mut best: Option<&Task> = None;
        for task in &board.tasks {
            if task.status != Status::Todo || task.blocked || task.owner.is_some() {
                continue;
            }
            if !open_dependencies(&board, task).is_empty() {
                continue;
            }
            if best.is_none_or(|best| task.priority > best.priority) {
                best = Some(task);
            }
        }
        Ok(best.cloned())
    }

    /// Claims a task for `owner` under the board lock. If someone else already holds it, the error says
    /// who: the second claim never wins.
    pub fn claim(&self, id: &str, owner: &str) -> Result<Task, Error> {
        let id = checked_id(id)?;
        let owner = checked_owner(owner)?;
        self.mutate(|board| {
            let index = board
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| Error::NotFound { id: id.clone() })?;
            let task = &board.tasks[index];
            match task.status {
                Status::Doing => {
                    return Err(match &task.owner {
                        Some(held) => Error::Claimed {
                            id: id.clone(),
                            owner: held.clone(),
                        },
                        None => Error::Unavailable {
                            id: id.clone(),
                            status: task.status,
                        },
                    });
                }
                Status::Todo => {}
                status => {
                    return Err(Error::Unavailable {
                        id: id.clone(),
                        status,
                    });
                }
            }
            if let Some(held) = &task.owner {
                return Err(Error::Claimed {
                    id: id.clone(),
                    owner: held.clone(),
                });
            }
            check_ready_to_start(board, task)?;
            let task = &mut board.tasks[index];
            task.owner = Some(owner);
            task.status = Status::Doing;
            task.updated_at = now_ms();
            Ok(task.clone())
        })
    }

    /// Creates a task. Dependencies must exist and cannot form a cycle.
    pub fn create(&self, draft: Draft) -> Result<Task, Error> {
        self.mutate(|board| {
            let title = checked_title(&draft.title)?;
            let id = match draft.id {
                Some(id) => {
                    let id = checked_id(&id)?;
                    if board.tasks.iter().any(|task| task.id == id) {
                        return Err(Error::Invalid(format!("id {id} is already in use")));
                    }
                    id
                }
                None => free_id(board),
            };
            let dependencies = checked_dependencies(board, &draft.dependencies, &id)?;
            let status = draft.status.unwrap_or_default();
            let owner = match status {
                Status::Todo => {
                    if draft.owner.is_some() {
                        return Err(Error::Invalid(
                            "a todo task cannot have an owner; claim it afterwards".into(),
                        ));
                    }
                    None
                }
                Status::Doing => {
                    Some(checked_owner(draft.owner.as_deref().ok_or_else(|| {
                        Error::Invalid("a doing task needs an owner".into())
                    })?)?)
                }
                Status::Review | Status::Done => {
                    draft.owner.as_deref().map(checked_owner).transpose()?
                }
            };
            let now = now_ms();
            let task = Task {
                id,
                title,
                status,
                priority: draft.priority.unwrap_or(0),
                dependencies,
                blocked: draft.blocked,
                human_only: None,
                reason: None,
                owner,
                comments: Vec::new(),
                created_at: now,
                updated_at: now,
            };
            board.tasks.push(task.clone());
            Ok(task)
        })
    }

    /// Changes the fields in the patch. Moving a task back to `todo` clears the owner.
    pub fn update(&self, id: &str, patch: Patch) -> Result<Task, Error> {
        self.update_inner(id, patch, None)
    }

    /// Checks the owner inside the lock before editing fields or moving to `doing`.
    /// Any client can move the task to `review`, `done` or `todo`.
    pub(crate) fn update_as(&self, id: &str, patch: Patch, token: &str) -> Result<Task, Error> {
        self.update_inner(id, patch, Some(token))
    }

    fn update_inner(&self, id: &str, patch: Patch, token: Option<&str>) -> Result<Task, Error> {
        let id = checked_id(id)?;
        self.mutate(|board| {
            let index = board
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| Error::NotFound { id: id.clone() })?;
            let mut task = board.tasks[index].clone();
            if let Some(token) = token {
                let edits_fields = patch.title.is_some()
                    || patch.priority.is_some()
                    || patch.dependencies.is_some()
                    || patch.blocked.is_some();
                match task.owner.as_deref() {
                    Some(owner)
                        if owner != token
                            && (edits_fields || patch.status == Some(Status::Doing)) =>
                    {
                        return Err(Error::Claimed {
                            id: id.clone(),
                            owner: owner.to_owned(),
                        });
                    }
                    None if edits_fields => return Err(Error::Unowned { id: id.clone() }),
                    _ => {}
                }
            }
            if let Some(title) = patch.title {
                task.title = checked_title(&title)?;
            }
            if let Some(status) = patch.status {
                task.status = status;
                if status == Status::Todo {
                    task.owner = None;
                }
            }
            if let Some(priority) = patch.priority {
                task.priority = priority;
            }
            if let Some(dependencies) = patch.dependencies {
                task.dependencies = checked_dependencies(board, &dependencies, &id)?;
            }
            if let Some(blocked) = patch.blocked {
                task.blocked = blocked;
            }
            let owner = match token {
                Some(token) if patch.status == Some(Status::Doing) => Some(token),
                Some(_) => None,
                None => patch.owner.as_deref(),
            };
            if let Some(owner) = owner {
                task.owner = Some(checked_owner(owner)?);
            }
            if task.status == Status::Todo && task.owner.is_some() {
                return Err(Error::Invalid(
                    "a todo task cannot have an owner; claim it afterwards".into(),
                ));
            }
            if task.status == Status::Doing && task.owner.is_none() {
                return Err(Error::Invalid(
                    "a doing task needs an owner; use board_claim_task".into(),
                ));
            }
            if task.status == Status::Doing && board.tasks[index].status != Status::Doing {
                check_ready_to_start(board, &task)?;
            }
            task.updated_at = now_ms();
            board.tasks[index] = task.clone();
            Ok(task)
        })
    }

    /// Adds a comment to a task.
    pub fn comment(&self, id: &str, author: &str, body: &str) -> Result<Task, Error> {
        let id = checked_id(id)?;
        let author = checked_author(author)?;
        let body = checked_comment(body)?;
        self.mutate(|board| {
            let index = board
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| Error::NotFound { id: id.clone() })?;
            let now = now_ms();
            let task = &mut board.tasks[index];
            task.comments.push(Comment {
                author,
                body,
                at: now,
            });
            task.updated_at = now;
            Ok(task.clone())
        })
    }

    /// Reads, modifies and writes under a single exclusive lock.
    fn mutate<T>(&self, change: impl FnOnce(&mut Board) -> Result<T, Error>) -> Result<T, Error> {
        let dir = checked_dir(&self.root, true)?;
        let _lock = FileLock::exclusive(&dir.join(LOCK)).map_err(|error| {
            Error::Io(format!(
                "could not take {}: {error}",
                dir.join(LOCK).display()
            ))
        })?;
        remove_stale_temps(&dir, FILE).map_err(|error| Error::io(&dir, error))?;
        let mut board = self.load()?;
        let value = change(&mut board)?;
        board.version = VERSION;
        let bytes = serde_json::to_vec_pretty(&board)
            .map_err(|error| Error::Io(format!("could not serialize the board: {error}")))?;
        write_atomic(&dir.join(FILE), &bytes).map_err(|error| {
            Error::Io(format!(
                "could not write {}: {error}",
                dir.join(FILE).display()
            ))
        })?;
        Ok(value)
    }
}

/// The project `.ada` directory. First resolves the project and checks that `.ada` is a
/// real directory inside it; only then creates, changes the mode or opens it. A symlink is rejected
/// without touching its target.
fn checked_dir(root: &Path, create: bool) -> Result<PathBuf, Error> {
    let base = fs::canonicalize(root).map_err(|error| Error::io(root, error))?;
    let dir = base.join(DIR);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(Error::Io(format!(
                    "{} is a symlink; rejected",
                    dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(Error::Io(format!("{} is not a directory", dir.display())));
            }
            let resolved = fs::canonicalize(&dir).map_err(|error| Error::io(&dir, error))?;
            if !resolved.starts_with(&base) {
                return Err(Error::Io(format!(
                    "{} resolves outside {}",
                    dir.display(),
                    base.display()
                )));
            }
            if create {
                private_dir(&resolved).map_err(|error| Error::io(&resolved, error))?;
            }
            Ok(resolved)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if !create {
                return Err(Error::io(&dir, error));
            }
            // `create_dir` does not follow links: if the name exists, it fails and is checked below.
            match fs::create_dir(&dir) {
                Ok(()) => sync_dir(&base),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(Error::io(&dir, error)),
            }
            let meta = fs::symlink_metadata(&dir).map_err(|error| Error::io(&dir, error))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(Error::Io(format!(
                    "{} is not a real directory",
                    dir.display()
                )));
            }
            let resolved = fs::canonicalize(&dir).map_err(|error| Error::io(&dir, error))?;
            if !resolved.starts_with(&base) {
                return Err(Error::Io(format!(
                    "{} resolves outside {}",
                    dir.display(),
                    base.display()
                )));
            }
            private_dir(&resolved).map_err(|error| Error::io(&resolved, error))?;
            Ok(resolved)
        }
        Err(error) => Err(Error::io(&dir, error)),
    }
}

/// The `.ada` directory when it already exists; `None` if the project has no board yet.
fn existing_dir(root: &Path) -> Result<Option<PathBuf>, Error> {
    let base = fs::canonicalize(root).map_err(|error| Error::io(root, error))?;
    let dir = base.join(DIR);
    match fs::symlink_metadata(&dir) {
        Ok(_) => checked_dir(&base, false).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io(&dir, error)),
    }
}

/// Dependencies not yet in `done`. One that no longer exists also blocks: it is safer
/// to wait for someone to fix it than to let the task go free.
fn open_dependencies(board: &Board, task: &Task) -> Vec<String> {
    task.dependencies
        .iter()
        .filter(|id| {
            board
                .tasks
                .iter()
                .find(|other| other.id == **id)
                .is_none_or(|other| other.status != Status::Done)
        })
        .cloned()
        .collect()
}

fn check_ready_to_start(board: &Board, task: &Task) -> Result<(), Error> {
    if task.blocked {
        return Err(Error::Blocked {
            id: task.id.clone(),
        });
    }
    let open = open_dependencies(board, task);
    if !open.is_empty() {
        return Err(Error::Waiting {
            id: task.id.clone(),
            open: open.join(", "),
        });
    }
    Ok(())
}

/// Whether `target` is reachable from `from` following dependencies: a potential cycle.
fn reaches(board: &Board, from: &str, target: &str) -> bool {
    let mut stack = vec![from.to_owned()];
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if id == target {
            return true;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(task) = board.tasks.iter().find(|task| task.id == id) {
            stack.extend(task.dependencies.iter().cloned());
        }
    }
    false
}

fn checked_title(title: &str) -> Result<String, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("the title cannot be empty".into()));
    }
    if title.chars().count() > MAX_TITLE {
        return Err(Error::Invalid(format!(
            "the title cannot exceed {MAX_TITLE} characters"
        )));
    }
    Ok(title.to_owned())
}

fn checked_id(id: &str) -> Result<String, Error> {
    let id = id.trim();
    if id.is_empty() || id.chars().count() > MAX_ID {
        return Err(Error::Invalid(format!(
            "the id must be between 1 and {MAX_ID} characters"
        )));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(Error::Invalid(format!(
            "the id {id:?} only allows letters, digits, '-', '_' and '.'"
        )));
    }
    Ok(id.to_owned())
}

fn checked_owner(owner: &str) -> Result<String, Error> {
    let owner = owner.trim();
    if owner.is_empty() {
        return Err(Error::Invalid("the owner cannot be empty".into()));
    }
    if owner.chars().count() > MAX_OWNER {
        return Err(Error::Invalid(format!(
            "the owner cannot exceed {MAX_OWNER} characters"
        )));
    }
    Ok(owner.to_owned())
}

fn checked_author(author: &str) -> Result<String, Error> {
    let author = author.trim();
    if author.is_empty() {
        return Err(Error::Invalid("the author cannot be empty".into()));
    }
    if author.chars().count() > MAX_AUTHOR {
        return Err(Error::Invalid(format!(
            "the author cannot exceed {MAX_AUTHOR} characters"
        )));
    }
    Ok(author.to_owned())
}

fn checked_comment(body: &str) -> Result<String, Error> {
    let body = body.trim();
    if body.is_empty() {
        return Err(Error::Invalid("the comment cannot be empty".into()));
    }
    if body.chars().count() > MAX_COMMENT {
        return Err(Error::Invalid(format!(
            "the comment cannot exceed {MAX_COMMENT} characters"
        )));
    }
    Ok(body.to_owned())
}

/// Normalizes dependencies: no duplicates, existing and without cycles.
fn checked_dependencies(
    board: &Board,
    dependencies: &[String],
    id: &str,
) -> Result<Vec<String>, Error> {
    if dependencies.len() > MAX_DEPENDENCIES {
        return Err(Error::Invalid(format!(
            "a task cannot have more than {MAX_DEPENDENCIES} dependencies"
        )));
    }
    let mut out = Vec::new();
    for dependency in dependencies {
        let dependency = checked_id(dependency)?;
        if dependency == id {
            return Err(Error::Invalid(format!(
                "task {id} cannot depend on itself"
            )));
        }
        if board.tasks.iter().all(|task| task.id != dependency) {
            return Err(Error::Invalid(format!(
                "dependency {dependency} does not exist"
            )));
        }
        if reaches(board, &dependency, id) {
            return Err(Error::Invalid(format!(
                "dependency {dependency} creates a cycle with {id}"
            )));
        }
        if !out.contains(&dependency) {
            out.push(dependency);
        }
    }
    Ok(out)
}

/// An id no one else uses. Eight hex digits are enough for a project board.
fn free_id(board: &Board) -> String {
    loop {
        let id = format!("t-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        if board.tasks.iter().all(|task| task.id != id) {
            return id;
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

