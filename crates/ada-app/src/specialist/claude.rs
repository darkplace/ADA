//! The Claude Code CLI as a specialist runtime, ported from the legacy
//! `src/main/specialist/executor.ts` (`classifyFailure`, `SpecialistSession`) and
//! `src/main/specialist/stream.ts` (`StreamReader`, `filesOf`, `fromWork`, caps).
//!
//! Invokes `claude -p --output-format stream-json --verbose --input-format stream-json`
//! (plus `--model`, optional `--effort`, optional `--resume`, `--dangerously-skip-permissions`),
//! sends the user turn as a single `stream-json` line on stdin, parses stdout line by line, and
//! classifies failures into `auth`, `limit` (with reset window), `refused`, `failed`, `cancelled`,
//! and `timeout`.
use std::{
    collections::HashMap,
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

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`stream.ts:11-13`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// Minimum seconds between two recorded `tool.progress` heartbeats (`stream.ts:91`).
pub(crate) const PROGRESS_STEP_S: u64 = 15;
/// The stderr tail the legacy keeps for a failure (`executor.ts`).
const STDERR_CAP: usize = 4_000;
/// What the user and orchestrator read for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// Bounded wait for `claude` to exit after its result line arrives.
const EXIT_GRACE: Duration = Duration::from_secs(30);

const COMMAND: &str = "claude";
const CLI: &str = "Claude Code";

const WRITE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
const READ_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "NotebookRead"];
const REA_PATH_ARGS: &[&str] = &[
    "path",
    "file_path",
    "binary_path",
    "artifact_path",
    "apk_path",
    "input_path",
    "target_path",
];

/// Failure classification matching legacy `FailureKind` (`executor.ts:25`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Auth,
    Limit,
    Refused,
    Failed,
    Cancelled,
    Timeout,
}

impl FailureKind {
    #[allow(dead_code)]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Limit => "limit",
            Self::Refused => "refused",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
        }
    }
}

/// Structured failure returned by `classify_failure` and `run_with_failure`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpecialistFailure {
    pub kind: FailureKind,
    pub message: String,
}

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
#[derive(Debug, Clone)]
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, matching legacy `StreamResult` (`stream.ts:56-70`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClaudeResult {
    pub text: String,
    pub session: Option<String>,
    pub duration_ms: u64,
    pub cost_usd: Option<f64>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_tokens: u64,
    pub model: String,
    pub error: bool,
    pub reason: Option<String>,
    pub refused: bool,
}

/// Everything one `claude` turn needs. `program` is `claude` in production and a fixture in tests.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub session: Option<&'a str>,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it.
    pub timeout: Duration,
}

pub(crate) fn program() -> PathBuf {
    super::cli_program_or_name(COMMAND)
}

/// Whether the CLI is installed through the portable PATH/PATHEXT lookup.
pub(crate) fn available() -> bool {
    super::cli_available(COMMAND)
}

/// Missing-CLI message naming the real executable.
pub(crate) fn missing() -> String {
    format!("{CLI} did not start: the `{COMMAND}` command was not found in PATH")
}

/// CLI argv for headless `stream-json` Claude Code invocation.
pub(crate) fn args(model: &str, effort: Option<&str>, session: Option<&str>) -> Vec<String> {
    let mut argv = vec![
        "-p".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--input-format".to_owned(),
        "stream-json".to_owned(),
        "--dangerously-skip-permissions".to_owned(),
    ];
    if !model.trim().is_empty() {
        argv.push("--model".to_owned());
        argv.push(model.trim().to_owned());
    }
    if let Some(effort) = effort.map(str::trim).filter(|e| !e.is_empty() && *e != "default") {
        argv.push("--effort".to_owned());
        argv.push(effort.to_owned());
    }
    if let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--resume".to_owned());
        argv.push(session.to_owned());
    } else {
        argv.push("--no-session-persistence".to_owned());
    }
    argv
}

/// The one user turn sent over stdin (`executor.ts:212`).
pub(crate) fn turn(prompt: &str) -> String {
    json!({
        "type": "user",
        "message": { "role": "user", "content": prompt }
    })
    .to_string()
}

