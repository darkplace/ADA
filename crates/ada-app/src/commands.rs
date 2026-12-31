//! Project and task commands: the only way the shell writes product data.
//!
//! The NSH views post these requests (`ada.project.create`, `ada.project.save`,
//! `ada.project.delete`, `ada.task.create`, `ada.task.save` and the task actions). [`run`] parses the post into one of the typed inputs
//! below, builds the domain record, validates it and writes it through `ada-store`. The TSX never
//! sees SQL and cannot name a field that is not in these structs: every input is
//! `deny_unknown_fields`, and the fields that are not editable in this milestone are not
//! deserialized at all.
//!
//! Create and edit are different commands because they own different fields. An edit loads the
//! stored record and changes only the fields listed in its input struct, so paths, folder
//! ownership, chains, analysis, state, request, result, error and counters survive exactly.
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ada_domain::{
    EventDraft, Goal, OrchestratorChoice, OrchestratorEffort, PermissionMode, Project, ProjectId,
    ProjectKind, ProviderId, SpecialistChoice, SpecialistEffort, SpecialistRuntime, TargetKind,
    Task, TaskGoal, TaskGoalStatus, TaskId, TaskState, ValidationError,
};
use ada_store::{Store, StoreError};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::task_actions;
pub use crate::task_actions::TaskRef;

pub const PROJECT_CREATE: &str = "ada.project.create";
pub const PROJECT_SAVE: &str = "ada.project.save";
pub const PROJECT_DELETE: &str = "ada.project.delete";
pub const PROJECT_REORDER: &str = "ada.project.reorder";
pub const PROJECT_IDENTITY: &str = "ada.project.identity";
pub const TASK_CREATE: &str = "ada.task.create";
pub const TASK_SAVE: &str = "ada.task.save";
pub const TASK_DELETE: &str = "ada.task.delete";
pub const TASK_CANCEL: &str = "ada.task.cancel";
pub const TASK_RETRY: &str = "ada.task.retry";
pub const TASK_EXPORT: &str = "ada.task.export";
pub const TASK_CLOSE: &str = "ada.task.close";
/// Generates (from the project Spec or the model) and saves a sectioned task plan.
pub const TASK_PLAN_GENERATE: &str = "ada.task.plan.generate";

