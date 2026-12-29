//! The Antigravity `agy` CLI as a specialist runtime, ported from
//! `src/main/specialist/agy.ts` (`AgyStreamReader`, `agyFiles`), the failure classifier of
//! `src/main/specialist/executor.ts:56-64` and the login detection of `src/main/specialist/agy-auth.ts`.
//!
//! The argv is the legacy one (`docker.ts:484-507`, `agyArgs`) without the container's
//! `env HOME=/home/agent` prefix: `--print= --input-format stream-json --output-format stream-json
//! --model <model> --disable-slash-commands --dangerously-skip-permissions`. The effort is part of
//! the model id, so no `--effort` flag exists.
//!
//! Two legacy pieces are not reproduced, for the same reason as in `codex.rs` (no container):
//! * the `--agent rea-harness-specialist[-modify]` flag, whose agent definition the legacy wrote
//!   into the container's `/work/.agents` (agy.ts:50-78). This port never writes into the user's
//!   project, so it runs agy's own agent and keeps `--dangerously-skip-permissions`;
//! * the login copy into the sandbox volume (`agy-auth.ts`, Docker volume
//!   `rea-harness-agy-config`). The CLI runs as the user and reads the user's own
//!   `~/.gemini/antigravity-cli/antigravity-oauth-token`; the file is only tested for existence,
//!   never read.
//!
//! Print mode reads one NDJSON user turn per line from stdin and prints its own JSONL
//! (agy.ts:126-276): an `init`, a stream of `step_update` turns (agent text, thinking, tool
//! calls/results) and a `result` per turn, whose usage counters are cumulative.
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`agy.ts:16-18`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// The stderr tail the legacy keeps for a failure (`executor.ts`).
const STDERR_CAP: usize = 4_000;
/// What the user reads for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// The legacy waits for the process to exit after its result; bounded here so a child that keeps a
/// pipe open cannot hang the turn.
const EXIT_GRACE: Duration = Duration::from_secs(30);

const COMMAND: &str = "agy";
const CLI: &str = "Agy";

/// The token `agy-auth.ts:14` looks for, under the user's home; never read, only tested.
const TOKEN: &str = "antigravity-oauth-token";

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, as `StreamResult` in `stream.ts`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgyResult {
    pub text: String,
    pub session: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_tokens: u64,
    pub duration_ms: u64,
    pub model: String,
    pub error: bool,
    pub reason: Option<String>,
    pub refused: bool,
}

/// Everything one `agy` turn needs. `program` is `agy` in production and the fixture in tests; it is
/// never looked up or rewritten by this module.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it.
    pub timeout: Duration,
}

