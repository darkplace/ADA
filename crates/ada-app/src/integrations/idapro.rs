//! IDA Pro bridge JSON-RPC 2.0 `BridgeClient` and orchestrator tools, ported from
//! `legacy-local/beta:src/main/idapro/bridge.ts` and `integration.ts`.
//!
//! Framing: 4-byte little-endian length prefix + UTF-8 JSON-RPC 2.0 payload.
//! Transport: Unix domain socket `rea-harness-ida.sock` on Unix; on Windows a local named pipe
//! `\\.\pipe\ada-ida-<16hex>` derived from the configured user folder (SHA-256 of the normalized
//! path) implemented with overlapped I/O in `platform::winapi::PipeStream`. The server side (IDA
//! Pro plugin or adapter) must listen on that pipe with the same framing and `rea-harness-ida-1`;
//! the pipe's ACL/security and the server side belong to that plugin or adapter, while the client
//! only connects to the derived local pipe name.
//! Queue: serialized per client (`Mutex<BridgeState>`), `ANSWER_CAP = 32 MiB`, per-call timeout,
//! and idle close after `30 s`.
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

#[cfg(unix)]
use std::os::unix::net::UnixStream;

#[cfg(unix)]
type BridgeStream = UnixStream;
#[cfg(windows)]
type BridgeStream = crate::platform::winapi::PipeStream;

#[cfg(unix)]
fn connect_stream(path: &Path) -> std::io::Result<BridgeStream> {
    UnixStream::connect(path)
}

#[cfg(windows)]
fn connect_stream(path: &Path) -> std::io::Result<BridgeStream> {
    crate::platform::winapi::PipeStream::connect(path)
}

/// Other targets keep the old honest unsupported stub.
#[cfg(not(any(unix, windows)))]
#[derive(Debug)]
struct FallbackStream;

#[cfg(not(any(unix, windows)))]
impl FallbackStream {
    fn connect(_path: &Path) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the IDA Pro bridge needs a Unix domain socket or a Windows named pipe and is not supported on this platform",
        ))
    }

    fn set_write_timeout(&self, _timeout: Option<Duration>) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "stream timeouts are not supported on this platform",
        ))
    }

    fn set_read_timeout(&self, _timeout: Option<Duration>) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "stream timeouts are not supported on this platform",
        ))
    }
}

#[cfg(not(any(unix, windows)))]
impl Read for FallbackStream {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the IDA Pro bridge is not supported on this platform",
        ))
    }
}

#[cfg(not(any(unix, windows)))]
impl Write for FallbackStream {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the IDA Pro bridge is not supported on this platform",
        ))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the IDA Pro bridge is not supported on this platform",
        ))
    }
}

#[cfg(not(any(unix, windows)))]
type BridgeStream = FallbackStream;
#[cfg(not(any(unix, windows)))]
fn connect_stream(path: &Path) -> std::io::Result<BridgeStream> {
    FallbackStream::connect(path)
}

use ada_llm::chat::{FunctionSpec, ToolSpec};
use serde_json::{Value, json};

/// Largest response frame accepted from the bridge (`legacy bridge.ts:10`).
pub const ANSWER_CAP: usize = 32 * 1024 * 1024;
/// Inactivity window after which the kept socket is closed (`legacy bridge.ts:11`).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Default call timeout (`legacy integration.ts:27`).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(240);
pub const PING_TIMEOUT: Duration = Duration::from_secs(3);

pub const PLUGIN_VERSION: &str = "rea-harness-ida-1";
pub const PLUGIN_ENTRY: &str = "rea_harness_ida_plugin.py";
pub const PLUGIN_PACKAGE: &str = "rea_harness_ida";
/// Unix domain socket file name; Windows derives a named pipe via [`pipe_name`] instead.
#[cfg(not(windows))]
pub const SOCKET_NAME: &str = "rea-harness-ida.sock";

/// Tool prefix exposed in the orchestrator turn so `status` and other names never collide with
/// native tools.
pub const TOOL_PREFIX: &str = "ida_";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct BridgeError {
    pub message: String,
    pub code: Option<i64>,
}

impl BridgeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
        }
    }

    pub fn with_code(message: impl Into<String>, code: Option<i64>) -> Self {
        Self {
            message: message.into(),
            code,
        }
    }
}

struct BridgeState {
    stream: Option<BridgeStream>,
    last_used: Option<Instant>,
    next_id: u64,
}

