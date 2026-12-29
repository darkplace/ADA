//! The local spend ledger the legacy `src/main/budget.ts` reads.
//!
//! Two readings, ported field for field:
//!
//! * [`UsageRepository::windows`] — tasks whose `updated_at` is inside 5 hours, 7 days and the
//!   month, excluding the endpoints that cannot charge an account (`local` and user-defined
//!   `custom:*` providers).
//!   It sums `cost_usd`, `tokens_in` and `tokens_out` and counts rows.
//! * [`UsageRepository::spend_rows_since`] — the month's tasks for the totals and buckets, with the
//!   effective provider (the task's own, else its project's) and the project name.
//!
//! No policy lives here: provider labels, billed endpoints and the caps in Settings belong to the
//! app crate, which reads these rows.
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::StoreError;

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 24 * HOUR_MS;
pub const WEEK_MS: i64 = 7 * DAY_MS;

/// The three windows the quotas use, in the legacy order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UsageWindowKey {
    #[serde(rename = "5h")]
    FiveHours,
    #[serde(rename = "week")]
    Week,
    #[serde(rename = "month")]
    Month,
}

impl UsageWindowKey {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FiveHours => "5h",
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}

/// One window of the ledger (`UsageWindow` in the legacy types).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub key: UsageWindowKey,
    pub since: i64,
    pub cost_usd: f64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tasks: u64,
}

/// One task of the current month, as the gate and the panel buckets read it.
#[derive(Debug, Clone, PartialEq)]
pub struct SpendRow {
    pub id: String,
    pub request: String,
    pub project_id: Option<String>,
    /// The task's own provider, empty when it inherits its project's (`t.provider` in the legacy).
    pub provider: String,
    /// The cost the provider reported, before the billed check.
    pub cost_usd: f64,
    pub created_at: i64,
    /// `COALESCE(NULLIF(t.provider, ''), p.provider, '')`.
    pub effective_provider: String,
    pub project_name: Option<String>,
}

/// The columns the task cap reads.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSpend {
    pub cost_usd: f64,
    pub task_provider: Option<String>,
    pub project_provider: Option<String>,
}

pub struct UsageRepository<'a> {
    pub(crate) conn: &'a Connection,
}

impl UsageRepository<'_> {
    /// The three windows at `now`. `month_start` is the first instant of the current local month,
    /// computed by the caller exactly as the legacy `monthStart(now)` does.
    pub fn windows(&self, now: i64, month_start: i64) -> Result<Vec<UsageWindow>, StoreError> {
        Ok(vec![
            self.window(UsageWindowKey::FiveHours, now - 5 * HOUR_MS)?,
            self.window(UsageWindowKey::Week, now - WEEK_MS)?,
            self.window(UsageWindowKey::Month, month_start)?,
        ])
    }

    fn window(&self, key: UsageWindowKey, since: i64) -> Result<UsageWindow, StoreError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) AS tasks, COALESCE(SUM(cost_usd), 0) AS cost, \
                        COALESCE(SUM(tokens_in), 0) AS tokens_in, \
                        COALESCE(SUM(tokens_out), 0) AS tokens_out \
                   FROM tasks \
                  WHERE updated_at >= ?1 \
                    AND COALESCE(provider_id, '') != 'local' \
                    AND COALESCE(provider_id, '') NOT LIKE 'custom:%'",
                params![since],
                |row| {
                    let tasks: i64 = row.get(0)?;
                    let cost: f64 = row.get(1)?;
                    let tokens_in: i64 = row.get(2)?;
                    let tokens_out: i64 = row.get(3)?;
                    Ok(UsageWindow {
                        key,
                        since,
                        cost_usd: round4(cost),
                        tokens_in: u64::try_from(tokens_in).unwrap_or(0),
                        tokens_out: u64::try_from(tokens_out).unwrap_or(0),
                        tasks: u64::try_from(tasks).unwrap_or(0),
                    })
                },
            )
            .map_err(StoreError::from)
    }

    /// The month's tasks, newest first, as the legacy `rowsSince(monthStart)`.
    pub fn spend_rows_since(&self, since: i64) -> Result<Vec<SpendRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.request, t.project_id, t.provider_id, t.cost_usd, t.created_at, \
                    COALESCE(NULLIF(t.provider_id, ''), p.provider_id, '') AS effective_provider, \
                    p.name AS project_name \
               FROM tasks t LEFT JOIN projects p ON p.id = t.project_id \
              WHERE t.created_at >= ?1 \
              ORDER BY t.created_at DESC",
        )?;
        let mut rows = stmt.query(params![since])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let cost: f64 = row.get(4)?;
            out.push(SpendRow {
                id: row.get(0)?,
                request: row.get(1)?,
                project_id: row.get(2)?,
                provider: row.get(3)?,
                cost_usd: if cost.is_finite() { cost } else { 0.0 },
                created_at: row.get(5)?,
                effective_provider: row.get(6)?,
                project_name: row.get(7)?,
            });
        }
        Ok(out)
    }

    /// The cost and provider columns of one task, or `None` when it does not exist.
    pub fn task_spend(&self, id: &str) -> Result<Option<TaskSpend>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.cost_usd, t.provider_id, p.provider_id \
               FROM tasks t LEFT JOIN projects p ON p.id = t.project_id \
              WHERE t.id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let cost: f64 = row.get(0)?;
        let task_provider: String = row.get(1)?;
        let project_provider: String = row.get(2)?;
        Ok(Some(TaskSpend {
            cost_usd: if cost.is_finite() { cost } else { 0.0 },
            task_provider: nonempty(task_provider),
            project_provider: nonempty(project_provider),
        }))
    }
}

fn nonempty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

/// The legacy `Number(value.toFixed(4))`: four decimals, no negative zero.
pub fn round4(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

