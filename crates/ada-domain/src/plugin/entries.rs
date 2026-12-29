//! Entry types of the plugin manifest. Each one validates its own fields and names them in the
//! error, so the installer can say which part of `plugin.json` is wrong.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::project::{Goal, TargetKind};
use crate::str_enum::str_enum;
use crate::text::{check_len, require_text};

use super::{
    check_count, check_min_items, check_plugin_body_path, check_plugin_file,
};

str_enum!(PluginSurface, "plugin_surface", {
    Orchestrator => "orchestrator",
    Specialist => "specialist",
    Cli => "cli",
});

str_enum!(TransportKind, "transport_kind", {
    Stdio => "stdio",
});

/// The MCP server a plugin ships: a command and its arguments, run on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginTransport {
    #[serde(rename = "type")]
    pub kind: TransportKind,
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

impl PluginTransport {
    pub fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.command, "plugin.transport.command", 500)?;
        check_args(&self.args, "plugin.transport.args")?;
        Ok(())
    }
}

fn check_args(args: &[String], field: &'static str) -> Result<(), ValidationError> {
    check_count(field, args.len(), 50)?;
    for arg in args {
        check_len(arg, field, 500)?;
    }
    Ok(())
}

/// What the plugin declares it may use. Declarative only: the host does not sandbox the process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginCapabilities {
    #[serde(default, skip_serializing_if = "PluginFilesystem::is_empty")]
    pub filesystem: PluginFilesystem,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

impl PluginCapabilities {
    pub fn is_empty(&self) -> bool {
        self.filesystem.is_empty()
            && self.network.is_empty()
            && self.env.is_empty()
            && self.secrets.is_empty()
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        self.filesystem.validate()?;
        check_texts(&self.network, "plugin.capabilities.network", 500)?;
        check_count("plugin.capabilities.network", self.network.len(), 100)?;
        check_count("plugin.capabilities.env", self.env.len(), 100)?;
        for name in &self.env {
            check_len(name, "plugin.capabilities.env", 100)?;
            if !is_env_name(name) {
                return Err(ValidationError::FieldFormat {
                    field: "plugin.capabilities.env",
                    rule: "an environment variable name",
                });
            }
        }
        check_texts(&self.secrets, "plugin.capabilities.secrets", 200)?;
        check_count("plugin.capabilities.secrets", self.secrets.len(), 100)?;
        Ok(())
    }
}

fn check_texts(
    values: &[String],
    field: &'static str,
    max_chars: usize,
) -> Result<(), ValidationError> {
    for value in values {
        check_len(value, field, max_chars)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginFilesystem {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
}

impl PluginFilesystem {
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.write.is_empty()
    }

    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_texts(&self.read, "plugin.capabilities.filesystem.read", 1000)?;
        check_count("plugin.capabilities.filesystem.read", self.read.len(), 100)?;
        check_texts(&self.write, "plugin.capabilities.filesystem.write", 1000)?;
        check_count("plugin.capabilities.filesystem.write", self.write.len(), 100)?;
        Ok(())
    }
}

/// Host variables whose names look like credentials or sensitive material. `capabilities.env`
/// may declare them, but the runtime never copies their host values into a plugin process.
pub fn is_sensitive_env_name(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "CERT",
        "PRIVATE",
        "AUTH",
        "COOKIE",
        "SESSION",
    ]
    .iter()
    .any(|pattern| upper.contains(pattern))
}

/// Environment variable grammar shared by capabilities and secret settings.
pub(crate) fn is_env_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Manifest metadata only; `tools/list` from the server is authoritative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl PluginTool {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.name, "plugin.tools.name", 120)?;
        if let Some(description) = &self.description {
            check_len(description, "plugin.tools.description", 2000)?;
        }
        Ok(())
    }
}

str_enum!(PromptKind, "prompt_kind", {
    Template => "template",
    Goal => "goal",
    Hint => "hint",
    Report => "report",
    Instructions => "instructions",
});

/// A prompt-pack entry: a Markdown file beside the manifest and the goal/target it serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptEntry {
    pub file: String,
    pub kind: PromptKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub goal: GoalFilter,
    #[serde(default, rename = "targetKind")]
    pub target: TargetFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl PromptEntry {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_plugin_file(&self.file, "plugin.prompts.file", Some("md"))?;
        if let Some(name) = &self.name {
            require_text(name, "plugin.prompts.name", 120)?;
        }
        if let Some(description) = &self.description {
            check_len(description, "plugin.prompts.description", 500)?;
        }
        Ok(())
    }
}

