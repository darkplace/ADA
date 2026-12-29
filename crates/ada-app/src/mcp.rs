//! The MCP server for the board and memory: `ada --mcp`, JSON-RPC 2.0 over stdio, one message per
//! line.
//!
//! It does not talk to the app or open a socket: the process opens the same files as the app and
//! the agents (`<project>/.ada/board.json` and `<data>/memory/memory.json`), with the same
//! lock and atomic rename guarantees. The project is chosen with `--project` and, if absent, is the
//! current folder; the data directory is the app's (`ada_store::paths`, resolved per OS)
//! or the one given by `--data-dir`.
//!
//! Tools:
//!
//! | Tool | Parameters | Returns |
//! |---|---|---|
//! | `board_list_tasks` | — | `{ "tasks": [Task] }` |
//! | `board_next_task` | — | `{ "task": Task \| null }` |
//! | `board_whoami` | — | `{ "token": string, "label"?: string }` |
//! | `board_claim_task` | `taskId` | `{ "task": Task }` |
//! | `board_create_task` | `title`, `id?`, `status?`, `priority?`, `dependencies?`, `blocked?` | `{ "task": Task }` |
//! | `board_update_task` | `taskId`, `title?`, `status?`, `priority?`, `dependencies?`, `blocked?` | `{ "task": Task }` |
//! | `board_comment_task` | `taskId`, `body` | `{ "task": Task }` |
//! | `memory_search` | `query` | `{ "entries": [Entry] }` |
//! | `memory_read` | `title` | `{ "entry": Entry }` |
//! | `memory_write` | `title`, `content`, `tags?` | `{ "entry": Entry }` |
//!
//! Invalid arguments (a missing field, wrong type or unknown tool) produce a JSON-RPC
//! `-32602` error. A store state that prevents the operation, such as a lost claim, produces
//! a result with `isError: true`.
//! A malformed (`-32600`) or unreadable (`-32700`) request does not end the server.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::board::{self, Draft, Patch, Status, Store};
use crate::memory::Memory;

/// The protocol revision `initialize` answers when the client does not request another.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// The revisions this server understands; a request for another is answered with the latest.
pub const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;
const SERVER_NAME: &str = "ada-board-memory";

pub const USAGE: &str = "\
Usage: ada --mcp [--project <folder>] [--data-dir <folder>]

Stdio MCP server for the ADA board and memory. It opens no window and uses no network:
it reads and writes <project>/.ada/board.json and <data>/memory/memory.json directly.

  --project <folder>   board project (default: the current folder)
  --data-dir <folder>  ADA data directory (default: the app's data folder)
  -h, --help            this help

ADA_MCP_LABEL sets the client's informational label.";

/// Runs `ada --mcp` with the arguments after the subcommand and returns the exit code.
pub fn run() -> i32 {
    match parse_args(std::env::args().skip(2)) {
        Ok(Launch::Help) => {
            println!("{USAGE}");
            0
        }
        Ok(Launch::Serve { project, data_dir }) => serve_stdio(project, data_dir),
        Err(message) => {
            eprintln!("ada --mcp: {message}");
            eprintln!("{USAGE}");
            2
        }
    }
}

fn serve_stdio(project: PathBuf, data_dir: Option<PathBuf>) -> i32 {
    let dir = data_dir.map_or_else(ada_store::data_dir_from_env, Ok);
    let server = Server::with_label(
        Store::new(project),
        dir.map(Memory::new).map_err(|error| error.to_string()),
        std::env::var("ADA_MCP_LABEL").ok(),
    );
    server.serve(std::io::stdin().lock(), std::io::stdout().lock())
}

enum Launch {
    Help,
    Serve {
        project: PathBuf,
        data_dir: Option<PathBuf>,
    },
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Launch, String> {
    let mut project = None;
    let mut data_dir = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Launch::Help),
            "--project" => {
                let dir = args.next().ok_or("--project needs a folder")?;
                project = Some(PathBuf::from(dir));
            }
            "--data-dir" => {
                let dir = args.next().ok_or("--data-dir needs a folder")?;
                data_dir = Some(PathBuf::from(dir));
            }
            other => return Err(format!("unknown argument: {other:?}")),
        }
    }
    let project = match project {
        Some(project) => project,
        None => std::env::current_dir()
            .map_err(|error| format!("could not resolve the current folder: {error}"))?,
    };
    if !project.is_dir() {
        return Err(format!("{} is not a folder", project.display()));
    }
    Ok(Launch::Serve { project, data_dir })
}

pub struct Server {
    board: Store,
    memory: Result<Memory, String>,
    token: String,
    label: Option<String>,
}

impl Server {
    pub fn new(board: Store, memory: Result<Memory, String>) -> Self {
        Self::with_label(board, memory, None)
    }

