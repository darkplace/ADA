//! Per-plugin configuration: the non-secret values in the settings row `plugin.config.<id>`, the
//! secrets in the OS keyring under `plugin.<id>.<field>`, and the typed view the plugin card shows.
//!
//! The stored shape is the legacy `StoredPluginConfig` (`src/main/plugins/config.ts`):
//!
//! ```json
//! { "values": { "threads": 4 },
//!   "disabledPrompts": ["com.example.lab:goals/report.md"],
//!   "customPrompt": "",
//!   "grants": { "secrets": true } }
//! ```
//!
//! * Values are validated against the manifest's `settings` entries: a number setting only takes a
//!   JSON number, a boolean only a boolean, text/textarea/select only a string, and a `secret`
//!   field never travels here. A write truncates text to 20 000 characters, as the legacy did.
//! * A secret is stored by field id; clearing it deletes the keyring slot. Nothing in this module
//!   logs or returns a stored secret except the four-character hint the legacy UI shows.
//! * A corrupt or foreign settings row reads as an empty configuration instead of failing the
//!   plugin: the next save rewrites it. A database or keyring failure is returned.
//! * Saving does not restart the runtime: the supervisor is a later phase, and this API is what it
//!   will call. The caller closes the plugin's process after a successful save.

use std::collections::BTreeMap;

use ada_domain::{Plugin, PluginId, PluginSetting, PluginSettingType};
use ada_store::{KEYRING_SERVICE, Keyring, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Prefix of the settings row that holds one plugin's configuration.
pub const CONFIG_PREFIX: &str = "plugin.config.";
/// A text value or the custom prompt longer than this is truncated on write.
pub const MAX_TEXT_CHARS: usize = 20_000;
/// How many prompt toggles the configuration keeps.
pub const MAX_DISABLED_PROMPTS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginConfig {
    /// Non-secret values by setting id. Only JSON scalars are kept.
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
    #[serde(default)]
    pub disabled_prompts: Vec<String>,
    #[serde(default)]
    pub custom_prompt: String,
    /// Capability grants; `secrets` is allowed unless it is set to `false`.
    #[serde(default)]
    pub grants: BTreeMap<String, bool>,
}

impl PluginConfig {
    /// Whether the plugin may read its keyring secrets into the process environment.
    pub fn secrets_granted(&self) -> bool {
        self.grants.get("secrets").copied().unwrap_or(true)
    }
}

/// What the plugin card shows for one secret: whether it is set and the legacy four-character hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretState {
    pub set: bool,
    pub hint: String,
}

impl SecretState {
    fn unset() -> Self {
        Self {
            set: false,
            hint: String::new(),
        }
    }
}

/// The configuration view: typed values with their defaults applied, secret status, prompt toggles
/// and grants. The legacy `PluginConfigView`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfigView {
    pub values: BTreeMap<String, Value>,
    pub secrets: BTreeMap<String, SecretState>,
    pub disabled_prompts: Vec<String>,
    pub custom_prompt: String,
    pub grants: BTreeMap<String, bool>,
}

