//! Prompt-quality metrics: one common schema for pipeline, Builder and specialist rounds/checks,
//! persisted per run/project and exposed through the snapshot and the stable `quality.metrics`
//! command.
//!
//! Contract (JSON, camelCase):
//!
//! ```json
//! {
//!   "source": "pipeline" | "builder" | "specialist",
//!   "runId": "…", "taskId": "…"?, "projectId": "…"?,
//!   "round": 0, "attempt": 1,
//!   "passed": false,
//!   "score": 0.5, "threshold": 1.0,
//!   "claims": { "total": 2, "passed": 1, "failed": 1 },
//!   "unknowns": 1,
//!   "corrections": 0, "repairs": 0,
//!   "rejected": true, "rejectionReason": "why",
//!   "stopReason": "Refinement limit reached…"?, "errorKind": "checks-failed"?,
//!   "contractFailures": 0, "unverifiedEvidence": 0,
//!   "timestamp": 1760000000000,
//!   "phase": "verify"?, "checkKind": "smoke"?
//! }
//! ```
//!
//! - `pipeline` metrics come from the existing `AcceptanceReport` of each phase round (the same
//!   report persisted under `.ada/pipeline/<run>/<phase>/round-N.json`); nothing re-runs checks.
//! - `builder` metrics come from the existing round report of `builder/runs/checks.rs`
//!   (`<workspace>/.ada-runs/<run>/round-N.json`).
//! - `specialist` metrics are derived from the existing events `specialist.repair`,
//!   `contract.failed` and `specialist.report` (`checked=false`, `validationErrors`, evidence
//!   rows with `checked=false`). `specialist.reject` is not invented: a rejected report is the
//!   `specialist.report` row with `passed=false`/`rejected=true`.
//! - `claims` counts structured pipeline/Builder claims; for a specialist report the Evidence
//!   rows are counted in `unverifiedEvidence` when `checked=false`.
//! - `corrections` is the number of earlier correction/refinement rounds before the metric's
//!   round; `repairs` counts contract-repair attempts (`1` on `specialist.repair`).
//!
//! Persistence is the `quality_metrics` table (migration 17) with one row per deterministic key,
//! so re-recording the same pipeline/Builder round updates its row instead of duplicating it.
//! Aggregation (`QualitySummary`) is computed from those rows. The snapshot exposes it as
//! `snapshot.quality` with `{ "schema": 1, "totals": {…}, "runs": [{ "runId", …, "totals": {…},
//! "metrics": [QualityMetric…] }] }`. The `quality.metrics` command accepts `{ "projectId"?,
//! "limit"? }` and answers with the same event name and summary shape (plus `projectId` when
//! filtered); a malformed post answers `{ "schema": 1, "error": { "code": "rejected",
//! "message": "…" } }`. Existing snapshot keys and events are unchanged.
use std::collections::BTreeMap;

use ada_store::{QualityRecord, Store, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pipeline::AcceptanceReport;

/// Stable command/event name for on-demand queries.
pub const COMMAND: &str = "quality.metrics";
pub const EVENT: &str = "quality.metrics";
/// Schema version of the summary payload exposed by the snapshot and the command.
pub const SCHEMA_VERSION: u32 = 1;
/// Rows read by the snapshot summary when no `limit` is requested.
pub const DEFAULT_LIMIT: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QualitySource {
    Pipeline,
    Builder,
    Specialist,
}

impl QualitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pipeline => "pipeline",
            Self::Builder => "builder",
            Self::Specialist => "specialist",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimCounts {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
}

/// One metric row for a pipeline/Builder round or a specialist check event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityMetric {
    pub source: QualitySource,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Zero-based round/attempt index (pipeline/Builder artifacts number rounds from 0).
    pub round: u32,
    /// One-based attempt number (`round + 1`).
    pub attempt: u32,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    pub claims: ClaimCounts,
    #[serde(default)]
    pub unknowns: u32,
    #[serde(default)]
    pub corrections: u32,
    #[serde(default)]
    pub repairs: u32,
    #[serde(default)]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default)]
    pub contract_failures: u32,
    #[serde(default)]
    pub unverified_evidence: u32,
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_kind: Option<String>,
}

fn reason_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Some(Value::Array(items)) => {
            let joined: Vec<&str> = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .collect();
            (!joined.is_empty()).then(|| joined.join("; "))
        }
        _ => None,
    }
}