/// Port of legacy `classifyFailure` (`executor.ts:40-48`), extended to recognise API usage-policy
/// refusals consistently.
pub(crate) fn classify_failure(text: &str) -> SpecialistFailure {
    let lower = text.to_ascii_lowercase();
    if [
        "invalid api key",
        "please run /login",
        "not logged in",
        "oauth token",
        "authentication",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return SpecialistFailure {
            kind: FailureKind::Auth,
            message: "The specialist is not signed in to Claude. Sign in again in Settings."
                .to_owned(),
        };
    }
    if [
        "usage limit",
        "hit your limit",
        "rate limit",
        "rate-limit",
        "ratelimit",
        "limit reached",
        "overloaded",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        let resets = extract_resets(text);
        let message = match resets {
            Some(window) => {
                format!("Your Claude plan's limit is reached for now (resets {window}).")
            }
            None => "Your Claude plan's limit is reached for now.".to_owned(),
        };
        return SpecialistFailure {
            kind: FailureKind::Limit,
            message,
        };
    }
    if is_usage_policy_refusal(text) {
        return SpecialistFailure {
            kind: FailureKind::Refused,
            message: REFUSED.to_owned(),
        };
    }
    let snippet: String = text.trim().chars().take(400).collect();
    let detail = if snippet.is_empty() {
        "the run failed.".to_owned()
    } else {
        snippet
    };
    SpecialistFailure {
        kind: FailureKind::Failed,
        message: format!("{CLI}: {detail}"),
    }
}

/// Matches legacy `/^API Error:[^\n]*usage policy/i` (`executor.ts:190`).
fn is_usage_policy_refusal(text: &str) -> bool {
    let trimmed = text.trim();
    let first_line = trimmed.lines().next().unwrap_or("");
    let lower = first_line.to_ascii_lowercase();
    lower.starts_with("api error:") && lower.contains("usage policy")
}

