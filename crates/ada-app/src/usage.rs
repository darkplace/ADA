//! The spend ledger and the budget gate the legacy `src/main/budget.ts` owns.
//!
//! * The rolling windows come from [`ada_store::UsageRepository::windows`]: 5 hours, 7 days and
//!   the local month, by `updated_at`, without the endpoints that cannot charge an account.
//! * [`spend_summary`] buckets the month by provider and project and lists the most expensive
//!   tasks. An endpoint the catalog marks `billed: false` adds zero cost but still counts as a
//!   task, exactly as the legacy does.
//! * [`budget_block_for_provider`], [`budget_block_for_task`] and [`task_cap`] are the gate before
//!   a turn. The messages are the legacy English strings; there is no i18n in the shell.
//!
//! No network: this is the local ledger. Provider balance probes stay in [`crate::probes`].
use std::time::{SystemTime, UNIX_EPOCH};

use ada_store::{Store, StoreError, UsageWindow};
use chrono::{Datelike, Local, TimeZone};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// First instant of the current local month, as the legacy `monthStart(now)`.
pub fn month_start(now_ms: i64) -> i64 {
    let Some(utc) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms) else {
        return now_ms;
    };
    let local = utc.with_timezone(&Local);
    Local
        .with_ymd_and_hms(local.year(), local.month(), 1, 0, 0, 0)
        .earliest()
        .map_or(now_ms, |start| start.timestamp_millis())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

/// One bucket of the month's spend (`SpendBucket` in the legacy types).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendBucket {
    pub key: String,
    pub label: String,
    pub cost_usd: f64,
    pub tasks: u64,
    /// The cap for this provider, 0 when it has none. Project buckets leave it at 0.
    pub cap_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendTask {
    pub id: String,
    pub request: String,
    pub project: String,
    pub provider: String,
    pub cost_usd: f64,
    pub created_at: i64,
}

/// Multi-account breakdown row for Usage / SpendPanel.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendAccount {
    pub id: String,
    pub provider: String,
    pub account: String,
    pub label: String,
    pub cost_usd: f64,
    pub tasks: u64,
    pub cap_usd: f64,
}

/// The JSON the Usage panel reads (`SpendSummary` in the legacy types).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendSummary {
    pub since: i64,
    pub total_usd: f64,
    pub tasks: u64,
    pub windows: Vec<UsageWindow>,
    pub monthly_cap_usd: f64,
    pub task_cap_usd: f64,
    pub warn_percent: u64,
    pub by_provider: Vec<SpendBucket>,
    pub by_project: Vec<SpendBucket>,
    pub top_tasks: Vec<SpendTask>,
    pub accounts: Vec<SpendAccount>,
    pub quotas: Vec<Value>,
}

/// What the gate refuses, and the numbers that justify it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BudgetScope {
    Monthly,
    Provider,
    Task,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetBlock {
    pub scope: BudgetScope,
    pub spent_usd: f64,
    pub cap_usd: f64,
    /// The provider's label when the scope is `Provider`.
    pub provider: Option<String>,
}

impl BudgetBlock {
    /// The legacy message in English (`main.budget.*`).
    pub fn message(&self) -> String {
        match self.scope {
            BudgetScope::Monthly => format!(
                "The monthly budget is spent ({} of {}). Raise it in Settings or wait for next month.",
                money(self.spent_usd),
                money(self.cap_usd)
            ),
            BudgetScope::Provider => format!(
                "The {} budget is spent ({} of {}). Raise it in Settings.",
                self.provider.as_deref().unwrap_or("provider"),
                money(self.spent_usd),
                money(self.cap_usd)
            ),
            BudgetScope::Task => format!(
                "This task has spent {} of its {} cap. Raise the task budget in Settings or start a new task.",
                money(self.spent_usd),
                money(self.cap_usd)
            ),
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| {
            json!({
                "scope": self.scope,
                "spentUsd": self.spent_usd,
                "capUsd": self.cap_usd,
                "provider": self.provider,
            })
        })
    }
}

