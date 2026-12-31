//! The JSON snapshot handed to the NSH views. The Rust side owns the store and the loaded data;
//! the TSX only ever sees this copy (see `views/types.ts` for the matching TypeScript shape).
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};

use ada_domain::{
    BUILTIN_PROVIDER_IDS, Event, EvidenceKind, Goal, Message, PermissionMode, Project,
    SpecialistEffort, SpecialistRuntime, TargetKind, TaskId,
};
use ada_store::Store;
use serde_json::{Value, json};

use crate::data::{AppData, ImportStatus};

/// The longest persisted Spec/ADR failure (characters), after redaction.
const SPEC_ERROR_MAX_CHARS: usize = 500;

/// In-memory Spec generation state per project id (`generating` and the last `error`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SpecRuntimeState {
    generating: bool,
    error: Option<String>,
}

fn spec_states() -> &'static Mutex<HashMap<String, SpecRuntimeState>> {
    static STATES: OnceLock<Mutex<HashMap<String, SpecRuntimeState>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_spec_states<T>(f: impl FnOnce(&mut HashMap<String, SpecRuntimeState>) -> T) -> T {
    let mut guard = spec_states().lock().unwrap_or_else(|error| error.into_inner());
    f(&mut guard)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
}

/// Redacts credentials and caps the error kept in the store; the in-memory copy stays whole.
fn stored_spec_error_text(message: &str) -> String {
    let redacted = ada_store::redact::redact_text(message.trim());
    if redacted.chars().count() <= SPEC_ERROR_MAX_CHARS {
        return redacted;
    }
    let mut out: String = redacted.chars().take(SPEC_ERROR_MAX_CHARS - 1).collect();
    out.push('…');
    out
}

fn store_spec_error(store: Option<&Store>, project_id: &str, message: &str) {
    let Some(store) = store else { return };
    let stored = stored_spec_error_text(message);
    if let Err(error) = store
        .projects()
        .set_spec_error(project_id, &stored, now_ms())
    {
        eprintln!("ADA: spec error not stored: {error}");
    }
}

fn stored_spec_error(store: Option<&Store>, project_id: &str) -> Option<String> {
    let store = store?;
    match store.projects().spec_error(project_id) {
        Ok(error) => error,
        Err(error) => {
            eprintln!("ADA: spec error not read: {error}");
            None
        }
    }
}

fn clear_stored_spec_error(store: Option<&Store>, project_id: &str) {
    let Some(store) = store else { return };
    match store.projects().spec_error(project_id) {
        Ok(None) => {}
        Ok(Some(_)) => {
            if let Err(error) = store.projects().clear_spec_error(project_id) {
                eprintln!("ADA: spec error not cleared: {error}");
            }
        }
        Err(error) => eprintln!("ADA: spec error not read: {error}"),
    }
}

/// Marks a Spec generation as running for a project; `false` when one is already running.
/// A new attempt clears the previous error, in memory and in the store.
pub fn spec_generation_begin(store: Option<&Store>, project_id: &str) -> bool {
    let key = project_id.trim();
    if key.is_empty() {
        return false;
    }
    let started = with_spec_states(|states| {
        let entry = states.entry(key.to_owned()).or_default();
        if entry.generating {
            return false;
        }
        entry.generating = true;
        entry.error = None;
        true
    });
    if started {
        clear_stored_spec_error(store, key);
    }
    started
}

/// Ends a Spec generation for a project. `None` clears its state; `Some(message)` stores the
/// error for Detalles while `generating` returns to false. The error is also persisted so it
/// survives a restart; `generating` is never persisted.
pub fn spec_generation_end(store: Option<&Store>, project_id: &str, error: Option<String>) {
    let key = project_id.trim();
    if key.is_empty() {
        return;
    }
    match error {
        Some(message) => {
            store_spec_error(store, key, &message);
            with_spec_states(|states| {
                let entry = states.entry(key.to_owned()).or_default();
                entry.generating = false;
                entry.error = Some(message);
            });
        }
        None => {
            with_spec_states(|states| {
                states.remove(key);
            });
            clear_stored_spec_error(store, key);
        }
    }
}

/// The in-memory state for a project: `(generating, error)`.
pub fn spec_generation_state(project_id: &str) -> (bool, Option<String>) {
    let key = project_id.trim();
    if key.is_empty() {
        return (false, None);
    }
    with_spec_states(|states| {
        states
            .get(key)
            .map(|entry| (entry.generating, entry.error.clone()))
            .unwrap_or((false, None))
    })
}

/// Clears the stored error once a readable `docs/spec.md` exists (keeps `generating` if a worker
/// is still running, which also ignores its stale error), in memory and in the store.
pub fn spec_generation_present(store: Option<&Store>, project_id: &str) {
    let key = project_id.trim();
    if key.is_empty() {
        return;
    }
    with_spec_states(|states| {
        if let Some(entry) = states.get_mut(key) {
            if entry.generating {
                entry.error = None;
            } else {
                states.remove(key);
            }
        }
    });
    clear_stored_spec_error(store, key);
}

/// Read-only Spec/ADR status of one project from `<folder>/docs/spec.md` and `docs/adr/*.md`.
fn project_spec_block(project: &Project, store: Option<&Store>) -> Value {
    let folder = project.folder.trim();
    let spec_file = (!folder.is_empty())
        .then(|| std::path::Path::new(folder).join("docs").join("spec.md"));
    let present = spec_file
        .as_ref()
        .is_some_and(|path| std::fs::File::open(path).is_ok());
    let adr_path = (!folder.is_empty())
        .then(|| -> Option<String> {
            let dir = std::path::Path::new(folder).join("docs").join("adr");
            let entries = std::fs::read_dir(dir).ok()?;
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.ends_with(".md"))
                .collect();
            names.sort();
            names.first().map(|name| format!("docs/adr/{name}"))
        })
        .flatten();
    let (generating, memory_error) = if present {
        spec_generation_present(store, project.id.as_str());
        (false, None)
    } else {
        spec_generation_state(project.id.as_str())
    };
    let error = if present {
        None
    } else {
        memory_error.or_else(|| stored_spec_error(store, project.id.as_str()))
    };
    json!({
        "present": present,
        "specPath": present.then_some("docs/spec.md"),
        "adrPath": adr_path,
        "generating": generating,
        "error": error,
    })
}

fn import_status(status: &ImportStatus) -> &'static str {
    match status {
        ImportStatus::ExistingDatabase => "existing",
        ImportStatus::Imported(_) => "imported",
        ImportStatus::MissingLegacy => "missing-legacy",
        ImportStatus::Failed(_) => "failed",
        ImportStatus::Unavailable => "unavailable",
    }
}

/// QA capture hooks (`qa-capture-hooks`): `ADA_OPEN_TASK`, `ADA_PANEL`, `ADA_OPEN_ASSET`, `ADA_SCREEN`,
/// `ADA_TERMINAL_CMD` (debug only, consumed by TerminalHost; exact bytes once at startup),
/// `ADA_SETTINGS_GROUP`, `ADA_CLOUD`, `ADA_SKIP_SETUP` and `ADA_BUILDER_REQUEST`, read once from the environment, so a reviewer can put the app on one
/// surface at start-up and capture it without a pointer. Only the shell reads the environment; the
/// views receive the result as `dev`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevHooks {
    pub open_task: Option<String>,
    pub panel: Option<String>,
    pub open_asset: Option<String>,
    pub screen: Option<String>,
    pub settings_group: Option<String>,
    /// `ADA_CLOUD`: the views open the Cloud assets modal without persisting it.
    pub cloud: bool,
    /// `ADA_STUDIO`: opens the Prompt Studio modal without persisting it.
    pub studio: bool,
    /// `ADA_STUDIO_BRIEF`: transient brief for the director capture, without persisting it.
    pub studio_brief: Option<String>,
    pub world_mode: Option<String>,
    /// `ADA_SKIP_SETUP`: the views mount the shell although setup is not completed.
    pub skip_setup: bool,
    /// `ADA_BUILDER_REQUEST`: the views open Builder and start one build with this request.
    pub builder_request: Option<String>,
}

/// An unset or blank value is no hook.
fn hook_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from)
}