/// Serialized bridge JSON-RPC 2.0 client (Unix socket or Windows named pipe) with 4-byte LE
/// framing, 32 MiB answer cap, per-call timeout and 30 s idle close.
#[derive(Clone)]
pub struct BridgeClient {
    path: PathBuf,
    timeout: Duration,
    idle: Duration,
    engine: String,
    peer: String,
    state: Arc<Mutex<BridgeState>>,
}

impl BridgeClient {
    pub fn new(path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            path: path.into(),
            timeout,
            idle: IDLE_TIMEOUT,
            engine: "IDA Pro".into(),
            peer: "The IDA Pro plugin".into(),
            state: Arc::new(Mutex::new(BridgeState {
                stream: None,
                last_used: None,
                next_id: 1,
            })),
        }
    }

    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    /// Actionable connection error: on Unix names the socket path; on Windows names the named
    /// pipe and the plugin/adapter requirement without mentioning Unix sockets.
    fn connect_error(&self, path: &Path, error: std::io::Error) -> String {
        #[cfg(windows)]
        {
            format!(
                "{} is not answering on {}. A Windows-compatible plugin or adapter must listen on that named pipe with the 4-byte little-endian JSON-RPC 2.0 framing and version {}: {error}",
                self.peer,
                path.display(),
                PLUGIN_VERSION
            )
        }
        #[cfg(not(windows))]
        {
            format!("{} is not answering on {}: {error}", self.peer, path.display())
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.stream = None;
            guard.last_used = None;
        }
    }

    /// Calls one JSON-RPC 2.0 method, serialized behind any in-flight call on this bridge.
    pub fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, BridgeError> {
        let limit = timeout.unwrap_or(self.timeout);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(last) = guard.last_used
            && last.elapsed() >= self.idle
        {
            guard.stream = None;
            guard.last_used = None;
        }
        if guard.stream.is_none() {
            let stream = connect_stream(&self.path)
                .map_err(|e| BridgeError::new(self.connect_error(&self.path, e)))?;
            guard.stream = Some(stream);
        }
        let id = guard.next_id;
        guard.next_id = guard.next_id.wrapping_add(1).max(1);
        let frame = encode_frame(id, method, params)?;
        let stream = guard.stream.as_mut().ok_or_else(|| {
            BridgeError::new(format!("{} connection is not available", self.peer))
        })?;
        let _ = stream.set_write_timeout(Some(limit));
        let _ = stream.set_read_timeout(Some(limit));

        let send_result = (|| -> Result<Value, BridgeError> {
            stream.write_all(&frame).map_err(|e| {
                BridgeError::new(format!("{} closed the connection: {e}", self.peer))
            })?;
            let _ = stream.flush();
            loop {
                let raw = read_frame(stream, ANSWER_CAP).map_err(|err| {
                    if err.message.contains("timed out") || err.message.contains("WouldBlock") {
                        BridgeError::new(format!(
                            "{} did not answer {method} within {} s.",
                            self.engine,
                            limit.as_secs().max(1)
                        ))
                    } else {
                        err
                    }
                })?;
                let msg: Value = serde_json::from_slice(&raw).map_err(|_| {
                    BridgeError::new("The bridge answered with something that is not JSON.")
                })?;
                if msg.get("id").and_then(Value::as_u64) != Some(id) {
                    continue;
                }
                if let Some(error) = msg.get("error").filter(|v| !v.is_null()) {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("The bridge answered with an error.");
                    let code = error.get("code").and_then(Value::as_i64);
                    return Err(BridgeError::with_code(message, code));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        })();

        match send_result {
            Ok(value) => {
                guard.last_used = Some(Instant::now());
                let idle = self.idle;
                let state = self.state.clone();
                let stamp = guard.last_used;
                let _ = std::thread::Builder::new()
                    .name("ida-bridge-idle".into())
                    .spawn(move || {
                        std::thread::sleep(idle);
                        if let Ok(mut guard) = state.lock()
                            && guard.last_used == stamp
                        {
                            guard.stream = None;
                            guard.last_used = None;
                        }
                    });
                Ok(value)
            }
            Err(error) => {
                // Drop the socket on transport/protocol error so a late answer cannot bleed into
                // the next call.
                guard.stream = None;
                guard.last_used = None;
                Err(error)
            }
        }
    }
}

/// Encodes one JSON-RPC 2.0 request with a 4-byte little-endian byte-length prefix.
pub fn encode_frame(id: u64, method: &str, params: Value) -> Result<Vec<u8>, BridgeError> {
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .map_err(|e| BridgeError::new(format!("Could not encode JSON-RPC request: {e}")))?;
    if body.len() > ANSWER_CAP {
        return Err(BridgeError::new(format!(
            "The bridge request is larger than {} MB.",
            ANSWER_CAP / (1024 * 1024)
        )));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| BridgeError::new("The bridge request exceeds 32-bit framing."))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Reads one 4-byte little-endian length-prefixed frame, enforcing `cap`.
pub fn read_frame(reader: &mut impl Read, cap: usize) -> Result<Vec<u8>, BridgeError> {
    let mut header = [0_u8; 4];
    reader.read_exact(&mut header).map_err(|e| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            BridgeError::new(format!("bridge read timed out: {e}"))
        } else {
            BridgeError::new(format!("The IDA Pro plugin closed the connection: {e}"))
        }
    })?;
    let len = u32::from_le_bytes(header) as usize;
    if len > cap {
        return Err(BridgeError::new(format!(
            "The bridge's answer is larger than {} MB.",
            cap / (1024 * 1024)
        )));
    }
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body).map_err(|e| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            BridgeError::new(format!("bridge read timed out: {e}"))
        } else {
            BridgeError::new(format!("The IDA Pro plugin closed the connection: {e}"))
        }
    })?;
    Ok(body)
}