impl QualityMetric {
    /// Converts an existing pipeline/Builder `AcceptanceReport` into a metric without running any
    /// check again. `source` is `Pipeline` or `Builder` depending on the flow that produced it.
    pub fn from_acceptance_report(
        source: QualitySource,
        project_id: Option<&str>,
        task_id: Option<&str>,
        report: &AcceptanceReport,
        timestamp: i64,
    ) -> Self {
        let total = u32::try_from(report.claims.len()).unwrap_or(u32::MAX);
        let passed = u32::try_from(report.claims.iter().filter(|claim| claim.passed).count())
            .unwrap_or(u32::MAX);
        let failed = total.saturating_sub(passed);
        let check_kind = report
            .checks
            .iter()
            .find(|check| !check.passed)
            .or_else(|| report.checks.first())
            .map(|check| check.kind.label().to_owned());
        let round = u32::from(report.round);
        let rejected = !report.passed;
        let rejection_reason = if rejected {
            report.stop_reason.clone().or_else(|| {
                report
                    .claims
                    .iter()
                    .find(|claim| !claim.passed)
                    .map(|claim| format!("Failed claim [{}]: {}", claim.id, claim.text))
                    .or_else(|| {
                        report
                            .checks
                            .iter()
                            .find(|check| !check.passed)
                            .and_then(|check| check.error.clone())
                    })
            })
        } else {
            None
        };
        let error_kind = if report.passed {
            None
        } else if !report.refinable {
            Some("non-refinable".into())
        } else if report.stop_reason.is_some() {
            Some("max-rounds".into())
        } else {
            Some("checks-failed".into())
        };
        Self {
            source,
            run_id: report.run_id.clone(),
            task_id: task_id.map(str::to_owned),
            project_id: project_id.map(str::to_owned),
            round,
            attempt: round.saturating_add(1),
            passed: report.passed,
            score: Some(report.score),
            threshold: Some(report.threshold),
            claims: ClaimCounts {
                total,
                passed,
                failed,
            },
            unknowns: u32::try_from(report.unknowns.len()).unwrap_or(u32::MAX),
            corrections: round,
            repairs: 0,
            rejected,
            rejection_reason,
            stop_reason: report.stop_reason.clone(),
            error_kind,
            contract_failures: 0,
            unverified_evidence: 0,
            timestamp,
            phase: Some(report.phase.clone()),
            check_kind,
        }
    }