impl DevHooks {
    /// The hooks of this process. The environment is read once, so every snapshot agrees.
    pub fn from_env() -> &'static Self {
        static HOOKS: OnceLock<DevHooks> = OnceLock::new();
        HOOKS.get_or_init(|| {
            Self::from_values(
                std::env::var("ADA_OPEN_TASK").ok().as_deref(),
                std::env::var("ADA_PANEL").ok().as_deref(),
            )
            .with_open_asset(std::env::var("ADA_OPEN_ASSET").ok().as_deref())
            .with_screen(std::env::var("ADA_SCREEN").ok().as_deref())
            .with_settings_group(std::env::var("ADA_SETTINGS_GROUP").ok().as_deref())
            .with_cloud(std::env::var("ADA_CLOUD").ok().as_deref())
            .with_studio(std::env::var("ADA_STUDIO").ok().as_deref())
            .with_studio_brief(std::env::var("ADA_STUDIO_BRIEF").ok().as_deref())
            .with_world_mode(std::env::var("ADA_WORLD_MODE").ok().as_deref())
            .with_skip_setup(std::env::var("ADA_SKIP_SETUP").ok().as_deref())
            // Debug builds only (M-07): it starts a build without a click.
            .with_builder_request(
                crate::overrides::debug_only_env("ADA_BUILDER_REQUEST")
                    .and_then(|value| value.into_string().ok())
                    .as_deref(),
            )
        })
    }

    /// An unset or blank variable is no hook.
    pub fn from_values(open_task: Option<&str>, panel: Option<&str>) -> Self {
        Self {
            open_task: hook_value(open_task),
            panel: hook_value(panel),
            ..Self::default()
        }
    }

    /// Adds `ADA_OPEN_ASSET`; an unset or blank value is no hook.
    pub fn with_open_asset(mut self, open_asset: Option<&str>) -> Self {
        self.open_asset = hook_value(open_asset);
        self
    }

    /// Adds `ADA_SCREEN`; an unset or blank value is no hook. The shell does not know the screens:
    /// the views accept or drop the name.
    pub fn with_screen(mut self, screen: Option<&str>) -> Self {
        self.screen = hook_value(screen);
        self
    }

    /// Adds `ADA_SETTINGS_GROUP`; an unset or blank value is no hook. The groups belong to the
    /// Settings view, which accepts or drops the id.
    pub fn with_settings_group(mut self, settings_group: Option<&str>) -> Self {
        self.settings_group = hook_value(settings_group);
        self
    }

    /// Adds `ADA_CLOUD`; only `1` or `true` enables the transient view hook.
    pub fn with_cloud(mut self, cloud: Option<&str>) -> Self {
        self.cloud = matches!(cloud, Some("1" | "true"));
        self
    }

    pub fn with_studio(mut self, studio: Option<&str>) -> Self {
        self.studio = matches!(studio, Some("1" | "true"));
        self
    }

    /// Trims spaces and limits the brief to 1200 Unicode characters; empty means no hook.
    pub fn with_studio_brief(mut self, brief: Option<&str>) -> Self {
        self.studio_brief = hook_value(brief).map(|value| value.chars().take(1200).collect());
        self
    }

    /// Transient world tab selection; unknown values are omitted.
    pub fn with_world_mode(mut self, mode: Option<&str>) -> Self {
        self.world_mode = mode
            .filter(|v| matches!(*v, "video" | "mesh" | "panorama"))
            .map(String::from);
        self
    }

    /// Adds `ADA_SKIP_SETUP`; any non-blank value turns it on, an unset or blank one is no hook.
    /// It only asks the views to skip the setup gate: nothing is written because of it.
    pub fn with_skip_setup(mut self, skip_setup: Option<&str>) -> Self {
        self.skip_setup = hook_value(skip_setup).is_some();
        self
    }

    /// Adds `ADA_BUILDER_REQUEST`; an unset or blank value is no hook. The text is only carried:
    /// the views open Builder and post `builder.start` with it, and nothing is started here.
    pub fn with_builder_request(mut self, builder_request: Option<&str>) -> Self {
        self.builder_request = hook_value(builder_request);
        self
    }

    /// The `dev` block of the snapshot, or `None` when no hook survives. A task that is not in
    /// `data` and a panel id the dock cannot keep are logged once and left out: the app starts
    /// as usual, and nothing is written or opened.
    fn block(&self, data: &AppData) -> Option<Value> {
        static WARNED: AtomicBool = AtomicBool::new(false);
        let warn = |what: &str, value: &str| {
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!("ADA: qa hook ignored: {what} {value:?} does not exist");
            }
        };
        let task = self.open_task.as_deref().filter(|id| {
            let known = data.tasks.iter().any(|task| task.id.as_str() == *id);
            if !known {
                warn("ADA_OPEN_TASK", id);
            }
            known
        });
        let panel = self.panel.as_deref().filter(|id| {
            let known = crate::panel::is_panel_id(id);
            if !known {
                warn("ADA_PANEL", id);
            }
            known
        });
        let asset = self.open_asset.as_deref().filter(|id| {
            let known = data
                .catalog
                .assets
                .iter()
                .any(|asset| asset.id.as_str() == *id);
            if !known {
                warn("ADA_OPEN_ASSET", id);
            }
            known
        });
        // Not validated here: the views own the screens and the Settings groups.
        let screen = self.screen.as_deref();
        let settings_group = self.settings_group.as_deref();
        if task.is_none()
            && panel.is_none()
            && asset.is_none()
            && screen.is_none()
            && settings_group.is_none()
            && !self.cloud
            && !self.studio
            && self.studio_brief.is_none()
            && self.world_mode.is_none()
            && !self.skip_setup
            && self.builder_request.is_none()
        {
            return None;
        }
        let mut dev = serde_json::Map::new();
        if let Some(mode) = &self.world_mode {
            dev.insert("worldMode".into(), json!(mode));
        }
        if let Some(id) = task {
            dev.insert("openTask".into(), json!(id));
        }
        if let Some(id) = panel {
            dev.insert("panel".into(), json!(id));
        }
        if let Some(id) = asset {
            dev.insert("openAsset".into(), json!(id));
        }
        if let Some(name) = screen {
            dev.insert("screen".into(), json!(name));
        }
        if let Some(id) = settings_group {
            dev.insert("settingsGroup".into(), json!(id));
        }
        if self.skip_setup {
            dev.insert("skipSetup".into(), json!(true));
        }
        if self.cloud {
            dev.insert("cloud".into(), json!(true));
        }
        if self.studio {
            dev.insert("studio".into(), json!(true));
        }
        if let Some(brief) = self.studio_brief.as_deref() {
            dev.insert("studioBrief".into(), json!(brief));
        }
        if let Some(request) = self.builder_request.as_deref() {
            dev.insert("builderRequest".into(), json!(request));
        }
        Some(Value::Object(dev))
    }
}

/// Everything the screens show. `revision` grows with every refresh so a screen can prove
/// that it received new data. `open_task_id` attaches that one task's messages and events;
/// `None` leaves `openTask` null so a snapshot never carries every conversation.
/// `workspaceChoices`, with the models of every CLI runtime whose id is also a provider in the
/// cached catalog (Command Code, OpenCode) so the Specialist model selector has options.
fn workspace_choices(data: &AppData) -> Value {
    let mut choices = crate::workspace::choices_with_docker(data.docker.as_ref());
    if let Some(runtimes) = choices.get_mut("runtimes").and_then(Value::as_array_mut) {
        for row in runtimes {
            let Some(id) = row
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            if ada_llm::find(&id).is_none() {
                continue;
            }
            let models = provider_models(data, &id);
            let selected = &data.providers.selected;
            let selected_model = selected.model.trim();
            let default = if selected.provider == id
                && !selected_model.is_empty()
                && models.iter().any(|model| model == selected_model)
            {
                selected_model.to_owned()
            } else {
                String::new()
            };
            if let Some(object) = row.as_object_mut() {
                object.insert("models".into(), json!(models));
                object.insert("defaultModel".into(), json!(default));
            }
        }
    }
    choices
}

