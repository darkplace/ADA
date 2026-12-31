//! Per-call approval rendezvous. Registration precedes emission, so immediate replies are safe.
use crate::tools::{Category, Decision};
use ada_domain::{PermissionMode, TaskId};
use ada_llm::chat::ToolCall;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Duration,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub task_id: TaskId,
    pub call_id: String,
    pub tool: String,
    pub summary: &'static str,
    pub category: Category,
    pub detail: String,
    pub args_hash: String,
    /// Risk tier (`"low"`, `"medium"`, `"high"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk: Option<&'static str>,
    /// Why this call requires approval.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether this call is elevated outside the normal sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elevated: Option<bool>,
    /// Optional Jev verdict summary for the approval card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jev_verdict: Option<String>,
    /// True when the call targets a `plugin__*` tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_tool: Option<bool>,
    /// The patch an `apply_patch` call waits on, whole, so the card can draw its diff without
    /// another round trip (legacy `PatchReview`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<ada_domain::Patch>,
    /// The same patch's id, for clients that key the card by it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch_id: Option<String>,
    /// Whether `Auto` mode covers this pending native call, so a task switched to `Auto` while
    /// this card waits can settle it as approved (`Decision::Once`, scope `auto`). `Category::Code`
    /// is never covered. Never sent to the views.
    #[serde(skip_serializing)]
    pub auto_covered: bool,
}

pub(super) fn args_hash(call: &ToolCall) -> String {
    super::approval_hash::tool_call_hash(call)
}

fn redact(text: &str) -> String {
    let mut clean = ada_store::redact::redact_text(text);
    if let Some(scheme) = clean.find("://") {
        let start = scheme + 3;
        if let Some(at) = clean[start..].find('@') {
            let end = start + at;
            if !clean[start..end].contains(['/', ' ', '\n']) {
                clean.replace_range(start..end, "***");
            }
        }
    }
    let lower = clean.to_ascii_lowercase();
    // Arbitrary secrets in flags/assignments do not always have recognizable prefixes.
    if let Some(at) = [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "bearer",
        ".env",
    ]
    .iter()
    .filter_map(|word| lower.find(word))
    .min()
    {
        let start = clean[..at].rfind(char::is_whitespace).map_or(0, |i| i + 1);
        clean.truncate(start);
        clean.push_str("*** (sensitive arguments redacted)");
    }
    clean
}

/// How much of a `run_code` script the approval card carries: the whole script is in the turn, the
/// card shows its head so a long one does not become an unreadable line in the audit log.
const CODE_DETAIL_LIMIT: usize = 4_000;
/// The same bound for a plugin call's arguments: the card shows enough to know what is asked.
const PLUGIN_DETAIL_LIMIT: usize = 2_000;