/// Why a command did not run. `Display` is the text the form shows.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("{message}")]
    Input {
        field: &'static str,
        message: String,
    },

    #[error(transparent)]
    Keyring(#[from] ada_store::KeyringError),

    #[error("unknown request {0}")]
    UnknownRequest(String),

    /// The post was not valid JSON for the command: a missing field, an unknown field or an
    /// unknown enum value.
    #[error("invalid request: {0}")]
    Malformed(String),

    #[error(transparent)]
    Validation(#[from] ValidationError),

    #[error(transparent)]
    Store(#[from] StoreError),

    /// A rule of the command itself (folder ownership, the system clock).
    #[error("{0}")]
    Rejected(String),

    #[error("cannot create the project folder {path}: {source}")]
    Folder {
        path: PathBuf,
        source: std::io::Error,
    },

    /// The target is the app's own data, which no sandbox mounts (legacy
    /// `main.error.targetDataFolder`).
    #[error("the target cannot be the app's data folder or anything inside it")]
    TargetInDataFolder,

    /// The target does not exist, cannot be read, or is neither a file nor a folder (legacy
    /// `main.error.targetUnreadable`).
    #[error("the target cannot be read: {reason}")]
    TargetUnreadable { reason: String },

    /// A file target could not be copied into the project's `target/` folder (legacy
    /// `main.error.projectCreate`).
    #[error("the project could not be created: cannot copy {from} into {to}: {source}")]
    CopyTarget {
        from: PathBuf,
        to: PathBuf,
        source: std::io::Error,
    },

    /// The stored record is in a state the action does not apply to (cancelling a finished task).
    #[error("the {entity} is {state}, so it cannot be {action}")]
    InvalidState {
        entity: &'static str,
        state: String,
        action: &'static str,
    },

    #[error("cannot export to {path}: {source}")]
    Export {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl CommandError {
    /// The form field the failure belongs to (the TSX draft keys), when there is one.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            Self::Input { field, .. } => Some(field),
            Self::TargetInDataFolder | Self::TargetUnreadable { .. } => Some("targetPath"),
            Self::Validation(error) => validation_field(error),
            Self::Store(StoreError::Validation(error)) => validation_field(error),
            Self::Store(StoreError::NotFound {
                entity: "project", ..
            }) => Some("projectId"),
            _ => None,
        }
    }
}

/// Shared pair refusal (`pair_refusal` over the one `pair` rule), reported on the `model` field.
fn validate_pair(
    provider: &str,
    model: &str,
    catalog: &crate::models::ModelCatalog,
) -> Result<(), CommandError> {
    if let Some(refusal) = crate::providers::pair_refusal(provider, model, catalog) {
        return Err(CommandError::Input {
            field: "model",
            message: refusal.into(),
        });
    }
    Ok(())
}

fn validation_field(error: &ValidationError) -> Option<&'static str> {
    Some(match error {
        ValidationError::EmptyField { field } | ValidationError::FieldTooLong { field, .. } => {
            match *field {
                "project.name" => "name",
                "project.model" | "task.model" => "model",
                "project.target_path" => "targetPath",
                "project.brief" => "brief",
                "project.specialist_model" => "specialistModel",
                "project.local_model" => "localModel",
                "project.starter_request" => "starterRequest",
                "task.title" => "title",
                "task.request" => "request",
                "goal.objective" => "objective",
                _ => return None,
            }
        }
        ValidationError::EmptyId { entity: "provider" } => "provider",
        ValidationError::InvalidIdChars { entity: "provider" } => "provider",
        ValidationError::IdTooLong {
            entity: "provider", ..
        } => "provider",
        ValidationError::PrivateUseRequired => "privateUseAcknowledged",
        ValidationError::TargetUrl => "targetPath",
        ValidationError::UnknownValue { field, .. } | ValidationError::FieldFormat { field, .. } => {
            match *field {
                "project.icon" => "icon",
                "project.color" => "color",
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// `null`, `""` and whitespace mean "not set"; anything else must be a provider id token.
fn blank_provider<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ProviderId>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    match value.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => ProviderId::new(text)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn default_true() -> bool {
    true
}

/// A new project. `owns_folder` and `source_root` cannot come from the views (they are not
/// deserialized): the command settles `source_root` from the target (`create_project`, the legacy
/// `src/main/projects.ts:226-240`) and [`Command::parse`] settles ownership from `folder`. A view
/// may name the project's `folder` (`chooseFolder` against `useAppData`): a folder that already
/// exists is adopted and never owned, so deleting the project never removes it; one that does not
/// exist is created and owned.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCreate {
    pub name: String,
    pub goal: Goal,
    #[serde(default)]
    pub kind: ProjectKind,
    #[serde(default)]
    pub brief: String,
    #[serde(default)]
    pub target_path: String,
    #[serde(default, deserialize_with = "ada_domain::optional_target_kind")]
    pub target_kind: TargetKind,
    #[serde(skip_deserializing)]
    pub source_root: String,
    /// `None` (or blank) means `<home>/ADA-Projects/<project-slug>`, or `<data dir>/projects/<id>` when
    /// no home directory can be resolved.
    #[serde(default)]
    pub folder: Option<String>,
    /// The folder is created only when this is true, and then it must not exist yet.
    #[serde(skip_deserializing, default = "default_true")]
    pub owns_folder: bool,
    pub provider: ProviderId,
    #[serde(default)]
    pub model: String,
    /// The project's own effort. Absent takes the `orchestratorEffort` setting, the legacy
    /// `projects.adopt` default (`core.ts:272`).
    #[serde(default)]
    pub orchestrator_effort: Option<OrchestratorEffort>,
    #[serde(default)]
    pub orchestrator_chain: Vec<OrchestratorChoice>,
    #[serde(default)]
    pub orchestrator_rotate: bool,
    pub specialist_runtime: SpecialistRuntime,
    #[serde(default)]
    pub specialist_model: String,
    #[serde(default)]
    pub specialist_chain: Option<Vec<SpecialistChoice>>,
    pub specialist_effort: SpecialistEffort,
    pub specialist_rotate: bool,
    #[serde(default)]
    pub local_model: String,
    #[serde(default)]
    pub starter_request: String,
    pub private_use_acknowledged: bool,
}

/// The editable fields of an existing project.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectEdit {
    pub id: ProjectId,
    pub name: String,
    pub goal: Goal,
    pub provider: ProviderId,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub orchestrator_effort: Option<OrchestratorEffort>,
    #[serde(default)]
    pub orchestrator_chain: Option<Vec<OrchestratorChoice>>,
    #[serde(default)]
    pub orchestrator_rotate: Option<bool>,
    pub specialist_runtime: SpecialistRuntime,
    #[serde(default)]
    pub specialist_model: String,
    #[serde(default)]
    pub specialist_chain: Option<Vec<SpecialistChoice>>,
    pub specialist_effort: SpecialistEffort,
    pub specialist_rotate: bool,
    #[serde(default)]
    pub local_model: String,
    #[serde(default)]
    pub starter_request: String,
    pub private_use_acknowledged: bool,
    /// The project's target. Absent leaves it alone; `""` clears it (kind `none`). A change is
    /// settled like a create: a file or folder must be readable and never inside the app's data,
    /// a URL must be http(s), and a file is copied into `<folder>/target`.
    #[serde(default, deserialize_with = "target_kind_field")]
    pub target_kind: Option<TargetKind>,
    #[serde(default)]
    pub target_path: Option<String>,
}

/// An explicit goal to create. The turn limit is not here: it comes from the `goalMaxTurns`
/// setting, and the run counters start at zero.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalCreate {
    pub objective: String,
    /// `0` means no token budget.
    #[serde(default)]
    pub token_budget: u64,
}

/// A new task. The state is always `pending`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreate {
    pub project_id: ProjectId,
    #[serde(default)]
    pub title: String,
    pub request: String,
    #[serde(default, deserialize_with = "blank_provider")]
    pub provider: Option<ProviderId>,
    /// Blank means the project's model.
    #[serde(default)]
    pub model: String,
    /// Legacy `ask` is accepted as an alias for `safety`; absent defaults to `safety`.
    #[serde(default, deserialize_with = "permission_mode_alias")]
    pub permission_mode: PermissionMode,
    /// Required when the task is born in `auto`.
    #[serde(default)]
    pub confirm_auto: bool,
    pub in_work: bool,
    pub pinned: bool,
    pub archived: bool,
    /// Absent or `null`: the host derives an active goal from the trimmed request.
    #[serde(default)]
    pub goal: Option<GoalCreate>,
}

fn permission_mode_alias<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<PermissionMode, D::Error> {
    let value = String::deserialize(deserializer)?;
    PermissionMode::parse_effective(&value).map_err(serde::de::Error::custom)
}

fn optional_permission_mode_alias<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PermissionMode>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(text) => PermissionMode::parse_effective(&text)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// The project to delete.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRef {
    pub id: ProjectId,
}

/// The sidebar order to persist: every stored project id exactly once, in the new order.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectReorder {
    pub ids: Vec<ProjectId>,
}

/// The project whose icon and color are replaced (`""` clears each to the default).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectIdentity {
    pub id: ProjectId,
    pub icon: String,
    pub color: String,
}

/// `null` or an absent field leaves the target kind alone; `""` is the kind `none`.
fn target_kind_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TargetKind>, D::Error> {
    match Option::<String>::deserialize(deserializer)?.as_deref() {
        None => Ok(None),
        Some("") => Ok(Some(TargetKind::None)),
        Some(kind) => TargetKind::parse(kind)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// `null` and `""` clear the provider; an absent field leaves it alone (`Some(None)` versus `None`).
fn provider_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<ProviderId>>, D::Error> {
    blank_provider(deserializer).map(Some)
}

/// `null` and `"default"` clear the task's own effort (it inherits the project's); a value sets
/// it; an absent field leaves it alone (`Some(None)` versus `None`).
fn effort_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<OrchestratorEffort>>, D::Error> {
    let value = Option::<OrchestratorEffort>::deserialize(deserializer)?;
    Ok(Some(value.filter(|e| *e != OrchestratorEffort::Default)))
}

fn goal_field<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<GoalEdit>>, D::Error> {
    Option::<GoalEdit>::deserialize(deserializer).map(Some)
}

/// The goal of a task as the TaskView edits it. The counters of the run (`turnsUsed`,
/// `tokensUsed`, the audit) are not editable and survive every save.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalEdit {
    pub objective: String,
    /// `0` means no token budget.
    pub token_budget: u64,
    pub max_turns: u64,
    pub status: TaskGoalStatus,
}

/// The editable fields of an existing task. Request, state, result and error are not here. A field
/// that is absent is left as stored, so the TaskView can save only its goal; a field that is
/// present replaces the stored value.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskEdit {
    pub id: TaskId,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "provider_field")]
    pub provider: Option<Option<ProviderId>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "optional_permission_mode_alias")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub confirm_auto: bool,
    #[serde(default)]
    pub in_work: Option<bool>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    /// The agent effort of this task; `null` or `"default"` inherit the project's.
    #[serde(default, deserialize_with = "effort_field")]
    pub orchestrator_effort: Option<Option<OrchestratorEffort>>,
    /// Creates or updates the goal; `null` clears it; absent leaves it untouched.
    #[serde(default, deserialize_with = "goal_field")]
    pub goal: Option<Option<GoalEdit>>,
}