    /// A failed `specialist.report`/`contract.failed` check with its reason and evidence count.
    fn specialist_base(
        kind: &str,
        payload: &Value,
        project_id: Option<&str>,
        task_id: Option<&str>,
        timestamp: i64,
    ) -> Self {
        let call_id = payload
            .get("callId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty());
        Self {
            source: QualitySource::Specialist,
            run_id: call_id.unwrap_or("specialist").to_owned(),
            task_id: task_id.map(str::to_owned),
            project_id: project_id.map(str::to_owned),
            round: 0,
            attempt: payload
                .get("attempt")
                .and_then(Value::as_u64)
                .and_then(|attempt| u32::try_from(attempt).ok())
                .filter(|attempt| *attempt > 0)
                .unwrap_or(1),
            passed: false,
            score: None,
            threshold: None,
            claims: ClaimCounts::default(),
            unknowns: 0,
            corrections: 0,
            repairs: 0,
            rejected: false,
            rejection_reason: None,
            stop_reason: None,
            error_kind: None,
            contract_failures: 0,
            unverified_evidence: 0,
            timestamp,
            phase: Some("delegation".into()),
            check_kind: Some(kind.to_owned()),
        }
    }
}

/// Converts one stored specialist event payload into a metric, or `None` for events that are not
/// quality observations. Handles `specialist.repair`, `contract.failed` and `specialist.report`
/// (including `checked=false`, `validationErrors` and unchecked Evidence rows).
pub fn metric_from_specialist_event(
    kind: &str,
    payload: &Value,
    project_id: Option<&str>,
    task_id: Option<&str>,
    timestamp: i64,
) -> Option<QualityMetric> {
    match kind {
        "specialist.repair" => {
            let mut metric = QualityMetric::specialist_base(
                "repair",
                payload,
                project_id,
                task_id,
                timestamp,
            );
            metric.repairs = 1;
            metric.corrections = 1;
            metric.rejection_reason = reason_text(payload.get("errors"));
            metric.stop_reason = Some("contract-repair".into());
            metric.error_kind = Some("contract-validation".into());
            Some(metric)
        }
        "contract.failed" => {
            let mut metric = QualityMetric::specialist_base(
                "contract",
                payload,
                project_id,
                task_id,
                timestamp,
            );
            metric.passed = false;
            metric.rejected = true;
            metric.contract_failures = 1;
            metric.rejection_reason = reason_text(payload.get("reason"))
                .or_else(|| reason_text(payload.get("error")))
                .or_else(|| reason_text(payload.get("problems")));
            metric.stop_reason = Some("contract-failed".into());
            metric.error_kind = Some("contract-validation".into());
            Some(metric)
        }
        "specialist.report" => {
            let mut metric = QualityMetric::specialist_base(
                "report",
                payload,
                project_id,
                task_id,
                timestamp,
            );
            let validation_errors = payload
                .get("validationErrors")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let evidence = payload
                .get("evidence")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let unverified = evidence
                .iter()
                .filter(|row| row.get("checked").and_then(Value::as_bool) == Some(false))
                .count();
            let checked = payload
                .get("checked")
                .and_then(Value::as_bool)
                .unwrap_or(validation_errors == 0 && unverified == 0);
            metric.passed = checked && validation_errors == 0;
            metric.rejected = !metric.passed;
            metric.unverified_evidence = u32::try_from(unverified).unwrap_or(u32::MAX);
            metric.rejection_reason = reason_text(payload.get("reason"))
                .or_else(|| reason_text(payload.get("validationErrors")))
                .or_else(|| (!metric.passed).then(|| "report failed contract/evidence validation".into()));
            metric.stop_reason = (!metric.passed).then(|| "contract-failed".into());
            metric.error_kind = (!metric.passed).then(|| "contract-validation".into());
            Some(metric)
        }
        _ => None,
    }
}

/// Deterministic storage key for one metric. Pipeline/Builder rounds are stable across
/// re-recordings; specialist rows are per stored event id (see the chat emitter).
pub fn metric_key(metric: &QualityMetric) -> String {
    match metric.source {
        QualitySource::Pipeline | QualitySource::Builder => format!(
            "{}:{}:{}:{}:{}:{}",
            metric.source.as_str(),
            metric.project_id.as_deref().unwrap_or("-"),
            metric.run_id,
            metric.phase.as_deref().unwrap_or("-"),
            metric.round,
            metric.attempt,
        ),
        QualitySource::Specialist => format!(
            "specialist:{}:{}:{}:{}",
            metric.project_id.as_deref().unwrap_or("-"),
            metric.run_id,
            metric.check_kind.as_deref().unwrap_or("-"),
            metric.timestamp,
        ),
    }
}

/// Inserts or updates one metric row under an explicit deterministic key.
pub fn record_with_key(
    store: &Store,
    key: &str,
    metric: &QualityMetric,
) -> Result<(), StoreError> {
    let record = QualityRecord {
        key: key.to_owned(),
        project_id: metric.project_id.clone(),
        run_id: metric.run_id.clone(),
        task_id: metric.task_id.clone(),
        source: metric.source.as_str().to_owned(),
        recorded_at: metric.timestamp,
        body: serde_json::to_value(metric)?,
    };
    store.quality().put(&record)
}

/// Records a metric using [`metric_key`].
pub fn record(store: &Store, metric: &QualityMetric) -> Result<(), StoreError> {
    record_with_key(store, &metric_key(metric), metric)
}

/// Converts and records an `AcceptanceReport` from the pipeline or Builder flow.
pub fn record_acceptance_report(
    store: &Store,
    source: QualitySource,
    project_id: Option<&str>,
    task_id: Option<&str>,
    report: &AcceptanceReport,
    timestamp: i64,
) -> Result<(), StoreError> {
    let metric = QualityMetric::from_acceptance_report(
        source,
        project_id,
        task_id,
        report,
        timestamp,
    );
    record(store, &metric)
}

/// Totals and rates over a set of metric entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityTotals {
    pub rounds: u64,
    pub passed_rounds: u64,
    pub failed_rounds: u64,
    pub rejected: u64,
    pub claims_total: u64,
    pub claims_passed: u64,
    pub claims_failed: u64,
    pub unknowns: u64,
    pub corrections: u64,
    pub repairs: u64,
    pub contract_failures: u64,
    pub unverified_evidence: u64,
    pub pass_rate: Option<f64>,
    pub claim_pass_rate: Option<f64>,
    pub rejection_rate: Option<f64>,
}

fn rate(part: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| (part as f64 / total as f64 * 10_000.0).round() / 10_000.0)
}

impl QualityTotals {
    fn add(&mut self, metric: &QualityMetric) {
        self.rounds += 1;
        if metric.passed {
            self.passed_rounds += 1;
        } else {
            self.failed_rounds += 1;
        }
        if metric.rejected {
            self.rejected += 1;
        }
        self.claims_total += u64::from(metric.claims.total);
        self.claims_passed += u64::from(metric.claims.passed);
        self.claims_failed += u64::from(metric.claims.failed);
        self.unknowns += u64::from(metric.unknowns);
        self.corrections += u64::from(metric.corrections);
        self.repairs += u64::from(metric.repairs);
        self.contract_failures += u64::from(metric.contract_failures);
        self.unverified_evidence += u64::from(metric.unverified_evidence);
    }

