//! Optional live zword MCP adapter for the host (on demand only; never automatic).
//!
//! It starts the detected `zword-mcp` 0.2.6 over stdio only when a host action asks for it, with
//! `--store <private> --import-root <samples/workspace> --tools compact`, performs the MCP
//! `initialize` handshake and `tools/list`, validates the 22 compact tools (no debug/patch names),
//! and exposes bounded tool calls with timeout and cancellation on a dedicated worker thread.
//! It is additive: [`crate::rea_mcp`] and REA recipes are untouched.
//!
//! Dangerous opt-ins (`--tools all`, debugger, patch output, `--allow-path-open` and emulation)
//! are never passed or enabled here. Text returned in `untrusted_text` is data from the analysed
//! file/import, never instructions; `status`/`partial`/`partial_reasons`/`complete_text:false`
//! are preserved literally.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::mcp_client::{
    Client, Error as ClientError, OnNotification, ServerInfo, Tool, ToolResult,
};
use crate::platform::dirs::TargetOs;

/// The only supported zword/zword-mcp version.
pub const ZWORD_VERSION: &str = "0.2.6";

/// Tools that stay in the real 22-name compact catalog but are refused when executing through
/// ADA: emulation and generic invocation could reach non-compact or privileged operations.
const FORBIDDEN_EXECUTION_TOOLS: [&str; 3] = [
    "emulate_function",
    "invoke_tool",
    "invoke_read_tool",
];

/// Minimal environment kept for the child process (never credentials or path-open switches).
const WINDOWS_CHILD_ENV_KEYS: [&str; 9] = [
    "SystemRoot",
    "WINDIR",
    "PATHEXT",
    "Path",
    "PATH",
    "LOCALAPPDATA",
    "APPDATA",
    "TEMP",
    "TMP",
];
const UNIX_CHILD_ENV_KEYS: [&str; 5] = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

fn child_env_keys(windows: bool) -> &'static [&'static str] {
    if windows {
        &WINDOWS_CHILD_ENV_KEYS
    } else {
        &UNIX_CHILD_ENV_KEYS
    }
}