/// One parsed request.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    ProjectCreate(ProjectCreate),
    ProjectSave(ProjectEdit),
    ProjectDelete(ProjectRef),
    ProjectReorder(ProjectReorder),
    ProjectIdentity(ProjectIdentity),
    TaskCreate(TaskCreate),
    TaskSave(TaskEdit),
    TaskDelete(TaskRef),
    TaskCancel(TaskRef),
    TaskRetry(TaskRef),
    TaskExport(TaskRef),
    PipelineStart(crate::pipeline::Start),
    PipelineAdvance(crate::pipeline::Advance),
}

impl Command {
    /// Parses the data of a post named `action`.
    pub fn parse(action: &str, data: Value) -> Result<Self, CommandError> {
        fn from<T: serde::de::DeserializeOwned>(data: Value) -> Result<T, CommandError> {
            serde_json::from_value(data).map_err(|error| CommandError::Malformed(error.to_string()))
        }
        match action {
            PROJECT_CREATE => from::<ProjectCreate>(data).map(|mut input| {
                // A folder the person chose that already exists is adopted, never owned.
                if input
                    .folder
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|folder| !folder.is_empty() && Path::new(folder).is_dir())
                {
                    input.owns_folder = false;
                }
                Self::ProjectCreate(input)
            }),
            PROJECT_SAVE => from(data).map(Self::ProjectSave),
            PROJECT_DELETE => from(data).map(Self::ProjectDelete),
            PROJECT_REORDER => from(data).map(Self::ProjectReorder),
            PROJECT_IDENTITY => from(data).map(Self::ProjectIdentity),
            TASK_CREATE => from(data).map(Self::TaskCreate),
            TASK_SAVE => from(data).map(Self::TaskSave),
            TASK_DELETE => from(data).map(Self::TaskDelete),
            TASK_CANCEL => from(data).map(Self::TaskCancel),
            TASK_RETRY => from(data).map(Self::TaskRetry),
            TASK_EXPORT => from(data).map(Self::TaskExport),
            crate::pipeline::START => from(data).map(Self::PipelineStart),
            crate::pipeline::ADVANCE => from(data).map(Self::PipelineAdvance),
            other => Err(CommandError::UnknownRequest(other.to_owned())),
        }
    }
}

/// What a successful command did, as the views report it.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub action: &'static str,
    /// The project, task or provider id.
    pub id: String,
    /// The project name, task title or provider label, for the notice.
    pub label: String,
    /// The project that owns the task, for task commands.
    pub project_id: Option<String>,
    /// A folder the command created, for the notice.
    pub created_folder: Option<PathBuf>,
    /// The file the command wrote (`ada.task.export`), for the notice.
    pub path: Option<PathBuf>,
}

/// Where a command gets its id and clock; tests pass fixed ones.
pub struct Env<'a> {
    pub data_dir: &'a Path,
    pub now_ms: i64,
    pub id: String,
}

impl<'a> Env<'a> {
    pub fn live(data_dir: &'a Path) -> Result<Self, CommandError> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .ok_or_else(|| CommandError::Rejected("the system clock is before 1970".into()))?;
        Ok(Self {
            data_dir,
            now_ms,
            id: uuid::Uuid::new_v4().to_string(),
        })
    }
}

/// Parses and runs one post against the store with the live clock and a fresh uuid v4.
pub fn run(
    store: &Store,
    data_dir: &Path,
    action: &str,
    data: Value,
) -> Result<Outcome, CommandError> {
    let command = Command::parse(action, data)?;
    execute(store, &Env::live(data_dir)?, command)
}

pub fn execute(store: &Store, env: &Env<'_>, command: Command) -> Result<Outcome, CommandError> {
    match command {
        Command::ProjectCreate(input) => create_project(store, env, input),
        Command::ProjectSave(input) => save_project(store, env, input),
        Command::ProjectDelete(input) => delete_project(store, input),
        Command::ProjectReorder(input) => reorder_projects(store, input),
        Command::ProjectIdentity(input) => set_project_identity(store, env, input),
        Command::TaskCreate(input) => create_task(store, env, input),
        Command::TaskSave(input) => save_task(store, env, input),
        Command::TaskDelete(input) => task_actions::delete(store, input),
        Command::TaskCancel(input) => task_actions::cancel(store, env, input),
        Command::TaskRetry(input) => task_actions::retry(store, env, input),
        Command::TaskExport(input) => task_actions::export(store, env, input),
        Command::PipelineStart(input) => crate::pipeline::start(store, env, input),
        Command::PipelineAdvance(input) => crate::pipeline::advance(store, env, input),
    }
}

/// The longest project slug derived from a project name, in characters.
const PROJECT_SLUG_MAX: usize = 48;

/// Builds the folder-safe slug used for a new project's default folder. Lowercases the trimmed
/// name, keeps Unicode alphanumerics, collapses every other run into `-`, trims separators,
/// bounds the length and falls back to the project id when nothing usable remains.
fn project_slug(name: &str, id: &str) -> String {
    let mut slug = String::new();
    for ch in name.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_end_matches('-');
    let bounded: String = trimmed.chars().take(PROJECT_SLUG_MAX).collect();
    let bounded = bounded.trim_end_matches('-');
    if bounded.is_empty() {
        id.to_owned()
    } else {
        bounded.to_owned()
    }
}

/// Picks the folder for a project created with a blank folder: `<home>/ADA-Projects/<slug>`,
/// with a
/// deterministic `-2`, `-3`, ... suffix when the slug already exists so an existing folder is
/// never adopted or modified. Without a home it keeps the data-directory fallback.
fn default_project_folder(
    home: Option<&Path>,
    data_dir: &Path,
    id: &str,
    name: &str,
) -> PathBuf {
    let Some(home) = home.filter(|home| !home.as_os_str().is_empty()) else {
        return data_dir.join("projects").join(id);
    };
    let parent = home.join("ADA-Projects");
    let slug = project_slug(name, id);
    let candidate = parent.join(&slug);
    if !candidate.exists() {
        return candidate;
    }
    let mut suffix = 2u32;
    loop {
        let sibling = parent.join(format!("{slug}-{suffix}"));
        if !sibling.exists() {
            return sibling;
        }
        suffix += 1;
    }
}

fn create_project(
    store: &Store,
    env: &Env<'_>,
    input: ProjectCreate,
) -> Result<Outcome, CommandError> {
    create_project_in(
        store,
        env,
        input,
        crate::platform::dirs::home_dir().as_deref(),
    )
}