/// The `builder.run` snapshot map: the live run of each project, with a kept `builder.start`
/// refusal overriding it until the next start/cancel or a real run.
fn builder_runs_snapshot(data: &AppData) -> serde_json::Map<String, Value> {
    let mut runs: serde_json::Map<String, Value> = data
        .live_runs
        .iter()
        .map(|(id, live)| (id.clone(), live.to_json()))
        .collect();
    for (id, message) in &data.live_rejects {
        runs.insert(
            id.clone(),
            crate::builder::runs::rejected_json(id, message),
        );
    }
    runs
}

pub fn build(data: &AppData, revision: u64) -> Value {
    build_open(data, revision, None)
}

/// [`build`] plus the open task's own messages and events.
pub fn build_open(data: &AppData, revision: u64, open_task_id: Option<&str>) -> Value {
    build_with_hooks(data, revision, open_task_id, DevHooks::from_env())
}

/// [`build_open`] with `mediaBaseUrl` attached when the loopback media server is running.
pub fn with_media_base_url(mut snapshot: Value, media_base_url: Option<&str>) -> Value {
    if let Some(object) = snapshot.as_object_mut() {
        object.insert(
            "mediaBaseUrl".into(),
            media_base_url.map_or(Value::Null, |url| json!(url)),
        );
    }
    snapshot
}

fn example_asset_url(file: &str) -> Option<String> {
    let rel = file.trim().trim_start_matches('/');
    (!rel.is_empty()).then(|| format!("asset:/examples/{rel}"))
}

