//! The curated plugin registry (phase P2), ported from `src/main/plugins/registry.ts`: a signed
//! index of plugin versions, the publisher key, and the install that ends in
//! [`PluginStore::install`] with `signed: true`.
//!
//! ## Contract
//!
//! * [`registry_index`] reads the `RegistryIndex` at a `file:` URL or over http(s) and validates
//!   it. It is blocking (30 s timeout, redirects followed as `fetch` did): call it on a worker
//!   thread, never from a render.
//! * [`registry_key`] resolves the publisher key: an explicitly configured key wins; otherwise
//!   `index.pem` is fetched beside the index (the last path segment of the index URL is replaced
//!   by `index.pem`) and cached per index URL for the life of the process. Only a PEM
//!   `-----BEGIN PUBLIC KEY-----` block holding an Ed25519 SPKI key is accepted; a private key, a
//!   certificate, an RSA key or anything else is refused by name.
//! * [`install_from_registry`] verifies, in this order, the plugin and version in the index, the
//!   required `signature` over `<id>@<version>:<sha256>` with that key, the artifact SHA-256, the
//!   archive layout, the manifest (id and version equal to the index entry), and only then calls
//!   the store. Nothing is written under `<dataDir>/plugins` until every check passed, and the
//!   temporary extraction folder is removed on every path, success or failure.
//! * [`registry_settings`] reads the two settings rows the UI edits, `pluginRegistryUrl` and
//!   `pluginTrustedKey` (the legacy names, `pluginsPanel` `plRegistry`/`plKey` in the views), over
//!   the defaults. Both are trimmed; an unreadable settings row reads as "not configured".
//!
//! ## Limits
//!
//! | Item | Limit |
//! | --- | --- |
//! | index body | 8 MiB |
//! | `index.pem` | 64 KiB |
//! | artifact | 100 MiB (the legacy `MAX_ARTIFACT`) |
//! | entries in the archive | 20 000 (the store's digest cap) |
//! | bytes unpacked from the archive | 512 MiB |
//! | `plugins` in the index | 1 000 |
//! | `versions` per plugin | 100 |
//! | index `url` | 4 000 characters |
//! | plugin `name` / `description` | 120 / 1 000 characters |
//! | `sha256` | 64 lowercase hex characters |
//! | `signature` | 40..=1 000 characters, base64 |
//! | `minAppVersion` in the index | 40 characters |
//!
//! The index is strict (`deny_unknown_fields`) at every level, like the legacy zod objects.
//!
//! ## Extraction
//!
//! gzip is decompressed in memory and the tar is walked twice: the first pass reads every header
//! and rejects the whole archive on an absolute path, a Windows drive letter, a `..` component or
//! an entry that is neither a file nor a directory; only the second pass writes anything, and it
//! re-checks each name before `unpack_in` (the same bytes, so there is no window between the two
//! passes). `plugin.json` must sit at the archive root or exactly one folder down.
//!
//! ## Decisions the legacy left open
//!
//! * Signature verification uses `verify_strict` (small-order keys and signatures are refused), so
//!   it is never weaker than Node's `crypto.verify`.
//! * Symlink and hardlink entries are rejected. The legacy only listed names, which lets a
//!   `link -> /` entry followed by `link/etc/x` write outside the temporary folder; the store
//!   never copied symlinks into a plugin anyway, so nothing legitimate is lost.
//! * A total unpacked size and an entry count are enforced; `tar -xzf` had none, and a 100 MiB
//!   gzip bomb fits the artifact cap.
//! * Duplicate plugin ids and duplicate versions inside one plugin are refused: `latest` and an
//!   explicit version would otherwise be ambiguous, and the legacy returned the first match in
//!   readdir order.
//! * `latest` orders by semver (the domain parser), not by `localeCompare`: `1.10.0` is newer than
//!   `1.9.0`. A pre-release sorts below its release.
//! * The index `minAppVersion` is validated for length only and not compared to the app; the
//!   manifest carries the same field and its check already runs in the store.
//! * `index.pem` is trust on first use: whoever can serve the index can serve its key. Only
//!   `pluginTrustedKey` pins the publisher; when it is set, `index.pem` is never fetched.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ada_domain::{
    MAX_DESCRIPTION, MAX_MIN_APP_VERSION, MAX_NAME, Plugin, PluginId, is_semver, parse_version,
};
use ada_store::Store;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, VerifyingKey};
use flate2::read::MultiGzDecoder;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use super::APP_VERSION;
use super::store::{InstallOptions, InstalledPlugin, PluginStore, PluginStoreError};

