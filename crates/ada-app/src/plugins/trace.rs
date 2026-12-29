//! `ADA_TRACE` (and legacy `HFR_TRACE`) structured trace ring and `plugins.trace.list`
//! (wave 4, slice 1.4).
//!
//! Plugins emit one-line JSON traces on stderr prefixed with `ADA_TRACE ` (or `HFR_TRACE `).
//! [`record`] parses each line, stores it in a bounded in-memory ring (`MAX_ENTRIES = 500`), and
//! pushes a `plugins.trace` host event to the views when an emitter is attached.
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::wave4::{Ctx, Emit, cap, now_ms, spawn};

pub const LIST: &str = "plugins.trace.list";
pub const EVENT: &str = "plugins.trace";
pub const COMMANDS: [&str; 1] = [LIST];

/// Maximum trace entries retained in memory across all plugins.
pub const MAX_ENTRIES: usize = 500;
const MAX_MESSAGE_CHARS: usize = 2_000;

/// One structured trace entry matching `PluginTraceEntry` in `views/types.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub plugin_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub event: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    pub ts: i64,
}

fn ring() -> &'static Mutex<VecDeque<TraceEntry>> {
    static RING: OnceLock<Mutex<VecDeque<TraceEntry>>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(64)))
}

fn emitter_slot() -> &'static Mutex<Option<Emit>> {
    static EMITTER: OnceLock<Mutex<Option<Emit>>> = OnceLock::new();
    EMITTER.get_or_init(|| Mutex::new(None))
}

/// Registers the host event emitter so live `ADA_TRACE` lines stream to `TracePanel`.
pub fn set_emitter(emit: Option<Emit>) {
    if let Ok(mut slot) = emitter_slot().lock() {
        *slot = emit;
    }
}

/// Parses one `ADA_TRACE <json>` (or legacy `HFR_TRACE <json>`) line. Returns `None` for ordinary
/// log lines or malformed JSON.
pub fn parse_line(plugin_id: &str, line: &str, default_task_id: Option<&str>) -> Option<TraceEntry> {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix("ADA_TRACE ")
        .or_else(|| trimmed.strip_prefix("HFR_TRACE "))?;
    let raw: Value = serde_json::from_str(rest.trim()).ok()?;
    let obj = raw.as_object()?;

    let event = obj
        .get("event")
        .or_else(|| obj.get("kind"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();

    let message = obj
        .get("message")
        .or_else(|| obj.get("summary"))
        .or_else(|| obj.get("detail"))
        .or_else(|| obj.get("step"))
        .and_then(Value::as_str)
        .map(|s| cap(s.trim(), MAX_MESSAGE_CHARS))
        .unwrap_or_else(|| {
            obj.get("run")
                .and_then(Value::as_str)
                .map(|run| format!("{event} ({run})"))
                .unwrap_or_else(|| event.clone())
        });

    let level = obj
        .get("level")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let task_id = obj
        .get("taskId")
        .or_else(|| obj.get("task_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| default_task_id.map(str::to_owned));

    let ts = obj
        .get("ts")
        .or_else(|| obj.get("at"))
        .and_then(Value::as_i64)
        .filter(|&n| n > 0)
        .unwrap_or_else(now_ms);

    let data = obj.get("data").cloned().or_else(|| {
        // Preserve extra structured fields (such as legacy `run`, `tool`, `durationMs`) in `data`.
        let mut extra = serde_json::Map::new();
        for (k, v) in obj {
            if !matches!(
                k.as_str(),
                "event" | "kind" | "message" | "summary" | "level" | "taskId" | "task_id" | "ts" | "at" | "pluginId"
            ) {
                extra.insert(k.clone(), v.clone());
            }
        }
        (!extra.is_empty()).then_some(Value::Object(extra))
    });

    Some(TraceEntry {
        task_id,
        plugin_id: obj
            .get("pluginId")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(plugin_id)
            .to_owned(),
        level,
        event: cap(&event, 120),
        message,
        data,
        ts,
    })
}

/// Pushes an entry into a ring buffer, evicting the oldest entry past `MAX_ENTRIES`.
pub fn push_into(buf: &mut VecDeque<TraceEntry>, entry: TraceEntry) {
    if buf.len() >= MAX_ENTRIES {
        buf.pop_front();
    }
    buf.push_back(entry);
}

/// Parses `line`; if it is an `ADA_TRACE`/`HFR_TRACE` record, stores it in the ring and emits
/// `plugins.trace` to the views. Returns `true` when the line was a valid trace.
pub fn record(plugin_id: &str, line: &str, task_id: Option<&str>) -> bool {
    let Some(entry) = parse_line(plugin_id, line, task_id) else {
        return false;
    };
    let payload = serde_json::to_value(&entry).unwrap_or_else(|_| json!({}));
    if let Ok(mut buf) = ring().lock() {
        push_into(&mut buf, entry);
    }
    if let Ok(slot) = emitter_slot().lock() {
        if let Some(emit) = slot.as_ref() {
            emit(EVENT, payload);
        }
    }
    true
}

/// Returns a snapshot of entries, optionally filtered by `taskId`.
pub fn list(task_id: Option<&str>) -> Vec<TraceEntry> {
    let Ok(buf) = ring().lock() else {
        return Vec::new();
    };
    buf.iter()
        .filter(|entry| task_id.is_none_or(|id| entry.task_id.as_deref() == Some(id)))
        .cloned()
        .collect()
}

/// Handles `plugins.trace.list` on a worker thread.
pub fn handle(action: &'static str, data: Value, _ctx: Ctx, emit: Emit) {
    let task_id = data["taskId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    spawn(action, data, emit, move || {
        let entries = list(task_id.as_deref());
        json!({ "entries": entries })
    });
}