/// [`build_open`] with explicit QA hooks instead of the process environment.
pub fn build_with_hooks(
    data: &AppData,
    revision: u64,
    open_task_id: Option<&str>,
    hooks: &DevHooks,
) -> Value {
    let assets: Vec<Value> = data
        .catalog
        .assets
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "section": a.section,
                "group": a.group,
                "title": a.title,
                "prompt": a.prompt,
                "kind": a.kind,
                "file": a.file,
                "assetUrl": example_asset_url(&a.file),
                "poster": a.poster,
                "model": a.model,
                "source": a.source,
                "status": a.status,
                "workflow": a.workflow,
            })
        })
        .collect();
    let projects: Vec<Value> = data
        .projects
        .iter()
        .map(|p| {
            let project_pair =
                crate::pair::effective_project_pair(p.provider.as_str(), &p.model, &data.model_catalog);
            json!({
                "id": p.id,
                "name": p.name,
                "goal": p.goal.as_str(),
                "kind": p.kind.as_str(),
                "brief": p.brief,
                "pipeline": data.pipelines.iter().find(|run| run.project_id == p.id),
                "targetKind": if p.kind.is_app() { "" } else { p.target_kind.as_str() },
                "targetPath": p.target_path,
                "targetEngines": crate::target::engines(p.target_kind),
                "provider": p.provider.as_str(),
                "model": project_pair.model,
                "updatedAt": p.updated_at,
                "createdAt": p.created_at,
                "sortOrder": p.sort_order,
                "icon": p.icon,
                "color": p.color,
                "sourceRoot": p.source_root,
                "folder": p.folder,
                "ownsFolder": p.owns_folder,
                "specialistRuntime": p.specialist_runtime.as_str(),
                "specialistModel": p.specialist_model,
                "specialistEffort": p.specialist_effort.as_str(),
                "specialistRotate": p.specialist_rotate,
                "localModel": p.local_model,
                "starterRequest": p.starter_request,
                "privateUseAcknowledged": p.private_use_acknowledged,
                "orchestratorChain": p.orchestrator_chain.len(),
                "orchestratorEffort": p.orchestrator_effort.as_str(),
                "orchestratorRotate": p.orchestrator_rotate,
                // The orchestrator chain in order for `TargetEditor`/the project form. Same
                // privacy rule as `specialistTargets`: `account` stays in the database. The
                // domain `OrchestratorChoice` has no `engine`/`baseUrl`; only the fields the
                // views read (`provider`, `model`, `effort`, `runtime`, `source`) travel.
                "orchestratorTargets": p.orchestrator_chain.iter().map(|c| json!({
                    "provider": c.provider.as_str(),
                    "model": c.model,
                    "effort": c.effort.map(|e| e.as_str()),
                    "runtime": c.runtime.map(|r| r.as_str()),
                    "source": c.source.map(|s| s.as_str()),
                })).collect::<Vec<_>>(),
                "specialistChain": p.specialist_chain.len(),
                // The chain itself, in order, for the Delegations panel. `account` and `baseUrl`
                // stay in the database: the panel needs the target, not where it signs in.
                "specialistTargets": p.specialist_chain.iter().map(|c| json!({
                    "runtime": c.runtime.as_str(),
                    "model": c.model,
                    "effort": c.effort.map(|e| e.as_str()),
                    "engine": c.engine.map(|e| e.as_str()),
                    "provider": c.provider.as_ref().map(|p| p.as_str()),
                    "source": c.source.map(|s| s.as_str()),
                })).collect::<Vec<_>>(),
                "hasAnalysis": p.analysis.is_some(),
                "taskCount": data.tasks.iter().filter(|t| t.project_id == p.id).count(),
                // Read-only Spec/ADR status (`docs/spec.md` and `docs/adr/*.md`), plus the host's
                // in-memory `generating` and the last error (persisted in the store).
                "spec": project_spec_block(p, data.store.as_ref()),
                // Another live process has it open; null if this process or nobody does (legacy
                // `withHolder`: the sidebar paints the lock with this).
                "heldBy": data.locks.holder(p.id.as_str())
                    .map(|holder| json!({ "app": holder.app, "pid": holder.pid })),
            })
        })
        .collect();
    let tasks: Vec<Value> = data
        .tasks
        .iter()
        .map(|t| {
            let project = data.projects.iter().find(|p| p.id == t.project_id);
            let pair = crate::pair::effective_task_pair(t, project, &data.model_catalog);
            let own_provider = t.provider.as_ref().map_or("", |p| p.as_str());
            let model_owner = if own_provider.trim().is_empty() {
                project.map_or("", |p| p.provider.as_str())
            } else {
                own_provider
            };
            let own_model = if crate::pair::model_compatible(
                model_owner,
                &t.model,
                &data.model_catalog,
            ) {
                t.model.trim()
            } else {
                ""
            };
            let total_cost = t.cost_usd + t.specialist_cost_usd;
            let cost_known =
                task_cost_known(data, &t.id, &pair.provider, &pair.model, total_cost);
            json!({
                "id": t.id,
                "projectId": t.project_id,
                "title": t.effective_title(),
                "state": t.state.as_str(),
                "provider": pair.provider,
                "model": pair.model,
                "tokensIn": t.tokens_in,
                "tokensOut": t.tokens_out,
                "costUsd": total_cost,
                "costKnown": cost_known,
                "updatedAt": t.updated_at,
                "createdAt": t.created_at,
                "ownProvider": own_provider,
                "ownModel": own_model,
                "permissionMode": t.permission_mode.effective_str(),
                "inWork": t.in_work,
                "pinned": t.pinned,
                "archived": t.archived,
                "request": t.request,
                "result": t.result,
                "error": t.error,
                "goal": t.goal,
                // The task's own effort; null inherits the project's.
                "orchestratorEffort": t.orchestrator_effort.map(|e| e.as_str()),
                // Questions this task is waiting on. `TaskEventRow` does not declare `payload`, so
                // the card cannot be rebuilt from the event list alone: the pending question
                // travels here, as the legacy's `live.questions` does for its open task.
                "questions": pending_questions(data, t),
                // Questions already settled, derived from persisted event pairs so the transcript
                // keeps their compact line after a reload or restart.
                "answeredQuestions": answered_questions(data, t),
            })
        })
        .collect();
    let settings = data.effective_settings();
    let selected_model_raw = data.providers.selected.model.trim();
    let selected_provider = data.providers.selected.provider.as_str();
    let selected_visible =
        model_route_for(data, selected_provider, selected_model_raw).is_some();
    let selected_model_snapshot = if selected_visible
        && !selected_model_raw.is_empty()
        && crate::pair::model_compatible(
            selected_provider,
            selected_model_raw,
            &data.model_catalog,
        )
        && (crate::pair::is_open_catalog_provider(selected_provider)
            || provider_models(data, selected_provider)
                .iter()
                .any(|model| model == selected_model_raw))
    {
        selected_model_raw
    } else {
        ""
    };
    let opencode_cli_ready = data.providers.cli_sessions.opencode;
    let mut providers: Vec<Value> = ada_llm::catalog()
        .iter()
        .map(|preset| {
            let has_key = provider_has_key(data, preset.id);
            let fact = credential_fact(data, preset.id);
            let available = fact.state != crate::providers::CredentialState::Rejected
                && provider_available(data, preset.id);
            let models = if available {
                provider_models(data, preset.id)
            } else {
                Vec::new()
            };
            let selected_model = selected_model_snapshot;
            let open_catalog = crate::pair::is_open_catalog_provider(preset.id);
            let default_model = if available
                && data.providers.selected.provider == preset.id
                && !selected_model.is_empty()
                && (open_catalog || models.iter().any(|model| model == selected_model))
            {
                selected_model.to_owned()
            } else {
                String::new()
            };
            // Provider rows never advertise a provider-wide effort list. Per-model truth travels
            // only in `snapshot.modelEfforts` and `snapshot.effortSupported`.
            let base_url = crate::providers::resolve(&settings, preset.id)
                .map(|resolved| resolved.base_url)
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| preset.base_url.to_owned());
            let key_usable = has_key && fact.state != crate::providers::CredentialState::Rejected;
            let access: Vec<&str> = if preset.id == "opencode" {
                let mut routes = Vec::new();
                if key_usable {
                    routes.push("key");
                }
                if opencode_cli_ready {
                    routes.push("cli");
                }
                routes
            } else if available {
                vec!["key"]
            } else {
                Vec::new()
            };
            let cli_ready = preset.id == "opencode" && opencode_cli_ready;
            json!({
                "id": preset.id,
                "label": preset.label,
                "kind": preset.kind,
                // Configured endpoint (`baseUrls[id]`, `localEndpoint`, or the preset default).
                "baseUrl": base_url,
                "editableBaseUrl": preset.editable_base_url,
                "keyRequired": preset.key_required,
                "available": available,
                "defaultModel": default_model,
                "models": models,
                "openCatalog": open_catalog,
                "keyPlaceholder": preset.key_placeholder,
                "efforts": Value::Null,
                "effortSupported": false,
                "contextTokens": Value::Null,
                "billed": Value::Null,
                "sessionHeader": preset.session_header,
                "hasKey": has_key,
                "credentialSource": fact.source.as_str(),
                "credentialState": fact.state.as_str(),
                // Effective access routes (paid API key path vs official CLI path) and the CLI
                // session fact, so the views never derive readiness from `keyRequired`/free.
                "access": access,
                "cliReady": cli_ready,
            })
        })
        .collect();
    let effective_doc = settings
        .as_object()
        .cloned()
        .unwrap_or_else(|| data.settings.clone());
    providers.extend(crate::providers::custom_provider_rows(
        &effective_doc,
        &data.providers,
        &data.model_catalog,
    ));
    providers.extend(crate::providers::plugin_provider_rows(
        &data.plugins,
        &data.providers,
        &effective_doc,
        &data.model_catalog,
    ));
    let look = crate::theme::Look::from_startup_settings(&settings);
    let theme = serde_json::from_str::<Value>(&crate::theme::nsh_theme_json(&look))
        .unwrap_or(Value::Null);
    let language = settings["language"].as_str().unwrap_or("system");
    let locale = crate::nsh::start_locale(language);
    let tray_strings = crate::tray::strings_for(language);
    let (model_efforts, effort_supported) = model_efforts(data);
    let mut snapshot = json!({
        "providers": providers,
        "selectedProvider": data.providers.selected.provider,
        "selectedModel": selected_model_snapshot,
        "keyringStatus": data.providers.status,
        "secrets": data.providers.secrets,
        "revision": revision,
        "appVersion": env!("CARGO_PKG_VERSION"),
        // The build this binary came from: `buildTag` is the full `git describe --tags --always`,
        // which About shows as the installed build. `buildVersion` is the base tag without the
        // commits after it (`1.2.3-beta.1 < 1.2.3`).
        "buildTag": crate::build_tag(),
        "buildVersion": crate::build_version(),
        "dataDir": data.data_dir.display().to_string(),
        "debugLogPath": std::path::absolute(data.data_dir.join(crate::debug::LOG_FILE))
            .ok().map(|path| path.display().to_string()),
        "databasePath": data.database_path.display().to_string(),
        "schemaVersion": data.schema_version,
        "import": { "status": import_status(&data.import), "text": data.import.to_string() },
        "notices": data.notices,
        "catalog": {
            "total": data.catalog.assets.len(),
            "skipped": data.catalog.skipped,
            "sections": data.catalog.assets.iter().map(|a| a.section.as_str()).collect::<BTreeSet<_>>(),
            "kinds": data.catalog.assets.iter().map(|a| a.kind.as_str()).collect::<BTreeSet<_>>(),
        },
        "assets": assets,
        // Where the manifest's `file` names live; the Viewer joins the two for each image.
        "examplesDir": data.data_dir.join("examples").display().to_string(),
        "panelState": data.panel,
        "panelStored": data.panel_stored,
        "layoutState": data.layout,
        "projects": projects,
        "tasks": tasks,
        "analyses": analyses(data),
        "unknowns": unknowns(data),
        "choices": choices(data),
        "settings": settings,
        "settingsStored": data.settings_stored,
        "settingsChoices": crate::settings::choices(),
        "workspaceChoices": workspace_choices(data),
        // The installed plugins, as the rail reads them (see `crate::plugins::panel`). A store that
        // could not be read at start-up leaves an empty list, never an invented one.
        "plugins": data.plugins,
        // The language the views show for the saved setting (`system` follows `ADA_LOCALE`).
        "locale": locale,
        "openTask": open_task_payload(data, open_task_id),
        "builder": {
            // The Builder backend (see `crate::builder::backend`); null until the first check ends.
            "backend": data.backend.as_ref().map(crate::builder::backend::Status::to_json),
            // The newest runs of every project, newest first (see `crate::builder::runs`).
            "runs": crate::builder::runs::runs_json(&data.runs),
            // The run shown for each project, with the agent's messages and its calls, or the
            // refusal kept for a project whose last `builder.start` was rejected.
            "run": builder_runs_snapshot(data),
        },
        // Prompt-quality metrics persisted per run/project (see `crate::quality`); an empty
        // store yields an explicit zeroed summary.
        "quality": crate::quality::snapshot(data.store.as_ref()),
        // The last result of each integration check, by id; an id with no check yet is absent
        // (only REA, which is declared unavailable, is always there).
        "integrations": { "status": crate::integrations::status_json(&data.integrations) },
        // Dynamic per-provider/per-model reasoning effort options (`providerId -> modelId -> efforts[]`)
        // and whether each model declares any real level (`providerId -> modelId -> bool`).
        "modelEfforts": model_efforts,
        "effortSupported": effort_supported,
        // Dynamic per-provider/per-model context windows (`providerId -> modelId -> tokens`); an
        // unknown model is absent rather than filled with an old preset value.
        "modelContexts": model_contexts(data),
    });
    if let Some(object) = snapshot.as_object_mut() {
        // Per-provider/model free flag and declared capabilities, only for visible models.
        object.insert("modelFree".into(), model_free(data));
        object.insert("modelCaps".into(), model_caps(data));
        object.insert("modelMaxOutputs".into(), model_max_outputs(data));
        // Stable per-model effective route (`key` paid API vs `cli` official OpenCode CLI).
        object.insert("modelRoutes".into(), model_routes(data));
        object.insert("theme".into(), theme);
        object.insert("themeDark".into(), json!(look.palette.dark));
        object.insert(
            "tray".into(),
            json!({
                "tooltip": tray_strings.tooltip,
                "open": tray_strings.open,
                "newProject": tray_strings.new_project,
                "settings": tray_strings.settings,
                "quit": tray_strings.quit,
            }),
        );
        // Platform, engines, toolchains, stacks, agents, REA and read-only doctor (see
        // `crate::detection`); refreshed by its own worker thread after startup.
        object.insert(
            "detection".into(),
            crate::detection::snapshot(data.detection.as_ref()),
        );
        // Runtime environment (OS, default shell, shells and detected tools) from the cached
        // snapshot; additive field for later UI work, no view changes in this change.
        object.insert(
            "runtimeEnv".into(),
            crate::runtime_env::current().snapshot_json(),
        );
        // Per-field Sculta/Blender detection from the runtime snapshot; refreshed on startup and
        // on sculta.status/runtime_env changes. Views gate local-asset suggestions on `localReady`.
        object.insert(
            "gameAssets".into(),
            crate::runtime_env::current().game_assets.json(),
        );
        object.insert("mediaBaseUrl".into(), Value::Null);
        object.insert(
            "runtimeHealth".into(),
            crate::health::runtimes_array(&data.runtime_health),
        );
        let mut usage_summary = crate::usage::probe(
            data.store.as_ref(),
            &data.effective_settings(),
            crate::usage::now_ms(),
        )
        .unwrap_or_else(|| json!({ "accounts": [], "quotas": [] }));
        if let Some(usage_obj) = usage_summary.as_object_mut() {
            usage_obj.insert("quotas".into(), json!(data.quotas));
        }
        object.insert("usage".into(), usage_summary);
        object.insert(
            "engineLifecycle".into(),
            crate::engine_lifecycle::shared().snapshot(),
        );
        // Only when a hook is set and valid: a normal start carries no `dev` key at all.
        if let Some(dev) = hooks.block(data) {
            object.insert("dev".into(), dev);
        }
    }
    snapshot
}