    fn with_label(board: Store, memory: Result<Memory, String>, label: Option<String>) -> Self {
        Self {
            board,
            memory,
            token: uuid::Uuid::new_v4().simple().to_string(),
            label: label
                .map(|label| {
                    let label = label.trim();
                    let end = label
                        .char_indices()
                        .nth(board::MAX_AUTHOR)
                        .map_or(label.len(), |(index, _)| index);
                    label[..end].trim_end().to_owned()
                })
                .filter(|label| !label.is_empty()),
        }
    }

    /// Protocol loop: one request per line, one response per request. Notifications
    /// (without `id`) are not answered. A line that is not UTF-8, is not JSON or exceeds 8 MiB is
    /// answered with `-32700` and the server keeps reading: a broken client cannot bring down the
    /// local process.
    pub fn serve(&self, input: impl Read, output: impl Write) -> i32 {
        let mut reader = BufReader::new(input);
        let mut writer = output;
        let mut line = Vec::new();
        loop {
            let reply = match bounded_line(&mut reader, &mut line) {
                Ok(0) => return 0,
                Ok(_) => {
                    if line.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    match std::str::from_utf8(&line) {
                        Ok(text) => match serde_json::from_str::<Value>(text.trim()) {
                            Ok(message) => self.handle(&message),
                            Err(error) => Some(error_reply(
                                &Value::Null,
                                -32700,
                                &format!("could not read the message: {error}"),
                            )),
                        },
                        Err(error) => Some(error_reply(
                            &Value::Null,
                            -32700,
                            &format!("the message is not valid UTF-8: {error}"),
                        )),
                    }
                }
                Err(LineError::TooLong) => Some(error_reply(
                    &Value::Null,
                    -32700,
                    "the MCP line exceeds 8 MiB",
                )),
                Err(LineError::Io(error)) => {
                    eprintln!("ada --mcp: {error}");
                    return 1;
                }
            };
            let Some(reply) = reply else {
                continue;
            };
            let mut text = reply.to_string();
            text.push('\n');
            if let Err(error) = writer
                .write_all(text.as_bytes())
                .and_then(|()| writer.flush())
            {
                eprintln!("ada --mcp: could not respond: {error}");
                return 1;
            }
        }
    }

    /// A request already read; `None` for a valid notification.
    ///
    /// A message with `id` is a request: without a text `method`, with a null `id` or one of a type
    /// that is neither text nor number, or without `"jsonrpc":"2.0"`, it answers `-32600` with a null `id` when
    /// the id cannot be correlated. A message without `id` is only ignored if it is a
    /// notification with a text method.
    fn handle(&self, message: &Value) -> Option<Value> {
        let Some(object) = message.as_object() else {
            return Some(error_reply(
                &Value::Null,
                -32600,
                "the request must be a JSON-RPC object",
            ));
        };
        let Some(id) = object.get("id") else {
            return match object.get("method").and_then(Value::as_str) {
                Some(_) => None,
                None => Some(error_reply(
                    &Value::Null,
                    -32600,
                    "missing `method` or it is not text",
                )),
            };
        };
        let reply_id = match id {
            Value::String(_) | Value::Number(_) => id.clone(),
            _ => {
                return Some(error_reply(
                    &Value::Null,
                    -32600,
                    "`id` must be text or a number",
                ));
            }
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_reply(&reply_id, -32600, "`jsonrpc` must be \"2.0\""));
        }
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(error_reply(
                &reply_id,
                -32600,
                "missing `method` or it is not text",
            ));
        };
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        let reply = match self.dispatch(method, &params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": reply_id, "result": result }),
            Err(error) => error_reply(&reply_id, error.code, &error.message),
        };
        Some(reply)
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, RpcError> {
        match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                let version = requested
                    .filter(|version| SUPPORTED.contains(version))
                    .unwrap_or(PROTOCOL_VERSION);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools()),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid("tools/call needs the tool name"))?;
                let arguments = match params.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(value) => value.clone(),
                };
                if !arguments.is_object() {
                    return Err(RpcError::invalid("arguments must be an object"));
                }
                match self.call_tool(name, &arguments) {
                    Ok(structured) => Ok(tool_result(&structured)),
                    Err(Failure::Invalid(message)) => Err(RpcError::invalid(message)),
                    Err(Failure::Failed(message)) => Ok(tool_error(&message)),
                }
            }
            other => Err(RpcError {
                code: -32601,
                message: format!("unsupported method: {other}"),
            }),
        }
    }

    fn call_tool(&self, name: &str, args: &Value) -> Result<Value, Failure> {
        match name {
            "board_list_tasks" => {
                let tasks = self.board.tasks()?;
                Ok(json!({ "tasks": tasks }))
            }
            "board_next_task" => {
                let task = self.board.next()?;
                Ok(json!({ "task": task }))
            }
            "board_whoami" => {
                let mut identity = json!({ "token": self.token });
                if let Some(label) = &self.label {
                    identity["label"] = json!(label);
                }
                Ok(identity)
            }
            "board_claim_task" => {
                let task_id = required_str(args, "taskId")?;
                let task = self.board.claim(&task_id, &self.token)?;
                Ok(json!({ "task": task }))
            }
            "board_create_task" => {
                let status = status_arg(args)?.unwrap_or_default();
                let draft = Draft {
                    id: optional_str(args, "id")?,
                    title: required_str(args, "title")?,
                    status: Some(status),
                    priority: optional_i32(args, "priority")?,
                    dependencies: optional_strings(args, "dependencies")?.unwrap_or_default(),
                    blocked: optional_bool(args, "blocked")?.unwrap_or(false),
                    owner: (status != Status::Todo).then(|| self.token.clone()),
                };
                let task = self.board.create(draft)?;
                Ok(json!({ "task": task }))
            }
            "board_update_task" => {
                let task_id = required_str(args, "taskId")?;
                let patch = Patch {
                    title: optional_str(args, "title")?,
                    status: status_arg(args)?,
                    priority: optional_i32(args, "priority")?,
                    dependencies: optional_strings(args, "dependencies")?,
                    blocked: optional_bool(args, "blocked")?,
                    owner: None,
                };
                let task = self.board.update_as(&task_id, patch, &self.token)?;
                Ok(json!({ "task": task }))
            }
            "board_comment_task" => {
                let task_id = required_str(args, "taskId")?;
                let body = required_str(args, "body")?;
                let author = self.label.as_deref().unwrap_or(&self.token);
                let task = self.board.comment(&task_id, author, &body)?;
                Ok(json!({ "task": task }))
            }
            "memory_search" => {
                let query = string_arg(args, "query")?;
                let entries = self.memory()?.search(&query)?;
                Ok(json!({ "entries": entries }))
            }
            "memory_read" => {
                let title = required_str(args, "title")?;
                let entry = self.memory()?.read(&title)?;
                Ok(json!({ "entry": entry }))
            }
            "memory_write" => {
                let title = required_str(args, "title")?;
                let content = string_arg(args, "content")?;
                let tags = optional_strings(args, "tags")?.unwrap_or_default();
                let entry = self.memory()?.write(&title, &content, &tags)?;
                Ok(json!({ "entry": entry }))
            }
            other => Err(Failure::Invalid(format!("unknown tool: {other}"))),
        }
    }

    fn memory(&self) -> Result<&Memory, Failure> {
        self.memory
            .as_ref()
            .map_err(|message| Failure::Failed(message.clone()))
    }
}

