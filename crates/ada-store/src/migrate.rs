use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use crate::error::StoreError;

/// Schema this build knows how to apply. Newer files are refused.
pub const SCHEMA_VERSION: i64 = 22;

const SCHEMA_VERSION_SQL: &str = "
CREATE TABLE schema_version (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    applied_at INTEGER NOT NULL
);
";

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    // Migrations are applied in version order.
    Migration {
        version: 1,
        name: "projects_tasks_messages_events",
        sql: include_str!("../migrations/0001_core.sql"),
    },
    Migration {
        version: 2,
        name: "project_task_fidelity",
        sql: include_str!("../migrations/0002_project_task_fidelity.sql"),
    },
    Migration {
        version: 3,
        name: "settings",
        sql: include_str!("../migrations/0003_settings.sql"),
    },
    // Historical migration names/table names are kept so existing databases stay compatible.
    Migration {
        version: 4,
        name: "craft_runs",
        sql: include_str!("../migrations/0004_craft_runs.sql"),
    },
    Migration {
        version: 5,
        name: "unknowns",
        sql: include_str!("../migrations/0005_unknowns.sql"),
    },
    Migration {
        version: 6,
        name: "craft_evidence",
        sql: include_str!("../migrations/0006_craft_evidence.sql"),
    },
    Migration {
        version: 7,
        name: "attachments",
        sql: include_str!("../migrations/0007_attachments.sql"),
    },
    Migration {
        version: 8,
        name: "usage_ledger",
        sql: include_str!("../migrations/0008_usage_ledger.sql"),
    },
    Migration {
        version: 9,
        name: "message_model_text",
        sql: include_str!("../migrations/0009_message_model_text.sql"),
    },
    Migration {
        version: 10,
        name: "message_context",
        sql: include_str!("../migrations/0010_message_context.sql"),
    },
    Migration {
        version: 11,
        name: "patches",
        sql: include_str!("../migrations/0011_patches.sql"),
    },
    Migration {
        version: 12,
        name: "close_to_tray_off",
        sql: include_str!("../migrations/0012_close_to_tray_off.sql"),
    },
    Migration {
        version: 13,
        name: "delegation_patch_state",
        sql: include_str!("../migrations/0013_delegation_patch_state.sql"),
    },
    Migration {
        version: 14,
        name: "restore_legacy_patch_states",
        sql: include_str!("../migrations/0014_restore_legacy_patch_states.sql"),
    },
    Migration {
        version: 15,
        name: "app_pipelines",
        sql: include_str!("../migrations/0015_app_pipelines.sql"),
    },
    Migration {
        version: 16,
        name: "project_machine_family",
        sql: include_str!("../migrations/0016_project_machine_family.sql"),
    },
    Migration {
        version: 17,
        name: "quality_metrics",
        sql: include_str!("../migrations/0017_quality_metrics.sql"),
    },
    Migration {
        version: 18,
        name: "builder_run_rounds",
        sql: include_str!("../migrations/0018_builder_run_rounds.sql"),
    },
    Migration {
        version: 19,
        name: "project_identity_order",
        sql: include_str!("../migrations/0019_project_identity_order.sql"),
    },
    Migration {
        version: 20,
        name: "permission_safety",
        sql: include_str!("../migrations/0020_permission_safety.sql"),
    },
    Migration {
        version: 21,
        name: "project_spec_state",
        sql: include_str!("../migrations/0021_project_spec_state.sql"),
    },
    Migration {
        version: 22,
        name: "message_reasoning",
        sql: include_str!("../migrations/0022_message_reasoning.sql"),
    },
];

/// One applied migration, in version order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedMigration {
    pub version: i64,
    pub name: String,
    pub applied_at: i64,
}

/// Applies pending migrations. A second call at the current version does not write.
pub fn migrate(conn: &mut Connection) -> Result<i64, StoreError> {
    assert_migration_list()?;
    if !table_exists(conn, "schema_version")? {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA_VERSION_SQL)?;
        apply_pending(&tx)?;
        tx.commit()?;
        return current_version(conn);
    }
    let current = current_version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(StoreError::SchemaTooNew {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    if current == SCHEMA_VERSION {
        return Ok(current);
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    apply_pending(&tx)?;
    tx.commit()?;
    current_version(conn)
}

pub(crate) fn current_version(conn: &Connection) -> Result<i64, StoreError> {
    if !table_exists(conn, "schema_version")? {
        return Ok(0);
    }
    let version = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |row| row.get(0),
    )?;
    Ok(version)
}

pub(crate) fn applied_migrations(conn: &Connection) -> Result<Vec<AppliedMigration>, StoreError> {
    if !table_exists(conn, "schema_version")? {
        return Ok(Vec::new());
    }
    let mut stmt =
        conn.prepare("SELECT version, name, applied_at FROM schema_version ORDER BY version ASC")?;
    let mut rows = stmt.query([])?;
    let mut applied = Vec::new();
    while let Some(row) = rows.next()? {
        applied.push(AppliedMigration {
            version: row.get(0)?,
            name: row.get(1)?,
            applied_at: row.get(2)?,
        });
    }
    Ok(applied)
}

/// True when `path` is a legacy ADA database this build must not alter.
pub(crate) fn legacy_database(conn: &Connection) -> Result<bool, StoreError> {
    if table_exists(conn, "schema_version")? {
        return Ok(false);
    }
    let user_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if user_version > 0 {
        return Ok(true);
    }
    for name in ["projects", "tasks", "messages", "events", "settings"] {
        if table_exists(conn, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn table_exists(conn: &Connection, name: &str) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn apply_pending(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let current = current_version(tx)?;
    for migration in MIGRATIONS {
        if migration.version <= current {
            continue;
        }
        tx.execute_batch(migration.sql)
            .map_err(|error| StoreError::Migration {
                version: migration.version,
                name: migration.name,
                message: error.to_string(),
            })?;
        tx.execute(
            "INSERT INTO schema_version (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, unix_millis()],
        )?;
    }
    Ok(())
}

fn assert_migration_list() -> Result<(), StoreError> {
    let mut expected = 1i64;
    for migration in MIGRATIONS {
        if migration.version != expected {
            return Err(StoreError::MigrationInvariant);
        }
        expected += 1;
    }
    if MIGRATIONS.is_empty() || SCHEMA_VERSION != expected - 1 {
        return Err(StoreError::MigrationInvariant);
    }
    Ok(())
}

fn unix_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