/// A goal or the literal `"any"`. Absent means `any`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GoalFilter {
    #[default]
    Any,
    Goal(Goal),
}

impl Serialize for GoalFilter {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Any => "any",
            Self::Goal(goal) => goal.as_str(),
        })
    }
}

impl<'de> Deserialize<'de> for GoalFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as Deserialize>::deserialize(deserializer)?;
        if value == "any" {
            return Ok(Self::Any);
        }
        Goal::parse(&value).map(Self::Goal).map_err(serde::de::Error::custom)
    }
}

/// A target kind or the literal `"any"`. Absent means `any`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetFilter {
    #[default]
    Any,
    Kind(TargetKind),
}

impl Serialize for TargetFilter {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Any => "any",
            Self::Kind(kind) => kind.as_str(),
        })
    }
}

impl<'de> Deserialize<'de> for TargetFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as Deserialize>::deserialize(deserializer)?;
        if value == "any" {
            return Ok(Self::Any);
        }
        TargetKind::parse(&value)
            .map(Self::Kind)
            .map_err(serde::de::Error::custom)
    }
}

/// Files the orchestrator is told about, beside the plugin's live tool list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginAddendum {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl PluginAddendum {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        for (field, value) in [
            ("plugin.addendum.file", &self.file),
            ("plugin.addendum.folder", &self.folder),
            ("plugin.addendum.url", &self.url),
        ] {
            if let Some(value) = value {
                check_plugin_file(value, field, Some("md"))?;
            }
        }
        Ok(())
    }
}

str_enum!(HookEvent, "hook_event", {
    TaskStart => "task.start",
    TaskEnd => "task.end",
    DelegationBefore => "delegation.before",
    DelegationAfter => "delegation.after",
    PatchBefore => "patch.before",
    PatchAfter => "patch.after",
    ToolBefore => "tool.before",
    ToolAfter => "tool.after",
});

/// A lifecycle hook: an executable that reads JSON on stdin and answers on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HookEntry {
    pub event: HookEvent,
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default)]
    pub blocking: bool,
    #[serde(default = "default_hook_timeout")]
    pub timeout_ms: u32,
}

fn default_hook_timeout() -> u32 {
    5_000
}

impl HookEntry {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.command, "plugin.hooks.command", 500)?;
        check_args(&self.args, "plugin.hooks.args")?;
        if !(100..=60_000).contains(&self.timeout_ms) {
            return Err(ValidationError::OutOfRange {
                field: "plugin.hooks.timeoutMs",
                min: 100,
                max: 60_000,
                got: i64::from(self.timeout_ms),
            });
        }
        Ok(())
    }
}

str_enum!(PanelIcon, "panel_icon", {
    Plug => "plug",
    Shield => "shield",
    Bug => "bug",
    Globe => "globe",
    File => "file",
    Key => "key",
    Code => "code",
    Target => "target",
    Fingerprint => "fingerprint",
    Flask => "flask",
    Brain => "brain",
    Activity => "activity",
    Scroll => "scroll",
    Monitor => "monitor",
});

str_enum!(PanelTone, "panel_tone", {
    Primary => "primary",
    Success => "success",
    Warning => "warning",
    Violet => "violet",
    Rose => "rose",
});

/// The HTML panel a plugin ships. The entry is resolved inside the installed folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PanelEntry {
    pub entry: String,
    pub title: String,
    #[serde(default = "default_panel_icon")]
    pub icon: PanelIcon,
    #[serde(default = "default_panel_tone")]
    pub tone: PanelTone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_file: Option<String>,
}

fn default_panel_icon() -> PanelIcon {
    PanelIcon::Plug
}

fn default_panel_tone() -> PanelTone {
    PanelTone::Violet
}

impl PanelEntry {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_plugin_file(&self.entry, "plugin.panel.entry", None)?;
        let html = self
            .entry
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"));
        if !html {
            return Err(ValidationError::FieldFormat {
                field: "plugin.panel.entry",
                rule: "a relative path ending in .html or .htm",
            });
        }
        require_text(&self.title, "plugin.panel.title", 120)?;
        if let Some(icon_file) = &self.icon_file {
            check_plugin_file(icon_file, "plugin.panel.iconFile", None)?;
            let image = icon_file
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("png"));
            if !image {
                return Err(ValidationError::FieldFormat {
                    field: "plugin.panel.iconFile",
                    rule: "a relative path ending in .svg or .png",
                });
            }
        }
        Ok(())
    }
}

