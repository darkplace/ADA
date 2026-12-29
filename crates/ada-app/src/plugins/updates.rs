//! The GitHub release feed a plugin updates itself from (phase P8), ported from
//! `src/main/plugins/github.ts` and `src/shared/updates.ts`.
//!
//! ## Contract
//!
//! * [`update_channel`] reads the `updateChannel` setting (only `beta` exists; legacy `stable`
//!   reads as `beta`) over the settings defaults. A database failure is returned.
//! * [`check`] asks the feed where a plugin stands: `available`, `latest`, `error` or
//!   `unavailable` (the manifest declares no `update.repo`). A network or feed failure becomes the
//!   `error` status with its reason; the call itself only fails when the plugin is not installed.
//! * [`update`] runs the same feed and ends in [`PluginStore::install`] with `signed: false`. It is
//!   blocking (list, checksum, archive): call it on a worker thread, never from a render.
//!
//! ## The channel
//!
//! Only `beta` exists: it keeps every non-draft release. Legacy `stable` values read as `beta`. The
//! newest by semver wins, with the domain [`Version`] (so `1.10.0` is newer than `1.9.0` and a
//! pre-release sorts below its release). A tag such as `v1.2` is read as `1.2.0` for the comparison.
//!
//! ## The archive
//!
//! The asset is the first `*.tar.gz`/`*.tgz` of the release; a `update.asset` template wins when,
//! after replacing `{version}` with the tag's version, it names one of them exactly (the legacy
//! rule). The SHA-256 comes from `asset.digest` (`sha256:…`, the GitHub API field) or from a
//! `checksum.txt`/`checksums.txt`/`<asset>.sha256` asset parsed `sha256sum` style. No checksum means
//! no install, as in the legacy.
//!
//! The archive is unpacked with the registry's two-pass extractor (no absolute path, no drive
//! letter, no `..`, files and folders only, entry and size caps), `plugin.json` must sit at the
//! root or exactly one folder down, and the manifest id must be the installed plugin's id. Then,
//! and only then, the store swaps the folder in.
//!
//! ## Decisions
//!
//! * The GitHub path is **not signed**. The legacy checked the checksum and the id, nothing else;
//!   the registry stays the signed path and [`super::registry`] rejects an unsigned install. This
//!   module documents the difference instead of pretending otherwise.
//! * The download cap is the registry's 100 MiB. The checksums file is capped at 1 MiB and the
//!   release list at 8 MiB.
//! * A release whose manifest declares a different `version` is accepted: the legacy compared only
//!   the id, and the tag is the release's own name. The store still validates the manifest (id,
//!   semver, `apiVersion`, `minAppVersion`) before copying anything.
//! * [`Fetch`] is the only network seam, so the pure rules and the whole flow are tested against a
//!   canned feed without a socket.
//! * The `accept` header is the legacy one: `application/vnd.github+json` for the API, and
//!   `application/octet-stream` for the asset and checksum downloads, with
//!   `x-github-api-version: 2022-11-28` and the `ADA-plugin-update` user agent.

use std::time::Duration;

use ada_domain::{Plugin, PluginId, PluginUpdate, Version, parse_version};
use ada_store::Store;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::registry::{self, MAX_ARTIFACT_BYTES, RegistryError, TIMEOUT};
use super::store::{InstallOptions, InstalledPlugin, PluginStore, PluginStoreError};

/// The GitHub REST root.
pub const API: &str = "https://api.github.com";
/// The API version header the legacy sent.
pub const API_VERSION: &str = "2022-11-28";
/// The user agent the legacy sent.
pub const USER_AGENT: &str = "ADA-plugin-update";
/// Accept header for the JSON API.
pub const JSON_ACCEPT: &str = "application/vnd.github+json";
/// Accept header for an asset download.
pub const OCTET_ACCEPT: &str = "application/octet-stream";
/// Releases read per repository (legacy `per_page=60`).
pub const MAX_RELEASES: usize = 60;
/// The release list body.
pub const MAX_RELEASE_BYTES: usize = 8 * 1024 * 1024;
/// A checksums file or sidecar.
pub const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;
/// An asset larger than the registry cap is not read (legacy `MAX_ARTIFACT`).
pub const MAX_ASSET_BYTES: usize = MAX_ARTIFACT_BYTES;
/// The setting that decides the channel.
pub const CHANNEL_SETTING: &str = "updateChannel";

/// The release channel: only Beta is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Beta,
}