/// The legacy `agyArgs` (`docker.ts:484-507`) without the container's `env` prefix and without the
/// container-only `--agent` definition (see the module comment).
pub(crate) fn args(model: &str) -> Vec<String> {
    [
        "--print=",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--model",
        model,
        "--disable-slash-commands",
        "--dangerously-skip-permissions",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// The one user turn print mode reads from stdin (`executor.ts:40-43`).
pub(crate) fn turn(prompt: &str) -> String {
    json!({"event":"user","message":{"content":[{"type":"text","text":prompt}]}}).to_string()
}

pub(crate) fn program() -> PathBuf {
    super::cli_program_or_name(COMMAND)
}

/// Whether the CLI is installed: `which agy` (portable PATHEXT/known dirs), without starting it.
pub(crate) fn available() -> bool {
    super::cli_available(COMMAND)
}

/// What a missing binary reads as. It names the CLI, so a specialist configured with a CLI this
/// machine does not have says which one is missing instead of leaving the turn waiting.
pub(crate) fn missing() -> String {
    format!("{CLI} did not start: the `{COMMAND}` command was not found in PATH")
}

/// `hostAgyLogin` (`agy-auth.ts:22-25`): the user's own Antigravity token exists. The file is never
/// read, as in the legacy.
pub(crate) fn signed_in() -> bool {
    token_file().is_some_and(|path| path.is_file())
}

fn token_file() -> Option<PathBuf> {
    let home = super::user_home()?;
    Some(home.join(".gemini").join("antigravity-cli").join(TOKEN))
}

/// The legacy host-login message (`main.health.agyHostLogin`), using the detected OS config folder.
pub(crate) fn sign_in_message() -> String {
    format!(
        "Sign in to Antigravity on this computer first: {} has no token.",
        super::config_folder(&[".gemini", "antigravity-cli"])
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
) -> Result<AgyResult, String> {
    if !opts.workdir.is_dir() {
        return Err("Project folder is unavailable".into());
    }
    if native(opts.program) {
        if !available() {
            return Err(missing());
        }
        if !signed_in() {
            return Err(sign_in_message());
        }
    }
    let argv = args(opts.model);
    let (mut command, session) =
        super::command(super::Cli::Agy, opts.program, opts.workdir, workspace, &[])?;
    command.new_process_group();
    let mut child = command
        .args(&argv)
        .stdin(crate::platform::sandbox::SandboxStdio::Piped)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| spawn_error(opts.program, &error))?;
    let pid = child.id();
    // The turn goes in before the loop reads: stdin stays open, as in the legacy's long-lived
    // session, and the process is stopped once its `result` line has been read.
    let mut stdin = child.stdin.take().ok_or("Missing Agy stdin")?;
    if writeln!(stdin, "{}", turn(opts.prompt)).is_err() {
        // A child that died before reading the turn is reported by its own exit, not here.
    }
    let stdout = child.stdout.take().ok_or("Missing Agy stdout")?;
    let stderr = child.stderr.take().ok_or("Missing Agy stderr")?;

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
    let mut outcome: Option<AgyResult> = None;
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
                for event in reader.line(&line) {
                    if event.kind == "result" {
                        outcome = reader.result.clone();
                    }
                    if let Err(error) = on_event(event) {
                        stop = Some(error);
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

    // A turn is one `result`: its process is stopped once that line has been read.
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

    // Descendants and a half-open pipe are cleaned up before the readers are joined.
    crate::platform::process::kill_process_group(pid);
    let _ = child.wait();
    super::refresh_session(session);
    drop(stdin);
    drop(receiver);
    let _ = lines.join();
    let stderr = tail.join().unwrap_or_default();

    if let Some(stop) = stop {
        return Err(stop);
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
                .unwrap_or("the turn failed");
            return Err(classify(text, Some(&result.model)));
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
    Err(classify(
        &detail.unwrap_or_else(|| format!("{CLI} stopped without an answer (exit {code}).")),
        Some(opts.model),
    ))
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

/// `AgyStreamReader` (`agy.ts:130-276`): one stdout line, the events it brings. The usage counters
/// are cumulative per session, so every result records the difference from the previous one.
pub(crate) struct Reader<'a> {
    model: String,
    root: &'a Path,
    pub session: Option<String>,
    text: String,
    error: String,
    previous: Usage,
    pub result: Option<AgyResult>,
}

#[derive(Default, Clone, Copy)]
struct Usage {
    input: f64,
    output: f64,
    cache: f64,
}

impl<'a> Reader<'a> {
    pub fn new(model: &str, root: &'a Path) -> Self {
        Self {
            model: model.to_owned(),
            root,
            session: None,
            text: String::new(),
            error: String::new(),
            previous: Usage::default(),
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
        match clean(event.get("event")).as_str() {
            "init" => vec![self.init(&event)],
            "step_update" => self.step(event.get("step_update").unwrap_or(&Value::Null)),
            "result" => vec![self.finish(event.get("result").unwrap_or(&Value::Null))],
            other => vec![unknown(
                &format!(
                    "agy event: {}",
                    if other.is_empty() { "unknown" } else { other }
                ),
                raw,
            )],
        }
    }

    fn init(&mut self, event: &Value) -> StreamEvent {
        let init = event
            .get("init")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        if let Some(id) = event.get("conversation_id").and_then(Value::as_str) {
            self.session = Some(id.to_owned());
        }
        self.model = clean(init.get("model"));
        StreamEvent {
            kind: "init",
            summary: format!(
                "agy {}",
                if self.model.is_empty() {
                    "specialist"
                } else {
                    &self.model
                }
            ),
            payload: json!({"model":self.model,"session":self.session,"runtime":"agy"}),
        }
    }

    fn step(&mut self, value: &Value) -> Vec<StreamEvent> {
        if !value.is_object() {
            return Vec::new();
        }
        if self.session.is_none()
            && let Some(id) = value.get("conversation_id").and_then(Value::as_str)
        {
            self.session = Some(id.to_owned());
        }
        let kind = clean(value.get("step_type"));
        let state = clean(value.get("state"));
        match kind.as_str() {
            "agent_response" => {
                let delta = clean(value.get("text_delta"));
                if delta.is_empty() {
                    return Vec::new();
                }
                self.text.push_str(&delta);
                let text = cap(&delta, TEXT_CAP);
                vec![StreamEvent {
                    kind: "text",
                    summary: if first_line(&text).is_empty() {
                        "agent text".to_owned()
                    } else {
                        first_line(&text)
                    },
                    payload: json!({"output":text}),
                }]
            }
            "thinking" | "agent_thinking" => {
                let delta = clean(Some(
                    value
                        .get("thinking_delta")
                        .filter(|delta| !delta.is_null())
                        .unwrap_or(&Value::Null),
                ));
                let delta = if delta.is_empty() {
                    clean(value.get("text_delta"))
                } else {
                    delta
                };
                if delta.is_empty() {
                    return Vec::new();
                }
                let text = cap(&delta, TEXT_CAP);
                vec![StreamEvent {
                    kind: "thinking",
                    summary: if first_line(&text).is_empty() {
                        "thinking".to_owned()
                    } else {
                        first_line(&text)
                    },
                    payload: json!({"output":text}),
                }]
            }
            "tool" => self.tool(value, &state),
            "error_message" => {
                let text = clean(Some(
                    value
                        .get("text_delta")
                        .filter(|text| !text.is_null())
                        .or_else(|| value.get("error").filter(|text| !text.is_null()))
                        .unwrap_or(&Value::Null),
                ));
                let text = if text.is_empty() {
                    clean(value.get("message"))
                } else {
                    text
                };
                self.error.push_str(&text);
                // The result carries the error; an error before any work (a quota, for one) must
                // not count as work.
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, value: &Value, state: &str) -> Vec<StreamEvent> {
        let info = value
            .get("tool_info")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let tool = {
            let name = clean(value.get("tool_name"));
            if name.is_empty() {
                clean(info.get("name"))
            } else {
                name
            }
        };
        if tool.is_empty() {
            return Vec::new();
        }
        let id = match value.get("step_index") {
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::String(text)) => text.clone(),
            _ => {
                let id = clean(info.get("id"));
                if id.is_empty() { tool.clone() } else { id }
            }
        };
        let input = info
            .get("parameters")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        if state == "ACTIVE" {
            let files = agy_files(&tool, input, self.root);
            let summary = match files
                .first()
                .and_then(|file| file.get("path"))
                .and_then(Value::as_str)
            {
                Some(path) if !path.is_empty() => format!("{tool} {path}"),
                _ => tool.clone(),
            };
            return vec![StreamEvent {
                kind: "tool.call",
                summary,
                payload: json!({"tool":tool,"callId":id,"input":cap(&input.to_string(), ARGS_CAP),"files":files}),
            }];
        }
        if state == "DONE" {
            let output = cap(&clean(info.get("output")), RESULT_CAP);
            let failed = info.get("is_error").and_then(Value::as_bool) == Some(true)
                || clean(info.get("status")) == "ERROR";
            let mut payload = json!({"tool":tool,"callId":id,"output":output});
            if failed {
                payload["error"] = json!(if output.is_empty() {
                    "failed".to_owned()
                } else {
                    cap(&output, 500)
                });
            }
            return vec![StreamEvent {
                kind: "tool.result",
                summary: format!(
                    "{tool} {}{}",
                    if failed { "failed" } else { "returned" },
                    if output.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", first_line(&output))
                    }
                ),
                payload,
            }];
        }
        Vec::new()
    }

    fn finish(&mut self, result: &Value) -> StreamEvent {
        if let Some(id) = result.get("conversation_id").and_then(Value::as_str) {
            self.session = Some(id.to_owned());
        }
        let usage = result
            .get("usage")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let current = Usage {
            input: number(usage.get("input_tokens")),
            output: number(usage.get("output_tokens")),
            cache: number(usage.get("cache_read_tokens")),
        };
        // agy reports the session's totals; record the difference from the last result.
        let tokens_in = (current.input - self.previous.input).max(0.0);
        let tokens_out = (current.output - self.previous.output).max(0.0);
        let cache_tokens = (current.cache - self.previous.cache).max(0.0);
        self.previous = current;
        let status = clean(result.get("status"));
        let error = match result.get("error") {
            Some(value) if !value.is_null() => clean(Some(value)),
            _ => self.error.clone(),
        };
        let text = match result.get("response") {
            Some(value) if !value.is_null() => clean(Some(value)),
            _ => self.text.clone(),
        };
        let text = text.trim().to_owned();
        let refused = is_refused(&format!("{text}\n{error}"));
        let finished = !clean(result.get("finished_reason")).is_empty();
        let model = if self.model.is_empty() {
            "agy".to_owned()
        } else {
            self.model.clone()
        };
        let outcome = AgyResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in: tokens_in as u64,
            tokens_out: tokens_out as u64,
            cache_tokens: cache_tokens as u64,
            duration_ms: (number(result.get("duration_seconds")) * 1000.0).round() as u64,
            model: model.clone(),
            error: status != "SUCCESS" || !error.is_empty() || finished,
            reason: if error.is_empty() {
                None
            } else {
                Some(cap(&error, 500))
            },
            refused,
        };
        let mut payload = json!({
            "text": text,
            "model": outcome.model,
            "tokensIn": outcome.tokens_in,
            "tokensOut": outcome.tokens_out,
            "cacheTokens": outcome.cache_tokens,
            "durationMs": outcome.duration_ms,
            "session": outcome.session,
        });
        if !error.is_empty() {
            payload["error"] = json!(error);
        }
        if refused {
            payload["refused"] = json!(true);
        }
        let event = StreamEvent {
            kind: "result",
            summary: format!(
                "{model}: {} in, {} out",
                outcome.tokens_in, outcome.tokens_out
            ),
            payload,
        };
        self.result = Some(outcome);
        self.text.clear();
        self.error.clear();
        event
    }
}

/// The files an agy tool touches, by source-relative path (`agy.ts:279-291`); REA's MCP call
/// carries the paths in `Arguments`.
pub(crate) fn agy_files(tool: &str, input: &Value, root: &Path) -> Vec<Value> {
    let one = |value: Option<&Value>, op: &str| -> Vec<Value> {
        value
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(|path| vec![json!({"path":work_path(root, &clean_text(path)),"op":op})])
            .unwrap_or_default()
    };
    let first = |keys: &[&str]| -> Option<&Value> {
        keys.iter()
            .map(|key| input.get(*key).unwrap_or(&Value::Null))
            .find(|value| value.as_str().is_some_and(|text| !text.is_empty()))
    };
    if tool == "call_mcp_tool" {
        let args = input
            .get("Arguments")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        return one(
            [
                "path",
                "file_path",
                "binary_path",
                "artifact_path",
                "target_path",
                "input_path",
            ]
            .iter()
            .map(|key| args.get(*key).unwrap_or(&Value::Null))
            .find(|value| value.as_str().is_some_and(|text| !text.is_empty())),
            "read",
        );
    }
    if matches!(
        tool,
        "view_file" | "list_dir" | "grep_search" | "find_by_name"
    ) {
        return one(
            first(&["AbsolutePath", "Path", "DirectoryPath", "SearchPath"]),
            "read",
        );
    }
    if matches!(
        tool,
        "replace_file_content" | "write_to_file" | "multi_replace_file_content" | "sed_file"
    ) {
        return one(first(&["TargetFile", "AbsolutePath", "Path"]), "write");
    }
    Vec::new()
}

fn work_path(root: &Path, path: &str) -> String {
    let path = path.replace('\\', "/");
    let root = root.to_string_lossy().replace('\\', "/");
    if path == root {
        ".".to_owned()
    } else if let Some(rest) = path.strip_prefix(&format!("{root}/")) {
        rest.to_owned()
    } else {
        path
    }
}

/// `classifyAgyFailure` (`executor.ts:56-64`): Antigravity keeps one quota per model family, so the
/// model that ran out is named in the message.
pub(crate) fn classify(text: &str, model: Option<&str>) -> String {
    let lower = text.to_lowercase();
    let limited = [
        "resource_exhausted",
        "individual quota",
        "quota reached",
        "usage limit",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || rate_limited(&lower)
        || words(&lower).any(|word| word == "429");
    if limited {
        let detail = resets(text)
            .map(|resets| format!(" (resets {resets})"))
            .unwrap_or_default();
        return format!(
            "The Antigravity quota for {} is exhausted{detail}.",
            model
                .filter(|model| !model.trim().is_empty())
                .unwrap_or("this model")
        );
    }
    let auth = ["not logged in", "sign in", "auth", "token", "credential"]
        .iter()
        .any(|needle| lower.contains(needle));
    if auth {
        return sign_in_message();
    }
    if is_refused(text) {
        return REFUSED.into();
    }
    format!(
        "agy: {}",
        if text.trim().is_empty() {
            "the run failed.".to_owned()
        } else {
            cap(text, 400)
        }
    )
}

/// Legacy `/resets?\s+(?:in\s+)?(.+)/i`: what the limit resets in, when the CLI says it.
fn resets(text: &str) -> Option<String> {
    // Case-insensitive without slicing a lowercased copy: the offset has to index `text` itself.
    let at = text
        .char_indices()
        .find(|(index, _)| text[*index..].to_lowercase().starts_with("reset"))
        .map(|(index, _)| index)?;
    let tail = &text[at + "reset".len()..];
    let tail = tail.strip_prefix('s').unwrap_or(tail);
    let tail = tail.trim_start();
    let tail = tail.strip_prefix("in ").unwrap_or(tail);
    let tail = tail.trim().trim_end_matches('.').trim_end();
    if tail.is_empty() {
        None
    } else {
        Some(cap(tail, 200))
    }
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

/// Legacy `num`: a finite number, else 0.
fn number(value: Option<&Value>) -> f64 {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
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