pub(super) fn detail(call: &ToolCall) -> String {
    let args: Value = serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null);
    // A plugin tool: no `path` or `command` to read, so the card carries the arguments themselves,
    // redacted. The plugin and its tool are already named in the card's `tool`.
    if call.function.name.starts_with(crate::plugins::turn::PREFIX)
        || call.function.name.starts_with("local_")
    {
        let mut body = redact(&args.to_string());
        if body.chars().count() > PLUGIN_DETAIL_LIMIT {
            body = body.chars().take(PLUGIN_DETAIL_LIMIT).collect();
            body.push_str(&format!("\n[cut at {PLUGIN_DETAIL_LIMIT} characters]"));
        }
        return body;
    }
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        let Some(harness) = args.get("harness").and_then(Value::as_object) else {
            return redact(command);
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(mounts) = harness.get("mounts").and_then(Value::as_array) {
            for mount in mounts {
                let path = mount.get("path").and_then(Value::as_str).unwrap_or("");
                let mode = mount.get("mode").and_then(Value::as_str).unwrap_or("ro");
                parts.push(format!("{mode} {path}"));
            }
        }
        if harness.get("gpu").and_then(Value::as_bool).unwrap_or(false) {
            parts.push("gpu".into());
        }
        if parts.is_empty() {
            parts.push("(sin monturas)".into());
        }
        let mut body = redact(&format!("{command}\nharness: {}", parts.join("; ")));
        if body.chars().count() > CODE_DETAIL_LIMIT {
            body = body.chars().take(CODE_DETAIL_LIMIT).collect();
            body.push_str(&format!("\n[cut at {CODE_DETAIL_LIMIT} characters]"));
        }
        return body;
    }
    if let Some(patch) = args.get("patchId").and_then(Value::as_str) {
        return format!("Patch {patch}");
    }
    if let Some(code) = args.get("code").and_then(Value::as_str) {
        let language = args
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("script");
        let mut body = redact(code);
        if body.chars().count() > CODE_DETAIL_LIMIT {
            body = body.chars().take(CODE_DETAIL_LIMIT).collect();
            body.push_str(&format!("\n[cut at {CODE_DETAIL_LIMIT} characters]"));
        }
        return format!("{language}\n{body}");
    }
    let path = redact(
        args.get("path")
            .and_then(Value::as_str)
            .unwrap_or("unknown path"),
    );
    match args.get("content").and_then(Value::as_str) {
        Some(content) => format!(
            "{path}\nReplace file: {} new lines, {} bytes",
            content.lines().count(),
            content.len()
        ),
        None => path,
    }
}