/// Resolves IDA Pro's user folder (`settings.integrations["ida-pro"].config.userDir` or `~/.idapro`).
pub fn user_dir(settings: &Value) -> Option<PathBuf> {
    if let Some(configured) = super::setting(settings, "ida-pro", "userDir") {
        return Some(PathBuf::from(configured));
    }
    std::env::home_dir().map(|home| home.join(".idapro"))
}

/// Normalizes a configured IDA Pro user folder for the Windows pipe name: trim the ends,
/// replace `\` with `/`, drop trailing `/` and lowercase ASCII. Pure and host-independent.
fn normalize_pipe_dir(dir: &Path) -> String {
    let raw = dir.to_string_lossy();
    let mut normalized = raw.trim().replace('\\', "/");
    while normalized.ends_with('/') {
        normalized.pop();
    }
    normalized.make_ascii_lowercase();
    normalized
}

/// The documented Windows named pipe name for an IDA Pro user folder:
/// `\\.\pipe\ada-ida-<first 16 lowercase SHA-256 hex chars of the normalized path>`. Pure so it
/// can be tested from any host; the plugin/adapter must listen on this exact pipe.
pub fn pipe_name(dir: &Path) -> String {
    let digest = Sha256::digest(normalize_pipe_dir(dir).as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!(r"\\.\pipe\ada-ida-{hex}")
}

pub fn socket_path(dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(pipe_name(dir))
    }
    #[cfg(not(windows))]
    {
        dir.join(SOCKET_NAME)
    }
}

/// Shared pool of `BridgeClient` instances keyed by socket path so calls stay serialized.
fn bridge_for(path: &Path) -> BridgeClient {
    static POOL: OnceLock<Mutex<std::collections::HashMap<PathBuf, BridgeClient>>> =
        OnceLock::new();
    let pool = POOL.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut guard = pool.lock().unwrap_or_else(|p| p.into_inner());
    guard
        .entry(path.to_path_buf())
        .or_insert_with(|| BridgeClient::new(path, CALL_TIMEOUT))
        .clone()
}

pub fn ping(settings: &Value) -> Result<Value, BridgeError> {
    let dir = user_dir(settings)
        .ok_or_else(|| BridgeError::new("No IDA Pro user folder configured."))?;
    let path = socket_path(&dir);
    bridge_for(&path).call("ping", json!({}), Some(PING_TIMEOUT))
}

struct IdaToolDef {
    name: &'static str,
    description: &'static str,
    parameters: fn() -> Value,
}

fn empty_params() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn free_params() -> Value {
    json!({ "type": "object", "additionalProperties": true })
}