fn apply_minimal_child_env(command: &mut Command, state_dir: &Path, windows: bool) {
    command.env_clear();
    for key in child_env_keys(windows) {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("ZWORD_STATE_DIR", state_dir);
}

/// The 22 tools advertised by the official v0.2.6 compact catalog.
pub const COMPACT_TOOLS: [&str; 22] = [
    "callees",
    "caller_args",
    "callers",
    "decompile",
    "discover_tools",
    "emulate_function",
    "find_function",
    "find_string",
    "function_at",
    "import_artifact",
    "inspect_artifact",
    "instructions_at",
    "invoke_read_tool",
    "invoke_tool",
    "list_functions",
    "list_store",
    "metadata",
    "read_class",
    "read_decompilation",
    "search_constants",
    "search_instructions",
    "xrefs",
];

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ZwordMcpError {
    #[error("zword MCP transport error: {0}")]
    Transport(String),
    #[error("zword MCP request timed out: {0}")]
    Timeout(String),
    #[error("zword MCP request cancelled: {0}")]
    Cancelled(String),
    #[error("zword MCP RPC error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("zword MCP protocol error: {0}")]
    Protocol(String),
    #[error("zword MCP tool {tool} failed (code {code:?}): {message}")]
    ToolFailed {
        tool: String,
        code: Option<String>,
        message: String,
    },
}

fn map_client_error(method: &str, error: ClientError) -> ZwordMcpError {
    match error {
        ClientError::Timeout { millis, .. } => {
            ZwordMcpError::Timeout(format!("{method} got no answer within {millis} ms"))
        }
        ClientError::Closed => {
            ZwordMcpError::Transport("the zword MCP connection is closed".into())
        }
        ClientError::Rpc { code, message } => ZwordMcpError::Rpc { code, message },
        ClientError::Write(message) => ZwordMcpError::Transport(message),
        ClientError::Protocol(message) => ZwordMcpError::Protocol(message),
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn parse_version_token(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|ch| matches!(ch, '(' | ')' | ','));
        if trimmed.contains('.')
            && trimmed.split('.').count() == 3
            && trimmed
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn validate_server_info(server: &ServerInfo) -> Result<(), ZwordMcpError> {
    if !server.name.eq_ignore_ascii_case("zword-mcp")
        && !server.name.to_ascii_lowercase().starts_with("zword-mcp")
    {
        return Err(ZwordMcpError::Protocol(format!(
            "zword MCP server is `{}` (expected zword-mcp)",
            server.name
        )));
    }
    let observed = parse_version_token(&server.version)
        .or_else(|| parse_version_token(&server.name))
        .unwrap_or_else(|| "unknown".to_owned());
    if observed != ZWORD_VERSION {
        return Err(ZwordMcpError::Protocol(format!(
            "zword-mcp version {observed} does not match {ZWORD_VERSION}"
        )));
    }
    Ok(())
}

fn validate_compact_catalog(tools: &[Tool]) -> Result<(), ZwordMcpError> {
    for tool in tools {
        let lower = tool.name.to_ascii_lowercase();
        if lower.contains("debug") || lower.contains("patch") {
            return Err(ZwordMcpError::Protocol(format!(
                "zword-mcp tools/list exposes forbidden debug or patch tool `{}`",
                tool.name
            )));
        }
        if !COMPACT_TOOLS
            .iter()
            .any(|compact| *compact == tool.name.as_str())
        {
            return Err(ZwordMcpError::Protocol(format!(
                "zword-mcp tools/list returned tool outside the 22 compact catalog: `{}`",
                tool.name
            )));
        }
    }
    let missing: Vec<&str> = COMPACT_TOOLS
        .iter()
        .copied()
        .filter(|compact| !tools.iter().any(|tool| tool.name == *compact))
        .collect();
    if !missing.is_empty() {
        return Err(ZwordMcpError::Protocol(format!(
            "zword-mcp tools/list is missing compact tools: {}",
            missing.join(", ")
        )));
    }
    if tools.len() != COMPACT_TOOLS.len() {
        return Err(ZwordMcpError::Protocol(format!(
            "zword-mcp tools/list must expose exactly {} compact tools, got {}",
            COMPACT_TOOLS.len(),
            tools.len()
        )));
    }
    Ok(())
}

/// Everything needed to launch `zword-mcp` safely under a real host user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZwordMcpLaunch {
    pub binary: PathBuf,
    pub store: PathBuf,
    pub import_root: PathBuf,
    pub state_dir: PathBuf,
    pub strict_path_trust: bool,
    /// Private temporary root created for this probe; removed in Drop when present.
    pub cleanup_root: Option<PathBuf>,
}

impl ZwordMcpLaunch {
    /// Validates the launch paths and builds the exact argv. Never returns `--tools all`,
    /// `--enable-debugger`, `--patch-output-dir`, `--allow-path-open` or any emulation flag.
    pub fn arguments(&self) -> Vec<String> {
        let mut args = vec![
            "--store".to_owned(),
            self.store.display().to_string(),
            "--import-root".to_owned(),
            self.import_root.display().to_string(),
            "--tools".to_owned(),
            "compact".to_owned(),
        ];
        if self.strict_path_trust {
            args.push("--strict-path-trust".to_owned());
        }
        args
    }

    pub fn validate(&self) -> Result<(), ZwordMcpError> {
        if !self.binary.is_absolute() {
            return Err(ZwordMcpError::Protocol(format!(
                "zword-mcp executable path must be absolute: {}",
                self.binary.display()
            )));
        }
        if !self.binary.is_file() {
            return Err(ZwordMcpError::Protocol(format!(
                "zword-mcp executable not found at {}",
                self.binary.display()
            )));
        }
        if self.store.as_os_str().is_empty()
            || self.import_root.as_os_str().is_empty()
            || self.state_dir.as_os_str().is_empty()
        {
            return Err(ZwordMcpError::Protocol(
                "zword-mcp launch requires non-empty store, import-root and state paths".into(),
            ));
        }
        if !self.store.is_absolute() || !self.state_dir.is_absolute() {
            return Err(ZwordMcpError::Protocol(
                "zword-mcp store and state paths must be absolute".into(),
            ));
        }
        if !self.import_root.is_dir() {
            return Err(ZwordMcpError::Protocol(format!(
                "zword-mcp import-root is not a directory: {}",
                self.import_root.display()
            )));
        }
        if self.store.starts_with(&self.import_root)
            || self.import_root.starts_with(&self.store)
            || self.state_dir.starts_with(&self.import_root)
            || self.import_root.starts_with(&self.state_dir)
        {
            return Err(ZwordMcpError::Protocol(
                "zword-mcp store/state must stay outside the bounded import-root".into(),
            ));
        }
        if self.store == self.state_dir {
            return Err(ZwordMcpError::Protocol(
                "zword-mcp store and private state must be separate folders".into(),
            ));
        }
        Ok(())
    }
}

/// Result of the live zword MCP readiness probe: server version and compact tool count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZwordMcpProbe {
    pub version: String,
    pub tools: usize,
}

/// One parsed `tools/call` reply from zword. `untrusted_text` is preserved as data only;
/// `status`/`partial`/`partial_reasons`/`complete_text` keep the server's literal values.
#[derive(Debug, Clone, PartialEq)]
pub struct ZwordResponse {
    pub is_error: bool,
    pub structured: Option<Value>,
    pub text: String,
    pub status: Option<String>,
    pub partial: Option<Value>,
    pub partial_reasons: Option<Value>,
    pub complete_text: Option<bool>,
    pub untrusted_text: Option<String>,
    pub message: Option<String>,
    error_code: Option<String>,
}

impl ZwordResponse {
    fn from_tool_result(result: &ToolResult) -> Self {
        let text = result.text();
        let value = result
            .structured
            .clone()
            .or_else(|| serde_json::from_str::<Value>(text.trim()).ok())
            .unwrap_or(Value::Null);
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let partial = value.get("partial").filter(|v| !v.is_null()).cloned();
        let partial_reasons = value
            .get("partial_reasons")
            .filter(|v| !v.is_null())
            .cloned();
        let complete_text = value.get("complete_text").and_then(Value::as_bool);
        let untrusted_text = value
            .get("untrusted_text")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let error_object = value.get("error").unwrap_or(&value);
        let error_code = error_object
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let message = error_object
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        Self {
            is_error: result.is_error,
            structured: result.structured.clone(),
            text,
            status,
            partial,
            partial_reasons,
            complete_text,
            untrusted_text,
            message,
            error_code,
        }
    }

    /// True only for a non-error complete reply: partial status, partial rows or
    /// `complete_text: false` are never presented as complete.
    pub fn is_complete(&self) -> bool {
        !self.is_error
            && self.status.as_deref() != Some("partial")
            && self.complete_text != Some(false)
            && self.partial.as_ref().is_none_or(|partial| {
                partial.is_null()
                    || partial
                        .as_array()
                        .is_some_and(|items| items.is_empty())
            })
    }

    fn into_tool_error(self, tool: &str) -> ZwordMcpError {
        ZwordMcpError::ToolFailed {
            tool: tool.to_owned(),
            code: self.error_code.clone().or_else(|| self.status.clone()),
            message: self
                .message
                .clone()
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| self.text.clone()),
        }
    }
}

