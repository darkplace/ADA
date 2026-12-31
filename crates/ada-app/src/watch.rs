//! Cross-process change detection (`ChangeWatcher`, wave 4 slice 1.4).
//!
//! Ported from `legacy-local/beta:src/main/watch.ts`.
//! Keeps one lightweight read-only SQLite connection open on `database_path` and checks
//! `PRAGMA data_version` (which SQLite bumps only when *another* connection commits) plus the
//! `keys.rev` settings row and the `<data_dir>/locks` directory signature.
//! Tests always pass an explicit temporary path and never touch `~/.config/ADA`.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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
/// Quiet window that folds in-process writes (turn worker and command handlers) into one refresh.
pub const SELF_DEBOUNCE: Duration = Duration::from_millis(250);
/// Longest a continuous stream of in-process writes waits before a refresh is still reported.
pub const SELF_MAX_COALESCE: Duration = Duration::from_millis(1_500);

/// Process-local provenance for writes made by this process: the watcher treats a data version
/// bump as self-written while a guard is active or a mark is pending.
static SELF_WRITES: AtomicUsize = AtomicUsize::new(0);
static SELF_WRITE_PENDING: AtomicBool = AtomicBool::new(false);
static SELF_PENDING_MS: AtomicU64 = AtomicU64::new(0);
static WAKE_GEN: AtomicU64 = AtomicU64::new(0);
static WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();

fn wake_state() -> &'static (Mutex<u64>, Condvar) {
    WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn wake_watchers() {
    WAKE_GEN.fetch_add(1, Ordering::SeqCst);
    let (lock, cond) = wake_state();
    if let Ok(mut generation) = lock.lock() {
        *generation = WAKE_GEN.load(Ordering::SeqCst);
        cond.notify_all();
    }
}

fn self_mark_pending() {
    SELF_PENDING_MS.store(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64),
        Ordering::SeqCst,
    );
    SELF_WRITE_PENDING.store(true, Ordering::SeqCst);
}

fn self_pending_fresh() -> bool {
    if !SELF_WRITE_PENDING.load(Ordering::SeqCst) {
        return false;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64);
    now.saturating_sub(SELF_PENDING_MS.load(Ordering::SeqCst)) < 500
}

/// Tells the watcher that the next commit is ours, not another process's.
pub fn mark_self_write() {
    self_mark_pending();
    wake_watchers();
}

/// Marks every commit made on this thread while the guard lives as an in-process write and wakes
/// the watcher so the coalesced refresh can start after the quiet window.
#[must_use]
pub struct SelfWriteGuard;

impl Drop for SelfWriteGuard {
    fn drop(&mut self) {
        SELF_WRITES.fetch_sub(1, Ordering::SeqCst);
        self_mark_pending();
        wake_watchers();
    }
}

pub fn begin_self_write() -> SelfWriteGuard {
    SELF_WRITES.fetch_add(1, Ordering::SeqCst);
    wake_watchers();
    SelfWriteGuard
}

fn self_write_active() -> bool {
    if SELF_WRITES.load(Ordering::SeqCst) > 0 {
        SELF_WRITE_PENDING.store(false, Ordering::SeqCst);
        return true;
    }
    if SELF_WRITE_PENDING.load(Ordering::SeqCst) {
        if !self_pending_fresh() {
            SELF_WRITE_PENDING.store(false, Ordering::SeqCst);
            return false;
        }
        SELF_WRITE_PENDING.store(false, Ordering::SeqCst);
        return true;
    }
    false
}

fn wait_for_wake(timeout: Duration, seen: &mut u64) {
    let deadline = Instant::now() + timeout;
    loop {
        let (lock, cond) = wake_state();
        let guard = match lock.lock() {
            Ok(guard) => guard,
            Err(_) => {
                std::thread::sleep(timeout);
                return;
            }
        };
        if *guard != *seen {
            *seen = *guard;
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        let (guard, _) = match cond.wait_timeout(guard, remaining) {
            Ok(pair) => pair,
            Err(_) => return,
        };
        if *guard != *seen {
            *seen = *guard;
            return;
        }
        if Instant::now() >= deadline {
            return;
        }
    }
}

/// What moved between two ticks of [`ChangeWatcher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatchDiff {
    pub db_changed: bool,
    pub keys_changed: bool,
    pub locks_changed: bool,
    pub self_changed: bool,
}

impl WatchDiff {
    pub fn any(self) -> bool {
        self.db_changed || self.keys_changed || self.locks_changed || self.self_changed
    }
}

impl WatchDiff {
    fn merge(&mut self, other: WatchDiff) {
        self.db_changed |= other.db_changed;
        self.keys_changed |= other.keys_changed;
        self.locks_changed |= other.locks_changed;
        self.self_changed |= other.self_changed;
    }
}

/// Folds a burst of watch ticks into one diff: reports after the quiet window of quiet or at most
/// the cap after the first change so continuous writes still refresh the views.
struct Coalescer {
    pending: WatchDiff,
    first: Option<Instant>,
    last: Option<Instant>,
    quiet: Duration,
    cap: Duration,
}

impl Default for Coalescer {
    fn default() -> Self {
        Self::new(DEBOUNCE, MAX_COALESCE)
    }
}

impl Coalescer {
    fn new(quiet: Duration, cap: Duration) -> Self {
        Self {
            pending: WatchDiff::default(),
            first: None,
            last: None,
            quiet,
            cap,
        }
    }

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
        let is_quiet = now.duration_since(last) >= self.quiet;
        let capped = now.duration_since(first) >= self.cap;
        if is_quiet || capped {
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
        let quiet_at = last + self.quiet;
        let cap_at = first + self.cap;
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
            let next_rev = query_keys_rev(&self.conn);
            let keys_moved = next_rev != self.keys_rev;
            self.keys_rev = next_rev;
            if self_write_active() {
                diff.self_changed = true;
            } else {
                diff.db_changed = true;
                if keys_moved {
                    diff.keys_changed = true;
                }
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
                let mut coalescer = Coalescer::new(DEBOUNCE, MAX_COALESCE);
                let mut self_coalescer = Coalescer::new(SELF_DEBOUNCE, SELF_MAX_COALESCE);
                let mut wake_seen = WAKE_GEN.load(Ordering::SeqCst);
                while !flag.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let mut wait = coalescer
                        .wait_hint(now, step)
                        .min(self_coalescer.wait_hint(now, step));
                    if SELF_WRITES.load(Ordering::SeqCst) > 0 || self_pending_fresh() {
                        wait = wait.min(Duration::from_millis(50));
                    }
                    wait_for_wake(wait, &mut wake_seen);
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let diff = match watcher.tick() {
                        Ok(diff) => diff,
                        Err(_) => WatchDiff::default(),
                    };
                    let now = Instant::now();
                    let external = WatchDiff {
                        db_changed: diff.db_changed,
                        keys_changed: diff.keys_changed,
                        locks_changed: diff.locks_changed,
                        self_changed: false,
                    };
                    let own = WatchDiff {
                        self_changed: diff.self_changed,
                        ..WatchDiff::default()
                    };
                    let mut reported: Option<WatchDiff> = None;
                    if let Some(out) = coalescer.observe(external, now) {
                        reported = Some(out);
                    }
                    if let Some(out) = self_coalescer.observe(own, now) {
                        match reported.as_mut() {
                            Some(combined) => combined.merge(out),
                            None => reported = Some(out),
                        }
                    }
                    if let Some(combined) = reported {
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