/// The index file name the key is fetched beside.
pub const KEY_FILE: &str = "index.pem";
/// Legacy `MAX_ARTIFACT`: an artifact larger than this is not read.
pub const MAX_ARTIFACT_BYTES: usize = 100 * 1024 * 1024;
/// The index is small (1 000 plugins of 100 versions is a few hundred KiB); this only stops a
/// server from streaming something enormous into memory.
pub const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
/// A PEM public key is a few lines.
pub const MAX_KEY_BYTES: usize = 64 * 1024;
/// Entries in one archive, matching the store's digest cap.
pub const MAX_ARCHIVE_ENTRIES: usize = 20_000;
/// Total bytes unpacked from one archive.
pub const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;
/// Plugins in one index (legacy `max(1000)`).
pub const MAX_PLUGINS: usize = 1_000;
/// Versions of one plugin (legacy `max(100)`).
pub const MAX_VERSIONS: usize = 100;
/// An index, version or artifact URL longer than this is refused.
pub const MAX_URL: usize = 4_000;
/// Legacy `signature: z.string().min(40).max(1000)`.
pub const MIN_SIGNATURE: usize = 40;
pub const MAX_SIGNATURE: usize = 1_000;
/// The legacy network timeout for the index, the key and the artifact.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// DER prefix of an Ed25519 SubjectPublicKeyInfo: `SEQUENCE { SEQUENCE { OID 1.3.101.112 },
/// BIT STRING }`, 12 bytes, followed by the 32 raw key bytes.
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const PEM_BEGIN: &str = "-----BEGIN PUBLIC KEY-----";
const PEM_END: &str = "-----END PUBLIC KEY-----";

/// One version of a plugin in the index (legacy `RegistryVersion`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryVersion {
    #[serde(deserialize_with = "trimmed")]
    pub version: String,
    /// A tar.gz URL: absolute (`http(s):`/`file:`) or relative to the index URL.
    #[serde(deserialize_with = "trimmed")]
    pub url: String,
    /// SHA-256 of the artifact, lowercase hex.
    #[serde(deserialize_with = "trimmed")]
    pub sha256: String,
    /// Ed25519 signature over `<id>@<version>:<sha256>`, base64. Required to install.
    #[serde(default, deserialize_with = "trimmed_opt")]
    pub signature: Option<String>,
    #[serde(default, deserialize_with = "trimmed_opt")]
    pub min_app_version: Option<String>,
}

/// One plugin in the index (legacy `RegistryPlugin`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryPlugin {
    pub id: PluginId,
    #[serde(deserialize_with = "trimmed")]
    pub name: String,
    #[serde(default, deserialize_with = "trimmed_opt")]
    pub description: Option<String>,
    pub versions: Vec<RegistryVersion>,
}

/// The registry index (legacy `RegistryIndex`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub plugins: Vec<RegistryPlugin>,
}

impl RegistryIndex {
    /// The index version this host understands.
    pub const SCHEMA_VERSION: u32 = 1;

