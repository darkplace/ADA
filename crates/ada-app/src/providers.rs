//! Provider preferences, credential presence and typed commands. No key values cross snapshots.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering as AtomicOrdering},
};
use std::time::Duration;

use ada_llm::ProviderPreset;
use ada_store::{
    CachedKeyring, DEFAULT_MODEL_KEY, DEFAULT_PROVIDER_KEY, KEYRING_SERVICE, Keyring, KeyringError,
    MemoryKeyring, SecretServiceKeyring, SecretSlot, Store, provider_account,
};
#[cfg(target_os = "macos")]
use ada_store::MacBundleKeyring;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::{CommandError, Env, Outcome};

pub const KEY_SET: &str = "ada.provider.key.set";
pub const KEY_CLEAR: &str = "ada.provider.key.clear";
pub const PROVIDER_SET: &str = "ada.settings.provider.set";
pub const SECRET_SET: &str = "ada.secret.key.set";
pub const SECRET_CLEAR: &str = "ada.secret.key.clear";

pub fn is_command(action: &str) -> bool {
    matches!(
        action,
        KEY_SET | KEY_CLEAR | PROVIDER_SET | SECRET_SET | SECRET_CLEAR
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum KeyringBackend {
    #[serde(rename = "secret-service")]
    SecretService,
    #[serde(rename = "memory (tests/evidence only)")]
    Memory,
}

#[cfg(target_os = "linux")]
const OS_KEYRING_LABEL: &str = "Secret Service";
#[cfg(target_os = "macos")]
const OS_KEYRING_LABEL: &str = "macOS Keychain";
#[cfg(target_os = "windows")]
const OS_KEYRING_LABEL: &str = "Windows Credential Manager";
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const OS_KEYRING_LABEL: &str = "credential store";

impl KeyringBackend {
    /// Role label for logs. The serialized wire token stays `secret-service` so the views'
    /// snapshot contract is identical on every OS.
    pub fn label(self) -> &'static str {
        match self {
            Self::SecretService => OS_KEYRING_LABEL,
            Self::Memory => "memory (tests/evidence only)",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyringStatus {
    pub backend: KeyringBackend,
    pub available: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSelection {
    pub provider: String,
    pub model: String,
}

impl Default for ProviderSelection {
    fn default() -> Self {
        let preset = ada_llm::default();
        Self {
            provider: preset.id.into(),
            // No concrete model is hardcoded: the model comes from the saved selection or the
            // runtime model catalog.
            model: String::new(),
        }
    }
}

/// Lives in AppData, owned by the GPUI entity. Only booleans and status are exposed to views.
pub struct ProviderSettings {
    keyring: Result<std::sync::Arc<dyn Keyring>, KeyringError>,
    sources: KeySources,
    pub status: KeyringStatus,
    pub selected: ProviderSelection,
    pub presence: BTreeMap<String, Option<bool>>,
    /// Presence of each integration/asset secret slot; `None` when the keyring could not be read.
    pub secrets: BTreeMap<&'static str, Option<bool>>,
    /// Local non-secret CLI route facts, refreshed off the shell/render thread by the model
    /// refresh worker. Defaults to fail-closed (not ready) until the probe answers.
    pub cli_sessions: CliSessions,
}

/// The process-wide keyring: backend label plus the single cached instance shared by every
/// caller (shell, reload worker, ChatHost, Jev, media, plugins, recap, updates).
fn build_keyring_from_env() -> (KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>) {
    let selected =
        crate::overrides::debug_only_env("ADA_KEYRING").and_then(|value| value.into_string().ok());
    keyring_from_override(selected)
}

fn keyring_from_override(
    selected: Option<String>,
) -> (KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>) {
    match selected {
        Some(value) if value == "memory" => (
            KeyringBackend::Memory,
            Ok(Arc::new(CachedKeyring::new(Arc::new(MemoryKeyring::new()))) as Arc<dyn Keyring>),
        ),
        Some(value) if value != "secret-service" && !value.is_empty() => (
            KeyringBackend::SecretService,
            Err(KeyringError::Backend(
                "unsupported ADA_KEYRING; use secret-service or memory (tests/evidence only)".into(),
            )),
        ),
        _ => match platform_keyring() {
            Ok(ring) => (
                KeyringBackend::SecretService,
                Ok(Arc::new(CachedKeyring::new(ring)) as Arc<dyn Keyring>),
            ),
            Err(error) => (KeyringBackend::SecretService, Err(error)),
        },
    }
}

/// On macOS every secret lives in one keychain item (`ada.secrets.v1`); other platforms keep
/// their per-account backend. Both are wrapped by [`CachedKeyring`] in the caller.
fn platform_keyring() -> Result<Arc<dyn Keyring>, KeyringError> {
    let base: Arc<dyn Keyring> = Arc::new(SecretServiceKeyring::new()?);
    #[cfg(target_os = "macos")]
    {
        Ok(Arc::new(MacBundleKeyring::new(base)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(base)
    }
}

fn shared_keyring(
    cell: &OnceLock<(KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>)>,
    init: impl FnOnce() -> (KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>),
) -> (KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>) {
    let shared = cell.get_or_init(init);
    (shared.0, shared.1.clone())
}

/// The keyring the shell uses. `ADA_KEYRING` exists only in debug builds (M-07): a release build
/// always uses the OS backend, whatever the environment says. Initialized once per process.
fn backend_from_env() -> (KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>) {
    static SHARED: OnceLock<(KeyringBackend, Result<Arc<dyn Keyring>, KeyringError>)> =
        OnceLock::new();
    shared_keyring(&SHARED, build_keyring_from_env)
}

/// The shared keyring port, for callers that only need to read a provider key (the background
/// recap and the goal audit open their own Store on a worker thread).
pub fn open_keyring() -> Result<Arc<dyn Keyring>, KeyringError> {
    backend_from_env().1
}

/// The provider/model selection stored in `settings` (`defaultProvider`/`defaultModel`), without
/// mutating a [`ProviderSettings`]. Used by the shell and by the background reload worker.
pub fn selection_for_store(store: &Store) -> Result<ProviderSelection, CommandError> {
    let provider = store.settings().get(DEFAULT_PROVIDER_KEY)?;
    let model = store.settings().get(DEFAULT_MODEL_KEY)?;
    if provider.is_none() && model.is_none() {
        return Ok(ProviderSelection::default());
    }
    let provider = provider.as_deref().unwrap_or(ada_llm::default().id);
    let loaded = crate::settings::load(store)?;
    let info = resolve_doc(&loaded.doc, provider)
        .ok_or_else(|| input_error("provider", "unknown provider"))?;
    let model = model.as_deref().map(str::trim).filter(|model| !model.is_empty());
    let Some(model) = model else {
        return Ok(ProviderSelection {
            provider: provider.into(),
            model: String::new(),
        });
    };
    if let Err(error) = validate_info_model(&info, model) {
        let chain = &loaded.doc["orchestratorChain"];
        let cli_primary = chain
            .as_array()
            .and_then(|a| a.first())
            .is_some_and(|head| {
                head.get("runtime").is_some()
                    && head["provider"] == provider
                    && head["model"] == model
            });
        let catalog = crate::models::ModelCatalog::for_store(store);
        if !cli_primary
            || crate::workspace::validate_chain_in(
                "orchestratorChain",
                chain,
                Some(&loaded.doc),
                Some(&catalog),
            )
            .is_err()
        {
            return Err(error);
        }
    }
    Ok(ProviderSelection {
        provider: provider.into(),
        model: model.into(),
    })
}

/// Where credential presence and key resolution may look besides the keyring. `live` reads the
/// process environment and the real home CLI auth files; tests inject `none` or a temporary home.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeySources {
    pub env_vars: bool,
    pub home: Option<PathBuf>,
}

impl KeySources {
    pub(crate) fn live() -> Self {
        Self {
            env_vars: true,
            home: home_dir(),
        }
    }

    pub(crate) fn none() -> Self {
        Self::default()
    }

}

fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key)
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// Reads only the key field of the CLI's own auth file under `home`. The value is returned to
/// the HTTP/chat layer and is never logged, serialized or handed to the views.
///
/// Only Command Code keeps its CLI auth file as a credential source (`~/.commandcode/auth.json`).
/// OpenCode v2 keeps its session elsewhere (and `auth.json` is stale/obsolete), so `opencode`
/// never reads `~/.local/share/opencode/auth.json` as an API key.
pub(crate) fn cli_auth_key_in(provider: &str, home: &Path) -> Option<String> {
    let relative = match provider {
        "commandcode" => ".commandcode/auth.json",
        _ => return None,
    };
    let text = std::fs::read_to_string(home.join(relative)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let raw = value
        .get("apiKey")
        .and_then(Value::as_str)
        .or_else(|| value.get("token").and_then(Value::as_str))?;
    let key = raw.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

fn cli_auth_key_for_sources(sources: &KeySources, provider: &str) -> Option<String> {
    sources
        .home
        .as_deref()
        .and_then(|home| cli_auth_key_in(provider, home))
}

fn provider_env_var(provider: &str) -> Option<&'static str> {
    match provider {
        "opencode" => Some("OPENCODE_API_KEY"),
        "commandcode" => Some("COMMAND_CODE_API_KEY"),
        "freellmapi" => Some("FREELLMAPI_API_KEY"),
        _ => None,
    }
}

pub(crate) fn provider_env_key_with<F: Fn(&str) -> Option<String>>(
    provider: &str,
    env: &F,
) -> Option<String> {
    provider_env_var(provider)
        .and_then(|name| env(name))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The keyring presence and status computed from shared keyring handles; a reload worker runs
/// this off the shell thread and hands the result back in one assignment.
#[derive(Debug, Clone)]
pub(crate) struct PresenceSnapshot {
    pub status: KeyringStatus,
    pub presence: BTreeMap<String, Option<bool>>,
    pub secrets: BTreeMap<&'static str, Option<bool>>,
}

fn external_key_present_with<F, G>(
    settings: &serde_json::Map<String, Value>,
    provider: &str,
    env: &F,
    cli_auth: &G,
) -> bool
where
    F: Fn(&str) -> Option<String>,
    G: Fn(&str) -> Option<String>,
{
    env_key_present_with(settings, provider, env)
        || provider_env_key_with(provider, env).is_some()
        || cli_auth(provider).is_some()
}

pub(crate) fn presence_snapshot(
    keyring: Result<std::sync::Arc<dyn Keyring>, KeyringError>,
    status: KeyringStatus,
    settings: &serde_json::Map<String, Value>,
) -> PresenceSnapshot {
    presence_snapshot_with_sources(keyring, status, settings, &KeySources::live())
}

pub(crate) fn presence_snapshot_with_sources(
    keyring: Result<std::sync::Arc<dyn Keyring>, KeyringError>,
    status: KeyringStatus,
    settings: &serde_json::Map<String, Value>,
    sources: &KeySources,
) -> PresenceSnapshot {
    let env = |name: &str| {
        if sources.env_vars {
            std::env::var(name).ok()
        } else {
            None
        }
    };
    let cli_auth = |provider: &str| cli_auth_key_for_sources(sources, provider);
    presence_snapshot_in(keyring, status, settings, &env, &cli_auth)
}

fn presence_snapshot_in<F, G>(
    keyring: Result<std::sync::Arc<dyn Keyring>, KeyringError>,
    mut status: KeyringStatus,
    settings: &serde_json::Map<String, Value>,
    env: &F,
    cli_auth: &G,
) -> PresenceSnapshot
where
    F: Fn(&str) -> Option<String>,
    G: Fn(&str) -> Option<String>,
{
    let mut presence: BTreeMap<String, Option<bool>> = BTreeMap::new();
    let mut secrets: BTreeMap<&'static str, Option<bool>> = BTreeMap::new();
    status.available = true;
    status.error = None;
    let fail = |error: &KeyringError, status: &mut KeyringStatus| {
        status.available = false;
        status.error = Some(error.to_string());
    };
    let custom_ids = custom_provider_ids(settings);
    for provider in ada_llm::catalog() {
        let external = external_key_present_with(settings, provider.id, env, cli_auth);
        let result = keyring
            .as_deref()
            .map_err(Clone::clone)
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &provider_account(provider.id)));
        match result {
            Ok(present) => {
                presence.insert(provider.id.to_owned(), Some(present || external));
            }
            Err(error) => {
                fail(&error, &mut status);
                presence.insert(
                    provider.id.to_owned(),
                    if external { Some(true) } else { None },
                );
            }
        }
    }
    for id in custom_ids {
        let external = external_key_present_with(settings, &id, env, cli_auth);
        let result = keyring
            .as_deref()
            .map_err(Clone::clone)
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &provider_account(&id)));
        match result {
            Ok(present) => {
                presence.insert(id, Some(present || external));
            }
            Err(error) => {
                fail(&error, &mut status);
                presence.insert(id, if external { Some(true) } else { None });
            }
        }
    }
    for slot in SecretSlot::ALL {
        let result = keyring
            .as_deref()
            .map_err(Clone::clone)
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &slot.account()));
        match result {
            Ok(present) => {
                secrets.insert(slot.id(), Some(present));
            }
            Err(error) => {
                fail(&error, &mut status);
                secrets.insert(slot.id(), None);
            }
        }
    }
    PresenceSnapshot {
        status,
        presence,
        secrets,
    }
}

impl ProviderSettings {
    pub fn from_env() -> Self {
        let (backend, keyring) = backend_from_env();
        Self::from_arc(keyring, backend, KeySources::live())
    }

    /// Explicit injection keeps tests independent of the environment and OS keyring. The
    /// injected backend is wrapped in a shared [`CachedKeyring`] so repeated reads hit memory.
    pub fn new(keyring: Result<Box<dyn Keyring>, KeyringError>, backend: KeyringBackend) -> Self {
        let cached = keyring
            .map(|ring| Arc::new(CachedKeyring::new(Arc::from(ring))) as Arc<dyn Keyring>);
        Self::from_arc(cached, backend, KeySources::none())
    }


    fn from_arc(
        keyring: Result<Arc<dyn Keyring>, KeyringError>,
        backend: KeyringBackend,
        sources: KeySources,
    ) -> Self {
        let mut settings = Self {
            keyring,
            sources,
            status: KeyringStatus {
                backend,
                available: false,
                error: None,
            },
            selected: ProviderSelection::default(),
            presence: BTreeMap::new(),
            secrets: BTreeMap::new(),
            cli_sessions: CliSessions::default(),
        };
        settings.refresh_presence();
        settings
    }

    pub fn refresh_presence(&mut self) {
        self.refresh_presence_for(&serde_json::Map::new());
    }

    /// Refreshes keyring presence for the built-in catalog, valid `settings.customProviders`
    /// entries (`custom:<id>`) and secret slots.
    pub fn refresh_presence_for(&mut self, settings: &serde_json::Map<String, Value>) {
        let snapshot = presence_snapshot_with_sources(
            self.keyring.clone(),
            self.status.clone(),
            settings,
            &self.sources,
        );
        self.status = snapshot.status;
        self.presence = snapshot.presence;
        self.secrets = snapshot.secrets;
    }

    /// The keyring handles and backend needed to compute presence on a worker thread.
    pub(crate) fn keyring_parts(
        &self,
    ) -> (
        Result<std::sync::Arc<dyn Keyring>, KeyringError>,
        KeyringBackend,
    ) {
        (self.keyring.clone(), self.status.backend)
    }

    /// Applies a fresh local CLI route probe result (computed off the shell/render thread).
    pub fn apply_cli_sessions(&mut self, sessions: CliSessions) {
        self.cli_sessions = sessions;
    }

    /// Whether the cached CLI route can be used for `binary`: only `opencode` has a CLI route,
    /// backed by the bounded `--version` probe refreshed off the render thread. Command Code is
    /// available only through a real credential, never through binary presence.
    pub(crate) fn cli_ready_for(&self, binary: &str) -> bool {
        match binary {
            "opencode" => self.cli_sessions.opencode,
            _ => false,
        }
    }

    /// Cached presence for `provider`, falling back to a live read when a custom provider has not
    /// been refreshed yet.
    pub(crate) fn has_key(&self, provider: &str) -> Option<bool> {
        if let Some(cached) = self.presence.get(provider) {
            return *cached;
        }
        let external = self.external_key_present(provider);
        match self
            .ring()
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &provider_account(provider)))
        {
            Ok(present) => Some(present || external),
            Err(_) if external => Some(true),
            Err(_) => None,
        }
    }

    fn external_key_present(&self, provider: &str) -> bool {
        let env = |name: &str| {
            if self.sources.env_vars {
                std::env::var(name).ok()
            } else {
                None
            }
        };
        provider_env_key_with(provider, &env).is_some()
            || cli_auth_key_for_sources(&self.sources, provider).is_some()
    }

    pub(crate) fn worker_keyring(&self) -> Result<std::sync::Arc<dyn Keyring>, KeyringError> {
        self.keyring.clone()
    }

    fn ring(&self) -> Result<&dyn Keyring, KeyringError> {
        self.keyring.as_deref().map_err(Clone::clone)
    }

    fn failed(&mut self, error: &KeyringError) {
        self.status.available = false;
        self.status.error = Some(error.to_string());
    }

    /// Used by future project/task forms to prefill their provider and model.
    pub fn default_selection(&self) -> &ProviderSelection {
        &self.selected
    }

    pub fn load_selection(&mut self, store: &Store) -> Result<(), CommandError> {
        match selection_for_store(store) {
            Ok(selection) => {
                self.selected = selection;
                Ok(())
            }
            Err(error) => {
                self.selected = ProviderSelection::default();
                Err(error)
            }
        }
    }

    pub fn execute(
        &mut self,
        store: &Store,
        env: &Env<'_>,
        command: ProviderCommand,
    ) -> Result<Outcome, CommandError> {
        let (action, id, label) = match command {
            ProviderCommand::SecretSet(input) => {
                let slot = validate_slot(&input.slot)?;
                if input.key.trim().is_empty() {
                    return Err(input_error("key", "key must not be blank"));
                }
                let result = self
                    .ring()
                    .and_then(|ring| ring.set(KEYRING_SERVICE, &slot.account(), &input.key));
                self.secret_result(slot, result, true)?;
                return Ok(secret_outcome(SECRET_SET, slot));
            }
            ProviderCommand::SecretClear(input) => {
                let slot = validate_slot(&input.slot)?;
                let result = self
                    .ring()
                    .and_then(|ring| ring.delete(KEYRING_SERVICE, &slot.account()))
                    .map(|_| ());
                self.secret_result(slot, result, false)?;
                return Ok(secret_outcome(SECRET_CLEAR, slot));
            }
            ProviderCommand::KeySet(input) => {
                let info = self.settings_provider(store, &input.provider)?;
                if input.key.trim().is_empty() {
                    return Err(input_error("key", "key must not be blank"));
                }
                let result = self.ring().and_then(|ring| {
                    ring.set(KEYRING_SERVICE, &provider_account(&info.id), &input.key)
                });
                self.key_result(&info.id, result, true)?;
                (KEY_SET, info.id, info.label)
            }
            ProviderCommand::KeyClear(input) => {
                let info = self.settings_provider(store, &input.provider)?;
                let result = self
                    .ring()
                    .and_then(|ring| ring.delete(KEYRING_SERVICE, &provider_account(&info.id)))
                    .map(|_| ());
                self.key_result(&info.id, result, false)?;
                (KEY_CLEAR, info.id, info.label)
            }
            ProviderCommand::ProviderSet(input) => {
                let loaded = crate::settings::load(store)?;
                let info = resolve_doc(&loaded.doc, &input.provider)
                    .ok_or_else(|| input_error("provider", "unknown provider"))?;
                let has_key = self.has_key(&info.id) == Some(true)
                    || env_key_present(&loaded.doc, &info.id);
                let catalog = store
                    .data_dir()
                    .map(|dir| crate::models::ModelCatalog::load(&dir))
                    .unwrap_or_default();
                if !provider_available(
                    &loaded.doc,
                    &info.id,
                    has_key,
                    &catalog,
                    &|binary| self.cli_ready_for(binary),
                ) {
                    return Err(input_error(
                        "provider",
                        provider_auth_requirement(&info.id),
                    ));
                }
                let model = input.model.trim();
                validate_info_model(&info, model)?;
                if info.id == "opencode"
                    && opencode_model_route(
                        model,
                        has_key,
                        self.cli_sessions.opencode,
                        &catalog,
                    )
                    .is_none()
                {
                    return Err(input_error(
                        "model",
                        opencode_route_refusal(model, &catalog, has_key, self.cli_sessions.opencode),
                    ));
                }
                let selection = ProviderSelection {
                    provider: info.id.clone(),
                    model: model.into(),
                };
                // The stored settings document mirrors the selection; it is updated in the same
                // transaction so the two can never be observed disagreeing.
                let mirrored = crate::settings::mirrored_text(store, &selection)?;
                let mut rows = vec![
                    (DEFAULT_PROVIDER_KEY, info.id.as_str()),
                    (DEFAULT_MODEL_KEY, model),
                ];
                if let Some(text) = &mirrored {
                    rows.push((crate::settings::SETTINGS_KEY, text.as_str()));
                }
                store.settings().set_many(&rows, env.now_ms)?;
                self.selected = selection;
                (PROVIDER_SET, info.id, info.label)
            }
        };
        Ok(Outcome {
            action,
            id,
            label,
            project_id: None,
            created_folder: None,
            path: None,
        })
    }

    /// The provider the stored settings document describes: the catalog, a registered
    /// `customProviders` entry, or the `custom` slot.
    fn settings_provider(
        &self,
        store: &Store,
        provider: &str,
    ) -> Result<ProviderInfo, CommandError> {
        let loaded = crate::settings::load(store)?;
        resolve_doc(&loaded.doc, provider)
            .ok_or_else(|| input_error("provider", "unknown provider"))
    }

    fn secret_result(
        &mut self,
        slot: SecretSlot,
        result: Result<(), KeyringError>,
        has_key: bool,
    ) -> Result<(), CommandError> {
        match result {
            Ok(()) => {
                self.secrets.insert(slot.id(), Some(has_key));
                Ok(())
            }
            Err(error) => {
                self.secrets.insert(slot.id(), None);
                self.failed(&error);
                Err(error.into())
            }
        }
    }

    fn key_result(
        &mut self,
        provider: &str,
        result: Result<(), KeyringError>,
        has_key: bool,
    ) -> Result<(), CommandError> {
        match result {
            Ok(()) => {
                let external = self.external_key_present(provider);
                self.presence
                    .insert(provider.to_owned(), Some(has_key || external));
                Ok(())
            }
            Err(error) => {
                self.presence.insert(provider.to_owned(), None);
                self.failed(&error);
                Err(error.into())
            }
        }
    }
}

