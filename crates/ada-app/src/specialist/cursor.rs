//! Grok Build's `grok` CLI as a specialist runtime, with the legacy Cursor `cursor-agent`
//! (`agent`) flags and parser kept as a fallback. Ported from
//! `src/main/specialist/cursor.ts` (`CursorStreamReader`) and its argv in
//! `src/main/sandbox/docker.ts:463-488` (`cursorArgs`).
//!
//! For `grok` the argv is the documented print mode:
//! `-p <prompt> --output-format streaming-json --always-approve --no-auto-update --model <model>`;
//! a read step adds `--sandbox read-only`. The prompt is passed as the `-p` argument for `grok`
//! (print mode does not read stdin), unlike the legacy `cursor-agent` below.
//!
//! The legacy argv is kept, in the same order: `-p --trust --force --sandbox disabled
//! --approve-mcps --output-format stream-json --model <model> [--mode plan] --workspace <workdir>`.
//! Print mode reads the prompt from stdin, so the prompt is written and stdin is closed, as the
//! legacy session does (`cursor.ts:241`). A read step adds `--mode plan`, exactly as `cursorArgs`
//! does for `mode === "read"`.
//!
//! The legacy wraps the command in `env HOME=/home/agent` and copies the host's Cursor session into
//! the run directory (`writeCursorConfig`, cursor.ts:46-65), because it runs inside its container.
//! This port has no container: the CLI runs as the user and reads its own session files
//! (`~/.config/cursor/auth.json` legacy or `~/.grok/auth.json`), which are only tested for
//! existence here, never read or copied; `XAI_API_KEY` also counts as signed in. `writeCursorConfig`
//! and the container prefix are therefore the only legacy parts not reproduced.
//!
//! The stream-json the legacy reader maps is the one `cursor-agent --output-format stream-json`
//! prints (cursor.ts:80-205): a `system` init, `assistant` text, `thinking` deltas, `tool_call`
//! started/completed pairs and one `result` with usage. The tests replay the ones the legacy's
//! suite recorded (`tests/cursor.test.ts`, "as its CLI emits it"). For `grok --output-format
//! streaming-json` the reader is tolerant: it accepts `assistant`/`message`/`delta`/`result`
//! events carrying `text`/`content`/`message`/`result` and falls back to the legacy parser for
//! legacy-shaped lines.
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

/// Legacy `ARGS_CAP`, `RESULT_CAP`, `TEXT_CAP` (`cursor.ts:23-25`).
pub(crate) const ARGS_CAP: usize = 4 * 1024;
pub(crate) const RESULT_CAP: usize = 16 * 1024;
pub(crate) const TEXT_CAP: usize = 32 * 1024;
/// The stderr tail the legacy keeps for a failure (`cursor.ts:245`).
const STDERR_CAP: usize = 4_000;
/// What the user reads for a safeguard refusal (`executor.ts`, `REFUSED`).
pub(crate) const REFUSED: &str =
    "The specialist declined this step under its usage policy (a safeguard refusal).";
/// The legacy waits for the process to exit after its result; bounded here so a child that keeps a
/// pipe open cannot hang the turn.
const EXIT_GRACE: Duration = Duration::from_secs(30);

const COMMAND: &str = "grok";
const LEGACY_COMMAND: &str = "cursor-agent";
const CLI: &str = "Grok Build";

/// The runner flavor: `grok` (Grok Build) or the legacy `cursor-agent`/`agent` flags and parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    Grok,
    Legacy,
}

fn flavor_for(program: &Path) -> Flavor {
    if program.file_name().and_then(|name| name.to_str()) == Some(COMMAND) {
        Flavor::Grok
    } else {
        Flavor::Legacy
    }
}

/// The turn's mode: a read step plans, a modify step edits (legacy `cursorArgs`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Read,
    Modify,
}

/// One line of the CLI protocol as the harness records it: `specialist.<kind>`.
pub(crate) struct StreamEvent {
    pub kind: &'static str,
    pub summary: String,
    pub payload: Value,
}

/// The turn's outcome, as `StreamResult` in `stream.ts`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CursorResult {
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

/// Everything one `cursor-agent -p` turn needs. `program` is `cursor-agent` in production and the
/// fixture in tests; it is never looked up or rewritten by this module.
pub(crate) struct Run<'a> {
    pub program: &'a Path,
    pub workdir: &'a Path,
    pub model: &'a str,
    pub mode: Mode,
    pub prompt: &'a str,
    /// Inactivity window: every line resets it.
    pub timeout: Duration,
}

