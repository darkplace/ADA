//! Optional live REA MCP adapter for the host.
//!
//! It starts `node <rea>/node_modules/rea-agents/scripts/rea.mjs mcp` over stdio on demand,
//! performs the MCP `initialize` handshake and `tools/list`, and offers bounded tool calls with
//! timeout and cancellation, `cleanup_incomplete`/`retry_cleanup` handling, bundle export/import
//! and retained-delivery reading (`summary`/`delivery`, `details.partial_observation_delivery`).
//!
//! This is a host capability, never started automatically by the specialist sandbox or the app
//! startup. Blocking calls must run on a worker thread or through [`ReaMcpWorker`], which owns the
//! connection on its own thread and reports results through [`ReaMcpEvent`]; never call the
//! connection from the UI thread.
//!
//! The real REA 7.2.0 tool names used here are `export_evidence_bundle` and
//! `import_evidence_bundle`; retained replies are never treated as complete until the caller
//! pages them (`delivery.next` / `inspect_analysis_view`) or asks for `detail: "complete"`.
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::mcp_client::{
    Client, Error as ClientError, OnNotification, ServerInfo, Tool, ToolResult,
};

/// MCP tool that writes the session's canonical Evidence bundle to a local path.
pub const EXPORT_EVIDENCE_BUNDLE_TOOL: &str = "export_evidence_bundle";
/// MCP tool that validates and merges an Evidence bundle from a local path.
pub const IMPORT_EVIDENCE_BUNDLE_TOOL: &str = "import_evidence_bundle";

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ReaMcpError {
    #[error("REA MCP transport error: {0}")]
    Transport(String),
    #[error("REA MCP request timed out: {0}")]
    Timeout(String),
    #[error("REA MCP request cancelled: {0}")]
    Cancelled(String),
    #[error("REA MCP RPC error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("REA MCP protocol error: {0}")]
    Protocol(String),
    #[error("REA MCP tool {tool} failed (code {code:?}): {message}")]
    ToolFailed {
        tool: String,
        code: Option<String>,
        message: String,
    },
    #[error("REA cleanup incomplete for {operation}")]
    CleanupIncomplete { operation: String, remediation: Value },
}

fn map_client_error(method: &str, error: ClientError) -> ReaMcpError {
    match error {
        ClientError::Timeout { millis, .. } => {
            ReaMcpError::Timeout(format!("{method} got no answer within {millis} ms"))
        }
        ClientError::Closed => {
            ReaMcpError::Transport("the REA MCP connection is closed".into())
        }
        ClientError::Rpc { code, message } => ReaMcpError::Rpc { code, message },
        ClientError::Write(message) => ReaMcpError::Transport(message),
        ClientError::Protocol(message) => ReaMcpError::Protocol(message),
    }
}

/// The kind of delivery of one MCP tool reply.
#[derive(Debug, Clone, PartialEq)]
pub enum ReaReplyKind {
    /// Complete payload inline (root Evidence/view).
    Complete,
    /// A retained summary that is not complete: follow `delivery.next` or `inspect_analysis_view`,
    /// or ask for `detail: "complete"`.
    RetainedSummary { summary: Value, delivery: Value },
    /// A failure carrying `details.partial_observation_delivery`: partial, never complete.
    PartialObservation { summary: Value, delivery: Value },
}

/// One interpreted `tools/call` reply from REA.
#[derive(Debug, Clone, PartialEq)]
pub struct ReaResponse {
    pub is_error: bool,
    pub structured: Option<Value>,
    pub text: String,
    pub reply: ReaReplyKind,
    pub error_code: Option<String>,
    pub recovery: Option<Value>,
    pub message: Option<String>,
}

fn find_key<'a>(value: &'a Value, key: &str, depth: usize) -> Option<&'a Value> {
    if depth == 0 {
        return None;
    }
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_key(child, key, depth - 1) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_key(child, key, depth - 1) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn retained_summary_envelope(value: &Value) -> Option<(Value, Value)> {
    let mut candidates = vec![value];
    let mut current = value;
    for _ in 0..3 {
        if let Some(next) = current.get("result") {
            candidates.push(next);
            current = next;
        } else {
            break;
        }
    }
    for candidate in candidates {
        if let Some(object) = candidate.as_object()
            && let (Some(summary), Some(delivery)) = (object.get("summary"), object.get("delivery"))
            && !summary.is_null()
            && !delivery.is_null()
        {
            return Some((summary.clone(), delivery.clone()));
        }
    }
    None
}

