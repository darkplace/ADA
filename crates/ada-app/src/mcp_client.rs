//! A Model Context Protocol client: JSON-RPC 2.0, one message per line, over any pair of byte
//! streams. The plugin supervisor gives it a child's stdout and stdin; the tests give it an
//! in-memory fake.
//!
//! One reader thread owns the input. It parses every line and does one of three things: a response
//! goes to the caller that holds its id, a notification goes to the handler, and a request from
//! the server is answered (`ping`) or refused (`method not found`) so the server never waits for
//! a client that cannot serve it. When the input ends, every waiting caller fails with
//! [`Error::Closed`] and so does every later request.
//!
//! Requests block the calling thread, never the reader: call them from a worker thread, not from
//! the UI thread. A request that times out stays only a failed request (the server is told with
//! `notifications/cancelled`); closing the stream is the owner's decision.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

/// The protocol revision the client asks for. The server answers with the one it speaks; anything
/// outside [`SUPPORTED`] fails the handshake instead of being guessed at.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// A `tools/list` that keeps returning a cursor is cut here.
const MAX_PAGES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The stream ended: the server exited or closed its output.
    #[error("the MCP server closed the connection")]
    Closed,
    #[error("{method} got no answer within {millis} ms")]
    Timeout { method: String, millis: u128 },
    /// The server answered with a JSON-RPC error.
    #[error("{message} (code {code})")]
    Rpc { code: i64, message: String },
    #[error("cannot write to the MCP server: {0}")]
    Write(String),
    /// The server answered, but not with what the protocol says.
    #[error("invalid MCP response: {0}")]
    Protocol(String),
}

/// What the server said about itself in `initialize`.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerInfo {
    pub protocol_version: String,
    pub name: String,
    pub version: String,
    pub capabilities: Value,
}

/// One entry of `tools/list`. The input schema stays raw: this layer does not interpret it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// The result of `tools/call`. `is_error` is the tool's own failure (`isError`), distinct from a
/// protocol [`Error`].
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub is_error: bool,
    pub content: Vec<Value>,
    pub structured: Option<Value>,
}

impl ToolResult {
    /// The text blocks of the content, joined with newlines.
    pub fn text(&self) -> String {
        let parts: Vec<&str> = self
            .content
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect();
        parts.join("\n")
    }
}

/// Called from the reader thread for every server notification: its method and its params
/// (`null` when absent). It must not block.
pub type OnNotification = Arc<dyn Fn(&str, &Value) + Send + Sync>;

type Reply = Result<Value, Error>;

#[derive(Default)]
struct Shared {
    pending: HashMap<u64, mpsc::Sender<Reply>>,
    closed: bool,
    /// Why the reader stopped, when it was not a plain end of stream (for example a line past
    /// the configured limit). Later requests get this protocol error instead of a silent close.
    fatal: Option<String>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Client {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    shared: Arc<Mutex<Shared>>,
    next_id: AtomicU64,
}

/// The largest line a client accepts by default (8 MiB). Callers with a larger bounded protocol
/// (Sculta inline images) use [`Client::with_max_line_bytes`].
pub const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;

impl Client {
    /// Starts the reader thread on `reader`; `writer` carries every message the client sends.
    pub fn new(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        on_notification: OnNotification,
    ) -> Self {
        Self::with_max_line_bytes(reader, writer, on_notification, MAX_LINE_BYTES)
    }

    /// Like [`Client::new`] with an explicit per-line bound. A line past it fails every waiting
    /// request with `Error::Protocol` instead of closing the stream without a reason.
    pub fn with_max_line_bytes(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        on_notification: OnNotification,
        max_line_bytes: u64,
    ) -> Self {
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(Box::new(writer)));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (thread_shared, thread_writer) = (shared.clone(), writer.clone());
        let max_line_bytes = max_line_bytes.max(1024);
        let spawned = std::thread::Builder::new()
            .name("mcp-reader".into())
            .spawn(move || {
                read_loop(
                    reader,
                    &thread_shared,
                    &thread_writer,
                    &on_notification,
                    max_line_bytes,
                )
            });
        if spawned.is_err() {
            locked(&shared).closed = true;
        }
        Self {
            writer,
            shared,
            next_id: AtomicU64::new(1),
        }
    }

