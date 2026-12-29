use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::error::StoreError;
use crate::migrate::{self, AppliedMigration, legacy_database};
use crate::repo::{EventRepository, MessageRepository, ProjectRepository, TaskRepository};

/// Creates the parent folder with owner-only permissions on Unix; a no-op mode change elsewhere.
#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Creates the database file (never truncating it) with owner-only permissions on Unix.
#[cfg(unix)]
fn create_private_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    Ok(())
}

/// Database file inside the data directory.
///
/// The legacy app stores its schema in `rea-harness.db` (and the older `hfr.db`) and records
/// progress in `PRAGMA user_version`. Those tables are also named `projects`, `tasks` and
/// `events`, so S0 uses this separate file and refuses to migrate a legacy file in place.
pub const DATABASE_FILE: &str = "ada.db";

/// Open SQLite database. The connection is `Send` and not shared across threads.
pub struct Store {
    conn: Connection,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Opens `path`, creating parent directories and the file when needed.
    ///
    /// An existing legacy ADA database is refused before any statement that would change it.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if path.exists() {
            let readonly = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let legacy = legacy_database(&readonly)?;
            drop(readonly);
            if legacy {
                return Err(StoreError::LegacyDatabase);
            }
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            create_private_dir(parent)?;
        }
        create_private_file(path)?;
        let mut conn = Connection::open(path)?;
        prepare_connection(&conn)?;
        migrate::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Opens an existing database for queries without creating it or running migrations.
    pub fn open_read_only(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::from_millis(250))?;
        Ok(Self { conn })
    }

    /// Opens [`DATABASE_FILE`] inside `data_dir`.
    pub fn open_data_dir(data_dir: &Path) -> Result<Self, StoreError> {
        Self::open(&data_dir.join(DATABASE_FILE))
    }

    /// Folder that holds the database file, or `None` for an in-memory database.
    pub fn data_dir(&self) -> Option<std::path::PathBuf> {
        self.conn
            .path()
            .map(Path::new)
            .and_then(Path::parent)
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
    }

    pub fn migrate(&mut self) -> Result<i64, StoreError> {
        migrate::migrate(&mut self.conn)
    }

    pub fn schema_version(&self) -> Result<i64, StoreError> {
        migrate::current_version(&self.conn)
    }

    pub fn applied_migrations(&self) -> Result<Vec<AppliedMigration>, StoreError> {
        migrate::applied_migrations(&self.conn)
    }

    pub fn settings(&self) -> crate::SettingsRepository<'_> {
        crate::SettingsRepository { conn: &self.conn }
    }

    /// Builder runs and their calls. The tables keep their historical `craft_*` names for a
    /// non-destructive migration; the Builder domain owns the data.
    pub fn builder_runs(&self) -> crate::BuilderRepository<'_> {
        crate::BuilderRepository { conn: &self.conn }
    }

    pub fn pipelines(&self) -> crate::PipelineRepository<'_> {
        crate::PipelineRepository { conn: &self.conn }
    }

    /// Prompt-quality metric rows (see `ada-app::quality` for the JSON contract).
    pub fn quality(&self) -> crate::QualityRepository<'_> {
        crate::QualityRepository { conn: &self.conn }
    }

    pub fn projects(&self) -> ProjectRepository<'_> {
        ProjectRepository { conn: &self.conn }
    }

    pub fn tasks(&self) -> TaskRepository<'_> {
        TaskRepository { conn: &self.conn }
    }

    pub fn messages(&self) -> MessageRepository<'_> {
        MessageRepository { conn: &self.conn }
    }

    pub fn events(&self) -> EventRepository<'_> {
        EventRepository { conn: &self.conn }
    }

    pub fn unknowns(&self) -> crate::UnknownRepository<'_> {
        crate::UnknownRepository { conn: &self.conn }
    }

    /// Proposed patches (legacy `patches` table).
    pub fn patches(&self) -> crate::PatchRepository<'_> {
        crate::PatchRepository { conn: &self.conn }
    }

    /// The local spend ledger (see [`crate::usage`]).
    pub fn usage(&self) -> crate::UsageRepository<'_> {
        crate::UsageRepository { conn: &self.conn }
    }
}

fn prepare_connection(conn: &Connection) -> Result<(), StoreError> {
    // foreign_keys is per connection and must be set outside a transaction.
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_millis(5_000))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    Ok(())
}