fn create_project_in(
    store: &Store,
    env: &Env<'_>,
    input: ProjectCreate,
    home: Option<&Path>,
) -> Result<Outcome, CommandError> {
    let id = ProjectId::new(env.id.clone())?;
    // The legacy `projects.adopt` fills a new project from Settings, effort included
    // (`core.ts:268-272`); `default` when the document does not say.
    let loaded_settings = crate::settings::load(store)?;
    let catalog = crate::models::ModelCatalog::for_store(store);
    let default_effort = loaded_settings
        .doc
        .get("orchestratorEffort")
        .and_then(Value::as_str)
        .and_then(|effort| OrchestratorEffort::parse(effort).ok())
        .unwrap_or(OrchestratorEffort::Default);
    if !input.orchestrator_chain.is_empty() {
        let chain_value = serde_json::to_value(&input.orchestrator_chain)
            .map_err(|error| CommandError::Malformed(error.to_string()))?;
        crate::workspace::validate_chain_in(
            "orchestratorChain",
            &chain_value,
            Some(&loaded_settings.doc),
            Some(&catalog),
        )?;
    }
    if let Some(chain) = input
        .specialist_chain
        .as_ref()
        .filter(|chain| !chain.is_empty())
    {
        let chain_value = serde_json::to_value(chain)
            .map_err(|error| CommandError::Malformed(error.to_string()))?;
        crate::workspace::validate_chain_in(
            "specialistChain",
            &chain_value,
            Some(&loaded_settings.doc),
            Some(&catalog),
        )?;
    }
    let (specialist_runtime, specialist_model, specialist_effort) =
        if let Some(primary) = input.specialist_chain.as_ref().and_then(|chain| chain.first()) {
            (
                primary.runtime,
                primary.model.trim().to_owned(),
                primary.effort.unwrap_or(input.specialist_effort),
            )
        } else {
            (
                input.specialist_runtime,
                input.specialist_model.trim().to_owned(),
                input.specialist_effort,
            )
        };
    let specialist_chain = input.specialist_chain.unwrap_or_default();
    let (provider, model, orchestrator_effort) =
        if let Some(primary) = input.orchestrator_chain.first() {
            (
                if primary.runtime.is_some() {
                    input.provider
                } else {
                    primary.provider.clone()
                },
                primary.model.trim().to_owned(),
                primary
                    .effort
                    .or(input.orchestrator_effort)
                    .unwrap_or(default_effort),
            )
        } else {
            (
                input.provider,
                input.model.trim().to_owned(),
                input.orchestrator_effort.unwrap_or(default_effort),
            )
        };
    validate_pair(provider.as_str(), &model, &catalog)?;
    let folder = match input.folder.as_deref().map(str::trim) {
        None | Some("") => default_project_folder(home, env.data_dir, id.as_str(), &input.name),
        Some(custom) => PathBuf::from(custom),
    };
    if !folder.is_absolute() {
        return Err(CommandError::Rejected(format!(
            "the project folder {} must be an absolute path",
            folder.display()
        )));
    }
    let target_path = input.target_path.trim().to_owned();
    let kind = match input.kind {
        ProjectKind::Legacy if !target_path.is_empty() => ProjectKind::Reverse,
        kind => kind,
    };
    if input.kind == ProjectKind::Reverse
        && (target_path.is_empty() || input.target_kind == TargetKind::None)
    {
        return Err(CommandError::Input {
            field: "targetPath",
            message: "Choose a target.".into(),
        });
    }
    // New projects go to the end of the persisted sidebar order.
    let sort_order = store
        .projects()
        .list()?
        .iter()
        .map(|existing| existing.sort_order)
        .max()
        .map_or(0, |max| max.saturating_add(1));
    let mut project = Project {
        id,
        name: input.name.trim().to_owned(),
        kind,
        brief: input.brief.trim().to_owned(),
        goal: if kind.is_app() { Goal::Create } else { input.goal },
        target_path: if kind.is_app() { String::new() } else { target_path },
        target_kind: if kind.is_app() { TargetKind::None } else { input.target_kind },
        machine_family: None,
        // Settled below from the target; a blank value is valid, so the form is checked first.
        source_root: String::new(),
        folder: folder.display().to_string(),
        owns_folder: input.owns_folder,
        provider,
        model,
        orchestrator_effort,
        orchestrator_chain: input.orchestrator_chain,
        orchestrator_rotate: input.orchestrator_rotate,
        specialist_effort,
        specialist_model,
        specialist_runtime,
        specialist_chain,
        specialist_rotate: input.specialist_rotate,
        local_model: input.local_model.trim().to_owned(),
        starter_request: input.starter_request.trim().to_owned(),
        analysis: None,
        private_use_acknowledged: input.private_use_acknowledged,
        sort_order,
        icon: String::new(),
        color: String::new(),
        created_at: env.now_ms,
        updated_at: env.now_ms,
    };
    // The record's own rules (name, goal, consent, URL) before the target is touched, the legacy
    // order (`src/main/projects.ts:193-221`).
    project.validate()?;
    // What the project's tasks read, settled from the target before anything is written
    // (`src/main/projects.ts:213-240`). A target inside the app's data or one that cannot be
    // read is refused here, so a rejected form leaves no folder behind (R1.7).
    let source = settle_target(env, &mut project, &folder)?;
    project.validate()?;
    let created_folder = if project.owns_folder {
        // The folder is claimed for the project (a later delete may remove it), so an existing
        // path is never adopted.
        if folder.exists() {
            return Err(CommandError::Rejected(format!(
                "the project folder {} already exists; ADA only owns folders it creates",
                folder.display()
            )));
        }
        std::fs::create_dir_all(&folder).map_err(|source| CommandError::Folder {
            path: folder.clone(),
            source,
        })?;
        Some(folder.clone())
    } else {
        None
    };
    // A file target is copied into `<folder>/target`, which its tasks mount read-only; a copy or a
    // record that fails keeps nothing the command created (`src/main/projects.ts:231-297`).
    let mut created_target: Option<PathBuf> = None;
    let mut created_parent: Option<PathBuf> = None;
    let mut copied: Option<PathBuf> = None;
    let prepared = (|| -> Result<(), CommandError> {
        if let TargetSource::File(file) = &source {
            let target_dir = folder.join("target");
            let existed = target_dir.exists();
            if !folder.exists() {
                created_parent = Some(folder.clone());
            }
            std::fs::create_dir_all(&target_dir).map_err(|source| CommandError::Folder {
                path: target_dir.clone(),
                source,
            })?;
            if !existed {
                created_target = Some(target_dir.clone());
            }
            let name = file.file_name().ok_or_else(|| CommandError::TargetUnreadable {
                reason: format!("{} has no file name", file.display()),
            })?;
            let to = target_dir.join(name);
            std::fs::copy(file, &to).map_err(|source| CommandError::CopyTarget {
                from: file.clone(),
                to: to.clone(),
                source,
            })?;
            copied = Some(to);
        }
        Ok(())
    })();
    if let Err(error) = prepared {
        discard(
            created_folder.as_deref(),
            created_parent.as_deref(),
            created_target.as_deref(),
            copied.as_deref(),
        );
        return Err(error);
    }
    if let Err(error) = store.projects().insert(&project) {
        discard(
            created_folder.as_deref(),
            created_parent.as_deref(),
            created_target.as_deref(),
            copied.as_deref(),
        );
        return Err(error.into());
    }
    Ok(Outcome {
        action: PROJECT_CREATE,
        id: project.id.to_string(),
        label: project.name,
        project_id: None,
        created_folder,
        path: None,
    })
}