/// A provider as one call resolves it: a shipped catalog preset, a user-defined
/// `customProviders` entry, or the built-in `custom` slot. Mirrors the legacy `PROVIDERS` after
/// `registerCustomProviders` (`shared/providers.ts:296`) and `baseUrlFor` (`readiness.ts:45`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: String,
    pub label: String,
    /// The endpoint the request is written to, already without a trailing endpoint suffix.
    pub base_url: String,
    /// Legacy `needsKey`: only `custom` and `local` may be called without one; a registered
    /// user provider is `keyRequired: true` (`customProviderPreset`).
    pub key_required: bool,
    pub default_model: String,
    pub models: Vec<String>,
    /// The reasoning levels the endpoint declares; empty hides the effort and sends none.
    pub efforts: Vec<String>,
    /// Declared context window size in tokens, when known.
    pub context_tokens: Option<u64>,
    /// Optional provider-specific session header name (e.g. `x-opencode-session`).
    pub session_header: Option<&'static str>,
}

/// `resolveBaseUrl` (`shared/providers.ts:311`): the user's URL when the provider lets them set
/// one, the preset's otherwise, trimmed, without trailing slashes and without a pasted endpoint.
pub(crate) fn normalize_base_url(url: &str) -> String {
    let mut value = url.trim().to_owned();
    while value.ends_with('/') {
        value.pop();
    }
    for suffix in ["/chat/completions", "/completions", "/models"] {
        if let Some(stripped) = value.strip_suffix(suffix) {
            value = stripped.to_owned();
        }
    }
    value
}

