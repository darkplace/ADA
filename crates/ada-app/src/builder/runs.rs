//! Builder runs: starting a detected CLI agent in `<project>/.ada/builder`, streaming its real
//! activity, cancelling it and keeping the record. The run and its call rows are stored in the
//! existing run tables (the historical `craft_*` SQL names are kept for compatibility; the
//! Builder domain owns them), so the history survives a restart.
//!
//! Commands, view to app (posts):
//!
//! * `builder.start` `{ projectId, request, mode?, target?, rounds?, buildWith?, generateAssets?,
//!   backend?, resume? }`. The backend is the explicit one, else `settings.builderDefaults.backend`,
//!   else the first detected usable CLI agent; with no agent the post is refused with an honest
//!   error and no process starts. `mode` is `deep` (default) or `clean-room`; `target` defaults to
//!   the project's target or `-`; `rounds` is clamped to 0-6 (extra refinement rounds after the
//!   first pass, default `settings.builderDefaults.rounds` or 2); `buildWith` and `backend` ignore
//!   blank/`auto`; `generateAssets` defaults to `false`; `request` may be blank only with
//!   `resume`, which also requires a previous workspace.
//!
//!   Each pass runs the agent with the Builder prompt (method, hard rules, stack recipe and
//!   delivery criteria), then runs deterministic workspace checks and writes one report under
//!   `<workspace>/.ada-runs/<run>/round-N.json` (`passed`, `claims`, `unknowns`, priorities,
//!   exact paths/values). A failed refinable check retries with structured feedback until the
//!   configured rounds are used; a pass stops honestly on success, exhausted rounds, a
//!   non-refinable failure, cancellation, timeout or `closing`.
//! * `builder.cancel` `{ projectId }` cancels the agent process and its tree.
//! * `builder.runs` `{ projectId, limit? }` lists the project's runs, newest first.
//!
//! Events, app to view:
//!
//! * `builder.run`: the state of one run, sent at every change (status, new agent activity).
//!   The same object per project rides every snapshot as `builder.run[projectId]`.
//!
//!   ```json
//!   { "projectId": "p1",
//!     "run": { "id", "projectId", "mode", "status": "running" | "done" | "failed" | "cancelled"
//!              | "interrupted", "startedAt": 1700000000000, "endedAt"?: 1700000009000,
//!              "error"?: "why",
//!              "rounds"?: [{ "round", "passed", "score", "threshold", "refinable",
//!                            "stopReason"?, "artifacts": [...],
//!                            "claims": [{ "id", "kind", "text", "passed", "expected"?,
//!                                         "actual"?, "artifact"? }],
//!                            "unknowns": [{ "id", "kind"?, "text", "value"? }],
//!                            "checks": [{ "id", "kind", "title", "required", "passed",
//!                                         "exitCode"?, "error"? }] }] },
//!     "messages": [{ "seq": 1, "at": 1700000001000, "kind": "message" | "progress",
//!                    "text": "what the agent said", "level"?: "info", "progress"?: 1,
//!                    "total"?: 3 }],
//!     "calls": [{ "id", "tool", "status": "running" | "done" | "failed" | "stopped",
//!                 "startedAt", "endedAt"?, "result"?: "text", "error"?: "why" }] }
//!   ```
//!
//!   `rounds` is omitted when the run has no recorded rounds (a historical run or one that never
//!   reached a check), so old runs keep their previous shape.
//!
//!   A command refused before any run (no such project, no detected agent, a build already
//!   running, nothing to cancel, no previous workspace to resume) answers
//!   `{ "projectId", "run": null, "error": { "code": "rejected", "message": "why" } }`.
//! * `builder.runs`: `{ "projectId", "runs": [<the run object above>...] }`. Sent when asked and
//!   whenever a run starts or ends. The snapshot carries the newest runs of every project as
//!   `builder.runs`, a flat list.
//!
//! Prompt rules, stack recipes and the bounded check/refinement model are adapted from Craft
//! Anything v0.6.1 (dual licensed MIT OR Apache-2.0). No code was copied.
//!
//! `messages` with kind `message` are only what the agent emitted through its specialist
//! runner, in the order it said it; `progress` entries report Builder round/check progress.
//! Nothing is made up to fill a quiet agent. They are not persisted (the last 200 are kept for
//! the live view); each round's call `result` and `error` are.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ada_domain::Project;
use ada_store::{BuilderCall, BuilderRun, CallStatus, Keyring, RunStatus, Store};
use serde_json::{Value, json};

use super::backend;
use crate::detection::agents::{AgentRow, detect};
use crate::pipeline::runtime_limits;

mod checks;
mod prompt;
mod recipe;
use recipe::Recipe;

