//! Framework-free domain types for ADA.
//!
//! This crate does not read the filesystem, open a database, or use the network.
//! [`crate::Project::validate`] and the other `validate` methods are the gate
//! the store calls before it writes.
//! [`Command`] and [`DomainEvent`] are the in-process bus. They are not the
//! SQLite [`Event`] row.

#![forbid(unsafe_code)]

mod choice;
mod command;
mod domain_event;
mod error;
mod event;
mod evidence;
mod example;
mod goal;
mod id;
mod message;
mod patch;
mod plugin;
mod project;
mod provider;
mod str_enum;
mod task;
mod text;
mod unknown;

pub use choice::{
    CodexSource, Engine, OrchestratorChoice, OrchestratorEffort, ProjectAnalysis, SpecialistChoice,
    SpecialistEffort, SpecialistRuntime,
};
pub use command::Command;
pub use domain_event::DomainEvent;
pub use error::ValidationError;
pub use event::{Event, EventDraft};
pub use evidence::{Evidence, EvidenceKind};
pub use example::{EXAMPLE_KINDS, EXAMPLE_SECTIONS, EXAMPLE_STATUSES, ExampleAsset};
pub use goal::{TaskGoal, TaskGoalAudit, TaskGoalStatus};
pub use id::{
    EventId, ExampleId, MAX_ID_LEN, MessageId, PatchId, PluginId, ProjectId, ProviderId, TaskId,
    UnknownId,
};
pub use message::{
    Attachment, MAX_ATTACHMENT_SIZE, MAX_CONTEXT_BYTES, MAX_DISPLAY_CHARS, Message, MessageRole,
    ToolCall, ToolFunction, validate_context,
};
pub use patch::{
    MAX_PATCH_FILES, MAX_PATCH_PATH, Patch, PatchFile, PatchState, PatchStatus, check_path,
};
pub use plugin::{
    CHECKSUM_HEX_LEN, GoalFilter, HookEntry, HookEvent, I18n, MAX_BOOSTS, MAX_DESCRIPTION,
    MAX_HOOKS, MAX_MIN_APP_VERSION, MAX_NAME, MAX_PROMPTS, MAX_PROMPT_POLICY, MAX_SERVICES,
    MAX_SETTINGS, MAX_SURFACES, MAX_TARGETS, MAX_TOOLS, PanelEntry, PanelIcon, PanelTone, Plugin,
    PluginAddendum, PluginCapabilities, PluginFilesystem, PluginKind, PluginPromptPolicy,
    PluginProviderAdapter, PluginService, PluginSetting, PluginSettingOption, PluginSettingType,
    PluginSettingWhen, PluginSetup, PluginSettingsPage, PluginSurface, PluginTool, PluginTransport,
    PluginUpdate, PromptEntry, PromptKind, ServerEntry, SettingValue, TargetFilter, TransportKind,
    Version, is_semver, is_sensitive_env_name, parse_version,
};
pub use project::{
    Goal, MachineFamily, PROJECT_COLORS, PROJECT_EMOJI_MAX_CHARS, PROJECT_GLYPHS, Project,
    ProjectKind, TargetKind, optional_target_kind, validate_project_color, validate_project_icon,
};
pub use provider::{BUILTIN_PROVIDER_IDS, Provider, ProviderKind};
pub use task::{PermissionMode, TASK_TITLE_MAX, Task, TaskState};
pub use unknown::{Unknown, UnknownSeverity};