/// The variable name of a `{env:NAME}` secret reference, when `value` is one.
fn env_reference_name(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let name = trimmed.strip_prefix("{env:")?.strip_suffix('}')?.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    Some(name)
}

fn resolve_secret_value<F: Fn(&str) -> Option<String>>(raw: &str, env: &F) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("{env:") {
        return env_reference_name(trimmed)
            .and_then(|name| env(name))
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
    }
    Some(trimmed.to_owned())
}

fn resolve_env_reference<F: Fn(&str) -> Option<String>>(raw: &str, env: &F) -> Option<String> {
    let name = env_reference_name(raw)?;
    env(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// A secret reference configured in the settings document: `apiKeys`/`providerKeys` maps or the
/// custom provider's own `apiKey`/`api_key`/`key`. Only `{env:NAME}` references are resolved.
fn settings_secret_reference(settings: &Value, provider: &str) -> Option<String> {
    let doc = settings.as_object()?;
    for map_key in ["apiKeys", "providerKeys"] {
        if let Some(raw) = doc
            .get(map_key)
            .and_then(Value::as_object)
            .and_then(|keys| keys.get(provider))
            .and_then(Value::as_str)
        {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let entries = doc.get("customProviders")?.as_array()?;
    let entry = entries.iter().find(|entry| {
        entry.get("id").and_then(Value::as_str).is_some_and(|raw| {
            let raw = raw.trim();
            raw == provider || format!("custom:{raw}") == provider
                || normalized_custom_id(raw).as_deref() == Some(provider)
        })
    })?;
    for field in ["apiKey", "api_key", "key"] {
        if let Some(raw) = entry.get(field).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Where a resolved provider key came from. Only a credential read from the CLI's own auth file
/// (Command Code) carries `CliAuth`; user-configured keys (settings, keyring or environment) are
/// always `User` and are never discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySource {
    CliAuth,
    User,
}

/// A resolved key together with its origin. The value is deliberately redacted from `Debug` and is
/// never logged or serialized.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ConfiguredKey {
    pub value: String,
    pub source: KeySource,
}

impl std::fmt::Debug for ConfiguredKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfiguredKey")
            .field("value", &"[REDACTED]")
            .field("source", &self.source)
            .finish()
    }
}

/// The API key configured for `provider`: `{env:NAME}` in settings, keyring slot, provider
/// environment variable (`OPENCODE_API_KEY` / `COMMAND_CODE_API_KEY` / `FREELLMAPI_API_KEY`) and,
/// only for Command Code, its CLI auth file (`~/.commandcode/auth.json`). OpenCode never reads
/// `~/.local/share/opencode/auth.json`: that file is not a Console API key. `None` means no
/// `Authorization` header may be sent (never a placeholder). Values never leave the HTTP layer.
pub(crate) fn configured_key(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
) -> Option<String> {
    configured_key_with_sources(settings, keyring, provider, &KeySources::live())
}

/// [`configured_key`] for workers that hold `Result<Arc<dyn Keyring>, KeyringError>`: an
/// unavailable keyring leaves the other sources (`{env:...}`, provider env, CLI auth) working.
pub(crate) fn configured_key_for(
    settings: &Value,
    keyring: &Result<Arc<dyn Keyring>, KeyringError>,
    provider: &str,
) -> Option<String> {
    configured_key(
        settings,
        keyring.as_ref().ok().map(|ring| ring.as_ref()),
        provider,
    )
}

/// Same as [`configured_key`] but keeps the origin (`CliAuth` vs user-configured). The chat layer
/// uses this to decide whether an invalid credential may fall back to an anonymous request.
pub(crate) fn configured_key_with_source(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
) -> Option<ConfiguredKey> {
    configured_key_with_source_in(settings, keyring, provider, &KeySources::live())
}

pub(crate) fn configured_key_with_source_in(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<ConfiguredKey> {
    let env = |name: &str| {
        if sources.env_vars {
            std::env::var(name).ok()
        } else {
            None
        }
    };
    configured_key_sources(
        settings,
        keyring,
        provider,
        &env,
        &|id| cli_auth_key_for_sources(sources, id),
    )
}

pub(crate) fn configured_key_with_sources(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<String> {
    configured_key_with_source_in(settings, keyring, provider, sources).map(|key| key.value)
}




fn configured_key_sources<F, G>(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    env: &F,
    cli_auth: &G,
) -> Option<ConfiguredKey>
where
    F: Fn(&str) -> Option<String>,
    G: Fn(&str) -> Option<String>,
{
    if let Some(value) = settings_secret_reference(settings, provider)
        .and_then(|raw| resolve_env_reference(&raw, env))
    {
        return Some(ConfiguredKey {
            value,
            source: KeySource::User,
        });
    }
    if let Some(value) = keyring
        .and_then(|ring| ring.get(KEYRING_SERVICE, &provider_account(provider)).ok())
        .flatten()
        .and_then(|raw| resolve_secret_value(&raw, env))
    {
        return Some(ConfiguredKey {
            value,
            source: KeySource::User,
        });
    }
    if let Some(value) = provider_env_key_with(provider, env) {
        return Some(ConfiguredKey {
            value,
            source: KeySource::User,
        });
    }
    cli_auth(provider).map(|value| ConfiguredKey {
        value,
        source: KeySource::CliAuth,
    })
}

/// The `{env:NAME}` key from settings only, for callers that hold no keyring handle.
pub(crate) fn env_configured_key(settings: &Value, provider: &str) -> Option<String> {
    settings_secret_reference(settings, provider)
        .and_then(|raw| resolve_env_reference(&raw, &|name| std::env::var(name).ok()))
}

fn env_key_present_with<F: Fn(&str) -> Option<String>>(
    settings: &serde_json::Map<String, Value>,
    provider: &str,
    env: &F,
) -> bool {
    settings_secret_reference(&Value::Object(settings.clone()), provider).is_some_and(|raw| {
        env_reference_name(&raw)
            .and_then(|name| env(name))
            .is_some_and(|value| !value.trim().is_empty())
    })
}

/// Whether an environment-referenced key is configured, for snapshot presence without a keyring.
pub(crate) fn env_key_present(settings: &serde_json::Map<String, Value>, provider: &str) -> bool {
    env_key_present_with(settings, provider, &|name| std::env::var(name).ok())
}

/// `hasKey` from the shell's presence map (keyring/env/CLI auth already folded in) plus an
/// `{env:NAME}` key referenced from the settings document.
pub(crate) fn provider_has_key(
    settings: &serde_json::Map<String, Value>,
    presence: &BTreeMap<String, Option<bool>>,
    provider: &str,
) -> bool {
    presence.get(provider).copied().flatten() == Some(true) || env_key_present(settings, provider)
}

/// Whether `url` is a non-empty, valid HTTP(S) endpoint.
fn valid_http_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() {
        return false;
    }
    url::Url::parse(url)
        .map(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some())
        .unwrap_or(false)
}

/// Explicitly configured endpoint of `provider`, ignoring a preset's shipped default URL.
fn configured_endpoint_url<'a>(
    settings: &'a serde_json::Map<String, Value>,
    provider: &str,
) -> Option<&'a str> {
    let trimmed = |value: Option<&'a Value>| -> Option<&'a str> {
        value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| !url.is_empty())
    };
    if provider == "local"
        && let Some(endpoint) = trimmed(settings.get("localEndpoint"))
    {
        return Some(endpoint);
    }
    if let Some(url) = trimmed(
        settings
            .get("baseUrls")
            .and_then(Value::as_object)
            .and_then(|urls| urls.get(provider)),
    ) {
        return Some(url);
    }
    if let Some(entry) = custom_entry(settings, provider)
        && let Some(url) = trimmed(entry.get("baseUrl"))
    {
        return Some(url);
    }
    if settings.get("provider").and_then(Value::as_str).map(str::trim) == Some(provider)
        && let Some(url) = trimmed(settings.get("baseUrl"))
    {
        return Some(url);
    }
    None
}