pub const START: &str = "builder.start";
pub const CANCEL: &str = "builder.cancel";
pub const RUNS: &str = "builder.runs";
pub const COMMANDS: [&str; 3] = [START, CANCEL, RUNS];
pub const EVENT_RUN: &str = "builder.run";
pub const EVENT_RUNS: &str = "builder.runs";

/// Runs listed per project by default, and in the snapshot overall.
pub const RUNS_LIMIT: usize = 50;
/// Agent messages kept for the live view of one run.
const MAX_MESSAGES: usize = 200;
/// What a message, stored call result or error may hold.
const MESSAGE_CHARS: usize = 8_000;
const RESULT_CHARS: usize = 64 * 1024;
const ERROR_CHARS: usize = 4_000;

/// What a run left open when the app closed says about it.
pub const INTERRUPTED: &str = "the app closed while this build was running";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

pub(super) fn cap(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    CleanRoom,
    Deep,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CleanRoom => "clean-room",
            Self::Deep => "deep",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "clean-room" => Some(Self::CleanRoom),
            "deep" => Some(Self::Deep),
            _ => None,
        }
    }
}

/// One thing the agent emitted during the run.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Counts every message of the run from 1, so it keeps growing when old ones are dropped.
    pub seq: u64,
    pub at: i64,
    /// `progress` or `message`.
    pub kind: &'static str,
    pub text: String,
    pub level: Option<String>,
    pub progress: Option<f64>,
    pub total: Option<f64>,
}

impl Message {
    fn to_json(&self) -> Value {
        let mut out =
            json!({ "seq": self.seq, "at": self.at, "kind": self.kind, "text": self.text });
        if let Some(level) = &self.level {
            out["level"] = json!(level);
        }
        if let Some(progress) = self.progress {
            out["progress"] = json!(progress);
        }
        if let Some(total) = self.total {
            out["total"] = json!(total);
        }
        out
    }
}

/// A run with what is known while it is shown: its row, its call rows and the agent's messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    pub run: BuilderRun,
    pub messages: Vec<Message>,
    pub calls: Vec<BuilderCall>,
}

pub fn run_json(run: &BuilderRun) -> Value {
    let mut out = json!({
        "id": run.id,
        "projectId": run.project_id,
        "mode": run.mode,
        "status": run.status.as_str(),
        "startedAt": run.started_at,
    });
    if let Some(ended) = run.ended_at {
        out["endedAt"] = json!(ended);
    }
    if let Some(error) = &run.error {
        out["error"] = json!(error);
    }
    if !run.rounds.is_empty() {
        out["rounds"] = json!(run.rounds);
    }
    out
}

pub fn runs_json(runs: &[BuilderRun]) -> Value {
    runs.iter().map(run_json).collect()
}

fn call_json(call: &BuilderCall) -> Value {
    let mut out = json!({
        "id": call.id,
        "tool": call.tool,
        "status": call.status.as_str(),
        "startedAt": call.started_at,
    });
    if let Some(ended) = call.ended_at {
        out["endedAt"] = json!(ended);
    }
    if let Some(result) = &call.result {
        out["result"] = json!(result);
    }
    if let Some(error) = &call.error {
        out["error"] = json!(error);
    }
    out
}

impl Live {
    pub fn to_json(&self) -> Value {
        json!({
            "projectId": self.run.project_id,
            "run": run_json(&self.run),
            "messages": self.messages.iter().map(Message::to_json).collect::<Vec<_>>(),
            "calls": self.calls.iter().map(call_json).collect::<Vec<_>>(),
        })
    }
}

/// What a worker tells the shell.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Run(Live),
    /// A command that was refused; no run changed.
    Rejected {
        project_id: String,
        message: String,
    },
}

/// What a rejected post answers: `{ projectId, run: null, error: { code: "rejected", message } }`.
/// The same object is sent on `builder.run` and kept per project in `snapshot.builder.run`.
pub fn rejected_json(project_id: &str, message: &str) -> Value {
    json!({
        "projectId": project_id,
        "run": null,
        "error": { "code": "rejected", "message": message },
    })
}

impl Update {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Run(live) => live.to_json(),
            Self::Rejected {
                project_id,
                message,
            } => rejected_json(project_id, message),
        }
    }
}

/// Delivers an update to the shell. Called from worker threads and agent event callbacks: it
/// must not block.
pub type Deliver = Arc<dyn Fn(Update) + Send + Sync>;

/// Everything a command needs from the shell.
pub struct Env<'a> {
    /// The database file; each worker opens its own connection (the shell's stays on its thread).
    pub database: &'a Path,
    pub projects: &'a [Project],
    pub settings: &'a Value,
    pub deliver: Deliver,
    /// Provider keyring used by Jev decisions; absent when the keyring is unavailable.
    pub keyring: Option<Arc<dyn Keyring>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runner {
    Claude,
    Codex,
    OpenCode,
    CommandCode,
    Agy,
    Cursor,
}

