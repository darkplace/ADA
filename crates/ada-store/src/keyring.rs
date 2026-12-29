use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// Canonical OS-keychain service for ADA credentials on Linux, macOS and Windows.
pub const KEYRING_SERVICE: &str = "ADA";

/// Account name for a provider key (`<provider_id>.key`). OpenRouter keeps its legacy slot.
pub fn provider_account(provider_id: &str) -> String {
    format!("{provider_id}.key")
}

/// The integration and asset secrets the app may keep, by a closed set of slot ids. The keyring
/// account is derived here, never taken from the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SecretSlot {
    Context7,
    Fal,
    Higgsfield,
    ElevenLabs,
    /// The optional Forgejo token the update feed sends, written from About.
    ForgejoToken,
}

impl SecretSlot {
    pub const ALL: [SecretSlot; 5] = [
        Self::Context7,
        Self::Fal,
        Self::Higgsfield,
        Self::ElevenLabs,
        Self::ForgejoToken,
    ];

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.id() == id)
    }

    /// The id the views use.
    pub fn id(self) -> &'static str {
        match self {
            Self::Context7 => "context7",
            Self::Fal => "fal",
            Self::Higgsfield => "higgsfield",
            Self::ElevenLabs => "elevenlabs",
            Self::ForgejoToken => "forgejo.token",
        }
    }

    /// Account under [`KEYRING_SERVICE`]. The feed token keeps the account its change names;
    /// the integration and asset keys keep their derived ones.
    pub fn account(self) -> String {
        match self {
            Self::Context7 => "integration.context7.key".to_owned(),
            Self::ForgejoToken => "forgejo.token".to_owned(),
            other => format!("asset.{}.key", other.id()),
        }
    }
}

/// Secret storage. Implementations must not log secret values.
pub trait Keyring: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeyringError>;
    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeyringError>;
    fn delete(&self, service: &str, account: &str) -> Result<bool, KeyringError>;
    /// Existence without reading the secret when the backend can do it (macOS attributes);
    /// default falls back to `get().is_some()`.
    fn contains(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        Ok(self.get(service, account)?.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyringError {
    #[error("keyring backend: {0}")]
    Backend(String),
    #[error("keyring lock poisoned")]
    Poisoned,
    #[error("keyring service and account must be non-empty")]
    EmptySlot,
    #[error("keyring bundle exceeds the {0} byte limit")]
    TooLarge(usize),
}

/// Process-shared wrapper that caches both secrets and absences per `(service, account)`.
///
/// Clones share the same backend and cache, so every thread that holds one sees the same view.
/// Backend calls run while the cache lock is held: concurrent callers never duplicate a read.
#[derive(Clone)]
pub struct CachedKeyring {
    backend: Arc<dyn Keyring>,
    cache: Arc<Mutex<HashMap<(String, String), CachedEntry>>>,
}

enum CachedEntry {
    Secret(String),
    Absent,
    /// Known to exist (attribute probe) without its secret; a later `get` reads it.
    Present,
}

impl std::fmt::Debug for CachedKeyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self
            .cache
            .lock()
            .map(|guard| guard.len())
            .unwrap_or(0);
        f.debug_struct("CachedKeyring")
            .field("cached", &count)
            .finish()
    }
}

