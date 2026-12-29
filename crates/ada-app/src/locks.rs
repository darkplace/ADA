//! The project locks shared by apps over the same data folder.
//!
//! Equivalent to the legacy `src/main/lock.ts`: one file per project in `<data>/locks/`
//! (`project-<id>.lock`, created with `create_new`) with `{ app, pid, since }`. The app takes the lock
//! while it has a project task open, releases it when closing the last one and releases everything on
//! exit; a lock from a process that no longer exists is considered free and removed.
//!
//! `since` is the instant this process started using the locks (the legacy `started`):
//! two processes with the same recycled `pid` do not match on `since`, and the lock is read as
//! someone else's. Liveness is checked with `kill(pid, 0)` (`test_kill_process`), which sends nothing.
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// This binary's app, as named by the legacy (`AppName`).
pub const APP: &str = "desktop";

/// The locks folder inside the data folder.
const DIR: &str = "locks";

/// Lock attempts without sleeping: `open(.., create_new)` decides between two processes at once.
const ATTEMPTS: usize = 3;

/// A lock without readable JSON may be one another process is writing right now: it is only
/// removed when it is older than this (the legacy `UNREADABLE_STALE_MS`).
const UNREADABLE_STALE_MS: u64 = 5_000;

/// Who holds a lock: the app, its pid and the instant it started using them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    pub app: String,
    pub pid: u32,
    pub since: u64,
}

impl Holder {
    fn is_valid(&self) -> bool {
        (self.app == "desktop" || self.app == "tui") && self.pid > 0 && self.since > 0
    }

    /// The same process as this one: same pid and same start (the legacy `sameProcess`).
    fn same_process(&self, other: &Self) -> bool {
        self.pid == other.pid && self.since == other.since
    }
}

/// Why a lock could not be taken.
#[derive(Debug)]
pub enum TakeError {
    /// Another live process holds it.
    Held(Holder),
    /// The file could not be created or written.
    Io(std::io::Error),
    /// Another process is creating the file right now and it could not be read.
    Busy,
}

impl fmt::Display for TakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Held(holder) => write!(f, "held by {} (pid {})", holder.app, holder.pid),
            Self::Io(error) => write!(f, "{error}"),
            Self::Busy => f.write_str("another process is creating the lock right now"),
        }
    }
}

/// The locks of a data folder, taken as this process.
#[derive(Debug)]
pub struct Locks {
    dir: PathBuf,
    me: Holder,
    /// Open tasks per project here: the first takes the file, the last releases it (the
    /// legacy `claims`).
    counts: BTreeMap<String, usize>,
}