/// The optional local HTTP configuration server a plugin starts on demand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerEntry {
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

impl ServerEntry {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.command, "plugin.server.command", 500)?;
        check_args(&self.args, "plugin.server.args")?;
        Ok(())
    }
}

/// The plugin's own translations, one JSON object of flat keys per language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct I18n {
    #[serde(default = "default_language")]
    pub default: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub locales: BTreeMap<String, String>,
}

fn default_language() -> String {
    "en".to_owned()
}

impl I18n {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        if !is_language(&self.default) {
            return Err(ValidationError::FieldFormat {
                field: "plugin.i18n.default",
                rule: "a language code such as en or es",
            });
        }
        for (language, file) in &self.locales {
            if !is_language(language) {
                return Err(ValidationError::FieldFormat {
                    field: "plugin.i18n.locales",
                    rule: "a language code such as en or es",
                });
            }
            check_plugin_file(file, "plugin.i18n.locales", Some("json"))?;
        }
        Ok(())
    }
}

fn is_language(value: &str) -> bool {
    let bytes = value.as_bytes();
    match bytes {
        [a, b] => a.is_ascii_lowercase() && b.is_ascii_lowercase(),
        [a, b, b'-', c, d] => {
            a.is_ascii_lowercase()
                && b.is_ascii_lowercase()
                && c.is_ascii_uppercase()
                && d.is_ascii_uppercase()
        }
        _ => false,
    }
}

/// The GitHub release feed a plugin can update itself from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginUpdate {
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

impl PluginUpdate {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.repo, "plugin.update.repo", 200)?;
        let valid = self.repo.split_once('/').is_some_and(|(owner, name)| {
            !owner.is_empty()
                && !name.is_empty()
                && !name.contains('/')
                && owner.bytes().all(is_repo_char)
                && name.bytes().all(is_repo_char)
        });
        if !valid {
            return Err(ValidationError::FieldFormat {
                field: "plugin.update.repo",
                rule: "owner/repository",
            });
        }
        if let Some(asset) = &self.asset {
            require_text(asset, "plugin.update.asset", 200)?;
        }
        Ok(())
    }
}

fn is_repo_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
}

str_enum!(PluginSettingType, "plugin_setting_type", {
    Text => "text",
    Secret => "secret",
    Boolean => "boolean",
    Number => "number",
    Select => "select",
    Textarea => "textarea",
});

/// A scalar setting value: the only JSON values a typed setting may hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Boolean(bool),
    Number(f64),
    Text(String),
}

impl SettingValue {
    /// Reads a scalar JSON value; an array, an object or null is not a setting value.
    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::Bool(value) => Some(Self::Boolean(*value)),
            serde_json::Value::Number(value) => value.as_f64().filter(|v| v.is_finite()).map(Self::Number),
            serde_json::Value::String(value) => Some(Self::Text(value.clone())),
            _ => None,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Boolean(value) => serde_json::Value::Bool(*value),
            Self::Number(value) => serde_json::Number::from_f64(*value)
                .map_or(serde_json::Value::Null, serde_json::Value::Number),
            Self::Text(value) => serde_json::Value::String(value.clone()),
        }
    }
}

/// One typed setting the app renders in the plugin card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSetting {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: PluginSettingType,
    #[serde(default = "default_group")]
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<SettingValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PluginSettingOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

fn default_group() -> String {
    "general".to_owned()
}