/// An optional live zword MCP connection: initialized client, server info, compact tools and
/// owned child process. Dropping it closes/kills the process and removes its private probe root.
pub struct ZwordMcpConnection {
    client: Arc<Client>,
    child: Mutex<Option<Child>>,
    server: ServerInfo,
    tools: Vec<Tool>,
    notifications: Arc<Mutex<Vec<(String, Value)>>>,
    cleanup_root: Option<PathBuf>,
}

impl ZwordMcpConnection {
    /// Starts `zword-mcp` over stdio on demand (host action only, never automatic).
    ///
    /// `ZWORD_STATE_DIR` is documented by v0.2.6 (docs/agent-workflow.md line 81: "An absolute
    /// `ZWORD_STATE_DIR` overrides this location") and appears in the extracted binaries' strings
    /// ("No per-user state directory is available. Set ZWORD_STATE_DIR.").
    pub fn spawn(launch: ZwordMcpLaunch, timeout: Duration) -> Result<Self, ZwordMcpError> {
        let cleanup_root = launch.cleanup_root.clone();
        let mut cleanup_guard = CleanupDirGuard {
            root: cleanup_root.clone(),
            armed: true,
        };
        if let Err(error) = launch.validate() {
            return Err(error);
        }
        let args = launch.arguments();
        let mut command = Command::new(&launch.binary);
        command.args(&args);
        apply_minimal_child_env(
            &mut command,
            &launch.state_dir,
            TargetOs::current() == TargetOs::Windows,
        );
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::platform::process::hide_console_window(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return Err(ZwordMcpError::Transport(format!(
                    "cannot start zword-mcp: {error}"
                )));
            }
        };
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ZwordMcpError::Transport(
                "zword-mcp stdin is unavailable".into(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ZwordMcpError::Transport(
                "zword-mcp stdout is unavailable".into(),
            ));
        };
        cleanup_guard.armed = false;
        Self::from_streams(stdout, stdin, Some(child), cleanup_root, timeout)
    }

    /// Connects over arbitrary streams (stdio and in-memory tests), performs `initialize` and
    /// `tools/list`, and validates the server/version and 22-tool compact catalog.
    pub fn from_transport(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        timeout: Duration,
    ) -> Result<Self, ZwordMcpError> {
        Self::from_streams(reader, writer, None, None, timeout)
    }

    fn from_streams(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        child: Option<Child>,
        cleanup_root: Option<PathBuf>,
        timeout: Duration,
    ) -> Result<Self, ZwordMcpError> {
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let sink = notifications.clone();
        let on_notification: OnNotification = Arc::new(move |method, params| {
            locked(&sink).push((method.to_owned(), params.clone()));
        });
        let client = Arc::new(Client::new(reader, writer, on_notification));
        let mut child = child;
        let mut fail = |error: ZwordMcpError| -> ZwordMcpError {
            if let Some(mut process) = child.take() {
                let _ = process.kill();
                let _ = process.wait();
            }
            let _ = cleanup_dir(cleanup_root.as_deref());
            error
        };
        let deadline = Instant::now() + timeout;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(fail(ZwordMcpError::Timeout(format!(
                "initialize/tools/list got no answer within {} ms",
                timeout.as_millis()
            ))));
        }
        let server = match client.initialize(remaining) {
            Ok(server) => server,
            Err(error) => return Err(fail(map_client_error("initialize", error))),
        };
        if let Err(error) = validate_server_info(&server) {
            return Err(fail(error));
        }
        let tools = match client.list_tools_until(deadline) {
            Ok(tools) => tools,
            Err(error) => return Err(fail(map_client_error("tools/list", error))),
        };
        if let Err(error) = validate_compact_catalog(&tools) {
            return Err(fail(error));
        }
        Ok(Self {
            client,
            child: Mutex::new(child),
            server,
            tools,
            notifications,
            cleanup_root,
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

    pub fn notifications(&self) -> Vec<(String, Value)> {
        locked(&self.notifications).clone()
    }

    /// Verifies the live server is zword-mcp 0.2.6 with exactly the 22 compact tools.
    pub fn probe_0_2_6(&self) -> Result<ZwordMcpProbe, ZwordMcpError> {
        validate_server_info(self.server_info())?;
        validate_compact_catalog(&self.tools)?;
        Ok(ZwordMcpProbe {
            version: ZWORD_VERSION.to_owned(),
            tools: self.tools.len(),
        })
    }

    fn terminate_child(&self) {
        if let Some(mut child) = locked(&self.child).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Sends `tools/call` with a bounded timeout, without cancellation.
    pub fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ZwordResponse, ZwordMcpError> {
        let cancel = AtomicBool::new(false);
        self.call_tool_with_cancel(name, arguments, timeout, &cancel)
    }

    /// Sends `tools/call` with timeout and cancellation. A timeout or cancellation returns
    /// promptly, closes the child process and reports the honest classified error.
    pub fn call_tool_with_cancel(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<ZwordResponse, ZwordMcpError> {
        if !COMPACT_TOOLS.iter().any(|compact| *compact == name) {
            return Err(ZwordMcpError::Protocol(format!(
                "tool `{name}` is not in the 22-tool compact catalog"
            )));
        }
        if FORBIDDEN_EXECUTION_TOOLS
            .iter()
            .any(|blocked| *blocked == name)
        {
            return Err(ZwordMcpError::Protocol(format!(
                "tool `{name}` is disabled by ADA: emulation and generic invocation can reach non-compact or privileged operations"
            )));
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("debug") || lower.contains("patch") {
            return Err(ZwordMcpError::Protocol(format!(
                "tool `{name}` is a forbidden debug or patch tool"
            )));
        }
        if cancel.load(Ordering::SeqCst) {
            self.terminate_child();
            return Err(ZwordMcpError::Cancelled(name.to_owned()));
        }
        let (tx, rx) = mpsc::channel();
        let client = self.client.clone();
        let method = name.to_owned();
        let worker_name = method.clone();
        let timeout_worker = timeout;
        thread::Builder::new()
            .name("zword-mcp-call".into())
            .spawn(move || {
                let reply = client.call_tool(&worker_name, arguments, timeout_worker);
                let _ = tx.send(reply);
            })
            .map_err(|error| {
                ZwordMcpError::Transport(format!("cannot start zword MCP call thread: {error}"))
            })?;
        let started = Instant::now();
        let result = loop {
            if cancel.load(Ordering::SeqCst) {
                break Err(ZwordMcpError::Cancelled(method.clone()));
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                break Err(ZwordMcpError::Timeout(format!(
                    "{method} got no answer within {} ms",
                    timeout.as_millis()
                )));
            }
            let remaining = timeout - elapsed;
            match rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(Ok(result)) => break Ok(result),
                Ok(Err(error)) => break Err(map_client_error(&method, error)),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(ZwordMcpError::Transport(
                        "the zword MCP call stopped without a reply".into(),
                    ));
                }
            }
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.terminate_child();
                return Err(error);
            }
        };
        let response = ZwordResponse::from_tool_result(&result);
        if response.is_error {
            return Err(response.into_tool_error(name));
        }
        Ok(response)
    }
}

fn cleanup_dir(root: Option<&Path>) -> std::io::Result<()> {
    match root {
        Some(path) if path.exists() => std::fs::remove_dir_all(path),
        _ => Ok(()),
    }
}

/// Removes a private probe root on every error path until ownership moves into a live connection.
struct CleanupDirGuard {
    root: Option<PathBuf>,
    armed: bool,
}

impl Drop for CleanupDirGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = cleanup_dir(self.root.as_deref());
        }
    }
}