/// `grok -p` print mode: the prompt rides on `-p` (not stdin); `--output-format streaming-json`
/// is the documented streaming protocol, and a read step runs inside the read-only sandbox.
pub(crate) fn grok_args(model: &str, mode: Mode, prompt: &str) -> Vec<String> {
    let mut argv = vec![
        "-p".to_owned(),
        prompt.to_owned(),
        "--output-format".to_owned(),
        "streaming-json".to_owned(),
        "--always-approve".to_owned(),
        "--no-auto-update".to_owned(),
        "--model".to_owned(),
        model.to_owned(),
    ];
    if mode == Mode::Read {
        argv.push("--sandbox".to_owned());
        argv.push("read-only".to_owned());
    }
    argv
}

/// The legacy `cursorArgs` (`docker.ts:463-488`) without the container's `env` prefix, with the
/// project folder in place of the container's `/work`.
pub(crate) fn args(model: &str, mode: Mode, workdir: &Path) -> Vec<String> {
    let mut argv = [
        "-p",
        "--trust",
        "--force",
        "--sandbox",
        "disabled",
        "--approve-mcps",
        "--output-format",
        "stream-json",
        "--model",
        model,
    ]
    .map(str::to_owned)
    .to_vec();
    if mode == Mode::Read {
        argv.push("--mode".to_owned());
        argv.push("plan".to_owned());
    }
    argv.push("--workspace".to_owned());
    argv.push(workdir.display().to_string());
    argv
}

pub(crate) fn program() -> PathBuf {
    [COMMAND, LEGACY_COMMAND, "agent"]
        .into_iter()
        .find_map(super::cli_program_path)
        .unwrap_or_else(|| PathBuf::from(COMMAND))
}

/// Whether the CLI is installed: `grok`, falling back to the legacy `cursor-agent`/`agent`,
/// resolved through the portable PATH/PATHEXT lookup.
pub(crate) fn available() -> bool {
    [COMMAND, LEGACY_COMMAND, "agent"]
        .into_iter()
        .any(super::cli_available)
}

/// What a missing binary reads as. It names the CLI, so a specialist configured with a CLI this
/// machine does not have says which one is missing instead of leaving the turn waiting.
pub(crate) fn missing() -> String {
    format!(
        "{CLI} did not start: the `{COMMAND}` command was not found in PATH (legacy fallbacks: {LEGACY_COMMAND}, agent)"
    )
}

/// Whether the user's Grok Build session exists: `XAI_API_KEY` is enough for headless runs, and
/// the legacy Cursor session file (`writeCursorConfig`, cursor.ts:55) keeps working. The files are
/// only tested, as in the legacy, never read or copied.
pub(crate) fn signed_in() -> bool {
    let env_key = std::env::var_os("XAI_API_KEY");
    let home = super::user_home();
    signed_in_with(env_key.as_deref(), home.as_deref())
}

fn signed_in_with(env_key: Option<&std::ffi::OsStr>, home: Option<&Path>) -> bool {
    if env_key.is_some_and(|key| !key.to_string_lossy().trim().is_empty()) {
        return true;
    }
    home.is_some_and(|home| {
        home.join(".config/cursor/auth.json").is_file() || home.join(".grok/auth.json").is_file()
    })
}