    /// Checks the schema version, the legacy cotas and the formats. Ids and versions must be
    /// unique: an ambiguous index is refused before anything is downloaded.
    pub fn validate(&self) -> Result<(), RegistryError> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err(RegistryError::IndexInvalid {
                message: format!(
                    "schemaVersion {} is not {}",
                    self.schema_version,
                    Self::SCHEMA_VERSION
                ),
            });
        }
        if self.plugins.len() > MAX_PLUGINS {
            return Err(RegistryError::IndexInvalid {
                message: format!("more than {MAX_PLUGINS} plugins"),
            });
        }
        let mut seen_ids = HashSet::new();
        for plugin in &self.plugins {
            if !seen_ids.insert(plugin.id.as_str()) {
                return Err(RegistryError::IndexInvalid {
                    message: format!("plugin {} appears more than once", plugin.id),
                });
            }
            if plugin.name.is_empty() || plugin.name.chars().count() > MAX_NAME {
                return Err(RegistryError::IndexInvalid {
                    message: format!(
                        "plugin {}: name must be 1..{MAX_NAME} characters",
                        plugin.id
                    ),
                });
            }
            if let Some(description) = &plugin.description
                && description.chars().count() > MAX_DESCRIPTION
            {
                return Err(RegistryError::IndexInvalid {
                    message: format!(
                        "plugin {}: description is longer than {MAX_DESCRIPTION} characters",
                        plugin.id
                    ),
                });
            }
            if plugin.versions.is_empty() || plugin.versions.len() > MAX_VERSIONS {
                return Err(RegistryError::IndexInvalid {
                    message: format!("plugin {}: versions must be 1..{MAX_VERSIONS}", plugin.id),
                });
            }
            let mut seen_versions = HashSet::new();
            for version in &plugin.versions {
                if !is_semver(&version.version) {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {}: version {:?} is not semver",
                            plugin.id, version.version
                        ),
                    });
                }
                if !seen_versions.insert(version.version.as_str()) {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {}: version {} appears more than once",
                            plugin.id, version.version
                        ),
                    });
                }
                if version.url.is_empty() || version.url.chars().count() > MAX_URL {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {} {}: url must be 1..{MAX_URL} characters",
                            plugin.id, version.version
                        ),
                    });
                }
                if let Ok(parsed) = Url::parse(&version.url)
                    && !matches!(parsed.scheme(), "http" | "https" | "file")
                {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {} {}: url scheme {} is not http(s) or file",
                            plugin.id,
                            version.version,
                            parsed.scheme()
                        ),
                    });
                }
                if !is_sha256(&version.sha256) {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {} {}: sha256 must be 64 lowercase hex characters",
                            plugin.id, version.version
                        ),
                    });
                }
                if let Some(signature) = &version.signature
                    && !(MIN_SIGNATURE..=MAX_SIGNATURE).contains(&signature.len())
                {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {} {}: signature must be {MIN_SIGNATURE}..={MAX_SIGNATURE} characters",
                            plugin.id, version.version
                        ),
                    });
                }
                if let Some(min) = &version.min_app_version
                    && min.chars().count() > MAX_MIN_APP_VERSION
                {
                    return Err(RegistryError::IndexInvalid {
                        message: format!(
                            "plugin {} {}: minAppVersion is longer than {MAX_MIN_APP_VERSION} characters",
                            plugin.id, version.version
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// The plugin with this id, if the index lists it.
    pub fn plugin(&self, id: &PluginId) -> Option<&RegistryPlugin> {
        self.plugins.iter().find(|plugin| &plugin.id == id)
    }
}

/// The two settings rows that decide where the registry is and who signs it. Both are trimmed;
/// empty means "not configured".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistrySettings {
    /// `pluginRegistryUrl`
    pub url: String,
    /// `pluginTrustedKey`: a PEM SPKI Ed25519 public key, or empty to use `index.pem`.
    pub key: String,
}

/// Failures of the registry. Every one says which check failed and on what.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("{url} is not a registry URL: {reason}")]
    Url { url: String, reason: String },
    #[error("{url} answered HTTP {status}")]
    Fetch { url: String, status: u16 },
    #[error("{url} did not answer within {} s", TIMEOUT.as_secs())]
    Timeout { url: String },
    #[error("{url} could not be read: {message}")]
    Network { url: String, message: String },
    #[error("{path} could not be read: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{url} is larger than {max} bytes")]
    TooLarge { url: String, max: usize },
    #[error("the registry index at {url} is not valid JSON: {source}")]
    IndexJson {
        url: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("the registry index is invalid: {message}")]
    IndexInvalid { message: String },
    #[error("the registry does not list plugin {id}")]
    NoPlugin { id: String },
    #[error("the registry lists no {version} version of plugin {id}")]
    NoVersion { id: String, version: String },
    #[error("plugin {id} has no version")]
    NoVersions { id: String },
    #[error("version {version} of plugin {id} is not signed")]
    VersionUnsigned { id: String, version: String },
    #[error("the publisher key is not an Ed25519 public key in PEM form: {message}")]
    KeyPem { message: String },
    #[error(
        "the signature of plugin {id} version {version} does not verify with the publisher key"
    )]
    Signature { id: String, version: String },
    #[error("the artifact sha256 {actual} does not match the index sha256 {declared}")]
    Checksum { declared: String, actual: String },
    #[error("the artifact is not a readable tar.gz: {source}")]
    Archive {
        #[source]
        source: io::Error,
    },
    #[error("the archive entry {entry} is a {kind}; only files and folders are accepted")]
    ArchiveEntry { entry: String, kind: String },
    #[error("the archive entry {entry} is not a safe path")]
    ArchivePath { entry: String },
    #[error("the archive unpacks to more than {max} bytes")]
    ArchiveTooLarge { max: u64 },
    #[error("the archive has more than {max} entries")]
    TooManyEntries { max: usize },
    #[error("the artifact has no plugin.json at its root or one folder down")]
    NoManifest,
    #[error("the artifact has {count} folders with a plugin.json; exactly one is expected")]
    AmbiguousManifest { count: usize },
    #[error("the plugin manifest {path} is not valid JSON or has an unknown field: {source}")]
    ManifestJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("the plugin manifest is invalid: {message}")]
    ManifestInvalid { message: String },
    #[error("the artifact declares plugin {declared}, not {expected}")]
    ManifestId { declared: String, expected: String },
    #[error("the artifact declares version {declared}, not {expected}")]
    ManifestVersion { declared: String, expected: String },
    #[error(transparent)]
    Database(#[from] ada_store::StoreError),
    #[error(transparent)]
    Store(#[from] PluginStoreError),
}

/// Reads `pluginRegistryUrl` and `pluginTrustedKey` over the settings defaults. A row that is not
/// an object reads as "not configured", as the settings page shows it; a database failure is
/// returned.
pub fn registry_settings(store: &Store) -> Result<RegistrySettings, RegistryError> {
    let stored = match store.settings().get(crate::settings::SETTINGS_KEY)? {
        Some(text) => serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default(),
        None => serde_json::Map::new(),
    };
    let doc = crate::settings::merge(stored);
    let read = |key: &str| {
        doc.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(RegistrySettings {
        url: read("pluginRegistryUrl"),
        key: read("pluginTrustedKey"),
    })
}

/// Whether `value` is an empty setting or an `http(s)`/`file` URL, the rule the legacy settings
/// schema applied to `pluginRegistryUrl`.
pub fn is_registry_url(value: &str) -> bool {
    let text = value.trim();
    if text.is_empty() {
        return true;
    }
    Url::parse(text).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https" | "file"))
}

/// Reads and validates the index at `url` (`file:` or http(s)). Blocking.
pub fn registry_index(url: &str) -> Result<RegistryIndex, RegistryError> {
    let url = url.trim();
    let bytes = load(url, MAX_INDEX_BYTES)?;
    let index: RegistryIndex =
        serde_json::from_slice(&bytes).map_err(|source| RegistryError::IndexJson {
            url: url.to_owned(),
            source,
        })?;
    index.validate()?;
    Ok(index)
}

/// The publisher key for the index at `url`. An explicit key wins; otherwise `index.pem` is
/// fetched beside the index and cached per index URL. Blocking on the first call.
pub fn registry_key(url: &str, configured: &str) -> Result<VerifyingKey, RegistryError> {
    let configured = configured.trim();
    if !configured.is_empty() {
        return public_key(configured);
    }
    let url = url.trim();
    if let Some(pem) = key_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(url)
        .cloned()
    {
        return public_key(&pem);
    }
    let key_url = key_url(url)?;
    let bytes = load(&key_url, MAX_KEY_BYTES)?;
    let pem = String::from_utf8(bytes).map_err(|_| RegistryError::KeyPem {
        message: format!("{key_url} is not UTF-8"),
    })?;
    // Parse before caching: a bad key must not occupy the cache slot for the process.
    let key = public_key(&pem)?;
    key_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(url.to_owned(), pem);
    Ok(key)
}

/// Installs or updates one plugin from the registry.
///
/// `version` selects an exact version; `None` takes the newest by semver. `trusted_key` is the
/// value of `pluginTrustedKey` (empty falls back to `index.pem`). Blocking: index, key and
/// artifact are fetched here, and the store is called once every check passed. On any failure the
/// temporary extraction folder is removed and the installed plugin is untouched.
pub fn install_from_registry(
    url: &str,
    store: &PluginStore,
    id: &PluginId,
    version: Option<&str>,
    trusted_key: &str,
) -> Result<InstalledPlugin, RegistryError> {
    let index = registry_index(url)?;
    let plugin = index
        .plugin(id)
        .ok_or_else(|| RegistryError::NoPlugin { id: id.to_string() })?;
    let chosen = choose_version(id, &plugin.versions, version)?;
    let signature = chosen
        .signature
        .as_deref()
        .ok_or_else(|| RegistryError::VersionUnsigned {
            id: id.to_string(),
            version: chosen.version.clone(),
        })?;

    // The signature is checked before anything is downloaded, as the legacy did and the spec asks.
    let key = registry_key(url, trusted_key)?;
    verify_signature(&key, id, &chosen.version, &chosen.sha256, signature)?;

    let artifact_url = resolve_url(url, &chosen.url)?;
    let bytes = load(&artifact_url, MAX_ARTIFACT_BYTES)?;
    let actual = hex(&Sha256::digest(&bytes));
    if actual != chosen.sha256 {
        return Err(RegistryError::Checksum {
            declared: chosen.sha256.clone(),
            actual,
        });
    }

    let work = WorkDir::create(id)?;
    let extract = work.path().join("plugin");
    fs::create_dir_all(&extract).map_err(|source| RegistryError::Io {
        path: extract.clone(),
        source,
    })?;
    extract_archive(&bytes, &extract)?;
    let root = manifest_root(&extract)?;
    let manifest = read_manifest(&root)?;
    if manifest.id != *id {
        return Err(RegistryError::ManifestId {
            declared: manifest.id.to_string(),
            expected: id.to_string(),
        });
    }
    if manifest.version != chosen.version {
        return Err(RegistryError::ManifestVersion {
            declared: manifest.version,
            expected: chosen.version.clone(),
        });
    }
    Ok(store.install(&root, InstallOptions { signed: true })?)
}

/// The payload the publisher signs: `<id>@<version>:<sha256>`.
pub fn signature_payload(id: &PluginId, version: &str, sha256: &str) -> String {
    format!("{id}@{version}:{sha256}")
}

/// Refuses a signature that does not verify over [`signature_payload`].
fn verify_signature(
    key: &VerifyingKey,
    id: &PluginId,
    version: &str,
    sha256: &str,
    signature: &str,
) -> Result<(), RegistryError> {
    let mismatch = || RegistryError::Signature {
        id: id.to_string(),
        version: version.to_owned(),
    };
    let decoded = STANDARD.decode(signature.trim()).map_err(|_| mismatch())?;
    let bytes: [u8; 64] = decoded.as_slice().try_into().map_err(|_| mismatch())?;
    let signature = Signature::from_bytes(&bytes);
    key.verify_strict(
        signature_payload(id, version, sha256).as_bytes(),
        &signature,
    )
    .map_err(|_| mismatch())
}

/// Parses a PEM `-----BEGIN PUBLIC KEY-----` block holding an Ed25519 SPKI key. Anything else
/// (a private key, an RSA key, a certificate, extra text) is refused.
fn public_key(pem: &str) -> Result<VerifyingKey, RegistryError> {
    let text = pem.trim();
    let body = text
        .strip_prefix(PEM_BEGIN)
        .and_then(|rest| rest.strip_suffix(PEM_END))
        .ok_or_else(|| RegistryError::KeyPem {
            message: format!("expected one {PEM_BEGIN} block, nothing else"),
        })?;
    if body.contains("-----") {
        return Err(RegistryError::KeyPem {
            message: "expected one public key block, nothing else".into(),
        });
    }
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let der = STANDARD
        .decode(compact)
        .map_err(|error| RegistryError::KeyPem {
            message: format!("the base64 body is invalid: {error}"),
        })?;
    if der.len() != ED25519_SPKI_PREFIX.len() + 32
        || der[..ED25519_SPKI_PREFIX.len()] != ED25519_SPKI_PREFIX[..]
    {
        return Err(RegistryError::KeyPem {
            message: "the DER body is not an Ed25519 SubjectPublicKeyInfo".into(),
        });
    }
    let bytes: [u8; 32] =
        der[ED25519_SPKI_PREFIX.len()..]
            .try_into()
            .map_err(|_| RegistryError::KeyPem {
                message: "the key is not 32 bytes".into(),
            })?;
    VerifyingKey::from_bytes(&bytes).map_err(|error| RegistryError::KeyPem {
        message: format!("the key is not a valid curve point: {error}"),
    })
}

/// `index.pem` beside the index: the last path segment of the index URL is replaced.
fn key_url(index_url: &str) -> Result<String, RegistryError> {
    let mut parsed = Url::parse(index_url).map_err(|error| RegistryError::Url {
        url: index_url.to_owned(),
        reason: error.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https" | "file") {
        return Err(RegistryError::Url {
            url: index_url.to_owned(),
            reason: format!("scheme {} is not http(s) or file", parsed.scheme()),
        });
    }
    let path = parsed.path().to_owned();
    let next = match path.rfind('/') {
        Some(last) => format!("{}{KEY_FILE}", &path[..=last]),
        None => KEY_FILE.to_owned(),
    };
    parsed.set_path(&next);
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

/// Resolves a version `url` against the index URL (the legacy `new URL(v.url, url)`).
fn resolve_url(index_url: &str, artifact: &str) -> Result<String, RegistryError> {
    let artifact = artifact.trim();
    if let Ok(parsed) = Url::parse(artifact) {
        if !matches!(parsed.scheme(), "http" | "https" | "file") {
            return Err(RegistryError::Url {
                url: artifact.to_owned(),
                reason: format!("scheme {} is not http(s) or file", parsed.scheme()),
            });
        }
        return Ok(artifact.to_owned());
    }
    let base = Url::parse(index_url.trim()).map_err(|error| RegistryError::Url {
        url: index_url.to_owned(),
        reason: error.to_string(),
    })?;
    let joined = base.join(artifact).map_err(|error| RegistryError::Url {
        url: artifact.to_owned(),
        reason: error.to_string(),
    })?;
    if !matches!(joined.scheme(), "http" | "https" | "file") {
        return Err(RegistryError::Url {
            url: joined.to_string(),
            reason: format!("scheme {} is not http(s) or file", joined.scheme()),
        });
    }
    Ok(joined.to_string())
}

enum Source {
    File(PathBuf),
    Http,
}

fn parse_source(url: &str) -> Result<Source, RegistryError> {
    let text = url.trim();
    if text.is_empty() {
        return Err(RegistryError::Url {
            url: String::new(),
            reason: "empty URL".into(),
        });
    }
    if text.chars().count() > MAX_URL {
        return Err(RegistryError::Url {
            url: text.to_owned(),
            reason: format!("longer than {MAX_URL} characters"),
        });
    }
    let parsed = Url::parse(text).map_err(|error| RegistryError::Url {
        url: text.to_owned(),
        reason: error.to_string(),
    })?;
    match parsed.scheme() {
        "file" => parsed
            .to_file_path()
            .map(Source::File)
            .map_err(|_| RegistryError::Url {
                url: text.to_owned(),
                reason: "a file URL must name a local path".into(),
            }),
        "http" | "https" => Ok(Source::Http),
        other => Err(RegistryError::Url {
            url: text.to_owned(),
            reason: format!("scheme {other} is not http(s) or file"),
        }),
    }
}

/// Reads at most `max` bytes from a `file:` or http(s) URL.
fn load(url: &str, max: usize) -> Result<Vec<u8>, RegistryError> {
    let url = url.trim();
    match parse_source(url)? {
        Source::File(path) => {
            let metadata = fs::metadata(&path).map_err(|source| RegistryError::Io {
                path: path.clone(),
                source,
            })?;
            if metadata.len() > max as u64 {
                return Err(RegistryError::TooLarge {
                    url: url.to_owned(),
                    max,
                });
            }
            fs::read(&path).map_err(|source| RegistryError::Io { path, source })
        }
        Source::Http => fetch(url, max),
    }
}

/// `GET url`, status kept so a non-2xx is reported as the server's answer. Redirects are followed
/// (GitHub artifact URLs redirect once), with the timeout bounded.
fn fetch(url: &str, max: usize) -> Result<Vec<u8>, RegistryError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|error| network_error(url, error))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(RegistryError::Fetch {
            url: url.to_owned(),
            status,
        });
    }
    response
        .body_mut()
        .with_config()
        .limit(max as u64)
        .read_to_vec()
        .map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => RegistryError::TooLarge {
                url: url.to_owned(),
                max,
            },
            other => network_error(url, other),
        })
}