/// `hasKey == true` as the snapshot exposes it; `None` or `false` never authorizes showing models.
fn provider_has_key(data: &AppData, provider: &str) -> bool {
    crate::providers::provider_has_key(&data.settings, &data.providers.presence, provider)
}

/// Settings document the availability rule evaluates, with the saved selection overlaid the way
/// `settings::effective` does for the views.
fn effective_doc(data: &AppData) -> std::borrow::Cow<'_, serde_json::Map<String, Value>> {
    if data.settings.get("provider").and_then(Value::as_str) == Some(data.providers.selected.provider.as_str())
        && data.settings.get("model").and_then(Value::as_str) == Some(data.providers.selected.model.as_str())
    {
        std::borrow::Cow::Borrowed(&data.settings)
    } else {
        match data.effective_settings() {
            Value::Object(doc) => std::borrow::Cow::Owned(doc),
            _ => std::borrow::Cow::Borrowed(&data.settings),
        }
    }
}

/// Shared credential fact for one provider under the effective settings document.
fn credential_fact(data: &AppData, provider: &str) -> crate::providers::CredentialFact {
    let doc = effective_doc(data);
    data.providers.credential_fact_for(doc.as_ref(), provider)
}

/// Availability from the single shared rule: stored key, ready provider CLI route (for `opencode`
/// this is the cached fail-closed `--version` probe, never a live process from the snapshot; Command
/// Code is key-only), or configured endpoint with a real detection whose cached URL matches the
/// current setting. `free_tier`/`key_required:false` alone never make a provider available. A
/// rejected credential never authorizes a provider until the credential changes.
fn provider_available(data: &AppData, provider: &str) -> bool {
    if credential_fact(data, provider).state == crate::providers::CredentialState::Rejected {
        return false;
    }
    let has_key = provider_has_key(data, provider);
    let doc = effective_doc(data);
    let cli_ready = |binary: &str| match binary {
        "opencode" => data.providers.cli_sessions.opencode,
        _ => false,
    };
    crate::providers::provider_available(
        &doc,
        provider,
        has_key,
        &data.model_catalog,
        &cli_ready,
    )
}

/// A provider catalog is visible only when the provider itself is available; an unavailable
/// provider never exposes cached model ids or metadata.
fn provider_catalog_visible(data: &AppData, provider: &str) -> bool {
    provider_available(data, provider)
}

/// Effective route of one model, or `None` when its provider/model has no entitlement. OpenCode
/// free models are CLI-routed-only; paid OpenCode models need the real Console key. Other
/// free-tier providers keep their existing no-key free catalog exposure.
fn model_route_for(data: &AppData, provider: &str, model: &str) -> Option<crate::providers::ModelRoute> {
    if !crate::pair::model_compatible(provider, model, &data.model_catalog) {
        return None;
    }
    if !provider_catalog_visible(data, provider) {
        return None;
    }
    if provider == "opencode" {
        return opencode_model_route_for(data, model);
    }
    if free_tier_without_key(data, provider) {
        return crate::models::model_is_free(
            provider,
            model,
            data.model_catalog.free_for(provider, model),
        )
        .then_some(crate::providers::ModelRoute::Key);
    }
    Some(crate::providers::ModelRoute::Key)
}

fn opencode_model_route_for(
    data: &AppData,
    model: &str,
) -> Option<crate::providers::ModelRoute> {
    if !provider_catalog_visible(data, "opencode") {
        return None;
    }
    crate::providers::opencode_model_route(
        model,
        provider_has_key(data, "opencode"),
        data.providers.cli_sessions.opencode,
        &data.model_catalog,
    )
}

fn free_tier_without_key(data: &AppData, provider: &str) -> bool {
    // OpenCode is governed by its entitlement route (paid key vs free CLI route); Command Code is
    // available only with a real credential. `free_tier` metadata alone never exposes models.
    provider != "opencode"
        && provider != "commandcode"
        && ada_llm::find(provider).is_some_and(|preset| preset.free_tier)
        && !provider_has_key(data, provider)
}

/// Whether a model id from the runtime catalog should travel in snapshot metadata: unavailable
/// providers expose nothing; OpenCode exposes only models entitled to their route; other
/// free-tier providers without a credential expose only their free models.
fn builtin_model_visible(data: &AppData, provider: &str, model: &str) -> bool {
    model_route_for(data, provider, model).is_some()
}

/// Model ids a provider row shows: only the real catalog cached from the provider endpoint/CLI
/// detection, filtered by the entitlement route. No static lists, `models.dev` ids or declared
/// substitutes are merged in.
fn provider_models(data: &AppData, provider: &str) -> Vec<String> {
    let mut catalog_models = data.model_catalog.models_for(provider);
    catalog_models.retain(|model| model_route_for(data, provider, model).is_some());
    catalog_models
}

/// Declared reasoning levels for one built-in provider/model. Hidden providers and models without
/// declared levels return an empty list: no standard or guessed levels are ever added.
fn builtin_levels(data: &AppData, provider: &str, model: &str) -> Vec<String> {
    if model.trim().is_empty() || !builtin_model_visible(data, provider, model) {
        return Vec::new();
    }
    data.model_catalog.efforts_for(provider, model)
}

/// Declared levels for any provider/model from the inspected per-model metadata only. A legacy
/// `customProviders[].efforts` value is never applied. Never invents levels.
fn declared_levels(data: &AppData, provider: &str, model: &str) -> Vec<String> {
    let model = model.trim();
    if model.is_empty() {
        return Vec::new();
    }
    if ada_llm::find(provider).is_some() {
        builtin_levels(data, provider, model)
    } else if provider_catalog_visible(data, provider) {
        data.model_catalog.efforts_for(provider, model)
    } else {
        Vec::new()
    }
}