/// A tool failure: invalid arguments are a protocol error (`-32602`); a store
/// state that prevents the operation is a tool result with `isError: true`.
enum Failure {
    Invalid(String),
    Failed(String),
}

impl From<board::Error> for Failure {
    fn from(error: board::Error) -> Self {
        match error {
            board::Error::Invalid(message) => Self::Invalid(message),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<crate::memory::Error> for Failure {
    fn from(error: crate::memory::Error) -> Self {
        match error {
            crate::memory::Error::Invalid(message) => Self::Invalid(message),
            other => Self::Failed(other.to_string()),
        }
    }
}

struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
        }
    }
}

fn error_reply(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn tool_result(structured: &Value) -> Value {
    let text = serde_json::to_string_pretty(structured).unwrap_or_else(|_| structured.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": format!("error: {message}") }],
        "isError": true,
    })
}

enum LineError {
    Io(std::io::Error),
    TooLong,
}

fn bounded_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> Result<usize, LineError> {
    line.clear();
    let count = reader
        .by_ref()
        .take(MAX_LINE_BYTES + 1)
        .read_until(b'\n', line)
        .map_err(LineError::Io)?;
    if count as u64 > MAX_LINE_BYTES {
        if line.last() != Some(&b'\n') {
            drain_line(reader).map_err(LineError::Io)?;
        }
        return Err(LineError::TooLong);
    }
    Ok(count)
}

/// Consumes the rest of an oversized line up to its newline (or the end) so the next
/// read starts on a new request.
fn drain_line(reader: &mut impl BufRead) -> std::io::Result<()> {
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(());
        }
        if let Some(index) = buffer.iter().position(|byte| *byte == b'\n') {
            reader.consume(index + 1);
            return Ok(());
        }
        let len = buffer.len();
        reader.consume(len);
    }
}

fn invalid(message: String) -> Failure {
    Failure::Invalid(message)
}

fn required_str(args: &Value, key: &str) -> Result<String, Failure> {
    match args.get(key) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.clone()),
        Some(Value::String(_)) => Err(invalid(format!(
            "the `{key}` argument cannot be empty"
        ))),
        Some(_) => Err(invalid(format!("the `{key}` argument must be text"))),
        None => Err(invalid(format!("missing the `{key}` argument"))),
    }
}

