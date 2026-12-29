//! Cached brand glyphs (providers and model labs) from the public `models.dev` catalog.
//!
//! The views can only load local files through `asset:/`, and `data_dir` is the first root of
//! that base. This module keeps the catalog under `<data_dir>/glyphs/`:
//!
//! * `catalog.json`:
//!   `{ "fetchedAt": <ms>, "providers": { "<ourProviderId>": "<modelsDevId>" },
//!      "providerLogos": { "<ourProviderId>": true }, "labs": { "<lab>": true },
//!      "modelLabs": { "<provider>/<model>": "<lab>" } }`.
//! * `providers/<id>.svg` and `labs/<lab>.svg`: one sanitized file per logged provider or lab
//!   (`[a-z0-9._-]`, no traversal), at most 64 KiB each, capped count and total size, written
//!   atomically.
//!
//! The fetch runs on its own thread: `https://models.dev/api.json` (timeout <= 15 s, <= 16 MiB,
//! https only) maps our provider ids present in the catalog and resolves each model's lab from
//! `canonical_model_id` (the prefix before `/`; falling back to the model id's own prefix when it
//! has one). Only referenced provider and lab logos are downloaded (`/logos/{id}.svg` and
//! `/logos/labs/{lab}.svg`), skipping failures without aborting the rest.
//!
//! `ada.glyphs.catalog` answers immediately with the cached map
//! (`{ "ok": true, "providers": { "<id>": "asset:/glyphs/providers/<id>.svg" },
//!     "models": { "<provider>/<model>": "asset:/glyphs/labs/<lab>.svg" } }`, only entries whose
//! SVG exists on disk) and schedules a refresh when the cache is missing or older than 24 h.
//! When the refresh ends it persists the cache and emits `ada.glyphs.catalog` again. Offline or
//! any fetch error keeps the previous valid cache (or empty maps); it never blocks or breaks the
//! app.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const COMMAND: &str = "ada.glyphs.catalog";

/// How often the cached catalog is refreshed.
pub const REFRESH_MS: i64 = 24 * 60 * 60 * 1000;
/// Public models.dev catalog and logo base.
pub const API_URL: &str = "https://models.dev/api.json";
pub const LOGOS_BASE: &str = "https://models.dev/logos";
/// Fetch limits.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_API_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_SVG_BYTES: u64 = 64 * 1024;
/// Cap on SVG downloads per refresh and total bytes kept under `glyphs/`.
pub const MAX_SVG_FILES: usize = 120;
pub const MAX_TOTAL_SVG_BYTES: u64 = 8 * 1024 * 1024;
/// Cap on `provider/model -> lab` entries.
pub const MAX_MODEL_LABS: usize = 5000;
/// Cap on the catalog JSON size read from disk.
const MAX_CATALOG_BYTES: u64 = 2 * 1024 * 1024;

const GLYPHS_DIR: &str = "glyphs";
const CATALOG_FILE: &str = "catalog.json";
const PROVIDERS_DIR: &str = "providers";
const LABS_DIR: &str = "labs";

/// Our provider ids we try to match against models.dev. `local`, `custom*` and `freellmapi`
/// never get a models.dev logo.
const PROVIDER_CANDIDATES: &[&str] = &[
    "openai",
    "anthropic",
    "deepseek",
    "google",
    "openrouter",
    "opencode",
    "opencode-go",
    "commandcode",
    "groq",
    "mistral",
    "xai",
    "meta",
    "together",
    "fireworks",
    "cerebras",
    "cohere",
    "nvidia",
    "perplexity",
    "zai",
    "moonshot",
    "alibaba",
    "minimax",
];

/// When our provider id is not a models.dev key itself, use this real catalog id if present.
const PROVIDER_ALIASES: &[(&str, &str)] = &[("opencode-go", "opencode")];

/// Sends one host event to the views from any thread.
pub type Emit = Arc<dyn Fn(&'static str, Value) + Send + Sync>;

/// The persisted glyph catalog (`catalog.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    #[serde(default)]
    pub fetched_at: i64,
    #[serde(default)]
    pub providers: BTreeMap<String, String>,
    #[serde(default)]
    pub provider_logos: BTreeMap<String, bool>,
    #[serde(default)]
    pub labs: BTreeMap<String, bool>,
    #[serde(default)]
    pub model_labs: BTreeMap<String, String>,
}