impl std::fmt::Display for BudgetBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// `v < 0.01 ? $0.0000 : $0.00`, the legacy `money`.
fn money(value: f64) -> String {
    if value < 0.01 {
        format!("${value:.4}")
    } else {
        format!("${value:.2}")
    }
}

fn number(settings: &Value, key: &str) -> f64 {
    settings
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn provider_cap(settings: &Value, provider: &str) -> f64 {
    settings
        .get("budgetProviderUsd")
        .and_then(Value::as_object)
        .and_then(|map| map.get(provider))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

/// The legacy label for a provider id: the catalog's or the user's own name
/// (`customProviders` and `customProviderName`), then the id.
fn provider_label(provider: &str, settings: &Value) -> String {
    if provider.is_empty() {
        return "No provider".into();
    }
    if let Some(info) = crate::providers::resolve(settings, provider) {
        return info.label;
    }
    provider.into()
}

/// Endpoints that cannot charge an account: the local endpoint and user-defined providers.
fn unbilled(provider: &str) -> bool {
    provider == "local" || provider == "custom" || provider.starts_with("custom:")
}

/// Whether a provider's reported cost counts toward spend.
fn billed(provider: Option<&str>) -> bool {
    provider.is_none_or(|id| !unbilled(id))
}

fn round4(value: f64) -> f64 {
    ada_store::round4(value)
}

/// The ledger at `now`, with the month start the legacy computes from the local clock.
pub fn usage_windows(store: &Store, now: i64) -> Result<Vec<UsageWindow>, StoreError> {
    windows_at(store, now, month_start(now))
}

/// Same windows with an explicit month start, for a fixed clock.
pub fn windows_at(
    store: &Store,
    now: i64,
    month_start: i64,
) -> Result<Vec<UsageWindow>, StoreError> {
    store.usage().windows(now, month_start)
}

/// The current month's spend, its provider and project buckets, and the caps that apply.
pub fn spend_summary(
    store: &Store,
    settings: &Value,
    now: i64,
) -> Result<SpendSummary, StoreError> {
    spend_summary_at(store, settings, now, month_start(now))
}

pub fn spend_summary_at(
    store: &Store,
    settings: &Value,
    now: i64,
    month_start: i64,
) -> Result<SpendSummary, StoreError> {
    let rows = store.usage().spend_rows_since(month_start)?;
    let windows = windows_at(store, now, month_start)?;
    let mut providers: std::collections::BTreeMap<String, SpendBucket> =
        std::collections::BTreeMap::new();
    let mut projects: std::collections::BTreeMap<String, SpendBucket> =
        std::collections::BTreeMap::new();
    let mut total = 0.0_f64;

    for row in &rows {
        let effective = row.effective_provider.as_str();
        let known = ada_llm::find(effective);
        // A local endpoint is not an account that can be charged, whatever cost it reported.
        let cost = if billed(Some(effective)) {
            row.cost_usd
        } else {
            0.0
        };
        total += cost;

        let key = if effective.is_empty() {
            "unassigned".to_owned()
        } else {
            effective.to_owned()
        };
        let bucket = providers.entry(key.clone()).or_insert_with(|| SpendBucket {
            key: key.clone(),
            label: provider_label(effective, settings),
            cost_usd: 0.0,
            tasks: 0,
            cap_usd: if known.is_some() && effective != "custom" {
                provider_cap(settings, effective)
            } else {
                0.0
            },
        });
        bucket.cost_usd += cost;
        bucket.tasks += 1;

        let (key, label) = match row.project_id.as_deref() {
            Some(id) => (id.to_owned(), row.project_name.clone().unwrap_or_default()),
            None => ("none".to_owned(), "No project".to_owned()),
        };
        let bucket = projects.entry(key.clone()).or_insert(SpendBucket {
            key,
            label,
            cost_usd: 0.0,
            tasks: 0,
            cap_usd: 0.0,
        });
        bucket.cost_usd += cost;
        bucket.tasks += 1;
    }

    // A configured cap with no spend still belongs in the panel.
    for preset in ada_llm::catalog() {
        if preset.id == "custom" {
            continue;
        }
        let cap = provider_cap(settings, preset.id);
        if cap > 0.0 && !providers.contains_key(preset.id) {
            providers.insert(
                preset.id.to_owned(),
                SpendBucket {
                    key: preset.id.to_owned(),
                    label: preset.label.to_owned(),
                    cost_usd: 0.0,
                    tasks: 0,
                    cap_usd: cap,
                },
            );
        }
    }

    let mut by_provider: Vec<SpendBucket> = providers.into_values().collect();
    by_provider.sort_by(|a, b| {
        b.cost_usd
            .partial_cmp(&a.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.label.cmp(&b.label))
    });
    let mut by_project: Vec<SpendBucket> = projects.into_values().collect();
    by_project.sort_by(|a, b| {
        b.cost_usd
            .partial_cmp(&a.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.label.cmp(&b.label))
    });

    let mut top_tasks: Vec<SpendTask> = rows
        .iter()
        .filter(|row| row.cost_usd > 0.0)
        .map(|row| SpendTask {
            id: row.id.clone(),
            request: row.request.clone(),
            project: row
                .project_name
                .clone()
                .unwrap_or_else(|| "No project".into()),
            provider: provider_label(&row.effective_provider, settings),
            cost_usd: row.cost_usd,
            created_at: row.created_at,
        })
        .collect();
    top_tasks.sort_by(|a, b| {
        b.cost_usd
            .partial_cmp(&a.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    top_tasks.truncate(8);

    let mut accounts: Vec<SpendAccount> = by_provider
        .iter()
        .map(|bucket| SpendAccount {
            id: format!("{}:default", bucket.key),
            provider: bucket.key.clone(),
            account: "default".into(),
            label: bucket.label.clone(),
            cost_usd: round4(bucket.cost_usd),
            tasks: bucket.tasks,
            cap_usd: bucket.cap_usd,
        })
        .collect();
    // Surface additional named accounts declared in orchestratorChain / specialistChain.
    for chain_key in ["orchestratorChain", "specialistChain"] {
        if let Some(entries) = settings.get(chain_key).and_then(Value::as_array) {
            for entry in entries {
                let provider = entry
                    .get("provider")
                    .or_else(|| entry.get("runtime"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let account = entry
                    .get("account")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if provider.is_empty() || account.is_empty() || account == "default" {
                    continue;
                }
                let id = format!("{provider}:{account}");
                if !accounts.iter().any(|existing| existing.id == id) {
                    accounts.push(SpendAccount {
                        id,
                        provider: provider.to_owned(),
                        account: account.to_owned(),
                        label: format!("{} ({account})", provider_label(provider, settings)),
                        cost_usd: 0.0,
                        tasks: 0,
                        cap_usd: provider_cap(settings, provider),
                    });
                }
            }
        }
    }

    Ok(SpendSummary {
        since: month_start,
        total_usd: round4(total),
        tasks: u64::try_from(rows.len()).unwrap_or(u64::MAX),
        windows,
        monthly_cap_usd: number(settings, "budgetMonthlyUsd"),
        task_cap_usd: number(settings, "budgetTaskUsd"),
        warn_percent: settings
            .get("budgetWarnPercent")
            .and_then(Value::as_u64)
            .unwrap_or(80),
        by_provider,
        by_project,
        top_tasks,
        accounts,
        quotas: Vec::new(),
    })
}

/// Why a new turn for this provider may not start, or `None`. The task cap is separate.
pub fn budget_block_for_provider(
    store: &Store,
    settings: &Value,
    provider: Option<&str>,
    now: i64,
) -> Result<Option<BudgetBlock>, StoreError> {
    budget_block_for_provider_at(store, settings, provider, now, month_start(now))
}

pub fn budget_block_for_provider_at(
    store: &Store,
    settings: &Value,
    provider: Option<&str>,
    now: i64,
    month_start: i64,
) -> Result<Option<BudgetBlock>, StoreError> {
    let summary = spend_summary_at(store, settings, now, month_start)?;
    let monthly = summary.monthly_cap_usd;
    if monthly > 0.0 && summary.total_usd >= monthly {
        return Ok(Some(BudgetBlock {
            scope: BudgetScope::Monthly,
            spent_usd: summary.total_usd,
            cap_usd: monthly,
            provider: None,
        }));
    }
    if let Some(id) = provider
        && id != "custom"
        && ada_llm::find(id).is_some()
    {
        let cap = provider_cap(settings, id);
        if cap > 0.0 {
            let spent = summary
                .by_provider
                .iter()
                .find(|bucket| bucket.key == id)
                .map_or(0.0, |bucket| bucket.cost_usd);
            if spent >= cap {
                return Ok(Some(BudgetBlock {
                    scope: BudgetScope::Provider,
                    spent_usd: spent,
                    cap_usd: cap,
                    provider: Some(provider_label(id, settings)),
                }));
            }
        }
    }
    Ok(None)
}

/// The provider for a task: its own choice, then its project's, then Settings.
pub fn provider_for_task(
    store: &Store,
    settings: &Value,
    task_id: &str,
) -> Result<Option<String>, StoreError> {
    let Some(spend) = store.usage().task_spend(task_id)? else {
        return Ok(None);
    };
    Ok(spend.task_provider.or(spend.project_provider).or_else(|| {
        settings
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }))
}

/// The task's own cap, when it has already spent more than Settings allows.
pub fn task_cap(
    store: &Store,
    settings: &Value,
    task_id: &str,
) -> Result<Option<BudgetBlock>, StoreError> {
    let cap = number(settings, "budgetTaskUsd");
    let Some(spend) = store.usage().task_spend(task_id)? else {
        return Ok(None);
    };
    task_cap_with(store, settings, task_id, spend.cost_usd, cap)
}

/// The same cap after adding `extra_cost` to the task's stored spend (a running turn).
pub fn task_cap_projected(
    store: &Store,
    settings: &Value,
    task_id: &str,
    extra_cost: f64,
) -> Result<Option<BudgetBlock>, StoreError> {
    let cap = number(settings, "budgetTaskUsd");
    let Some(spend) = store.usage().task_spend(task_id)? else {
        return Ok(None);
    };
    task_cap_with(store, settings, task_id, spend.cost_usd + extra_cost, cap)
}

/// The same cap against a projected cost (a turn that has just crossed it).
pub fn task_cap_with(
    store: &Store,
    settings: &Value,
    task_id: &str,
    cost: f64,
    cap: f64,
) -> Result<Option<BudgetBlock>, StoreError> {
    if cap <= 0.0 {
        return Ok(None);
    }
    // A task on a local endpoint never spends money, so no task cap can hold it.
    if !billed(provider_for_task(store, settings, task_id)?.as_deref()) {
        return Ok(None);
    }
    Ok((cost >= cap).then_some(BudgetBlock {
        scope: BudgetScope::Task,
        spent_usd: cost,
        cap_usd: cap,
        provider: None,
    }))
}

/// The gate before a new task, message, continuation or retry.
pub fn budget_block_for_task(
    store: &Store,
    settings: &Value,
    task_id: &str,
    now: i64,
) -> Result<Option<BudgetBlock>, StoreError> {
    let provider = provider_for_task(store, settings, task_id)?;
    if let Some(block) = budget_block_for_provider(store, settings, provider.as_deref(), now)? {
        return Ok(Some(block));
    }
    task_cap(store, settings, task_id)
}

/// The stored `app.settings` over the legacy defaults. Budget fields absent from a handedited
/// document take the same values the Settings page shows.
pub fn stored_settings(store: &Store) -> Result<Value, StoreError> {
    let Some(text) = store.settings().get(crate::settings::SETTINGS_KEY)? else {
        return Ok(crate::settings::defaults());
    };
    match serde_json::from_str::<Map<String, Value>>(&text) {
        Ok(document) => Ok(Value::Object(crate::settings::merge(document))),
        Err(_) => Ok(crate::settings::defaults()),
    }
}

/// The ledger for `ada.usage.probe`, or `None` when there is no database or the read failed.
pub fn probe(store: Option<&Store>, settings: &Value, now: i64) -> Option<Value> {
    let summary = spend_summary(store?, settings, now).ok()?;
    serde_json::to_value(summary).ok()
}

/// Escapes one CSV field per RFC 4180 (quotes fields carrying `,`, `"`, `\n`, `\r`, or leading
/// formula characters to keep spreadsheet exports safe).
pub fn csv_escape(cell: &str) -> String {
    let safe = if cell.starts_with(['=', '+', '-', '@']) {
        format!("'{cell}")
    } else {
        cell.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// Formats explicit JSON row objects (e.g. from the Usage UI) into CSV.
pub fn format_rows_csv(rows: &[Value]) -> String {
    let mut keys: Vec<String> = Vec::new();
    for row in rows {
        if let Some(obj) = row.as_object() {
            for k in obj.keys() {
                if !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
        }
    }
    if keys.is_empty() {
        return String::new();
    }
    let mut lines = Vec::with_capacity(rows.len() + 1);
    lines.push(keys.iter().map(|k| csv_escape(k)).collect::<Vec<_>>().join(","));
    for row in rows {
        let Some(obj) = row.as_object() else { continue };
        let cols: Vec<String> = keys
            .iter()
            .map(|k| match obj.get(k) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => csv_escape(s),
                Some(Value::Number(n)) => csv_escape(&n.to_string()),
                Some(Value::Bool(b)) => b.to_string(),
                Some(other) => csv_escape(&other.to_string()),
            })
            .collect();
        lines.push(cols.join(","));
    }
    lines.join("\n")
}

/// Formats a [`SpendSummary`] into CSV for the requested scope (`"accounts"`, `"providers"`,
/// `"projects"`, `"tasks"`, or `"all"`).
pub fn format_summary_csv(summary: &SpendSummary, scope: &str) -> String {
    match scope {
        "accounts" => {
            let mut lines = vec!["id,provider,account,label,costUsd,tasks,capUsd".to_owned()];
            for a in &summary.accounts {
                lines.push(
                    [
                        csv_escape(&a.id),
                        csv_escape(&a.provider),
                        csv_escape(&a.account),
                        csv_escape(&a.label),
                        format!("{:.4}", a.cost_usd),
                        a.tasks.to_string(),
                        format!("{:.4}", a.cap_usd),
                    ]
                    .join(","),
                );
            }
            lines.join("\n")
        }
        "providers" => {
            let mut lines = vec!["provider,label,costUsd,tasks,capUsd".to_owned()];
            for b in &summary.by_provider {
                lines.push(
                    [
                        csv_escape(&b.key),
                        csv_escape(&b.label),
                        format!("{:.4}", b.cost_usd),
                        b.tasks.to_string(),
                        format!("{:.4}", b.cap_usd),
                    ]
                    .join(","),
                );
            }
            lines.join("\n")
        }
        "projects" => {
            let mut lines = vec!["projectId,project,costUsd,tasks".to_owned()];
            for b in &summary.by_project {
                lines.push(
                    [
                        csv_escape(&b.key),
                        csv_escape(&b.label),
                        format!("{:.4}", b.cost_usd),
                        b.tasks.to_string(),
                    ]
                    .join(","),
                );
            }
            lines.join("\n")
        }
        _ => {
            let mut lines = vec!["scope,key,label,provider,costUsd,tasks,createdAt".to_owned()];
            for b in &summary.by_provider {
                lines.push(
                    [
                        "provider".into(),
                        csv_escape(&b.key),
                        csv_escape(&b.label),
                        csv_escape(&b.key),
                        format!("{:.4}", b.cost_usd),
                        b.tasks.to_string(),
                        String::new(),
                    ]
                    .join(","),
                );
            }
            for a in &summary.accounts {
                lines.push(
                    [
                        "account".into(),
                        csv_escape(&a.id),
                        csv_escape(&a.label),
                        csv_escape(&a.provider),
                        format!("{:.4}", a.cost_usd),
                        a.tasks.to_string(),
                        String::new(),
                    ]
                    .join(","),
                );
            }
            for t in &summary.top_tasks {
                lines.push(
                    [
                        "task".into(),
                        csv_escape(&t.id),
                        csv_escape(&t.request),
                        csv_escape(&t.provider),
                        format!("{:.4}", t.cost_usd),
                        "1".into(),
                        t.created_at.to_string(),
                    ]
                    .join(","),
                );
            }
            lines.join("\n")
        }
    }
}


