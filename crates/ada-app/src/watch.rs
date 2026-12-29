//! Cross-process change detection (`ChangeWatcher`, wave 4 slice 1.4).
//!
//! Ported from `legacy-local/beta:src/main/watch.ts`.
//! Keeps one lightweight read-only SQLite connection open on `database_path` and checks
//! `PRAGMA data_version` (which SQLite bumps only when *another* connection commits) plus the
//! `keys.rev` settings row and the `<data_dir>/locks` directory signature.
//! Tests always pass an explicit temporary path and never touch `~/.config/ADA`.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

/// Default polling interval (legacy `watch.ts`: 500 ms).
pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(500);
/// Settings key bumped whenever another process saves or removes a provider key.
pub const KEYS_REV_KEY: &str = "keys.rev";
/// Quiet window a burst of watch ticks is folded into before `on_change` fires once.
pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// Longest a continuous stream of changes waits before a reload is still reported.
pub const MAX_COALESCE: Duration = Duration::from_millis(1_500);

/// What moved between two ticks of [`ChangeWatcher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatchDiff {
    pub db_changed: bool,
    pub keys_changed: bool,
    pub locks_changed: bool,
}

impl WatchDiff {
    pub fn any(self) -> bool {
        self.db_changed || self.keys_changed || self.locks_changed
    }
}

impl WatchDiff {
    fn merge(&mut self, other: WatchDiff) {
        self.db_changed |= other.db_changed;
        self.keys_changed |= other.keys_changed;
        self.locks_changed |= other.locks_changed;
    }
}

/// Folds a burst of watch ticks into one diff: reports after [`DEBOUNCE`] of quiet or at most
/// [`MAX_COALESCE`] after the first change so continuous writes still refresh the views.
#[derive(Default)]
struct Coalescer {
    pending: WatchDiff,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Coalescer {
    fn observe(&mut self, diff: WatchDiff, now: Instant) -> Option<WatchDiff> {
        if diff.any() {
            if self.first.is_none() {
                self.first = Some(now);
            }
            self.last = Some(now);
            self.pending.merge(diff);
        }
        let first = self.first?;
        let last = self.last.unwrap_or(first);
        let quiet = now.duration_since(last) >= DEBOUNCE;
        let capped = now.duration_since(first) >= MAX_COALESCE;
        if quiet || capped {
            let out = std::mem::take(&mut self.pending);
            self.first = None;
            self.last = None;
            Some(out)
        } else {
            None
        }
    }

    /// How long until the pending diff reaches its quiet or cap deadline (clamped to `max`).
    fn wait_hint(&self, now: Instant, max: Duration) -> Duration {
        let Some(first) = self.first else {
            return max;
        };
        let last = self.last.unwrap_or(first);
        let quiet_at = last + DEBOUNCE;
        let cap_at = first + MAX_COALESCE;
        let deadline = quiet_at.min(cap_at);
        deadline
            .saturating_duration_since(now)
            .min(max)
            .max(Duration::from_millis(10))
    }
}

/// Polls SQLite `PRAGMA data_version`, `keys.rev` and `<data_dir>/locks` for external changes.
pub struct ChangeWatcher {
    conn: Connection,
    locks_dir: PathBuf,
    data_version: i64,
    keys_rev: String,
    locks_sig: String,
}

impl ChangeWatcher {
    /// Opens a read-only connection on `database_path`, captures the current baseline (`data_version`,
    /// `keys.rev`, lock files) and returns a ready watcher.
    pub fn open(database_path: &Path, data_dir: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(
            database_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|err| format!("cannot open watch connection: {err}"))?;
        let _ = conn.busy_timeout(Duration::from_millis(250));
        let data_version = query_data_version(&conn)?;
        let keys_rev = query_keys_rev(&conn);
        let locks_dir = data_dir.join("locks");
        let locks_sig = locks_signature(&locks_dir);
        Ok(Self {
            conn,
            locks_dir,
            data_version,
            keys_rev,
            locks_sig,
        })
    }

    /// Runs one poll tick against SQLite and the lock directory.
    pub fn tick(&mut self) -> Result<WatchDiff, String> {
        let mut diff = WatchDiff::default();

        let next_locks = locks_signature(&self.locks_dir);
        if next_locks != self.locks_sig {
            self.locks_sig = next_locks;
            diff.locks_changed = true;
        }

        let next_version = query_data_version(&self.conn)?;
        if next_version != self.data_version {
            self.data_version = next_version;
            diff.db_changed = true;
            let next_rev = query_keys_rev(&self.conn);
            if next_rev != self.keys_rev {
                self.keys_rev = next_rev;
                diff.keys_changed = true;
            }
        }

        Ok(diff)
    }

    pub fn data_version(&self) -> i64 {
        self.data_version
    }

    pub fn keys_rev(&self) -> &str {
        &self.keys_rev
    }
}

fn query_data_version(conn: &Connection) -> Result<i64, String> {
    conn.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
        .map_err(|err| format!("PRAGMA data_version failed: {err}"))
}

fn query_keys_rev(conn: &Connection) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        [KEYS_REV_KEY],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn locks_signature(locks_dir: &Path) -> String {
    let Ok(entries) = std::fs::read_dir(locks_dir) else {
        return String::new();
    };
    let mut parts: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let body = std::fs::read_to_string(entry.path()).unwrap_or_default();
            Some(format!("{name}={}", body.trim()))
        })
        .collect();
    parts.sort();
    parts.join("|")
}

/// Running background thread handle for [`ChangeWatcher`]; stops cleanly on drop.
pub struct WatchHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WatchHandle {
    /// Spawns a lightweight watcher thread for `database_path` + `data_dir`. Calls `on_change`
    /// whenever an external DB commit, `keys.rev` change, or lock change is observed.
    pub fn spawn(
        database_path: PathBuf,
        data_dir: PathBuf,
        interval: Duration,
        on_change: impl Fn(WatchDiff) + Send + 'static,
    ) -> Result<Self, String> {
        let mut watcher = ChangeWatcher::open(&database_path, &data_dir)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let step = interval.max(Duration::from_millis(50));
        let thread = std::thread::Builder::new()
            .name("ada-change-watcher".into())
            .spawn(move || {
                let mut coalescer = Coalescer::default();
                while !flag.load(Ordering::Relaxed) {
                    let wait = coalescer.wait_hint(Instant::now(), step);
                    std::thread::sleep(wait);
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let diff = match watcher.tick() {
                        Ok(diff) => diff,
                        Err(_) => WatchDiff::default(),
                    };
                    if let Some(combined) = coalescer.observe(diff, Instant::now()) {
                        on_change(combined);
                    }
                }
            })
            .map_err(|err| format!("cannot start ChangeWatcher thread: {err}"))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

