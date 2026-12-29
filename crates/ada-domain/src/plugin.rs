//! The plugin manifest (`plugin.json`) and its rules, ported from `src/shared/plugins.ts`.
//!
//! The manifest is the whole contract between a plugin and the host: the transport of its MCP
//! server, the surfaces it plugs into, the capabilities it declares, its panel, its typed settings,
//! its prompts, hooks and services. Every object is strict (`deny_unknown_fields`): a manifest with
//! a field the host does not know is rejected instead of half-honoured.
//!
//! Cotas, from the legacy schema (`src/shared/plugins.ts:279-350` and the entry schemas above it):
//!
//! | Field | Rule |
//! | --- | --- |
//! | `schemaVersion` | exactly `1` |
//! | `id` | [`PluginId`]: `[a-z0-9][a-z0-9._-]{2,63}` |
//! | `name` | 1..=120 non-blank characters |
//! | `version` | semver `\d+\.\d+\.\d+(-pre)?(+build)?` |
//! | `apiVersion` | exactly `"1"` |
//! | `kind` | one of [`PluginKind::ALL`], and each kind needs its content |
//! | `transport` | `stdio`, command 1..=500, at most 50 args of 500 |
//! | `surfaces` | 1..=3, default `["orchestrator"]` |
//! | `capabilities` | at most 100 entries per list |
//! | `tools` / `prompts` / `hooks` / `settings` / `promptPolicy` / `services` | 200 / 500 / 50 / 100 / 50 / 20 |
//! | `panel`, `server`, `setup`, `provider`, `i18n`, `update`, `settingsPage` | their entry rules |
//! | `boosts` / `targets` | at most 12 / 20 |
//! | `checksum` | `sha256:<64 lowercase hex>` |
//! | `minAppVersion` | at most 40 characters and never newer than the running app |
//!
//! Two rules the legacy declares and does not apply are applied here: `kind` must carry its
//! content, and `minAppVersion` above the app is refused ([`Plugin::validate_for_app`]). The app
//! version is a parameter: this crate does not know which binary loaded it.

use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::id::PluginId;
use crate::str_enum::str_enum;
use crate::text::{check_len, require_text};

mod entries;

pub use entries::{
    GoalFilter, HookEntry, HookEvent, I18n, PanelEntry, PanelIcon, PanelTone, PluginAddendum,
    PluginCapabilities, PluginFilesystem, PluginPromptPolicy, PluginProviderAdapter, PluginService,
    PluginSetting, PluginSettingOption, PluginSettingType, PluginSettingWhen, PluginSetup,
    PluginSettingsPage, PluginSurface, PluginTool, PluginTransport, PluginUpdate, PromptEntry,
    PromptKind, ServerEntry, SettingValue, TargetFilter, TransportKind, is_sensitive_env_name,
};

str_enum!(PluginKind, "plugin_kind", {
    Mcp => "mcp",
    PromptPack => "prompt-pack",
    Hooks => "hooks",
    Panel => "panel",
    Provider => "provider",
});

/// Upper bounds used by [`Plugin::validate`] and by the UI that renders a manifest.
pub const MAX_NAME: usize = 120;
pub const MAX_DESCRIPTION: usize = 1_000;
pub const MAX_TOOLS: usize = 200;
pub const MAX_PROMPTS: usize = 500;
pub const MAX_HOOKS: usize = 50;
pub const MAX_SETTINGS: usize = 100;
pub const MAX_PROMPT_POLICY: usize = 50;
pub const MAX_SERVICES: usize = 20;
pub const MAX_SURFACES: usize = 3;
pub const MAX_BOOSTS: usize = 12;
pub const MAX_TARGETS: usize = 20;
pub const MAX_MIN_APP_VERSION: usize = 40;
/// Length of the hexadecimal half of a `sha256:` checksum.
pub const CHECKSUM_HEX_LEN: usize = 64;

/// A plugin manifest (`plugin.json`). The `enabled` flag and the install digest live in the store's
/// lock file, not in the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plugin {
    pub schema_version: u32,
    pub id: PluginId,
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub kind: PluginKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<PluginTransport>,
    #[serde(default = "default_surfaces")]
    pub surfaces: Vec<PluginSurface>,
    #[serde(default, skip_serializing_if = "PluginCapabilities::is_empty")]
    pub capabilities: PluginCapabilities,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<PluginTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<PromptEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addendum: Option<PluginAddendum>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<HookEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<PanelEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i18n: Option<I18n>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<PluginUpdate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<PluginSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_page: Option<PluginSettingsPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<PluginSetup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<PluginService>,
    #[serde(default = "default_true")]
    pub default_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_policy: Vec<PluginPromptPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<PluginProviderAdapter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boosts: Vec<crate::project::Goal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<crate::project::TargetKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_app_version: Option<String>,
}