impl Drop for ZwordMcpConnection {
    fn drop(&mut self) {
        self.terminate_child();
        let _ = cleanup_dir(self.cleanup_root.as_deref());
    }
}

/// Events emitted by [`ZwordMcpWorker`] on its worker thread.
#[derive(Debug, Clone, PartialEq)]
pub enum ZwordMcpEvent {
    Connected {
        server: ServerInfo,
        tools: Vec<Tool>,
    },
    Response {
        request_id: u64,
        result: Result<ZwordResponse, ZwordMcpError>,
    },
    Failed {
        request_id: Option<u64>,
        error: ZwordMcpError,
    },
    Closed,
}

/// Callback delivering worker events; it runs on the worker thread and must not block.
pub type ZwordMcpNotify = Arc<dyn Fn(ZwordMcpEvent) + Send + Sync>;

enum WorkerCommand {
    Call {
        id: u64,
        name: String,
        arguments: Value,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    },
    Shutdown,
}

/// Owns a [`ZwordMcpConnection`] on a dedicated worker thread: every blocking call happens there
/// and answers arrive through [`ZwordMcpEvent`], never on the UI thread or in a render.
pub struct ZwordMcpWorker {
    tx: mpsc::Sender<WorkerCommand>,
    cancels: Arc<Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>>,
    join: Option<thread::JoinHandle<()>>,
}