    /// True once the input ended. A client never reopens.
    pub fn is_closed(&self) -> bool {
        locked(&self.shared).closed
    }

    /// Sends a request and waits at most `timeout` for the answer carrying its id.
    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, Error> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        {
            let mut shared = locked(&self.shared);
            if shared.closed {
                return match &shared.fatal {
                    Some(message) => Err(Error::Protocol(message.clone())),
                    None => Err(Error::Closed),
                };
            }
            shared.pending.insert(id, tx);
        }
        let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        if let Err(error) = self.write(&message) {
            locked(&self.shared).pending.remove(&id);
            return Err(error);
        }
        match rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::Closed),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                locked(&self.shared).pending.remove(&id);
                let _ = self.notify(
                    "notifications/cancelled",
                    json!({ "requestId": id, "reason": "client timeout" }),
                );
                Err(Error::Timeout {
                    method: method.to_owned(),
                    millis: timeout.as_millis(),
                })
            }
        }
    }

    /// Sends a notification (a message with no id and no answer).
    pub fn notify(&self, method: &str, params: Value) -> Result<(), Error> {
        let mut message = json!({ "jsonrpc": "2.0", "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        self.write(&message)
    }

    fn write(&self, message: &Value) -> Result<(), Error> {
        write_line(&self.writer, message).map_err(|error| Error::Write(error.to_string()))
    }

    /// `initialize` followed by `notifications/initialized`. The server's protocol revision must be
    /// one of [`SUPPORTED`].
    pub fn initialize(&self, timeout: Duration) -> Result<ServerInfo, Error> {
        self.initialize_protocol(PROTOCOL_VERSION, timeout)
    }

    /// `initialize` asking for one specific protocol revision, followed by
    /// `notifications/initialized`. The revision the server answers with must still be one of
    /// [`SUPPORTED`].
    pub fn initialize_protocol(
        &self,
        protocol_version: &str,
        timeout: Duration,
    ) -> Result<ServerInfo, Error> {
        let result = self.request(
            "initialize",
            json!({
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": { "name": "ada", "version": env!("CARGO_PKG_VERSION") },
            }),
            timeout,
        )?;
        let info = parse_server_info(&result)?;
        self.notify("notifications/initialized", Value::Null)?;
        Ok(info)
    }

    /// Every tool the server lists, following `nextCursor` pages. The timeout bounds the whole
    /// listing, not each page.
    pub fn list_tools(&self, timeout: Duration) -> Result<Vec<Tool>, Error> {
        self.list_tools_until(Instant::now() + timeout)
    }

    /// Every tool the server lists, following `nextCursor` pages until `deadline`. The remaining
    /// time is recomputed before every page, so a slow paginated server cannot multiply the
    /// timeout.
    pub fn list_tools_until(&self, deadline: Instant) -> Result<Vec<Tool>, Error> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let now = Instant::now();
            if now >= deadline {
                return Err(Error::Timeout {
                    method: "tools/list".into(),
                    millis: 0,
                });
            }
            let remaining = deadline - now;
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => Value::Null,
            };
            let page = self.request("tools/list", params, remaining)?;
            let entries = page["tools"]
                .as_array()
                .ok_or_else(|| Error::Protocol("tools/list has no `tools` array".into()))?;
            for entry in entries {
                tools.push(parse_tool(entry)?);
            }
            match page["nextCursor"].as_str().filter(|c| !c.is_empty()) {
                Some(next) => cursor = Some(next.to_owned()),
                None => return Ok(tools),
            }
        }
        Err(Error::Protocol(format!(
            "tools/list did not end after {MAX_PAGES} pages"
        )))
    }

    pub fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ToolResult, Error> {
        let params = json!({ "name": name, "arguments": arguments });
        let result = self.request("tools/call", params, timeout)?;
        let content = match &result["content"] {
            Value::Array(blocks) => blocks.clone(),
            Value::Null => Vec::new(),
            _ => {
                return Err(Error::Protocol(
                    "tools/call `content` is not an array".into(),
                ));
            }
        };
        Ok(ToolResult {
            is_error: result["isError"].as_bool().unwrap_or(false),
            content,
            structured: result.get("structuredContent").cloned(),
        })
    }

}