impl Channel {
    /// Reads the setting value: every stored value, including the retired `stable`, is `beta`.
    pub fn from_setting(_value: &str) -> Self {
        Self::Beta
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Beta => "beta",
        }
    }
}

/// One asset of a release. Only what the update needs is read; GitHub sends more.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Asset {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: String,
    /// The API URL the download goes to (`accept: application/octet-stream`).
    #[serde(default)]
    pub url: String,
    /// GitHub's own digest, `sha256:<hex>`, when the repository publishes one.
    #[serde(default)]
    pub digest: Option<String>,
}

/// One release. `deny_unknown_fields` is deliberately not used: GitHub adds fields over time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Release {
    #[serde(default, rename = "tag_name")]
    pub tag_name: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default, rename = "html_url")]
    pub html_url: Option<String>,
    #[serde(default, deserialize_with = "assets_or_empty")]
    pub assets: Vec<Asset>,
}

/// A `null` asset list reads as empty, so one odd release cannot hide the rest of the feed.
fn assets_or_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Asset>, D::Error> {
    Ok(Option::<Vec<Asset>>::deserialize(deserializer)?.unwrap_or_default())
}

/// The status of [`Check`], lowercase in the reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Available,
    Latest,
    Error,
    Unavailable,
}

/// What `plugins.update.check` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub status: CheckStatus,
    /// The installed version the feed was compared against.
    pub current: String,
    /// The newest version of the channel, when the feed named one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// The release page, for the page's "what changed" link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
    /// Why the feed could not be read, when `status` is `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Check {
    fn new(status: CheckStatus, current: impl Into<String>) -> Self {
        Self {
            status,
            current: current.into(),
            latest: None,
            page_url: None,
            error: None,
        }
    }

    fn latest(current: impl Into<String>) -> Self {
        Self::new(CheckStatus::Latest, current)
    }

    fn unavailable(current: impl Into<String>) -> Self {
        Self::new(CheckStatus::Unavailable, current)
    }

    fn available(
        current: impl Into<String>,
        latest: impl Into<String>,
        page_url: Option<String>,
    ) -> Self {
        Self {
            status: CheckStatus::Available,
            current: current.into(),
            latest: Some(latest.into()),
            page_url,
            error: None,
        }
    }
}

/// What a successful [`update`] did.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub installed: InstalledPlugin,
    pub from: String,
    pub to: String,
    pub page_url: Option<String>,
    pub repo: String,
}

