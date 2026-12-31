//! Oleada 4: the host commands of the engines/builder block, one dispatcher for the views.
//!
//! Every command is posted by the views, runs on a worker thread of its own (rule 45) and is
//! answered with one host event of the same name, correlated by the `requestId` the post carried.
//! The UI thread only parses the post, builds a [`Ctx`] and calls [`handle`].
//!
//! * `ada.local.*` -> [`crate::local`]
//! * `ada.specialist.auth`, `ada.runtime.health|refresh`, `ada.freechain.health|test`,
//!   `ada.provider.models`, `ada.usage.exportCsv` -> [`crate::health`]
//! * `plugins.trace.list` -> [`crate::plugins::trace`]
use std::{path::PathBuf, sync::Arc};

use ada_domain::Project;
use ada_store::{Keyring, KeyringError};
use serde_json::{json, Value};

/// Sends one host event to the views from any thread.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// What a command needs from the shell, read on the UI thread and moved to the worker.
pub struct Ctx {
    /// The effective settings (selected provider already folded in).
    pub settings: Value,
    pub keyring: Result<Arc<dyn Keyring>, KeyringError>,
    pub database: PathBuf,
    pub data_dir: PathBuf,
    pub projects: Vec<Project>,
    /// Runtime model catalog snapshot the shell holds (metadata only; ids/free flags from providers).
    pub model_catalog: crate::models::ModelCatalog,
    /// Shared credential facts for probe accepted/rejected recording and provider readiness.
    pub credential_store: crate::providers::CredentialStore,
}

/// Every post this dispatcher answers.
pub fn commands() -> Vec<&'static str> {
    let mut all = Vec::new();
    all.extend_from_slice(&crate::local::COMMANDS);
    all.extend_from_slice(&crate::health::COMMANDS);
    all.extend_from_slice(&crate::tooling::COMMANDS);
    all.extend_from_slice(&crate::plugins::trace::COMMANDS);
    all
}

/// The request id of a post, echoed in the answer when present.
pub fn request_id(data: &Value) -> Option<Value> {
    data.get("requestId").filter(|id| !id.is_null()).cloned()
}

/// Adds the post's `requestId` to `reply` (an object), when the post carried one.
pub fn with_request_id(data: &Value, mut reply: Value) -> Value {
    if let (Some(id), Some(object)) = (request_id(data), reply.as_object_mut()) {
        object.insert("requestId".into(), id);
    }
    reply
}

/// Runs `job` on its own named thread and emits its result under `event`; a thread that cannot
/// start or a job that panics still answers with an `error`.
pub fn spawn(event: &'static str, data: Value, emit: Emit, job: impl FnOnce() -> Value + Send + 'static) {
    let reply_data = data.clone();
    let answer = emit.clone();
    let spawned = std::thread::Builder::new().name(format!("w4-{event}")).spawn(move || {
        let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
            .unwrap_or_else(|_| json!({ "error": format!("{event} failed unexpectedly") }));
        answer(event, with_request_id(&reply_data, reply));
    });
    if let Err(error) = spawned {
        emit(event, with_request_id(&data, json!({ "error": format!("cannot start {event}: {error}") })));
    }
}

/// The shell's entry point; an action no area owns is ignored.
pub fn handle(action: &'static str, data: Value, ctx: Ctx, emit: Emit) {
    if crate::local::COMMANDS.contains(&action) {
        crate::local::handle(action, data, ctx, emit);
    } else if crate::health::COMMANDS.contains(&action) {
        crate::health::handle(action, data, ctx, emit);
    } else if crate::tooling::COMMANDS.contains(&action) {
        crate::tooling::handle(action, data, ctx, emit);
    } else if crate::plugins::trace::COMMANDS.contains(&action) {
        crate::plugins::trace::handle(action, data, ctx, emit);
    }
}

// ---------------------------------------------------------------------------------------------
// Shared worker helpers (blocking; call them from the thread `spawn` gives)
// ---------------------------------------------------------------------------------------------

use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// `message` cut to `max` characters.
pub fn cap(message: &str, max: usize) -> String {
    message.chars().take(max).collect()
}

/// One blocking HTTP exchange: the status and at most `limit` bytes of the body, as text. Status
/// codes are data (never an `Err`); `Err` is a transport failure.
pub fn http(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<&Value>,
    timeout: Duration,
    limit: u64,
) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let describe = |error: ureq::Error| match error {
        ureq::Error::Timeout(_) => format!("{url} did not answer within {} s", timeout.as_secs()),
        other => format!("cannot reach {url}: {other}"),
    };
    let response = if method == "POST" {
        let mut request = agent.post(url).header("Content-Type", "application/json");
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        request.send(body.map_or_else(|| "{}".to_owned(), Value::to_string)).map_err(describe)?
    } else {
        let mut request = agent.get(url).header("Accept", "application/json");
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        request.call().map_err(describe)?
    };
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{url} failed while reading: {error}"))?;
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

/// Resolves a bare program name with the portable lookup (`PATH` plus each OS's usual folders)
/// and leaves a path that already carries a separator as it is. A missing program is a clear
/// prerequisite error, never a bare `NotFound` from `Command::new`.
pub fn resolve_program(program: &str) -> Result<String, String> {
    if program.is_empty() {
        return Err("program is empty (prerequisite missing)".into());
    }
    let as_path = std::path::Path::new(program);
    if program.contains('/') || program.contains('\\') || as_path.is_absolute() {
        return Ok(program.to_owned());
    }
    crate::platform::which::which(program)
        .map(|path| path.display().to_string())
        .ok_or_else(|| format!("{program} not found (prerequisite missing)"))
}

/// Runs a program to the end or to `timeout` and returns whether it succeeded and what it said on
/// stdout and stderr (at most 256 KiB each). `Err` is a program that cannot start. The child gets
/// the portable search path (Homebrew and other usual folders included) and a bare name is
/// resolved before spawning.
pub fn run_capture(program: &str, args: &[&str], timeout: Duration) -> Result<(bool, String), String> {
    run_capture_status(program, args, timeout).map(|(_, ok, text)| (ok, text))
}

/// Like [`run_capture`], keeping the real process exit code when the OS reports one. This is what
/// Windows UAC elevation needs to tell `ERROR_CANCELLED` (1223) apart from a normal failure.
pub fn run_capture_status(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<(Option<i32>, bool, String), String> {
    let resolved = resolve_program(program)?;
    let mut command = Command::new(&resolved);
    crate::platform::process::set_new_process_group(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = crate::platform::which::search_path() {
        command.env("PATH", path);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot run {resolved}: {error}"))?;
    let pid = child.id();
    let drain = |stream: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(stream) = stream {
                let _ = stream.take(256 * 1024).read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                // Kill the whole process group first so descendants cannot keep the pipes open
                // and block the drain threads; then reap the direct child.
                crate::platform::process::kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                crate::platform::process::kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("cannot wait for {resolved}: {error}"));
            }
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    let text = format!("{stdout}{stderr}").trim().to_owned();
    match status {
        Some(status) => Ok((status.code(), status.success(), text)),
        None => Err(format!("{resolved} did not finish within {} s", timeout.as_secs())),
    }
}

/// The first non-empty line of `text`, trimmed.
pub fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").to_owned()
}