/// Builds `snapshot.modelEfforts` and `snapshot.effortSupported`:
/// - `modelEfforts`: `Record<providerId, Record<modelId, string[]>>` from the runtime model
///   catalog plus user-declared custom-provider levels. A model with no declared levels keeps an
///   explicit empty list (`[]`) so the UI never invents options; a model absent from the runtime
///   data that is referenced by a selection/project/task/specialist keeps `[]` too.
/// - `effortSupported`: `Record<providerId, Record<modelId, boolean>>`, `!efforts.is_empty()` for
///   every model in `modelEfforts`. This includes orchestrator **and** specialist models referenced
///   by projects or settings (`specialistChain`, `specialistModel`), under their real provider.
///
/// `efforts` never contains `standard_efforts()` or any synthetic 8-level list: only levels the
/// endpoint refresh or provider catalog declared, or the user's custom-provider list.
fn model_efforts(data: &AppData) -> (Value, Value) {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<String>>> =
        std::collections::BTreeMap::new();
    for preset in ada_llm::catalog() {
        let models = provider_models(data, preset.id);
        if models.is_empty() {
            continue;
        }
        let provider = out.entry(preset.id.to_owned()).or_default();
        for model in models {
            let levels = builtin_levels(data, preset.id, &model);
            provider.insert(model, levels);
        }
    }
    if let Some(custom) = data.settings.get("customProviders").and_then(Value::as_array) {
        for entry in custom {
            let Some(key) = crate::providers::custom_provider_id_for_entry(entry) else {
                continue;
            };
            if !provider_available(data, &key) {
                continue;
            }
            let catalog_models = data.model_catalog.models_for(&key);
            if catalog_models.is_empty() {
                continue;
            }
            let provider = out.entry(key.clone()).or_default();
            for model in catalog_models {
                let levels = data.model_catalog.efforts_for(&key, &model);
                provider.insert(model, levels);
            }
        }
    }
    for (provider, by_model) in &data.model_catalog.efforts {
        if !provider_catalog_visible(data, provider) {
            continue;
        }
        let entry = out.entry(provider.clone()).or_default();
        for (model, levels) in by_model {
            if !builtin_model_visible(data, provider, model) {
                continue;
            }
            entry.entry(model.clone()).or_insert_with(|| levels.clone());
        }
    }
    // A model referenced by the saved selection, a project/task, or a specialist target without
    // metadata keeps an explicit empty list; it is unknown, never an invented provider default.
    let mut referenced: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    let mut add_reference = |provider: &str, model: &str| {
        let provider = provider.trim();
        let model = model.trim();
        if !provider.is_empty() && !model.is_empty() {
            referenced
                .entry(provider.to_owned())
                .or_default()
                .insert(model.to_owned());
        }
    };
    add_reference(
        &data.providers.selected.provider,
        &data.providers.selected.model,
    );
    for project in &data.projects {
        if !project.model.trim().is_empty() {
            add_reference(project.provider.as_str(), &project.model);
        }
        for choice in &project.orchestrator_chain {
            add_reference(choice.provider.as_str(), &choice.model);
        }
        for choice in &project.specialist_chain {
            if let Some(provider) = &choice.provider {
                add_reference(provider.as_str(), &choice.model);
            }
        }
        if !project.specialist_model.trim().is_empty() {
            let provider = project
                .specialist_chain
                .iter()
                .find_map(|choice| choice.provider.as_ref())
                .map(|provider| provider.as_str())
                .unwrap_or_else(|| project.provider.as_str());
            add_reference(provider, &project.specialist_model);
        }
    }
    for task in &data.tasks {
        let model = task.model.trim();
        if !model.is_empty() {
            let provider = task
                .provider
                .as_ref()
                .map(|p| p.as_str().to_owned())
                .unwrap_or_else(|| data.providers.selected.provider.clone());
            add_reference(&provider, model);
        }
    }
    if let Some(chain) = data.settings.get("specialistChain").and_then(Value::as_array) {
        for entry in chain {
            let Some(model) = entry.get("model").and_then(Value::as_str) else {
                continue;
            };
            if let Some(provider) = entry.get("provider").and_then(Value::as_str) {
                add_reference(provider, model);
            }
        }
    }
    if let Some(model) = data.settings.get("specialistModel").and_then(Value::as_str) {
        let provider = data
            .settings
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|provider| !provider.is_empty())
            .unwrap_or(data.providers.selected.provider.as_str());
        add_reference(provider, model);
    }
    for (provider, models) in referenced {
        // Saved OpenCode/Command Code selections without entitlement are hidden completely (no
        // empty efforts row either): only visible provider routes travel in metadata.
        let entitlement_hidden =
            ada_llm::find(&provider).is_some_and(|preset| matches!(preset.id, "opencode" | "commandcode"));
        let entry = out.entry(provider.clone()).or_default();
        for model in models {
            if entitlement_hidden && !builtin_model_visible(data, &provider, &model) {
                continue;
            }
            let levels = declared_levels(data, &provider, &model);
            entry.entry(model).or_insert(levels);
        }
        if entry.is_empty() {
            out.remove(&provider);
        }
    }
    let mut support: std::collections::BTreeMap<String, std::collections::BTreeMap<String, bool>> =
        std::collections::BTreeMap::new();
    for (provider, models) in &out {
        for (model, levels) in models {
            support
                .entry(provider.clone())
                .or_default()
                .insert(model.clone(), !levels.is_empty());
        }
    }
    (
        serde_json::to_value(out).unwrap_or_else(|_| json!({})),
        serde_json::to_value(support).unwrap_or_else(|_| json!({})),
    )
}