/// Normalized endpoint URL currently configured for `provider` (only explicit, valid URLs; the
/// preset default never counts). Used both for availability and to match the last detection.
fn expected_endpoint_url(settings: &serde_json::Map<String, Value>, provider: &str) -> Option<String> {
    let url = configured_endpoint_url(settings, provider)?;
    if !valid_http_url(url) {
        return None;
    }
    if provider == "local" {
        let base = crate::local::r2::openai_base_url(url);
        return (!base.is_empty() && crate::assets::is_local_endpoint(&base)).then_some(base);
    }
    resolve_doc(settings, provider)
        .map(|info| info.base_url)
        .filter(|base| !base.is_empty())
        .or_else(|| Some(normalize_base_url(url)))
}

/// Whether the catalog holds a successful real detection for `provider` at its *current*
/// configured endpoint (models non-empty and detected URL identical).
fn endpoint_detected(
    settings: &serde_json::Map<String, Value>,
    provider: &str,
    catalog: &crate::models::ModelCatalog,
) -> bool {
    let has_models = catalog
        .models
        .get(provider)
        .is_some_and(|models| !models.is_empty());
    if !has_models {
        return false;
    }
    let Some(expected) = expected_endpoint_url(settings, provider) else {
        return false;
    };
    catalog.endpoint_for(provider) == Some(expected.as_str())
}