/// Required text that may be empty (`memory_write.content`).
fn string_arg(args: &Value, key: &str) -> Result<String, Failure> {
    match args.get(key) {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(invalid(format!("the `{key}` argument must be text"))),
        None => Err(invalid(format!("missing the `{key}` argument"))),
    }
}

fn optional_str(args: &Value, key: &str) -> Result<Option<String>, Failure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(invalid(format!("the `{key}` argument must be text"))),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, Failure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(format!(
            "the `{key}` argument must be true or false"
        ))),
    }
}

fn optional_i32(args: &Value, key: &str) -> Result<Option<i32>, Failure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => value
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                invalid(format!(
                    "the `{key}` argument must be a 32-bit integer"
                ))
            }),
        Some(_) => Err(invalid(format!("the `{key}` argument must be an integer"))),
    }
}

fn optional_strings(args: &Value, key: &str) -> Result<Option<Vec<String>>, Failure> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| match value {
                Value::String(value) => Ok(value.clone()),
                _ => Err(invalid(format!("the `{key}` argument only accepts text"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(invalid(format!(
            "the `{key}` argument must be a list of text"
        ))),
    }
}

fn status_arg(args: &Value) -> Result<Option<Status>, Failure> {
    optional_str(args, "status")?
        .map(|value| {
            Status::parse(&value).ok_or_else(|| {
                invalid(format!(
                    "`status` must be todo, doing, review or done; got {value:?}"
                ))
            })
        })
        .transpose()
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
    })
}

fn tools() -> Value {
    let task_id =
        json!({ "type": "string", "description": "Task id (for example t-1a2b3c4d)." });
    json!({
        "tools": [
            tool(
                "board_list_tasks",
                "Lists every task on the project board, with status, priority, dependencies, owner and comments.",
                json!({}),
                &[],
            ),
            tool(
                "board_next_task",
                "Returns the next claimable task: todo, no owner, not blocked and with all its dependencies in done. Highest priority wins; does not claim it.",
                json!({}),
                &[],
            ),
            tool(
                "board_whoami",
                "Returns this MCP process token and the ADA_MCP_LABEL label if it has content.",
                json!({}),
                &[],
            ),
            tool(
                "board_claim_task",
                "Claims a task with this MCP process token. If someone else holds it, returns the current owner.",
                json!({
                    "taskId": task_id,
                }),
                &["taskId"],
            ),
            tool(
                "board_create_task",
                "Creates a task on the board. Without an id a unique one is generated; dependencies must exist and cannot form a cycle. Todo tasks stay free and the others receive the process token.",
                json!({
                    "title": { "type": "string", "description": "Task title." },
                    "id": { "type": "string", "description": "Optional id; if absent it is generated." },
                    "status": { "type": "string", "enum": ["todo", "doing", "review", "done"] },
                    "priority": { "type": "integer", "description": "Higher is more important; default 0." },
                    "dependencies": { "type": "array", "items": { "type": "string" }, "description": "Ids that must be in done." },
                    "blocked": { "type": "boolean", "description": "A blocked task is not offered or claimable." },
                }),
                &["title"],
            ),
            tool(
                "board_update_task",
                "Any process can move a task to todo, review or done. Moving back to todo frees the owner. Moving to doing assigns the process token if the task is free or owned by it. Only the current owner can edit the other fields.",
                json!({
                    "taskId": task_id,
                    "title": { "type": "string" },
                    "status": { "type": "string", "enum": ["todo", "doing", "review", "done"] },
                    "priority": { "type": "integer" },
                    "dependencies": { "type": "array", "items": { "type": "string" } },
                    "blocked": { "type": "boolean" },
                }),
                &["taskId"],
            ),
            tool(
                "board_comment_task",
                "Adds a comment with the ADA_MCP_LABEL label or this MCP process token.",
                json!({
                    "taskId": task_id,
                    "body": { "type": "string", "description": "The comment." },
                }),
                &["taskId", "body"],
            ),
            tool(
                "memory_search",
                "Searches the global memory case-insensitively in title, text and tags. An empty query returns all entries.",
                json!({
                    "query": { "type": "string", "description": "Text to search; empty lists everything." },
                }),
                &["query"],
            ),
            tool(
                "memory_read",
                "Reads a global memory entry by its exact title.",
                json!({
                    "title": { "type": "string", "description": "Exact entry title." },
                }),
                &["title"],
            ),
            tool(
                "memory_write",
                "Writes a global memory entry. If the title already exists it replaces its text and tags, never duplicating it.",
                json!({
                    "title": { "type": "string", "description": "Entry title." },
                    "content": { "type": "string", "description": "Entry text." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tags." },
                }),
                &["title", "content"],
            ),
        ],
    })
}