pub(crate) fn sign_in_message() -> String {
    format!(
        "Grok Build is not signed in. Run grok login on this machine (or set XAI_API_KEY); checked configuration folder {}.",
        super::config_folder(&[".grok"])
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


/// Resolves a bare native program to `grok` first and the legacy fallbacks after it.
fn resolve_native(requested: &Path) -> Option<(PathBuf, Flavor)> {
    let name = requested.file_name()?.to_str()?;
    let mut candidates = Vec::new();
    if name == LEGACY_COMMAND || name == "agent" {
        candidates.push(name);
    }
    for candidate in [COMMAND, LEGACY_COMMAND, "agent"] {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
        .into_iter()
        .find_map(|candidate| {
            super::cli_program_path(candidate).map(|path| {
                (
                    if path.components().count() > 1 {
                        path
                    } else {
                        PathBuf::from(candidate)
                    },
                    if candidate == COMMAND {
                        Flavor::Grok
                    } else {
                        Flavor::Legacy
                    },
                )
            })
        })
}

pub(crate) fn run_with(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
) -> Result<CursorResult, String> {
    run_with_env(opts, cancel, on_event, workspace, &[])
}

pub(crate) fn run_with_env(
    opts: &Run<'_>,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(StreamEvent) -> Result<(), String>,
    workspace: Option<&crate::patch::WorkspaceCopy>,
    extra_env: &[(&str, &str)],
) -> Result<CursorResult, String> {
    if !opts.workdir.is_dir() {
        return Err("Project folder is unavailable".into());
    }
    let program = if native(opts.program) {
        if !available() {
            return Err(missing());
        }
        if !signed_in() {
            return Err(sign_in_message());
        }
        resolve_native(opts.program).ok_or_else(missing)?.0
    } else {
        opts.program.to_path_buf()
    };
    let flavor = flavor_for(&program);
    let argv = match flavor {
        Flavor::Grok => grok_args(opts.model, opts.mode, opts.prompt),
        Flavor::Legacy => args(
            opts.model,
            opts.mode,
            super::workdir(opts.workdir, workspace),
        ),
    };
    let (mut command, session) =
        super::command(super::Cli::Cursor, &program, opts.workdir, workspace, extra_env)?;
    command.new_process_group();
    let stdin_mode = match flavor {
        // `grok -p <prompt>` takes the prompt as an argument.
        Flavor::Grok => crate::platform::sandbox::SandboxStdio::Null,
        Flavor::Legacy => crate::platform::sandbox::SandboxStdio::Piped,
    };
    let mut child = command
        .args(&argv)
        .stdin(stdin_mode)
        .stdout(crate::platform::sandbox::SandboxStdio::Piped)
        .stderr(crate::platform::sandbox::SandboxStdio::Piped)
        .spawn()
        .map_err(|error| spawn_error(&program, &error))?;
    let pid = child.id();
    if flavor == Flavor::Legacy {
        // Print mode reads the turn from stdin until EOF (`cursor.ts:241`).
        let mut stdin = child.stdin.take().ok_or("Missing Grok Build stdin")?;
        let _ = stdin.write_all(opts.prompt.as_bytes());
        // A child that died before reading the turn is reported by its own exit, not here.
        drop(stdin);
    }
    let stdout = child.stdout.take().ok_or("Missing Grok Build stdout")?;
    let stderr = child.stderr.take().ok_or("Missing Grok Build stderr")?;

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

    let mut reader = Reader::with_flavor(
        opts.model,
        super::workdir(opts.workdir, workspace),
        flavor,
    );
    let mut deadline = Instant::now() + opts.timeout;
    let mut outcome: Option<CursorResult> = None;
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

/// Cursor's tool-call keys and the names the timeline uses (`cursor.ts:67-78`).
const KNOWN_TOOLS: [&str; 10] = [
    "shellToolCall",
    "readFileToolCall",
    "writeFileToolCall",
    "editFileToolCall",
    "deleteFileToolCall",
    "globToolCall",
    "grepToolCall",
    "listDirToolCall",
    "webSearchToolCall",
    "fetchToolCall",
];

fn tool_name(key: &str) -> String {
    match key {
        "shellToolCall" => "shell".to_owned(),
        "readFileToolCall" => "read".to_owned(),
        "writeFileToolCall" => "write".to_owned(),
        "editFileToolCall" => "edit".to_owned(),
        "deleteFileToolCall" => "delete".to_owned(),
        "globToolCall" => "glob".to_owned(),
        "grepToolCall" => "grep".to_owned(),
        "listDirToolCall" => "list".to_owned(),
        "webSearchToolCall" => "web_search".to_owned(),
        "fetchToolCall" => "fetch".to_owned(),
        other => {
            let stripped = other.strip_suffix("ToolCall").unwrap_or("");
            if stripped.is_empty() {
                "tool".to_owned()
            } else {
                stripped.to_owned()
            }
        }
    }
}

/// `CursorStreamReader` (`cursor.ts:80-200`): one stdout line, the events it brings.
pub(crate) struct Reader<'a> {
    model: String,
    root: &'a Path,
    flavor: Flavor,
    pub session: Option<String>,
    text: String,
    thinking: String,
    error: String,
    pub result: Option<CursorResult>,
}

impl<'a> Reader<'a> {

    pub fn with_flavor(model: &str, root: &'a Path, flavor: Flavor) -> Self {
        Self {
            model: model.to_owned(),
            root,
            flavor,
            session: None,
            text: String::new(),
            thinking: String::new(),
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
        for key in ["session_id", "sessionId", "session"] {
            if let Some(id) = event.get(key).and_then(Value::as_str) {
                if !id.is_empty() {
                    self.session = Some(id.to_owned());
                }
            }
        }
        if self.flavor == Flavor::Grok {
            let grok = self.grok_line(&event);
            if !grok.is_empty() {
                return grok;
            }
            // Fallback to the legacy cursor-agent parser for legacy-shaped lines.
        }
        let kind = clean(event.get("type"));
        match kind.as_str() {
            "system" => {
                let model = match event.get("model").and_then(Value::as_str) {
                    Some(model) if !model.is_empty() => model.to_owned(),
                    _ => self.model.clone(),
                };
                vec![StreamEvent {
                    kind: "init",
                    summary: format!("{CLI} {model}"),
                    payload: json!({"model":model,"session":self.session,"runtime":"cursor"}),
                }]
            }
            "assistant" => self.assistant(event.get("message").unwrap_or(&Value::Null)),
            "thinking" => self.thinking_event(&event),
            "tool_call" => self.tool_call(&event),
            "result" => vec![self.finish(&event)],
            _ => Vec::new(),
        }
    }

    /// Tolerant parser for `grok --output-format streaming-json`: extracts text from
    /// `assistant`/`message`/`delta` events and the final result from `result`/`done`/`error`.
    fn grok_line(&mut self, event: &Value) -> Vec<StreamEvent> {
        let kind = ["type", "event", "kind"]
            .iter()
            .find_map(|key| event.get(*key).and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let subtype = clean(event.get("subtype")).to_ascii_lowercase();
        match kind.as_str() {
            "system" | "init" | "session" | "session_start" | "thread.started" => {
                let model = event
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|model| !model.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.model.clone());
                vec![StreamEvent {
                    kind: "init",
                    summary: format!("{CLI} {model}"),
                    payload: json!({"model":model,"session":self.session,"runtime":"cursor"}),
                }]
            }
            "assistant" | "message" | "delta" | "text" | "content" | "content_block_delta"
            | "response" | "output" => {
                let chunk = grok_event_text(event);
                if chunk.trim().is_empty() {
                    return Vec::new();
                }
                self.text.push_str(&chunk);
                let shown = chunk.trim().to_owned();
                vec![StreamEvent {
                    kind: "text",
                    summary: first_line(&shown),
                    payload: json!({"output":cap(&shown, TEXT_CAP)}),
                }]
            }
            "thinking" | "reasoning" | "reasoning_delta" => {
                let chunk = grok_event_text(event);
                if chunk.trim().is_empty() {
                    return Vec::new();
                }
                self.thinking.push_str(&chunk);
                let shown = chunk.trim().to_owned();
                vec![StreamEvent {
                    kind: "thinking",
                    summary: first_line(&shown),
                    payload: json!({"output":cap(&shown, TEXT_CAP)}),
                }]
            }
            "error" => vec![self.grok_finish(event, &subtype, &kind)],
            "result" | "final" | "done" | "complete" | "completed" | "finish"
            | "turn.completed" => vec![self.grok_finish(event, &subtype, &kind)],
            _ => Vec::new(),
        }
    }

    fn grok_finish(&mut self, event: &Value, subtype: &str, kind: &str) -> StreamEvent {
        let explicit = ["result", "response", "content", "message", "output"]
            .iter()
            .find_map(|key| {
                event
                    .get(*key)
                    .and_then(value_text)
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
            })
            .unwrap_or_default();
        let failed = kind == "error"
            || event.get("is_error").and_then(Value::as_bool) == Some(true)
            || event
                .get("error")
                .is_some_and(|value| !value.is_null() && !clean(Some(value)).trim().is_empty())
            || subtype.contains("error")
            || subtype.contains("fail");
        let text = if explicit.is_empty() {
            self.text.trim().to_owned()
        } else {
            explicit
        };
        self.text = text.clone();
        let usage = event
            .get("usage")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let tokens_in = number(usage.get("inputTokens"))
            .or_else(|| number(usage.get("input_tokens")))
            .unwrap_or(0.0) as u64;
        let tokens_out = number(usage.get("outputTokens"))
            .or_else(|| number(usage.get("output_tokens")))
            .unwrap_or(0.0) as u64;
        let cache_tokens = (number(usage.get("cacheReadTokens")).unwrap_or(0.0)
            + number(usage.get("cacheWriteTokens")).unwrap_or(0.0))
            as u64
            + (number(usage.get("cache_read_input_tokens")).unwrap_or(0.0)
                + number(usage.get("cache_creation_input_tokens")).unwrap_or(0.0))
                as u64;
        let duration_ms = number(event.get("duration_ms"))
            .or_else(|| number(event.get("durationMs")))
            .unwrap_or(0.0) as u64;
        if failed {
            let value = event
                .get("error")
                .filter(|value| !value.is_null())
                .or_else(|| event.get("result").filter(|value| !value.is_null()))
                .or_else(|| event.get("message").filter(|value| !value.is_null()));
            self.error = match value {
                Some(value) => clean(Some(value)).trim().to_owned(),
                None => self.error.clone(),
            };
        } else {
            self.error.clear();
        }
        let reason = if self.error.is_empty() {
            "the run failed".to_owned()
        } else {
            cap(&self.error, 500)
        };
        let refused = is_refused(&self.error);
        let result = CursorResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in,
            tokens_out,
            cache_tokens,
            duration_ms,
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
                    "{CLI} failed: {}",
                    if reason.is_empty() { "error" } else { &reason }
                )
            } else {
                format!("{CLI} answered in {:.1} s", result.duration_ms as f64 / 1000.0)
            },
            payload,
        };
        self.result = Some(result);
        event
    }

    fn assistant(&mut self, value: &Value) -> Vec<StreamEvent> {
        let Some(blocks) = value.get("content").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for block in blocks {
            if !block.is_object() || clean(block.get("type")) != "text" {
                continue;
            }
            let Some(text) = block.get("text").and_then(Value::as_str) else {
                continue;
            };
            let text = clean_text(text);
            let text = text.trim().to_owned();
            if text.is_empty() {
                continue;
            }
            if self.text.is_empty() {
                self.text = text.clone();
            } else {
                self.text = format!("{}\n{text}", self.text);
            }
            events.push(StreamEvent {
                kind: "text",
                summary: first_line(&text),
                payload: json!({"output":cap(&text, TEXT_CAP)}),
            });
        }
        events
    }

    fn thinking_event(&mut self, event: &Value) -> Vec<StreamEvent> {
        if clean(event.get("subtype")) == "delta"
            && let Some(text) = event.get("text").and_then(Value::as_str)
        {
            self.thinking.push_str(&clean_text(text));
            return Vec::new();
        }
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

    fn tool_call(&mut self, event: &Value) -> Vec<StreamEvent> {
        let started = clean(event.get("subtype")) == "started";
        let call_id = clean(event.get("call_id"));
        let Some(call) = event.get("tool_call").filter(|value| value.is_object()) else {
            return Vec::new();
        };
        let key = call
            .as_object()
            .map(|object| {
                object
                    .keys()
                    .find(|key| KNOWN_TOOLS.contains(&key.as_str()))
                    .or_else(|| object.keys().next())
                    .cloned()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let name = tool_name(&key);
        let value = call
            .get(&key)
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let args = value
            .get("args")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        if started {
            let input = cap(&args.to_string(), ARGS_CAP);
            let path = ["path", "file_path", "targetPath"]
                .iter()
                .find_map(|key| non_empty_str(args.get(*key)));
            let files = match path {
                Some(path) => vec![json!({
                    "path": self.work_path(&path),
                    "op": if matches!(name.as_str(), "write" | "edit" | "delete") { "write" } else { "read" },
                })],
                None => Vec::new(),
            };
            let hint = ["command", "query", "pattern", "path", "file_path"]
                .iter()
                .find_map(|key| non_empty_str(args.get(*key)))
                .unwrap_or_default();
            let summary = if hint.is_empty() {
                name.clone()
            } else {
                format!("{name} {}", first_chars(&first_line(&hint), 80))
            };
            return vec![StreamEvent {
                kind: "tool.call",
                summary,
                payload: json!({"tool":name,"callId":call_id,"input":input,"files":files}),
            }];
        }
        let result = value
            .get("result")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let success = result.get("success").filter(|value| value.is_object());
        let output = match success {
            Some(success) => {
                let stdout = clean(success.get("stdout")).trim().to_owned();
                if stdout.is_empty() {
                    clean(success.get("stderr")).trim().to_owned()
                } else {
                    stdout
                }
            }
            None => match result.get("error") {
                Some(error) if !error.is_null() => clean(Some(error)).trim().to_owned(),
                _ => clean(result.get("message")).trim().to_owned(),
            },
        };
        let exit = match success {
            Some(success) => match success.get("exitCode") {
                Some(code) if !code.is_null() => number(Some(code)).unwrap_or(f64::NAN),
                _ => 0.0,
            },
            None => 1.0,
        };
        let failed = success.is_none() || exit != 0.0;
        let mut payload = json!({"tool":name,"callId":call_id,"output":cap(&output, RESULT_CAP)});
        if failed {
            payload["error"] = json!(cap(
                if output.is_empty() {
                    "failed"
                } else {
                    output.as_str()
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

    fn finish(&mut self, event: &Value) -> StreamEvent {
        let usage = event
            .get("usage")
            .filter(|value| value.is_object())
            .unwrap_or(&Value::Null);
        let subtype = event.get("subtype").and_then(Value::as_str);
        let failed = event.get("is_error").and_then(Value::as_bool) == Some(true)
            || subtype.is_some_and(|subtype| subtype != "success");
        let explicit = clean(event.get("result")).trim().to_owned();
        let text = if explicit.is_empty() {
            self.text.trim().to_owned()
        } else {
            explicit
        };
        self.error = if failed {
            let value = match event.get("result") {
                Some(value) if !value.is_null() => clean(Some(value)),
                _ => match event.get("error") {
                    Some(value) if !value.is_null() => clean(Some(value)),
                    _ => self.error.clone(),
                },
            };
            value.trim().to_owned()
        } else {
            String::new()
        };
        let reason = if self.error.is_empty() {
            "the run failed".to_owned()
        } else {
            cap(&self.error, 500)
        };
        let refused = is_refused(&self.error);
        let result = CursorResult {
            text: text.clone(),
            session: self.session.clone(),
            tokens_in: number(usage.get("inputTokens")).unwrap_or(0.0) as u64,
            tokens_out: number(usage.get("outputTokens")).unwrap_or(0.0) as u64,
            cache_tokens: (number(usage.get("cacheReadTokens")).unwrap_or(0.0)
                + number(usage.get("cacheWriteTokens")).unwrap_or(0.0))
                as u64,
            duration_ms: number(event.get("duration_ms")).unwrap_or(0.0) as u64,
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
                    "{CLI} failed: {}",
                    if reason.is_empty() { "error" } else { &reason }
                )
            } else {
                format!(
                    "{CLI} answered in {:.1} s",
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

/// `classifyCursorFailure` (`cursor.ts:32-39`): the subscription limit, a missing sign-in, a
/// safeguard refusal, or the failure in Grok Build's own words.
pub(crate) fn classify(text: &str) -> String {
    let lower = text.to_lowercase();
    let limited = [
        "not included in your weekly usage",
        "individual quota",
        "usage limit",
        "too many requests",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || rate_limited(&lower)
        || words(&lower).any(|word| word == "429");
    if limited {
        let detail = if lower.contains("reset") {
            format!(" ({})", cap(text, 200))
        } else {
            String::new()
        };
        return format!("{CLI} subscription limit is reached{detail}.");
    }
    let auth = [
        "not logged in",
        "sign in",
        "login",
        "auth",
        "token",
        "credential",
        "unauthorized",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || words(&lower).any(|word| word == "401");
    if auth {
        return sign_in_message();
    }
    if is_refused(text) {
        return REFUSED.into();
    }
    format!(
        "{CLI}: {}",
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

/// Text carried by a Grok streaming-json event: a plain string, content blocks or nested message.
fn grok_event_text(event: &Value) -> String {
    for key in ["delta", "text", "content", "message", "result", "response", "output"] {
        if let Some(text) = event.get(key).and_then(value_text) {
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    String::new()
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(clean_text(text)),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(value_text).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(""))
            }
        }
        Value::Object(map) => {
            for key in ["text", "delta", "result", "content", "message", "output"] {
                if let Some(found) = map.get(key).and_then(value_text) {
                    if !found.is_empty() {
                        return Some(found);
                    }
                }
            }
            None
        }
        _ => None,
    }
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
fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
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