/// Failures of the feed. Every one says what failed; [`Check`] folds them into its `error` status
/// and [`update`] returns them as they are.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("plugin {id} is not installed")]
    NotInstalled { id: String },
    #[error("plugin {id} has no GitHub release feed; it updates from the registry")]
    NoFeed { id: String },
    #[error("the releases of {repo} have no {channel} version")]
    NoRelease { repo: String, channel: String },
    #[error("plugin {id} is already at the newest GitHub release version {latest}")]
    UpToDate {
        id: String,
        current: String,
        latest: String,
    },
    #[error("The release does not publish an installer for this platform.")]
    NoAsset { repo: String, version: String },
    #[error("The release publishes no SHA-256; it is not installed without verification.")]
    NoChecksum { repo: String, asset: String },
    #[error("the {asset} sha256 {actual} does not match the release sha256 {declared}")]
    Checksum {
        asset: String,
        declared: String,
        actual: String,
    },
    #[error("{url} is not an http(s) URL: {reason}")]
    Url { url: String, reason: String },
    #[error("{url} answered HTTP {status}")]
    Status { url: String, status: u16 },
    #[error("{url} did not answer within {} s", TIMEOUT.as_secs())]
    Timeout { url: String },
    #[error("{url} could not be read: {message}")]
    Network { url: String, message: String },
    #[error("{url} is larger than {max} bytes")]
    TooLarge { url: String, max: usize },
    #[error("the release list of {repo} is not valid JSON: {source}")]
    Json {
        repo: String,
        #[source]
        source: serde_json::Error,
    },
    /// The archive rules of the registry (safe paths, caps); the same extractor is reused.
    #[error(transparent)]
    Archive(#[from] RegistryError),
    #[error("the release archive declares plugin {declared}, not {expected}")]
    ManifestId { declared: String, expected: String },
    #[error(transparent)]
    Store(#[from] PluginStoreError),
    #[error(transparent)]
    Database(#[from] ada_store::StoreError),
}

/// The network seam: one GET with an `accept` header. The real implementation is [`HttpFetch`];
/// tests pass a canned feed.
pub trait Fetch: Send + Sync {
    /// Reads at most `max` bytes from `url`, sending `accept`.
    fn get(&self, url: &str, accept: &str, max: usize) -> Result<Vec<u8>, UpdateError>;
}

/// `ureq` over rustls, with the GitHub headers of the legacy.
pub struct HttpFetch;

impl Fetch for HttpFetch {
    fn get(&self, url: &str, accept: &str, max: usize) -> Result<Vec<u8>, UpdateError> {
        let text = url.trim();
        let parsed = Url::parse(text).map_err(|error| UpdateError::Url {
            url: text.to_owned(),
            reason: error.to_string(),
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(UpdateError::Url {
                url: text.to_owned(),
                reason: format!("scheme {} is not http(s)", parsed.scheme()),
            });
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        let mut response = agent
            .get(text)
            .header("accept", accept)
            .header("user-agent", USER_AGENT)
            .header("x-github-api-version", API_VERSION)
            .call()
            .map_err(|error| network_error(text, error))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(UpdateError::Status {
                url: text.to_owned(),
                status,
            });
        }
        response
            .body_mut()
            .with_config()
            .limit(max as u64)
            .read_to_vec()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => UpdateError::TooLarge {
                    url: text.to_owned(),
                    max,
                },
                other => network_error(text, other),
            })
    }
}

fn network_error(url: &str, error: ureq::Error) -> UpdateError {
    use std::io;
    let timed_out = matches!(error, ureq::Error::Timeout(_))
        || matches!(&error, ureq::Error::Io(io) if io.kind() == io::ErrorKind::TimedOut);
    if timed_out {
        UpdateError::Timeout {
            url: url.to_owned(),
        }
    } else {
        UpdateError::Network {
            url: url.to_owned(),
            message: error.to_string(),
        }
    }
}

/// Reads `updateChannel` over the settings defaults. A database failure is returned; a missing or
/// foreign value reads as `beta`, the legacy default.
pub fn update_channel(store: &Store) -> Result<Channel, UpdateError> {
    let stored = match store.settings().get(crate::settings::SETTINGS_KEY)? {
        Some(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default(),
        None => serde_json::Map::new(),
    };
    let doc = crate::settings::merge(stored);
    Ok(Channel::from_setting(
        doc.get(CHANNEL_SETTING)
            .and_then(Value::as_str)
            .unwrap_or_default(),
    ))
}

/// [`check`] with the channel read from the app settings (`updateChannel`).
pub fn check_app(
    plugins: &PluginStore,
    settings: &Store,
    id: &PluginId,
) -> Result<Check, UpdateError> {
    check(plugins, id, update_channel(settings)?)
}

/// `plugins.update.check`: the feed's answer for one installed plugin. Only "not installed" is an
/// error; a feed that cannot be read is `status: error` with its reason.
pub fn check(plugins: &PluginStore, id: &PluginId, channel: Channel) -> Result<Check, UpdateError> {
    check_with(plugins, id, channel, &HttpFetch)
}

/// [`check`] against a given feed.
pub fn check_with(
    plugins: &PluginStore,
    id: &PluginId,
    channel: Channel,
    feed: &dyn Fetch,
) -> Result<Check, UpdateError> {
    let installed = plugins
        .get(id)?
        .ok_or_else(|| UpdateError::NotInstalled { id: id.to_string() })?;
    Ok(check_manifest(&installed.manifest, channel, feed))
}

/// The feed rules of one manifest; never fails, so the page always gets a status.
pub fn check_manifest(manifest: &Plugin, channel: Channel, feed: &dyn Fetch) -> Check {
    let current = manifest.version.clone();
    let Some(update) = &manifest.update else {
        return Check::unavailable(current);
    };
    let releases = match fetch_releases(feed, &update.repo) {
        Ok(releases) => releases,
        Err(error) => {
            let mut check = Check::new(CheckStatus::Error, current);
            check.error = Some(error.to_string());
            return check;
        }
    };
    let Some(release) = pick_release(&releases, channel) else {
        return Check::latest(current);
    };
    let latest = release_version(&release.tag_name);
    // The legacy checked the asset before the version, so a stale release with no asset still
    // reports the asset problem.
    if asset_for(release, update).is_none() {
        let mut check = Check::new(CheckStatus::Error, current);
        check.latest = Some(latest);
        check.page_url = release.html_url.clone();
        check.error = Some(
            UpdateError::NoAsset {
                repo: update.repo.clone(),
                version: release_version(&release.tag_name),
            }
            .to_string(),
        );
        return check;
    }
    if !is_newer(&latest, &current) {
        let mut check = Check::latest(current);
        check.latest = Some(latest);
        return check;
    }
    Check::available(current, latest, release.html_url.clone())
}

/// [`update`] with the channel read from the app settings (`updateChannel`).
pub fn update_app(
    plugins: &PluginStore,
    settings: &Store,
    id: &PluginId,
) -> Result<Outcome, UpdateError> {
    update(plugins, id, update_channel(settings)?)
}

/// `plugins.update` on the GitHub path: check, verify, unpack, install with `signed: false`.
pub fn update(
    plugins: &PluginStore,
    id: &PluginId,
    channel: Channel,
) -> Result<Outcome, UpdateError> {
    update_with(plugins, id, channel, &HttpFetch)
}

/// [`update`] against a given feed.
pub fn update_with(
    plugins: &PluginStore,
    id: &PluginId,
    channel: Channel,
    feed: &dyn Fetch,
) -> Result<Outcome, UpdateError> {
    let installed = plugins
        .get(id)?
        .ok_or_else(|| UpdateError::NotInstalled { id: id.to_string() })?;
    let update = installed
        .manifest
        .update
        .as_ref()
        .ok_or_else(|| UpdateError::NoFeed { id: id.to_string() })?;
    let repo = update.repo.clone();
    let current = installed.manifest.version.clone();
    let releases = fetch_releases(feed, &repo)?;
    let release = pick_release(&releases, channel).ok_or_else(|| UpdateError::NoRelease {
        repo: repo.clone(),
        channel: channel.as_str().to_owned(),
    })?;
    let latest = release_version(&release.tag_name);
    if !is_newer(&latest, &current) {
        return Err(UpdateError::UpToDate {
            id: id.to_string(),
            current,
            latest,
        });
    }
    let asset = asset_for(release, update).ok_or_else(|| UpdateError::NoAsset {
        repo: repo.clone(),
        version: latest.clone(),
    })?;
    let declared = asset_checksum(feed, release, asset).ok_or_else(|| UpdateError::NoChecksum {
        repo: repo.clone(),
        asset: asset.name.clone(),
    })?;
    let bytes = feed.get(&asset.url, OCTET_ACCEPT, MAX_ASSET_BYTES)?;
    let actual = registry::hex(&Sha256::digest(&bytes));
    if actual != declared {
        return Err(UpdateError::Checksum {
            asset: asset.name.clone(),
            declared,
            actual,
        });
    }
    let work = registry::WorkDir::create(id)?;
    let extract = work.path().join("plugin");
    std::fs::create_dir_all(&extract).map_err(|source| RegistryError::Io {
        path: extract.clone(),
        source,
    })?;
    registry::extract_archive(&bytes, &extract)?;
    let root = registry::manifest_root(&extract)?;
    let manifest = registry::read_manifest(&root)?;
    expect_id(&manifest.id, id)?;
    let installed = plugins.install(&root, InstallOptions { signed: false })?;
    Ok(Outcome {
        installed,
        from: current,
        to: latest,
        page_url: release.html_url.clone(),
        repo,
    })
}

/// The archive must be the plugin it claims to be: the legacy read `plugin.json` and refused any
/// other id.
pub fn expect_id(declared: &PluginId, expected: &PluginId) -> Result<(), UpdateError> {
    if declared == expected {
        return Ok(());
    }
    Err(UpdateError::ManifestId {
        declared: declared.to_string(),
        expected: expected.to_string(),
    })
}

/// `GET /repos/<repo>/releases?per_page=60`, parsed and filtered. Blocking.
pub fn fetch_releases(feed: &dyn Fetch, repo: &str) -> Result<Vec<Release>, UpdateError> {
    let bytes = feed.get(&releases_url(repo), JSON_ACCEPT, MAX_RELEASE_BYTES)?;
    parse_releases(repo, &bytes)
}

/// The URL of a repository's release list.
pub fn releases_url(repo: &str) -> String {
    format!("{API}/repos/{repo}/releases?per_page={MAX_RELEASES}")
}

/// Parses the release list: a body that is not an array reads as "no releases" (the legacy
/// `Array.isArray` check), and an entry without a string tag is dropped.
pub fn parse_releases(repo: &str, bytes: &[u8]) -> Result<Vec<Release>, UpdateError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|source| UpdateError::Json {
        repo: repo.to_owned(),
        source,
    })?;
    let Some(entries) = value.as_array() else {
        return Ok(Vec::new());
    };
    Ok(entries
        .iter()
        .filter(|entry| {
            entry
                .get("tag_name")
                .and_then(Value::as_str)
                .is_some_and(|tag| !tag.trim().is_empty())
        })
        .filter_map(|entry| serde_json::from_value::<Release>(entry.clone()).ok())
        .collect())
}