/// Settles what a project's tasks read from its posted target: the source, the detected kind (a
/// console header, a folder's own kind), the machine family and the source root. Shared by create
/// and by an edit that changes the target.
fn settle_target(
    env: &Env<'_>,
    project: &mut Project,
    folder: &Path,
) -> Result<TargetSource, CommandError> {
    let source = target_source(env, project.target_kind, &project.target_path, folder)?;
    let (detected, family) = match &source {
        TargetSource::File(path) => crate::target::file_kind(path).map_err(|source| {
            CommandError::TargetUnreadable { reason: source.to_string() }
        })?,
        TargetSource::Folder(path) if project.target_kind == TargetKind::Folder => {
            (crate::target::folder_kind(path), None)
        }
        _ => (project.target_kind, None),
    };
    if detected == TargetKind::Console
        || matches!(project.target_kind, TargetKind::File | TargetKind::Folder)
    {
        project.target_kind = detected;
    }
    project.machine_family = family.or_else(|| {
        crate::target::family_of(project.target_kind, Path::new(&project.target_path), project.goal)
    });
    project.source_root = match &source {
        TargetSource::Folder(path) => path.display().to_string(),
        TargetSource::Url => String::new(),
        TargetSource::File(_) => folder.join("target").display().to_string(),
    };
    Ok(source)
}