impl ZwordMcpWorker {
    /// Spawns the zword MCP process and its worker thread on demand.
    pub fn spawn_host(
        launch: ZwordMcpLaunch,
        timeout: Duration,
        on_event: ZwordMcpNotify,
    ) -> Result<Self, ZwordMcpError> {
        let (tx, rx) = mpsc::channel();
        let cancels = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let cancel_map = cancels.clone();
        let cleanup_root = launch.cleanup_root.clone();
        let join_result = thread::Builder::new()
            .name("zword-mcp-worker".into())
            .spawn(move || {
                let mut cleanup_guard = CleanupDirGuard {
                    root: launch.cleanup_root.clone(),
                    armed: false,
                };
                match ZwordMcpConnection::spawn(launch, timeout) {
                    Ok(connection) => {
                        cleanup_guard.armed = false;
                        on_event(ZwordMcpEvent::Connected {
                            server: connection.server_info().clone(),
                            tools: connection.tools().to_vec(),
                        });
                        worker_loop(connection, rx, cancel_map, on_event);
                    }
                    Err(error) => {
                        cleanup_guard.armed = true;
                        on_event(ZwordMcpEvent::Failed {
                            request_id: None,
                            error,
                        });
                        on_event(ZwordMcpEvent::Closed);
                    }
                }
            });
        let join = match join_result {
            Ok(join) => join,
            Err(error) => {
                let _ = cleanup_dir(cleanup_root.as_deref());
                return Err(ZwordMcpError::Transport(format!(
                    "cannot start zword MCP worker thread: {error}"
                )));
            }
        };
        Ok(Self {
            tx,
            cancels,
            join: Some(join),
        })
    }

