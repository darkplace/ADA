use ada_domain::ValidationError;

use crate::paths::DataDirError;

/// Failures from the store, the manifest reader and data-dir resolution.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Validation(#[from] ValidationError),

    #[error(transparent)]
    DataDir(#[from] DataDirError),

    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{entity} changed during the operation; try again")]
    Conflict { entity: &'static str },

    /// An update named a row that does not exist. Nothing was written.
    #[error("{entity} {id} does not exist")]
    NotFound { entity: &'static str, id: String },

    #[error("example manifest: {message}")]
    Manifest { message: String },

    /// The file looks like the legacy ADA database (`PRAGMA user_version` or the
    /// legacy tables) and has no `schema_version` row. S0 will not alter it.
    #[error("refusing to modify a legacy ADA database; open ada.db instead of rea-harness.db")]
    LegacyDatabase,

    #[error("database schema version {found} is newer than this build ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },

    #[error("migration {version} ({name}) failed: {message}")]
    Migration {
        version: i64,
        name: &'static str,
        message: String,
    },

    #[error("migration list is not contiguous")]
    MigrationInvariant,
}