impl Runner {
    fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "claude" => Self::Claude,
            "codex" => Self::Codex,
            "opencode" => Self::OpenCode,
            "commandcode" => Self::CommandCode,
            "agy" => Self::Agy,
            "cursor" => Self::Cursor,
            _ => return None,
        })
    }

    fn tool(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::CommandCode => "commandcode",
            Self::Agy => "agy",
            Self::Cursor => "cursor",
        }
    }

    fn program(self) -> PathBuf {
        match self {
            Self::Claude => crate::specialist::claude::program(),
            Self::Codex => crate::specialist::codex::program(),
            Self::OpenCode => crate::specialist::opencode::program(),
            Self::CommandCode => crate::specialist::commandcode::program(),
            Self::Agy => crate::specialist::agy::program(),
            Self::Cursor => crate::specialist::cursor::program(),
        }
    }
}

struct Active {
    run_id: String,
    project_id: String,
    mode: Mode,
    workspace: PathBuf,
    live: Mutex<Live>,
    call_id: Mutex<Option<String>>,
    cancel: Arc<AtomicBool>,
    cancelling: AtomicBool,
    next_seq: Mutex<u64>,
}

impl Active {
    fn snapshot(&self) -> Live {
        locked(&self.live).clone()
    }

    /// Re-reads the run and its calls from the database, which is the source of truth, and keeps
    /// the agent's messages.
    fn sync(&self, store: &Store) -> Live {
        let mut live = locked(&self.live);
        match store.builder_runs().run(&self.run_id) {
            Ok(Some(run)) => live.run = run,
            Ok(None) => {}
            Err(error) => eprintln!("ADA: cannot read run {}: {error}", self.run_id),
        }
        match store.builder_runs().calls_for_run(&self.run_id) {
            Ok(calls) => live.calls = calls,
            Err(error) => eprintln!("ADA: cannot read the calls of run {}: {error}", self.run_id),
        }
        live.clone()
    }

    fn push(&self, mut message: Message) -> Live {
        let mut seq = locked(&self.next_seq);
        *seq += 1;
        message.seq = *seq;
        let mut live = locked(&self.live);
        live.messages.push(message);
        if live.messages.len() > MAX_MESSAGES {
            let excess = live.messages.len() - MAX_MESSAGES;
            live.messages.drain(..excess);
        }
        live.clone()
    }
}

/// Counts the worker threads alive, so a test (or a shutdown) can wait for them.
struct Busy(Arc<AtomicUsize>);