impl Locks {
    /// Opens (or creates) `<data_dir>/locks`. A directory that cannot be created leaves the locks with
    /// no visible effect: each take fails with its I/O error and is logged by the caller.
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join(DIR);
        if let Err(error) = fs::create_dir_all(&dir) {
            eprintln!("ADA: locks directory {}: {error}", dir.display());
        }
        Self {
            dir,
            me: Holder {
                app: APP.to_owned(),
                pid: std::process::id(),
                since: started_ms(),
            },
            counts: BTreeMap::new(),
        }
    }

    /// The holder of `project` when it is another live process; `None` if it is free, held by this
    /// process, or left by a process that no longer exists (whose file is removed here).
    pub fn holder(&self, project: &str) -> Option<Holder> {
        let file = self.file(project);
        let holder = read(&file)?;
        if holder.same_process(&self.me) {
            return None;
        }
        if pid_alive(holder.pid) {
            return Some(holder);
        }
        // The process that took it no longer exists: the lock is free and the file is removed.
        let _ = fs::remove_file(&file);
        None
    }

    /// Takes the lock of `project` for this process (or adds one more task if it already had it). The
    /// first take creates the file exclusively; the following ones only count.
    pub fn take(&mut self, project: &str) -> Result<(), TakeError> {
        if let Some(count) = self.counts.get_mut(project) {
            *count += 1;
            return Ok(());
        }
        self.create(project)?;
        self.counts.insert(project.to_owned(), 1);
        Ok(())
    }

    /// Releases one task from `project`: the file is removed when releasing the last one. A project this
    /// process does not hold does nothing (another's lock is never removed).
    pub fn release(&mut self, project: &str) {
        let Some(count) = self.counts.get_mut(project) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count > 0 {
            return;
        }
        self.counts.remove(project);
        self.remove_own(project);
    }

    /// Releases all locks of this process (on exit).
    pub fn release_all(&mut self) {
        for project in std::mem::take(&mut self.counts).into_keys() {
            self.remove_own(&project);
        }
    }

    fn file(&self, project: &str) -> PathBuf {
        self.dir.join(format!("project-{project}.lock"))
    }

    /// Creates the file exclusively and writes this process. A lock from another live process is
    /// `Held`; one from a dead process is removed and retried.
    fn create(&self, project: &str) -> Result<(), TakeError> {
        let file = self.file(project);
        let body = serde_json::to_vec(&self.me)
            .map_err(|error| TakeError::Io(std::io::Error::other(error)))?;
        for _ in 0..ATTEMPTS {
            match OpenOptions::new().write(true).create_new(true).open(&file) {
                Ok(mut handle) => {
                    if let Err(error) = handle.write_all(&body).and_then(|()| handle.flush()) {
                        drop(handle);
                        let _ = fs::remove_file(&file);
                        return Err(TakeError::Io(error));
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => match read(&file) {
                    // Already this process's (an earlier take without a counter that remembers it).
                    Some(holder) if holder.same_process(&self.me) => return Ok(()),
                    Some(holder) if pid_alive(holder.pid) => return Err(TakeError::Held(holder)),
                    // From a process that no longer exists: it is removed and retried.
                    Some(_) => {
                        let _ = fs::remove_file(&file);
                    }
                    // Unreadable: another process may be writing it right now. Only an
                    // old file is garbage.
                    None => {
                        if age_of(&file) >= UNREADABLE_STALE_MS {
                            let _ = fs::remove_file(&file);
                        }
                    }
                },
                Err(error) => return Err(TakeError::Io(error)),
            }
        }
        Err(TakeError::Busy)
    }

    /// Removes the file only if it is still this process's: a lock taken by another is left.
    fn remove_own(&self, project: &str) {
        let file = self.file(project);
        if read(&file).is_some_and(|holder| holder.same_process(&self.me)) {
            let _ = fs::remove_file(&file);
        }
    }
}

impl Drop for Locks {
    /// A close that did not go through the shell's `on_app_quit` leaves no locks of this process.
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Reads a lock's JSON; unreadable or invalid is not a holder.
fn read(file: &Path) -> Option<Holder> {
    let bytes = fs::read(file).ok()?;
    serde_json::from_slice::<Holder>(&bytes)
        .ok()
        .filter(Holder::is_valid)
}

/// Aggregates lock files without retiring stale holders or disclosing project identifiers.
pub(crate) fn debug_counts(data_dir: &Path) -> serde_json::Value {
    let (mut desktop, mut tui, mut stale, mut unreadable) = (0, 0, 0, 0);
    if let Ok(entries) = fs::read_dir(data_dir.join(DIR)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_str().is_some_and(|name| name.starts_with("project-") && name.ends_with(".lock"))
                || !entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                continue;
            }
            match read(&entry.path()) {
                Some(holder) if !pid_alive(holder.pid) => stale += 1,
                Some(holder) if holder.app == APP => desktop += 1,
                Some(_) => tui += 1,
                None => unreadable += 1,
            }
        }
    }
    serde_json::json!({ "desktop": desktop, "tui": tui, "stale": stale, "unreadable": unreadable })
}

/// `kill(pid, 0)`: the process exists without sending it anything. `EPERM` is a live process of another
/// user.
pub(crate) fn pid_alive(pid: u32) -> bool {
    crate::platform::process::is_pid_alive(pid)
}

/// The age of a file; one that no longer exists is infinitely old.
fn age_of(file: &Path) -> u64 {
    fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .map_or(u64::MAX, |age| age.as_millis() as u64)
}

/// The start instant this process writes in its locks; the same on every take.
fn started_ms() -> u64 {
    static STARTED: OnceLock<u64> = OnceLock::new();
    *STARTED.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |elapsed| elapsed.as_millis().max(1) as u64)
    })
}

