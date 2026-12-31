//! Command Code's headless CLI as a specialist runtime, ported from
//! `src/main/specialist/commandcode.ts` (`CommandCodeStreamReader`) and the argv of
//! `commandcodeArgs` (`src/main/sandbox/docker.ts:414-444`).
//!
//! The argv is the legacy one, in the same order: `-p <prompt> --output-format json --yolo --trust
//! --model <model> [--effort <effort>] [--resume <session>]`. `-p` takes an optional query, so the
//! prompt goes right after it, before any other flag, exactly as the legacy comments.
//!
//! The legacy wraps the command in `env HOME=/home/agent COMMAND_CODE_API_KEY=<key>` and writes a
//! providers file for a pay-as-you-go model (`writeCommandCodeConfig`,
//! commandcode.ts:42-82), because it runs inside its container and took the key from the app.
//! This port has no container: the CLI runs inside the Bubblewrap sandbox with an ephemeral
//! `HOME`, signs in with `~/.commandcode/auth.json` when it exists, and receives the app's
//! provider key as `COMMAND_CODE_API_KEY` in the sandbox process environment (never in argv or a
//! file). `writeCommandCodeConfig` is the only legacy piece not reproduced, and the model string
//! is therefore the one the runtime is configured with (legacy's `ada-payg/` prefix came from
//! that file).
//!
//! The legacy resumed the session by id on the later turns of a delegation. This port runs one turn
//! per delegation, as it does for Codex, so the dispatch passes no session; `Run::session` and the
//! argv keep `--resume` for when a turn has one.
//!
//! The NDJSON the reader maps is what `commandcode -p --output-format json` prints
//! (commandcode.ts:100-256): `{type:"event"}` frames while the run goes and one final
//! `{type:"result"}` line. The lines the tests replay are the ones the legacy's suite recorded
//! (`tests/commandcode.test.ts`, "event frames while the run goes, one final result line").
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`commandcode.ts:17-19`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// The stderr tail the legacy keeps for a failure (`commandcode.ts:291`).
const STDERR_CAP: usize = 4_000;
/// What the user reads for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// The legacy waits for the process to exit after its result; bounded here so a child that keeps a
/// pipe open cannot hang the turn.
const EXIT_GRACE: Duration = Duration::from_secs(30);

const COMMAND: &str = "commandcode";
const CLI: &str = "Command Code";

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, as `StreamResult` in `stream.ts`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommandCodeResult {
    pub text: String,
    pub session: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_tokens: u64,
    pub duration_ms: u64,
    pub error: bool,
    pub reason: Option<String>,
    pub refused: bool,
}

/// Everything one Command Code turn needs. `program` is `commandcode` in production and the
/// fixture in tests; it is never looked up or rewritten by this module.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    /// The session a later turn resumes (legacy `--resume`); a first turn carries none.
    pub session: Option<&'a str>,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it.
    pub timeout: Duration,
    /// The `commandcode` provider key read from the app keyring; when present it is passed to the
    /// sandbox process as `COMMAND_CODE_API_KEY` and redacted from errors and events.
    pub credential: Option<&'a str>,
}

/// The legacy `commandcodeArgs` (`docker.ts:414-444`) without the container's `env` prefix.
pub(crate) fn args(
    model: &str,
    effort: Option<&str>,
    session: Option<&str>,
    prompt: &str,
) -> Vec<String> {
    let mut argv = vec![
        "-p".to_owned(),
        prompt.to_owned(),
        "--output-format".to_owned(),
        "json".to_owned(),
        "--yolo".to_owned(),
        "--trust".to_owned(),
        "--model".to_owned(),
        model.to_owned(),
    ];
    if let Some(effort) = effort.filter(|value| !value.is_empty() && *value != "default") {
        argv.push("--effort".to_owned());
        argv.push(effort.to_owned());
    }
    if let Some(session) = session.filter(|value| !value.is_empty()) {
        argv.push("--resume".to_owned());
        argv.push(session.to_owned());
    }
    argv
}

pub(crate) fn program() -> PathBuf {
    super::cli_program_or_name(COMMAND)
}

/// Whether the CLI is installed: `which commandcode` (portable PATH/PATHEXT), without starting it.
pub(crate) fn available() -> bool {
    super::cli_available(COMMAND)
}

/// What a missing binary reads as. It names the CLI, so a specialist configured with a CLI this
/// machine does not have says which one is missing instead of leaving the turn waiting.
pub(crate) fn missing() -> String {
    format!("{CLI} did not start: the `{COMMAND}` command was not found in PATH")
}

