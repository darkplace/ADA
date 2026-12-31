//! Provider preferences, credential presence and typed commands. No key values cross snapshots.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock,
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

/// Where one resolved provider credential came from. Never carries a secret value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CredentialSource {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "settings-env")]
    SettingsEnv,
    #[serde(rename = "keyring")]
    Keyring,
    #[serde(rename = "env")]
    Env,
    #[serde(rename = "cli-auth")]
    CliAuth,
}

impl CredentialSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SettingsEnv => "settings-env",
            Self::Keyring => "keyring",
            Self::Env => "env",
            Self::CliAuth => "cli-auth",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "none" => Some(Self::None),
            "settings-env" => Some(Self::SettingsEnv),
            "keyring" => Some(Self::Keyring),
            "env" => Some(Self::Env),
            "cli-auth" => Some(Self::CliAuth),
            _ => None,
        }
    }
}

impl std::fmt::Display for CredentialSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Non-secret state of one provider credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CredentialState {
    #[default]
    #[serde(rename = "missing")]
    Missing,
    #[serde(rename = "present")]
    Present,
    #[serde(rename = "rejected")]
    Rejected,
}

impl CredentialState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Present => "present",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "missing" => Some(Self::Missing),
            "present" => Some(Self::Present),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

impl std::fmt::Display for CredentialState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The single resolved credential and its non-secret source. The value is redacted from `Debug`
/// and never logged or serialized.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedCredential {
    pub value: String,
    pub source: CredentialSource,
}

impl std::fmt::Debug for ResolvedCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedCredential")
            .field("value", &"[REDACTED]")
            .field("source", &self.source)
            .finish()
    }
}

/// In-memory fingerprint of one credential (provider + source + value). Never serialized, logged
/// or shown; used only to detect that the stored credential changed after a rejection.
pub(crate) fn credential_fingerprint(
    provider: &str,
    source: CredentialSource,
    value: &str,
) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in provider
        .as_bytes()
        .iter()
        .chain(b"\0")
        .chain(source.as_str().as_bytes())
        .chain(b"\0")
        .chain(value.as_bytes())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// One provider's credential fact. The optional fingerprint stays in memory only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialFact {
    pub source: CredentialSource,
    pub state: CredentialState,
    pub(crate) rejected_fingerprint: Option<u64>,
}

impl Default for CredentialFact {
    fn default() -> Self {
        Self {
            source: CredentialSource::None,
            state: CredentialState::Missing,
            rejected_fingerprint: None,
        }
    }
}

/// Shared per-provider credential facts. Cloned handles share the same in-memory map between the
/// shell (`ProviderSettings`) and worker turns (`ChatHost`).
#[derive(Clone, Default)]
pub struct CredentialStore {
    inner: Arc<Mutex<BTreeMap<String, CredentialFact>>>,
}

impl std::fmt::Debug for CredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut out = f.debug_map();
        for (provider, fact) in map.iter() {
            out.entry(provider, &(fact.source, fact.state));
        }
        out.finish()
    }
}

impl CredentialStore {
    pub(crate) fn fact_for(
        &self,
        provider: &str,
        resolved: Option<&ResolvedCredential>,
    ) -> CredentialFact {
        let mut map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(resolved) = resolved else {
            map.remove(provider);
            return CredentialFact::default();
        };
        let fingerprint = credential_fingerprint(provider, resolved.source, &resolved.value);
        let rejected = map
            .get(provider)
            .filter(|fact| {
                fact.state == CredentialState::Rejected
                    && fact.source == resolved.source
                    && fact.rejected_fingerprint == Some(fingerprint)
            })
            .map(|_| fingerprint);
        let fact = CredentialFact {
            source: resolved.source,
            state: if rejected.is_some() {
                CredentialState::Rejected
            } else {
                CredentialState::Present
            },
            rejected_fingerprint: rejected,
        };
        map.insert(provider.to_owned(), fact);
        fact
    }

    pub(crate) fn mark_rejected(
        &self,
        provider: &str,
        source: CredentialSource,
        fingerprint: u64,
    ) {
        let mut map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(
            provider.to_owned(),
            CredentialFact {
                source,
                state: CredentialState::Rejected,
                rejected_fingerprint: Some(fingerprint),
            },
        );
    }