fn network_error(url: &str, error: ureq::Error) -> RegistryError {
    let timed_out = matches!(error, ureq::Error::Timeout(_))
        || matches!(&error, ureq::Error::Io(io) if io.kind() == io::ErrorKind::TimedOut);
    if timed_out {
        RegistryError::Timeout {
            url: url.to_owned(),
        }
    } else {
        RegistryError::Network {
            url: url.to_owned(),
            message: error.to_string(),
        }
    }
}

fn key_cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The version to install: an exact match, or the newest by semver.
fn choose_version<'a>(
    id: &PluginId,
    versions: &'a [RegistryVersion],
    wanted: Option<&str>,
) -> Result<&'a RegistryVersion, RegistryError> {
    if let Some(wanted) = wanted.map(str::trim).filter(|text| !text.is_empty()) {
        return versions
            .iter()
            .find(|version| version.version == wanted)
            .ok_or_else(|| RegistryError::NoVersion {
                id: id.to_string(),
                version: wanted.to_owned(),
            });
    }
    versions
        .iter()
        .max_by(
            |left, right| match (parse_version(&left.version), parse_version(&right.version)) {
                (Some(left), Some(right)) => left.cmp(&right),
                _ => left.version.cmp(&right.version),
            },
        )
        .ok_or_else(|| RegistryError::NoVersions { id: id.to_string() })
}