fn default_surfaces() -> Vec<PluginSurface> {
    vec![PluginSurface::Orchestrator]
}

fn default_true() -> bool {
    true
}

impl Plugin {
    /// The file name a plugin folder carries its manifest in.
    pub const MANIFEST_FILE: &'static str = "plugin.json";

    /// Structural validation, without comparing `minAppVersion` to a running app.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.schema_version != 1 {
            return Err(ValidationError::ManifestSchema {
                got: u64::from(self.schema_version),
            });
        }
        PluginId::new(self.id.as_str())?;
        require_text(&self.name, "plugin.name", MAX_NAME)?;
        if !is_semver(&self.version) {
            return Err(ValidationError::PluginVersion {
                version: self.version.clone(),
            });
        }
        if self.api_version != "1" {
            return Err(ValidationError::ApiVersion {
                got: self.api_version.clone(),
            });
        }
        if let Some(description) = &self.description {
            check_len(description, "plugin.description", MAX_DESCRIPTION)?;
        }
        if let Some(transport) = &self.transport {
            transport.validate()?;
        }
        if self.surfaces.is_empty() {
            return Err(ValidationError::TooFewItems {
                field: "plugin.surfaces",
                len: 0,
                min: 1,
            });
        }
        check_count("plugin.surfaces", self.surfaces.len(), MAX_SURFACES)?;
        self.capabilities.validate()?;
        check_count("plugin.tools", self.tools.len(), MAX_TOOLS)?;
        for tool in &self.tools {
            tool.validate()?;
        }
        check_count("plugin.prompts", self.prompts.len(), MAX_PROMPTS)?;
        for prompt in &self.prompts {
            prompt.validate()?;
        }
        if let Some(addendum) = &self.addendum {
            addendum.validate()?;
        }
        check_count("plugin.hooks", self.hooks.len(), MAX_HOOKS)?;
        for hook in &self.hooks {
            hook.validate()?;
        }
        if let Some(panel) = &self.panel {
            panel.validate()?;
        }
        if let Some(server) = &self.server {
            server.validate()?;
        }
        if let Some(i18n) = &self.i18n {
            i18n.validate()?;
        }
        if let Some(update) = &self.update {
            update.validate()?;
        }
        check_count("plugin.settings", self.settings.len(), MAX_SETTINGS)?;
        for setting in &self.settings {
            setting.validate()?;
        }
        if let Some(page) = &self.settings_page {
            page.validate()?;
        }
        if let Some(setup) = &self.setup {
            setup.validate()?;
        }
        check_count("plugin.services", self.services.len(), MAX_SERVICES)?;
        for service in &self.services {
            service.validate()?;
        }
        check_count(
            "plugin.promptPolicy",
            self.prompt_policy.len(),
            MAX_PROMPT_POLICY,
        )?;
        for policy in &self.prompt_policy {
            policy.validate()?;
        }
        if let Some(provider) = &self.provider {
            provider.validate()?;
        }
        check_count("plugin.boosts", self.boosts.len(), MAX_BOOSTS)?;
        check_count("plugin.targets", self.targets.len(), MAX_TARGETS)?;
        if let Some(skill) = &self.skill {
            check_plugin_body_path(skill, "plugin.skill")?;
        }
        if let Some(checksum) = &self.checksum {
            check_checksum(checksum)?;
        }
        if let Some(min) = &self.min_app_version {
            check_len(min, "plugin.minAppVersion", MAX_MIN_APP_VERSION)?;
            if !is_semver(min) {
                return Err(ValidationError::FieldFormat {
                    field: "plugin.minAppVersion",
                    rule: "semver",
                });
            }
        }
        self.validate_kind_content()
    }

    /// Structural validation plus the `minAppVersion` comparison against `app_version`.
    ///
    /// The app version is a parameter because this crate is framework- and binary-free; the store
    /// passes its own `CARGO_PKG_VERSION`.
    pub fn validate_for_app(&self, app_version: &str) -> Result<(), ValidationError> {
        self.validate()?;
        self.check_min_app_version(app_version)
    }

    /// Refuses a plugin that asks for a newer app than the one running.
    pub fn check_min_app_version(&self, app_version: &str) -> Result<(), ValidationError> {
        let Some(required) = &self.min_app_version else {
            return Ok(());
        };
        let Some(app) = parse_version(app_version) else {
            // An app version that is not semver cannot prove the requirement; do not invent one.
            return Ok(());
        };
        let Some(wanted) = parse_version(required) else {
            return Err(ValidationError::FieldFormat {
                field: "plugin.minAppVersion",
                rule: "semver",
            });
        };
        if wanted > app {
            return Err(ValidationError::MinAppVersion {
                required: required.clone(),
                app: app_version.to_owned(),
            });
        }
        Ok(())
    }

    /// Each kind must carry the content that makes it useful (legacy `superRefine`).
    fn validate_kind_content(&self) -> Result<(), ValidationError> {
        let needs = match self.kind {
            PluginKind::Mcp => ("transport", self.transport.is_none()),
            PluginKind::PromptPack => ("prompts", self.prompts.is_empty()),
            PluginKind::Hooks => ("hooks", self.hooks.is_empty()),
            PluginKind::Panel => ("panel", self.panel.is_none()),
            PluginKind::Provider => ("provider", self.provider.is_none()),
        };
        if needs.1 {
            return Err(ValidationError::KindNeeds {
                kind: self.kind.as_str(),
                field: needs.0,
            });
        }
        Ok(())
    }
}