/// What one `api.json` parse yields before any SVG is downloaded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MappedCatalog {
    pub providers: BTreeMap<String, String>,
    pub model_labs: BTreeMap<String, String>,
}

/// One HTTP GET used by the refresh; tests inject a fake without touching the network.
pub trait Fetch: Send + Sync {
    /// Returns the body, erroring when it exceeds `max_bytes` or the request fails.
    fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
}

/// Production fetch: https only, no redirects, 15 s global timeout, bounded body.
pub struct HttpFetch;

impl Fetch for HttpFetch {
    fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        fetch_https(url, max_bytes)
    }
}

fn fetch_https(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing non-https url: {url}"));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    let response = agent
        .get(url)
        .header("User-Agent", "ADA/0.1")
        .header("Accept", "*/*")
        .call()
        .map_err(|error| format!("cannot reach {url}: {error}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("{url} answered HTTP {status}"));
    }
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{url} failed while reading: {error}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!("{url} exceeds {max_bytes} bytes"));
    }
    Ok(bytes)
}

/// A sanitized cache/file id: non-empty, at most 64 chars, `[a-z0-9._-]`, no traversal and no
/// leading dot (hidden files and temp names are never ids).
pub fn safe_id(id: &str) -> bool {
    if id.is_empty()
        || id.len() > 64
        || id.starts_with('.')
        || id.contains("..")
    {
        return false;
    }
    id.bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-'))
}

fn excluded_provider(id: &str) -> bool {
    id == "local" || id == "freellmapi" || id == "custom" || id.starts_with("custom")
}

/// Parses `models.dev/api.json` and maps our provider ids plus their models' labs.
pub fn parse_api(body: &str) -> Result<MappedCatalog, String> {
    let root: Value = serde_json::from_str(body)
        .map_err(|error| format!("invalid models.dev api.json: {error}"))?;
    let root = root
        .as_object()
        .ok_or_else(|| "models.dev api.json is not an object".to_owned())?;
    Ok(map_api_root(root))
}