/// `readCommandCodeKey` (`commandcode-auth.ts:26-28`) had the app's keyring; here the delegation
/// passes the provider key it read from the keyring as `credential`. Without a credential the CLI
/// still signs in with `~/.commandcode/auth.json` (`commandcode-auth.ts:17-24`) or a
/// `COMMAND_CODE_API_KEY` already present in the environment.
pub(crate) fn signed_in(credential: Option<&str>) -> bool {
    let env_key = std::env::var_os("COMMAND_CODE_API_KEY");
    let home = super::user_home();
    signed_in_with(credential, env_key.as_deref(), home.as_deref())
}

fn signed_in_with(
    credential: Option<&str>,
    env_key: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> bool {
    if credential.is_some_and(|key| !key.trim().is_empty()) {
        return true;
    }
    if env_key
        .and_then(|key| key.to_str())
        .is_some_and(|key| !key.trim().is_empty())
    {
        return true;
    }
    home.is_some_and(|home| crate::providers::cli_auth_key_in("commandcode", home).is_some())
}

pub(crate) fn sign_in_message() -> String {
    format!(
        "Command Code is not signed in. Run cmd login on this machine or configure {}.",
        super::config_folder(&[".commandcode", "auth.json"])
    )
}

#[allow(dead_code)]
fn in_path(name: &str, _path: Option<&std::ffi::OsStr>) -> bool {
    super::cli_available(name)
}

/// `true` for the bare command name a run resolves from `PATH`; a fixture path is never checked
/// against the machine's own installation.
fn native(program: &Path) -> bool {
    program.components().count() <= 1
}


pub(crate) fn run_with(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
) -> Result<CommandCodeResult, String> {
    let credential = opts.credential.filter(|key| !key.trim().is_empty());
    if !opts.workdir.is_dir() {
        return Err("Project folder is unavailable".into());
    }
    if native(opts.program) {
        if !available() {
            return Err(missing());
        }
        if !signed_in(opts.credential) {
            return Err(sign_in_message());
        }
    }
    let argv = args(opts.model, opts.effort, opts.session, opts.prompt);
    let extra_env = credential
        .map(|key| vec![("COMMAND_CODE_API_KEY", key)])
        .unwrap_or_default();
    let (mut command, session) = super::command(
        super::Cli::CommandCode,
        opts.program,
        opts.workdir,
        workspace,
        &extra_env,
    )?;
    command.new_process_group();
    let mut child = command
        .args(&argv)
        .stdin(crate::platform::sandbox::SandboxStdio::Null)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| redact(&spawn_error(opts.program, &error), credential))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("Missing Command Code stdout")?;
    let stderr = child.stderr.take().ok_or("Missing Command Code stderr")?;

    let tail = thread::spawn(move || stderr_tail(stderr));
    let (sender, receiver) = mpsc::channel::<String>();
    let lines = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&buffer).into_owned();
                    let text = text.strip_suffix('\n').unwrap_or(&text);
                    let line = text.strip_suffix('\r').unwrap_or(text).to_owned();
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut reader = Reader::new(opts.model, super::workdir(opts.workdir, workspace));
    let mut deadline = Instant::now() + opts.timeout;
    let mut outcome: Option<CommandCodeResult> = None;
    let mut exit: Option<crate::platform::sandbox::SandboxExitStatus> = None;
    let mut stop: Option<String> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            stop = Some("Cancelled.".into());
            break;
        }
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => {
                deadline = Instant::now() + opts.timeout;
                for mut event in reader.line(&line) {
                    redact_event(&mut event, credential);
                    if event.kind == "result" {
                        outcome = reader.result.clone().map(|mut result| {
                            redact_result(&mut result, credential);
                            result
                        });
                    }
                    if let Err(error) = on_event(event) {
                        stop = Some(redact(&error, credential));
                        break;
                    }
                }
                if stop.is_some() || outcome.is_some() {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => match child.try_wait() {
                Ok(Some(status)) => {
                    exit = Some(status);
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        stop = Some(format!("{CLI} stopped without an answer (no output)."));
                        break;
                    }
                }
                Err(_) => {
                    stop = Some(format!("Cannot wait for {CLI}"));
                    break;
                }
            },
            // stdout reached EOF: the process is closing; fall through to collect it.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // A turn is one process: wait for it before the next turn can start its own.
    if stop.is_none() && outcome.is_none() && exit.is_none() {
        let grace = Instant::now() + EXIT_GRACE;
        loop {
            if cancel.load(Ordering::Acquire) {
                stop = Some("Cancelled.".into());
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit = Some(status);
                    break;
                }
                Ok(None) if Instant::now() < grace => thread::sleep(Duration::from_millis(10)),
                Ok(None) => break,
                Err(_) => {
                    stop = Some(format!("Cannot wait for {CLI}"));
                    break;
                }
            }
        }
    }
    if outcome.is_some() && exit.is_none() {
        let grace = Instant::now() + EXIT_GRACE;
        while exit.is_none() && Instant::now() < grace {
            match child.try_wait() {
                Ok(Some(status)) => exit = Some(status),
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
    }

    // Descendants and a half-open pipe are cleaned up before the readers are joined.
    crate::platform::process::kill_process_group(pid);
    let _ = child.wait();
    super::refresh_session(session);
    drop(receiver);
    let _ = lines.join();
    let stderr = redact(&tail.join().unwrap_or_default(), credential);

    if let Some(stop) = stop {
        return Err(redact(&stop, credential));
    }
    if let Some(result) = outcome {
        if result.refused {
            return Err(REFUSED.into());
        }
        if result.error {
            let text = result
                .reason
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .or_else(|| Some(result.text.as_str()).filter(|text| !text.trim().is_empty()))
                .or_else(|| Some(stderr.as_str()).filter(|text| !text.trim().is_empty()))
                .unwrap_or("the run failed");
            return Err(classify(&redact(text, credential)));
        }
        return Ok(result);
    }
    let detail = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_owned);
    let code = exit
        .and_then(|status| status.code())
        .map_or_else(|| "unknown".to_owned(), |code| code.to_string());
    Err(classify(&redact(
        &detail.unwrap_or_else(|| {
            format!("{CLI} stopped without an answer (exit {code}).")
        }),
        credential,
    )))
}