/// Applies the `targetKind`/`targetPath` of an edit with the rules of a create. Nothing changes
/// when neither is posted or the result equals what is stored.
fn edit_target(
    env: &Env<'_>,
    project: &mut Project,
    kind: Option<TargetKind>,
    path: Option<String>,
) -> Result<(), CommandError> {
    if kind.is_none() && path.is_none() {
        return Ok(());
    }
    let new_kind = kind.unwrap_or(project.target_kind);
    let mut new_path = path
        .map(|path| path.trim().to_owned())
        .unwrap_or_else(|| project.target_path.clone());
    if new_kind == TargetKind::None {
        new_path.clear();
    }
    if new_kind == project.target_kind && new_path == project.target_path {
        return Ok(());
    }
    let input = |message: &str| CommandError::Input {
        field: "targetPath",
        message: message.into(),
    };
    if project.kind.is_app() {
        return Err(input("An app project has no target to change."));
    }
    if new_kind != TargetKind::None && new_path.is_empty() {
        return Err(input("Choose a target."));
    }
    if project.kind == ProjectKind::Reverse && new_kind == TargetKind::None {
        return Err(input("Choose a target."));
    }
    if project.kind == ProjectKind::Legacy && !new_path.is_empty() {
        project.kind = ProjectKind::Reverse;
    }
    let previous = (
        project.target_kind,
        std::mem::replace(&mut project.target_path, new_path),
    );
    project.target_kind = new_kind;
    let settled = (|| {
        project.validate()?;
        let folder = PathBuf::from(&project.folder);
        if !folder.is_absolute() {
            return Err(CommandError::Rejected(format!(
                "the project folder {} must be an absolute path",
                folder.display()
            )));
        }
        settle_target(env, project, &folder).map(|source| (source, folder))
    })();
    let (source, folder) = match settled {
        Ok(settled) => settled,
        Err(error) => {
            // A refused edit leaves the stored target exactly as it was.
            project.target_kind = previous.0;
            project.target_path = previous.1;
            return Err(error);
        }
    };
    if let TargetSource::File(file) = source {
        let target_dir = folder.join("target");
        std::fs::create_dir_all(&target_dir).map_err(|source| CommandError::Folder {
            path: target_dir.clone(),
            source,
        })?;
        let name = file.file_name().ok_or_else(|| CommandError::TargetUnreadable {
            reason: format!("{} has no file name", file.display()),
        })?;
        let to = target_dir.join(name);
        let same = to.canonicalize().ok().zip(file.canonicalize().ok()).is_some_and(|(a, b)| a == b);
        if !same {
            std::fs::copy(&file, &to).map_err(|source| CommandError::CopyTarget {
                from: file.clone(),
                to: to.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

/// Where a project's tasks read their source, settled from the posted target (the legacy
/// `src/main/projects.ts:226-240`).
enum TargetSource {
    /// A folder read in place; `TargetKind::None` is the project's own folder.
    Folder(PathBuf),
    /// A URL: there is nothing on disk to mount.
    Url,
    /// A file copied into the project's `target/` folder.
    File(PathBuf),
}

/// Reads the target the way `detectTarget` did before the project exists: it must be a readable
/// file or folder, and never the app's own data (`src/main/projects.ts:214-221`).
fn target_source(
    env: &Env<'_>,
    kind: TargetKind,
    target_path: &str,
    folder: &Path,
) -> Result<TargetSource, CommandError> {
    match kind {
        TargetKind::None => Ok(TargetSource::Folder(folder.to_path_buf())),
        TargetKind::Url => Ok(TargetSource::Url),
        _ => {
            let path = Path::new(target_path);
            let metadata =
                std::fs::metadata(path).map_err(|source| CommandError::TargetUnreadable {
                    reason: source.to_string(),
                })?;
            if metadata.is_dir() {
                // Readable, not just present: a folder target is listed by its tasks.
                std::fs::read_dir(path).map_err(|source| CommandError::TargetUnreadable {
                    reason: source.to_string(),
                })?;
                refuse_data_dir(env, path)?;
                Ok(TargetSource::Folder(path.to_path_buf()))
            } else if metadata.is_file() {
                refuse_data_dir(env, path)?;
                Ok(TargetSource::File(path.to_path_buf()))
            } else {
                Err(CommandError::TargetUnreadable {
                    reason: format!("{} is neither a file nor a folder", path.display()),
                })
            }
        }
    }
}

/// The app's data folder and everything inside it is never a target (legacy
/// `main.error.targetDataFolder`). Both sides are resolved first, so a symlink cannot smuggle the
/// data folder in as a target.
fn refuse_data_dir(env: &Env<'_>, target: &Path) -> Result<(), CommandError> {
    let target = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
    let data = env
        .data_dir
        .canonicalize()
        .unwrap_or_else(|_| env.data_dir.to_path_buf());
    if target.starts_with(&data) {
        return Err(CommandError::TargetInDataFolder);
    }
    Ok(())
}

/// Removes only what the failed command created: the owned folder when there is one, else the
/// copied file, the `target/` folder this run made and a folder it had to create for it (the
/// legacy `removeTree(folder)`).
fn discard(
    folder: Option<&Path>,
    created_parent: Option<&Path>,
    target_dir: Option<&Path>,
    copied: Option<&Path>,
) {
    if let Some(folder) = folder {
        let _ = std::fs::remove_dir_all(folder);
        return;
    }
    if let Some(copied) = copied {
        let _ = std::fs::remove_file(copied);
    }
    if let Some(target_dir) = target_dir {
        let _ = std::fs::remove_dir_all(target_dir);
    }
    if let Some(parent) = created_parent {
        // Non-recursive on purpose: only a folder this run created and left empty goes away.
        let _ = std::fs::remove_dir(parent);
    }
}

pub(crate) fn load_project(store: &Store, id: &ProjectId) -> Result<Project, CommandError> {
    store.projects().get(id)?.ok_or_else(|| {
        CommandError::Store(StoreError::NotFound {
            entity: "project",
            id: id.to_string(),
        })
    })
}

fn save_project(store: &Store, env: &Env<'_>, input: ProjectEdit) -> Result<Outcome, CommandError> {
    let mut project = load_project(store, &input.id)?;
    let loaded_settings = crate::settings::load(store)?;
    let catalog = crate::models::ModelCatalog::for_store(store);
    project.name = input.name.trim().to_owned();
    if !project.kind.is_app() {
        project.goal = input.goal;
    }
    let new_model = input.model.trim().to_owned();
    match input.orchestrator_chain {
        Some(chain) if !chain.is_empty() => {
            let chain_value = serde_json::to_value(&chain)
                .map_err(|error| CommandError::Malformed(error.to_string()))?;
            crate::workspace::validate_chain_in(
                "orchestratorChain",
                &chain_value,
                Some(&loaded_settings.doc),
                Some(&catalog),
            )?;
            let primary = &chain[0];
            project.provider = if primary.runtime.is_some() {
                input.provider.clone()
            } else {
                primary.provider.clone()
            };
            project.model = primary.model.trim().to_owned();
            project.orchestrator_effort = primary
                .effort
                .or(input.orchestrator_effort)
                .unwrap_or(project.orchestrator_effort);
            project.orchestrator_chain = chain;
        }
        Some(_) => {
            project.orchestrator_chain.clear();
            project.provider = input.provider.clone();
            project.model = new_model;
            if let Some(effort) = input.orchestrator_effort {
                project.orchestrator_effort = effort;
            }
        }
        None => {
            let changed_primary = input.provider != project.provider
                || new_model != project.model
                || input
                    .orchestrator_effort
                    .is_some_and(|effort| effort != project.orchestrator_effort);
            project.provider = input.provider.clone();
            project.model = new_model;
            if let Some(effort) = input.orchestrator_effort {
                project.orchestrator_effort = effort;
            }
            if changed_primary && let Some(head) = project.orchestrator_chain.first_mut() {
                head.provider = project.provider.clone();
                head.model = project.model.clone();
                if let Some(effort) = input.orchestrator_effort {
                    head.effort = Some(effort);
                }
            }
        }
    }
    validate_pair(project.provider.as_str(), &project.model, &catalog)?;
    if let Some(rotate) = input.orchestrator_rotate {
        project.orchestrator_rotate = rotate;
    }
    let previous_runtime = project.specialist_runtime;
    let previous_model = project.specialist_model.clone();
    let previous_effort = project.specialist_effort;
    let new_runtime = input.specialist_runtime;
    let new_model = input.specialist_model.trim().to_owned();
    match input.specialist_chain {
        Some(chain) if !chain.is_empty() => {
            let chain_value = serde_json::to_value(&chain)
                .map_err(|error| CommandError::Malformed(error.to_string()))?;
            crate::workspace::validate_chain_in(
                "specialistChain",
                &chain_value,
                Some(&loaded_settings.doc),
                Some(&catalog),
            )?;
            let primary = &chain[0];
            project.specialist_runtime = primary.runtime;
            project.specialist_model = primary.model.trim().to_owned();
            project.specialist_effort = primary.effort.unwrap_or(input.specialist_effort);
            project.specialist_chain = chain;
        }
        Some(_) => {
            project.specialist_chain.clear();
            project.specialist_runtime = new_runtime;
            project.specialist_model = new_model;
            project.specialist_effort = input.specialist_effort;
        }
        None => {
            project.specialist_runtime = new_runtime;
            project.specialist_model = new_model;
            project.specialist_effort = input.specialist_effort;
            let changed_primary = new_runtime != previous_runtime
                || project.specialist_model != previous_model
                || input.specialist_effort != previous_effort;
            if changed_primary && let Some(head) = project.specialist_chain.first_mut() {
                head.runtime = project.specialist_runtime;
                head.model = project.specialist_model.clone();
                head.effort = Some(project.specialist_effort);
            }
        }
    }
    project.specialist_rotate = input.specialist_rotate;
    project.local_model = input.local_model.trim().to_owned();
    project.starter_request = input.starter_request.trim().to_owned();
    project.private_use_acknowledged = input.private_use_acknowledged;
    edit_target(env, &mut project, input.target_kind, input.target_path)?;
    project.updated_at = env.now_ms.max(project.created_at);
    let saved = store.projects().update(&project)?;
    Ok(Outcome {
        action: PROJECT_SAVE,
        id: saved.id.to_string(),
        label: saved.name,
        project_id: None,
        created_folder: None,
        path: None,
    })
}

/// Persists the exact project set in the posted order (`sort_order = 0..n-1`). Duplicates,
/// unknown ids or missing projects are rejected and the stored order is left untouched.
fn reorder_projects(store: &Store, input: ProjectReorder) -> Result<Outcome, CommandError> {
    let stored = store.projects().list()?;
    let known: std::collections::BTreeSet<&str> =
        stored.iter().map(|project| project.id.as_str()).collect();
    let mut seen = std::collections::BTreeSet::new();
    for id in &input.ids {
        if !known.contains(id.as_str()) {
            return Err(CommandError::Rejected(format!(
                "unknown project {id} in the reorder"
            )));
        }
        if !seen.insert(id.as_str()) {
            return Err(CommandError::Rejected(format!(
                "project {id} appears more than once in the reorder"
            )));
        }
    }
    if seen.len() != known.len() {
        let missing: Vec<&str> = stored
            .iter()
            .map(|project| project.id.as_str())
            .filter(|id| !seen.contains(id))
            .collect();
        return Err(CommandError::Rejected(format!(
            "the reorder must list every project; missing {}",
            missing.join(", ")
        )));
    }
    store.projects().reorder(&input.ids)?;
    let order = input
        .ids
        .iter()
        .map(ProjectId::as_str)
        .collect::<Vec<_>>()
        .join(",");
    Ok(Outcome {
        action: PROJECT_REORDER,
        id: order,
        label: format!("{} reordered", plural(input.ids.len(), "project")),
        project_id: None,
        created_folder: None,
        path: None,
    })
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// Replaces one project's icon and tint, validating both against the domain allowlists and
/// moving `updated_at` forward without touching `sort_order` or `created_at`.
fn set_project_identity(
    store: &Store,
    env: &Env<'_>,
    input: ProjectIdentity,
) -> Result<Outcome, CommandError> {
    let mut project = load_project(store, &input.id)?;
    ada_domain::validate_project_icon(&input.icon)?;
    ada_domain::validate_project_color(&input.color)?;
    project.icon = input.icon;
    project.color = input.color;
    project.updated_at = env.now_ms.max(project.created_at);
    let saved = store.projects().update(&project)?;
    Ok(Outcome {
        action: PROJECT_IDENTITY,
        id: saved.id.to_string(),
        label: saved.name,
        project_id: None,
        created_folder: None,
        path: None,
    })
}

/// Removes the project with its tasks, messages and events (the store's foreign keys cascade).
/// A project with a live task is refused and nothing is deleted. The project folder is never
/// touched, even when ADA created it.
fn delete_project(store: &Store, input: ProjectRef) -> Result<Outcome, CommandError> {
    let project = load_project(store, &input.id)?;
    let live = store
        .tasks()
        .list_for_project(&project.id)?
        .into_iter()
        .filter(|task| {
            matches!(
                task.state,
                TaskState::Pending | TaskState::Running | TaskState::Waiting
            )
        })
        .count();
    if live > 0 {
        return Err(CommandError::Rejected(format!(
            "the project {} has {live} running or pending {}; cancel or finish {} first",
            project.name,
            if live == 1 { "task" } else { "tasks" },
            if live == 1 { "it" } else { "them" },
        )));
    }
    if !store.projects().delete(&project.id)? {
        // Gone between the read and the delete: the same answer as an unknown id.
        return Err(CommandError::Store(StoreError::NotFound {
            entity: "project",
            id: project.id.to_string(),
        }));
    }
    Ok(Outcome {
        action: PROJECT_DELETE,
        id: project.id.to_string(),
        label: project.name,
        project_id: None,
        created_folder: None,
        path: None,
    })
}

/// The goal a task is born with: active, the posted budget, the `goalMaxTurns` setting as the turn
/// limit and every counter at zero. A blank objective is refused.
fn new_goal(store: &Store, env: &Env<'_>, input: GoalCreate) -> Result<TaskGoal, CommandError> {
    let objective = input.objective.trim().to_owned();
    if objective.is_empty() {
        return Err(CommandError::Input {
            field: "objective",
            message: "the goal needs an objective".into(),
        });
    }
    let settings = crate::settings::load(store)?;
    let max_turns = settings
        .doc
        .get("goalMaxTurns")
        .and_then(Value::as_u64)
        .unwrap_or(20);
    // The switch that lets an audited goal open its next turn (`goalAutoContinue`).
    let auto_continue = settings
        .doc
        .get("goalAutoContinue")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Ok(TaskGoal {
        id: format!("goal-{}", env.id),
        objective,
        status: TaskGoalStatus::Active,
        token_budget: input.token_budget,
        baseline_tokens: 0,
        tokens_used: 0,
        turns_used: 0,
        max_turns,
        fail_streak: 0,
        status_reason: String::new(),
        auto_continue,
        paused_for_permission: false,
        created_at: env.now_ms,
        updated_at: env.now_ms,
        last_audit: None,
    })
}

pub(crate) fn append_goal_event(
    store: &Store,
    task_id: &TaskId,
    at: i64,
    kind: &str,
    goal: &TaskGoal,
) -> Result<(), CommandError> {
    store.events().append(&EventDraft {
        task_id: task_id.clone(),
        at,
        kind: kind.to_owned(),
        summary: goal.objective.clone(),
        payload: serde_json::json!({ "goal": goal }),
    })?;
    Ok(())
}

fn create_task(store: &Store, env: &Env<'_>, input: TaskCreate) -> Result<Outcome, CommandError> {
    if input.permission_mode.effective() == PermissionMode::Auto && !input.confirm_auto {
        return Err(CommandError::Rejected(
            "Auto requires explicit confirmAuto: true".into(),
        ));
    }
    let project = load_project(store, &input.project_id)?;
    let task = prepare_task(store, env, &project, input)?;
    store.tasks().insert(&task)?;
    if let Some(goal) = &task.goal {
        append_goal_event(store, &task.id, env.now_ms, "goal.set", goal)?;
    }
    let folder = project.folder.trim();
    if !folder.is_empty() {
        let _ = crate::task_plan::seed_from_spec(store, &task.id, Path::new(folder));
    }
    Ok(task_outcome(&task))
}

pub(crate) fn prepare_task(
    store: &Store,
    env: &Env<'_>,
    project: &Project,
    input: TaskCreate,
) -> Result<Task, CommandError> {
    let request = input.request.trim().to_owned();
    let goal = match input.goal {
        Some(goal) => Some(new_goal(store, env, goal)?),
        // A blank request has no goal to derive; the task validation reports the request field.
        None if request.is_empty() => None,
        None => Some(new_goal(
            store,
            env,
            GoalCreate {
                objective: request.clone(),
                token_budget: 0,
            },
        )?),
    };
    let model = input.model.trim().to_owned();
    let resolved_provider = input
        .provider
        .as_ref()
        .map(|provider| provider.as_str())
        .unwrap_or(project.provider.as_str());
    let catalog = crate::models::ModelCatalog::for_store(store);
    validate_pair(resolved_provider, &model, &catalog)?;
    let mut task = Task {
        id: TaskId::new(env.id.clone())?,
        project_id: project.id.clone(),
        title: input.title.trim().to_owned(),
        request,
        state: TaskState::Pending,
        source_root: project.source_root.clone(),
        model,
        provider: input.provider,
        orchestrator_effort: None,
        permission_mode: input.permission_mode.effective(),
        target_kind: None,
        target_path: String::new(),
        goal,
        in_work: input.in_work,
        pinned: input.pinned,
        archived: input.archived,
        permission_grants: Vec::new(),
        result: String::new(),
        error: String::new(),
        created_at: env.now_ms,
        updated_at: env.now_ms,
        tokens_in: 0,
        tokens_out: 0,
        cost_usd: 0.0,
        specialist_cost_usd: 0.0,
        owner: None,
    };
    if task.title.is_empty() {
        task.title = task.effective_title();
    }
    task.validate()?;
    Ok(task)
}

fn task_outcome(task: &Task) -> Outcome {
    Outcome {
        action: TASK_CREATE,
        id: task.id.to_string(),
        label: task.effective_title(),
        project_id: Some(task.project_id.to_string()),
        created_folder: None,
        path: None,
    }
}

fn goal_matches_edit(goal: &TaskGoal, objective: &str, edit: &GoalEdit) -> bool {
    goal.objective == objective
        && goal.token_budget == edit.token_budget
        && goal.max_turns == edit.max_turns
        && goal.status == edit.status
}

/// The goal after an edit. An existing goal keeps its id, run counters, audit and start time; a new
/// one counts tokens from what the task has already used.
fn apply_goal(task: &Task, env: &Env<'_>, edit: GoalEdit) -> TaskGoal {
    let objective = edit.objective.trim().to_owned();
    match &task.goal {
        Some(current) => {
            let mut goal = current.clone();
            if goal.status != edit.status {
                goal.status_reason.clear();
            }
            goal.objective = objective;
            goal.token_budget = edit.token_budget;
            goal.max_turns = edit.max_turns;
            goal.status = edit.status;
            goal.updated_at = env.now_ms.max(goal.created_at);
            goal
        }
        None => TaskGoal {
            id: format!("goal-{}", env.id),
            objective,
            status: edit.status,
            token_budget: edit.token_budget,
            baseline_tokens: task.tokens_in.saturating_add(task.tokens_out),
            tokens_used: 0,
            turns_used: 0,
            max_turns: edit.max_turns,
            fail_streak: 0,
            status_reason: String::new(),
            auto_continue: true,
            paused_for_permission: false,
            created_at: env.now_ms,
            updated_at: env.now_ms,
            last_audit: None,
        },
    }
}

fn save_task(store: &Store, env: &Env<'_>, input: TaskEdit) -> Result<Outcome, CommandError> {
    let mut task = store.tasks().get(&input.id)?.ok_or_else(|| {
        CommandError::Store(StoreError::NotFound {
            entity: "task",
            id: input.id.to_string(),
        })
    })?;
    let next_mode = input.permission_mode.map(PermissionMode::effective);
    if next_mode == Some(PermissionMode::Auto)
        && task.permission_mode.effective() != PermissionMode::Auto
        && !input.confirm_auto
    {
        return Err(CommandError::Rejected(
            "Auto requires explicit confirmAuto: true".into(),
        ));
    }
    if let Some(title) = input.title.as_deref().map(str::trim) {
        // The form is prefilled with the title the table shows (`effective_title`: whitespace
        // collapsed, an empty title replaced by the request). Saving that text back unchanged must
        // not rewrite the stored title.
        let unchanged = title == task.title.trim() || title == task.effective_title();
        if !unchanged {
            task.title = title.to_owned();
            if task.title.is_empty() {
                task.title = task.effective_title();
            }
        }
    }
    let catalog = crate::models::ModelCatalog::for_store(store);
    let project = store.projects().get(&task.project_id)?;
    let provider_changed = match &input.provider {
        Some(next) => next != &task.provider,
        None => false,
    };
    if let Some(provider) = &input.provider {
        task.provider = provider.clone();
    }
    let project_provider = project
        .as_ref()
        .map(|project| project.provider.as_str())
        .unwrap_or("");
    let resolved_provider = task
        .provider
        .as_ref()
        .map(|provider| provider.as_str())
        .filter(|provider| !provider.trim().is_empty())
        .unwrap_or(project_provider);
    let explicit_model = input
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty());
    if let Some(model) = explicit_model {
        validate_pair(resolved_provider, model, &catalog)?;
        task.model = model.to_owned();
    } else if input.model.is_some() || provider_changed {
        task.model.clear();
    } else if input.provider.is_some()
        && !task.model.trim().is_empty()
        && !crate::pair::model_compatible(resolved_provider, &task.model, &catalog)
    {
        task.model.clear();
    }
    if let Some(mode) = next_mode {
        task.permission_mode = mode;
    }
    if let Some(effort) = input.orchestrator_effort {
        task.orchestrator_effort = effort;
    }
    if let Some(value) = input.in_work {
        task.in_work = value;
    }
    if let Some(value) = input.pinned {
        task.pinned = value;
    }
    if let Some(value) = input.archived {
        task.archived = value;
    }
    enum GoalChange {
        Set(TaskGoal),
        Updated(TaskGoal),
        Cleared(TaskGoal),
    }
    let goal_change = match input.goal {
        None => None,
        Some(None) => match task.goal.clone() {
            Some(previous) => {
                task.goal = None;
                Some(GoalChange::Cleared(previous))
            }
            None => None,
        },
        Some(Some(edit)) => {
            let objective = edit.objective.trim().to_owned();
            match &task.goal {
                Some(current) if goal_matches_edit(current, &objective, &edit) => None,
                Some(_) => {
                    let next = apply_goal(&task, env, edit);
                    task.goal = Some(next.clone());
                    Some(GoalChange::Updated(next))
                }
                None => {
                    let next = apply_goal(&task, env, edit);
                    task.goal = Some(next.clone());
                    Some(GoalChange::Set(next))
                }
            }
        }
    };
    task.updated_at = env.now_ms.max(task.created_at);
    let saved = store.tasks().update(&task)?;
    let goal_changed = match &goal_change {
        Some(GoalChange::Set(goal)) => {
            append_goal_event(store, &saved.id, env.now_ms, "goal.set", goal)?;
            true
        }
        Some(GoalChange::Updated(goal)) => {
            append_goal_event(store, &saved.id, env.now_ms, "goal.updated", goal)?;
            true
        }
        Some(GoalChange::Cleared(goal)) => {
            append_goal_event(store, &saved.id, env.now_ms, "goal.cleared", goal)?;
            false
        }
        None => false,
    };
    if goal_changed && !crate::task_plan::has_plan(store, &saved.id) {
        if let Ok(Some(project)) = store.projects().get(&saved.project_id) {
            let folder = project.folder.trim();
            if !folder.is_empty() {
                let _ = crate::task_plan::seed_from_spec(store, &saved.id, Path::new(folder));
            }
        }
    }
    Ok(Outcome {
        action: TASK_SAVE,
        id: saved.id.to_string(),
        label: saved.effective_title(),
        project_id: Some(saved.project_id.to_string()),
        created_folder: None,
        path: None,
    })
}

