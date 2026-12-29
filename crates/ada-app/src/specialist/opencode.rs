//! The OpenCode CLI as a specialist runtime, ported from the legacy
//! `src/main/specialist/opencode.ts` (`OpenCodeStreamReader`) and its argv in
//! `src/main/sandbox/docker.ts:446-465` (`opencodeArgs`).
//!
//! The argv is the legacy one, in the same order: `run --format json -m <model>#<effort> --auto
//! [--session <id>] <prompt>`. The effort rides on the model id (`model#effort`), as the global
//! `--effort` of other CLIs would contradict OpenCode's own model naming; `default` adds nothing.
//!
//! The legacy wraps the command in `env HOME=/home/agent` and writes a provider config
//! (`writeOpenCodeConfig`, opencode.ts:41-85) with the Go key, because it runs inside its container
//! and OpenCode v2 keeps the credential in its database. This port has no container: the CLI runs
//! as the user, keeps the environment it is given and signs in with the user's own OpenCode, so
//! there is no config to write and no key to copy. That written config is the only part of the
//! legacy OpenCode path that is not reproduced, and the model string is therefore the one the
//! runtime is configured with (legacy's `opencode-go/` prefix came from that written config).
//!
//! The legacy kept one OpenCode session across the turns of a delegation and passed `--session` on
//! the later ones. This port runs one turn per delegation, as it does for Codex, so the dispatch
//! passes no session; `Run::session` and the argv keep the flag for when a turn has one.
//!
//! The NDJSON the reader maps is the one `opencode run --format json` prints (opencode.ts:97-216):
//! `step_start`, `text`, `reasoning`, `tool_use` and `step_finish` with the step's tokens. The
//! lines the tests replay are the ones the legacy's own suite recorded from a real run
//! (`tests/opencode.test.ts`). Unknown events bring no event rather than an invented one.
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

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`opencode.ts:19-21`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// The stderr tail the legacy keeps for a failure (`opencode.ts:251`).
const STDERR_CAP: usize = 4_000;
/// What the user reads for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// The legacy waits for the process to exit after its result; bounded here so a child that keeps a
/// pipe open cannot hang the turn.
const EXIT_GRACE: Duration = Duration::from_secs(30);

/// The command name and the label its failures use.
const COMMAND: &str = "opencode";
const CLI: &str = "OpenCode";

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, as `StreamResult` in `stream.ts`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenCodeResult {
    pub text: String,
    pub session: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_tokens: u64,
    pub error: bool,
    pub reason: Option<String>,
    pub refused: bool,
}

/// Everything one `opencode run` turn needs. `program` is `opencode` in production and the fixture
/// in tests; it is never looked up or rewritten by this module.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    /// The OpenCode session a later turn resumes (legacy `--session`); a first turn carries none.
    pub session: Option<&'a str>,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it, as in `OpenCodeSession.send`.
    pub timeout: Duration,
}

/// The legacy `opencodeArgs` (`docker.ts:446-465`) without the container's `env` prefix.
pub(crate) fn args(
    model: &str,
    effort: Option<&str>,
    session: Option<&str>,
    prompt: &str,
) -> Vec<String> {
    let model = match effort.filter(|value| !value.is_empty() && *value != "default") {
        Some(effort) => format!("{model}#{effort}"),
        None => model.to_owned(),
    };
    let mut argv = vec![
        "run".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
        "-m".to_owned(),
        model,
        "--auto".to_owned(),
    ];
    if let Some(session) = session.filter(|value| !value.is_empty()) {
        argv.push("--session".to_owned());
        argv.push(session.to_owned());
    }
    argv.push(prompt.to_owned());
    argv
}

/// Port of the official OpenCode CLI used by chat turns with free OpenCode models. `ready` is the
/// cached bounded local `--version` probe (fail-closed); `run` is the NDJSON `opencode run` runner
/// in the project folder. Tests inject a fake implementation to verify argv/gating without processes.
pub(crate) trait CliRoute {
    fn ready(&self) -> bool;
    fn run(
        &self,
        opts: &Run<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    ) -> Result<OpenCodeResult, String>;
}

pub(crate) struct LiveCliRoute;

pub(crate) static LIVE_CLI_ROUTE: LiveCliRoute = LiveCliRoute;

impl CliRoute for LiveCliRoute {
    fn ready(&self) -> bool {
        crate::providers::opencode_cli_ready_cached()
    }

    fn run(
        &self,
        opts: &Run<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    ) -> Result<OpenCodeResult, String> {
        run_with_env(opts, cancel, on_event, None, &[])
    }
}

/// The `-m` value for a chat turn: `opencode/<id>` (provider-qualified, never a secret).
pub(crate) fn chat_model(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.starts_with("opencode/") {
        trimmed.to_owned()
    } else {
        format!("opencode/{trimmed}")
    }
}