    fn finish(&mut self) {
        self.pass_rate = rate(self.passed_rounds, self.rounds);
        self.claim_pass_rate = rate(self.claims_passed, self.claims_total);
        self.rejection_rate = rate(self.rejected, self.rounds);
    }
}

/// Aggregated detail for one run (grouped by project and run id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityRunSummary {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub sources: Vec<QualitySource>,
    pub totals: QualityTotals,
    pub metrics: Vec<QualityMetric>,
}

/// Comparable quality summary: totals/rates plus per-run detail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualitySummary {
    pub schema: u32,
    pub totals: QualityTotals,
    pub runs: Vec<QualityRunSummary>,
}

impl QualitySummary {
    pub fn empty() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            totals: QualityTotals::default(),
            runs: Vec::new(),
        }
    }
}

/// Aggregates metrics in recording order. Runs are ordered by `(project, runId)` so the same
/// baseline file is byte-comparable between maps of the same metrics.
pub fn summarize(metrics: &[QualityMetric]) -> QualitySummary {
    let mut totals = QualityTotals::default();
    let mut runs: BTreeMap<(Option<String>, String), QualityRunSummary> = BTreeMap::new();
    for metric in metrics {
        totals.add(metric);
        let key = (metric.project_id.clone(), metric.run_id.clone());
        let entry = runs.entry(key).or_insert_with(|| QualityRunSummary {
            run_id: metric.run_id.clone(),
            project_id: metric.project_id.clone(),
            task_id: metric.task_id.clone(),
            sources: Vec::new(),
            totals: QualityTotals::default(),
            metrics: Vec::new(),
        });
        if entry.task_id.is_none() && metric.task_id.is_some() {
            entry.task_id = metric.task_id.clone();
        }
        if !entry.sources.contains(&metric.source) {
            entry.sources.push(metric.source);
        }
        entry.totals.add(metric);
        entry.metrics.push(metric.clone());
    }
    totals.finish();
    let mut run_list: Vec<QualityRunSummary> = runs.into_values().collect();
    for run in &mut run_list {
        run.totals.finish();
    }
    QualitySummary {
        schema: SCHEMA_VERSION,
        totals,
        runs: run_list,
    }
}

fn summarize_records(records: &[QualityRecord]) -> QualitySummary {
    let metrics: Vec<QualityMetric> = records
        .iter()
        .filter_map(|record| match serde_json::from_value::<QualityMetric>(record.body.clone()) {
            Ok(metric) => Some(metric),
            Err(error) => {
                eprintln!("ADA: skipping unreadable quality metric {}: {error}", record.key);
                None
            }
        })
        .collect();
    summarize(&metrics)
}

/// Snapshot value for `snapshot.quality`. An unavailable/empty store yields an explicit empty
/// summary (zero totals, no runs), never invented data.
pub fn snapshot(store: Option<&Store>) -> Value {
    let summary = match store {
        Some(store) => match store.quality().list(None, DEFAULT_LIMIT) {
            Ok(records) => summarize_records(&records),
            Err(error) => {
                eprintln!("ADA: could not read quality metrics: {error}");
                QualitySummary::empty()
            }
        },
        None => QualitySummary::empty(),
    };
    serde_json::to_value(summary).unwrap_or_else(|_| {
        json!({ "schema": SCHEMA_VERSION, "totals": QualityTotals::default(), "runs": [] })
    })
}

/// Handles the `quality.metrics` post: `{ projectId?, limit? }`. Returns the same summary shape as
/// `snapshot.quality`; when filtered, `projectId` is echoed on the reply.
pub fn metrics_event(store: &Store, data: &Value) -> Result<Value, String> {
    let project_id = match data.get("projectId") {
        None | Some(Value::Null) => None,
        Some(Value::String(project)) if project.trim().is_empty() => None,
        Some(Value::String(project)) => Some(project.trim().to_owned()),
        Some(_) => return Err("projectId must be a non-empty string".into()),
    };
    let limit = match data.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n.clamp(1, 20_000)).ok())
            .ok_or("limit must be a whole number")?,
    };
    let records = store
        .quality()
        .list(project_id.as_deref(), limit)
        .map_err(|error| format!("cannot read quality metrics: {error}"))?;
    let summary = summarize_records(&records);
    let mut value = serde_json::to_value(summary)
        .map_err(|error| format!("cannot serialize quality metrics: {error}"))?;
    if let (Some(project), Some(object)) = (project_id, value.as_object_mut()) {
        object.insert("projectId".into(), json!(project));
    }
    Ok(value)
}