fn map_api_root(root: &Map<String, Value>) -> MappedCatalog {
    let mut mapped = MappedCatalog::default();
    for &our_id in PROVIDER_CANDIDATES {
        if excluded_provider(our_id) || !safe_id(our_id) {
            continue;
        }
        let dev_id = if root.contains_key(our_id) {
            Some(our_id)
        } else {
            PROVIDER_ALIASES
                .iter()
                .find(|(ours, _)| *ours == our_id)
                .map(|(_, dev)| *dev)
                .filter(|dev| root.contains_key(*dev))
        };
        let Some(dev_id) = dev_id else { continue };
        if !safe_id(dev_id) {
            continue;
        }
        mapped.providers.insert(our_id.to_owned(), dev_id.to_owned());
        let Some(models) = root
            .get(dev_id)
            .and_then(Value::as_object)
            .and_then(|provider| provider.get("models"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (model_id, model) in models {
            if mapped.model_labs.len() >= MAX_MODEL_LABS {
                break;
            }
            let model_id = model_id.trim();
            if model_id.is_empty() || model_id.len() > 200 {
                continue;
            }
            let canonical = model
                .as_object()
                .and_then(|entry| entry.get("canonical_model_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let Some(lab) = lab_for(canonical, model_id) else {
                continue;
            };
            mapped
                .model_labs
                .insert(format!("{our_id}/{model_id}"), lab);
        }
    }
    mapped
}

fn lab_for(canonical: Option<&str>, model_id: &str) -> Option<String> {
    let source = canonical.unwrap_or(model_id);
    let prefix = source
        .split_once('/')
        .map(|(prefix, _)| prefix)
        .or_else(|| model_id.split_once('/').map(|(prefix, _)| prefix))?;
    safe_id(prefix).then(|| prefix.to_owned())
}

/// Reads `catalog.json` if present and parseable.
pub fn load_catalog(data_dir: &Path) -> Option<Catalog> {
    let path = data_dir.join(GLYPHS_DIR).join(CATALOG_FILE);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CATALOG_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    if bytes.len() as u64 > MAX_CATALOG_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Whether the cache is missing or older than 24 h.
pub fn needs_refresh(data_dir: &Path, now: i64) -> bool {
    match load_catalog(data_dir) {
        None => true,
        Some(catalog) => {
            catalog.fetched_at <= 0 || now.saturating_sub(catalog.fetched_at) >= REFRESH_MS
        }
    }
}

/// The immediate answer for `ada.glyphs.catalog`: only entries whose SVG really exists.
pub fn catalog_event(data_dir: &Path) -> Value {
    let mut providers = Map::new();
    let mut models = Map::new();
    if let Some(catalog) = load_catalog(data_dir) {
        let root = data_dir.join(GLYPHS_DIR);
        for (our_id, dev_id) in &catalog.providers {
            if !safe_id(our_id) || !safe_id(dev_id) {
                continue;
            }
            if !catalog.provider_logos.get(our_id).copied().unwrap_or(false) {
                continue;
            }
            let path = root.join(PROVIDERS_DIR).join(format!("{our_id}.svg"));
            if valid_existing_svg(&path) {
                providers.insert(
                    our_id.clone(),
                    Value::String(format!("asset:/glyphs/providers/{our_id}.svg")),
                );
            }
        }
        for (key, lab) in &catalog.model_labs {
            if key.is_empty() || key.len() > 300 || !safe_id(lab) {
                continue;
            }
            if !catalog.labs.get(lab).copied().unwrap_or(false) {
                continue;
            }
            let path = root.join(LABS_DIR).join(format!("{lab}.svg"));
            if valid_existing_svg(&path) {
                models.insert(
                    key.clone(),
                    Value::String(format!("asset:/glyphs/labs/{lab}.svg")),
                );
            }
        }
    }
    json!({ "ok": true, "providers": providers, "models": models })
}

/// Refreshes when the cache is missing or stale; a fresh cache never calls `fetch`.
pub fn refresh_if_stale(data_dir: &Path, now: i64, fetch: &dyn Fetch) -> Result<bool, String> {
    if !needs_refresh(data_dir, now) {
        return Ok(false);
    }
    refresh(data_dir, now, fetch)?;
    Ok(true)
}

/// Fetches `api.json`, downloads only referenced logos, writes the cache atomically and returns
/// the stored catalog. Network errors return `Err` before touching the previous cache.
pub fn refresh(data_dir: &Path, now: i64, fetch: &dyn Fetch) -> Result<Catalog, String> {
    let body = fetch.get(API_URL, MAX_API_BYTES)?;
    if body.len() as u64 > MAX_API_BYTES {
        return Err(format!("models.dev api.json exceeds {MAX_API_BYTES} bytes"));
    }
    let text = std::str::from_utf8(&body)
        .map_err(|_| "models.dev api.json is not valid UTF-8".to_owned())?;
    let mapped = parse_api(text)?;

    let root = data_dir.join(GLYPHS_DIR);
    let providers_dir = root.join(PROVIDERS_DIR);
    let labs_dir = root.join(LABS_DIR);
    fs::create_dir_all(&providers_dir).map_err(|error| {
        format!("cannot create {}: {error}", providers_dir.display())
    })?;
    fs::create_dir_all(&labs_dir)
        .map_err(|error| format!("cannot create {}: {error}", labs_dir.display()))?;

    let existing_total = dir_svg_bytes(&providers_dir).saturating_add(dir_svg_bytes(&labs_dir));
    let mut budget = MAX_TOTAL_SVG_BYTES.saturating_sub(existing_total);
    let mut downloads_left = MAX_SVG_FILES;

    let mut provider_logos = BTreeMap::new();
    for (our_id, dev_id) in &mapped.providers {
        if !safe_id(our_id) || !safe_id(dev_id) {
            continue;
        }
        let path = providers_dir.join(format!("{our_id}.svg"));
        if !valid_existing_svg(&path) {
            let url = format!("{LOGOS_BASE}/{dev_id}.svg");
            if let Some(bytes) = download_svg(fetch, &url, &mut downloads_left, &mut budget) {
                let _ = crate::board::write_atomic(&path, &bytes);
            }
        }
        if valid_existing_svg(&path) {
            provider_logos.insert(our_id.clone(), true);
        }
    }

    let referenced_labs: BTreeSet<String> = mapped
        .model_labs
        .values()
        .filter(|lab| safe_id(lab))
        .cloned()
        .collect();
    let mut labs = BTreeMap::new();
    for lab in &referenced_labs {
        let path = labs_dir.join(format!("{lab}.svg"));
        if !valid_existing_svg(&path) {
            let url = format!("{LOGOS_BASE}/labs/{lab}.svg");
            if let Some(bytes) = download_svg(fetch, &url, &mut downloads_left, &mut budget) {
                let _ = crate::board::write_atomic(&path, &bytes);
            }
        }
        if valid_existing_svg(&path) {
            labs.insert(lab.clone(), true);
        }
    }

    // Drop SVGs that are no longer referenced so the folder stays bounded.
    let keep_providers: BTreeSet<String> = provider_logos.keys().cloned().collect();
    let keep_labs: BTreeSet<String> = labs.keys().cloned().collect();
    prune_svgs(&providers_dir, &keep_providers);
    prune_svgs(&labs_dir, &keep_labs);

    let catalog = Catalog {
        fetched_at: now,
        providers: mapped.providers,
        provider_logos,
        labs,
        model_labs: mapped.model_labs,
    };
    let bytes = serde_json::to_vec(&catalog)
        .map_err(|error| format!("cannot encode glyph catalog: {error}"))?;
    let path = root.join(CATALOG_FILE);
    crate::board::write_atomic(&path, &bytes)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(catalog)
}

fn download_svg(
    fetch: &dyn Fetch,
    url: &str,
    downloads_left: &mut usize,
    budget: &mut u64,
) -> Option<Vec<u8>> {
    if *downloads_left == 0 {
        return None;
    }
    *downloads_left -= 1;
    let bytes = fetch.get(url, MAX_SVG_BYTES).ok()?;
    if !looks_like_svg(&bytes) {
        return None;
    }
    let len = bytes.len() as u64;
    if len > *budget {
        return None;
    }
    *budget -= len;
    Some(bytes)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() as u64 > MAX_SVG_BYTES || bytes.contains(&0) {
        return false;
    }
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(4).any(|window| window == b"<svg")
}

fn valid_existing_svg(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_file() {
        return false;
    }
    let len = metadata.len();
    len > 0 && len <= MAX_SVG_BYTES
}

fn dir_svg_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("svg") {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_file() && metadata.len() <= MAX_SVG_BYTES {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn prune_svgs(dir: &Path, keep: &BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".svg") else {
            continue;
        };
        if !safe_id(stem) {
            continue;
        }
        if keep.contains(stem) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_file() {
            let _ = fs::remove_file(&path);
        }
    }
}

/// The shell-side single-flight refresh trigger (`ada.glyphs.catalog`).
#[derive(Default)]
pub struct Host {
    busy: Arc<AtomicBool>,
}

/// Releases the flight slot even if the refresh panics.
struct Flight(Arc<AtomicBool>);

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, AtomicOrdering::Release);
    }
}

impl Host {
    /// Schedules a background refresh when the cache is missing or stale. The immediate cached
    /// answer is sent by the caller; this emits `ada.glyphs.catalog` again only when a refresh
    /// succeeds and persisted a new map.
    pub fn ensure_refresh(&self, data_dir: PathBuf, emit: Emit) {
        let now = crate::wave4::now_ms();
        if !needs_refresh(&data_dir, now) {
            return;
        }
        let busy = self.busy.clone();
        if busy
            .compare_exchange(false, true, AtomicOrdering::AcqRel, AtomicOrdering::Acquire)
            .is_err()
        {
            return;
        }
        let flight = Flight(busy);
        let spawned = std::thread::Builder::new()
            .name("ada-brand-glyphs".into())
            .spawn(move || {
                let _flight = flight;
                let started = crate::wave4::now_ms();
                match refresh_if_stale(&data_dir, started, &HttpFetch) {
                    Ok(true) => emit(COMMAND, catalog_event(&data_dir)),
                    Ok(false) => {}
                    Err(error) => eprintln!(
                        "ADA: glyph catalog refresh failed: {}",
                        crate::wave4::cap(&error, 200)
                    ),
                }
            });
        if let Err(error) = spawned {
            eprintln!("ADA: glyph catalog refresh not started: {error}");
        }
    }
}

