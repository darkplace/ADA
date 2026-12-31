//! Which detected CLI coding agent drives the Builder. Everything is derived from
//! [`crate::detection::agents`]: no external binary, no fixed platform list and no key is ever
//! read, asked for or stored.
//!
//! Commands, view to app (posts). Each runs on its own thread, one at a time:
//!
//! * `builder.backend.status` (no data) checks the installed agents.
//! * `builder.backend.configure` `{ platform }`: `auto` or a detected agent (matched by id, name
//!   or known alias, ignoring case and punctuation). The choice is stored as the stable agent id
//!   in `settings.builderDefaults.backend` (`auto` clears the explicit choice).
//!
//! Event, app to view: `builder.backend`, one [`Status`] object, sent when either command ends.
//! The same object rides every snapshot as `builder.backend` (`null` until the first check ends).
//!
//! ```json
//! { "state": "ready" | "missing" | "failed",
//!   "name": "Codex", "model": string | null,
//!   "configured": true,
//!   "detected": [{ "name", "kind", "model": string | null, "needsKey": false, "reason": "..." }],
//!   "error": { "code": "missing" | "configure-failed", "message": "..." } }
//! ```
//!
//! `ready` means at least one detected agent has a Builder runner (Claude Code, Codex, OpenCode,
//! Command Code, Antigravity or Grok Build); `name` and `model` describe the chosen one.
//! `missing` means none is usable; `configured` is false and `error` says why. `failed` means a
//! configure did not take. `detected` always lists the usable detected agents, never invented.
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ada_domain::Project;
use serde_json::{Value, json};

use super::{Code, Failure, State};
use crate::detection::agents::AgentRow;

pub const STATUS: &str = "builder.backend.status";
pub const CONFIGURE: &str = "builder.backend.configure";
pub const COMMANDS: [&str; 2] = [STATUS, CONFIGURE];
pub const EVENT: &str = "builder.backend";

/// The stable ids of the agents that have a specialist runner.
pub const RUNNABLE: [&str; 6] = ["claude", "codex", "opencode", "commandcode", "agy", "cursor"];

pub fn is_runnable(id: &str) -> bool {
    RUNNABLE.contains(&id)
}

/// One detected, usable agent as the status carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub model: Option<String>,
    pub needs_key: bool,
    pub reason: String,
}