    pub(crate) fn mark_accepted(
        &self,
        provider: &str,
        source: CredentialSource,
        fingerprint: u64,
    ) {
        let mut map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = map.get(provider)
            && existing.state == CredentialState::Rejected
            && existing.rejected_fingerprint.is_some_and(|rejected| rejected != fingerprint)
        {
            return;
        }
        map.insert(
            provider.to_owned(),
            CredentialFact {
                source,
                state: CredentialState::Present,
                rejected_fingerprint: None,
            },
        );
    }

    pub(crate) fn invalidate(&self, provider: &str) {
        let mut map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        map.remove(provider);
    }

    pub(crate) fn retain_present(&self, present: &BTreeSet<String>) {
        let mut map = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        map.retain(|provider, _| present.contains(provider));
    }
}

/// Actionable, non-secret text for a rejected credential: names the provider, the source label
/// and the fix. Never includes the provider body or any secret value.
pub(crate) fn auth_rejection_message(
    provider: &str,
    source: CredentialSource,
    status: Option<u16>,
) -> String {
    let label = ada_llm::find(provider)
        .map(|preset| preset.label)
        .unwrap_or(provider);
    let status_text = status.map(|code| format!(" (HTTP {code})")).unwrap_or_default();
    if provider == "opencode" {
        return format!(
            "The OpenCode Zen Console key is not valid{status_text} (source: {}). Set or refresh a valid Console API key in Settings > Providers, or switch to another provider or model. Paid OpenCode models require a Console key; free models only run inside the OpenCode CLI.",
            source.as_str()
        );
    }
    match source {
        CredentialSource::SettingsEnv => format!(
            "{label}'s API key from the settings {{env:...}} reference was rejected{status_text}. Update the referenced environment variable or set a new API key in Settings > Providers."
        ),
        CredentialSource::Keyring => format!(
            "{label}'s saved key was rejected{status_text} from the keyring. Replace or clear the saved key in Settings > Providers."
        ),
        CredentialSource::Env => format!(
            "{label}'s API key from its environment variable was rejected{status_text}. Update that environment variable or set a new API key in Settings > Providers."
        ),
        CredentialSource::CliAuth => format!(
            "{label}'s CLI sign-in credential was rejected{status_text}. Sign in again with the {label} CLI or configure its API key in Settings > Providers."
        ),
        CredentialSource::None => format!(
            "{label} has no configured credential{status_text}. Sign in to {label} or configure its API key in Settings > Providers."
        ),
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
    /// Shared per-provider credential facts (never secret values or serialized fingerprints).
    credential_state: CredentialStore,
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
    let catalog = crate::models::ModelCatalog::for_store(store);
    let model = model.as_deref().map(str::trim).filter(|model| !model.is_empty());
    let Some(model) = model else {
        return Ok(ProviderSelection {
            provider: info.id,
            model: String::new(),
        });
    };
    let selection = ProviderSelection {
        provider: info.id,
        model: model.into(),
    };
    let healed = crate::pair::effective_selection_pair(&selection, &catalog);
    if healed.model == selection.model {
        return Ok(healed);
    }
    // The CLI chain-head exception may keep a runtime model, but never one the pair rule
    // rejects for its provider (a refreshed catalog is authoritative).
    let chain = &loaded.doc["orchestratorChain"];
    let cli_primary = chain
        .as_array()
        .and_then(|a| a.first())
        .is_some_and(|head| {
            head.get("runtime").is_some()
                && head["provider"] == selection.provider
                && head["model"] == selection.model
        });
    if cli_primary
        && crate::pair::model_compatible(&selection.provider, &selection.model, &catalog)
        && crate::workspace::validate_chain_in(
            "orchestratorChain",
            chain,
            Some(&loaded.doc),
            Some(&catalog),
        )
        .is_ok()
    {
        return Ok(selection);
    }
    Ok(healed)
}

/// Where credential presence and key resolution may look besides the keyring. `live` reads the
/// process environment and the real home CLI auth files; tests inject `none` or a temporary home.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeySources {
    pub env_vars: bool,
    pub home: Option<PathBuf>,
    /// Shared credential facts for turns started by the host; absent in isolated unit tests.
    pub credential_store: Option<CredentialStore>,
}

