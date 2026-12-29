//! Plain product preferences only. Credentials belong in the OS keyring.
use rusqlite::{Connection, OptionalExtension, params};

use crate::StoreError;

pub const DEFAULT_PROVIDER_KEY: &str = "provider.default";
pub const DEFAULT_MODEL_KEY: &str = "model.default";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub updated_at: i64,
}

pub struct SettingsRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl SettingsRepository<'_> {
    pub fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set(&self, key: &str, value: &str, updated_at: i64) -> Result<(), StoreError> {
        self.set_many(&[(key, value)], updated_at)
    }

    /// A preference pair must never be observed partially updated.
    pub fn set_many(&self, values: &[(&str, &str)], updated_at: i64) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        for (key, value) in values {
            tx.execute("INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, value, updated_at])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Setting>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT key, value, updated_at FROM settings ORDER BY key")?;
        let rows = statement.query_map([], |row| {
            Ok(Setting {
                key: row.get(0)?,
                value: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete(&self, key: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?
            > 0)
    }
}