/// Replaces the credential with `[REDACTED]` wherever it appears in an error, event or report.
const REDACTED: &str = "[REDACTED]";

fn redact(text: &str, credential: Option<&str>) -> String {
    match credential.filter(|key| !key.trim().is_empty()) {
        Some(secret) if text.contains(secret) => text.replace(secret, REDACTED),
        _ => text.to_owned(),
    }
}

fn redact_value(value: &mut Value, secret: &str) {
    match value {
        Value::String(text) => {
            if text.contains(secret) {
                *text = text.replace(secret, REDACTED);
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item, secret);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                redact_value(item, secret);
            }
        }
        _ => {}
    }
}

fn redact_event(event: &mut StreamEvent, credential: Option<&str>) {
    if let Some(secret) = credential.filter(|key| !key.trim().is_empty()) {
        event.summary = redact(&event.summary, Some(secret));
        redact_value(&mut event.payload, secret);
    }
}

fn redact_result(result: &mut CommandCodeResult, credential: Option<&str>) {
    if let Some(secret) = credential.filter(|key| !key.trim().is_empty()) {
        result.text = redact(&result.text, Some(secret));
        if let Some(reason) = &mut result.reason {
            *reason = redact(reason, Some(secret));
        }
        if let Some(session) = &mut result.session {
            *session = redact(session, Some(secret));
        }
    }
}

fn spawn_error(program: &Path, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        if native(program) {
            return missing();
        }
        return format!("{CLI} did not start: {} was not found", program.display());
    }
    format!("{CLI} did not start: {error}")
}