pub(crate) fn check_count(
    field: &'static str,
    len: usize,
    max: usize,
) -> Result<(), ValidationError> {
    if len > max {
        return Err(ValidationError::TooManyItems { field, len, max });
    }
    Ok(())
}

pub(crate) fn check_min_items(
    field: &'static str,
    len: usize,
    min: usize,
) -> Result<(), ValidationError> {
    if len < min {
        return Err(ValidationError::TooFewItems { field, len, min });
    }
    Ok(())
}

/// `sha256:<64 lowercase hex>`.
fn check_checksum(value: &str) -> Result<(), ValidationError> {
    let valid = value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == CHECKSUM_HEX_LEN
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    });
    if !valid {
        return Err(ValidationError::PluginChecksum {
            value: value.to_owned(),
        });
    }
    Ok(())
}

/// A path inside the plugin folder: relative, no `..` segment, at most 500 characters and, when
/// `extension` is given, ending in it (case-insensitive).
pub(crate) fn check_plugin_file(
    value: &str,
    field: &'static str,
    extension: Option<&str>,
) -> Result<(), ValidationError> {
    check_len(value, field, 500)?;
    let relative = !value.is_empty()
        && !value.starts_with('/')
        && !value.starts_with('\\')
        && !value.split(['/', '\\']).any(|segment| segment == "..")
        && !value.contains('\0');
    if !relative {
        return Err(ValidationError::PluginPath { field });
    }
    if let Some(extension) = extension {
        let matches_extension = value
            .rsplit_once('.')
            .is_some_and(|(_, actual)| actual.eq_ignore_ascii_case(extension));
        if !matches_extension {
            return Err(ValidationError::FieldFormat {
                field,
                rule: "relative path with that extension",
            });
        }
    }
    Ok(())
}

/// A relative path whose characters are the legacy allowlist: it starts with an alphanumeric and
/// continues with alphanumerics, `.`, `_`, `/` or `-`.
pub(crate) fn check_plugin_body_path(
    value: &str,
    field: &'static str,
) -> Result<(), ValidationError> {
    check_len(value, field, 200)?;
    if !is_plugin_body_path(value) {
        return Err(ValidationError::FieldFormat {
            field,
            rule: "A-Za-z0-9 first, then A-Za-z0-9._/-",
        });
    }
    Ok(())
}

fn is_plugin_body_path(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if value.split('/').any(|segment| segment == "..") {
        return false;
    }
    bytes.all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'/' | b'-')
    })
}

/// Legacy plugin `version`: `^\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?$`.
pub fn is_semver(value: &str) -> bool {
    parse_version(value).is_some()
}

/// A parsed semver: numeric core plus an optional pre-release. Build metadata does not order.
/// Ordering is semver: `1.10.0` is newer than `1.9.0`, and a pre-release sorts below its release.
/// The registry uses it to pick a `latest` version without a second parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Option<String>,
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self.core.cmp(&other.core) {
            Ordering::Equal => {}
            other => return other,
        }
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(left), Some(right)) => compare_prerelease(left, right),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut left = left.split('.');
    let mut right = right.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Parses the legacy grammar: `digits.digits.digits`, then optionally `-pre` and/or `+build`.
pub fn parse_version(value: &str) -> Option<Version> {
    let (without_build, _build) = match value.split_once('+') {
        Some((head, tail)) => {
            if tail.is_empty() || !tail.chars().all(is_version_char) {
                return None;
            }
            (head, Some(tail))
        }
        None => (value, None),
    };
    let (core, pre) = match without_build.split_once('-') {
        Some((head, tail)) => {
            if tail.is_empty() || !tail.chars().all(is_version_char) {
                return None;
            }
            (head, Some(tail.to_owned()))
        }
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let mut numbers = [0u64; 3];
    for (slot, part) in numbers.iter_mut().zip([major, minor, patch]) {
        if !is_digits(part) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    Some(Version {
        core: numbers,
        pre,
    })
}

fn is_version_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '-'
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c.is_ascii_digit())
}