pub(crate) fn program() -> PathBuf {
    super::cli_program_or_name(COMMAND)
}

/// Whether the CLI is installed: `which opencode` (portable PATH/PATHEXT), without starting it.
pub(crate) fn available() -> bool {
    super::cli_available(COMMAND)
}

/// What a missing binary reads as. It names the CLI, so a specialist configured with a CLI this
/// machine does not have says which one is missing instead of leaving the turn waiting.
pub(crate) fn missing() -> String {
    format!("{CLI} did not start: the `{COMMAND}` command was not found in PATH")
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
) -> Result<OpenCodeResult, String> {
    run_with_env(opts, cancel, on_event, workspace, &[])
}

pub(crate) fn run_with_env(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
    extra_env: &[(&str, &str)],
) -> Result<OpenCodeResult, String> {
    if !opts.workdir.is_dir() {
        return Err("Project folder is unavailable".into());
    }
    if native(opts.program) && !available() {
        return Err(missing());
    }
    let argv = args(opts.model, opts.effort, opts.session, opts.prompt);
    let (mut command, session) =
        super::command(super::Cli::OpenCode, opts.program, opts.workdir, workspace, extra_env)?;
    command.new_process_group();
    let mut child = command
        .args(&argv)
        .stdin(crate::platform::sandbox::SandboxStdio::Null)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| spawn_error(opts.program, &error))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("Missing OpenCode stdout")?;
    let stderr = child.stderr.take().ok_or("Missing OpenCode stderr")?;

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
    let mut outcome: Option<OpenCodeResult> = None;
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
                .unwrap_or("the run failed");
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
        format!("{CLI} stopped without an answer (exit {code}).")
    })))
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

/// `OpenCodeStreamReader` (`opencode.ts:97-216`): one stdout line, the events it brings.
pub(crate) struct Reader<'a> {
    model: String,
    root: &'a Path,
    pub session: Option<String>,
    text: String,
    error: String,
    tokens: Tokens,
    init: bool,
    pub result: Option<OpenCodeResult>,
}

