//! The Codex CLI as a specialist runtime, ported from the legacy
//! `src/main/specialist/codex.ts` (`codexArgs`, `CodexStreamReader`) and `stream.ts` (caps and
//! `fromWork`).
//!
//! The argv is the legacy one, in the same order: an optional global `-c
//! model_reasoning_effort=<effort>` before `exec` (legacy `codexArgs`, codex.ts:33-49), then
//! `exec --json --skip-git-repo-check --ephemeral --dangerously-bypass-approvals-and-sandbox -m
//! <model> <prompt>`. `codex exec --help` of codex-cli 0.167.0 lists every one of those flags.
//!
//! The legacy wraps the command in `env HOME=/home/agent CODEX_HOME=/home/agent/.codex` because it
//! runs inside its container, where `/home/agent/.codex` is a bind mount of the per-run home. This
//! port has no container: the CLI runs as the user, so it keeps the environment it is given and
//! therefore the user's own Codex sign-in in `~/.codex`. That env prefix is the only part of the
//! legacy command that is not reproduced. For the same reason `--dangerously-bypass-approvals-and-sandbox`
//! is no longer bounded by a container: Codex runs commands as the user, with the project folder as
//! its working directory.
//!
//! The NDJSON the reader maps is the one `codex exec --json` prints (codex.ts:161-303): a
//! `thread.started`, `item.started`/`item.completed` items (`agent_message`, `reasoning`,
//! `command_execution`, `mcp_tool_call`, `file_change`) and `turn.completed`/`turn.failed`. The
//! binary of codex-cli 0.167.0 carries the same serialized names, plus `turn.started`,
//! `item.updated`, `web_search` and `todo_list`; the legacy reader ignores the unknown ones and so
//! does this port.
use std::{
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

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`codex.ts:28-30`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// The stderr tail the legacy keeps for a failure (`codex.ts:361`).
const STDERR_CAP: usize = 4_000;
/// What the user reads for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// The legacy waits for `codex exec` to exit after its result (`codex.ts:393-395`); bounded here so
/// a child that keeps a pipe open cannot hang the turn.
const EXIT_GRACE: Duration = Duration::from_secs(30);

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, as `StreamResult` in `stream.ts`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CodexResult {
    pub text: String,
    pub session: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_tokens: u64,
    pub error: bool,
    pub reason: Option<String>,
    pub refused: bool,
}

/// Everything one `codex exec` turn needs. `program` is `codex` in production and the fixture in
/// tests; it is never looked up or rewritten by this module.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it, as in `CodexSession.send` (`codex.ts:369-372`).
    pub timeout: Duration,
}

/// The legacy `codexArgs` (`codex.ts:33-49`) without the container's `env` prefix.
pub(crate) fn args(model: &str, prompt: &str, effort: Option<&str>) -> Vec<String> {
    let mut argv = Vec::new();
    if let Some(effort) = effort.filter(|value| !value.is_empty() && *value != "default") {
        argv.push("-c".to_owned());
        argv.push(format!("model_reasoning_effort={effort}"));
    }
    argv.extend([
        "exec".to_owned(),
        "--json".to_owned(),
        "--skip-git-repo-check".to_owned(),
        "--ephemeral".to_owned(),
        "--dangerously-bypass-approvals-and-sandbox".to_owned(),
        "-m".to_owned(),
        model.to_owned(),
        prompt.to_owned(),
    ]);
    argv
}

pub(crate) fn program() -> PathBuf {
    super::cli_program_or_name("codex")
}

/// Whether the CLI is installed through the portable PATH/PATHEXT lookup.
pub(crate) fn available() -> bool {
    super::cli_available("codex")
}

/// Missing-CLI message naming the real executable.
pub(crate) fn missing() -> String {
    "Codex did not start: the `codex` command was not found in PATH".to_owned()
}


pub(crate) fn run_with(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
) -> Result<CodexResult, String> {
    run_with_env(opts, cancel, on_event, workspace, &[])
}