impl PluginSetting {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.id, "plugin.settings.id", 64)?;
        let mut bytes = self.id.bytes();
        let valid_id = bytes
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && bytes.all(|byte| {
                byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
            });
        if !valid_id {
            return Err(ValidationError::FieldFormat {
                field: "plugin.settings.id",
                rule: "[a-z][a-zA-Z0-9_-]{0,63}",
            });
        }
        require_text(&self.label, "plugin.settings.label", 120)?;
        check_len(&self.group, "plugin.settings.group", 40)?;
        if let Some(description) = &self.description {
            check_len(description, "plugin.settings.description", 500)?;
        }
        if let Some(env) = &self.env {
            check_len(env, "plugin.settings.env", 100)?;
            if !is_env_name(env) {
                return Err(ValidationError::FieldFormat {
                    field: "plugin.settings.env",
                    rule: "an environment variable name",
                });
            }
        }
        check_count("plugin.settings.options", self.options.len(), 50)?;
        for option in &self.options {
            option.validate()?;
        }
        for (field, value) in [("plugin.settings.min", self.min), ("plugin.settings.max", self.max)] {
            if value.is_some_and(|value| !value.is_finite()) {
                return Err(ValidationError::NonFinite { field });
            }
        }
        Ok(())
    }

    /// The environment variable a secret travels in: `env`, or the id upper-cased (legacy).
    pub fn secret_env(&self) -> String {
        self.env
            .clone()
            .unwrap_or_else(|| self.id.to_uppercase().replace('-', "_"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSettingOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<PluginSettingWhen>,
}

impl PluginSettingOption {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.value, "plugin.settings.options.value", 200)?;
        require_text(&self.label, "plugin.settings.options.label", 120)?;
        if let Some(when) = &self.when {
            check_len(&when.field, "plugin.settings.options.when.field", 64)?;
            check_len(&when.equals, "plugin.settings.options.when.equals", 200)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSettingWhen {
    pub field: String,
    pub equals: String,
}

/// A plugin-owned Settings page: title, description and the groups it owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSettingsPage {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub groups: Vec<String>,
    #[serde(default)]
    pub own_panel: bool,
}

impl PluginSettingsPage {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.title, "plugin.settingsPage.title", 80)?;
        if let Some(description) = &self.description {
            check_len(description, "plugin.settingsPage.description", 500)?;
        }
        check_min_items("plugin.settingsPage.groups", self.groups.len(), 1)?;
        check_count("plugin.settingsPage.groups", self.groups.len(), 20)?;
        for group in &self.groups {
            require_text(group, "plugin.settingsPage.groups", 40)?;
        }
        Ok(())
    }
}

/// The plugin's own prepare/release tools and the config file they leave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginSetup {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file: Option<String>,
    #[serde(default)]
    pub own_panel: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl PluginSetup {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.tool, "plugin.setup.tool", 120)?;
        if let Some(stop_tool) = &self.stop_tool {
            require_text(stop_tool, "plugin.setup.stopTool", 120)?;
        }
        if let Some(config_file) = &self.config_file {
            check_plugin_body_path(config_file, "plugin.setup.configFile")?;
        }
        if let Some(label) = &self.label {
            check_len(label, "plugin.setup.label", 160)?;
        }
        if let Some(description) = &self.description {
            check_len(description, "plugin.setup.description", 500)?;
        }
        Ok(())
    }
}

/// A program or container a plugin starts on demand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginService {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_project: Option<String>,
}

impl PluginService {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        check_len(&self.id, "plugin.services.id", 64)?;
        let mut bytes = self.id.bytes();
        let valid_id = bytes
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && bytes.all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
            });
        if !valid_id {
            return Err(ValidationError::FieldFormat {
                field: "plugin.services.id",
                rule: "[a-z][a-z0-9_-]{0,63}",
            });
        }
        require_text(&self.label, "plugin.services.label", 120)?;
        for (field, value, max) in [
            ("plugin.services.process", &self.process, 300),
            ("plugin.services.container", &self.container, 200),
            ("plugin.services.composeProject", &self.compose_project, 200),
        ] {
            if let Some(value) = value {
                require_text(value, field, max)?;
            }
        }
        if self.process.is_none() && self.container.is_none() && self.compose_project.is_none() {
            return Err(ValidationError::FieldFormat {
                field: "plugin.services",
                rule: "needs a process, a container or a compose project",
            });
        }
        Ok(())
    }
}

/// One prompt rule a boolean setting adds to the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginPromptPolicy {
    pub setting: String,
    pub when: bool,
    pub text: String,
}

impl PluginPromptPolicy {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.setting, "plugin.promptPolicy.setting", 80)?;
        require_text(&self.text, "plugin.promptPolicy.text", 2000)?;
        Ok(())
    }
}

/// An OpenAI-compatible endpoint the plugin presets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginProviderAdapter {
    pub label: String,
    pub base_url: String,
    pub models: Vec<String>,
}

impl PluginProviderAdapter {
    pub(super) fn validate(&self) -> Result<(), ValidationError> {
        require_text(&self.label, "plugin.provider.label", 120)?;
        require_text(&self.base_url, "plugin.provider.baseUrl", 1000)?;
        check_min_items("plugin.provider.models", self.models.len(), 1)?;
        check_count("plugin.provider.models", self.models.len(), 200)?;
        for model in &self.models {
            require_text(model, "plugin.provider.models", 200)?;
        }
        Ok(())
    }
}