/// The tag without its leading `v` (legacy `releaseVersion`).
pub fn release_version(tag: &str) -> String {
    let text = tag.trim();
    let text = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text);
    text.to_owned()
}

/// A tag as a comparable version: `1.2` and `v1` are padded to three components, then the domain
/// parser decides. `None` for anything that is not a version.
pub fn version_key(tag: &str) -> Option<Version> {
    let text = release_version(tag);
    let core_end = text.find(|c| c == '-' || c == '+').unwrap_or(text.len());
    let (core, rest) = text.split_at(core_end);
    let mut parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    while parts.len() < 3 {
        parts.push("0");
    }
    parse_version(&format!("{}{rest}", parts.join(".")))
}

/// Semver order of two tag versions; an unparsable one sorts below a parsed one, as the legacy
/// `parseVersion` returned `null`.
pub fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    version_key(left).cmp(&version_key(right))
}

/// Whether `candidate` is newer than `current`, by semver with the legacy fallback.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (version_key(candidate), version_key(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => candidate != current,
    }
}

/// The legacy `isPrerelease`: the GitHub flag or a pre-release marker in the tag.
pub fn is_prerelease(release: &Release) -> bool {
    if release.prerelease {
        return true;
    }
    let tag = release.tag_name.to_lowercase();
    ["-alpha", "-beta", "-rc", "-pre", "-dev"]
        .iter()
        .any(|marker| tag.contains(marker))
}