impl ReaResponse {
    fn from_tool_result(result: &ToolResult) -> Self {
        let text = result.text();
        let value = result
            .structured
            .clone()
            .or_else(|| serde_json::from_str::<Value>(text.trim()).ok())
            .unwrap_or(Value::Null);
        let error_object = value.get("error").unwrap_or(&value);
        let error_code = error_object
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let recovery = error_object
            .get("recovery")
            .filter(|recovery| !recovery.is_null())
            .cloned();
        let message = error_object
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let reply = if let Some(partial) = find_key(&value, "partial_observation_delivery", 6) {
            let summary = find_key(&value, "partial_observation", 6)
                .cloned()
                .unwrap_or_else(|| partial.clone());
            ReaReplyKind::PartialObservation {
                summary,
                delivery: partial.clone(),
            }
        } else if let Some((summary, delivery)) = retained_summary_envelope(&value) {
            ReaReplyKind::RetainedSummary { summary, delivery }
        } else {
            ReaReplyKind::Complete
        };
        Self {
            is_error: result.is_error,
            structured: result.structured.clone(),
            text,
            reply,
            error_code,
            recovery,
            message,
        }
    }

    /// True only for a non-error complete inline reply; retained summaries and partial
    /// observations are never complete.
    pub fn is_complete(&self) -> bool {
        !self.is_error && matches!(self.reply, ReaReplyKind::Complete)
    }

    pub fn summary(&self) -> Option<&Value> {
        match &self.reply {
            ReaReplyKind::Complete => None,
            ReaReplyKind::RetainedSummary { summary, .. } => Some(summary),
            ReaReplyKind::PartialObservation { summary, .. } => Some(summary),
        }
    }

    pub fn delivery(&self) -> Option<&Value> {
        match &self.reply {
            ReaReplyKind::Complete => None,
            ReaReplyKind::RetainedSummary { delivery, .. } => Some(delivery),
            ReaReplyKind::PartialObservation { delivery, .. } => Some(delivery),
        }
    }

    /// `delivery.next` when the reply is retained.
    pub fn next_action(&self) -> Option<&Value> {
        self.delivery().and_then(|delivery| delivery.get("next"))
    }

    /// Detects a `cleanup_incomplete` failure and the `retry_cleanup` operation to call instead.
    pub fn cleanup_incomplete(&self) -> Option<CleanupInfo> {
        let cleanup_flag = self
            .structured
            .as_ref()
            .and_then(|value| find_key(value, "cleanup", 6))
            .and_then(Value::as_str)
            == Some("incomplete");
        let retry_cleanup = self
            .recovery
            .as_ref()
            .and_then(|recovery| recovery.get("kind"))
            .and_then(Value::as_str)
            == Some("retry_cleanup");
        let cleanup_code = self.error_code.as_deref() == Some("cleanup_incomplete");
        if !(cleanup_flag || retry_cleanup || cleanup_code) {
            return None;
        }
        let operation = self
            .recovery
            .as_ref()
            .and_then(|recovery| recovery.get("operation"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                self.structured
                    .as_ref()
                    .and_then(|value| find_key(value, "operation", 6))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "close_binary".to_owned());
        let resources = self
            .structured
            .as_ref()
            .and_then(|value| find_key(value, "resources", 6).cloned());
        Some(CleanupInfo {
            operation,
            recovery: self.recovery.clone().unwrap_or(Value::Null),
            resources,
        })
    }

    fn into_tool_error(self, tool: &str) -> ReaMcpError {
        ReaMcpError::ToolFailed {
            tool: tool.to_owned(),
            code: self.error_code.clone(),
            message: self
                .message
                .clone()
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| self.text.clone()),
        }
    }
}