impl Busy {
    fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The runs in flight, one per project. Cheap to clone.
#[derive(Clone, Default)]
pub struct Runs {
    active: Arc<Mutex<HashMap<String, Arc<Active>>>>,
    workers: Arc<AtomicUsize>,
    /// Set by [`Runs::close`]: the app is leaving, so a run cut short by that ends `interrupted`.
    closing: Arc<AtomicBool>,
}

/// What a `builder.start` post asks for, checked.
#[derive(Debug, Clone, PartialEq)]
struct StartInput {
    project_id: String,
    request: String,
    mode: Mode,
    target: Option<String>,
    rounds: Option<i64>,
    build_with: Option<String>,
    generate_assets: bool,
    backend: Option<String>,
    resume: bool,
}

fn project_id(data: &Value) -> Result<String, String> {
    data["projectId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "projectId is required".to_owned())
}

/// A string field that may be absent or null; `None` also for a blank one.
fn optional_text(data: &Value, key: &str) -> Result<Option<String>, String> {
    match data.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned()).filter(|t| !t.is_empty())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn optional_bool(data: &Value, key: &str) -> Result<Option<bool>, String> {
    match data.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

/// `auto` means "let the Builder choose", which is the absence of the argument.
fn unless_auto(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.eq_ignore_ascii_case("auto"))
}

fn parse_start(data: &Value) -> Result<StartInput, String> {
    let project_id = project_id(data)?;
    let resume = optional_bool(data, "resume")?.unwrap_or(false);
    let request = match data.get("request") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(_) => return Err("request must be a string".into()),
    };
    if request.is_empty() && !resume {
        return Err("write what the builder should make".into());
    }
    let mode = match data.get("mode") {
        None | Some(Value::Null) => Mode::Deep,
        Some(mode) => mode
            .as_str()
            .and_then(Mode::parse)
            .ok_or("mode must be clean-room or deep")?,
    };
    let rounds = match data.get("rounds") {
        None | Some(Value::Null) => None,
        Some(rounds) => Some(
            rounds
                .as_i64()
                .ok_or("rounds must be a whole number from 0 to 6")?
                .clamp(0, 6),
        ),
    };
    Ok(StartInput {
        project_id,
        request,
        mode,
        target: optional_text(data, "target")?,
        rounds,
        build_with: unless_auto(optional_text(data, "buildWith")?),
        generate_assets: optional_bool(data, "generateAssets")?.unwrap_or(false),
        backend: unless_auto(optional_text(data, "backend")?),
        resume,
    })
}

/// Creates or checks the project's Builder workspace and says whether it already has output.
fn prepare_workspace(folder: &Path, resume: bool) -> Result<(PathBuf, bool), String> {
    let path = super::workspace(folder);
    let existing = match std::fs::read_dir(&path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    if std::fs::metadata(&path).is_ok_and(|meta| !meta.is_dir()) {
        return Err(format!("{} exists and is not a folder", path.display()));
    }
    if resume && !existing {
        return Err(format!(
            "there is no previous build to resume in {}",
            path.display()
        ));
    }
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    Ok((path, existing))
}


/// `rounds` are extra refinement rounds after the first pass: 0 is one pass and no retry.
fn rounds_for(input: &StartInput, settings: &Value) -> u8 {
    let rounds = input
        .rounds
        .or_else(|| settings["builderDefaults"]["rounds"].as_i64())
        .unwrap_or(2);
    rounds.clamp(0, 6) as u8
}

struct Job {
    settings: Value,
    keyring: Option<Arc<dyn Keyring>>,
    runs: Runs,
    database: PathBuf,
    active: Arc<Active>,
    runner: Runner,
    program: PathBuf,
    model: String,
    effort: Option<String>,
    prompt: String,
    recipe: Recipe,
    rounds: u8,
    timeout: Duration,
    runtime_env: Arc<crate::runtime_env::RuntimeEnv>,
    deliver: Deliver,
    _busy: Busy,
}

fn timeout_for(settings: &Value) -> Duration {
    let minutes = settings["timeoutMinutes"]
        .as_u64()
        .unwrap_or(20)
        .clamp(1, 240);
    Duration::from_secs(minutes * 60)
}

impl Runs {
    pub fn new() -> Self {
        Self::default()
    }

    /// The app is closing: cancel the agents in flight so their runs end interrupted.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let active: Vec<Arc<Active>> = locked(&self.active).values().cloned().collect();
        for run in active {
            run.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// How many worker threads are alive (a build in flight).
    pub fn busy(&self) -> usize {
        self.workers.load(Ordering::SeqCst)
    }

    /// Whether a build is in flight for the project.
    pub fn is_running(&self, project_id: &str) -> bool {
        locked(&self.active).contains_key(project_id)
    }

    /// Drops the run in flight of a project if it is still `run_id`; true when it was.
    fn release(&self, project_id: &str, run_id: &str) -> bool {
        let mut active = locked(&self.active);
        if active.get(project_id).is_some_and(|a| a.run_id == run_id) {
            active.remove(project_id);
            true
        } else {
            false
        }
    }

    /// `builder.start` or `builder.cancel`. The `Err` is why the post was refused; nothing runs
    /// then. `builder.runs` is answered by [`runs_event`], not here.
    pub fn post(&self, env: &Env<'_>, action: &str, data: &Value) -> Result<(), String> {
        match action {
            START => self.start(env, data),
            CANCEL => self.cancel(data),
            other => Err(format!("unknown builder command {other}")),
        }
    }

    fn start(&self, env: &Env<'_>, data: &Value) -> Result<(), String> {
        let rows = detect();
        self.start_with(env, data, &rows)
    }

    /// [`Runs::start`] over an explicit detection list (tests inject fake agents).
    pub(crate) fn start_with(
        &self,
        env: &Env<'_>,
        data: &Value,
        rows: &[AgentRow],
    ) -> Result<(), String> {
        let input = parse_start(data)?;
        let project = env
            .projects
            .iter()
            .find(|p| p.id.as_str() == input.project_id)
            .ok_or("unknown project")?;
        let folder = project.folder.trim();
        if folder.is_empty() {
            return Err("this project has no folder recorded".into());
        }
        let folder = PathBuf::from(folder);
        let target = input
            .target
            .clone()
            .or_else(|| Some(project.target_path.trim().to_owned()).filter(|t| !t.is_empty()))
            .unwrap_or_else(|| "-".into());
        let token = input
            .backend
            .clone()
            .or_else(|| backend::configured_token(env.settings));
        let row = backend::choose_agent_with(
            rows,
            token.as_deref(),
            project,
            &input.request,
            input.mode.as_str(),
            &target,
            |state, question, options| {
                let keyring = env.keyring.as_deref()?;
                crate::jev::choice_ref(env.settings, keyring, state, question, options)
                    .map(|answer| answer.choice)
            },
        )?;
        let runner = Runner::parse(&row.id)
            .ok_or_else(|| format!("{} has no built-in Builder runner", row.name))?;
        let (workspace, existing) = prepare_workspace(&folder, input.resume)?;
        let (model, effort) = backend::selection_for(&row.id, Some(project), env.settings);
        let model = model.unwrap_or_default();
        if runner != Runner::Claude && model.trim().is_empty() {
            return Err(format!(
                "no model configured for {}: choose a specialist model in Settings",
                row.name
            ));
        }
        let program = row.path.clone().unwrap_or_else(|| runner.program());
        let recipe = Recipe::detect(
            project.kind,
            &target,
            input.build_with.as_deref(),
            &input.request,
        );
        let runtime_env = crate::runtime_env::current();
        let task_env = crate::prompt_env::PromptEnvironment::new(
            (*runtime_env).clone(),
            workspace.clone(),
        );
        let prompt = prompt::build_prompt(
            &input,
            &target,
            &workspace,
            existing,
            recipe,
            &task_env,
        );
        let rounds = rounds_for(&input, env.settings);
        let run_id = uuid::Uuid::new_v4().to_string();
        let mut running = locked(&self.active);
        if running.contains_key(&input.project_id) {
            return Err("a build is already running for this project".into());
        }
        let active = Arc::new(Active {
            run_id: run_id.clone(),
            project_id: input.project_id.clone(),
            mode: input.mode,
            workspace,
            live: Mutex::new(Live {
                run: BuilderRun {
                    id: run_id.clone(),
                    project_id: input.project_id.clone(),
                    mode: input.mode.as_str().to_owned(),
                    status: RunStatus::Running,
                    started_at: now_ms(),
                    ended_at: None,
                    error: None,
                    rounds: Vec::new(),
                },
                messages: Vec::new(),
                calls: Vec::new(),
            }),
            call_id: Mutex::new(None),
            cancel: Arc::new(AtomicBool::new(false)),
            cancelling: AtomicBool::new(false),
            next_seq: Mutex::new(0),
        });
        running.insert(input.project_id.clone(), active.clone());
        drop(running);
        let job = Job {
            runs: self.clone(),
            database: env.database.to_path_buf(),
            settings: env.settings.clone(),
            keyring: env.keyring.clone(),
            active,
            runner,
            program,
            model,
            effort,
            prompt,
            recipe,
            rounds,
            timeout: timeout_for(env.settings),
            runtime_env,
            deliver: env.deliver.clone(),
            _busy: Busy::new(&self.workers),
        };
        let project_id = job.active.project_id.clone();
        std::thread::Builder::new()
            .name("builder-run".into())
            .spawn(move || execute(job))
            .map(|_| ())
            .map_err(|error| {
                self.release(&project_id, &run_id);
                format!("cannot start the build thread: {error}")
            })
    }

    fn cancel(&self, data: &Value) -> Result<(), String> {
        let project_id = project_id(data)?;
        let active = locked(&self.active)
            .get(&project_id)
            .cloned()
            .ok_or("there is no build running for this project")?;
        if active.cancelling.swap(true, Ordering::SeqCst) {
            return Err("a cancel is already in progress for this project".into());
        }
        // The specialist runner checks this flag every few milliseconds, stops reading and kills
        // its whole process group (`platform::process::kill_process_group`, same helper the
        // terminal uses for its sessions).
        active.cancel.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// The answer to `builder.runs`: the project's runs from the database, newest first.
pub fn runs_event(store: &Store, data: &Value) -> Result<Value, String> {
    let project_id = project_id(data)?;
    let limit = data["limit"]
        .as_u64()
        .and_then(|n| usize::try_from(n.clamp(1, 500)).ok())
        .unwrap_or(RUNS_LIMIT);
    let runs = store
        .builder_runs()
        .runs_for_project(&project_id, limit)
        .map_err(|error| format!("cannot read the runs: {error}"))?;
    Ok(json!({ "projectId": project_id, "runs": runs_json(&runs) }))
}

fn emit_event(
    active: &Active,
    deliver: &Deliver,
    kind: &'static str,
    summary: String,
) -> Result<(), String> {
    let text = summary.trim();
    if text.is_empty() {
        return Ok(());
    }
    let live = active.push(Message {
        seq: 0,
        at: now_ms(),
        kind: "message",
        text: cap(text, MESSAGE_CHARS),
        level: Some(format!("agent.{kind}")),
        progress: None,
        total: None,
    });
    deliver(Update::Run(live));
    Ok(())
}

fn push_progress(active: &Active, deliver: &Deliver, text: String, round: u8, total: u8) {
    let text = cap(text.trim(), MESSAGE_CHARS);
    if text.is_empty() {
        return;
    }
    let live = active.push(Message {
        seq: 0,
        at: now_ms(),
        kind: "progress",
        text,
        level: Some("builder.round".into()),
        progress: Some(f64::from(round) + 1.0),
        total: Some(f64::from(total)),
    });
    deliver(Update::Run(live));
}

fn stop_state(job: &Job) -> (RunStatus, Option<String>) {
    if job.runs.closing.load(Ordering::SeqCst) {
        (RunStatus::Interrupted, Some(INTERRUPTED.to_owned()))
    } else {
        (RunStatus::Cancelled, None)
    }
}

/// Bounded wait on the Builder worker thread that still observes cancellation and `closing`.
fn wait_or_cancel(job: &Job, wait: Duration) -> bool {
    let active = &job.active;
    let deadline = Instant::now() + wait;
    loop {
        if active.cancel.load(Ordering::SeqCst) || job.runs.closing.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
}

fn failure_message(kind: runtime_limits::FailureKind, refinable: bool, reason: &str, detail: &str) -> String {
    if matches!(
        kind,
        runtime_limits::FailureKind::Config | runtime_limits::FailureKind::Auth
    ) {
        format!("{} failure: {detail}", kind.as_str())
    } else if !refinable && !matches!(kind, runtime_limits::FailureKind::Other) {
        format!("{} failure ({reason}): {detail}", kind.as_str())
    } else {
        detail.to_owned()
    }
}

fn run_agent(job: &Job, prompt: &str) -> Result<String, String> {
    let active = &job.active;
    let deliver = &job.deliver;
    let workdir = active.workspace.as_path();
    let timeout = job.timeout;
    match job.runner {
        Runner::Claude => {
            let run = crate::specialist::claude::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                effort: job.effort.as_deref(),
                session: None,
                prompt,
                timeout,
            };
            crate::specialist::claude::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
        Runner::Codex => {
            let run = crate::specialist::codex::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                effort: job.effort.as_deref(),
                prompt,
                timeout,
            };
            crate::specialist::codex::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
        Runner::OpenCode => {
            let run = crate::specialist::opencode::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                effort: job.effort.as_deref(),
                session: None,
                prompt,
                timeout,
            };
            crate::specialist::opencode::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
        Runner::CommandCode => {
            let credential = crate::providers::resolve_credential(
                &job.settings,
                job.keyring.as_deref(),
                "commandcode",
                &crate::providers::KeySources::live(),
            )
            .map(|credential| credential.value);
            let run = crate::specialist::commandcode::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                effort: job.effort.as_deref(),
                session: None,
                prompt,
                timeout,
                credential: credential.as_deref(),
            };
            crate::specialist::commandcode::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
        Runner::Agy => {
            let run = crate::specialist::agy::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                prompt,
                timeout,
            };
            crate::specialist::agy::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
        Runner::Cursor => {
            let run = crate::specialist::cursor::Run {
                program: job.program.as_path(),
                workdir,
                model: &job.model,
                mode: crate::specialist::cursor::Mode::Modify,
                prompt,
                timeout,
            };
            crate::specialist::cursor::run_with(
                &run,
                &active.cancel,
                &mut |event| emit_event(active, deliver, event.kind, event.summary),
                None,
            )
            .map(|result| result.text)
        }
    }
}

fn finish_run(
    job: &Job,
    store: &Store,
    status: RunStatus,
    error: Option<String>,
) {
    let active = &job.active;
    let (status, error) =
        if status == RunStatus::Failed && job.runs.closing.load(Ordering::SeqCst) {
            (RunStatus::Interrupted, Some(INTERRUPTED.to_owned()))
        } else {
            (status, error)
        };
    match store.builder_runs().end_run(&active.run_id, status, now_ms(), error.as_deref()) {
        Ok(true) => (job.deliver)(Update::Run(active.sync(store))),
        Ok(false) => {}
        Err(error) => eprintln!("ADA: cannot end run {}: {error}", active.run_id),
    }
}

fn end_call(
    store: &Store,
    call_id: &str,
    status: CallStatus,
    result: Option<&str>,
    error: Option<&str>,
) {
    if let Err(error) = store
        .builder_runs()
        .end_call(call_id, status, now_ms(), result, error)
    {
        eprintln!("ADA: cannot end call {call_id}: {error}");
    }
}

fn execute(job: Job) {
    let active = job.active.clone();
    let reject = |message: String| {
        (job.deliver)(Update::Rejected {
            project_id: active.project_id.clone(),
            message,
        });
    };
    let store = match Store::open(&job.database) {
        Ok(store) => store,
        Err(error) => {
            job.runs.release(&active.project_id, &active.run_id);
            return reject(format!("cannot open the database: {error}"));
        }
    };
    let started = active.snapshot().run.started_at;
    if let Err(error) = store.builder_runs().start_run(
        &active.run_id,
        &active.project_id,
        active.mode.as_str(),
        started,
    ) {
        job.runs.release(&active.project_id, &active.run_id);
        return reject(format!("cannot record the run: {error}"));
    }
    let total_attempts = job.rounds.saturating_add(1).clamp(1, 7);
    let base_prompt = job.prompt.clone();
    let mut round_prompt = base_prompt.clone();
    let mut outcome: Option<(RunStatus, Option<String>)> = None;
    let mut limits = runtime_limits::RuntimeLimits::new();

    'rounds: for round in 0..total_attempts {
        if active.cancel.load(Ordering::SeqCst) {
            outcome = Some(stop_state(&job));
            break;
        }
        push_progress(
            &active,
            &job.deliver,
            format!(
                "Round {} of {}: running {}.",
                round + 1,
                total_attempts,
                job.runner.tool()
            ),
            round,
            total_attempts,
        );

        let _text = loop {
            if active.cancel.load(Ordering::SeqCst) {
                outcome = Some(stop_state(&job));
                break 'rounds;
            }
            let call_id = uuid::Uuid::new_v4().to_string();
            let args = json!({
                "backend": job.runner.tool(),
                "model": job.model,
                "mode": active.mode.as_str(),
                "round": round + 1,
                "rounds": total_attempts,
            });
            if let Err(error) = store.builder_runs().start_call(
                &call_id,
                &active.run_id,
                job.runner.tool(),
                &cap(&args.to_string(), RESULT_CHARS),
                now_ms(),
            ) {
                outcome = Some((
                    RunStatus::Failed,
                    Some(format!("cannot record the call: {error}")),
                ));
                break 'rounds;
            }
            *locked(&active.call_id) = Some(call_id.clone());
            (job.deliver)(Update::Run(active.sync(&store)));

            if active.cancel.load(Ordering::SeqCst) {
                end_call(&store, &call_id, CallStatus::Stopped, None, None);
                outcome = Some(stop_state(&job));
                break 'rounds;
            }

            let result = run_agent(&job, &round_prompt);
            let closing = job.runs.closing.load(Ordering::SeqCst);
            let cancelled = active.cancelling.load(Ordering::SeqCst)
                || (active.cancel.load(Ordering::SeqCst) && !closing);
            match result {
                Ok(_) if cancelled => {
                    end_call(&store, &call_id, CallStatus::Stopped, None, None);
                    outcome = Some(stop_state(&job));
                    break 'rounds;
                }
                Ok(text) if text.trim().is_empty() => {
                    let capped = cap(&text, RESULT_CHARS);
                    end_call(&store, &call_id, CallStatus::Done, Some(&capped), None);
                    match limits.on_failure(runtime_limits::FailureKind::EmptyTurn) {
                        runtime_limits::FailureAction::Retry { attempt, .. } => {
                            push_progress(
                                &active,
                                &job.deliver,
                                format!(
                                    "Round {} of {}: empty turn; retrying once (attempt {}).",
                                    round + 1,
                                    total_attempts,
                                    attempt
                                ),
                                round,
                                total_attempts,
                            );
                            continue;
                        }
                        runtime_limits::FailureAction::Fail {
                            kind,
                            refinable,
                            reason,
                        } => {
                            let message = failure_message(kind, refinable, &reason, &reason);
                            outcome = Some((
                                RunStatus::Failed,
                                Some(cap(&message, ERROR_CHARS)),
                            ));
                            break 'rounds;
                        }
                    }
                }
                Ok(text) => {
                    let capped = cap(&text, RESULT_CHARS);
                    end_call(&store, &call_id, CallStatus::Done, Some(&capped), None);
                    break text;
                }
                Err(message) if cancelled || message == "Cancelled." => {
                    end_call(&store, &call_id, CallStatus::Stopped, None, None);
                    outcome = Some(stop_state(&job));
                    break 'rounds;
                }
                Err(message) => {
                    let detail = cap(&message, ERROR_CHARS);
                    end_call(&store, &call_id, CallStatus::Failed, None, Some(&detail));
                    let kind = runtime_limits::classify_failure(&message);
                    match limits.on_failure(kind) {
                        runtime_limits::FailureAction::Retry {
                            kind,
                            attempt,
                            wait,
                        } => {
                            push_progress(
                                &active,
                                &job.deliver,
                                format!(
                                    "Round {} of {}: {} failure; retry {} after {} ms.",
                                    round + 1,
                                    total_attempts,
                                    kind.as_str(),
                                    attempt,
                                    wait.as_millis()
                                ),
                                round,
                                total_attempts,
                            );
                            if !wait_or_cancel(&job, wait) {
                                outcome = Some(stop_state(&job));
                                break 'rounds;
                            }
                            continue;
                        }
                        runtime_limits::FailureAction::Fail {
                            kind,
                            refinable,
                            reason,
                        } => {
                            let message = failure_message(kind, refinable, &reason, &detail);
                            outcome = Some((
                                RunStatus::Failed,
                                Some(cap(&message, ERROR_CHARS)),
                            ));
                            break 'rounds;
                        }
                    }
                }
            }
        };

        if active.cancel.load(Ordering::SeqCst) {
            outcome = Some(stop_state(&job));
            break;
        }

        let report = loop {
            match checks::evaluate(
                &active.workspace,
                job.recipe,
                &active.run_id,
                round,
                total_attempts,
                job.timeout,
                &active.cancel,
            ) {
                Ok(checks::RoundOutcome::Report(report)) => break report,
                Ok(checks::RoundOutcome::Cancelled) => {
                    outcome = Some(stop_state(&job));
                    break 'rounds;
                }
                Err(error) => {
                    let detail = cap(&error, ERROR_CHARS);
                    let kind = runtime_limits::classify_check_error(&error);
                    match limits.on_failure(kind) {
                        runtime_limits::FailureAction::Retry {
                            kind,
                            attempt,
                            wait,
                        } => {
                            push_progress(
                                &active,
                                &job.deliver,
                                format!(
                                    "Round {} of {}: {} check failure; retrying (attempt {}).",
                                    round + 1,
                                    total_attempts,
                                    kind.as_str(),
                                    attempt
                                ),
                                round,
                                total_attempts,
                            );
                            if !wait_or_cancel(&job, wait) {
                                outcome = Some(stop_state(&job));
                                break 'rounds;
                            }
                        }
                        runtime_limits::FailureAction::Fail {
                            kind,
                            refinable,
                            reason,
                        } => {
                            let message = failure_message(kind, refinable, &reason, &detail);
                            outcome = Some((
                                RunStatus::Failed,
                                Some(cap(&message, ERROR_CHARS)),
                            ));
                            break 'rounds;
                        }
                    }
                }
            }
        };
        if let Err(error) = store.builder_runs().record_round(
            &active.run_id,
            round,
            &checks::round_summary(&report),
        ) {
            eprintln!(
                "ADA: could not record the Builder round summary for {}: {error}",
                active.run_id
            );
        }
        if let Err(error) = crate::quality::record_acceptance_report(
            &store,
            crate::quality::QualitySource::Builder,
            Some(&active.project_id),
            None,
            &report,
            now_ms(),
        ) {
            eprintln!(
                "ADA: could not record Builder quality metric for {}: {error}",
                active.run_id
            );
        }
        let _ = active.sync(&store);
        let summary = report.failure_summary();
        push_progress(
            &active,
            &job.deliver,
            format!("Round {} of {}: {}", round + 1, total_attempts, summary),
            round,
            total_attempts,
        );
        if active.cancel.load(Ordering::SeqCst) {
            outcome = Some(stop_state(&job));
            break;
        }
        if report.passed {
            outcome = Some((RunStatus::Done, None));
            break;
        }
        if !report.refinable {
            outcome = Some((RunStatus::Failed, Some(cap(&summary, ERROR_CHARS))));
            break;
        }
        if round + 1 >= total_attempts {
            outcome = Some((RunStatus::Failed, Some(cap(&summary, ERROR_CHARS))));
            break;
        }
        let fingerprint = runtime_limits::workspace_fingerprint(&active.workspace);
        if let Err(stop) = limits.record_check(false, Some(fingerprint)) {
            outcome = Some((RunStatus::Failed, Some(cap(&stop.message, ERROR_CHARS))));
            break;
        }
        let feedback_env = crate::prompt_env::PromptEnvironment::new(
            (*job.runtime_env).clone(),
            active.workspace.clone(),
        );
        let feedback = checks::feedback(&report, &active.workspace, &feedback_env);
        round_prompt = format!(
            "{base_prompt}\n\n--- Refinement feedback for round {} ---\n{feedback}",
            round + 2
        );
    }

    let (status, error) = outcome.unwrap_or_else(|| {
        (
            RunStatus::Failed,
            Some("the Builder loop ended without an outcome".into()),
        )
    });
    finish_run(&job, &store, status, error);
    job.runs.release(&active.project_id, &active.run_id);
}