/// Builds `snapshot.modelContexts`: `Record<providerId, Record<modelId, number>>`. Unknown models
/// are absent; only declared or user-configured values travel.
fn model_contexts(data: &AppData) -> Value {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u64>> =
        std::collections::BTreeMap::new();
    for (provider, models) in &data.model_catalog.contexts {
        if !provider_catalog_visible(data, provider) {
            continue;
        }
        let visible: std::collections::BTreeMap<String, u64> = models
            .iter()
            .filter(|(model, _)| builtin_model_visible(data, provider, model))
            .map(|(model, context)| (model.clone(), *context))
            .collect();
        if !visible.is_empty() {
            out.insert(provider.clone(), visible);
        }
    }
    if let Some(custom) = data.settings.get("customProviders").and_then(Value::as_array) {
        for entry in custom {
            let Some(key) = crate::providers::custom_provider_id_for_entry(entry) else {
                continue;
            };
            let Some(context) = entry.get("contextTokens").and_then(Value::as_u64) else {
                continue;
            };
            if !provider_available(data, &key) {
                continue;
            }
            let catalog_models = data.model_catalog.models_for(&key);
            if catalog_models.is_empty() {
                continue;
            }
            let provider = out.entry(key).or_default();
            for model in catalog_models {
                provider.entry(model).or_insert(context);
            }
        }
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// Builds `snapshot.modelMaxOutputs`: `Record<providerId, Record<modelId, number>>` for visible
/// provider/models only, straight from declared per-model metadata. Absent means omitted.
fn model_max_outputs(data: &AppData) -> Value {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u64>> =
        std::collections::BTreeMap::new();
    for (provider, models) in &data.model_catalog.max_outputs {
        if !provider_catalog_visible(data, provider) {
            continue;
        }
        let visible: std::collections::BTreeMap<String, u64> = models
            .iter()
            .filter(|(model, _)| builtin_model_visible(data, provider, model))
            .map(|(model, max_output)| (model.clone(), *max_output))
            .collect();
        if !visible.is_empty() {
            out.insert(provider.clone(), visible);
        }
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// Builds `snapshot.modelFree`: `Record<providerId, Record<modelId, boolean>>` for visible
/// provider/models only, straight from the runtime catalog metadata (no invented values, no id
/// heuristics): a missing declaration stays absent and never means free.
fn model_free(data: &AppData) -> Value {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<String, bool>> =
        std::collections::BTreeMap::new();
    for preset in ada_llm::catalog() {
        let provider = preset.id;
        let visible = provider_models(data, provider);
        if visible.is_empty() {
            continue;
        }
        let mut entry = std::collections::BTreeMap::new();
        for model in visible {
            let free = if provider == "opencode" {
                Some(crate::models::model_is_free(
                    provider,
                    &model,
                    data.model_catalog.free_for(provider, &model),
                ))
            } else {
                data.model_catalog.free_for(provider, &model)
            };
            if let Some(free) = free {
                entry.insert(model, free);
            }
        }
        if !entry.is_empty() {
            out.insert(provider.to_owned(), entry);
        }
    }
    for (provider, models) in &data.model_catalog.free {
        if ada_llm::find(provider).is_some() || !provider_catalog_visible(data, provider) {
            continue;
        }
        let visible: BTreeSet<String> = provider_models(data, provider).into_iter().collect();
        let entry: std::collections::BTreeMap<String, bool> = models
            .iter()
            .filter(|(model, _)| visible.contains(*model))
            .map(|(model, free)| (model.clone(), *free))
            .collect();
        if !entry.is_empty() {
            out.insert(provider.clone(), entry);
        }
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// Builds `snapshot.modelRoutes`: `Record<providerId, Record<modelId, "key" | "cli">>` for
/// visible provider/models only. `opencode` free models are `cli`; paid OpenCode models are
/// `key`; every other API provider travels through its HTTP route (`key`).
fn model_routes(data: &AppData) -> Value {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeMap<String, &'static str>> =
        std::collections::BTreeMap::new();
    for preset in ada_llm::catalog() {
        let provider = preset.id;
        let visible = provider_models(data, provider);
        if visible.is_empty() {
            continue;
        }
        let mut entry = std::collections::BTreeMap::new();
        for model in visible {
            if let Some(route) = model_route_for(data, provider, &model) {
                entry.insert(model, route.as_str());
            }
        }
        if !entry.is_empty() {
            out.insert(provider.to_owned(), entry);
        }
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// Builds `snapshot.modelCaps`: `Record<providerId, Record<modelId, {tools?, reasoning?, vision?}>>`
/// for visible provider/models only; absent capabilities stay absent.
fn model_caps(data: &AppData) -> Value {
    let mut out: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, crate::models::ModelCaps>,
    > = std::collections::BTreeMap::new();
    for (provider, models) in &data.model_catalog.caps {
        if !provider_catalog_visible(data, provider) {
            continue;
        }
        let visible: BTreeSet<String> = provider_models(data, provider).into_iter().collect();
        let entry: std::collections::BTreeMap<String, crate::models::ModelCaps> = models
            .iter()
            .filter(|(model, caps)| visible.contains(*model) && !caps.is_empty())
            .map(|(model, caps)| (model.clone(), caps.clone()))
            .collect();
        if !entry.is_empty() {
            out.insert(provider.clone(), entry);
        }
    }
    serde_json::to_value(out).unwrap_or_else(|_| json!({}))
}

/// The event kinds the event contract reserves for delegations to a specialist.
const SPECIALIST_KIND_PREFIX: &str = "specialist.";
/// The only specialist event that closes a delegation and carries an analysis: its report.
const SPECIALIST_REPORT_KIND: &str = "specialist.report";

/// The questions a task is waiting on: every `question.asked` event whose `questionId` has no
/// later `question.answered` (legacy `live.questions`, `runner.ts:192-193`). Only a task in
/// `waiting` can have one, so any other task is answered without reading its events. A database
/// that cannot be read gives no question rather than an invented one.
fn pending_questions(data: &AppData, task: &ada_domain::Task) -> Vec<Value> {
    if task.state != ada_domain::TaskState::Waiting {
        return Vec::new();
    }
    let Some(store) = &data.store else {
        return Vec::new();
    };
    let Ok(events) = store.events().list_for_task(&task.id) else {
        return Vec::new();
    };
    let answered: BTreeSet<&str> = events
        .iter()
        .filter(|event| event.kind == "question.answered")
        .filter_map(|event| event.payload["questionId"].as_str())
        .collect();
    events
        .iter()
        .filter(|event| event.kind == "question.asked")
        .filter(|event| {
            event.payload["questionId"]
                .as_str()
                .is_none_or(|id| !answered.contains(id))
        })
        .map(|event| {
            let mut row = event.payload.clone();
            if let Some(object) = row.as_object_mut() {
                object.insert("at".into(), json!(event.at));
            }
            row
        })
        .collect()
}

/// The questions a task has answered: every `question.asked` event paired with the later
/// `question.answered` event for the same `questionId`, oldest first. The record carries the
/// asked question, who asked, when it was asked, the answer and its origin so the views can
/// rebuild the transcript's compact line. A database that cannot be read, or a task without
/// answered pairs, gives an empty list rather than invented records.
fn answered_questions(data: &AppData, task: &ada_domain::Task) -> Vec<Value> {
    let Some(store) = &data.store else {
        return Vec::new();
    };
    let Ok(events) = store.events().list_for_task(&task.id) else {
        return Vec::new();
    };
    let mut answered: HashMap<&str, &Event> = HashMap::new();
    for event in events
        .iter()
        .filter(|event| event.kind == "question.answered")
    {
        if let Some(question_id) = event.payload["questionId"].as_str() {
            answered.entry(question_id).or_insert(event);
        }
    }
    events
        .iter()
        .filter(|event| event.kind == "question.asked")
        .filter_map(|event| {
            let question_id = event.payload["questionId"].as_str()?;
            let answer = answered.get(question_id)?;
            Some(json!({
                "questionId": question_id,
                "question": event.payload["question"],
                "agent": event.payload["agent"],
                "at": event.at,
                "answer": answer.payload["answer"],
                "origin": answer.payload["origin"],
            }))
        })
        .collect()
}

/// Specialist reports, one row per `specialist.report` event of every loaded task, newest first.
/// The run's other `specialist.*` events are not analyses: only a report closes a step and carries
/// its objective and evidence. There is no table for them: when no task has a report the list is
/// empty. A task that is not in `data.tasks` has no state to show, so its events are left out; a
/// database that cannot be read gives no rows rather than invented ones.
fn analyses(data: &AppData) -> Vec<Value> {
    let Some(store) = &data.store else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for project in &data.projects {
        events.extend(
            store
                .events()
                .list_for_project_kind_prefix(&project.id, SPECIALIST_KIND_PREFIX)
                .unwrap_or_default(),
        );
    }
    events.sort_by_key(|event| std::cmp::Reverse((event.at, event.id.get())));
    events
        .iter()
        .filter(|event| event.kind == SPECIALIST_REPORT_KIND)
        .filter_map(|event| {
            let task = data.tasks.iter().find(|task| task.id == event.task_id)?;
            let objective = event
                .payload
                .get("objective")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or(&event.summary);
            let evidence = event
                .payload
                .get("evidence")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Some(json!({
                "id": format!("evt-{}", event.id),
                "projectId": task.project_id,
                "taskId": event.task_id,
                "state": task.state.as_str(),
                "objective": objective,
                "evidence": evidence,
                "createdAt": event.at,
            }))
        })
        .collect()
}

/// The ledger of every loaded project, each project's rows in the repository's order (open first,
/// oldest first). The `Unknown` serde names are the snapshot's field names.
fn unknowns(data: &AppData) -> Vec<Value> {
    let Some(store) = &data.store else {
        return Vec::new();
    };
    data.projects
        .iter()
        .flat_map(|project| store.unknowns().list(&project.id).unwrap_or_default())
        .filter_map(|unknown| serde_json::to_value(unknown).ok())
        .collect()
}

/// Messages and events for one task already loaded in `data`. Any other task's rows stay in the
/// database. A missing id, or a database that cannot be read, does not invent a transcript.
fn open_task_payload(data: &AppData, id: Option<&str>) -> Value {
    let Some(id) = id.filter(|id| data.tasks.iter().any(|task| task.id.as_str() == *id)) else {
        return Value::Null;
    };
    let Some(store) = &data.store else {
        return json!({
            "id": id,
            "messages": [],
            "outcome": null,
            "events": [],
            "hasOlder": false,
            "firstEventId": null,
            "counters": null,
            "context": null,
            "patches": [],
            "error": "The database is not open.",
        });
    };
    let Ok(task_id) = TaskId::new(id) else {
        return Value::Null;
    };
    let messages = store.messages().list_for_task(&task_id);
    let events = store.events().list_for_task(&task_id);
    let patches = store.patches().list_for_task(&task_id);
    let error = messages
        .as_ref()
        .err()
        .map(ToString::to_string)
        .or_else(|| events.as_ref().err().map(ToString::to_string))
        .or_else(|| patches.as_ref().err().map(ToString::to_string));
    // Counted from the events of this task; unreadable events give no counters, never zeros.
    let counters = events
        .as_ref()
        .ok()
        .map(|events| crate::task_actions::Counters::from_events(events))
        .map(|c| json!({ "calls": c.calls, "delegations": c.delegations }));
    // The context of the newest measurement, failed and cancelled turns included; unreadable
    // events or no measurement give null, never zeros.
    let (max_context_tokens, model_free) = data
        .tasks
        .iter()
        .find(|t| t.id == task_id)
        .map(|t| {
            let project = data.projects.iter().find(|p| p.id == t.project_id);
            let provider = t
                .provider
                .as_ref()
                .map(|p| p.as_str())
                .or_else(|| project.map(|p| p.provider.as_str()))
                .unwrap_or("");
            let model = if t.model.trim().is_empty() {
                project.map(|p| p.model.as_str()).unwrap_or("")
            } else {
                t.model.as_str()
            };
            (
                data.model_catalog.context_for(provider, model.trim()),
                catalog_declares_free(data, provider, model.trim()),
            )
        })
        .unwrap_or((None, false));
    let context = events
        .as_ref()
        .ok()
        .and_then(|events| context_of(events, max_context_tokens, model_free));
    let events = events.unwrap_or_default();
    // Terminal outcome of the task's last turn, persisted on its `chat.turn`/`chat.error` event.
    let outcome = events
        .iter()
        .rev()
        .find(|event| event.kind == "chat.turn" || event.kind == "chat.error")
        .and_then(|event| event.payload.get("outcome").and_then(Value::as_str))
        .map(str::to_owned);
    // Only the newest page travels; `ada.task.history` brings the rest on demand.
    let page = crate::task_history::page(&events, None, crate::task_history::EVENT_PAGE);
    json!({
        "id": id,
        "messages": message_rows(&messages.unwrap_or_default()),
        "outcome": outcome,
        "events": page.events.iter().map(event_json).collect::<Vec<_>>(),
        "hasOlder": page.has_older,
        "firstEventId": page.first_event_id,
        "counters": counters,
        "context": context,
        // The whole task's patches, as the legacy history carried them (`log.history`): a patch
        // proposed by a turn that is gone still has its review on the task.
        "patches": patches.unwrap_or_default(),
        "error": error,
    })
}

/// The event kind of one call to the model, as the engine records it.
const MODEL_CALL_KIND: &str = "model.call";

/// Whether the runtime provider catalog explicitly declares this provider/model free.
fn catalog_declares_free(data: &AppData, provider: &str, model: &str) -> bool {
    crate::models::declared_free(&data.model_catalog, provider, model)
}

/// Whether the task's displayed cost is fully known. Persisted terminal turn events carrying
/// `costKnown` decide; older events without it count only when they report a positive cost or the
/// model is explicitly free in catalog metadata. No provider or model list is hardcoded.
fn task_cost_known(
    data: &AppData,
    task_id: &TaskId,
    provider: &str,
    model: &str,
    total_cost: f64,
) -> bool {
    let free = catalog_declares_free(data, provider, model);
    let events = data
        .store
        .as_ref()
        .and_then(|store| store.events().list_for_task(task_id).ok())
        .unwrap_or_default();
    let mut turns = 0_usize;
    for event in events
        .iter()
        .filter(|event| event.kind == "chat.turn" || event.kind == "chat.error")
    {
        turns += 1;
        let known = match event.payload.get("costKnown").and_then(Value::as_bool) {
            Some(known) => known,
            None => {
                free || event
                    .payload
                    .get("costUsd")
                    .and_then(Value::as_f64)
                    .is_some_and(|cost| cost > 0.0)
            }
        };
        if !known {
            return false;
        }
    }
    if turns > 0 {
        true
    } else {
        free || total_cost > 0.0
    }
}

/// `{ tokensIn, cacheTokens, contextTokens?, maxContextTokens?, costUsd, costKnown }` from the
/// newest measurement among `model.call`, `chat.turn` and `chat.error` (failed and cancelled turns
/// included). An event that carries no token or cache number is not a measurement; no measurement
/// gives null. Persisted idle state never carries `compacting` (a reload never shows a stale
/// compaction indicator).
fn context_of(
    events: &[Event],
    default_max_context: Option<u64>,
    model_free: bool,
) -> Option<Value> {
    let (payload, tokens_in, cache, context_tokens) = events.iter().rev().find_map(|event| {
        if event.kind != MODEL_CALL_KIND && event.kind != "chat.turn" && event.kind != "chat.error"
        {
            return None;
        }
        let payload = &event.payload;
        let tokens_in = payload
            .get("tokensIn")
            .or_else(|| payload.get("inputTokens"))
            .and_then(Value::as_u64);
        let cache = payload.get("cacheTokens").and_then(Value::as_u64);
        let context_tokens = payload
            .get("contextTokens")
            .and_then(Value::as_u64)
            .or(tokens_in);
        if tokens_in.is_none() && cache.is_none() && context_tokens.is_none() {
            return None;
        }
        Some((payload, tokens_in, cache, context_tokens))
    })?;
    let max_context_tokens = payload
        .get("maxContextTokens")
        .and_then(Value::as_u64)
        .or(default_max_context);
    let cost_usd = payload
        .get("costUsd")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let cost_known = match payload.get("costKnown").and_then(Value::as_bool) {
        Some(known) => known,
        None => model_free || cost_usd > 0.0,
    };
    let mut out = json!({
        "tokensIn": tokens_in.unwrap_or(0),
        "cacheTokens": cache.unwrap_or(0),
        "costUsd": cost_usd,
        "costKnown": cost_known,
    });
    if let Some(tokens) = context_tokens {
        out["contextTokens"] = json!(tokens);
    }
    if let Some(max_tokens) = max_context_tokens {
        out["maxContextTokens"] = json!(max_tokens);
    }
    Some(out)
}

/// Messages as the views read them. A tool-result row also names its call and the tool, found in
/// the call evidence of the assistant message that issued it. Arguments are never exposed.
fn message_rows(messages: &[Message]) -> Vec<Value> {
    let mut names = std::collections::HashMap::new();
    for evidence in messages.iter().flat_map(|m| &m.evidence) {
        if evidence.kind != EvidenceKind::ToolCall {
            continue;
        }
        let call = evidence
            .reference
            .as_deref()
            .and_then(|r| serde_json::from_str::<ada_domain::ToolCall>(r).ok());
        if let Some(call) = call {
            names.insert(
                call.id,
                crate::tools::registry_name(&call.function.name).to_owned(),
            );
        }
    }
    messages
        .iter()
        .map(|message| {
            let mut row = message_json(message);
            let result = message
                .evidence
                .iter()
                .find(|e| e.kind == EvidenceKind::ToolResult);
            if let (Some(evidence), Some(object)) = (result, row.as_object_mut())
                && let Some(id) = evidence.reference.as_deref()
            {
                object.insert("callId".into(), json!(id));
                object.insert("tool_call_id".into(), json!(id));
                object.insert("tool".into(), json!(names.get(id)));
                object.insert("status".into(), json!(evidence.tool_status()));
            }
            row
        })
        .collect()
}

fn message_json(message: &Message) -> Value {
    json!({
        "id": message.id.as_str(),
        "role": message.role.as_str(),
        "body": message.body,
        "reasoning": message.reasoning,
        "attachments": message.attachments,
        // The state this message's own controls keep (`ada.chat.context.set`); `{}` when none.
        "context": message.context,
        "createdAt": message.created_at,
        "ordinal": message.ordinal,
        "evidenceCount": message.evidence.len(),
    })
}

pub(crate) fn event_json(event: &Event) -> Value {
    json!({
        "id": event.id.get(),
        "at": event.at,
        "kind": event.kind,
        "summary": event.summary,
        "payload": event.payload,
    })
}

/// The enum values the forms offer, straight from the domain, so the views hold no copy of them.
/// Providers are the built-in ids plus any provider a stored project or task already uses.
fn choices(data: &AppData) -> Value {
    let mut providers: Vec<String> = BUILTIN_PROVIDER_IDS
        .iter()
        .map(|id| (*id).to_owned())
        .collect();
    for id in crate::providers::custom_provider_ids(&data.settings) {
        if !providers.contains(&id) {
            providers.push(id);
        }
    }
    let used = data.projects.iter().map(|p| p.provider.as_str()).chain(
        data.tasks
            .iter()
            .filter_map(|t| t.provider.as_ref().map(|p| p.as_str())),
    );
    for provider in used {
        if !providers.iter().any(|existing| existing == provider) {
            providers.push(provider.to_owned());
        }
    }
    json!({
        "goals": Goal::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        "targetKinds": TargetKind::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        "providers": providers,
        "specialistRuntimes": SpecialistRuntime::ALL.iter().filter(|v| v.as_str() != "default").map(|v| v.as_str()).collect::<Vec<_>>(),
        "specialistEfforts": SpecialistEffort::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        "permissionModes": PermissionMode::EFFECTIVE.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        // The create form starts at the stored default (General → Chat), not at the enum's.
        "permissionDefault": crate::settings::permission_default(&data.settings).as_str(),
        "limits": { "name": 200, "title": ada_domain::TASK_TITLE_MAX, "model": 200, "text": 32768 },
    })
}