/// Extracts the reset description after `reset` / `resets` (`executor.ts:44`).
fn extract_resets(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let idx = lower.find("reset")?;
    let mut rest = &text[idx + "reset".len()..];
    if rest.starts_with('s') || rest.starts_with('S') {
        rest = &rest[1..];
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let window = rest.trim().trim_end_matches(['.', ')']).trim();
    (!window.is_empty()).then(|| window.to_owned())
}

/// Run one turn with no workspace sandbox (tests).
#[allow(dead_code)]
pub(crate) fn run(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
) -> Result<ClaudeResult, String> {
    run_with(opts, cancel, on_event, None)
}

/// Run one turn and return a string error compatible with the other specialist runners.
pub(crate) fn run_with(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
) -> Result<ClaudeResult, String> {
    run_with_failure(opts, cancel, on_event, workspace).map_err(|f| f.message)
}

/// Run one turn preserving the structured [`SpecialistFailure`] (kind + message).
pub(crate) fn run_with_failure(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
) -> Result<ClaudeResult, SpecialistFailure> {
    if !opts.workdir.is_dir() {
        return Err(SpecialistFailure {
            kind: FailureKind::Failed,
            message: "Project folder is unavailable".into(),
        });
    }
    if opts.program.components().count() <= 1 && !available() {
        return Err(SpecialistFailure {
            kind: FailureKind::Failed,
            message: missing(),
        });
    }
    let argv = args(opts.model, opts.effort, opts.session);
    let (mut command, session) =
        super::command(super::Cli::Claude, opts.program, opts.workdir, workspace, &[]).map_err(
            |message| SpecialistFailure {
                kind: FailureKind::Failed,
                message,
            },
        )?;
    command.new_process_group();
    let mut child = command
        .args(&argv)
        .stdin(crate::platform::sandbox::SandboxStdio::Piped)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| SpecialistFailure {
            kind: FailureKind::Failed,
            message: spawn_error(opts.program, &error),
        })?;
    let pid = child.id();
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or_else(|| SpecialistFailure {
        kind: FailureKind::Failed,
        message: "Missing Claude Code stdout".into(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| SpecialistFailure {
        kind: FailureKind::Failed,
        message: "Missing Claude Code stderr".into(),
    })?;

    if let Some(writer) = stdin.as_mut() {
        let line = format!("{}\n", turn(opts.prompt));
        if let Err(error) = writer.write_all(line.as_bytes()).and_then(|()| writer.flush()) {
            crate::platform::process::kill_process_group(pid);
            let _ = child.wait();
            super::refresh_session(session);
            return Err(SpecialistFailure {
                kind: FailureKind::Failed,
                message: format!("{CLI}: could not send prompt: {error}"),
            });
        }
    }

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

    let mut reader = Reader::new(opts.model);
    let mut deadline = Instant::now() + opts.timeout;
    let mut outcome: Option<ClaudeResult> = None;
    let mut exit: Option<crate::platform::sandbox::SandboxExitStatus> = None;
    let mut stop: Option<SpecialistFailure> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            stop = Some(SpecialistFailure {
                kind: FailureKind::Cancelled,
                message: "Cancelled.".into(),
            });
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
                        stop = Some(SpecialistFailure {
                            kind: FailureKind::Failed,
                            message: error,
                        });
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
                        stop = Some(SpecialistFailure {
                            kind: FailureKind::Timeout,
                            message: format!(
                                "The specialist was inactive for {} and was stopped.",
                                format_duration(opts.timeout)
                            ),
                        });
                        break;
                    }
                }
                Err(_) => {
                    stop = Some(SpecialistFailure {
                        kind: FailureKind::Failed,
                        message: "Cannot wait for Claude Code".into(),
                    });
                    break;
                }
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // End stdin once the turn settles so `claude -p --input-format stream-json` exits cleanly.
    drop(stdin);

    if stop.is_none() && exit.is_none() {
        let grace = Instant::now() + EXIT_GRACE;
        loop {
            if outcome.is_none() && cancel.load(Ordering::Acquire) {
                stop = Some(SpecialistFailure {
                    kind: FailureKind::Cancelled,
                    message: "Cancelled.".into(),
                });
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit = Some(status);
                    break;
                }
                Ok(None) if Instant::now() < grace => thread::sleep(Duration::from_millis(10)),
                Ok(None) => break,
                Err(_) => break,
            }
        }
    }

    crate::platform::process::kill_process_group(pid);
    let _ = child.wait();
    super::refresh_session(session);
    drop(receiver);
    let _ = lines.join();
    let stderr = tail.join().unwrap_or_default();

    if let Some(stop) = stop {
        return Err(stop);
    }
    if let Some(result) = outcome {
        if result.refused || (result.error && is_usage_policy_refusal(&result.text)) {
            return Err(SpecialistFailure {
                kind: FailureKind::Refused,
                message: REFUSED.into(),
            });
        }
        if result.error {
            let detail = Some(result.text.as_str())
                .filter(|t| !t.trim().is_empty())
                .or_else(|| result.reason.as_deref().filter(|t| !t.trim().is_empty()))
                .or_else(|| Some(stderr.as_str()).filter(|t| !t.trim().is_empty()))
                .unwrap_or("the run failed.");
            return Err(classify_failure(detail));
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
    Err(classify_failure(&detail.unwrap_or_else(|| {
        format!("{CLI} stopped without an answer (exit {code}).")
    })))
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 60 {
        format!("{} min", (secs + 30) / 60)
    } else {
        format!("{secs} s")
    }
}

fn spawn_error(program: &Path, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        if program.components().count() <= 1 {
            return format!("{CLI} did not start: the `{COMMAND}` command was not found in PATH");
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

/// Port of legacy `StreamReader` (`src/main/specialist/stream.ts`).
pub(crate) struct Reader {
    pub session: Option<String>,
    pub model: String,
    pub result: Option<ClaudeResult>,
    refused: bool,
    subagents: HashMap<String, String>,
    tools: HashMap<String, String>,
    progress: HashMap<String, u64>,
}

impl Reader {
    pub(crate) fn new(model: &str) -> Self {
        Self {
            session: None,
            model: model.to_owned(),
            result: None,
            refused: false,
            subagents: HashMap::new(),
            tools: HashMap::new(),
            progress: HashMap::new(),
        }
    }

    pub(crate) fn line(&mut self, raw: &str) -> Vec<StreamEvent> {
        if raw.trim().is_empty() {
            return Vec::new();
        }
        let Ok(event) = serde_json::from_str::<Value>(raw) else {
            let (output, _) = cap(&clean_str(raw), RESULT_CAP);
            return vec![StreamEvent {
                kind: "unknown",
                summary: "Unparsed output line".into(),
                payload: json!({ "output": output }),
            }];
        };
        let Some(obj) = event.as_object() else {
            let (output, _) = cap(&clean_str(raw), RESULT_CAP);
            return vec![StreamEvent {
                kind: "unknown",
                summary: "Output line that is not an object".into(),
                payload: json!({ "output": output }),
            }];
        };
        if let Some(sid) = obj.get("session_id").and_then(Value::as_str) {
            self.session = Some(clean_str(sid));
        }
        let kind = clean_val(obj.get("type"));
        match kind.as_str() {
            "system" => self.system(obj),
            "assistant" => self.assistant(obj),
            "user" => self.tool_results(obj),
            "tool_progress" => self.tool_progress(obj),
            "result" => vec![self.finish(obj)],
            "stream_event" | "rate_limit_event" => Vec::new(),
            other => {
                let (output, _) = cap(&clean_str(raw), RESULT_CAP);
                vec![StreamEvent {
                    kind: "unknown",
                    summary: format!("Unknown event: {other}"),
                    payload: json!({ "output": output }),
                }]
            }
        }
    }

    fn system(&mut self, obj: &serde_json::Map<String, Value>) -> Vec<StreamEvent> {
        let subtype = clean_val(obj.get("subtype"));
        if subtype != "init" {
            return Vec::new();
        }
        let model = clean_val(obj.get("model"));
        if !model.is_empty() {
            self.model = model.clone();
        }
        let tools_count = obj
            .get("tools")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        vec![StreamEvent {
            kind: "init",
            summary: format!("Claude Code initialized ({})", if model.is_empty() { &self.model } else { &model }),
            payload: json!({
                "session": self.session,
                "model": self.model,
                "tools": tools_count,
            }),
        }]
    }

    fn agent_of(&self, parent_id: Option<&Value>) -> Option<String> {
        let id = clean_val(parent_id);
        if id.is_empty() {
            None
        } else {
            self.subagents.get(&id).cloned()
        }
    }

    fn blocks<'a>(obj: &'a serde_json::Map<String, Value>) -> &'a [Value] {
        obj.get("message")
            .and_then(Value::as_object)
            .and_then(|msg| msg.get("content"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn assistant(&mut self, obj: &serde_json::Map<String, Value>) -> Vec<StreamEvent> {
        if let Some(msg) = obj.get("message").and_then(Value::as_object) {
            if msg.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
                self.refused = true;
            }
            if let Some(m) = msg.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                self.model = clean_str(m);
            }
        }
        let who = self.agent_of(obj.get("parent_tool_use_id"));
        let mut out = Vec::new();
        for block in Self::blocks(obj) {
            let Some(b) = block.as_object() else {
                continue;
            };
            match clean_val(b.get("type")).as_str() {
                "thinking" => {
                    let raw = clean_val(b.get("thinking"));
                    if raw.trim().is_empty() {
                        continue;
                    }
                    let (text, truncated) = cap(&raw, TEXT_CAP);
                    let summary = first_line(&text).to_owned();
                    let mut payload = json!({ "output": text });
                    if let Some(sub) = &who {
                        payload["subagent"] = json!(sub);
                    }
                    if truncated {
                        payload["truncated"] = json!(true);
                    }
                    out.push(StreamEvent {
                        kind: "thinking",
                        summary,
                        payload,
                    });
                }
                "text" => {
                    let raw = clean_val(b.get("text"));
                    if raw.trim().is_empty() {
                        continue;
                    }
                    let (text, truncated) = cap(&raw, TEXT_CAP);
                    let summary = first_line(&text).to_owned();
                    let mut payload = json!({ "output": text });
                    if let Some(sub) = &who {
                        payload["subagent"] = json!(sub);
                    }
                    if truncated {
                        payload["truncated"] = json!(true);
                    }
                    out.push(StreamEvent {
                        kind: "text",
                        summary,
                        payload,
                    });
                }
                "tool_use" => out.push(self.call_event(b, who.as_deref())),
                _ => {}
            }
        }
        out
    }

    fn call_event(&mut self, b: &serde_json::Map<String, Value>, who: Option<&str>) -> StreamEvent {
        let id = clean_val(b.get("id"));
        let tool = clean_val(b.get("name"));
        self.tools.insert(id.clone(), tool.clone());
        let mut input = b
            .get("input")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if tool == "Agent" || tool == "Task" {
            let role = {
                let r = clean_val(input.get("subagent_type"));
                if r.is_empty() {
                    "general-purpose".to_owned()
                } else {
                    r
                }
            };
            self.subagents.insert(id.clone(), role.clone());
            let desc = {
                let d = clean_val(input.get("description"));
                if d.is_empty() {
                    clean_val(input.get("prompt"))
                } else {
                    d
                }
            };
            input.clear();
            input.insert("subagent_type".into(), json!(role));
            input.insert("description".into(), json!(desc));
        }
        let files = files_of(&tool, &input);
        let target = files
            .first()
            .and_then(|f| f.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let (args_text, truncated) = cap(&Value::Object(input).to_string(), ARGS_CAP);
        let summary = if target.is_empty() {
            tool.clone()
        } else {
            format!("{tool} {target}")
        };
        let mut payload = json!({
            "tool": tool,
            "callId": id,
            "input": args_text,
            "files": files,
        });
        if let Some(sub) = who {
            payload["subagent"] = json!(sub);
        }
        if truncated {
            payload["truncated"] = json!(true);
        }
        StreamEvent {
            kind: "tool.call",
            summary,
            payload,
        }
    }

    fn tool_progress(&mut self, obj: &serde_json::Map<String, Value>) -> Vec<StreamEvent> {
        let parent = clean_val(obj.get("parent_tool_use_id"));
        let id = if !parent.is_empty() {
            parent
        } else {
            let raw = clean_val(obj.get("tool_use_id"));
            strip_heartbeat_suffix(&raw).to_owned()
        };
        if id.is_empty() {
            return Vec::new();
        }
        let elapsed = num_u64(obj.get("elapsed_time_seconds"));
        if let Some(&last) = self.progress.get(&id)
            && elapsed.saturating_sub(last) < PROGRESS_STEP_S
        {
            return Vec::new();
        }
        self.progress.insert(id.clone(), elapsed);
        let tool = self
            .tools
            .get(&id)
            .cloned()
            .unwrap_or_else(|| clean_val(obj.get("tool_name")));
        let label = if tool.is_empty() { "tool" } else { tool.as_str() };
        vec![StreamEvent {
            kind: "tool.progress",
            summary: format!("{label} running for {elapsed}s"),
            payload: json!({
                "tool": tool,
                "callId": id,
                "elapsedSeconds": elapsed,
            }),
        }]
    }

    fn tool_results(&mut self, obj: &serde_json::Map<String, Value>) -> Vec<StreamEvent> {
        let who = self.agent_of(obj.get("parent_tool_use_id"));
        let mut out = Vec::new();
        for block in Self::blocks(obj) {
            let Some(b) = block.as_object() else {
                continue;
            };
            if clean_val(b.get("type")) != "tool_result" {
                continue;
            }
            let id = clean_val(b.get("tool_use_id"));
            let raw_text = match b.get("content") {
                Some(Value::String(s)) => clean_str(s),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .filter_map(Value::as_object)
                    .filter(|p| clean_val(p.get("type")) == "text")
                    .map(|p| clean_val(p.get("text")))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let (text, truncated) = cap(&raw_text, RESULT_CAP);
            let tool = self.tools.get(&id).cloned().unwrap_or_default();
            self.progress.remove(&id);
            let is_error = b.get("is_error").and_then(Value::as_bool) == Some(true);
            let label = if tool.is_empty() { "tool" } else { tool.as_str() };
            let head = first_line(&text);
            let summary = if head.is_empty() {
                format!("{label} {}", if is_error { "failed" } else { "returned" })
            } else {
                format!(
                    "{label} {}: {head}",
                    if is_error { "failed" } else { "returned" }
                )
            };
            let mut payload = json!({
                "tool": tool,
                "callId": id,
                "output": text,
            });
            if is_error {
                let err: String = text.chars().take(500).collect();
                payload["error"] = json!(if err.is_empty() { "failed" } else { err.as_str() });
            }
            if let Some(sub) = &who {
                payload["subagent"] = json!(sub);
            }
            if truncated {
                payload["truncated"] = json!(true);
            }
            out.push(StreamEvent {
                kind: "tool.result",
                summary,
                payload,
            });
        }
        out
    }

    fn finish(&mut self, obj: &serde_json::Map<String, Value>) -> StreamEvent {
        let usage = obj.get("usage").and_then(Value::as_object);
        let first_model = obj
            .get("modelUsage")
            .and_then(Value::as_object)
            .and_then(|m| m.keys().next().cloned());
        let subtype = obj.get("subtype").and_then(Value::as_str);
        let error = obj.get("is_error").and_then(Value::as_bool) == Some(true)
            || subtype.is_some_and(|s| s != "success");
        let text = clean_val(obj.get("result")).trim().to_owned();
        let duration_ms = num_u64(obj.get("duration_ms"));
        let cost_usd = obj
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite());
        let tokens_in = num_u64(usage.and_then(|u| u.get("input_tokens")));
        let tokens_out = num_u64(usage.and_then(|u| u.get("output_tokens")));
        let cache_tokens = num_u64(usage.and_then(|u| u.get("cache_creation_input_tokens")))
            + num_u64(usage.and_then(|u| u.get("cache_read_input_tokens")));
        let model = if !self.model.is_empty() {
            self.model.clone()
        } else {
            first_model.unwrap_or_else(|| "claude".to_owned())
        };
        let reason = if error {
            let r = clean_val(obj.get("api_error_status").or_else(|| obj.get("subtype")));
            (!r.is_empty()).then_some(r)
        } else {
            None
        };
        let refused = self.refused || (error && is_usage_policy_refusal(&text));
        self.refused = false;
        let res = ClaudeResult {
            text: text.clone(),
            session: self.session.clone(),
            duration_ms,
            cost_usd,
            tokens_in,
            tokens_out,
            cache_tokens,
            model: model.clone(),
            error,
            reason: reason.clone(),
            refused,
        };
        self.result = Some(res);
        let (capped, truncated) = cap(&text, TEXT_CAP);
        let summary = if error {
            let why = reason
                .as_deref()
                .or_else(|| {
                    let l = first_line(&capped);
                    (!l.is_empty()).then_some(l)
                })
                .unwrap_or("error");
            format!("Specialist failed: {why}")
        } else {
            format!("Specialist answered in {:.1} s", duration_ms as f64 / 1000.0)
        };
        let mut payload = json!({
            "output": capped,
            "model": model,
            "tokensIn": tokens_in,
            "tokensOut": tokens_out,
            "cacheTokens": cache_tokens,
            "durationMs": duration_ms,
            "session": self.session,
        });
        if let Some(cost) = cost_usd {
            payload["costUsd"] = json!(cost);
            payload["estimate"] = json!(true);
        }
        if error {
            payload["error"] = json!(reason.as_deref().unwrap_or("error"));
        }
        if truncated {
            payload["truncated"] = json!(true);
        }
        StreamEvent {
            kind: "result",
            summary,
            payload,
        }
    }
}

fn strip_heartbeat_suffix(s: &str) -> &str {
    if let Some((prefix, digits)) = s.rsplit_once("-heartbeat-")
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return prefix;
    }
    s
}

/// `/work/src/a.ts` → `src/a.ts` (`stream.ts:28-32`).
pub(crate) fn from_work(path: &str) -> String {
    let s = path.replace('\\', "/");
    if s == "/work" {
        return ".".to_owned();
    }
    s.strip_prefix("/work/").unwrap_or(&s).to_owned()
}

fn files_of(tool: &str, input: &serde_json::Map<String, Value>) -> Vec<Value> {
    if tool.starts_with("mcp__rea__") {
        if let Some(p) = REA_PATH_ARGS
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .filter(|s| !s.is_empty())
        {
            return vec![json!({ "path": from_work(&clean_str(p)), "op": "read" })];
        }
        return Vec::new();
    }
    let op = if WRITE_TOOLS.contains(&tool) {
        "write"
    } else if READ_TOOLS.contains(&tool) {
        "read"
    } else {
        return Vec::new();
    };
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .or_else(|| input.get("path"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match path {
        Some(p) => vec![json!({ "path": from_work(&clean_str(p)), "op": op })],
        None => Vec::new(),
    }
}

fn clean_str(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            let code = c as u32;
            !((code <= 0x08)
                || (0x0b..=0x1f).contains(&code)
                || (0x7f..=0x9f).contains(&code))
        })
        .collect()
}

fn clean_val(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => clean_str(s),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn cap(text: &str, limit: usize) -> (String, bool) {
    if text.chars().count() > limit {
        (text.chars().take(limit).collect(), true)
    } else {
        (text.to_owned(), false)
    }
}

fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or("")
}

fn num_u64(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64))
            .unwrap_or(0),
        _ => 0,
    }
}