/// A partial save, the legacy `saveConfig` payload. Absent fields keep their stored value.
///
/// Deserializable as it travels from a panel (`plugin.panel.config`), with the camelCase names the
/// legacy `savePluginConfig` payload used; unknown fields are ignored, as the legacy cast was.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfigPatch {
    pub values: BTreeMap<String, Value>,
    /// `Some(value)` sets a secret, `None` (or an empty/blank string) deletes it.
    pub secrets: BTreeMap<String, Option<String>>,
    pub disabled_prompts: Option<Vec<String>>,
    pub custom_prompt: Option<String>,
    pub grants: BTreeMap<String, bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginConfigError {
    #[error(transparent)]
    Store(#[from] ada_store::StoreError),
    #[error(transparent)]
    Keyring(#[from] ada_store::KeyringError),
    #[error("the OS keyring is not available; the secret was not saved")]
    KeyringUnavailable,
}

/// Settings row for a plugin: `plugin.config.<id>`.
pub fn config_key(id: &PluginId) -> String {
    format!("{CONFIG_PREFIX}{id}")
}

/// Keyring account for one secret setting: `plugin.<id>.<field>`.
pub fn secret_account(id: &PluginId, field: &str) -> String {
    format!("plugin.{id}.{field}")
}

/// Reads the configuration, tolerating a missing, unparsable or foreign row.
pub fn read_config(store: &Store, id: &PluginId) -> Result<PluginConfig, ada_store::StoreError> {
    let Some(raw) = store.settings().get(&config_key(id))? else {
        return Ok(PluginConfig::default());
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return Ok(PluginConfig::default());
    };
    Ok(from_json(&map))
}

/// Writes the configuration, sanitizing it first. `updated_at` is epoch milliseconds.
pub fn write_config(
    store: &Store,
    id: &PluginId,
    config: &PluginConfig,
    updated_at: i64,
) -> Result<(), ada_store::StoreError> {
    let clean = sanitized(config);
    let text = serde_json::to_string(&clean)?;
    store.settings().set(&config_key(id), &text, updated_at)
}

fn from_json(map: &Map<String, Value>) -> PluginConfig {
    let values = map
        .get("values")
        .and_then(Value::as_object)
        .map(|values| {
            values
                .iter()
                .filter_map(|(key, value)| {
                    scalar(value).map(|value| (key.clone(), value))
                })
                .collect()
        })
        .unwrap_or_default();
    let disabled_prompts = map
        .get("disabledPrompts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_DISABLED_PROMPTS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let custom_prompt = map
        .get("customPrompt")
        .and_then(Value::as_str)
        .map(|text| truncate(text, MAX_TEXT_CHARS))
        .unwrap_or_default();
    let grants = map
        .get("grants")
        .and_then(Value::as_object)
        .map(|grants| {
            grants
                .iter()
                .filter_map(|(key, value)| value.as_bool().map(|value| (key.clone(), value)))
                .collect()
        })
        .unwrap_or_default();
    PluginConfig {
        values,
        disabled_prompts,
        custom_prompt,
        grants,
    }
}

/// A scalar JSON value with long text truncated; arrays, objects and null are not settings.
fn scalar(value: &Value) -> Option<Value> {
    match value {
        Value::Bool(_) => Some(value.clone()),
        Value::Number(number) => number.as_f64().filter(|v| v.is_finite()).map(|_| value.clone()),
        Value::String(text) => Some(Value::String(truncate(text, MAX_TEXT_CHARS))),
        _ => None,
    }
}

fn sanitized(config: &PluginConfig) -> PluginConfig {
    PluginConfig {
        values: config
            .values
            .iter()
            .filter_map(|(key, value)| scalar(value).map(|value| (key.clone(), value)))
            .collect(),
        disabled_prompts: config
            .disabled_prompts
            .iter()
            .take(MAX_DISABLED_PROMPTS)
            .cloned()
            .collect(),
        custom_prompt: truncate(&config.custom_prompt, MAX_TEXT_CHARS),
        grants: config.grants.clone(),
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    value.chars().take(max_chars).collect()
}

/// Reads a plugin secret from the keyring. The value is never logged.
pub fn read_secret(
    keyring: &dyn Keyring,
    id: &PluginId,
    field: &str,
) -> Result<Option<String>, ada_store::KeyringError> {
    keyring
        .get(KEYRING_SERVICE, &secret_account(id, field))
        .map(|value| value.filter(|value| !value.is_empty()))
}

/// Stores (`Some`) or clears (`None`) a plugin secret.
pub fn save_secret(
    keyring: &dyn Keyring,
    id: &PluginId,
    field: &str,
    value: Option<&str>,
) -> Result<bool, ada_store::KeyringError> {
    let account = secret_account(id, field);
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(secret) => {
            keyring.set(KEYRING_SERVICE, &account, secret)?;
            Ok(true)
        }
        None => {
            keyring.delete(KEYRING_SERVICE, &account)?;
            Ok(false)
        }
    }
}

fn secret_state(keyring: Option<&dyn Keyring>, id: &PluginId, field: &str) -> SecretState {
    let Some(keyring) = keyring else {
        return SecretState::unset();
    };
    match read_secret(keyring, id, field) {
        Ok(Some(secret)) => SecretState {
            set: true,
            hint: format!("…{}", tail(&secret, 4)),
        },
        _ => SecretState::unset(),
    }
}

fn tail(value: &str, chars: usize) -> String {
    let skip = value.chars().count().saturating_sub(chars);
    value.chars().skip(skip).collect()
}

/// The configuration view (`configView`): typed values with their defaults, secret status,
/// disabled prompts, custom prompt and grants.
pub fn config_view(
    store: &Store,
    id: &PluginId,
    manifest: &Plugin,
    keyring: Option<&dyn Keyring>,
) -> Result<PluginConfigView, PluginConfigError> {
    let stored = read_config(store, id)?;
    let mut values = BTreeMap::new();
    let mut secrets = BTreeMap::new();
    for field in &manifest.settings {
        if field.kind == PluginSettingType::Secret {
            secrets.insert(field.id.clone(), secret_state(keyring, id, &field.id));
            continue;
        }
        if let Some(value) = stored.values.get(&field.id) {
            values.insert(field.id.clone(), value.clone());
        } else if let Some(default) = &field.default {
            values.insert(field.id.clone(), default.to_json());
        }
    }
    Ok(PluginConfigView {
        values,
        secrets,
        disabled_prompts: stored.disabled_prompts,
        custom_prompt: stored.custom_prompt,
        grants: stored.grants,
    })
}

/// Validates and saves a partial configuration (`saveConfig`) and returns the new view.
///
/// Unknown setting ids, a value of the wrong type and a `secret` value in `values` are ignored,
/// exactly like the legacy manager. A secret patch needs a keyring.
pub fn save_config(
    store: &Store,
    id: &PluginId,
    manifest: &Plugin,
    keyring: Option<&dyn Keyring>,
    patch: ConfigPatch,
    updated_at: i64,
) -> Result<PluginConfigView, PluginConfigError> {
    let fields: &[PluginSetting] = &manifest.settings;
    let stored = read_config(store, id)?;
    let mut values = stored.values.clone();
    for (key, value) in &patch.values {
        let Some(field) = fields.iter().find(|field| &field.id == key) else {
            continue;
        };
        if let Some(value) = coerce(field, value) {
            values.insert(key.clone(), value);
        }
    }
    for (key, value) in &patch.secrets {
        let Some(field) = fields
            .iter()
            .find(|field| &field.id == key && field.kind == PluginSettingType::Secret)
        else {
            continue;
        };
        let keyring = keyring.ok_or(PluginConfigError::KeyringUnavailable)?;
        save_secret(keyring, id, &field.id, value.as_deref())?;
    }
    let next = PluginConfig {
        values,
        disabled_prompts: patch
            .disabled_prompts
            .unwrap_or_else(|| stored.disabled_prompts.clone()),
        custom_prompt: patch
            .custom_prompt
            .unwrap_or_else(|| stored.custom_prompt.clone()),
        grants: {
            let mut grants = stored.grants.clone();
            grants.extend(patch.grants.clone());
            grants
        },
    };
    write_config(store, id, &next, updated_at)?;
    config_view(store, id, manifest, keyring)
}

/// The typed validation of one value for one manifest setting. `None` means "ignore this value".
fn coerce(field: &PluginSetting, value: &Value) -> Option<Value> {
    match field.kind {
        PluginSettingType::Secret => None,
        PluginSettingType::Boolean => value.as_bool().map(Value::Bool),
        PluginSettingType::Number => {
            let number = value.as_f64()?;
            if number.is_finite() {
                Some(value.clone())
            } else {
                None
            }
        }
        PluginSettingType::Text | PluginSettingType::Textarea | PluginSettingType::Select => {
            value
                .as_str()
                .map(|text| Value::String(truncate(text, MAX_TEXT_CHARS)))
        }
    }
}