/// The `retry_cleanup` recipe extracted from a `cleanup_incomplete` reply.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanupInfo {
    pub operation: String,
    pub recovery: Value,
    pub resources: Option<Value>,
}

fn cleanup_retry_arguments(failed_tool: &str, cleanup: &CleanupInfo, args: &Value) -> Value {
    if failed_tool == cleanup.operation {
        let mut retry = args.clone();
        if let Some(object) = retry.as_object_mut() {
            object.remove("snapshot_path");
        }
        retry
    } else {
        json!({})
    }
}

/// Result of the live REA MCP readiness probe: server version and advertised tool count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaMcpProbe {
    pub version: String,
    pub tools: usize,
}

/// An optional live REA MCP connection: initialized client, server info and advertised tools.
pub struct ReaMcpConnection {
    client: Arc<Client>,
    child: Mutex<Option<Child>>,
    server: ServerInfo,
    tools: Vec<Tool>,
    notifications: Arc<Mutex<Vec<(String, Value)>>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ReaMcpConnection {
    /// Starts the REA MCP server over stdio on demand (host only, never automatic).
    pub fn spawn(rea_dir: &Path, node: &Path, timeout: Duration) -> Result<Self, ReaMcpError> {
        let version = crate::detection::rea::node_version(node).map_err(|error| {
            ReaMcpError::Transport(format!(
                "cannot run Node.js at {}: {error}",
                node.display()
            ))
        })?;
        if !crate::detection::rea::node_version_satisfies(&version) {
            return Err(ReaMcpError::Transport(format!(
                "Node.js {version} does not satisfy REA 7.2.0 engine range {}",
                crate::detection::rea::REA_NODE_RANGE
            )));
        }
        let script = rea_dir.join(crate::detection::rea::REA_ENTRYPOINT);
        if !script.is_file() {
            return Err(ReaMcpError::Protocol(format!(
                "REA entrypoint missing ({})",
                script.display()
            )));
        }
        let mut command = Command::new(node);
        command
            .arg(&script)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::platform::process::hide_console_window(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| ReaMcpError::Transport(format!("cannot start REA MCP: {error}")))?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            return Err(ReaMcpError::Transport(
                "REA MCP stdin is unavailable".into(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err(ReaMcpError::Transport(
                "REA MCP stdout is unavailable".into(),
            ));
        };
        match Self::from_streams(stdout, stdin, Some(child), timeout) {
            Ok(connection) => Ok(connection),
            Err(error) => Err(error),
        }
    }

    /// Connects over arbitrary streams (used for stdio and in-memory tests), then performs
    /// `initialize` and `tools/list`.
    pub fn from_transport(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        timeout: Duration,
    ) -> Result<Self, ReaMcpError> {
        Self::from_streams(reader, writer, None, timeout)
    }

    fn from_streams(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        child: Option<Child>,
        timeout: Duration,
    ) -> Result<Self, ReaMcpError> {
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let sink = notifications.clone();
        let on_notification: OnNotification = Arc::new(move |method, params| {
            locked(&sink).push((method.to_owned(), params.clone()));
        });
        let client = Arc::new(Client::new(reader, writer, on_notification));
        let mut child = child;
        let server = match client.initialize(timeout) {
            Ok(server) => server,
            Err(error) => {
                if let Some(mut process) = child.take() {
                    let _ = process.kill();
                    let _ = process.wait();
                }
                return Err(map_client_error("initialize", error));
            }
        };
        let tools = match client.list_tools(timeout) {
            Ok(tools) => tools,
            Err(error) => {
                if let Some(mut process) = child.take() {
                    let _ = process.kill();
                    let _ = process.wait();
                }
                return Err(map_client_error("tools/list", error));
            }
        };
        Ok(Self {
            client,
            child: Mutex::new(child),
            server,
            tools,
            notifications,
        })
    }

    pub fn server_info(&self) -> &ServerInfo {
        &self.server
    }

    pub fn tools(&self) -> &[Tool] {
        &self.tools
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool.name == name)
    }

    /// Verifies the live server is REA 7.2.0 and advertises both evidence bundle tools.
    pub fn probe_7_2_0(&self) -> Result<ReaMcpProbe, ReaMcpError> {
        let server = self.server_info();
        if server.name != "rea" {
            return Err(ReaMcpError::Protocol(format!(
                "REA MCP server is `{}` (expected `rea`)",
                server.name
            )));
        }
        let expected = crate::detection::rea::REA_VERSION;
        if server.version != expected {
            return Err(ReaMcpError::Protocol(format!(
                "REA MCP version {} does not match {expected}",
                server.version
            )));
        }
        let missing: Vec<&str> = [EXPORT_EVIDENCE_BUNDLE_TOOL, IMPORT_EVIDENCE_BUNDLE_TOOL]
            .into_iter()
            .filter(|name| !self.has_tool(name))
            .collect();
        if !missing.is_empty() {
            return Err(ReaMcpError::Protocol(format!(
                "REA MCP tools/list missing required tools: {}",
                missing.join(", ")
            )));
        }
        Ok(ReaMcpProbe {
            version: server.version.clone(),
            tools: self.tools.len(),
        })
    }

    pub fn notifications(&self) -> Vec<(String, Value)> {
        locked(&self.notifications).clone()
    }

    /// Sends `tools/call` with a timeout, without cancellation.
    pub fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        let cancel = AtomicBool::new(false);
        self.call_tool_with_cancel(name, arguments, timeout, &cancel)
    }

    /// Sends `tools/call` with a timeout and a cancellation flag. Cancelling returns promptly with
    /// [`ReaMcpError::Cancelled`]; the underlying request is abandoned and its transport timeout
    /// later emits `notifications/cancelled`.
    pub fn call_tool_with_cancel(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<ReaResponse, ReaMcpError> {
        let result = self.raw_call_cancellable(name, arguments, timeout, cancel)?;
        Ok(ReaResponse::from_tool_result(&result))
    }

    fn raw_call_cancellable(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<ToolResult, ReaMcpError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(ReaMcpError::Cancelled(name.to_owned()));
        }
        let (tx, rx) = mpsc::channel();
        let client = self.client.clone();
        let method = name.to_owned();
        let worker_name = method.clone();
        let timeout_worker = timeout;
        thread::Builder::new()
            .name("rea-mcp-call".into())
            .spawn(move || {
                let reply = client.call_tool(&worker_name, arguments, timeout_worker);
                let _ = tx.send(reply);
            })
            .map_err(|error| {
                ReaMcpError::Transport(format!("cannot start REA MCP call thread: {error}"))
            })?;
        let started = Instant::now();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(ReaMcpError::Cancelled(method));
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(ReaMcpError::Timeout(format!(
                    "{method} got no answer within {} ms",
                    timeout.as_millis()
                )));
            }
            let remaining = timeout - elapsed;
            match rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(Ok(result)) => return Ok(result),
                Ok(Err(error)) => return Err(map_client_error(&method, error)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ReaMcpError::Transport(
                        "the REA MCP call stopped without a reply".into(),
                    ));
                }
            }
        }
    }

    /// Sends `detail: "complete"` with the tool arguments, for rows that must be inline.
    pub fn call_complete(
        &self,
        name: &str,
        mut arguments: Value,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        if let Some(object) = arguments.as_object_mut() {
            object.insert("detail".into(), json!("complete"));
        }
        self.call_tool(name, arguments, timeout)
    }

    /// Calls a tool; a `cleanup_incomplete` reply invokes its `retry_cleanup` operation once
    /// (without `snapshot_path`). A second `cleanup_incomplete` is reported as an error.
    pub fn call_tool_with_cleanup_retry(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        let cancel = AtomicBool::new(false);
        self.call_tool_with_cleanup_retry_cancellable(name, arguments, timeout, &cancel)
    }

    fn call_tool_with_cleanup_retry_cancellable(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<ReaResponse, ReaMcpError> {
        let response = self.call_tool_with_cancel(name, arguments.clone(), timeout, cancel)?;
        let Some(cleanup) = response.cleanup_incomplete() else {
            return Ok(response);
        };
        let retry_arguments = cleanup_retry_arguments(name, &cleanup, &arguments);
        let retried =
            self.call_tool_with_cancel(&cleanup.operation, retry_arguments, timeout, cancel)?;
        if let Some(still) = retried.cleanup_incomplete() {
            return Err(ReaMcpError::CleanupIncomplete {
                operation: still.operation,
                remediation: still.recovery,
            });
        }
        Ok(retried)
    }

    /// Explicit `retry_cleanup` call for a captured [`CleanupInfo`] (without `snapshot_path`).
    pub fn retry_cleanup(
        &self,
        failed_tool: &str,
        cleanup: &CleanupInfo,
        original_arguments: &Value,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        let arguments = cleanup_retry_arguments(failed_tool, cleanup, original_arguments);
        self.call_tool(&cleanup.operation, arguments, timeout)
    }

    /// Exports the live session's deterministic format-2 Evidence bundle to `path`.
    pub fn export_evidence_bundle(
        &self,
        path: &Path,
        overwrite: bool,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        let arguments = json!({
            "path": path.to_string_lossy(),
            "overwrite": overwrite,
        });
        let response = self.call_tool(EXPORT_EVIDENCE_BUNDLE_TOOL, arguments, timeout)?;
        if response.is_error {
            return Err(response.into_tool_error(EXPORT_EVIDENCE_BUNDLE_TOOL));
        }
        Ok(response)
    }

    /// Imports and validates a format-2 Evidence bundle from `path` into the live session.
    pub fn import_evidence_bundle(
        &self,
        path: &Path,
        timeout: Duration,
    ) -> Result<ReaResponse, ReaMcpError> {
        let arguments = json!({ "path": path.to_string_lossy() });
        let response = self.call_tool(IMPORT_EVIDENCE_BUNDLE_TOOL, arguments, timeout)?;
        if response.is_error {
            return Err(response.into_tool_error(IMPORT_EVIDENCE_BUNDLE_TOOL));
        }
        Ok(response)
    }
}