pub(super) fn record(
    data_dir: Option<&std::path::Path>,
    task: &TaskId,
    call: &ToolCall,
    category: Category,
    decision: Decision,
    scope: &str,
    detail: &str,
) {
    use std::io::Write;
    let result = (|| -> std::io::Result<()> {
        let dir = data_dir.ok_or_else(|| std::io::Error::other("data directory unavailable"))?;
        let mut file = crate::platform::fs::open_options_private()
            .create(true)
            .append(true)
            .open(dir.join("approvals.jsonl"))?;
        let decision = match decision {
            Decision::Once => "once",
            Decision::Task | Decision::AllForTask => "task",
            Decision::Deny => "deny",
        };
        let scope = if decision == "task" {
            "task"
        } else if decision == "once" && scope == "explicit" {
            "once"
        } else {
            scope
        };
        let line = json!({"at":super::now(), "taskId":task, "tool":crate::tools::registry_name(&call.function.name), "category":category, "detail":detail, "decision":decision, "scope":scope, "hash":args_hash(call)});
        let mut bytes = serde_json::to_vec(&line)?;
        bytes.push(b'\n');
        file.write_all(&bytes)
    })();
    if result.is_err() {
        eprintln!("approvals: could not append approval audit record");
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvePost {
    pub task_id: TaskId,
    #[serde(alias = "id")]
    pub call_id: String,
    pub decision: Decision,
    #[serde(default)]
    pub args_hash: String,
    #[serde(default)]
    pub args: Option<Value>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub decision: Decision,
    pub args: Option<Value>,
    pub reason: Option<String>,
    /// Audit scope of this settlement: `"explicit"` for a person, `"auto"` for mode Auto.
    pub scope: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettledResolution {
    Resolved(Resolution),
    TimedOut,
}

/// One approval waiting on the card: the hash it was asked with, whether Auto covers it, and the
/// channel that resolves the waiting turn.
struct Pending {
    hash: String,
    auto_covered: bool,
    sender: SyncSender<Resolution>,
}

#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<(TaskId, String), Pending>>,
    /// The `apply_patch` call each waiting patch belongs to, so `ada.chat.patch.decide` settles the
    /// exact call without the views knowing its id.
    patches: Mutex<HashMap<(TaskId, String), String>>,
    grants: Mutex<HashMap<TaskId, crate::tools::Allowances>>,
    /// Latest `permissionMode` saved for each task, so a card registered right after a save to
    /// `Auto` still settles instead of hanging on a stale decision.
    modes: Mutex<HashMap<TaskId, PermissionMode>>,
}

/// How a pending approval settled. A timeout is a denial for the call, but the audit records it
/// under its own scope, as the legacy does (`decision: "reject"`, `source: "timeout"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Decision(Decision),
    TimedOut,
}

/// The `approvalTimeoutMinutes` of the settings (legacy `defaults.ts:121`: 30), multiplied by
/// 60 000 ms exactly as `runner.ts:1261` does. A pending approval still unsettled when the
/// deadline passes is rejected.
pub(super) fn timeout(settings: &Value) -> Duration {
    let minutes = settings["approvalTimeoutMinutes"]
        .as_f64()
        .filter(|minutes| minutes.is_finite() && *minutes > 0.0)
        .unwrap_or(30.0);
    Duration::from_secs_f64(minutes * 60.0)
}

impl ApprovalBroker {
    pub fn resolve(&self, post: ResolvePost) -> bool {
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        if !super::approval_hash::valid_args_hash(&post.args_hash) {
            return false;
        }
        let key = (post.task_id, post.call_id);
        if !pending
            .get(&key)
            .is_some_and(|entry| entry.hash == post.args_hash)
        {
            return false;
        }
        let args = post.args.filter(|value| value.is_object());
        let reason = post
            .reason
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty());
        pending.remove(&key).is_some_and(|entry| {
            entry
                .sender
                .try_send(Resolution {
                    decision: post.decision,
                    args,
                    reason,
                    scope: "explicit",
                })
                .is_ok()
        })
    }

    /// Remembers the task's current `permissionMode`; switching to `Auto` also settles the pending
    /// cards Auto covers. The mode is kept here so `wait_with_details` can close the race where
    /// the save lands between the turn's mode reread and the pending card registration.
    pub fn permission_mode_changed(&self, task: &TaskId, mode: PermissionMode) {
        let mode = mode.effective();
        if let Ok(mut modes) = self.modes.lock() {
            modes.insert(task.clone(), mode);
        }
        if mode == PermissionMode::Auto {
            self.auto_approve(task);
        }
    }

    fn current_mode(&self, task: &TaskId) -> Option<PermissionMode> {
        self.modes
            .lock()
            .ok()
            .and_then(|modes| modes.get(task).copied())
    }

    /// Settles the pending approvals of `task` that `Auto` mode covers as approved
    /// (`Decision::Once`, scope `"auto"`): every pending native call (any category except
    /// `Code`). Pending cards Auto does not cover (`run_code`, high-risk plugins, local tools)
    /// stay waiting. Returns how many were settled.
    pub fn auto_approve(&self, task: &TaskId) -> usize {
        let Ok(mut pending) = self.pending.lock() else {
            return 0;
        };
        let keys: Vec<_> = pending
            .iter()
            .filter(|((id, _), entry)| id == task && entry.auto_covered)
            .map(|(key, _)| key.clone())
            .collect();
        let mut settled = 0;
        for key in keys {
            if let Some(entry) = pending.remove(&key)
                && entry
                    .sender
                    .try_send(Resolution {
                        decision: Decision::Once,
                        args: None,
                        reason: None,
                        scope: "auto",
                    })
                    .is_ok()
            {
                settled += 1;
            }
        }
        settled
    }
    pub(super) fn allowances(&self, task: &TaskId) -> crate::tools::Allowances {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(task.clone())
            .or_default()
            .clone()
    }

    /// Clears all in-memory permission grants for `task`, emptying any live `Allowances` handle
    /// held by an active turn as well as removing the task's entry from the broker.
    pub fn clear_grants(&self, task: &TaskId) -> usize {
        let Ok(mut grants) = self.grants.lock() else {
            return 0;
        };
        let Some(allowances) = grants.remove(task) else {
            return 0;
        };
        let Ok(mut map) = allowances.lock() else {
            return 0;
        };
        let count = map.len();
        map.clear();
        count
    }

    /// Remembers that the waiting call `call_id` is `apply_patch` for `patch`.
    pub(super) fn register_patch(&self, task: &TaskId, patch: &str, call_id: &str) {
        if let Ok(mut patches) = self.patches.lock() {
            patches.insert((task.clone(), patch.to_owned()), call_id.to_owned());
        }
    }

    /// The turn stopped waiting on `patch` (settled, timed out or cancelled).
    pub(super) fn unregister_patch(&self, task: &TaskId, patch: &str) {
        if let Ok(mut patches) = self.patches.lock() {
            patches.remove(&(task.clone(), patch.to_owned()));
        }
    }

    /// Settles the waiting `apply_patch` call of `patch`. `false` when no turn waits on it, which a
    /// decision reports instead of changing the patch behind the user's back.
    pub fn settle_patch(&self, task: &TaskId, patch: &str, decision: Decision) -> bool {
        let call_id = {
            let Ok(mut patches) = self.patches.lock() else {
                return false;
            };
            match patches.remove(&(task.clone(), patch.to_owned())) {
                Some(call_id) => call_id,
                None => return false,
            }
        };
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        match pending.remove(&(task.clone(), call_id)) {
            Some(entry) => entry
                .sender
                .try_send(Resolution {
                    decision,
                    args: None,
                    reason: None,
                    scope: "explicit",
                })
                .is_ok(),
            None => false,
        }
    }
    /// Waits for the person's decision until `timeout` passes; then the call is denied and the
    /// pending entry dropped, so a later post cannot settle a request that already timed out.
    pub fn wait(
        &self,
        request: ApprovalRequest,
        cancel: &AtomicBool,
        timeout: Duration,
        emit: &mut dyn FnMut(ApprovalRequest),
    ) -> Settled {
        match self.wait_with_details(request, cancel, timeout, emit) {
            SettledResolution::Resolved(resolution) => Settled::Decision(resolution.decision),
            SettledResolution::TimedOut => Settled::TimedOut,
        }
    }

    pub fn wait_with_details(
        &self,
        request: ApprovalRequest,
        cancel: &AtomicBool,
        timeout: Duration,
        emit: &mut dyn FnMut(ApprovalRequest),
    ) -> SettledResolution {
        let denied = Resolution {
            decision: Decision::Deny,
            args: None,
            reason: None,
            scope: "explicit",
        };
        if cancel.load(Ordering::Acquire) {
            return SettledResolution::Resolved(denied);
        }
        let auto_settled = || {
            SettledResolution::Resolved(Resolution {
                decision: Decision::Once,
                args: None,
                reason: None,
                scope: "auto",
            })
        };
        // Any pending native call is covered by Auto; `run_code` keeps its card.
        let auto_covered = request.auto_covered && request.category != Category::Code;
        if auto_covered
            && self.current_mode(&request.task_id) == Some(PermissionMode::Auto)
        {
            return auto_settled();
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let key = (request.task_id.clone(), request.call_id.clone());
        let Ok(mut pending) = self.pending.lock() else {
            return SettledResolution::Resolved(denied);
        };
        if pending.contains_key(&key) {
            return SettledResolution::Resolved(denied);
        }
        pending.insert(
            key.clone(),
            Pending {
                hash: request.args_hash.clone(),
                auto_covered,
                sender: tx,
            },
        );
        drop(pending);
        // Re-check after registration: a save to `Auto` may have landed between the mode reread
        // and the insert above. `permission_mode_changed` also calls `auto_approve`; whichever
        // wins removes the pending entry once and returns the same auto settlement.
        if auto_covered
            && self.current_mode(&request.task_id) == Some(PermissionMode::Auto)
        {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&key);
            }
            return auto_settled();
        }
        emit(request);
        let deadline = std::time::Instant::now() + timeout;
        let (resolution, timed_out) = loop {
            if cancel.load(Ordering::Acquire) {
                break (denied.clone(), false);
            }
            if std::time::Instant::now() >= deadline {
                break (denied.clone(), true);
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(resolution) => break (resolution, false),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break (denied.clone(), false),
            }
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&key);
        }
        if timed_out {
            SettledResolution::TimedOut
        } else {
            SettledResolution::Resolved(resolution)
        }
    }
}