pub(crate) fn run_with_env(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
    extra_env: &[(&str, &str)],
) -> Result<CodexResult, String> {
    if !opts.workdir.is_dir() {
        return Err("Project folder is unavailable".into());
    }
    if opts.program.components().count() <= 1 && !available() {
        return Err(missing());
    }
    let argv = args(opts.model, opts.prompt, opts.effort);
    let (mut command, session) =
        super::command(super::Cli::Codex, opts.program, opts.workdir, workspace, extra_env)?;
    command.new_process_group();
    let mut child = command
        .args(&argv)
        .stdin(crate::platform::sandbox::SandboxStdio::Null)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| spawn_error(opts.program, &error))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("Missing Codex stdout")?;
    let stderr = child.stderr.take().ok_or("Missing Codex stderr")?;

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
    let mut outcome: Option<CodexResult> = None;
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
                        stop = Some("Codex stopped without an answer (no output).".into());
                        break;
                    }
                }
                Err(_) => {
                    stop = Some("Cannot wait for Codex".into());
                    break;
                }
            },
            // stdout reached EOF: the process is closing; fall through to collect it.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // A turn is one process: wait for it, as the legacy does, before the next turn can reuse it.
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
                    stop = Some("Cannot wait for Codex".into());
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
            return Err(classify(text));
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
    Err(classify(&detail.unwrap_or_else(|| {
        format!("Codex stopped without an answer (exit {code}).")
    })))
}

fn spawn_error(program: &Path, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        if program.components().count() <= 1 {
            return "Codex did not start: the `codex` command was not found in PATH".into();
        }
        return format!("Codex did not start: {} was not found", program.display());
    }
    format!("Codex did not start: {error}")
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

/// `CodexStreamReader` (`codex.ts:149-307`): one stdout line, the events it brings.
pub(crate) struct Reader<'a> {
    model: String,
    root: &'a Path,
    pub session: Option<String>,
    text: String,
    error: String,
    pub result: Option<CodexResult>,
}