impl CachedKeyring {
    pub fn new(backend: Arc<dyn Keyring>) -> Self {
        Self {
            backend,
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn lock(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<(String, String), CachedEntry>>, KeyringError>
    {
        self.cache.lock().map_err(|_| KeyringError::Poisoned)
    }
}

impl Keyring for CachedKeyring {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeyringError> {
        let key = slot(service, account)?;
        let mut cache = self.lock()?;
        match cache.get(&key) {
            Some(CachedEntry::Secret(secret)) => return Ok(Some(secret.clone())),
            Some(CachedEntry::Absent) => return Ok(None),
            Some(CachedEntry::Present) | None => {}
        }
        let secret = self.backend.get(service, account)?;
        match &secret {
            Some(value) => {
                cache.insert(key, CachedEntry::Secret(value.clone()));
            }
            None => {
                cache.insert(key, CachedEntry::Absent);
            }
        }
        Ok(secret)
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeyringError> {
        let key = slot(service, account)?;
        let mut cache = self.lock()?;
        self.backend.set(service, account, secret)?;
        cache.insert(key, CachedEntry::Secret(secret.to_owned()));
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        let key = slot(service, account)?;
        let mut cache = self.lock()?;
        let deleted = self.backend.delete(service, account)?;
        cache.insert(key, CachedEntry::Absent);
        Ok(deleted)
    }

    fn contains(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        let key = slot(service, account)?;
        let mut cache = self.lock()?;
        match cache.get(&key) {
            Some(CachedEntry::Secret(_)) | Some(CachedEntry::Present) => return Ok(true),
            Some(CachedEntry::Absent) => return Ok(false),
            None => {}
        }
        let present = self.backend.contains(service, account)?;
        cache.insert(
            key,
            if present {
                CachedEntry::Present
            } else {
                CachedEntry::Absent
            },
        );
        Ok(present)
    }
}

type SecretMap = BTreeMap<(String, String), String>;

/// Process-local keyring. Tests use this so they never touch the OS keychain.
#[derive(Default)]
pub struct MemoryKeyring {
    entries: Mutex<SecretMap>,
}

impl MemoryKeyring {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, SecretMap>, KeyringError> {
        self.entries.lock().map_err(|_| KeyringError::Poisoned)
    }
}

impl std::fmt::Debug for MemoryKeyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.lock().map(|guard| guard.len()).unwrap_or(0);
        f.debug_struct("MemoryKeyring")
            .field("entries", &count)
            .finish()
    }
}

impl Keyring for MemoryKeyring {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeyringError> {
        let key = slot(service, account)?;
        Ok(self.lock()?.get(&key).cloned())
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeyringError> {
        let key = slot(service, account)?;
        self.lock()?.insert(key, secret.to_owned());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        let key = slot(service, account)?;
        Ok(self.lock()?.remove(&key).is_some())
    }
}

fn slot(service: &str, account: &str) -> Result<(String, String), KeyringError> {
    if service.is_empty() || account.is_empty() {
        return Err(KeyringError::EmptySlot);
    }
    Ok((service.to_owned(), account.to_owned()))
}

/// Account of the single macOS keychain item that stores every secret as a JSON map.
#[cfg(target_os = "macos")]
pub const BUNDLE_ACCOUNT: &str = "ada.secrets.v1";
/// Maximum serialized size of the macOS bundle; the keychain item is not a blob store.
#[cfg(target_os = "macos")]
pub const BUNDLE_MAX_BYTES: usize = 12 * 1024;

/// macOS keyring: one generic password item holds a JSON map of every secret.
///
/// The bundle is read once and cached in memory; accounts live only in the map.
///
/// The entry backend is injectable so Linux tests can exercise the exact same logic with a
/// counting fake; in production it is [`SecretServiceKeyring`] (the native macOS Keychain).
#[cfg(target_os = "macos")]
pub struct MacBundleKeyring {
    backend: Arc<dyn Keyring>,
    state: Mutex<BundleState>,
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct BundleState {
    loaded: bool,
    map: BTreeMap<String, String>,
}

#[cfg(target_os = "macos")]
impl std::fmt::Debug for MacBundleKeyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (loaded, count) = match self.state.lock() {
            Ok(state) => (state.loaded, state.map.len()),
            Err(_) => (false, 0),
        };
        f.debug_struct("MacBundleKeyring")
            .field("loaded", &loaded)
            .field("entries", &count)
            .finish()
    }
}

#[cfg(target_os = "macos")]
impl MacBundleKeyring {
    pub fn new(backend: Arc<dyn Keyring>) -> Self {
        Self {
            backend,
            state: Mutex::new(BundleState::default()),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, BundleState>, KeyringError> {
        self.state.lock().map_err(|_| KeyringError::Poisoned)
    }
}

#[cfg(target_os = "macos")]
fn bundle_key(service: &str, account: &str) -> Result<String, KeyringError> {
    slot(service, account)?;
    Ok(format!("{service}\u{1f}{account}"))
}

/// Backend errors are replaced by a fixed sentence so no payload or secret can leak.
#[cfg(target_os = "macos")]
fn bundle_backend_error(operation: &str, error: KeyringError) -> KeyringError {
    match error {
        KeyringError::Backend(_) => {
            KeyringError::Backend(format!("keyring bundle {operation}: backend failure"))
        }
        other => other,
    }
}

#[cfg(target_os = "macos")]
fn ensure_bundle_loaded(
    state: &mut BundleState,
    backend: &dyn Keyring,
) -> Result<(), KeyringError> {
    if state.loaded {
        return Ok(());
    }
    match backend.get(KEYRING_SERVICE, BUNDLE_ACCOUNT) {
        Ok(Some(json)) => {
            // Invalid JSON starts from an empty map; the payload is never echoed.
            state.map = serde_json::from_str::<BTreeMap<String, String>>(&json).unwrap_or_default();
            state.loaded = true;
            Ok(())
        }
        Ok(None) => {
            state.loaded = true;
            Ok(())
        }
        Err(error) => Err(bundle_backend_error("load", error)),
    }
}

#[cfg(target_os = "macos")]
fn save_bundle(state: &mut BundleState, backend: &dyn Keyring) -> Result<(), KeyringError> {
    let json = serde_json::to_string(&state.map)
        .map_err(|_| KeyringError::Backend("keyring bundle encode failed".into()))?;
    if json.len() > BUNDLE_MAX_BYTES {
        return Err(KeyringError::TooLarge(BUNDLE_MAX_BYTES));
    }
    backend
        .set(KEYRING_SERVICE, BUNDLE_ACCOUNT, &json)
        .map_err(|error| bundle_backend_error("save", error))
}

#[cfg(target_os = "macos")]
impl Keyring for MacBundleKeyring {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeyringError> {
        let key = bundle_key(service, account)?;
        let mut state = self.lock()?;
        ensure_bundle_loaded(&mut state, self.backend.as_ref())?;
        Ok(state.map.get(&key).cloned())
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeyringError> {
        let key = bundle_key(service, account)?;
        let mut state = self.lock()?;
        ensure_bundle_loaded(&mut state, self.backend.as_ref())?;
        let previous = state.map.insert(key.clone(), secret.to_owned());
        if let Err(error) = save_bundle(&mut state, self.backend.as_ref()) {
            match previous {
                Some(old) => {
                    state.map.insert(key, old);
                }
                None => {
                    state.map.remove(&key);
                }
            }
            return Err(error);
        }
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        let key = bundle_key(service, account)?;
        let mut state = self.lock()?;
        ensure_bundle_loaded(&mut state, self.backend.as_ref())?;
        let Some(previous) = state.map.remove(&key) else {
            return Ok(false);
        };
        if let Err(error) = save_bundle(&mut state, self.backend.as_ref()) {
            state.map.insert(key, previous);
            return Err(error);
        }
        Ok(true)
    }

    fn contains(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        let key = bundle_key(service, account)?;
        let mut state = self.lock()?;
        ensure_bundle_loaded(&mut state, self.backend.as_ref())?;
        Ok(state.map.contains_key(&key))
    }
}


/// The OS credential store adapter. Never falls back to plaintext or memory.
///
/// On Linux it is the synchronous `org.freedesktop.secrets` Secret Service; on macOS the native
/// Keychain; on Windows the Credential Manager. Platforms without a native backend get an honest
/// `Backend` error instead of keyring-rs' mock store. Connection establishment is deferred by
/// keyring-rs until the first operation; startup reads provider presence and reports any
/// connection failure to the app.
#[derive(Debug)]
pub struct SecretServiceKeyring;

impl SecretServiceKeyring {
    pub fn new() -> Result<Self, KeyringError> {
        Self::entry(KEYRING_SERVICE, &provider_account("openrouter"))?;
        Ok(Self)
    }

    #[cfg(target_os = "linux")]
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, KeyringError> {
        slot(service, account)?;
        // Explicit backend: never accidentally use keyring-rs' mock default on Linux.
        let credential =
            keyring::secret_service::SsCredential::new_with_target(None, service, account)
                .map_err(|error| backend_error("initialize", error))?;
        Ok(keyring::Entry::new_with_credential(Box::new(credential)))
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, KeyringError> {
        slot(service, account)?;
        // The target-specific features enable the native store, which is keyring's default here.
        keyring::Entry::new(service, account).map_err(|error| backend_error("initialize", error))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, KeyringError> {
        slot(service, account)?;
        Err(KeyringError::Backend(
            "no native credential store backend on this platform".into(),
        ))
    }
}

impl Keyring for SecretServiceKeyring {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeyringError> {
        match Self::entry(service, account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(backend_error("get", error)),
        }
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeyringError> {
        Self::entry(service, account)?
            .set_password(secret)
            .map_err(|error| backend_error("set", error))
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        match Self::entry(service, account)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(backend_error("delete", error)),
        }
    }

    /// macOS: probe generic-password attributes only (`kSecReturnData` stays false), so checking
    /// presence of an account never asks for permission to read its secret.
    #[cfg(target_os = "macos")]
    fn contains(&self, service: &str, account: &str) -> Result<bool, KeyringError> {
        use security_framework::item::{ItemClass, ItemSearchOptions};

        slot(service, account)?;
        let mut options = ItemSearchOptions::new();
        options.class(ItemClass::generic_password());
        options.service(service);
        options.account(account);
        options.load_attributes(true);
        options.limit(1i64);
        match options.search() {
            Ok(results) => Ok(!results.is_empty()),
            // errSecItemNotFound
            Err(error) if error.code() == -25300 => Ok(false),
            Err(error) => Err(KeyringError::Backend(format!(
                "contains: {BACKEND_LABEL}: lookup failed ({})",
                error.code()
            ))),
        }
    }
}

#[cfg(target_os = "linux")]
const BACKEND_LABEL: &str = "Secret Service";
#[cfg(target_os = "macos")]
const BACKEND_LABEL: &str = "macOS Keychain";
#[cfg(target_os = "windows")]
const BACKEND_LABEL: &str = "Windows Credential Manager";
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const BACKEND_LABEL: &str = "credential store";

// Do not format arbitrary backend payloads: BadEncoding can contain the secret bytes.
fn backend_error(operation: &str, error: keyring::Error) -> KeyringError {
    let reason = match error {
        keyring::Error::PlatformFailure(_) => {
            "connection or operation failed".to_owned()
        }
        keyring::Error::NoStorageAccess(_) => "store is locked or access was denied".to_owned(),
        keyring::Error::NoEntry => "credential not found".to_owned(),
        keyring::Error::BadEncoding(_) => "credential is not UTF-8".to_owned(),
        keyring::Error::TooLong(_, _) => "credential attribute exceeds backend limit".to_owned(),
        keyring::Error::Invalid(_, _) => "invalid credential attribute".to_owned(),
        keyring::Error::Ambiguous(_) => "multiple matching credentials".to_owned(),
        _ => "backend failure".to_owned(),
    };
    KeyringError::Backend(format!("{operation}: {BACKEND_LABEL}: {reason}"))
}
