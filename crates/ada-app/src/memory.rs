//! The global memory shared by the agents, in the app data directory:
//! `<data>/memory/memory.json`.
//!
//! It is a single JSON document with a list of entries:
//!
//! ```json
//! {
//!   "version": 1,
//!   "entries": [
//!     {
//!       "title": "The board-memory gate",
//!       "content": "...",
//!       "tags": ["openspec", "mcp"],
//!       "createdAt": 1700000000000,
//!       "updatedAt": 1700000000000
//!     }
//!   ]
//! }
//! ```
//!
//! `write` replaces the entry whose title matches (keeping `createdAt`) and never creates a
//! second one; `search` is a case-insensitive search over title, text and tags;
//! `read` is the exact title. Writes are serialized with `flock` on
//! `<data>/memory/memory.lock` and published with a synced temporary and an atomic rename,
//! with a directory `fsync`: two processes never lose entries and a mid-way failure never truncates the
//! file. The folder is `0700`, files are born `0600` and replacement keeps the mode.
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::board::{FileLock, private_dir, remove_stale_temps, sync_dir, write_atomic};

/// The memory folder inside the data directory.
pub const DIR: &str = "memory";
/// The document inside [`DIR`].
pub const FILE: &str = "memory.json";
const LOCK: &str = "memory.lock";

/// The schema version this module writes.
pub const VERSION: u32 = 1;
const MAX_TITLE: usize = 200;
const MAX_CONTENT: usize = 1024 * 1024;
const MAX_TAGS: usize = 32;
const MAX_TAG: usize = 64;

fn default_version() -> u32 {
    VERSION
}

/// A memory entry. `createdAt` does not change when rewriting the same title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: Vec<Entry>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: VERSION,
            entries: Vec::new(),
        }
    }
}

/// Why a memory operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("memory {title:?} does not exist")]
    NotFound { title: String },
    /// An invalid argument (protocol error in MCP).
    #[error("{0}")]
    Invalid(String),
    /// The store cannot be used: corrupt file, future version, outside the directory or I/O.
    #[error("{0}")]
    Io(String),
}

impl Error {
    fn io(path: &Path, error: std::io::Error) -> Self {
        Self::Io(format!("{}: {error}", path.display()))
    }
}

/// The memory for a data directory.
#[derive(Debug, Clone)]
pub struct Memory {
    dir: PathBuf,
}