impl Detected {
    fn from_row(row: &AgentRow) -> Self {
        Self {
            id: row.id.clone(),
            name: row.name.clone(),
            kind: row.kind.clone(),
            model: None,
            needs_key: row.needs_key,
            reason: row.reason.clone(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "kind": self.kind,
            "model": self.model,
            "needsKey": self.needs_key,
            "reason": self.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub name: Option<String>,
    pub model: Option<String>,
    pub configured: bool,
    pub detected: Vec<Detected>,
    pub error: Option<Failure>,
    /// The stable id of the selected agent, when ready (not serialized).
    pub id: Option<String>,
    /// Whether a configure saved the choice (not serialized).
    pub saved: bool,
}

impl Status {
    fn broken(state: State, failure: Failure, detected: Vec<Detected>) -> Self {
        Self {
            state,
            name: None,
            model: None,
            configured: false,
            detected,
            error: Some(failure),
            id: None,
            saved: false,
        }
    }

    /// This status, but with a configure that did not take.
    fn configure_failed(mut self, message: impl Into<String>) -> Self {
        self.state = State::Failed;
        self.error = Some(Failure::new(Code::ConfigureFailed, message));
        self
    }

    /// Why a build must not start, or `None` when it may.
    pub fn refusal(&self) -> Option<String> {
        if self.state == State::Ready {
            return None;
        }
        let why = self
            .error
            .as_ref()
            .map_or("the Builder backend is not ready", |e| e.message.as_str());
        Some(format!("no Builder backend is available: {why}"))
    }

    /// The object the views read (see the module docs).
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("state".into(), json!(self.state.as_str()));
        map.insert("configured".into(), json!(self.configured));
        map.insert(
            "detected".into(),
            Value::Array(self.detected.iter().map(Detected::to_json).collect()),
        );
        if let Some(name) = &self.name {
            map.insert("name".into(), json!(name));
        }
        if let Some(model) = &self.model {
            map.insert("model".into(), json!(model));
        }
        if let Some(error) = &self.error {
            map.insert(
                "error".into(),
                json!({ "code": error.code.as_str(), "message": error.message }),
            );
        }
        Value::Object(map)
    }
}

/// Lowercase letters and digits only: `Claude Code` and `claude-code` are the same token.
fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Whether `token` names this detected agent (id, display name or a known alias).
pub fn matches_agent(row: &AgentRow, token: &str) -> bool {
    let wanted = normalize(token);
    if wanted.is_empty() {
        return false;
    }
    if normalize(&row.id) == wanted || normalize(&row.name) == wanted {
        return true;
    }
    match wanted.as_str() {
        "claudecode" => row.id == "claude",
        "commandcode" | "cmd" => row.id == "commandcode",
        "antigravity" | "agy" => row.id == "agy",
        "cursoragent" => row.id == "cursor",
        "opencode" | "opencodecli" => row.id == "opencode",
        "codexcli" => row.id == "codex",
        _ => false,
    }
}

/// The detected agents with a Builder runner, in detection order.
pub(super) fn usable(rows: &[AgentRow]) -> Vec<&AgentRow> {
    rows.iter()
        .filter(|row| row.detected && is_runnable(&row.id))
        .collect()
}

fn detected_list(rows: &[AgentRow]) -> Vec<Detected> {
    usable(rows).into_iter().map(Detected::from_row).collect()
}

/// The explicitly configured backend, or `None` for `auto` / blank.
pub fn configured_token(settings: &Value) -> Option<String> {
    settings["builderDefaults"]["backend"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
        .map(str::to_owned)
}

fn nonempty(value: &str) -> Option<String> {
    let text = value.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn effort_text(value: &str) -> Option<String> {
    let text = value.trim();
    (!text.is_empty() && !text.eq_ignore_ascii_case("default")).then(|| text.to_owned())
}

fn setting_chain_choice(settings: &Value, runtime: &str) -> Option<(Option<String>, Option<String>)> {
    let chain = settings["specialistChain"].as_array()?;
    for entry in chain {
        let names_runtime = entry["runtime"].as_str().map(str::trim) == Some(runtime)
            || entry["provider"].as_str().map(str::trim) == Some(runtime);
        if names_runtime {
            let model = entry["model"].as_str().and_then(nonempty);
            let effort = entry["effort"].as_str().and_then(effort_text);
            if model.is_some() {
                return Some((model, effort));
            }
        }
    }
    None
}

/// The provider id that backs a CLI runtime, when the project's own target can supply its model.
fn provider_for_runtime(runtime: &str) -> Option<&str> {
    match runtime {
        "commandcode" => Some("commandcode"),
        "opencode" => Some("opencode"),
        _ => None,
    }
}

/// The model and effort to run `runtime` with, in order:
/// 1. the project's Specialist chain and flat Specialist selection (`runtime` or its provider);
/// 2. Settings' Specialist chain;
/// 3. the project's effective target when its provider backs this runtime (Command Code,
///    OpenCode) — so Specialist=Default still uses the project's Command Code model;
/// 4. Settings' Specialist selection and `builderDefaults.model`.
/// Nothing is invented when none of them names one (`None`).
pub fn selection_for(
    runtime: &str,
    project: Option<&Project>,
    settings: &Value,
) -> (Option<String>, Option<String>) {
    if let Some(project) = project {
        for choice in &project.specialist_chain {
            let names_runtime = choice.runtime.as_str() == runtime
                || choice
                    .provider
                    .as_ref()
                    .is_some_and(|provider| provider.as_str() == runtime);
            if names_runtime {
                let model = nonempty(&choice.model);
                let effort = choice
                    .effort
                    .map(|effort| effort.as_str())
                    .and_then(effort_text);
                if model.is_some() {
                    return (model, effort);
                }
            }
        }
        if project.specialist_runtime.as_str() == runtime
            && let Some(model) = nonempty(&project.specialist_model)
        {
            return (
                Some(model),
                effort_text(project.specialist_effort.as_str()),
            );
        }
    }
    if let Some((model, effort)) = setting_chain_choice(settings, runtime) {
        return (model, effort);
    }
    if let Some(project) = project
        && let Some(provider) = provider_for_runtime(runtime)
    {
        let empty = crate::models::ModelCatalog::default();
        let pair = crate::pair::effective_project_pair(
            project.provider.as_str(),
            &project.model,
            &empty,
        );
        if pair.provider.as_str() == provider && !pair.model.is_empty() {
            return (Some(pair.model), None);
        }
        if let Some(primary) = project.orchestrator_chain.first() {
            let pair = crate::pair::effective_project_pair(
                primary.provider.as_str(),
                &primary.model,
                &empty,
            );
            if pair.provider.as_str() == provider && !pair.model.is_empty() {
                let effort = primary
                    .effort
                    .map(|effort| effort.as_str())
                    .and_then(effort_text);
                return (Some(pair.model), effort);
            }
        }
    }
    if settings["specialistRuntime"].as_str().map(str::trim) == Some(runtime)
        && let Some(model) = settings["specialistModel"].as_str().and_then(nonempty)
    {
        return (
            Some(model),
            settings["specialistEffort"].as_str().and_then(effort_text),
        );
    }
    if let Some(model) = settings["builderDefaults"]["model"].as_str().and_then(nonempty) {
        let effort = settings["builderDefaults"]["effort"]
            .as_str()
            .and_then(effort_text);
        return (Some(model), effort);
    }
    (
        None,
        settings["specialistEffort"].as_str().and_then(effort_text),
    )
}

/// The status over `rows` and `settings`.
pub fn status_from(rows: &[AgentRow], settings: &Value) -> Status {
    let detected = detected_list(rows);
    let detected_rows = usable(rows);
    let configured = configured_token(settings);
    let selected = match &configured {
        Some(token) => detected_rows
            .iter()
            .copied()
            .find(|row| matches_agent(row, token)),
        None => detected_rows.first().copied(),
    };
    let Some(row) = selected else {
        let message = match configured {
            Some(token) => format!(
                "the configured Builder backend {token:?} is not available on this computer"
            ),
            None => "no CLI coding agent was detected: install Claude Code, Codex, OpenCode, \
                     Command Code, Antigravity or Grok Build"
                .to_owned(),
        };
        let mut status = Status::broken(
            State::Missing,
            Failure::new(Code::Missing, message),
            detected,
        );
        status.configured = false;
        return status;
    };
    let (model, _) = selection_for(&row.id, None, settings);
    Status {
        state: State::Ready,
        name: Some(row.name.clone()),
        model,
        configured: true,
        detected,
        error: None,
        id: Some(row.id.clone()),
        saved: false,
    }
}

/// Resolves the backend token (an explicit post value or the stored default) to a detected usable
/// agent. `None` and `auto` pick the first detected usable agent.
pub fn resolve_agent(rows: &[AgentRow], token: Option<&str>) -> Result<AgentRow, String> {
    let token = token
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"));
    let usable = usable(rows);
    if usable.is_empty() {
        let detected_other: Vec<&str> = rows
            .iter()
            .filter(|row| row.detected)
            .map(|row| row.name.as_str())
            .collect();
        let suffix = if detected_other.is_empty() {
            String::new()
        } else {
            format!(
                "; detected without a Builder runner: {}",
                detected_other.join(", ")
            )
        };
        return Err(format!(
            "no CLI coding agent was detected: install Claude Code, Codex, OpenCode, Command \
             Code, Antigravity or Grok Build{suffix}"
        ));
    }
    let Some(token) = token else {
        return Ok(usable[0].clone());
    };
    if let Some(row) = usable
        .iter()
        .copied()
        .find(|row| matches_agent(row, token))
    {
        return Ok(row.clone());
    }
    if let Some(row) = rows
        .iter()
        .find(|row| row.detected && matches_agent(row, token))
    {
        return Err(format!(
            "{} has no built-in Builder runner: {}",
            row.name, row.reason
        ));
    }
    if let Some(row) = rows.iter().find(|row| matches_agent(row, token)) {
        return Err(format!(
            "{} was not detected on this computer: {}",
            row.name, row.reason
        ));
    }
    let names: Vec<&str> = usable.iter().map(|row| row.name.as_str()).collect();
    Err(format!(
        "unknown builder backend {token:?}; choose auto or one of: {}",
        names.join(", ")
    ))
}

/// Picks a detected usable agent for a Builder run. An explicit token resolves as before; with
/// auto and a single usable agent it takes it; with several usable agents it asks Jev through
/// `choose` and falls back to the first usable agent when there is no usable answer.
pub(super) fn choose_agent_with(
    rows: &[AgentRow],
    token: Option<&str>,
    project: &Project,
    request: &str,
    mode: &str,
    target: &str,
    mut choose: impl FnMut(&Value, &str, &[(String, String)]) -> Option<String>,
) -> Result<AgentRow, String> {
    let token = token
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"));
    if token.is_some() {
        return resolve_agent(rows, token);
    }
    let usable = usable(rows);
    if usable.is_empty() {
        return resolve_agent(rows, None);
    }
    if usable.len() < 2 {
        return Ok(usable[0].clone());
    }
    let options: Vec<(String, String)> = usable
        .iter()
        .map(|row| (row.id.clone(), row.name.clone()))
        .collect();
    let state = json!({
        "projectId": project.id.as_str(),
        "request": request,
        "mode": mode,
        "target": target,
        "projectKind": project.kind.as_str(),
        "candidates": usable
            .iter()
            .map(|row| json!({ "id": row.id, "name": row.name, "kind": row.kind }))
            .collect::<Vec<_>>(),
    });
    let question = "Pick the best CLI coding agent backend for this Builder run.";
    if let Some(choice) = choose(&state, question, &options)
        && let Some(row) = usable.iter().find(|row| row.id == choice)
    {
        return Ok((*row).clone());
    }
    Ok(usable[0].clone())
}

/// The token a configure asks for, validated before persisting.
pub fn configure_target(rows: &[AgentRow], platform: &str) -> Result<(String, String), String> {
    let wanted = platform.trim();
    if wanted.is_empty() {
        return Err("platform is required".into());
    }
    if wanted.eq_ignore_ascii_case("auto") {
        let usable = usable(rows);
        if usable.is_empty() {
            return Err(
                "no CLI coding agent was detected: install Claude Code, Codex, OpenCode, Command \
                 Code, Antigravity or Grok Build"
                    .into(),
            );
        }
        return Ok(("auto".into(), "auto".into()));
    }
    let row = resolve_agent(rows, Some(wanted))?;
    Ok((row.id.clone(), row.name))
}

/// Configures the backend named by `platform` and returns the state afterwards. When a database
/// is given the choice is stored in `settings.builderDefaults.backend`.
pub fn configure_with(
    rows: &[AgentRow],
    settings: &Value,
    platform: &str,
    database: Option<&Path>,
) -> Status {
    let detected = detected_list(rows);
    let base = status_from(rows, settings);
    let merged = |base: Status, detected: Vec<Detected>| {
        let mut status = base;
        if status.detected.is_empty() {
            status.detected = detected;
        }
        status
    };
    let target = match configure_target(rows, platform) {
        Ok(target) => target,
        Err(message) => {
            return merged(base, detected).configure_failed(message);
        }
    };
    let mut next_settings = settings.clone();
    if !next_settings.is_object() {
        next_settings = json!({});
    }
    if !next_settings["builderDefaults"].is_object() {
        next_settings["builderDefaults"] = json!({});
    }
    next_settings["builderDefaults"]["backend"] = json!(target.0);
    if let Some(database) = database {
        let saved: Result<(), String> = (|| {
            let store = ada_store::Store::open(database).map_err(|error| error.to_string())?;
            crate::settings::set_builder_backend(
                &store,
                &target.0,
                crate::builder::runs::now_ms(),
            )
            .map_err(|error| error.to_string())
        })();
        if let Err(message) = saved {
            return merged(base, detected).configure_failed(message);
        }
    }
    let mut status = status_from(rows, &next_settings);
    if status.detected.is_empty() {
        status.detected = detected;
    }
    status.saved = database.is_some();
    status
}

/// Delivers a finished status to the shell. Called from the worker thread, so it must not block.
pub type Deliver = Arc<dyn Fn(Status) + Send + Sync>;

/// The backend command in flight, if any: another one while it runs is refused, so presses never
/// queue up checks.
#[derive(Clone, Default)]
pub struct Backends {
    running: Arc<AtomicBool>,
}

impl Backends {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Starts the `builder.backend.*` command `action` on its own thread and answers through
    /// `deliver` when it ends. `database` is where a configure stores `builderDefaults.backend`.
    /// The `Err` is why nothing started.
    pub fn post(
        &self,
        settings: &Value,
        database: Option<&Path>,
        action: &str,
        data: &Value,
        deliver: Deliver,
    ) -> Result<(), String> {
        let platform = match action {
            STATUS => None,
            CONFIGURE => Some(
                data["platform"]
                    .as_str()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .ok_or("builder.backend.configure needs a platform")?
                    .to_owned(),
            ),
            other => return Err(format!("unknown backend command {other}")),
        };
        if self.running.swap(true, Ordering::SeqCst) {
            return Err("another backend command is still running".into());
        }
        let running = self.running.clone();
        let settings = settings.clone();
        let database = database.map(Path::to_path_buf);
        let spawned = std::thread::Builder::new()
            .name("builder-backend".into())
            .spawn(move || {
                let rows = crate::detection::agents::detect();
                let status = match &platform {
                    None => status_from(&rows, &settings),
                    Some(platform) => {
                        configure_with(&rows, &settings, platform, database.as_deref())
                    }
                };
                running.store(false, Ordering::SeqCst);
                deliver(status);
            });
        spawned.map(|_| ()).map_err(|error| {
            self.running.store(false, Ordering::SeqCst);
            format!("cannot start the backend thread: {error}")
        })
    }
}