/// A temporary folder that removes itself however the install ends.
pub(super) struct WorkDir(PathBuf);

impl WorkDir {
    pub(super) fn create(id: &PluginId) -> Result<Self, RegistryError> {
        let path = std::env::temp_dir().join(format!(
            "ada-registry-{}-{}",
            id.as_str(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&path).map_err(|source| RegistryError::Io {
            path: path.clone(),
            source,
        })?;
        crate::platform::fs::set_private_dir_mode(&path).map_err(|source| {
            RegistryError::Io {
                path: path.clone(),
                source,
            }
        })?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Unpacks a tar.gz into `dest` in two passes: every header is checked first, then the archive is
/// read again and each name is checked once more before it is written.
pub(super) fn extract_archive(archive: &[u8], dest: &Path) -> Result<(), RegistryError> {
    scan_archive(archive)?;
    let mut tar = tar::Archive::new(MultiGzDecoder::new(Cursor::new(archive)));
    let entries = tar
        .entries()
        .map_err(|source| RegistryError::Archive { source })?;
    for entry in entries {
        let mut entry = entry.map_err(|source| RegistryError::Archive { source })?;
        let path = entry
            .path()
            .map_err(|source| RegistryError::Archive { source })?
            .into_owned();
        check_entry_path(&path)?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(RegistryError::ArchiveEntry {
                entry: path.display().to_string(),
                kind: format!("{kind:?}"),
            });
        }
        let unpacked = entry
            .unpack_in(dest)
            .map_err(|source| RegistryError::Archive { source })?;
        if !unpacked {
            return Err(RegistryError::ArchivePath {
                entry: path.display().to_string(),
            });
        }
    }
    Ok(())
}

/// The first pass: entry count, total size and every name, with nothing written.
fn scan_archive(archive: &[u8]) -> Result<(), RegistryError> {
    let mut tar = tar::Archive::new(MultiGzDecoder::new(Cursor::new(archive)));
    let entries = tar
        .entries()
        .map_err(|source| RegistryError::Archive { source })?;
    let mut count = 0usize;
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|source| RegistryError::Archive { source })?;
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err(RegistryError::TooManyEntries {
                max: MAX_ARCHIVE_ENTRIES,
            });
        }
        let path = entry
            .path()
            .map_err(|source| RegistryError::Archive { source })?
            .into_owned();
        check_entry_path(&path)?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(RegistryError::ArchiveEntry {
                entry: path.display().to_string(),
                kind: format!("{kind:?}"),
            });
        }
        total = total.saturating_add(entry.size());
        if total > MAX_EXTRACTED_BYTES {
            return Err(RegistryError::ArchiveTooLarge {
                max: MAX_EXTRACTED_BYTES,
            });
        }
    }
    Ok(())
}