/// The effective access route for one `opencode` model: `"key"` for a paid OpenCode Zen model
/// with a real Console key, `"cli"` for a model the provider catalog marks free through the
/// installed official CLI. `None` means the model is not entitled to any route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ModelRoute {
    Key,
    Cli,
}

impl ModelRoute {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Cli => "cli",
        }
    }
}

/// Route of one `opencode` model under the current entitlement. Models the catalog marks free are
/// CLI-routed-only; other models require the real Console key.
pub(crate) fn opencode_model_route(
    model: &str,
    has_key: bool,
    cli_ready: bool,
    catalog: &crate::models::ModelCatalog,
) -> Option<ModelRoute> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    let catalog_flag = catalog.free_for("opencode", model);
    if crate::models::model_is_free("opencode", model, catalog_flag) {
        cli_ready.then_some(ModelRoute::Cli)
    } else {
        has_key.then_some(ModelRoute::Key)
    }
}

/// Honest refusal when a plain completion consumer (small model, recap, goal audit, Spec/ADR or
/// plan generation) resolves to an OpenCode free model. `catalog_free` is the provider catalog's
/// free flag for `model` (when a `ModelCatalog` is available); only that metadata decides free.
/// Those models only run in the chat turn through the official CLI; plain consumers never launch
/// the CLI nor call HTTP for them.
pub(crate) fn opencode_plain_model_refusal(
    provider: &str,
    model: &str,
    catalog_free: Option<bool>,
) -> Option<String> {
    (provider == "opencode" && crate::models::model_is_free("opencode", model, catalog_free))
        .then(|| crate::chat::OPENCODE_CLI_PLAIN_MESSAGE.to_owned())
}