#[derive(Default, Clone, Copy)]
struct Tokens {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

impl<'a> Reader<'a> {
    pub fn new(model: &str, root: &'a Path) -> Self {
        Self {
            model: model.to_owned(),
            root,
            session: None,
            text: String::new(),
            error: String::new(),
            tokens: Tokens::default(),
            init: false,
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
        if let Some(id) = event.get("sessionID").and_then(Value::as_str) {
            self.session = Some(id.to_owned());
        }
        let kind = clean(event.get("type"));
        let part = event
            .get("part")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        match kind.as_str() {
            "step_start" => {
                if self.init {
                    return Vec::new();
                }
                self.init = true;
                vec![StreamEvent {
                    kind: "init",
                    summary: format!("opencode {}", self.model),
                    payload: json!({"model":self.model,"session":self.session,"runtime":"opencode"}),
                }]
            }
            "text" => {
                let text = clean(part.get("text")).trim().to_owned();
                if text.is_empty() {
                    return Vec::new();
                }
                if self.text.is_empty() {
                    self.text = text.clone();
                } else {
                    self.text = format!("{}\n{text}", self.text);
                }
                vec![StreamEvent {
                    kind: "text",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text, TEXT_CAP)}),
                }]
            }
            "reasoning" => {
                let text = clean(Some(
                    part.get("text")
                        .filter(|value| !value.is_null())
                        .unwrap_or(&Value::Null),
                ));
                let text = if text.is_empty() {
                    clean(part.get("reasoning"))
                } else {
                    text
                };
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Vec::new();
                }
                vec![StreamEvent {
                    kind: "thinking",
                    summary: first_line(&text),
                    payload: json!({"output":cap(&text, TEXT_CAP)}),
                }]
            }
            "tool_use" => self.tool(part),
            "step_finish" => self.finish(part).into_iter().collect(),
            "error" => {
                let message = match event.get("error") {
                    Some(value) if value.is_object() => clean(value.get("message")),
                    _ => clean(event.get("message")),
                };
                self.error.push_str(&message);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, part: &Value) -> Vec<StreamEvent> {
        let name = {
            let name = clean(part.get("tool"));
            if name.is_empty() {
                "tool".to_owned()
            } else {
                name
            }
        };
        let call_id = clean(part.get("id"));
        let state = part
            .get("state")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let status = clean(state.get("status"));
        let input = state
            .get("input")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        if status == "pending" || status == "running" {
            let path = ["path", "filePath", "file_path"]
                .iter()
                .find_map(|key| non_empty_str(input.get(key)));
            let files = match path {
                Some(path) => vec![json!({"path":self.work_path(&path),"op":"read"})],
                None => Vec::new(),
            };
            let hint = [
                "command",
                "query",
                "pattern",
                "path",
                "filePath",
                "file_path",
            ]
            .iter()
            .find_map(|key| non_empty_str(input.get(key)))
            .unwrap_or_default();
            let summary = if hint.is_empty() {
                name.clone()
            } else {
                format!("{name} {}", first_chars(&first_line(&hint), 80))
            };
            return vec![StreamEvent {
                kind: "tool.call",
                summary,
                payload: json!({"tool":name,"callId":call_id,"input":cap(&input.to_string(), ARGS_CAP),"files":files}),
            }];
        }
        let output = cap(&clean(state.get("output")), RESULT_CAP);
        let failed = status == "error"
            || state
                .get("metadata")
                .and_then(|meta| meta.get("metadata"))
                .and_then(|meta| meta.get("exit"))
                .is_some_and(|exit| {
                    let exit = if exit.is_null() {
                        0.0
                    } else {
                        number(exit).unwrap_or(f64::NAN)
                    };
                    exit != 0.0
                });
        let mut payload = json!({"tool":name,"callId":call_id,"output":output});
        if failed {
            let explicit = clean(state.get("error"));
            let why = if explicit.is_empty() {
                output.clone()
            } else {
                explicit
            };
            let why = if why.is_empty() {
                "failed".to_owned()
            } else {
                why
            };
            payload["error"] = json!(cap(&why, 500));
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

    fn finish(&mut self, part: &Value) -> Option<StreamEvent> {
        let tokens = part
            .get("tokens")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let cache = tokens
            .get("cache")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        self.tokens.input += number(tokens.get("input").unwrap_or(&Value::Null)).unwrap_or(0.0);
        self.tokens.output += number(tokens.get("output").unwrap_or(&Value::Null)).unwrap_or(0.0);
        self.tokens.cache_read += number(cache.get("read").unwrap_or(&Value::Null)).unwrap_or(0.0);
        self.tokens.cache_write +=
            number(cache.get("write").unwrap_or(&Value::Null)).unwrap_or(0.0);
        let reason = clean(part.get("reason"));
        if reason != "stop" && reason != "error" {
            return None;
        }
        let failed = reason == "error" || !self.error.is_empty();
        let text = self.text.trim().to_owned();
        let reason = if failed {
            if self.error.is_empty() {
                "the run failed".to_owned()
            } else {
                cap(&self.error, 500)
            }
        } else {
            String::new()
        };
        let refused = is_refused(&self.error);
        let result = OpenCodeResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in: self.tokens.input.max(0.0) as u64,
            tokens_out: self.tokens.output.max(0.0) as u64,
            cache_tokens: (self.tokens.cache_read + self.tokens.cache_write).max(0.0) as u64,
            error: failed,
            reason: if reason.is_empty() {
                None
            } else {
                Some(reason.clone())
            },
            refused,
        };
        let mut payload = json!({
            "output": cap(&text, TEXT_CAP),
            "model": self.model,
            "tokensIn": result.tokens_in,
            "tokensOut": result.tokens_out,
            "cacheTokens": result.cache_tokens,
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
                    "OpenCode failed: {}",
                    if reason.is_empty() { "error" } else { &reason }
                )
            } else {
                "OpenCode answered".to_owned()
            },
            payload,
        };
        self.result = Some(result);
        Some(event)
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

/// `classifyOpenCodeFailure`: free-tier entitlement, CLI authentication, rate limit, safeguard
/// refusal, or the failure with OpenCode's own words. A free-tier/entitlement rejection maps to
/// `OPENCODE_FREE_LIMIT_MESSAGE` (even from the CLI); it is never attributed to an "OpenCode Go
/// limit", and authentication errors map to the CLI rejection text.
pub(crate) fn classify(text: &str) -> String {
    let lower = text.to_lowercase();
    if crate::chat::is_opencode_free_limit_body(text) {
        return crate::chat::OPENCODE_FREE_LIMIT_MESSAGE.into();
    }
    let auth = [
        "provider.auth",
        "unauthorized",
        "not logged in",
        "api key",
        "authentication",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "401" || word == "403");
    if auth {
        return crate::chat::OPENCODE_CLI_INVALID_MESSAGE.into();
    }
    let limited = rate_limited(&lower)
        || ["usage limit", "quota", "too many requests"]
            .iter()
            .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "429");
    if limited {
        let detail = if lower.contains("reset") {
            format!(" ({})", cap(text, 200))
        } else {
            String::new()
        };
        return format!("The OpenCode limit is reached{detail}.");
    }
    if is_refused(text) {
        return REFUSED.into();
    }
    format!(
        "OpenCode: {}",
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

/// `Number(v)` of the legacy: a finite number, the number a string names, or `NaN`.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite()),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        Value::Null => Some(0.0),
        _ => None,
    }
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