impl<'a> Reader<'a> {
    pub fn new(model: &str, root: &'a Path) -> Self {
        Self {
            model: model.to_owned(),
            root,
            session: None,
            text: String::new(),
            error: String::new(),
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
        let kind = clean(event.get("type"));
        match kind.as_str() {
            "thread.started" => {
                if let Some(id) = event.get("thread_id").and_then(Value::as_str) {
                    self.session = Some(id.to_owned());
                }
                vec![StreamEvent {
                    kind: "init",
                    summary: format!("codex {}", self.model),
                    payload: json!({"model":self.model,"session":self.session,"runtime":"codex"}),
                }]
            }
            "item.started" | "item.completed" => self.item(
                event.get("item").unwrap_or(&Value::Null),
                kind == "item.started",
            ),
            "turn.completed" => vec![self.finish(event.get("usage"), false, "")],
            "turn.failed" => {
                let message = match event.get("error") {
                    Some(value) if value.is_object() => clean(value.get("message")),
                    _ => clean(event.get("message")),
                };
                let reason = if message.trim().is_empty() {
                    "the turn failed".to_owned()
                } else {
                    message
                };
                self.error.push_str(&reason);
                vec![self.finish(None, true, &reason)]
            }
            "error" => {
                self.error.push_str(&clean(event.get("message")));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn item(&mut self, value: &Value, started: bool) -> Vec<StreamEvent> {
        if !value.is_object() {
            return Vec::new();
        }
        let item_type = clean(value.get("type"));
        let id = clean(value.get("id"));
        match item_type.as_str() {
            "agent_message" => {
                let text = clean(value.get("text"));
                if text.is_empty() {
                    return Vec::new();
                }
                self.text = text.clone();
                vec![StreamEvent {
                    kind: "text",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text,TEXT_CAP)}),
                }]
            }
            "reasoning" => {
                let text = clean(value.get("text"));
                let text = if text.is_empty() {
                    clean(value.get("summary"))
                } else {
                    text
                };
                if text.is_empty() {
                    return Vec::new();
                }
                vec![StreamEvent {
                    kind: "thinking",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text,TEXT_CAP)}),
                }]
            }
            "command_execution" => {
                let command = clean(value.get("command"));
                if started {
                    let input = cap(&json!({"command":command}).to_string(), ARGS_CAP);
                    vec![StreamEvent {
                        kind: "tool.call",
                        summary: format!("shell {}", first_chars(&first_line(&command), 80)),
                        payload: json!({"tool":"shell","callId":id,"input":input,"files":[]}),
                    }]
                } else {
                    let output = cap(&clean(value.get("aggregated_output")), RESULT_CAP);
                    let failed = value
                        .get("exit_code")
                        .is_some_and(|code| !code.is_null() && code.as_i64() != Some(0));
                    let mut payload = json!({"tool":"shell","callId":id,"output":output});
                    if failed {
                        payload["error"] = json!(if output.is_empty() {
                            "failed".to_owned()
                        } else {
                            cap(&output, 500)
                        });
                    }
                    vec![StreamEvent {
                        kind: "tool.result",
                        summary: format!(
                            "shell {}{}",
                            if failed { "failed" } else { "returned" },
                            if output.is_empty() {
                                String::new()
                            } else {
                                format!(": {}", first_line(&output))
                            }
                        ),
                        payload,
                    }]
                }
            }
            "mcp_tool_call" => {
                let name = format!(
                    "mcp:{}:{}",
                    clean(value.get("server")),
                    clean(value.get("tool"))
                );
                let input = value
                    .get("arguments")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if started {
                    let path = input
                        .get("path")
                        .and_then(Value::as_str)
                        .or_else(|| input.get("file_path").and_then(Value::as_str))
                        .unwrap_or("")
                        .to_owned();
                    let files = if path.is_empty() {
                        Vec::new()
                    } else {
                        vec![json!({"path":self.work_path(&clean_text(&path)),"op":"read"})]
                    };
                    vec![StreamEvent {
                        kind: "tool.call",
                        summary: format!(
                            "{name}{}",
                            files
                                .first()
                                .and_then(|file| file.get("path"))
                                .and_then(Value::as_str)
                                .map(|path| format!(" {path}"))
                                .unwrap_or_default()
                        ),
                        payload: json!({"tool":name,"callId":id,"input":cap(&input.to_string(), ARGS_CAP),"files":files}),
                    }]
                } else {
                    let content = value
                        .get("result")
                        .and_then(|result| result.get("content"))
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let output = cap(
                        &content
                            .iter()
                            .filter(|block| clean(block.get("type")) == "text")
                            .map(|block| clean(block.get("text")))
                            .collect::<Vec<_>>()
                            .join("\n"),
                        RESULT_CAP,
                    );
                    let failed = clean(value.get("status")) == "failed"
                        || value.get("error").is_some_and(|error| !error.is_null());
                    let mut payload = json!({"tool":name,"callId":id,"output":output});
                    if failed {
                        let explicit = cap(&clean(value.get("error")), 500);
                        payload["error"] = json!(if explicit.is_empty() {
                            if output.is_empty() {
                                "failed".to_owned()
                            } else {
                                cap(&output, 500)
                            }
                        } else {
                            explicit
                        });
                    }
                    vec![StreamEvent {
                        kind: "tool.result",
                        summary: format!(
                            "{name} {}{}",
                            if failed { "failed" } else { "returned" },
                            if output.is_empty() {
                                String::new()
                            } else {
                                format!(": {}", first_line(&output))
                            }
                        ),
                        payload,
                    }]
                }
            }
            "file_change" => {
                let changes = value
                    .get("changes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let files: Vec<Value> = changes
                    .iter()
                    .filter(|change| change.is_object())
                    .map(|change| {
                        json!({"path":self.work_path(&clean(change.get("path"))),"op":"write"})
                    })
                    .filter(|file| {
                        file.get("path")
                            .and_then(Value::as_str)
                            .is_some_and(|path| !path.is_empty())
                    })
                    .collect();
                if started {
                    vec![StreamEvent {
                        kind: "tool.call",
                        summary: format!(
                            "apply_patch {}",
                            files
                                .iter()
                                .filter_map(|file| file.get("path").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        payload: json!({"tool":"apply_patch","callId":id,"input":cap(&Value::Array(changes).to_string(), ARGS_CAP),"files":files}),
                    }]
                } else {
                    let status = clean(value.get("status"));
                    let status = if status.trim().is_empty() {
                        "returned".to_owned()
                    } else {
                        status
                    };
                    vec![StreamEvent {
                        kind: "tool.result",
                        summary: format!("apply_patch {status}"),
                        payload: json!({"tool":"apply_patch","callId":id,"output":cap(&Value::Array(changes).to_string(), RESULT_CAP),"files":files}),
                    }]
                }
            }
            _ => Vec::new(),
        }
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

    fn finish(&mut self, usage: Option<&Value>, failed: bool, reason: &str) -> StreamEvent {
        let usage = usage.filter(|value| value.is_object());
        let text = self.text.trim().to_owned();
        let error = if reason.trim().is_empty() {
            self.error.trim().to_owned()
        } else {
            reason.trim().to_owned()
        };
        let refused = is_refused(&error) || is_refused(&text);
        let result = CodexResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in: tokens(usage, "input_tokens"),
            tokens_out: tokens(usage, "output_tokens"),
            cache_tokens: tokens(usage, "cached_input_tokens"),
            error: failed || !error.is_empty(),
            reason: (!error.is_empty()).then(|| cap(&error, 500)),
            refused,
        };
        let mut payload = json!({
            "text": text,
            "model": self.model,
            "tokensIn": result.tokens_in,
            "tokensOut": result.tokens_out,
            "cacheTokens": result.cache_tokens,
            "session": result.session,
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
                "{}: {} in, {} out",
                self.model, result.tokens_in, result.tokens_out
            ),
            payload,
        };
        self.result = Some(result);
        event
    }
}

fn tokens(usage: Option<&Value>, key: &str) -> u64 {
    usage
        .and_then(|usage| usage.get(key))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map_or(0, |value| value as u64)
}

fn unknown(summary: &str, raw: &str) -> StreamEvent {
    StreamEvent {
        kind: "unknown",
        summary: summary.to_owned(),
        payload: json!({"output":cap(&clean_text(raw), RESULT_CAP)}),
    }
}

/// `classifyCodexFailure` (`codex.ts:305-312`): a quota, a rejected key, a safeguard refusal, or the
/// failure itself with Codex's own words.
pub(crate) fn classify(text: &str) -> String {
    let lower = text.to_lowercase();
    let limited = ["usage limit", "quota", "too many requests"]
        .iter()
        .any(|needle| lower.contains(needle))
        || ["rate limit", "rate-limit", "ratelimit"]
            .iter()
            .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "429");
    if limited {
        let detail = if text.contains("reset") {
            format!(" ({})", cap(text, 200))
        } else {
            String::new()
        };
        return format!("The OpenAI session's limit is reached{detail}.");
    }
    let auth = [
        "unauthorized",
        "not logged in",
        "sign in",
        "invalid api key",
        "authentication",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "401");
    if auth {
        return "Codex is not signed in. Sign in with ChatGPT from Integrations.".into();
    }
    if is_refused(text) {
        return REFUSED.into();
    }
    format!(
        "Codex: {}",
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

/// Legacy `cap` in `codex.ts` (a plain string cut at `limit`).
fn cap(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn first_line(text: &str) -> String {
    text.split('\n').next().unwrap_or("").to_owned()
}

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