/// Honest, actionable reason why an OpenCode model selection has no entitlement.
pub(crate) fn opencode_route_refusal(
    model: &str,
    catalog: &crate::models::ModelCatalog,
    has_key: bool,
    cli_ready: bool,
) -> &'static str {
    let catalog_flag = catalog.free_for("opencode", model);
    if crate::models::model_is_free("opencode", model, catalog_flag) {
        if cli_ready {
            "the selected OpenCode free model is not available on the configured route"
        } else {
            crate::chat::OPENCODE_CLI_NOT_READY_MESSAGE
        }
    } else if has_key {
        "the selected OpenCode model is not available on the configured route"
    } else {
        "OpenCode Zen paid models require a Console API key; save it in Settings > Providers or choose another provider or model"
    }
}

/// Local, non-secret CLI route facts. Only booleans, refreshed by the model refresh worker off
/// the render/snapshot thread; a probe that fails, times out or exits non-zero is false.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CliSessions {
    pub opencode: bool,
}

/// Upper bound for the local `opencode --version` probe.
pub(crate) const OPENCODE_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Last cached OpenCode CLI readiness, updated only by the off-thread refresh probe so chat turns
/// and snapshots share the same fact without spawning a process on the render/snapshot path.
static OPENCODE_CLI_READY: AtomicBool = AtomicBool::new(false);

pub(crate) fn opencode_cli_ready_cached() -> bool {
    OPENCODE_CLI_READY.load(AtomicOrdering::Acquire)
}

/// Probes local CLI routes with the live portable lookup and bounded read-only command, caching
/// the OpenCode CLI readiness for the snapshot/chat path.
pub(crate) fn probe_cli_sessions() -> CliSessions {
    let opencode = opencode_cli_ready();
    OPENCODE_CLI_READY.store(opencode, AtomicOrdering::Release);
    CliSessions { opencode }
}

/// Whether the local OpenCode CLI is installed and executable, confirmed by a local, bounded,
/// non-secret version probe (`opencode --version`, exit 0). Never invokes an auth command or reads
/// tokens, the database or `auth.json`, and never asks for login: free models run
/// through the installed CLI without a stored session. Fail-closed: missing binary (no process
/// spawned), timeout, error or non-zero exit is `false`.
pub(crate) fn opencode_cli_ready() -> bool {
    opencode_cli_ready_with(
        crate::platform::dirs::TargetOs::current(),
        |name| crate::platform::which::which(name).map(|path| path.display().to_string()),
        crate::wave4::run_capture,
    )
}

/// Testable core of [`opencode_cli_ready`] with an injected OS/lookup/runner.
pub(crate) fn opencode_cli_ready_with<L, R>(
    os: crate::platform::dirs::TargetOs,
    mut lookup: L,
    run: R,
) -> bool
where
    L: FnMut(&str) -> Option<String>,
    R: FnOnce(&str, &[&str], Duration) -> Result<(bool, String), String>,
{
    let Some(bin) = crate::health::runtime_binary_lookup("opencode", os, &mut lookup, None) else {
        return false;
    };
    match run(&bin, &["--version"], OPENCODE_VERSION_PROBE_TIMEOUT) {
        Ok((true, _version_output)) => true,
        _ => false,
    }
}

/// The single availability rule shared by the snapshot, `ada.setup.complete` and
/// `ada.settings.provider.set`. `key_required:false` or `free_tier:true` alone never make a
/// provider available: it needs a stored key, a ready provider CLI route (`opencode` only, from
/// the cached bounded `--version` probe), or a configured endpoint with a real detection whose
/// cached endpoint matches the current configured URL. Command Code is available only with a real
/// credential (`has_key`), never by binary presence nor `--list-models` metadata.
pub(crate) fn provider_available(
    settings: &serde_json::Map<String, Value>,
    provider: &str,
    has_key: bool,
    catalog: &crate::models::ModelCatalog,
    cli_ready: &dyn Fn(&str) -> bool,
) -> bool {
    match provider {
        "openrouter" | "deepseek" | "freellmapi" => has_key,
        "opencode" => has_key || cli_ready("opencode"),
        // OpenCode Go is a paid preset: its own key is the only availability fact. A Zen CLI
        // session does not make Go available.
        "opencode-go" => has_key,
        "commandcode" => has_key,
        "local" | "custom" => endpoint_detected(settings, provider, catalog),
        _ if provider.starts_with("custom:") => {
            endpoint_detected(settings, provider, catalog) && has_key
        }
        _ => {
            let key_required = resolve_doc(settings, provider)
                .map(|info| info.key_required)
                .unwrap_or(true);
            if has_key {
                true
            } else if key_required {
                false
            } else {
                endpoint_detected(settings, provider, catalog)
            }
        }
    }
}

/// Honest missing-credential message for plain completions (recap/spec/plan) that do not call a
/// keyless free route. Command Code requires a real credential (sign-in or configured key).
pub(crate) fn missing_key_message(info: &ProviderInfo) -> String {
    if info.id == "commandcode" {
        "Sign in to Command Code or set its API key in Settings first.".to_owned()
    } else {
        format!("Set the {} key in Settings first.", info.label)
    }
}

/// Honest requirement shown when a provider cannot be selected without entitlement.
pub(crate) fn provider_auth_requirement(provider: &str) -> &'static str {
    match provider {
        "commandcode" => {
            "Command Code needs a credential: sign in to Command Code or configure its API key in Settings"
        }
        "opencode" => {
            "OpenCode needs the OpenCode CLI installed (install or Repair it from ADA) or a Console API key in Settings"
        }
        _ => "provider is not available: save its key, detect its CLI or configure and detect its endpoint first",
    }
}