/// The newest release of the channel: Beta takes pre-releases; drafts never count.
pub fn pick_release<'a>(releases: &'a [Release], channel: Channel) -> Option<&'a Release> {
    let _ = channel;
    let mut viable: Vec<&Release> = releases
        .iter()
        .filter(|release| !release.draft)
        .collect();
    viable.sort_by(|left, right| {
        compare_versions(
            &release_version(&right.tag_name),
            &release_version(&left.tag_name),
        )
    });
    viable.first().copied()
}

/// The asset this plugin installs from: the `update.asset` template with `{version}` replaced, when
/// it names a tar.gz of the release; otherwise the first tar.gz.
pub fn asset_for<'a>(release: &'a Release, update: &PluginUpdate) -> Option<&'a Asset> {
    let archives = || {
        release
            .assets
            .iter()
            .filter(|asset| is_archive(&asset.name))
    };
    if let Some(template) = update
        .asset
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        let wanted = template.replace("{version}", &release_version(&release.tag_name));
        if let Some(exact) = archives().find(|asset| asset.name == wanted) {
            return Some(exact);
        }
    }
    archives().next()
}

/// 64 hexadecimal characters, either case (the legacy pattern was case-insensitive).
fn is_hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar.gz") || lower.ends_with(".tgz")
}

fn is_checksums(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with("checksum.txt") || lower.ends_with("checksums.txt")
}

/// The SHA-256 of `asset`: GitHub's `asset.digest`, else the line of a checksums asset. `None` when
/// the release publishes neither (the legacy refused to install).
pub fn asset_checksum(feed: &dyn Fetch, release: &Release, asset: &Asset) -> Option<String> {
    if let Some(digest) = asset.digest.as_deref() {
        let digest = digest.strip_prefix("sha256:").unwrap_or_default().trim();
        if is_hex64(digest) {
            return Some(digest.to_ascii_lowercase());
        }
    }
    let sidecar = format!("{}.sha256", asset.name);
    let checksums = release
        .assets
        .iter()
        .find(|candidate| is_checksums(&candidate.name) || candidate.name == sidecar)?;
    let bytes = feed
        .get(&checksums.url, OCTET_ACCEPT, MAX_CHECKSUMS_BYTES)
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    checksum_for(&text, &asset.name)
}

/// The `sha256sum` line for `name`: 64 hex characters, whitespace, an optional `*`, then the name
/// or a path ending in it (legacy `checksumFor`).
pub fn checksum_for(text: &str, name: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.len() < 66 {
            continue;
        }
        let (hash, rest) = line.split_at(64);
        if !is_hex64(hash) || !rest.starts_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let after = rest.trim_start();
        let path = after.strip_prefix('*').unwrap_or(after).trim();
        if path == name || path.rsplit_once('/').is_some_and(|(_, file)| file == name) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// The timeout the GitHub calls use; the same 30 s as the registry.
pub const HTTP_TIMEOUT: Duration = TIMEOUT;