impl Drop for ReaMcpConnection {
    fn drop(&mut self) {
        if let Some(mut child) = locked(&self.child).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Events emitted by [`ReaMcpWorker`] on its worker thread.
#[derive(Debug, Clone, PartialEq)]
pub enum ReaMcpEvent {
    Connected {
        server: ServerInfo,
        tools: Vec<Tool>,
    },
    Response {
        request_id: u64,
        result: Result<ReaResponse, ReaMcpError>,
    },
    Failed {
        request_id: Option<u64>,
        error: ReaMcpError,
    },
    Closed,
}

/// Callback delivering worker events; it runs on the worker thread and must not block.
pub type ReaMcpNotify = Arc<dyn Fn(ReaMcpEvent) + Send + Sync>;

enum WorkerCommand {
    Call {
        id: u64,
        name: String,
        arguments: Value,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    },
    Export {
        id: u64,
        path: PathBuf,
        overwrite: bool,
        timeout: Duration,
    },
    Import {
        id: u64,
        path: PathBuf,
        timeout: Duration,
    },
    Shutdown,
}

/// Owns a [`ReaMcpConnection`] on a dedicated worker thread: all blocking calls happen there and
/// answers arrive through [`ReaMcpEvent`], never on the UI thread.
pub struct ReaMcpWorker {
    tx: mpsc::Sender<WorkerCommand>,
    cancels: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
    join: Option<thread::JoinHandle<()>>,
}

impl ReaMcpWorker {
    /// Spawns the REA MCP process and its worker thread on demand. Connection failures arrive as
    /// [`ReaMcpEvent::Failed`] followed by [`ReaMcpEvent::Closed`].
    pub fn spawn_host(
        rea_dir: PathBuf,
        node: PathBuf,
        timeout: Duration,
        on_event: ReaMcpNotify,
    ) -> Result<Self, ReaMcpError> {
        let (tx, rx) = mpsc::channel();
        let cancels = Arc::new(Mutex::new(HashMap::new()));
        let cancel_map = cancels.clone();
        let join = thread::Builder::new()
            .name("rea-mcp-worker".into())
            .spawn(move || match ReaMcpConnection::spawn(&rea_dir, &node, timeout) {
                Ok(connection) => worker_loop(connection, rx, cancel_map, on_event),
                Err(error) => {
                    on_event(ReaMcpEvent::Failed {
                        request_id: None,
                        error,
                    });
                    on_event(ReaMcpEvent::Closed);
                }
            })
            .map_err(|error| {
                ReaMcpError::Transport(format!("cannot start REA MCP worker thread: {error}"))
            })?;
        Ok(Self {
            tx,
            cancels,
            join: Some(join),
        })
    }

    /// Runs an already connected (or in-memory test) connection on a worker thread.
    pub fn from_connection(
        connection: ReaMcpConnection,
        on_event: ReaMcpNotify,
    ) -> Result<Self, ReaMcpError> {
        let (tx, rx) = mpsc::channel();
        let cancels = Arc::new(Mutex::new(HashMap::new()));
        let cancel_map = cancels.clone();
        let join = thread::Builder::new()
            .name("rea-mcp-worker".into())
            .spawn(move || worker_loop(connection, rx, cancel_map, on_event))
            .map_err(|error| {
                ReaMcpError::Transport(format!("cannot start REA MCP worker thread: {error}"))
            })?;
        Ok(Self {
            tx,
            cancels,
            join: Some(join),
        })
    }

    pub fn call_tool(
        &self,
        request_id: u64,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<(), String> {
        let cancel = Arc::new(AtomicBool::new(false));
        locked(&self.cancels).insert(request_id, cancel.clone());
        self.tx
            .send(WorkerCommand::Call {
                id: request_id,
                name: name.to_owned(),
                arguments,
                timeout,
                cancel,
            })
            .map_err(|error| error.to_string())
    }

    pub fn cancel(&self, request_id: u64) -> bool {
        if let Some(token) = locked(&self.cancels).get(&request_id) {
            token.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn export_evidence_bundle(
        &self,
        request_id: u64,
        path: PathBuf,
        overwrite: bool,
        timeout: Duration,
    ) -> Result<(), String> {
        self.tx
            .send(WorkerCommand::Export {
                id: request_id,
                path,
                overwrite,
                timeout,
            })
            .map_err(|error| error.to_string())
    }

    pub fn import_evidence_bundle(
        &self,
        request_id: u64,
        path: PathBuf,
        timeout: Duration,
    ) -> Result<(), String> {
        self.tx
            .send(WorkerCommand::Import {
                id: request_id,
                path,
                timeout,
            })
            .map_err(|error| error.to_string())
    }

    fn stop(&mut self) {
        let _ = self.tx.send(WorkerCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    /// Stops the worker thread and closes the MCP connection.
    pub fn shutdown(mut self) {
        self.stop();
    }
}

impl Drop for ReaMcpWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_loop(
    connection: ReaMcpConnection,
    rx: mpsc::Receiver<WorkerCommand>,
    cancels: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
    on_event: ReaMcpNotify,
) {
    on_event(ReaMcpEvent::Connected {
        server: connection.server_info().clone(),
        tools: connection.tools().to_vec(),
    });
    while let Ok(command) = rx.recv() {
        match command {
            WorkerCommand::Shutdown => break,
            WorkerCommand::Call {
                id,
                name,
                arguments,
                timeout,
                cancel,
            } => {
                let result = connection
                    .call_tool_with_cleanup_retry_cancellable(&name, arguments, timeout, &cancel);
                locked(&cancels).remove(&id);
                on_event(ReaMcpEvent::Response {
                    request_id: id,
                    result,
                });
            }
            WorkerCommand::Export {
                id,
                path,
                overwrite,
                timeout,
            } => {
                let result = connection.export_evidence_bundle(&path, overwrite, timeout);
                on_event(ReaMcpEvent::Response {
                    request_id: id,
                    result,
                });
            }
            WorkerCommand::Import {
                id,
                path,
                timeout,
            } => {
                let result = connection.import_evidence_bundle(&path, timeout);
                on_event(ReaMcpEvent::Response {
                    request_id: id,
                    result,
                });
            }
        }
    }
    on_event(ReaMcpEvent::Closed);
}