fn custom_name(doc: &serde_json::Map<String, Value>) -> String {
    doc.get("customProviderName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("OpenAI-compatible")
        .to_owned()
}

/// Normalizes a user-defined provider id into `custom:<id>` and refuses blanks, built-in
/// collisions and invalid id tokens.
fn normalized_custom_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || ada_llm::find(raw).is_some() {
        return None;
    }
    let id = if raw.starts_with("custom:") {
        raw.to_owned()
    } else {
        format!("custom:{raw}")
    };
    if id == "custom:"
        || ada_llm::find(&id).is_some()
        || ada_domain::ProviderId::new(&id).is_err()
    {
        return None;
    }
    Some(id)
}

/// Valid `custom:<id>` identifiers declared in `settings.customProviders`, deduplicated in order.
pub fn custom_provider_ids(doc: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut ids = Vec::new();
    let Some(entries) = doc.get("customProviders").and_then(Value::as_array) else {
        return ids;
    };
    for entry in entries {
        let Some(raw) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = normalized_custom_id(raw) else {
            continue;
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Snapshot rows for valid `settings.customProviders` entries, matching `ada_llm::ProviderPreset`
/// plus `custom: true`, `customUrl: true`, `docsUrl` and `hasKey`.
pub(crate) fn custom_provider_rows(
    doc: &serde_json::Map<String, Value>,
    providers: &ProviderSettings,
    catalog: &crate::models::ModelCatalog,
) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let Some(entries) = doc.get("customProviders").and_then(Value::as_array) else {
        return rows;
    };
    for entry in entries {
        let Some(raw) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = normalized_custom_id(raw) else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let has_key = providers.has_key(&id);
        let has_key = (has_key == Some(true) || crate::providers::env_key_present(doc, &id)).then_some(true).or(has_key);
        let available = provider_available(
            doc,
            &id,
            has_key == Some(true),
            catalog,
            &|binary| providers.cli_ready_for(binary),
        );
        // Model ids only come from the real catalog of the provider (endpoint/detection cache).
        let detected = catalog.models_for(&id);
        let models = if available { detected } else { Vec::new() };
        let selected_model = providers.selected.model.trim();
        let default_model = if available
            && providers.selected.provider == id
            && !selected_model.is_empty()
            && models.iter().any(|model| model == selected_model)
        {
            selected_model.to_owned()
        } else {
            String::new()
        };
        let label = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&id);
        let base_url = normalize_base_url(
            entry.get("baseUrl").and_then(Value::as_str).unwrap_or(""),
        );
        let efforts_list = strings(entry.get("efforts"));
        let efforts = if efforts_list.is_empty() {
            Value::Null
        } else {
            serde_json::json!(efforts_list)
        };
        let context_tokens = entry.get("contextTokens").and_then(Value::as_u64);
        let mut default_levels = if available && !default_model.is_empty() {
            catalog.efforts_for(&id, &default_model)
        } else {
            Vec::new()
        };
        if default_levels.is_empty() && available && !default_model.is_empty() && !efforts_list.is_empty() {
            default_levels = efforts_list.clone();
        }
        let docs_url = entry
            .get("docsUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| !url.is_empty());
        rows.push(serde_json::json!({
            "id": id,
            "label": label,
            "kind": "openai",
            "baseUrl": base_url,
            "editableBaseUrl": false,
            "customUrl": true,
            "keyRequired": true,
            "available": available,
            "defaultModel": default_model,
            "models": models,
            "keyPlaceholder": "API key",
            "docsUrl": docs_url,
            "efforts": efforts,
            "effortSupported": !default_levels.is_empty(),
            "contextTokens": context_tokens,
            "billed": Value::Null,
            "sessionHeader": Value::Null,
            "hasKey": has_key,
            "custom": true,
        }));
    }
    rows
}

/// Provider rows contributed by enabled `PluginKind::Provider` plugins (`providerAdapters`).
pub(crate) fn plugin_provider_rows(
    plugins: &[crate::plugins::panel::Summary],
    providers: &ProviderSettings,
    doc: &serde_json::Map<String, Value>,
    catalog: &crate::models::ModelCatalog,
) -> Vec<Value> {
    let mut rows = Vec::new();
    for plugin in plugins.iter().filter(|p| p.enabled) {
        for adapter in &plugin.provider_adapters {
            let Some(id) = adapter.get("id").and_then(Value::as_str) else { continue };
            let label = adapter
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(&plugin.name);
            let base_url = adapter
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("");
            let raw_key = providers.has_key(id);
            let has_key = raw_key == Some(true)
                || crate::providers::env_key_present(doc, id);
            let has_key_field = has_key.then_some(true).or(raw_key);
            let available = provider_available(
                doc,
                id,
                has_key,
                catalog,
                &|binary| providers.cli_ready_for(binary),
            );
            // Plugin adapters have no live model catalog: never expose their declared manifest
            // ids in the picker. Only ids from a real detected catalog travel, when available.
            let models = if available {
                catalog.models_for(id)
            } else {
                Vec::new()
            };
            let selected_model = providers.selected.model.trim();
            let default_model = if available
                && providers.selected.provider == id
                && !selected_model.is_empty()
                && models.iter().any(|model| model == selected_model)
            {
                selected_model.to_owned()
            } else {
                String::new()
            };
            rows.push(serde_json::json!({
                "id": id,
                "label": label,
                "kind": "openai",
                "baseUrl": base_url,
                "editableBaseUrl": false,
                "customUrl": true,
                "keyRequired": true,
                "available": available,
                "defaultModel": default_model,
                "models": models,
                "keyPlaceholder": "API key",
                "docsUrl": "",
                "efforts": [],
                "effortSupported": false,
                "contextTokens": Value::Null,
                "billed": Value::Null,
                "sessionHeader": Value::Null,
                "hasKey": has_key_field,
                "pluginId": plugin.id,
            }));
        }
    }
    rows
}

/// The user-defined provider with this id, when the settings register one (`customProviders`).
fn custom_entry<'a>(
    doc: &'a serde_json::Map<String, Value>,
    provider: &str,
) -> Option<&'a Value> {
    doc.get("customProviders")
        .and_then(Value::as_array)?
        .iter()
        .find(|entry| {
            entry.get("id").and_then(Value::as_str).is_some_and(|raw| {
                raw.trim() == provider || normalized_custom_id(raw).as_deref() == Some(provider)
            })
        })
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(|text| text.trim().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The endpoint and key rule of `provider`, from the settings document: `baseUrls[id]` first, then
/// the global `baseUrl` when the provider is the selected one (legacy `baseUrlFor`).
pub fn resolve(settings: &Value, provider: &str) -> Option<ProviderInfo> {
    settings
        .as_object()
        .and_then(|doc| resolve_doc(doc, provider))
}

pub fn resolve_doc(settings: &serde_json::Map<String, Value>, provider: &str) -> Option<ProviderInfo> {
    let selected = settings
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("");
    let saved = settings
        .get("baseUrls")
        .and_then(Value::as_object)
        .and_then(|urls| urls.get(provider))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let global = if provider == selected {
        settings
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    } else {
        ""
    };
    let user = if saved.is_empty() { global } else { saved };
    if let Some(preset) = ada_llm::find(provider) {
        let base = if preset.id == "local" {
            let endpoint = settings
                .get("localEndpoint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|endpoint| !endpoint.is_empty());
            match endpoint {
                Some(endpoint) => crate::local::r2::openai_base_url(endpoint),
                None if preset.editable_base_url && !user.is_empty() => user.to_owned(),
                None => preset.base_url.to_owned(),
            }
        } else if preset.editable_base_url && !user.is_empty() {
            user.to_owned()
        } else {
            preset.base_url.to_owned()
        };
        // The local provider uses the endpoint's single model: `localModel`. Every other built-in
        // provider gets its model list and metadata from the runtime model catalog.
        let (default_model, models) = if preset.id == "local" {
            local_models(settings)
        } else {
            (String::new(), Vec::new())
        };
        return Some(ProviderInfo {
            id: preset.id.to_owned(),
            label: if preset.id == "custom" {
                custom_name(settings)
            } else {
                preset.label.to_owned()
            },
            base_url: normalize_base_url(&base),
            key_required: preset.key_required,
            default_model,
            models,
            efforts: Vec::new(),
            context_tokens: None,
            session_header: preset.session_header,
        });
    }
    let entry = custom_entry(settings, provider)?;
    let models = strings(entry.get("models"));
    let mut label = entry
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if label.is_empty() {
        label = provider;
    }
    // No `models.first()` default: only an explicit saved selection for this same provider and
    // present in its declared list is mirrored back.
    let selected_model = settings
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let selected_provider = settings
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim);
    let default_model = if selected_provider == Some(provider)
        && selected_model.is_some_and(|model| models.iter().any(|listed| listed == model))
    {
        selected_model.unwrap_or_default().to_owned()
    } else {
        String::new()
    };
    Some(ProviderInfo {
        id: provider.to_owned(),
        label: label.to_owned(),
        base_url: normalize_base_url(
            entry.get("baseUrl").and_then(Value::as_str).unwrap_or(""),
        ),
        // `customProviderPreset`: a user endpoint is called with its own key.
        key_required: true,
        default_model,
        models,
        efforts: strings(entry.get("efforts")),
        context_tokens: entry.get("contextTokens").and_then(Value::as_u64),
        session_header: None,
    })
}

/// The local provider's model list: the `localModel` selected in Settings, or empty.
pub(crate) fn local_models(
    settings: &serde_json::Map<String, Value>,
) -> (String, Vec<String>) {
    let named = settings
        .get("localModel")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if named.is_empty() {
        (String::new(), Vec::new())
    } else {
        (named.to_owned(), vec![named.to_owned()])
    }
}

/// Whether a provider id names something the settings can call: the catalog or a registered one.
pub fn known(settings: &Value, provider: &str) -> bool {
    resolve(settings, provider).is_some()
}

/// The configured small model (`smallModelProvider` + `smallModel`), the model the legacy uses
/// for the recap and the goal audit (`runner.ts:480`).
pub fn small_model(settings: &Value) -> Option<(String, String)> {
    let provider = settings
        .get("smallModelProvider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let info = resolve(settings, provider)?;
    let named = settings
        .get("smallModel")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let model = if named.is_empty() {
        info.default_model
    } else {
        named.to_owned()
    };
    (!model.trim().is_empty()).then(|| (provider.to_owned(), model))
}

pub fn validate_slot(id: &str) -> Result<SecretSlot, CommandError> {
    SecretSlot::parse(id).ok_or_else(|| input_error("slot", "unknown secret slot"))
}

fn secret_outcome(action: &'static str, slot: SecretSlot) -> Outcome {
    Outcome {
        action,
        id: slot.id().into(),
        label: slot.id().into(),
        project_id: None,
        created_folder: None,
        path: None,
    }
}

fn input_error(field: &'static str, message: &str) -> CommandError {
    CommandError::Input {
        field,
        message: message.into(),
    }
}

pub fn validate_provider(id: &str) -> Result<&'static ProviderPreset, CommandError> {
    ada_llm::find(id).ok_or_else(|| input_error("provider", "unknown provider"))
}

pub fn validate_model(_preset: &ProviderPreset, model: &str) -> Result<(), CommandError> {
    if model.trim().is_empty() {
        return Err(input_error("model", "model must not be blank"));
    }
    Ok(())
}

/// The same rule over a resolved provider. Model availability is dynamic (runtime catalog), so
/// validation only checks that the id is present and bounded; it never contradicts a refreshed list.
pub fn validate_info_model(_info: &ProviderInfo, model: &str) -> Result<(), CommandError> {
    if model.trim().is_empty() {
        return Err(input_error("model", "model must not be blank"));
    }
    if model.chars().count() > 200 {
        return Err(input_error("model", "model is too long"));
    }
    Ok(())
}

// No Serialize or secret-bearing Debug output on command input.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKeySet {
    pub provider: String,
    pub key: String,
}

impl std::fmt::Debug for ProviderKeySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderKeySet")
            .field("key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKeyClear {
    pub provider: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretKeySet {
    pub slot: String,
    pub key: String,
}

impl std::fmt::Debug for SecretKeySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretKeySet")
            .field("key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretKeyClear {
    pub slot: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsProviderSet {
    pub provider: String,
    pub model: String,
}

#[derive(Debug)]
pub enum ProviderCommand {
    KeySet(ProviderKeySet),
    KeyClear(ProviderKeyClear),
    ProviderSet(SettingsProviderSet),
    SecretSet(SecretKeySet),
    SecretClear(SecretKeyClear),
}

impl ProviderCommand {
    pub fn parse(action: &str, data: Value) -> Result<Self, CommandError> {
        // Serde errors can quote invalid values, so never include their payload in diagnostics.
        fn parse<T: serde::de::DeserializeOwned>(data: Value) -> Result<T, CommandError> {
            serde_json::from_value(data)
                .map_err(|_| CommandError::Malformed("invalid provider command fields".into()))
        }
        match action {
            KEY_SET => parse(data).map(Self::KeySet),
            KEY_CLEAR => parse(data).map(Self::KeyClear),
            PROVIDER_SET => parse(data).map(Self::ProviderSet),
            SECRET_SET => parse(data).map(Self::SecretSet),
            SECRET_CLEAR => parse(data).map(Self::SecretClear),
            _ => Err(CommandError::UnknownRequest(action.into())),
        }
    }
}