fn stderr_tail(mut stderr: impl Read) -> String {
    let mut kept: Vec<u8> = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                kept.extend_from_slice(&buffer[..count]);
                if kept.len() > STDERR_CAP {
                    let cut = kept.len() - STDERR_CAP;
                    kept.drain(..cut);
                }
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// The text of a tool result, whether it arrives as blocks or as one string
/// (`commandcode.ts:85-95`).
fn content_text(value: &Value) -> String {
    match value {
        Value::String(text) => clean_text(text),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(object) => {
            if matches!(object.get("content"), Some(Value::Array(_))) {
                content_text(object.get("content").unwrap_or(&Value::Null))
            } else {
                match object.get("text").and_then(Value::as_str) {
                    Some(text) => clean_text(text),
                    None => String::new(),
                }
            }
        }
        _ => String::new(),
    }
}

/// The hints a tool input names, and the names a write operation may have (`commandcode.ts:97-98`).
const TOOL_INPUT_HINTS: [&str; 6] = [
    "command",
    "query",
    "pattern",
    "path",
    "file_path",
    "targetPath",
];

fn is_write_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["write", "edit", "delete", "create", "patch"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// `CommandCodeStreamReader` (`commandcode.ts:101-256`): one stdout line, the events it brings. It
/// streams text and thinking deltas, queues each tool before running it, and reports the completed
/// tool's content blocks.
pub(crate) struct Reader<'a> {
    model: String,
    root: &'a Path,
    pub session: Option<String>,
    text: String,
    thinking: String,
    error: String,
    init: bool,
    seen: HashSet<String>,
    inputs: HashMap<String, Value>,
    pub result: Option<CommandCodeResult>,
}

impl<'a> Reader<'a> {
    pub fn new(model: &str, root: &'a Path) -> Self {
        Self {
            model: model.to_owned(),
            root,
            session: None,
            text: String::new(),
            thinking: String::new(),
            error: String::new(),
            init: false,
            seen: HashSet::new(),
            inputs: HashMap::new(),
            result: None,
        }
    }

    pub fn line(&mut self, raw: &str) -> Vec<StreamEvent> {
        if raw.trim().is_empty() {
            return Vec::new();
        }
        let Ok(event) = serde_json::from_str::<Value>(raw) else {
            return vec![unknown("Unparsed output line", raw)];
        };
        if !event.is_object() {
            return vec![unknown("Output line that is not an object", raw)];
        }
        if clean(event.get("type")) == "event" {
            if let Some(inner) = event.get("event").filter(|value| value.is_object()) {
                return self.event(inner);
            }
            return Vec::new();
        }
        if clean(event.get("type")) == "result" {
            return vec![self.finish(&event)];
        }
        Vec::new()
    }

    fn event(&mut self, event: &Value) -> Vec<StreamEvent> {
        let kind = clean(event.get("type"));
        match kind.as_str() {
            "run_start" => {
                if let Some(id) = event.get("sessionId").and_then(Value::as_str) {
                    self.session = Some(id.to_owned());
                }
                if self.init {
                    return Vec::new();
                }
                self.init = true;
                vec![StreamEvent {
                    kind: "init",
                    summary: format!("commandcode {}", self.model),
                    payload: json!({"model":self.model,"session":self.session,"runtime":"commandcode"}),
                }]
            }
            "text_delta" => {
                self.text.push_str(&clean(event.get("delta")));
                Vec::new()
            }
            "turn_end" => self.flush_text(),
            "thinking_start" => {
                self.thinking.clear();
                Vec::new()
            }
            "thinking_delta" => {
                self.thinking.push_str(&clean(event.get("delta")));
                Vec::new()
            }
            "thinking_end" => {
                let explicit = clean(event.get("text"));
                let text = if explicit.trim().is_empty() {
                    self.thinking.trim().to_owned()
                } else {
                    explicit.trim().to_owned()
                };
                self.thinking.clear();
                if text.is_empty() {
                    return Vec::new();
                }
                vec![StreamEvent {
                    kind: "thinking",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text, TEXT_CAP)}),
                }]
            }
            "assistant_message" | "message" | "text" => {
                let value = event
                    .get("text")
                    .filter(|value| !value.is_null())
                    .or_else(|| event.get("content").filter(|value| !value.is_null()))
                    .or_else(|| event.get("message").filter(|value| !value.is_null()))
                    .unwrap_or(&Value::Null);
                let text = content_text(value).trim().to_owned();
                if text.is_empty() {
                    return Vec::new();
                }
                if self.text.is_empty() {
                    self.text = text;
                } else {
                    self.text = format!("{}\n{text}", self.text);
                }
                Vec::new()
            }
            "thinking" | "reasoning" => {
                let value = event
                    .get("text")
                    .filter(|value| !value.is_null())
                    .or_else(|| event.get("content").filter(|value| !value.is_null()))
                    .unwrap_or(&Value::Null);
                let text = content_text(value).trim().to_owned();
                if text.is_empty() {
                    return Vec::new();
                }
                vec![StreamEvent {
                    kind: "thinking",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text, TEXT_CAP)}),
                }]
            }
            "tool_queued" | "tool_running" => {
                let name = {
                    let name = clean(event.get("toolName"));
                    if name.is_empty() {
                        "tool".to_owned()
                    } else {
                        name
                    }
                };
                let call_id = clean(event.get("toolCallId"));
                let input = match event.get("input").filter(|value| value.is_object()) {
                    Some(input) => input.clone(),
                    None => self
                        .inputs
                        .get(&call_id)
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                };
                self.inputs.insert(call_id.clone(), input.clone());
                if self.seen.contains(&call_id) {
                    return Vec::new();
                }
                self.seen.insert(call_id.clone());
                vec![self.tool_call(&name, &call_id, &input, &clean(event.get("description")))]
            }
            "tool_completed" | "tool_errored" | "tool_denied" | "tool_result" | "tool_end" => {
                let name = {
                    let name = clean(event.get("toolName"));
                    if name.is_empty() {
                        "tool".to_owned()
                    } else {
                        name
                    }
                };
                let call_id = clean(event.get("toolCallId"));
                let result = event.get("result").filter(|value| value.is_object());
                let output = match result {
                    Some(result) => content_text(result.get("content").unwrap_or(&Value::Null)),
                    None => {
                        let value = match event.get("output") {
                            Some(value) if !value.is_null() => value,
                            _ => match event.get("result") {
                                Some(value) if !value.is_null() => value,
                                _ => event.get("message").unwrap_or(&Value::Null),
                            },
                        };
                        content_text(value)
                    }
                }
                .trim()
                .to_owned();
                let failed = matches!(kind.as_str(), "tool_errored" | "tool_denied")
                    || event.get("isError").and_then(Value::as_bool) == Some(true)
                    || result
                        .and_then(|result| result.get("isError"))
                        .and_then(Value::as_bool)
                        == Some(true)
                    || event.get("error").is_some_and(|error| !error.is_null());
                let explicit = clean(event.get("error"));
                let reason = if !explicit.is_empty() {
                    explicit
                } else if kind == "tool_denied" {
                    "denied".to_owned()
                } else {
                    output.clone()
                };
                let mut payload =
                    json!({"tool":name,"callId":call_id,"output":cap(&output, RESULT_CAP)});
                if failed {
                    payload["error"] = json!(cap(
                        if reason.is_empty() {
                            "failed"
                        } else {
                            reason.as_str()
                        },
                        500
                    ));
                }
                vec![StreamEvent {
                    kind: "tool.result",
                    summary: format!(
                        "{name} {}{}",
                        if failed { "failed" } else { "returned" },
                        if output.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", first_chars(&first_line(&output), 100))
                        }
                    ),
                    payload,
                }]
            }
            "run_error" => {
                let message = match event.get("error") {
                    Some(value) if value.is_object() => clean(value.get("message")),
                    _ => clean(event.get("message")),
                };
                self.error.push_str(&message);
                Vec::new()
            }
            "run_end" => {
                let text = match event.get("result").filter(|value| value.is_object()) {
                    Some(result) => clean(result.get("finalText")).trim().to_owned(),
                    None => String::new(),
                };
                if !text.is_empty() {
                    self.text = text;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn tool_call(
        &self,
        name: &str,
        call_id: &str,
        input: &Value,
        description: &str,
    ) -> StreamEvent {
        let hint = TOOL_INPUT_HINTS
            .iter()
            .find_map(|key| non_empty_str(input.get(*key)))
            .unwrap_or_default();
        let path = ["path", "file_path", "targetPath"]
            .iter()
            .find_map(|key| non_empty_str(input.get(*key)));
        let files = match path {
            Some(path) => vec![json!({
                "path": self.work_path(&path),
                "op": if is_write_name(name) { "write" } else { "read" },
            })],
            None => Vec::new(),
        };
        let label = if description.is_empty() || description.starts_with("[object") {
            hint
        } else {
            description.to_owned()
        };
        let summary = if label.is_empty() {
            name.to_owned()
        } else {
            format!("{name} {}", first_chars(&first_line(&label), 80))
        };
        StreamEvent {
            kind: "tool.call",
            summary,
            payload: json!({"tool":name,"callId":call_id,"input":cap(&input.to_string(), ARGS_CAP),"files":files}),
        }
    }

    fn flush_text(&mut self) -> Vec<StreamEvent> {
        let text = self.text.trim().to_owned();
        self.text.clear();
        if text.is_empty() {
            return Vec::new();
        }
        vec![StreamEvent {
            kind: "text",
            summary: first_line(&text),
            payload: json!({"output":cap(&text, TEXT_CAP)}),
        }]
    }

    fn finish(&mut self, event: &Value) -> StreamEvent {
        let usage = event
            .get("usage")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let failed = clean(event.get("subtype")) != "success";
        let explicit = clean(event.get("finalText")).trim().to_owned();
        let text = if explicit.is_empty() {
            self.text.trim().to_owned()
        } else {
            explicit
        };
        self.error = if failed {
            match event.get("error") {
                Some(error) if !error.is_null() => clean(Some(error)).trim().to_owned(),
                _ => self.error.trim().to_owned(),
            }
        } else {
            String::new()
        };
        if let Some(id) = event.get("sessionId").and_then(Value::as_str) {
            self.session = Some(id.to_owned());
        }
        let reason = if self.error.is_empty() {
            "the run failed".to_owned()
        } else {
            cap(&self.error, 500)
        };
        let refused = is_refused(&self.error);
        let result = CommandCodeResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in: number(usage.get("inputTokens")).unwrap_or(0.0) as u64,
            tokens_out: number(usage.get("outputTokens")).unwrap_or(0.0) as u64,
            cache_tokens: (number(usage.get("cacheReadTokens")).unwrap_or(0.0)
                + number(usage.get("cacheWriteTokens")).unwrap_or(0.0))
                as u64,
            duration_ms: number(event.get("durationMs")).unwrap_or(0.0) as u64,
            error: failed,
            reason: if failed { Some(reason.clone()) } else { None },
            refused,
        };
        let mut payload = json!({
            "output": cap(&text, TEXT_CAP),
            "model": self.model,
            "tokensIn": result.tokens_in,
            "tokensOut": result.tokens_out,
            "cacheTokens": result.cache_tokens,
            "durationMs": result.duration_ms,
            "session": result.session,
        });
        if failed {
            payload["error"] = json!(if reason.is_empty() {
                "error".to_owned()
            } else {
                reason.clone()
            });
        }
        let event = StreamEvent {
            kind: "result",
            summary: if failed {
                format!(
                    "Command Code failed: {}",
                    if reason.is_empty() { "error" } else { &reason }
                )
            } else {
                format!(
                    "Command Code answered in {:.1} s",
                    result.duration_ms as f64 / 1000.0
                )
            },
            payload,
        };
        self.result = Some(result);
        event
    }

    /// `/work/src/a.ts` → `src/a.ts` in the legacy; here the project folder takes the place of
    /// `/work`, and anything outside it is reported as it is.
    fn work_path(&self, path: &str) -> String {
        let path = path.replace('\\', "/");
        let root = self.root.to_string_lossy().replace('\\', "/");
        if path == root {
            ".".to_owned()
        } else if let Some(rest) = path.strip_prefix(&format!("{root}/")) {
            rest.to_owned()
        } else {
            path
        }
    }
}