fn parse_server_info(result: &Value) -> Result<ServerInfo, Error> {
    let version = result["protocolVersion"]
        .as_str()
        .ok_or_else(|| Error::Protocol("initialize has no protocolVersion".into()))?;
    if !SUPPORTED.contains(&version) {
        return Err(Error::Protocol(format!(
            "the server speaks protocol {version}; this client supports {}",
            SUPPORTED.join(", ")
        )));
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    Ok(ServerInfo {
        protocol_version: version.to_owned(),
        name: text(&result["serverInfo"]["name"]),
        version: text(&result["serverInfo"]["version"]),
        capabilities: result["capabilities"].clone(),
    })
}

fn parse_tool(entry: &Value) -> Result<Tool, Error> {
    let name = entry["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| Error::Protocol("a listed tool has no name".into()))?;
    Ok(Tool {
        name: name.to_owned(),
        description: entry["description"].as_str().unwrap_or_default().to_owned(),
        input_schema: entry["inputSchema"].clone(),
    })
}

fn write_line(writer: &Mutex<Box<dyn Write + Send>>, message: &Value) -> std::io::Result<()> {
    let mut line = message.to_string();
    line.push('\n');
    let mut writer = locked(writer);
    writer.write_all(line.as_bytes())?;
    writer.flush()
}


fn bounded_line_max(
    reader: &mut impl BufRead,
    line: &mut String,
    max_line_bytes: u64,
) -> std::io::Result<usize> {
    let count = reader.take(max_line_bytes + 1).read_line(line)?;
    if count as u64 > max_line_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("MCP line exceeds {max_line_bytes} bytes"),
        ));
    }
    Ok(count)
}

fn read_loop(
    reader: impl Read,
    shared: &Mutex<Shared>,
    writer: &Mutex<Box<dyn Write + Send>>,
    on_notification: &OnNotification,
    max_line_bytes: u64,
) {
    let mut lines = BufReader::new(reader);
    let mut line = String::new();
    let mut fatal: Option<String> = None;
    loop {
        line.clear();
        match bounded_line_max(&mut lines, &mut line, max_line_bytes) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    fatal = Some(error.to_string());
                }
                break;
            }
        }
        // A line that is not JSON is not the protocol's (a stray log line); skip it.
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        route(&message, shared, writer, on_notification);
    }
    let mut shared = locked(shared);
    shared.closed = true;
    if let Some(message) = fatal {
        shared.fatal = Some(message.clone());
        let error = Error::Protocol(message);
        for (_, sender) in shared.pending.drain() {
            let _ = sender.send(Err(error.clone()));
        }
    } else {
        // Dropping the senders wakes every waiting caller with `Closed`.
        shared.pending.clear();
    }
}

fn route(
    message: &Value,
    shared: &Mutex<Shared>,
    writer: &Mutex<Box<dyn Write + Send>>,
    on_notification: &OnNotification,
) {
    let method = message["method"].as_str();
    let id = message.get("id").filter(|id| !id.is_null());
    match (method, id) {
        (Some(method), Some(id)) => {
            let mut reply = Map::new();
            reply.insert("jsonrpc".into(), json!("2.0"));
            reply.insert("id".into(), id.clone());
            if method == "ping" {
                reply.insert("result".into(), json!({}));
            } else {
                reply.insert(
                    "error".into(),
                    json!({ "code": -32601, "message": format!("method not found: {method}") }),
                );
            }
            let _ = write_line(writer, &Value::Object(reply));
        }
        (Some(method), None) => on_notification(method, &message["params"]),
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else { return };
            let sender = locked(shared).pending.remove(&id);
            let Some(sender) = sender else { return };
            let reply = match message.get("error") {
                Some(error) => Err(Error::Rpc {
                    code: error["code"].as_i64().unwrap_or(0),
                    message: error["message"]
                        .as_str()
                        .unwrap_or("unknown error")
                        .to_owned(),
                }),
                None => Ok(message["result"].clone()),
            };
            let _ = sender.send(reply);
        }
        (None, None) => {}
    }
}