/// Absolute, drive-letter, UNC and parent-directory entries are refused, as `tar -tzf` did, and
/// the same check covers link entries and empty names.
fn check_entry_path(path: &Path) -> Result<(), RegistryError> {
    let bytes = crate::platform::fs::os_str_bytes(path.as_os_str());
    let unsafe_path = bytes.is_empty()
        || bytes[0] == b'/'
        || bytes[0] == b'\\'
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || bytes
            .split(|byte| *byte == b'/' || *byte == b'\\')
            .any(|component| component == &b".."[..])
        || bytes.contains(&0u8);
    if unsafe_path {
        return Err(RegistryError::ArchivePath {
            entry: path.display().to_string(),
        });
    }
    Ok(())
}

/// The folder holding `plugin.json`: the archive root, or exactly one folder down.
pub(super) fn manifest_root(extract: &Path) -> Result<PathBuf, RegistryError> {
    if extract.join(Plugin::MANIFEST_FILE).is_file() {
        return Ok(extract.to_path_buf());
    }
    let entries = fs::read_dir(extract).map_err(|source| RegistryError::Io {
        path: extract.to_path_buf(),
        source,
    })?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| RegistryError::Io {
            path: extract.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.is_dir() && path.join(Plugin::MANIFEST_FILE).is_file() {
            found.push(path);
        }
    }
    match found.len() {
        0 => Err(RegistryError::NoManifest),
        1 => Ok(found.remove(0)),
        count => Err(RegistryError::AmbiguousManifest { count }),
    }
}

pub(super) fn read_manifest(root: &Path) -> Result<Plugin, RegistryError> {
    let path = root.join(Plugin::MANIFEST_FILE);
    let raw = fs::read(&path).map_err(|source| RegistryError::Io {
        path: path.clone(),
        source,
    })?;
    let manifest: Plugin =
        serde_json::from_slice(&raw).map_err(|source| RegistryError::ManifestJson {
            path: path.clone(),
            source,
        })?;
    manifest
        .validate_for_app(APP_VERSION)
        .map_err(|error| RegistryError::ManifestInvalid {
            message: error.to_string(),
        })?;
    Ok(manifest)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The legacy schemas trim every string field with `.trim()`.
fn trimmed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(value.trim().to_owned())
}

fn trimmed_opt<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value.map(|text| text.trim().to_owned()))
}