/// `classifyCommandCodeFailure` (`commandcode.ts:25-32`): a missing sign-in, a limit, a safeguard
/// refusal, or the failure with Command Code's own words.
pub(crate) fn classify(text: &str) -> String {
    let lower = text.to_lowercase();
    let auth = [
        "authentication",
        "not logged in",
        "unauthorized",
        "cmd login",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || (lower.contains("invalid") && lower.contains("token"))
        || words(&lower).any(|word| word == "401");
    if auth {
        return sign_in_message();
    }
    let limited = rate_limited(&lower)
        || [
            "usage limit",
            "quota",
            "insufficient credits",
            "too many requests",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "429");
    if limited {
        let detail = if lower.contains("reset") {
            format!(" ({})", cap(text, 200))
        } else {
            String::new()
        };
        return format!("The Command Code limit is reached{detail}.");
    }
    if is_refused(text) {
        return REFUSED.into();
    }
    format!(
        "Command Code: {}",
        if text.trim().is_empty() {
            "the run failed.".to_owned()
        } else {
            cap(text, 400)
        }
    )
}

fn is_refused(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["usage policy", "safety", "refus"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Legacy `/rate.?limit/`: `rate limit`, `rate-limit`, `rate_limit`, `ratelimit`.
fn rate_limited(lower: &str) -> bool {
    ["rate limit", "rate-limit", "rate_limit", "ratelimit"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// Legacy `clean` (`stream.ts:18-21`): no control characters from file contents on the wire.
fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 11..=31 | 127..=159))
        .collect()
}

fn clean(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => clean_text(text),
        Some(other) => clean_text(&other.to_string()),
    }
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// `num` of the legacy: a finite number, else `None`.
fn number(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

fn unknown(summary: &str, raw: &str) -> StreamEvent {
    StreamEvent {
        kind: "unknown",
        summary: summary.to_owned(),
        payload: json!({"output":cap(&clean_text(raw), RESULT_CAP)}),
    }
}

/// Legacy `cap`: a plain string cut at `limit`.
fn cap(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn first_line(text: &str) -> String {
    text.split('\n').next().unwrap_or("").to_owned()
}

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