impl KeySources {
    pub(crate) fn live() -> Self {
        Self {
            env_vars: true,
            home: home_dir(),
            credential_store: None,
        }
    }

    pub(crate) fn none() -> Self {
        Self::default()
    }


    pub(crate) fn with_credential_store(mut self, store: CredentialStore) -> Self {
        self.credential_store = Some(store);
        self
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
    let ring = keyring.as_deref().ok();
    let custom_ids = custom_provider_ids(settings);
    let mut provider_ids: Vec<String> = ada_llm::catalog()
        .iter()
        .map(|provider| provider.id.to_owned())
        .collect();
    provider_ids.extend(custom_ids);
    for id in provider_ids {
        let resolved = resolve_credential_doc_with(settings, ring, &id, env, cli_auth);
        let result = keyring
            .as_deref()
            .map_err(Clone::clone)
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &provider_account(&id)));
        match result {
            Ok(_) => {
                presence.insert(id, Some(resolved.is_some()));
            }
            Err(error) => {
                fail(&error, &mut status);
                presence.insert(id, resolved.as_ref().map(|_| true));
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
            credential_state: CredentialStore::default(),
        };
        settings.refresh_presence();
        settings
    }

    pub fn refresh_presence(&mut self) {
        self.refresh_presence_for(&serde_json::Map::new());
    }