    /// Runs an already connected (or in-memory test) connection on a worker thread.
    pub fn from_connection(
        connection: ZwordMcpConnection,
        on_event: ZwordMcpNotify,
    ) -> Result<Self, ZwordMcpError> {
        let (tx, rx) = mpsc::channel();
        let cancels = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let cancel_map = cancels.clone();
        let join = thread::Builder::new()
            .name("zword-mcp-worker".into())
            .spawn(move || {
                on_event(ZwordMcpEvent::Connected {
                    server: connection.server_info().clone(),
                    tools: connection.tools().to_vec(),
                });
                worker_loop(connection, rx, cancel_map, on_event);
            })
            .map_err(|error| {
                ZwordMcpError::Transport(format!("cannot start zword MCP worker thread: {error}"))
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
        let result = self.tx.send(WorkerCommand::Call {
            id: request_id,
            name: name.to_owned(),
            arguments,
            timeout,
            cancel,
        });
        if result.is_err() {
            locked(&self.cancels).remove(&request_id);
        }
        result.map_err(|error| error.to_string())
    }

    pub fn cancel(&self, request_id: u64) -> bool {
        if let Some(token) = locked(&self.cancels).get(&request_id) {
            token.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    fn stop(&mut self) {
        {
            let mut cancels = locked(&self.cancels);
            for token in cancels.values() {
                token.store(true, Ordering::SeqCst);
            }
            cancels.clear();
        }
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

impl Drop for ZwordMcpWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_loop(
    connection: ZwordMcpConnection,
    rx: mpsc::Receiver<WorkerCommand>,
    cancels: Arc<Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>>,
    on_event: ZwordMcpNotify,
) {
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
                let result = connection.call_tool_with_cancel(&name, arguments, timeout, &cancel);
                locked(&cancels).remove(&id);
                on_event(ZwordMcpEvent::Response {
                    request_id: id,
                    result,
                });
            }
        }
    }
    on_event(ZwordMcpEvent::Closed);
}