const CATALOG: &[IdaToolDef] = &[
    IdaToolDef {
        name: "status",
        description: "Check whether IDA Pro and its plugin are connected, their versions, and the open database's metadata.",
        parameters: empty_params,
    },
    IdaToolDef {
        name: "server_health",
        description: "The IDA Pro plugin's health and the open database's state: path, auto-analysis, decompiler.",
        parameters: empty_params,
    },
    IdaToolDef {
        name: "int_convert",
        description: "Convert numbers between hex, decimal, binary and ASCII via IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "list_funcs",
        description: "List functions in the open IDA Pro database with optional glob filter and offset/count paging.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "func_query",
        description: "Query functions in IDA Pro by name, size and type, sorted and paged.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "decompile",
        description: "Decompile one or more functions in IDA Pro (Hex-Rays pseudocode).",
        parameters: free_params,
    },
    IdaToolDef {
        name: "disasm",
        description: "Disassemble instructions or functions in the open IDA Pro database.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "xrefs_to",
        description: "Find cross-references to addresses or symbols in IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "find",
        description: "Search strings, immediates, data references or code references in IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "insn_query",
        description: "Find instructions by mnemonic and operands in IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "type_query",
        description: "Query local types in IDA Pro with declarations, members and relationships.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "read_struct",
        description: "Read a structure's fields at an address in IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "stack_frame",
        description: "Inspect stack variables of functions in IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "get_bytes",
        description: "Read raw bytes from the open IDA Pro database.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "get_int",
        description: "Read typed integers (i8, u16, i32le, u64be, etc.) from IDA Pro.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "get_string",
        description: "Read strings from addresses in the open IDA Pro database.",
        parameters: free_params,
    },
    IdaToolDef {
        name: "get_global_value",
        description: "Read global variable values by address or name in IDA Pro.",
        parameters: free_params,
    },
];

pub fn enabled(settings: &Value) -> bool {
    settings["integrations"]["ida-pro"]["enabled"]
        .as_bool()
        .unwrap_or(false)
}

/// Checks `settings.integrations["ida-pro"].tools.<short_name>` (or prefixed name); absent = `true`.
pub fn tool_enabled(settings: &Value, short_name: &str) -> bool {
    if !enabled(settings) {
        return false;
    }
    let tools = &settings["integrations"]["ida-pro"]["tools"];
    if let Some(v) = tools.get(short_name).and_then(Value::as_bool) {
        return v;
    }
    let prefixed = format!("{TOOL_PREFIX}{short_name}");
    tools.get(&prefixed).and_then(Value::as_bool).unwrap_or(true)
}

pub fn short_name(tool_name: &str) -> Option<&'static str> {
    let stripped = tool_name.strip_prefix(TOOL_PREFIX)?;
    CATALOG
        .iter()
        .find(|def| def.name == stripped)
        .map(|def| def.name)
}

pub fn turn_tools(settings: &Value) -> Vec<ToolSpec> {
    if !enabled(settings) {
        return Vec::new();
    }
    CATALOG
        .iter()
        .filter(|def| tool_enabled(settings, def.name))
        .map(|def| ToolSpec {
            kind: "function".into(),
            function: FunctionSpec {
                name: format!("{TOOL_PREFIX}{}", def.name),
                description: format!("IDA Pro: {}", def.description),
                parameters: (def.parameters)(),
            },
        })
        .collect()
}

pub fn invoke(settings: &Value, tool_name: &str, arguments: &str) -> Result<Value, String> {
    let Some(short) = short_name(tool_name) else {
        return Err(format!("Unknown IDA Pro tool `{tool_name}`."));
    };
    if !tool_enabled(settings, short) {
        return Err(format!("IDA Pro tool `{short}` is disabled in Settings."));
    }
    let params: Value = if arguments.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(arguments).map_err(|e| format!("Invalid tool arguments: {e}"))?
    };
    let dir = user_dir(settings)
        .ok_or_else(|| "No IDA Pro user directory configured.".to_owned())?;
    let client = bridge_for(&socket_path(&dir));
    if short == "status" {
        return match client.call("ping", json!({}), Some(PING_TIMEOUT)) {
            Ok(pong) => {
                let db = client
                    .call("get_database", json!({}), Some(Duration::from_secs(10)))
                    .ok();
                Ok(json!({
                    "connected": pong.get("version").and_then(Value::as_str) == Some(PLUGIN_VERSION),
                    "idaVersion": pong.get("ida").cloned().unwrap_or(Value::Null),
                    "pythonVersion": pong.get("python").cloned().unwrap_or(Value::Null),
                    "pluginVersion": pong.get("version").cloned().unwrap_or(Value::Null),
                    "database": db.unwrap_or(Value::Null),
                    "tools": CATALOG.iter().map(|d| d.name).collect::<Vec<_>>(),
                }))
            }
            Err(err) => Ok(json!({
                "connected": false,
                "error": err.message,
                "tools": CATALOG.iter().map(|d| d.name).collect::<Vec<_>>(),
            })),
        };
    }
    client
        .call(short, params, Some(CALL_TIMEOUT))
        .map_err(|e| e.message)
}