    /// Refreshes presence from the shared credential resolver for the built-in catalog, valid
    /// `settings.customProviders` entries (`custom:<id>`) and secret slots, and drops stale facts
    /// for providers that no longer resolve a credential.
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
        self.retain_credential_facts_for_presence();
    }

    /// Drops cached facts for providers no longer present after a staged presence refresh.
    pub(crate) fn retain_credential_facts_for_presence(&mut self) {
        let present: BTreeSet<String> = self
            .presence
            .iter()
            .filter_map(|(provider, present)| (*present == Some(true)).then(|| provider.clone()))
            .collect();
        self.credential_state.retain_present(&present);
    }

    /// Shared credential facts for the shell and worker turns.
    pub(crate) fn credential_store(&self) -> CredentialStore {
        self.credential_state.clone()
    }

    /// The shared credential fact for `provider` under `settings`, re-resolving the credential and
    /// resetting a `Rejected` state when the value or source changed.
    pub(crate) fn credential_fact(
        &self,
        settings: &serde_json::Map<String, Value>,
        provider: &str,
        sources: &KeySources,
    ) -> CredentialFact {
        let resolved = resolve_credential_doc_with(
            settings,
            self.ring().ok(),
            provider,
            &|name| {
                if sources.env_vars {
                    std::env::var(name).ok()
                } else {
                    None
                }
            },
            &|id| cli_auth_key_for_sources(sources, id),
        );
        self.credential_state.fact_for(provider, resolved.as_ref())
    }

    pub(crate) fn credential_fact_for(
        &self,
        settings: &serde_json::Map<String, Value>,
        provider: &str,
    ) -> CredentialFact {
        self.credential_fact(settings, provider, &self.sources)
    }

    pub(crate) fn resolve_credential_for(
        &self,
        settings: &serde_json::Map<String, Value>,
        provider: &str,
    ) -> Option<ResolvedCredential> {
        resolve_credential_doc_with(
            settings,
            self.ring().ok(),
            provider,
            &|name| {
                if self.sources.env_vars {
                    std::env::var(name).ok()
                } else {
                    None
                }
            },
            &|id| cli_auth_key_for_sources(&self.sources, id),
        )
    }

    #[allow(dead_code)]
    pub(crate) fn mark_credential_rejected(
        &mut self,
        provider: &str,
        source: CredentialSource,
        fingerprint: u64,
    ) {
        self.credential_state
            .mark_rejected(provider, source, fingerprint);
    }

    #[allow(dead_code)]
    pub(crate) fn mark_credential_accepted(
        &mut self,
        provider: &str,
        source: CredentialSource,
        fingerprint: u64,
    ) {
        self.credential_state
            .mark_accepted(provider, source, fingerprint);
    }

    pub(crate) fn invalidate_credential(&mut self, provider: &str) {
        self.credential_state.invalidate(provider);
    }

    /// Invalidates the credential state of every provider whose sources or selection changed
    /// between two settings documents.
    pub(crate) fn invalidate_for_settings(
        &mut self,
        previous: &serde_json::Map<String, Value>,
        next: &serde_json::Map<String, Value>,
    ) {
        let mut affected = BTreeSet::new();
        for map_key in ["apiKeys", "providerKeys"] {
            let empty = serde_json::Map::new();
            let old = previous
                .get(map_key)
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let new = next
                .get(map_key)
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let mut keys: BTreeSet<&String> = old.keys().collect();
            keys.extend(new.keys());
            for key in keys {
                if old.get(key) != new.get(key) {
                    affected.insert(key.clone());
                }
            }
        }
        let custom = |doc: &serde_json::Map<String, Value>| {
            let mut map = BTreeMap::new();
            if let Some(entries) = doc.get("customProviders").and_then(Value::as_array) {
                for entry in entries {
                    if let Some(id) = custom_provider_id_for_entry(entry) {
                        map.insert(id, entry.clone());
                    }
                }
            }
            map
        };
        let old_custom = custom(previous);
        let new_custom = custom(next);
        let mut custom_ids: BTreeSet<String> = old_custom.keys().cloned().collect();
        custom_ids.extend(new_custom.keys().cloned());
        for id in custom_ids {
            if old_custom.get(&id) != new_custom.get(&id) {
                affected.insert(id);
            }
        }
        let old_provider = previous
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let new_provider = next
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let old_model = previous
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let new_model = next
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if old_provider != new_provider || old_model != new_model {
            affected.insert(old_provider.to_owned());
            affected.insert(new_provider.to_owned());
        }
        for provider in affected {
            if !provider.is_empty() {
                self.credential_state.invalidate(&provider);
            }
        }
    }

    /// Applies one authenticated probe result (`ada.provider.models` reply) to the shared facts.
    pub(crate) fn apply_probe_state(
        &mut self,
        settings: &serde_json::Map<String, Value>,
        provider: &str,
        source: CredentialSource,
        state: CredentialState,
    ) {
        let resolved = self.resolve_credential_for(settings, provider);
        match (resolved, state) {
            (Some(resolved), CredentialState::Rejected) if resolved.source == source => {
                let fingerprint =
                    credential_fingerprint(provider, resolved.source, &resolved.value);
                self.credential_state
                    .mark_rejected(provider, resolved.source, fingerprint);
            }
            (Some(resolved), CredentialState::Present) if resolved.source == source => {
                let fingerprint =
                    credential_fingerprint(provider, resolved.source, &resolved.value);
                self.credential_state
                    .mark_accepted(provider, resolved.source, fingerprint);
            }
            (None, CredentialState::Missing) => self.credential_state.invalidate(provider),
            _ => {}
        }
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

    /// Cached presence for `provider`, falling back to a live resolver read when a custom provider
    /// has not been refreshed yet.
    pub(crate) fn has_key(&self, provider: &str) -> Option<bool> {
        if let Some(cached) = self.presence.get(provider) {
            return *cached;
        }
        let resolved = resolve_credential(&Value::Null, self.ring().ok(), provider, &self.sources);
        match self
            .ring()
            .and_then(|ring| ring.contains(KEYRING_SERVICE, &provider_account(provider)))
        {
            Ok(_) => Some(resolved.is_some()),
            Err(_) if resolved.is_some() => Some(true),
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
                let fact = self.credential_fact_for(&loaded.doc, &info.id);
                if fact.state == CredentialState::Rejected {
                    return Err(input_error(
                        "provider",
                        &auth_rejection_message(&info.id, fact.source, None),
                    ));
                }
                let has_key = fact.state != CredentialState::Missing
                    || self.has_key(&info.id) == Some(true)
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
                if let Some(refusal) = pair_refusal(&info.id, model, &catalog) {
                    return Err(input_error("model", refusal));
                }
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
                let previous_provider = self.selected.provider.clone();
                store.settings().set_many(&rows, env.now_ms)?;
                self.selected = selection;
                self.invalidate_credential(&previous_provider);
                self.invalidate_credential(&info.id);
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
                self.credential_state.invalidate(provider);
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
fn settings_secret_reference_doc(
    doc: &serde_json::Map<String, Value>,
    provider: &str,
) -> Option<String> {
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
            normalized_custom_id(raw).is_some()
                && (raw.trim() == provider
                    || format!("custom:{}", raw.trim()) == provider
                    || normalized_custom_id(raw).as_deref() == Some(provider))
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

fn settings_secret_reference(settings: &Value, provider: &str) -> Option<String> {
    settings_secret_reference_doc(settings.as_object()?, provider)
}

/// Resolves the one credential for `provider` with the shared precedence: settings `{env:NAME}`
/// reference, keyring `<provider>.key`, provider environment variable (`OPENCODE_API_KEY`,
/// `COMMAND_CODE_API_KEY`, `FREELLMAPI_API_KEY`) and, only for Command Code, its CLI auth file
/// (`~/.commandcode/auth.json`, `apiKey` or `token`). Never reuses another provider's slot.
/// `None` means no `Authorization` header may be sent (never a placeholder). The value never
/// leaves the HTTP/capability layer and is redacted from `Debug`.
pub(crate) fn resolve_credential(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<ResolvedCredential> {
    resolve_credential_sources(settings, keyring, provider, sources)
}

fn resolve_credential_sources(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<ResolvedCredential> {
    let env = |name: &str| {
        if sources.env_vars {
            std::env::var(name).ok()
        } else {
            None
        }
    };
    let cli_auth = |id: &str| cli_auth_key_for_sources(sources, id);
    resolve_credential_with(settings, keyring, provider, &env, &cli_auth)
}

fn resolve_credential_with<F, G>(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    env: &F,
    cli_auth: &G,
) -> Option<ResolvedCredential>
where
    F: Fn(&str) -> Option<String>,
    G: Fn(&str) -> Option<String>,
{
    resolve_credential_doc_with(
        settings.as_object()?,
        keyring,
        provider,
        env,
        cli_auth,
    )
}

fn resolve_credential_doc_with<F, G>(
    doc: &serde_json::Map<String, Value>,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    env: &F,
    cli_auth: &G,
) -> Option<ResolvedCredential>
where
    F: Fn(&str) -> Option<String>,
    G: Fn(&str) -> Option<String>,
{
    if let Some(value) = settings_secret_reference_doc(doc, provider)
        .and_then(|raw| resolve_env_reference(&raw, env))
    {
        return Some(ResolvedCredential {
            value,
            source: CredentialSource::SettingsEnv,
        });
    }
    if let Some(value) = keyring
        .and_then(|ring| ring.get(KEYRING_SERVICE, &provider_account(provider)).ok())
        .flatten()
        .and_then(|raw| resolve_secret_value(&raw, env))
    {
        return Some(ResolvedCredential {
            value,
            source: CredentialSource::Keyring,
        });
    }
    if let Some(value) = provider_env_key_with(provider, env) {
        return Some(ResolvedCredential {
            value,
            source: CredentialSource::Env,
        });
    }
    cli_auth(provider).map(|value| ResolvedCredential {
        value,
        source: CredentialSource::CliAuth,
    })
}

/// The API key configured for `provider` (compatibility wrapper over [`resolve_credential`]).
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

/// Same as [`configured_key`] but keeps the non-secret origin.
pub(crate) fn configured_key_with_source(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
) -> Option<ResolvedCredential> {
    configured_key_with_source_in(settings, keyring, provider, &KeySources::live())
}

pub(crate) fn configured_key_with_source_in(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<ResolvedCredential> {
    resolve_credential(settings, keyring, provider, sources)
}

pub(crate) fn configured_key_with_sources(
    settings: &Value,
    keyring: Option<&dyn Keyring>,
    provider: &str,
    sources: &KeySources,
) -> Option<String> {
    configured_key_with_source_in(settings, keyring, provider, sources).map(|key| key.value)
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

/// Whether a raw custom-provider id matches a built-in provider id (with or without the
/// `custom:` prefix). Such entries are ignored as custom providers and never override built-in
/// metadata.
pub(crate) fn custom_id_matches_builtin(raw: &str) -> bool {
    let raw = raw.trim();
    let base = raw.strip_prefix("custom:").unwrap_or(raw).trim();
    ada_llm::find(raw).is_some() || ada_llm::find(base).is_some()
}

/// Normalizes a user-defined provider id into `custom:<id>` and refuses blanks, built-in
/// collisions and invalid id tokens.
fn normalized_custom_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "custom:" || custom_id_matches_builtin(raw) {
        return None;
    }
    let id = if raw.starts_with("custom:") {
        raw.to_owned()
    } else {
        format!("custom:{raw}")
    };
    if ada_llm::find(&id).is_some() || ada_domain::ProviderId::new(&id).is_err() {
        return None;
    }
    Some(id)
}

/// Valid normalized `custom:<id>` for one `customProviders` settings entry.
pub(crate) fn custom_provider_id_for_entry(entry: &Value) -> Option<String> {
    entry
        .get("id")
        .and_then(Value::as_str)
        .and_then(normalized_custom_id)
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
        let fact = providers.credential_fact_for(doc, &id);
        let has_key = providers.has_key(&id);
        let has_key = (has_key == Some(true) || crate::providers::env_key_present(doc, &id)).then_some(true).or(has_key);
        let available = fact.state != CredentialState::Rejected
            && provider_available(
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
            && crate::pair::model_compatible(&id, selected_model, catalog)
        {
            selected_model.to_owned()
        } else {
            String::new()
        };
        let open_catalog = crate::pair::is_open_catalog_provider(&id);
        let label = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&id);
        let base_url = normalize_base_url(
            entry.get("baseUrl").and_then(Value::as_str).unwrap_or(""),
        );
        let context_tokens = entry.get("contextTokens").and_then(Value::as_u64);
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
            "efforts": Value::Null,
            "effortSupported": false,
            "contextTokens": context_tokens,
            "billed": Value::Null,
            "sessionHeader": Value::Null,
            "hasKey": has_key,
            "credentialSource": fact.source.as_str(),
            "credentialState": fact.state.as_str(),
            "custom": true,
            "openCatalog": open_catalog,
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
            let fact = providers.credential_fact_for(doc, id);
            let raw_key = providers.has_key(id);
            let has_key = raw_key == Some(true)
                || crate::providers::env_key_present(doc, id);
            let has_key_field = has_key.then_some(true).or(raw_key);
            let available = fact.state != CredentialState::Rejected
                && provider_available(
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
                && crate::pair::model_compatible(id, selected_model, catalog)
            {
                selected_model.to_owned()
            } else {
                String::new()
            };
            let open_catalog = crate::pair::is_open_catalog_provider(id);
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
                "efforts": Value::Null,
                "effortSupported": false,
                "contextTokens": Value::Null,
                "billed": Value::Null,
                "sessionHeader": Value::Null,
                "hasKey": has_key_field,
                "credentialSource": fact.source.as_str(),
                "credentialState": fact.state.as_str(),
                "pluginId": plugin.id,
                "openCatalog": open_catalog,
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
            normalized_custom_id(entry.get("id").and_then(Value::as_str).unwrap_or(""))
                .is_some()
                && entry.get("id").and_then(Value::as_str).is_some_and(|raw| {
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

/// Shared `(provider, model)` refusal over the one pair rule in [`crate::pair`]. A blank model is
/// left to the caller's own "model is required" check.
pub(crate) fn pair_refusal(
    provider: &str,
    model: &str,
    catalog: &crate::models::ModelCatalog,
) -> Option<&'static str> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    if model.chars().count() > crate::pair::MODEL_MAX_CHARS {
        return Some("model is too long");
    }
    if !crate::pair::model_compatible(provider, model, catalog) {
        return Some("model is not in the provider's catalog");
    }
    None
}

/// Heals one stored `(provider, model)` pair against the current catalog: keeps the resolved
/// provider id and clears an incompatible model. `None` for an unknown provider.
pub(crate) fn effective_pair(
    settings: &Value,
    provider: &str,
    model: &str,
    catalog: &crate::models::ModelCatalog,
) -> Option<(String, String)> {
    let info = resolve(settings, provider)?;
    let healed = crate::pair::compatible_model(&info.id, model, catalog);
    Some((info.id, healed))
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