impl Memory {
    /// `data_dir` is the app data directory (`ada_store::data_dir_from_env`).
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            dir: data_dir.as_ref().join(DIR),
        }
    }

    /// The folder that stores memory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The document path.
    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// Checks the memory folder before creating, changing the mode or opening anything. A link is
    /// rejected without touching its target; with `create`, creates it if missing and syncs the parent.
    fn checked_dir(&self, create: bool) -> Result<PathBuf, Error> {
        match fs::symlink_metadata(&self.dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(Error::Io(format!(
                        "{} is a symlink; rejected",
                        self.dir.display()
                    )));
                }
                if !meta.is_dir() {
                    return Err(Error::Io(format!(
                        "{} is not a directory",
                        self.dir.display()
                    )));
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !create {
                    return Err(Error::io(&self.dir, error));
                }
                let parent = self.dir.parent().ok_or_else(|| {
                    Error::Io(format!("{} has no parent folder", self.dir.display()))
                })?;
                fs::create_dir_all(parent).map_err(|error| Error::io(parent, error))?;
                match fs::create_dir(&self.dir) {
                    Ok(()) => sync_dir(parent),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(Error::io(&self.dir, error)),
                }
                let meta =
                    fs::symlink_metadata(&self.dir).map_err(|error| Error::io(&self.dir, error))?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(Error::Io(format!(
                        "{} is not a real directory",
                        self.dir.display()
                    )));
                }
            }
            Err(error) => return Err(Error::io(&self.dir, error)),
        }
        let parent = self
            .dir
            .parent()
            .ok_or_else(|| Error::Io(format!("{} has no parent folder", self.dir.display())))?;
        let base = fs::canonicalize(parent).map_err(|error| Error::io(parent, error))?;
        let resolved = fs::canonicalize(&self.dir).map_err(|error| Error::io(&self.dir, error))?;
        if !resolved.starts_with(&base) {
            return Err(Error::Io(format!(
                "{} resolves outside {}",
                self.dir.display(),
                base.display()
            )));
        }
        if create {
            private_dir(&resolved).map_err(|error| Error::io(&resolved, error))?;
        }
        Ok(resolved)
    }

    /// Searches case-insensitively in title, text and tags. An empty query returns
    /// all entries, from newest to oldest.
    pub fn search(&self, query: &str) -> Result<Vec<Entry>, Error> {
        let needle = query.trim().to_lowercase();
        let mut entries: Vec<Entry> = self
            .load()?
            .into_iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.title.to_lowercase().contains(&needle)
                    || entry.content.to_lowercase().contains(&needle)
                    || entry
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&needle))
            })
            .collect();
        entries.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.title.cmp(&b.title))
        });
        Ok(entries)
    }

    /// The entry with that exact title.
    pub fn read(&self, title: &str) -> Result<Entry, Error> {
        let title = checked_title(title)?;
        self.load()?
            .into_iter()
            .find(|entry| entry.title == title)
            .ok_or(Error::NotFound { title })
    }

    /// Writes an entry. If the title already exists it replaces its text and tags; otherwise
    /// adds a new one.
    pub fn write(&self, title: &str, content: &str, tags: &[String]) -> Result<Entry, Error> {
        let title = checked_title(title)?;
        if content.len() > MAX_CONTENT {
            return Err(Error::Invalid(format!(
                "text cannot exceed {MAX_CONTENT} bytes"
            )));
        }
        let tags = checked_tags(tags)?;
        let dir = self.checked_dir(true)?;
        let lock_path = dir.join(LOCK);
        let _lock = FileLock::exclusive(&lock_path).map_err(|error| {
            Error::Io(format!("could not take {}: {error}", lock_path.display()))
        })?;
        remove_stale_temps(&dir, FILE).map_err(|error| Error::io(&dir, error))?;
        let mut entries = self.load()?;
        let now = now_ms();
        let entry = match entries.iter_mut().find(|entry| entry.title == title) {
            Some(entry) => {
                entry.content = content.to_owned();
                entry.tags = tags;
                entry.updated_at = now;
                entry.clone()
            }
            None => {
                let entry = Entry {
                    title,
                    content: content.to_owned(),
                    tags,
                    created_at: now,
                    updated_at: now,
                };
                entries.push(entry.clone());
                entry
            }
        };
        let document = Document {
            version: VERSION,
            entries,
        };
        let bytes = serde_json::to_vec_pretty(&document)
            .map_err(|error| Error::Io(format!("could not serialize memory: {error}")))?;
        let path = dir.join(FILE);
        write_atomic(&path, &bytes).map_err(|error| {
            Error::Io(format!("could not write {}: {error}", path.display()))
        })?;
        Ok(entry)
    }

    /// Reads the document. Memory that does not exist yet is an empty list; an unreadable one is an
    /// error and never overwritten by accident. A `memory` or its file that is a link is
    /// rejected without following the target.
    fn load(&self) -> Result<Vec<Entry>, Error> {
        match fs::symlink_metadata(&self.dir) {
            Ok(_) => {
                self.checked_dir(false)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::io(&self.dir, error)),
        }
        let dir = fs::canonicalize(&self.dir).map_err(|error| Error::io(&self.dir, error))?;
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
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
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
        let document: Document = serde_json::from_slice(&bytes)
            .map_err(|error| Error::Io(format!("{}: {error}", path.display())))?;
        if document.version > VERSION {
            return Err(Error::Io(format!(
                "{} is version {}; this binary understands up to {VERSION}",
                path.display(),
                document.version
            )));
        }
        Ok(document.entries)
    }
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

fn checked_tags(tags: &[String]) -> Result<Vec<String>, Error> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid(format!(
            "an entry cannot have more than {MAX_TAGS} tags"
        )));
    }
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        if tag.chars().count() > MAX_TAG {
            return Err(Error::Invalid(format!(
                "a tag cannot exceed {MAX_TAG} characters"
            )));
        }
        if !out.iter().any(|kept| kept == tag) {
            out.push(tag.to_owned());
        }
    }
    Ok(out)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

